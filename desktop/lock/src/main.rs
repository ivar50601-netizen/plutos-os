//! pikko-lock: locks the session with one window per monitor, each holding
//! the lock page and its own native password field. Exit code 0 only after
//! PAM success and `unlock()`; 2 when the lock cannot be taken; anything else
//! (a signal, a crash) is non-zero and leaves the screen covered.

mod dbus;
mod ring;
mod session;
#[cfg(feature = "test-hooks")]
mod test_hooks;
mod unlock;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Timelike;
use futures_util::{FutureExt, StreamExt};
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use gtk4_session_lock::Instance;
use pikko_auth::{AuthOutcome, Authenticator, PamAuth};
use pikko_bridge::{Call, Event, LockAuthState, LockCard, NativeSlot, Rect, RingingView, Surface};
use pikko_lock::{ask, shellinfo, since, slept};
use pikko_login::session::{SessionRef, own_session, set_locked_hint};
use pikko_ringer::client;
use pikko_shell_core::a11y::{A11Y_SCHEMA, INTERFACE_SCHEMA, web_zoom_level};
use pikko_shell_core::agent::AgentClient;
use pikko_shell_core::menubar::{ClockFormat, time_text};
use pikko_signin_core::slept::held_text;
use pikko_web_host::password::PasswordField;
use pikko_web_host::scheme;
use pikko_web_host::slots::NativeSlots;
use pikko_web_host::view::{self, Handler, ShellViews};
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
use webkit6::WebView;
use webkit6::prelude::*;

use session::{Action, GdkMonitors, MonitorEvent, MonitorSource, Sink, reconcile};

