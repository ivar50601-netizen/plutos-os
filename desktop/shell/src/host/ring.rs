//! What rings, the host's side. The ringer
//! decides what rings and makes the sound; this shows it, on one card at the top of the main
//! screen (`surfaces::ringing`).
//!
//! - **The card is there** while something rings or was missed, whatever else is on the screen.
//!   Focus and quiet hours don't hold it back: the person set it for that moment. Only a locked
//!   screen does, which shows what rings itself (`pikko-lock`).
//! - **Names** come from the ringer one by one, after the card, and stay off it while others look
//!   at the screen (presenting, a slideshow).
//! - **The same place** is where the restart toast and the assistant's bar go. The toast waits, and
//!   the card goes below the bar. Banners go below the card where a small screen has no room beside
//!   it, also those that were there first, and back up when it closes.
//! - **It never takes the keyboard.** Super+P puts it on the card, and Super+P or Esc (seen here
//!   first, in case the page is stuck) gives it back.
//! - **Dark screens come on** when something begins to ring (`services::idle`).
//! - **Its answers** are taken from its own window only.

use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use pikko_bridge::{Call, Event, RingingView, Surface};
use pikko_ringer::client::{self, Told};
use pikko_shell_core::notify::HoldReason;
use serde_json::{Value, json};

use super::{Host, layer, release_keyboard};
use crate::services::idle;
use crate::services::ringer::{self, Machine};
use crate::surfaces::{banners, ccbar, menubar, ringing};

/// An answer from anywhere but the card.
const NOT_THE_CARD: &str = "Nothing rings there.";

#[derive(Default)]
pub struct RingState {
    /// What the ringer said last, which is without names.
    view: RingingView,
    /// The names the ringer has told, empty for one that has none.
    names: HashMap<u32, String>,
    /// One more each time a ringer comes or goes. A name asked for before that is dropped when it
    /// comes: the next ringer numbers its rings from 1 again, so it may be another ring's number.
    ringer: u64,
    /// The card, and what its page was sent last.
    window: Option<gtk4::Window>,
    shown: Option<RingingView>,
    /// Where [`Machine`] goes, and what went there last.
    teller: Option<async_channel::Sender<Machine>>,
    told: Option<Machine>,
}

