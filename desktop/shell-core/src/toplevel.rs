//! App windows ("toplevels") as the shell knows them, and the pure part of
//! reading `zwlr_foreign_toplevel_handle_v1`. The shell's Wayland worker
//! (`pikko-shell`'s `wl` module) feeds a [`ToplevelTracker`] the protocol's
//! events and sends the [`ToplevelEvent`]s it gives to the main loop, where
//! a [`Toplevels`] list keeps the current set.
//!
//! Window titles and app ids come from apps and are outside text: the shell
//! shows them as plain text only and never passes them to agentd.

use serde::{Deserialize, Serialize};

/// A window's id: a per-session counter in the shell, starting at 1. It is
/// a `u32` (not `u64`) so it crosses the bridge as a plain JavaScript
/// number. Four billion windows in one session is out of reach; should the
/// counter pass `u32::MAX` it starts again at 1, skipping 0 and every id of
/// a window still open, so two open windows never share an id.
pub type ToplevelId = u32;

/// One app window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Toplevel {
    pub id: ToplevelId,
    /// The Wayland app id, as the app set it ("" until it sets one).
    pub app_id: String,
    /// The title, exactly as the app set it (plain text, never markup).
    pub title: String,
    pub activated: bool,
    pub minimised: bool,
    pub maximised: bool,
    /// Full screen (the protocol's version 2 and later; false before).
    #[serde(default)]
    pub fullscreen: bool,
    /// Connector names of the outputs it is on (`HEADLESS-1`, `eDP-1`).
    pub outputs: Vec<String>,
}

/// What changed in the set of windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToplevelEvent {
    /// A window was reported for the first time.
    New(Toplevel),
    /// A known window changed (the whole new value).
    Changed(Toplevel),
    /// A window closed.
    Closed(ToplevelId),
}

/// The states this shell reads from `zwlr_foreign_toplevel_handle_v1.state`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToplevelStates {
    pub activated: bool,
    pub minimised: bool,
    pub maximised: bool,
    pub fullscreen: bool,
}

impl ToplevelStates {
    // zwlr_foreign_toplevel_handle_v1.state values.
    const MAXIMIZED: u32 = 0;
    const MINIMIZED: u32 = 1;
    const ACTIVATED: u32 = 2;
    const FULLSCREEN: u32 = 3;

    /// Reads the protocol's array of `u32`s (host byte order). Unknown
    /// values (later additions) and a trailing partial value are ignored.
    pub fn parse(raw: &[u8]) -> ToplevelStates {
        let mut s = ToplevelStates::default();
        // Whole 4-byte values only: the remainder is the ignored partial one.
        for chunk in raw.as_chunks::<4>().0 {
            match u32::from_ne_bytes(*chunk) {
                Self::MAXIMIZED => s.maximised = true,
                Self::MINIMIZED => s.minimised = true,
                Self::ACTIVATED => s.activated = true,
                Self::FULLSCREEN => s.fullscreen = true,
                _ => {}
            }
        }
        s
    }
}

struct Tracked {
    pending: Toplevel,
    /// What was last reported, once reported.
    sent: Option<Toplevel>,
}

/// Turns one connection's foreign-toplevel events into [`ToplevelEvent`]s.
/// The protocol double-buffers: title, app id, state and outputs apply at
/// `done`. The first `done` of a window gives `New`, later ones `Changed`
/// (only when something changed), and `closed` gives `Closed` for a window
/// that was reported. Events for unknown ids are ignored.
#[derive(Default)]
pub struct ToplevelTracker {
    last_id: ToplevelId,
    windows: Vec<Tracked>,
}

impl ToplevelTracker {
    /// A new window handle: its id (1, 2, 3, … for the session; see
    /// [`ToplevelId`] for the wrap).
    pub fn add(&mut self) -> ToplevelId {
        loop {
            self.last_id = self.last_id.checked_add(1).unwrap_or(1);
            if !self.windows.iter().any(|w| w.pending.id == self.last_id) {
                break;
            }
        }
        let id = self.last_id;
        self.windows.push(Tracked {
            pending: Toplevel {
                id,
                ..Toplevel::default()
            },
            sent: None,
        });
        id
    }

    /// Tests only: sets the counter, as if `last` ids had been handed out.
    #[doc(hidden)]
    pub fn skip_to(&mut self, last: ToplevelId) {
        self.last_id = last;
    }