const EXIT_CANNOT_LOCK: u8 = 2;
/// A page that died is made again at once, and one that dies again only this long after that.
const PAGE_AGAIN: Duration = Duration::from_secs(60);
// Square corners: a rounded window shows what is behind it at (5,5). While something rings the
// page is blue (ui/src/surfaces/lock/lock.css), and the password field is a white bar on it. The
// colours are the page's roles (ui/packages/app/src/tokens.css): --ground, then --page, --ink and --quiet.
const CSS: &str = "
window.pikko-lock { background-color: #0E1116; border-radius: 0; box-shadow: none; }
window.ringing entry {
  padding: 0 18px;
  border: none;
  border-radius: 99px;
  outline: none;
  box-shadow: none;
  background: #FFFFFF;
  color: #12151C;
  caret-color: #12151C;
}
window.ringing entry image, window.ringing entry placeholder { color: #666D7C; }
";

/// One output's lock window (real, or model-only for a fake test monitor).
struct Entry {
    name: String,
    window: Option<gtk4::Window>,
    field: Option<PasswordField>,
    view: Option<WebView>,
}

impl Entry {
    fn dress(&self, ringing: bool) {
        let (Some(window), Some(field)) = (&self.window, &self.field) else {
            return;
        };
        if ringing {
            window.add_css_class("ringing");
        } else {
            window.remove_css_class("ringing");
        }
        field
            .entry()
            .set_placeholder_text(ringing.then_some("Password"));
    }
}

pub struct Lock {
    app: gtk4::Application,
    instance: Instance,
    views: RefCell<ShellViews>,
    entries: RefCell<Vec<Entry>>,
    pub outputs: RefCell<Vec<String>>,
    monitors: Rc<RefCell<HashMap<String, gdk::Monitor>>>,
    pub covered: Rc<Cell<bool>>,
    busy: Cell<bool>,
    wrong: Cell<u32>,
    pub pam_attempts: Cell<u32>,
    shown: Cell<LockAuthState>,
    caps: Cell<bool>,
    auth: Arc<dyn Authenticator>,
    user: String,
    session: RefCell<Option<SessionRef>>,
    system: RefCell<Option<zbus::Connection>>,
    marked: Cell<bool>,
    bus: RefCell<Option<gio::DBusConnection>>,
    exit: Rc<Cell<u8>>,
    pub dom_types: RefCell<Vec<String>>,
    /// An ask is with agentd (one at a time).
    asking: Cell<bool>,
    /// agentd's socket, when the runtime folder is known.
    agent_socket: Option<PathBuf>,
    /// The page's clock and cards as last sent, for a window made later.
    last_view: RefCell<Option<Event>>,
    refreshing: Cell<bool>,
    /// The timer for the next turn of the minute ([`schedule_views`]).
    minute: RefCell<Option<glib::SourceId>>,
    /// The newest answer to an ask, for a window made later.
    last_reply: RefCell<Option<LockCard>>,
    /// What rings now, for a window made later.
    ringing: RefCell<RingingView>,
    /// Every card sent for an ask (test hooks only).
    #[cfg(feature = "test-hooks")]
    pub replies: RefCell<Vec<LockCard>>,
    /// The page's text, refreshed by the test hooks.
    #[cfg(feature = "test-hooks")]
    pub dom_text: RefCell<String>,
}

impl Lock {
    fn emit_all(&self, ev: &Event) {
        for e in self.entries.borrow().iter() {
            if let Some(v) = &e.view {
                view::emit(v, ev);
            }
        }
    }

    /// The logind session id (or the environment's, before logind answers).
    fn session_id(&self) -> String {
        self.session
            .borrow()
            .as_ref()
            .map(|s| s.id.clone())
            .or_else(|| {
                std::env::var("XDG_SESSION_ID")
                    .ok()
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default()
    }

    /// Reads the clock, the "While you slept" cards and the shell's held
    /// count, and sends them to every page. The files are read off the main
    /// loop; the shell is asked with a short timeout.
    fn refresh_view(self: &Rc<Self>) {
        if self.refreshing.replace(true) {
            return;
        }
        let lock = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let now = chrono::Local::now().naive_local();
            let id = lock.session_id();
            let cards = gio::spawn_blocking(move || slept::gather_for(&id, now))
                .await
                .unwrap_or_default();
            let held = shellinfo::held_count().await.and_then(held_text);
            let ev = Event::LockView {
                // As the menu bar shows it: 12-hour time when the person picked it.
                time: time_text(now.hour() as u8, now.minute() as u8, clock_format()),
                date: now.format("%A %-d %B").to_string(),
                cards,
                held,
            };
            lock.emit_all(&ev);
            *lock.last_view.borrow_mut() = Some(ev);
            lock.refreshing.set(false);
        });
    }

    /// Tells a page that has just begun to listen what the others know.
    fn tell(&self, v: &WebView) {
        // First, so nothing it shows moves before it knows.
        view::emit(v, &a11y());
        view::emit(
            v,
            &Event::LockAuth {
                state: self.shown.get(),
            },
        );
        view::emit(
            v,
            &Event::LockCaps {
                on: self.caps.get(),
            },
        );
        if let Some(ev) = self.last_view.borrow().as_ref() {
            view::emit(v, ev);
        }
        if let Some(card) = self.last_reply.borrow().clone() {
            view::emit(v, &Event::LockReply(card));
        }
        view::emit(v, &Event::Ringing(self.ringing.borrow().clone()));
    }

    fn show_ringing(&self, view: RingingView) {
        for e in self.entries.borrow().iter() {
            e.dress(!view.rings.is_empty());
        }
        self.ringing.replace(view.clone());
        self.emit_all(&Event::Ringing(view));
    }

    fn show_reply(&self, card: LockCard) {
        #[cfg(feature = "test-hooks")]
        self.replies.borrow_mut().push(card.clone());
        *self.last_reply.borrow_mut() = Some(card.clone());
        self.emit_all(&Event::LockReply(card));
    }

    /// An ask from the lock page. agentd decides what a locked screen may do;
    /// the page gets `Working`, then one `Done` or `Refused`.
    fn ask(self: &Rc<Self>, text: &str) {
        let Some(text) = ask::prepare(text) else {
            return;
        };
        if self.asking.replace(true) {
            return;
        }
        let Some(socket) = self.agent_socket.clone() else {
            self.show_reply(LockCard::Refused {
                message: "Plutos's assistant isn't running.".to_owned(),
            });
            self.asking.set(false);
            return;
        };
        let (tx, rx) = async_channel::unbounded();
        ask::spawn(socket, text, tx);
        let lock = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let mut answered = false;
            while let Ok(card) = rx.recv().await {
                answered = !matches!(card, LockCard::Working);
                lock.show_reply(card);
                if answered {
                    break;
                }
            }
            if !answered {
                lock.show_reply(LockCard::Refused {
                    message: "Plutos can't answer right now.".to_owned(),
                });
            }
            lock.asking.set(false);
        });
    }

    fn set_shown(&self, s: LockAuthState) {
        self.shown.set(s);
        #[cfg(feature = "test-hooks")]
        println!("AUTH {}", serde_json::to_string(&s).unwrap_or_default());
        self.emit_all(&Event::LockAuth { state: s });
    }

    fn set_busy(&self, on: bool) {
        self.busy.set(on);
        for e in self.entries.borrow().iter() {
            if let Some(f) = &e.field {
                f.set_busy(on);
            }
        }
        if !on {
            self.focus_first();
        }
    }

    /// Puts the keyboard in a real window's field.
    fn focus_first(&self) {
        let field = self.entries.borrow().iter().find_map(|e| e.field.clone());
        if let Some(f) = field {
            let entry = f.entry().clone();
            glib::idle_add_local_once(move || {
                entry.grab_focus();
            });
        }
    }

    fn on_monitor(self: &Rc<Self>, ev: MonitorEvent) {
        let action = reconcile(&mut self.outputs.borrow_mut(), &ev);
        match action {
            Action::Create(name) => {
                let monitor = self.monitors.borrow().get(&name).cloned();
                let entry = match monitor {
                    Some(m) => self.make_window(&name, &m),
                    None => Entry {
                        name,
                        window: None,
                        field: None,
                        view: None,
                    },
                };
                self.entries.borrow_mut().push(entry);
            }
            Action::Destroy(name) => {
                let gone: Vec<Entry> = {
                    let mut entries = self.entries.borrow_mut();
                    let (gone, keep): (Vec<Entry>, Vec<Entry>) =
                        entries.drain(..).partition(|e| e.name == name);
                    *entries = keep;
                    gone
                };
                for e in gone {
                    if let Some(w) = e.window {
                        w.destroy();
                    }
                }
                self.focus_first();
            }
            Action::Nothing => {}
        }
    }

    fn make_window(self: &Rc<Self>, name: &str, monitor: &gdk::Monitor) -> Entry {
        let window = gtk4::Window::builder()
            .application(&self.app)
            .decorated(false)
            .css_classes(["pikko-lock"])
            .build();
        let view = self.views.borrow_mut().create(Surface::Lock);
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&view));
        window.set_child(Some(&overlay));
        let slots = NativeSlots::new(&overlay);
        let field = PasswordField::new();
        // Until the page says where, the field sits mid-screen, so a page
        // that fails to load still leaves a way to type.
        slots.place(
            NativeSlot::Password,
            &field.widget(),
            Rect {
                x: 560,
                y: 450,
                width: 320,
                height: 40,
            },
        );
        view::bridge_attach(
            &view,
            Surface::Lock,
            make_handler(
                view.downgrade(),
                field.clone(),
                slots.clone(),
                Rc::downgrade(self),
            ),
        );

        let lock = Rc::downgrade(self);
        field.connect_submit_even_empty(move |secret| {
            if let Some(lock) = lock.upgrade() {
                lock.submit(secret);
            }
        });
        let lock = Rc::downgrade(self);
        if let Some(watch) = field.connect_caps_changed(move |on| {
            if let Some(lock) = lock.upgrade() {
                lock.caps.set(on);
                lock.emit_all(&Event::LockCaps { on });
            }
        }) {
            std::mem::forget(watch);
        }
        let lock = Rc::downgrade(self);
        view.connect_load_changed(move |v, ev| {
            if ev != webkit6::LoadEvent::Finished {
                return;
            }
            let Some(lock) = lock.upgrade() else { return };
            lock.refresh_view();
            let lock2 = lock.clone();
            v.call_async_javascript_function(
                "return JSON.stringify([...document.querySelectorAll('input')].map(i => i.type));",
                None,
                None,
                None,
                gio::Cancellable::NONE,
                move |result| {
                    if let Ok(value) = result {
                        let types: Vec<String> =
                            serde_json::from_str(value.to_str().as_str()).unwrap_or_default();
                        let mut all = lock2.dom_types.borrow_mut();
                        for t in types {
                            if !all.contains(&t) {
                                all.push(t);
                            }
                        }
                    }
                },
            );
        });
        let entry = field.entry().clone();
        window.connect_map(move |_| {
            let entry = entry.clone();
            glib::idle_add_local_once(move || {
                entry.grab_focus();
            });
        });
        // Without its page a view swallows every key, Tab too: the password field takes the keyboard
        // and keeps it until there is a page again.
        let entry = field.entry().clone();
        let made = Cell::new(None::<Instant>);
        view.connect_web_process_terminated(move |v, why| {
            eprintln!("pikko-lock: the page is gone ({why:?})");
            v.set_can_focus(false);
            entry.grab_focus();
            let wait = made
                .get()
                .map_or(Duration::ZERO, |at| PAGE_AGAIN.saturating_sub(at.elapsed()));
            made.set(Some(Instant::now() + wait));
            let v = v.downgrade();
            glib::timeout_add_local_once(wait, move || {
                if let Some(v) = v.upgrade() {
                    load_page(&v);
                }
            });
        });

        self.instance.assign_window_to_monitor(&window, monitor);
        window.present();
        load_page(&view);
        let entry = Entry {
            name: name.to_owned(),
            window: Some(window),
            field: Some(field),
            view: Some(view),
        };
        entry.dress(!self.ringing.borrow().rings.is_empty());
        entry
    }

    fn submit(self: &Rc<Self>, secret: SecretString) {
        match unlock::decide(self.busy.get(), secret.expose_secret().len()) {
            unlock::Submit::Ignore => {}
            unlock::Submit::Wrong => {
                let n = self.wrong.get() + 1;
                self.wrong.set(n);
                self.set_shown(LockAuthState::Wrong { attempts: n });
            }
            unlock::Submit::Run => {
                self.set_busy(true);
                self.set_shown(LockAuthState::Checking);
                self.pam_attempts.set(self.pam_attempts.get() + 1);
                let (tx, rx) = async_channel::bounded::<AuthOutcome>(1);
                let auth = self.auth.clone();
                let user = self.user.clone();
                std::thread::spawn(move || {
                    let outcome = auth.authenticate(&user, secret);
                    let _ = tx.send_blocking(outcome);
                });
                let lock = self.clone();
                glib::MainContext::default().spawn_local(async move {
                    // A worker that died without answering is a failed check.
                    let outcome = rx.recv().await.unwrap_or(AuthOutcome::Unavailable);
                    lock.finish_attempt(outcome).await;
                });
            }
        }
    }

    async fn finish_attempt(self: &Rc<Self>, outcome: AuthOutcome) {
        if outcome == AuthOutcome::Success {
            self.succeed().await;
            return;
        }
        let wrong = if outcome == AuthOutcome::Wrong {
            let n = self.wrong.get() + 1;
            self.wrong.set(n);
            n
        } else {
            self.wrong.get()
        };
        self.set_shown(unlock::shown(outcome, wrong));
        self.set_busy(false);
    }

    /// PAM said yes: the file goes, the hint goes false, then (and only
    /// then) the lock ends.
    async fn succeed(self: &Rc<Self>) {
        if let Err(e) = since::clear(&since::state_dir()) {
            eprintln!("pikko-lock: lock-since not removed: {e}");
        }
        let conn = self.system.borrow().clone();
        let session = self.session.borrow().clone();
        match (conn, session) {
            (Some(conn), Some(session)) => {
                if let Err(e) = set_locked_hint(&conn, &session, false).await {
                    eprintln!("pikko-lock: LockedHint not cleared: {e}");
                }
            }
            _ => eprintln!("pikko-lock: no logind session, LockedHint not cleared"),
        }
        self.exit.set(0);
        self.instance.unlock();
    }

    /// Writes `lock-since` once the screen is covered and the session id is known.
    fn try_mark(&self) {
        if self.marked.get() || !self.covered.get() {
            return;
        }
        let id = self
            .session
            .borrow()
            .as_ref()
            .map(|s| s.id.clone())
            .or_else(|| {
                std::env::var("XDG_SESSION_ID")
                    .ok()
                    .filter(|s| !s.is_empty())
            });
        let Some(id) = id else { return };
        self.marked.set(true);
        let now = chrono::Local::now().naive_local();
        if let Err(e) = since::mark(&since::state_dir(), &id, now) {
            eprintln!("pikko-lock: lock-since not written: {e}");
        }
    }

    fn set_covered(&self, on: bool) {
        self.covered.set(on);
        if let Some(conn) = self.bus.borrow().as_ref() {
            dbus::emit_covered(conn, on);
        }
    }
}