impl Host {
    /// Follows the ringer, and tells it about this computer.
    pub fn start_ring(self: &Rc<Self>) {
        self.ring.borrow_mut().teller = Some(ringer::teller());
        let news = ringer::follow();
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(told) = news.recv().await {
                let Some(host) = host.upgrade() else { return };
                match told {
                    Told::Here => {
                        let mut ring = host.ring.borrow_mut();
                        ring.told = None;
                        ring.ringer += 1;
                        drop(ring);
                        host.ring_machine();
                    }
                    Told::Says(view) => host.ring_changed(view),
                    Told::Gone => {
                        host.ring.borrow_mut().ringer += 1;
                        host.ring_changed(RingingView::default());
                    }
                }
            }
        });
    }

    /// Tells the ringer about this computer, if it doesn't know yet. Called whenever the clock's
    /// format, the battery, the lid or a setting about them changes.
    pub(super) fn ring_machine(&self) {
        let (battery_sleeps, lid_sleeps) = self
            .lid_policy
            .borrow()
            .as_ref()
            .map_or((false, false), |lid| {
                (lid.battery_sleeps(), lid.lid_sleeps())
            });
        let machine = Machine {
            h12: menubar::clock_format(self.clock_settings.borrow().as_ref())
                == pikko_shell_core::menubar::ClockFormat::H12,
            battery_sleeps,
            lid_sleeps,
        };
        let mut ring = self.ring.borrow_mut();
        if ring.told == Some(machine) {
            return;
        }
        if let Some(teller) = &ring.teller
            && teller.try_send(machine).is_ok()
        {
            ring.told = Some(machine);
        }
    }

    fn ring_changed(self: &Rc<Self>, view: RingingView) {
        let ids: Vec<u32> = view.rings.iter().map(|r| r.id).collect();
        let (new, unnamed) = {
            let mut ring = self.ring.borrow_mut();
            let before = std::mem::replace(&mut ring.view, view);
            ring.names.retain(|id, _| ids.contains(id));
            let known = |id| before.rings.iter().any(|r| r.id == id);
            let new = ids.iter().any(|id| !known(*id));
            let named = |id: &u32| ring.names.contains_key(id);
            (new, ids.into_iter().filter(|id| !named(id)).collect())
        };
        if new {
            idle::ring();
        }
        self.ring_sync();
        self.ring_names(unnamed);
    }

    /// Asks for the names of `ids` while the card is there already. A ringer that doesn't answer is
    /// asked again when something changes. Names that come after a ringer came or went are dropped
    /// (`RingState::ringer`).
    fn ring_names(self: &Rc<Self>, ids: Vec<u32>) {
        let ringer = self.ring.borrow().ringer;
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            for id in ids {
                let Some(name) = client::name(id).await else {
                    return;
                };
                let Some(host) = host.upgrade() else { return };
                let mut ring = host.ring.borrow_mut();
                if ring.ringer != ringer {
                    return;
                }
                ring.names.insert(id, name);
                drop(ring);
                host.ring_sync();
            }
        });
    }

    /// Whether the card is there.
    pub(super) fn ring_shows(&self) -> bool {
        self.ring.borrow().window.is_some()
    }

    /// Puts the card below the assistant's bar, if there is one. It stays there when the bar goes:
    /// a button mustn't move away from under a click.
    pub(super) fn ring_make_room(&self) {
        if self.cc.borrow().view().bar
            && let Some(w) = &self.ring.borrow().window
        {
            w.set_margin(Edge::Top, ccbar::SIZE.1);
        }
    }

    /// How far down the banners begin on `monitor`: below the card where a small screen has no room
    /// beside it, for they would lie over Stop.
    pub(super) fn ring_above(&self, monitor: &gdk::Monitor) -> i32 {
        let ring = self.ring.borrow();
        let Some(w) = &ring.window else { return 0 };
        let card = layer::input_rects(w).first().copied();
        let (Some(at), Some(card)) = (layer::surface_origin(w), card) else {
            return 0;
        };
        let screen = monitor.geometry();
        let right = at.x as i32 + card.x + card.width as i32;
        if right <= screen.x() + screen.width() - banners::WIDTH {
            return 0;
        }
        at.y as i32 - screen.y() + card.y + card.height as i32
    }

    /// Puts banners that are there already where [`Host::ring_above`] says. That needs the card on
    /// the screen and its page's word on where the card is, so this is called when each of those
    /// comes, and again when the card closes, which takes them back up.
    pub(super) fn ring_move_banners(&self) {
        let banners: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| o.surface == Surface::Banners)
            .map(|o| o.window.clone())
            .collect();
        for w in banners {
            if let Some(monitor) = layer::layer_monitor(&w) {
                w.set_margin(Edge::Top, self.ring_above(&monitor));
            }
        }
    }

    /// Opens the card, changes it or closes it. Called when what rings changed, when a hold did
    /// (locked, presenting), and when there is another main screen.
    pub(super) fn ring_sync(self: &Rc<Self>) {
        let held = |why| self.notifications.holding(why);
        let nothing = {
            let ring = self.ring.borrow();
            ring.view.rings.is_empty() && ring.view.missed.is_empty()
        };
        let window = self.ring.borrow().window.clone();
        match window {
            Some(w) if nothing || held(HoldReason::Locked) => {
                // Forgotten first: what rings while this one goes gets a card of its own.
                self.ring.borrow_mut().window = None;
                release_keyboard(&w);
                self.close_with_exit(&w);
            }
            Some(w) => self.ring_show(&w, false),
            None if nothing || held(HoldReason::Locked) => return,
            None => self.ring_open(),
        }
        self.restart_toast_sync();
    }

    fn ring_open(self: &Rc<Self>) {
        let Some(monitor) = self.main_monitor() else {
            return;
        };
        let window = self.open_web(
            Surface::Ringing,
            &ringing::spec(&monitor),
            ringing::SIZE,
            "",
        );
        self.ring.borrow_mut().window = Some(window.clone());
        self.ring_make_room();
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let host = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(host) = host.upgrade()
            {
                host.release_ring_keyboard();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let host = Rc::downgrade(self);
        window.connect_map(move |_| {
            if let Some(host) = host.upgrade() {
                host.ring_move_banners();
            }
        });
        let host = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if let Some(host) = host.upgrade() {
                let mut ring = host.ring.borrow_mut();
                if ring.window.as_ref() == Some(w) {
                    ring.window = None;
                }
                drop(ring);
                host.ring_move_banners();
            }
            glib::Propagation::Proceed
        });
    }

    /// The card's page is ready (again).
    pub(super) fn ring_ready(&self, w: &gtk4::Window) {
        self.ring_show(w, true);
    }

    /// Sends the card what it shows now, if that is new to it (or it asks).
    fn ring_show(&self, w: &gtk4::Window, asked: bool) {
        let watched = self.notifications.holding(HoldReason::Presenting)
            || self.notifications.holding(HoldReason::SlideShow);
        let mut ring = self.ring.borrow_mut();
        if ring.window.as_ref() != Some(w) {
            return;
        }
        let mut view = ring.view.clone();
        if !watched {
            for r in &mut view.rings {
                r.name = ring.names.get(&r.id).filter(|n| !n.is_empty()).cloned();
            }
        }
        if !asked && ring.shown.as_ref() == Some(&view) {
            return;
        }
        ring.shown = Some(view.clone());
        drop(ring);
        self.emit_to_window(w, &Event::Ringing(view));
    }

    /// Super+P: the keyboard goes to the card, or, while the card has it, comes back. False when
    /// there is no card.
    pub(super) fn focus_ring(&self) -> bool {
        let window = self.ring.borrow().window.clone();
        let Some(w) = window.filter(|w| w.is_visible()) else {
            return false;
        };
        if w.keyboard_mode() == KeyboardMode::Exclusive {
            self.release_ring_keyboard();
            return true;
        }
        self.release_dock_keyboard();
        self.release_menubar_keyboard();
        self.release_desktop_keyboard();
        let plugged = self.card_window.borrow().clone();
        if let Some(card) = plugged {
            release_keyboard(&card);
        }
        w.set_keyboard_mode(KeyboardMode::Exclusive);
        if let Some(child) = w.child() {
            child.grab_focus();
        }
        self.emit_to_window(&w, &Event::KeyboardFocus);
        true
    }

    /// Takes back the keyboard Super+P gave the card, telling the page.
    pub(super) fn release_ring_keyboard(&self) {
        let window = self.ring.borrow().window.clone();
        if let Some(w) = window
            && w.keyboard_mode() != KeyboardMode::None
        {
            release_keyboard(&w);
            self.emit_to_window(&w, &Event::KeyboardReleased);
        }
    }

    /// Stop, Snooze, Add a minute and OK.
    pub(super) async fn ring_call(
        &self,
        call: Call,
        window: Option<&gtk4::Window>,
    ) -> Result<Value, String> {
        let card = self.ring.borrow().window.clone();
        if card.is_none() || card.as_ref() != window {
            return Err(NOT_THE_CARD.to_owned());
        }
        client::take("pikko-shell", call).await?;
        Ok(json!(true))
    }
}