    fn get(&mut self, id: ToplevelId) -> Option<&mut Tracked> {
        self.windows.iter_mut().find(|w| w.pending.id == id)
    }

    pub fn title(&mut self, id: ToplevelId, title: String) {
        if let Some(w) = self.get(id) {
            w.pending.title = title;
        }
    }

    pub fn app_id(&mut self, id: ToplevelId, app_id: String) {
        if let Some(w) = self.get(id) {
            w.pending.app_id = app_id;
        }
    }

    pub fn state(&mut self, id: ToplevelId, raw: &[u8]) {
        if let Some(w) = self.get(id) {
            let s = ToplevelStates::parse(raw);
            w.pending.activated = s.activated;
            w.pending.minimised = s.minimised;
            w.pending.maximised = s.maximised;
            w.pending.fullscreen = s.fullscreen;
        }
    }

    pub fn output_enter(&mut self, id: ToplevelId, output: String) {
        if let Some(w) = self.get(id)
            && !w.pending.outputs.contains(&output)
        {
            w.pending.outputs.push(output);
        }
    }

    pub fn output_leave(&mut self, id: ToplevelId, output: &str) {
        if let Some(w) = self.get(id) {
            w.pending.outputs.retain(|o| o != output);
        }
    }

    /// An output the window entered earlier got its name only now (its
    /// `output_enter` came before the name). The name joins the pending
    /// state and, for a window already reported, the reported one at once:
    /// `Changed` with only that difference (a half-sent batch still waits
    /// for `done`). Nothing for a window not yet reported, or no change.
    pub fn output_named(&mut self, id: ToplevelId, output: String) -> Option<ToplevelEvent> {
        let w = self.get(id)?;
        if !w.pending.outputs.contains(&output) {
            w.pending.outputs.push(output.clone());
        }
        let sent = w.sent.as_mut()?;
        if sent.outputs.contains(&output) {
            return None;
        }
        sent.outputs.push(output);
        Some(ToplevelEvent::Changed(sent.clone()))
    }

    /// The compositor stopped reporting windows (the manager's `finished`):
    /// forgets every window, with `Closed` for each one reported.
    pub fn close_all(&mut self) -> Vec<ToplevelEvent> {
        std::mem::take(&mut self.windows)
            .into_iter()
            .filter(|w| w.sent.is_some())
            .map(|w| ToplevelEvent::Closed(w.pending.id))
            .collect()
    }

    /// `done`: `New` the first time, `Changed` when something differs from
    /// what was last reported, else nothing.
    pub fn done(&mut self, id: ToplevelId) -> Option<ToplevelEvent> {
        let w = self.get(id)?;
        match &w.sent {
            Some(sent) if *sent == w.pending => None,
            Some(_) => {
                w.sent = Some(w.pending.clone());
                Some(ToplevelEvent::Changed(w.pending.clone()))
            }
            None => {
                w.sent = Some(w.pending.clone());
                Some(ToplevelEvent::New(w.pending.clone()))
            }
        }
    }

    /// `closed`: forgets the window; `Closed` if it was ever reported.
    pub fn closed(&mut self, id: ToplevelId) -> Option<ToplevelEvent> {
        let at = self.windows.iter().position(|w| w.pending.id == id)?;
        let w = self.windows.remove(at);
        w.sent.map(|_| ToplevelEvent::Closed(id))
    }
}

/// The windows open now, in the order they were first reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Toplevels {
    list: Vec<Toplevel>,
}

impl Toplevels {
    /// Applies one event. A `Changed` for a window never reported as `New`
    /// is ignored; a repeated `New` replaces the window in place.
    pub fn apply(&mut self, event: ToplevelEvent) {
        match event {
            ToplevelEvent::New(t) => match self.list.iter_mut().find(|x| x.id == t.id) {
                Some(x) => *x = t,
                None => self.list.push(t),
            },
            ToplevelEvent::Changed(t) => {
                if let Some(x) = self.list.iter_mut().find(|x| x.id == t.id) {
                    *x = t;
                }
            }
            ToplevelEvent::Closed(id) => self.list.retain(|x| x.id != id),
        }
    }

    /// Forgets every window (the worker's connection is gone).
    pub fn clear(&mut self) {
        self.list.clear();
    }

    pub fn all(&self) -> &[Toplevel] {
        &self.list
    }

    pub fn get(&self, id: ToplevelId) -> Option<&Toplevel> {
        self.list.iter().find(|x| x.id == id)
    }
}