fn load_page(view: &WebView) {
    view.set_can_focus(true);
    view.load_uri(&format!(
        "{}index.html",
        scheme::surface_prefix(Surface::Lock)
    ));
}

/// What the page is told of the person's settings ([`pikko_lock::a11y`]).
fn a11y() -> Event {
    pikko_lock::a11y::page_a11y(
        pikko_lock::a11y::installed(A11Y_SCHEMA).as_ref(),
        pikko_lock::a11y::installed(INTERFACE_SCHEMA).as_ref(),
    )
}

/// How many of the window's pixels one of the page's is: WebKit draws the page larger by the
/// desktop's text scale, which the page doesn't know.
fn page_scale() -> f64 {
    1.0 / web_zoom_level(gtk4::Settings::default().map_or(-1, |s| s.gtk_xft_dpi()))
}

/// Where the page's `r` is in a window that shows it `scale` times as large.
fn in_window(r: Rect, scale: f64) -> Rect {
    let to = |v: f64| (v * scale).round();
    Rect {
        x: to(r.x.into()) as i32,
        y: to(r.y.into()) as i32,
        width: to(r.width.into()) as u32,
        height: to(r.height.into()) as u32,
    }
}

fn make_handler(
    view: glib::WeakRef<WebView>,
    field: PasswordField,
    slots: NativeSlots,
    lock: Weak<Lock>,
) -> Handler {
    Rc::new(move |envelope| {
        let view = view.clone();
        let field = field.clone();
        let slots = slots.clone();
        let lock = lock.clone();
        async move {
            match envelope.body {
                // Not when the page has loaded: what it is told before this is lost.
                Call::SurfaceReady => {
                    if let (Some(lock), Some(view)) = (lock.upgrade(), view.upgrade()) {
                        lock.tell(&view);
                    }
                    Ok(json!(true))
                }
                Call::SurfaceSetInputRects { .. }
                | Call::SurfaceRequestHeight { .. }
                | Call::SurfaceReleaseKeyboard => Ok(json!(true)),
                Call::SurfaceSetNativeSlot {
                    slot: NativeSlot::Password,
                    rect,
                } => {
                    let rect = in_window(rect, page_scale());
                    slots.place(NativeSlot::Password, &field.widget(), rect);
                    Ok(json!(true))
                }
                Call::SurfaceSetNativeSlot { .. } => {
                    Err("The lock screen has no key field.".into())
                }
                Call::LockFocusPassword => {
                    field.entry().grab_focus();
                    Ok(json!(true))
                }
                Call::LockAsk { text } => {
                    if let Some(lock) = lock.upgrade() {
                        lock.ask(&text);
                    }
                    Ok(json!(true))
                }
                call @ (Call::RingerAnswer { .. } | Call::RingerDismiss { .. }) => {
                    client::take("pikko-lock", call).await?;
                    Ok(json!(true))
                }
                // The lock screen never closes itself: only a correct password ends it.
                _ => Err("Not available on the lock screen.".into()),
            }
        }
        .boxed_local()
    })
}

/// Refreshes the page's clock and cards at the top of each minute. Called
/// again (on waking), it replaces the timer that was waiting, so only one
/// ever runs.
fn schedule_views(lock: Weak<Lock>) {
    let Some(l) = lock.upgrade() else { return };
    let secs = 60 - chrono::Local::now().second().min(59);
    let id = glib::timeout_add_seconds_local_once(secs, move || {
        let Some(lock) = lock.upgrade() else { return };
        // This timer has run: it is not one to remove any more.
        lock.minute.borrow_mut().take();
        lock.refresh_view();
        schedule_views(Rc::downgrade(&lock));
    });
    if let Some(old) = l.minute.replace(Some(id)) {
        old.remove();
    }
}

/// Redraws the clock and cards when the computer wakes (logind's
/// `PrepareForSleep(false)`), for as long as the lock screen is there. The
/// minute timer runs on the monotonic clock, which stops during sleep, so
/// without this the time it went to sleep stays for up to a minute.
async fn follow_wake_ups(conn: zbus::Connection, lock: Weak<Lock>) {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.login1")
        .interface("org.freedesktop.login1.Manager")
        .member("PrepareForSleep")
        .build();
    let stream = match rule {
        Ok(rule) => zbus::MessageStream::for_match_rule(rule, &conn, None).await,
        Err(e) => Err(e),
    };
    let mut stream = match stream {
        Ok(s) => s,
        Err(e) => {
            eprintln!("pikko-lock: the clock won't hear of waking from sleep: {e}");
            return;
        }
    };
    while let Some(msg) = stream.next().await {
        let Ok(msg) = msg else { continue };
        // Going to sleep (`true`) changes nothing; waking (`false`) does.
        if msg.body().deserialize::<bool>().unwrap_or(true) {
            continue;
        }
        let Some(lock) = lock.upgrade() else { return };
        lock.refresh_view();
        schedule_views(Rc::downgrade(&lock));
    }
}

fn main() -> ExitCode {
    // SAFETY: first thing in main, before GTK, WebKit or any other thread.
    unsafe { view::scrub_inspector_env() };
    let exit = Rc::new(Cell::new(1u8));
    let app = gtk4::Application::builder()
        .application_id("org.pikkoos.Lock")
        // A second locker (takeover) must not forward to the first.
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let keep: Rc<RefCell<Option<Rc<Lock>>>> = Rc::default();
    let e = exit.clone();
    let k = keep.clone();
    app.connect_activate(move |app| {
        if let Some(lock) = start(app, e.clone()) {
            *k.borrow_mut() = Some(lock);
        }
    });
    app.run_with_args::<&str>(&[]);
    ExitCode::from(exit.get())
}

/// The person's clock format (Settings' 12-hour or 24-hour time), read as
/// the menu bar reads it: 24-hour when GNOME's schema isn't installed (a
/// missing schema would abort the process, so look first).
fn clock_format() -> ClockFormat {
    const KEY: &str = "clock-format";
    let known = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup(INTERFACE_SCHEMA, true))
        .is_some_and(|s| s.has_key(KEY));
    if known {
        ClockFormat::from_setting(&gio::Settings::new(INTERFACE_SCHEMA).string(KEY))
    } else {
        ClockFormat::H24
    }
}

fn start(app: &gtk4::Application, exit: Rc<Cell<u8>>) -> Option<Rc<Lock>> {
    let fail = |why: &str| {
        eprintln!("pikko-lock: {why}");
        exit.set(EXIT_CANNOT_LOCK);
        None::<Rc<Lock>>
    };
    if !gtk4_session_lock::is_supported() {
        return fail("the compositor does not support ext-session-lock");
    }
    let Some(display) = gdk::Display::default() else {
        return fail("no display");
    };
    let css = gtk4::CssProvider::new();
    css.load_from_string(CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let views = match ShellViews::new() {
        Ok(v) => v,
        Err(_) => return fail("web views refused to start"),
    };
    scheme::register(views.context(), assets::ASSETS, Rc::new(|_| None));

    let instance = Instance::new();
    let known: Rc<RefCell<HashMap<String, gdk::Monitor>>> = Rc::default();
    let lock = Rc::new(Lock {
        app: app.clone(),
        instance: instance.clone(),
        views: RefCell::new(views),
        entries: RefCell::default(),
        outputs: RefCell::default(),
        monitors: known.clone(),
        covered: Rc::new(Cell::new(false)),
        busy: Cell::new(false),
        wrong: Cell::new(0),
        pam_attempts: Cell::new(0),
        shown: Cell::new(LockAuthState::Idle),
        caps: Cell::new(false),
        auth: Arc::new(PamAuth::new(&unlock::pam_service())),
        user: unlock::current_user(),
        session: RefCell::default(),
        system: RefCell::default(),
        marked: Cell::new(false),
        bus: RefCell::default(),
        exit: exit.clone(),
        dom_types: RefCell::default(),
        asking: Cell::new(false),
        agent_socket: AgentClient::from_env().map(|c| c.socket().to_path_buf()),
        last_view: RefCell::default(),
        refreshing: Cell::new(false),
        minute: RefCell::default(),
        last_reply: RefCell::default(),
        ringing: RefCell::default(),
        #[cfg(feature = "test-hooks")]
        replies: RefCell::default(),
        #[cfg(feature = "test-hooks")]
        dom_text: RefCell::default(),
    });

    // Signals first: `failed` may fire before lock() returns.
    {
        let exit = exit.clone();
        let app = app.clone();
        instance.connect_failed(move |_| {
            eprintln!("pikko-lock: the lock was refused");
            exit.set(EXIT_CANNOT_LOCK);
            app.quit();
        });
    }
    {
        let l = Rc::downgrade(&lock);
        instance.connect_locked(move |_| {
            if let Some(l) = l.upgrade() {
                #[cfg(feature = "test-hooks")]
                println!("LOCKED");
                l.set_covered(true);
                l.try_mark();
            }
        });
    }
    {
        let l = Rc::downgrade(&lock);
        let app = app.clone();
        instance.connect_unlocked(move |_| {
            if let Some(l) = l.upgrade() {
                l.set_covered(false);
                #[cfg(feature = "test-hooks")]
                println!("UNLOCKED");
            }
            app.quit();
        });
    }

    let sink: Sink = {
        let l = Rc::downgrade(&lock);
        Rc::new(move |ev| {
            if let Some(l) = l.upgrade() {
                l.on_monitor(ev);
            }
        })
    };
    GdkMonitors {
        instance: instance.clone(),
        known,
    }
    .watch(sink.clone());
    #[cfg(feature = "test-hooks")]
    if let Some(path) = std::env::var_os("PIKKO_LOCK_FAKE_MONITORS") {
        session::FakeMonitors(path.into()).watch(sink.clone());
    }

    if !instance.lock() {
        eprintln!("pikko-lock: the lock could not be taken");
        exit.set(EXIT_CANNOT_LOCK);
        return None;
    }

    // The session bus: org.pikkoos.Lock1 (and the test hooks).
    {
        let l = Rc::downgrade(&lock);
        let covered = lock.covered.clone();
        // The name is owned until the process exits (OwnerId has no Drop).
        let _ = gio::bus_own_name(
            gio::BusType::Session,
            dbus::NAME,
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| {
                if let Err(e) = dbus::register(&conn, covered.clone()) {
                    eprintln!("pikko-lock: org.pikkoos.Lock1 not registered: {e}");
                }
                if let Some(l) = l.upgrade() {
                    #[cfg(feature = "test-hooks")]
                    if let Err(e) = test_hooks::register(&l, &conn) {
                        eprintln!("pikko-lock: test hooks not registered: {e}");
                    }
                    *l.bus.borrow_mut() = Some(conn);
                }
            },
            |_, _| {},
            |_, _| {},
        );
    }

    // The logind session (for the hint and lock-since).
    {
        let l = Rc::downgrade(&lock);
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                let conn = zbus::Connection::system().await?;
                let session = own_session(&conn).await?;
                Ok::<_, zbus::Error>((conn, session))
            }
            .await;
            let Some(l) = l.upgrade() else { return };
            match result {
                Ok((conn, session)) => {
                    glib::MainContext::default()
                        .spawn_local(follow_wake_ups(conn.clone(), Rc::downgrade(&l)));
                    *l.system.borrow_mut() = Some(conn);
                    *l.session.borrow_mut() = Some(session);
                }
                Err(e) => eprintln!("pikko-lock: no logind session: {e}"),
            }
            l.try_mark();
        });
    }

    // The clock and cards are read again at the top of every minute.
    schedule_views(Rc::downgrade(&lock));
    ring::follow(Rc::downgrade(&lock));

    // The lock lives until unlocked or killed.
    std::mem::forget(app.hold());
    Some(lock)
}
