//! pikko-greeter: the sign-in screen, run by greetd. One layer-shell window
//! per output: the page and its native password field on the first output
//! (exclusive keyboard), the wallpaper alone on the rest (R4). The password is
//! typed into a native GTK field and goes straight to greetd; it never enters
//! web code, a state, a log or a bridge message.
//!
//! Exit code 0 only after greetd started the session; anything else makes
//! greetd run the greeter again.

mod access;
mod flow;
mod markers;
mod power;
mod status;
mod switch;
#[cfg(feature = "test-hooks")]
mod test_hooks;
mod users;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::{Rc, Weak};
use std::sync::mpsc;

use futures_util::FutureExt;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use gtk4_layer_shell::{KeyboardMode, Layer};
use pikko_auth::GreetdClient;
use pikko_bridge::{
    AccessSetting, AccessView, BatteryView, Call, Event, GreeterPowerAction, GreeterState,
    LockAuthState, NativeSlot, Rect, Surface, TextScale, UserTile, WifiView,
};
use pikko_login::sessions::{self, LiveSession};
use pikko_signin_core::users::{GreeterView, LoginUser, view as users_view};
use pikko_signin_core::words::FORGOT_STEPS;
use pikko_web_host::layer::{Edges, LayerSpec, layer_window};
use pikko_web_host::password::PasswordField;
use pikko_web_host::scheme;
use pikko_web_host::slots::NativeSlots;
use pikko_web_host::view::{self, Handler, ShellViews};
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
use webkit6::WebView;
use webkit6::prelude::*;

use flow::{Cmd, Out, Submit};

const NAMESPACE: &str = "pikko-greeter";
const SWITCH_FAILED: &str = "Plutos couldn't switch to that person. Try again.";
const NO_USERS: &str = "No one can sign in on this computer yet.";
const CSS: &str = "window.pikko-layer.pikko-greeter { background-color: #0E1116; border-radius: 0; box-shadow: none; }";
const STATUS_EVERY: u32 = 30;

/// What the greeter knows and shows.
struct Model {
    users: Vec<LoginUser>,
    tiles: Vec<UserTile>,
    selected: Option<u32>,
    auth: LockAuthState,
    wrong: u32,
    /// greetd is waiting for the password.
    awaiting: bool,
    /// An answer is with greetd.
    busy: bool,
    crash: Option<String>,
    transient: Option<String>,
    wifi: Option<WifiView>,
    battery: Option<BatteryView>,
    access: AccessView,
    forgot: bool,
    layout: Option<String>,
    layout_count: u32,
}

/// The window that holds the page, on the first output.
struct Page {
    output: String,
    window: gtk4::Window,
    field: PasswordField,
    view: WebView,
    handler: Handler,
}

pub struct Greeter {
    app: gtk4::Application,
    views: RefCell<ShellViews>,
    page: RefCell<Option<Page>>,
    walls: RefCell<Vec<(String, gtk4::Window)>>,
    model: RefCell<Model>,
    avatars: Rc<RefCell<users::Avatars>>,
    tx: mpsc::Sender<Cmd>,
    orca: RefCell<access::Orca>,
    system: RefCell<Option<zbus::Connection>>,
    exit: Rc<Cell<u8>>,
    /// `--switch`: the second greeter, beside a locked session.
    switch: bool,
    /// The input types the page has had (test hooks read them).
    dom_types: RefCell<Vec<String>>,
    /// How many times the page was sent the whole state (test hooks read it).
    told: Cell<u32>,
}

fn layout_name() -> Option<String> {
    std::env::var("XKB_DEFAULT_LAYOUT")
        .ok()
        .and_then(|l| l.split(',').next().map(str::trim).map(str::to_owned))
        .filter(|l| !l.is_empty())
}

/// How many layouts XKB was given (the greeter's labwc starts with the
/// list from /etc/default/keyboard).
fn layout_count() -> u32 {
    let n = std::env::var("XKB_DEFAULT_LAYOUT")
        .map(|l| l.split(',').filter(|x| !x.trim().is_empty()).count())
        .unwrap_or(0);
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The wallpaper file for outputs without the page.
fn wallpaper() -> Option<PathBuf> {
    let dir = std::fs::read_dir("/usr/share/pikko/wallpapers").ok()?;
    let mut found: Vec<PathBuf> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_stem().and_then(|s| s.to_str()) == Some("sunrise"))
        .collect();
    found.sort();
    found.into_iter().next()
}

impl Greeter {
    // ------------------------------------------------------------ state

    fn notice(&self, m: &Model) -> Option<String> {
        m.transient
            .clone()
            .or_else(|| m.users.is_empty().then(|| NO_USERS.to_owned()))
            .or_else(|| m.crash.clone())
    }

    pub fn state(&self) -> GreeterState {
        let m = self.model.borrow();
        GreeterState {
            users: m.tiles.clone(),
            selected: m.selected,
            auth: m.auth,
            notice: self.notice(&m),
            wifi: m.wifi.clone(),
            battery: m.battery,
            access: m.access,
            forgot_steps: m
                .forgot
                .then(|| FORGOT_STEPS.iter().map(|s| (*s).to_owned()).collect()),
            layout: m.layout.clone(),
            layout_count: m.layout_count,
        }
    }

    fn a11y(&self) -> Event {
        let a = self.model.borrow().access;
        Event::A11y {
            high_contrast: a.high_contrast,
            reduce_motion: false,
            text_scale: TextScale::new(if a.bigger_text { access::BIGGER } else { 1.0 }),
        }
    }

    /// Everything the page shows, sent once it says it listens.
    fn tell(&self) {
        // First, so nothing it shows moves before it knows.
        self.emit(&self.a11y());
        self.emit(&Event::Greeter(self.state()));
    }

    fn emit(&self, ev: &Event) {
        if let Some(p) = self.page.borrow().as_ref() {
            view::emit(&p.view, ev);
            if matches!(ev, Event::Greeter(_)) {
                self.told.set(self.told.get().saturating_add(1));
            }
        }
    }

    /// Sends the whole state to the page and sets the native field to match.
    fn refresh(&self) {
        {
            let m = self.model.borrow();
            if let Some(p) = self.page.borrow().as_ref() {
                p.field.widget().set_visible(m.selected.is_some());
                let ready = m.awaiting && !m.busy;
                p.field.set_busy(!ready);
                if ready && m.selected.is_some() {
                    let entry = p.field.entry().clone();
                    glib::idle_add_local_once(move || {
                        entry.grab_focus();
                    });
                }
            }
        }
        self.emit(&Event::Greeter(self.state()));
    }

    fn set_auth(&self, s: LockAuthState) {
        self.model.borrow_mut().auth = s;
        #[cfg(feature = "test-hooks")]
        println!("AUTH {}", serde_json::to_string(&s).unwrap_or_default());
    }

    fn set_transient(&self, text: Option<String>) {
        self.model.borrow_mut().transient = text;
        self.refresh();
    }

    // ------------------------------------------------------------ people

    fn set_users(self: &Rc<Self>, list: Vec<LoginUser>, crash: Option<String>) {
        let tiles: Vec<UserTile> = {
            let mut avatars = self.avatars.borrow_mut();
            list.iter()
                .map(|u| UserTile {
                    uid: u.uid,
                    display: u.display.clone(),
                    avatar: avatars.url_for(u),
                    signed_in: u.signed_in,
                })
                .collect()
        };
        let only = match users_view(list.clone(), false) {
            GreeterView::Single(u) => Some(u),
            _ => None,
        };
        {
            let mut m = self.model.borrow_mut();
            m.users = list;
            m.tiles = tiles;
            m.crash = crash;
        }
        match only {
            Some(u) => {
                let _ = self.select(u.uid);
            }
            None => self.refresh(),
        }
    }

    fn select(self: &Rc<Self>, uid: u32) -> Result<(), String> {
        if self.switch
            && self
                .model
                .borrow()
                .users
                .iter()
                .any(|u| u.uid == uid && u.signed_in)
        {
            return self.switch_to(uid);
        }
        let name = {
            let mut m = self.model.borrow_mut();
            let Some(user) = m.users.iter().find(|u| u.uid == uid) else {
                return Err("That person isn't listed.".to_owned());
            };
            let name = user.name.clone();
            m.selected = Some(uid);
            m.auth = LockAuthState::Idle;
            m.wrong = 0;
            m.awaiting = false;
            m.busy = false;
            m.forgot = false;
            m.transient = None;
            name
        };
        let _ = self.tx.send(Cmd::Select(name));
        self.refresh();
        Ok(())
    }

    /// `--switch`: someone with a live session was chosen. Their session
    /// comes to the front (its own lock screen asks for the password), then
    /// this greetd stops. Without a session that can be found, or when
    /// logind refuses, the greeter stays and says so.
    fn switch_to(self: &Rc<Self>, uid: u32) -> Result<(), String> {
        if !self.model.borrow().users.iter().any(|u| u.uid == uid) {
            return Err("That person isn't listed.".to_owned());
        }
        let g = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let conn = g.system.borrow().clone();
            let outcome = match conn {
                Some(conn) => {
                    let live = sessions::live(&conn).await.unwrap_or_default();
                    match switch::target(&live, uid) {
                        Some(id) => switch::activate_and_stop(&conn, &id).await,
                        None => Err("no live session".to_owned()),
                    }
                }
                None => Err("no system bus".to_owned()),
            };
            match outcome {
                Ok(()) => {
                    g.orca.borrow_mut().stop();
                    g.exit.set(0);
                    g.app.quit();
                }
                Err(e) => {
                    eprintln!("pikko-greeter: switch failed: {e}");
                    g.set_transient(Some(SWITCH_FAILED.to_owned()));
                }
            }
        });
        Ok(())
    }

    fn back(&self) {
        let many = self.model.borrow().users.len() > 1;
        if !many {
            return;
        }
        let _ = self.tx.send(Cmd::Cancel);
        {
            let mut m = self.model.borrow_mut();
            m.selected = None;
            m.auth = LockAuthState::Idle;
            m.awaiting = false;
            m.busy = false;
            m.forgot = false;
        }
        self.refresh();
    }

    // ------------------------------------------------------------ password

    fn submit(&self, secret: SecretString) {
        let (busy, ready) = {
            let m = self.model.borrow();
            (m.busy, m.awaiting && m.selected.is_some())
        };
        if !ready {
            return;
        }
        match flow::decide(busy, secret.expose_secret().len()) {
            Submit::Ignore => {}
            Submit::Wrong => {
                let n = {
                    let mut m = self.model.borrow_mut();
                    m.wrong += 1;
                    m.wrong
                };
                self.set_auth(LockAuthState::Wrong { attempts: n });
                self.refresh();
            }
            Submit::Run => {
                {
                    let mut m = self.model.borrow_mut();
                    m.busy = true;
                }
                self.set_auth(LockAuthState::Checking);
                self.refresh();
                let _ = self.tx.send(Cmd::Answer(secret));
            }
        }
    }

    fn on_out(self: &Rc<Self>, out: Out) {
        match out {
            Out::Ready => {
                let checking = {
                    let mut m = self.model.borrow_mut();
                    m.awaiting = true;
                    m.busy = false;
                    m.auth == LockAuthState::Checking
                };
                if checking {
                    self.set_auth(LockAuthState::Idle);
                }
                self.refresh();
            }
            Out::Wrong => {
                let n = {
                    let mut m = self.model.borrow_mut();
                    m.wrong += 1;
                    m.busy = false;
                    m.wrong
                };
                self.set_auth(LockAuthState::Wrong { attempts: n });
                self.refresh();
            }
            Out::Expired => {
                let single = self.model.borrow().users.len() == 1;
                {
                    let mut m = self.model.borrow_mut();
                    m.selected = None;
                    m.awaiting = false;
                    m.busy = false;
                    m.auth = LockAuthState::Idle;
                }
                if single {
                    let uid = self.model.borrow().users.first().map(|u| u.uid);
                    if let Some(uid) = uid {
                        let _ = self.select(uid);
                        return;
                    }
                }
                self.refresh();
            }
            Out::Started => {
                #[cfg(feature = "test-hooks")]
                println!("STARTED");
                self.orca.borrow_mut().stop();
                self.exit.set(0);
                self.app.quit();
            }
            Out::Unavailable => {
                {
                    let mut m = self.model.borrow_mut();
                    m.awaiting = false;
                    m.busy = false;
                }
                self.set_auth(LockAuthState::Unavailable);
                self.refresh();
            }
            Out::Lost => {
                eprintln!("pikko-greeter: lost greetd");
                self.orca.borrow_mut().stop();
                self.exit.set(1);
                self.app.quit();
            }
        }
    }

    // ------------------------------------------------------------ switches

    fn power(self: &Rc<Self>, action: GreeterPowerAction) {
        let g = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let conn = g.system.borrow().clone();
            let Some(conn) = conn else {
                g.set_transient(Some(power::denied(action, &[])));
                return;
            };
            match power::request(&conn, action).await {
                Ok(()) => g.set_transient(None),
                Err(_) => {
                    let live = sessions::live(&conn).await.unwrap_or_default();
                    let names = power::signed_in_names(&live, &g.model.borrow().users);
                    g.set_transient(Some(power::denied(action, &names)));
                }
            }
        });
    }

    fn access(&self, setting: AccessSetting, on: bool) {
        match setting {
            AccessSetting::ScreenReader => {
                let result = self.orca.borrow_mut().set(on);
                let mut m = self.model.borrow_mut();
                match result {
                    Ok(()) => {
                        m.access.screen_reader = on;
                        m.transient = None;
                    }
                    Err(words) => {
                        m.access.screen_reader = false;
                        m.transient = Some(words.to_owned());
                    }
                }
            }
            AccessSetting::BiggerText => {
                self.model.borrow_mut().access.bigger_text = on;
                access::apply_text_scale(on);
            }
            AccessSetting::HighContrast => self.model.borrow_mut().access.high_contrast = on,
        }
        self.emit(&self.a11y());
        self.refresh();
    }

    fn forgot(&self, open: bool) {
        self.model.borrow_mut().forgot = open;
        self.refresh();
    }

    fn read_status(self: &Rc<Self>) {
        let g = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let conn = g.system.borrow().clone();
            let Some(conn) = conn else { return };
            let (wifi, battery) = status::read(&conn).await;
            let changed = {
                let mut m = g.model.borrow_mut();
                let changed = m.wifi != wifi || m.battery != battery;
                m.wifi = wifi;
                m.battery = battery;
                changed
            };
            if changed {
                g.refresh();
            }
        });
    }

    // ------------------------------------------------------------ windows

    pub fn handler(&self) -> Option<Handler> {
        self.page.borrow().as_ref().map(|p| p.handler.clone())
    }

    /// The first output's name and the others that hold the wallpaper.
    pub fn outputs(&self) -> (Option<String>, Vec<String>) {
        (
            self.page.borrow().as_ref().map(|p| p.output.clone()),
            self.walls.borrow().iter().map(|(n, _)| n.clone()).collect(),
        )
    }

    pub fn dom_types(&self) -> Vec<String> {
        self.dom_types.borrow().clone()
    }

    #[cfg(feature = "test-hooks")]
    pub fn told(&self) -> u32 {
        self.told.get()
    }

    pub fn page_view(&self) -> Option<WebView> {
        self.page.borrow().as_ref().map(|p| p.view.clone())
    }

    /// Makes the windows match the outputs: the page on the first, the
    /// wallpaper on the others.
    fn rebuild(self: &Rc<Self>) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let list = display.monitors();
        let name = |m: &gdk::Monitor| m.connector().map(|c| c.to_string()).unwrap_or_default();
        let mut monitors: Vec<gdk::Monitor> = (0..list.n_items())
            .filter_map(|i| list.item(i).and_downcast::<gdk::Monitor>())
            .collect();
        // "First" is by connector name, not by the order GDK happens to list
        // them in, so the page stays on the same output across restarts.
        monitors.sort_by_key(|m| name(m));
        let Some(first) = monitors.first() else {
            return;
        };
        let first_name = name(first);

        let moved = self
            .page
            .borrow()
            .as_ref()
            .is_none_or(|p| p.output != first_name);
        if moved {
            if let Some(old) = self.page.borrow_mut().take() {
                old.window.destroy();
            }
            let page = self.make_page(first, first_name);
            *self.page.borrow_mut() = Some(page);
        }

        for (_, w) in self.walls.borrow_mut().drain(..) {
            w.destroy();
        }
        let paper = wallpaper();
        for m in monitors.iter().skip(1) {
            let w = self.make_wallpaper(m, paper.as_deref());
            self.walls.borrow_mut().push((name(m), w));
        }
    }

    fn make_wallpaper(
        &self,
        monitor: &gdk::Monitor,
        paper: Option<&std::path::Path>,
    ) -> gtk4::Window {
        let spec = LayerSpec {
            layer: Layer::Background,
            anchors: Edges::ALL,
            exclusive: -1,
            keyboard: KeyboardMode::None,
            monitor: Some(monitor.clone()),
            namespace: NAMESPACE,
        };
        let window = layer_window(&self.app, &spec);
        window.add_css_class("pikko-greeter");
        if let Some(p) = paper {
            let picture = gtk4::Picture::for_filename(p);
            picture.set_content_fit(gtk4::ContentFit::Cover);
            window.set_child(Some(&picture));
        }
        window.present();
        window
    }

    fn make_page(self: &Rc<Self>, monitor: &gdk::Monitor, output: String) -> Page {
        let spec = LayerSpec {
            layer: Layer::Top,
            anchors: Edges::ALL,
            exclusive: -1,
            keyboard: KeyboardMode::Exclusive,
            monitor: Some(monitor.clone()),
            namespace: NAMESPACE,
        };
        let window = layer_window(&self.app, &spec);
        window.add_css_class("pikko-greeter");
        let view = self.views.borrow_mut().create(Surface::Greeter);
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&view));
        window.set_child(Some(&overlay));
        let slots = NativeSlots::new(&overlay);
        let field = PasswordField::new();
        // Until the page says where, the field sits mid-screen.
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
        field
            .widget()
            .set_visible(self.model.borrow().selected.is_some());
        let handler = make_handler(field.clone(), slots, Rc::downgrade(self));
        view::bridge_attach(&view, Surface::Greeter, handler.clone());

        let g = Rc::downgrade(self);
        field.connect_submit(move |secret| {
            if let Some(g) = g.upgrade() {
                g.submit(secret);
            }
        });

        let g = Rc::downgrade(self);
        view.connect_load_changed(move |v, ev| {
            if ev != webkit6::LoadEvent::Finished {
                return;
            }
            let Some(g) = g.upgrade() else { return };
            let g2 = g.clone();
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
                        let mut all = g2.dom_types.borrow_mut();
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
        window.present();
        view.load_uri(&format!(
            "{}index.html",
            scheme::surface_prefix(Surface::Greeter)
        ));
        Page {
            output,
            window,
            field,
            view,
            handler,
        }
    }
}

fn make_handler(field: PasswordField, slots: NativeSlots, g: Weak<Greeter>) -> Handler {
    Rc::new(move |envelope| {
        let field = field.clone();
        let slots = slots.clone();
        let g = g.clone();
        async move {
            let Some(greeter) = g.upgrade() else {
                return Err("The sign-in screen is closing.".into());
            };
            match envelope.body {
                // Not when the page has loaded: what it is told before it listens is lost.
                Call::SurfaceReady => {
                    greeter.tell();
                    Ok(json!(true))
                }
                Call::SurfaceSetInputRects { .. }
                | Call::SurfaceRequestHeight { .. }
                | Call::SurfaceReleaseKeyboard => Ok(json!(true)),
                Call::SurfaceSetNativeSlot {
                    slot: NativeSlot::Password,
                    rect,
                } => {
                    slots.place(NativeSlot::Password, &field.widget(), rect);
                    Ok(json!(true))
                }
                Call::SurfaceSetNativeSlot { .. } => {
                    Err("The sign-in screen has no key field.".into())
                }
                Call::GreeterSelect { uid } => greeter.select(uid).map(|()| json!(true)),
                Call::GreeterBack => {
                    greeter.back();
                    Ok(json!(true))
                }
                Call::GreeterPower { action } => {
                    greeter.power(action);
                    Ok(json!(true))
                }
                Call::GreeterAccess { setting, on } => {
                    greeter.access(setting, on);
                    Ok(json!(true))
                }
                Call::GreeterForgot { open } => {
                    greeter.forgot(open);
                    Ok(json!(true))
                }
                Call::GreeterFocusPassword => {
                    field.entry().grab_focus();
                    Ok(json!(true))
                }
                // The greeter never closes itself: only greetd ends it.
                _ => Err("Not available on the sign-in screen.".into()),
            }
        }
        .boxed_local()
    })
}

fn main() -> ExitCode {
    // SAFETY: first thing in main, before GTK, WebKit or any other thread.
    unsafe { view::scrub_inspector_env() };
    let exit = Rc::new(Cell::new(1u8));
    let app = gtk4::Application::builder()
        .application_id("org.pikkoos.Greeter")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let keep: Rc<RefCell<Option<Rc<Greeter>>>> = Rc::default();
    let e = exit.clone();
    let k = keep.clone();
    app.connect_activate(move |app| {
        if let Some(g) = start(app, e.clone()) {
            *k.borrow_mut() = Some(g);
        }
    });
    app.run_with_args::<&str>(&[]);
    // Nothing of the greeter outlives it: the screen reader and the web
    // process go with it.
    if let Some(g) = keep.borrow_mut().take() {
        g.orca.borrow_mut().stop();
    }
    ExitCode::from(exit.get())
}

fn start(app: &gtk4::Application, exit: Rc<Cell<u8>>) -> Option<Rc<Greeter>> {
    let fail = |why: &str| {
        eprintln!("pikko-greeter: {why}");
        exit.set(1);
        None::<Rc<Greeter>>
    };
    let Some(display) = gdk::Display::default() else {
        return fail("no display");
    };
    let css = gtk4::CssProvider::new();
    css.load_from_string(CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );
    let views = match ShellViews::new() {
        Ok(v) => v,
        Err(_) => return fail("web views refused to start"),
    };
    let avatars = Rc::new(RefCell::new(users::Avatars::new(std::path::Path::new(
        users::ICON_DIR,
    ))));
    let served = avatars.clone();
    scheme::register(
        views.context(),
        assets::ASSETS,
        Rc::new(move |key| {
            served
                .borrow()
                .serve(key)
                .map(|(bytes, mime)| (glib::Bytes::from_owned(bytes), mime.to_owned()))
        }),
    );

    // The greetd conversation runs on one worker thread.
    let (tx, rx) = mpsc::channel::<Cmd>();
    let (out_tx, out_rx) = async_channel::unbounded::<Out>();
    std::thread::spawn(move || match GreetdClient::connect_from_env() {
        Ok(client) => {
            let out = out_tx.clone();
            flow::run(client, rx, flow::TIMEOUT, move |o| {
                let _ = out.send_blocking(o);
            });
        }
        Err(e) => {
            eprintln!("pikko-greeter: no greetd: {e}");
            let _ = out_tx.send_blocking(Out::Unavailable);
            for cmd in rx {
                if matches!(cmd, Cmd::Select(_)) {
                    let _ = out_tx.send_blocking(Out::Unavailable);
                }
            }
        }
    });

    let greeter = Rc::new(Greeter {
        app: app.clone(),
        views: RefCell::new(views),
        page: RefCell::default(),
        walls: RefCell::default(),
        model: RefCell::new(Model {
            users: Vec::new(),
            tiles: Vec::new(),
            selected: None,
            auth: LockAuthState::Idle,
            wrong: 0,
            awaiting: false,
            busy: false,
            crash: None,
            transient: None,
            wifi: None,
            battery: None,
            access: AccessView::default(),
            forgot: false,
            layout: layout_name(),
            layout_count: layout_count(),
        }),
        avatars,
        tx,
        orca: RefCell::new(access::Orca::new(&access::orca_path())),
        system: RefCell::default(),
        exit,
        switch: switch::requested(std::env::args()),
        dom_types: RefCell::default(),
        told: Cell::new(0),
    });

    {
        let g = Rc::downgrade(&greeter);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(out) = out_rx.recv().await {
                let Some(g) = g.upgrade() else { break };
                g.on_out(out);
            }
        });
    }

    greeter.rebuild();
    {
        let g = Rc::downgrade(&greeter);
        display.monitors().connect_items_changed(move |_, _, _, _| {
            if let Some(g) = g.upgrade() {
                g.rebuild();
            }
        });
    }

    // The people, who is signed in, the crash notice and the status corner.
    {
        let g = Rc::downgrade(&greeter);
        glib::MainContext::default().spawn_local(async move {
            let conn = zbus::Connection::system().await.ok();
            let Some(g) = g.upgrade() else { return };
            *g.system.borrow_mut() = conn.clone();
            let (list, live): (Vec<LoginUser>, Vec<LiveSession>) = users::load(conn.as_ref()).await;
            let crash = markers::notice(
                &markers::read(&markers::run_dir()),
                &sessions::live_uids(&live),
                &markers::state_dir(),
            );
            g.set_users(list, crash);
            g.read_status();
        });
        let g = Rc::downgrade(&greeter);
        glib::timeout_add_seconds_local(STATUS_EVERY, move || match g.upgrade() {
            Some(g) => {
                g.read_status();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    #[cfg(feature = "test-hooks")]
    {
        let g = Rc::downgrade(&greeter);
        // The name is owned until the process exits.
        let _ = gio::bus_own_name(
            gio::BusType::Session,
            "org.pikkoos.Greeter",
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| {
                if let Some(g) = g.upgrade()
                    && let Err(e) = test_hooks::register(&g, &conn)
                {
                    eprintln!("pikko-greeter: test hooks not registered: {e}");
                }
            },
            |_, _| {},
            |_, _| {},
        );
    }

    // The greeter lives until greetd has started the session.
    std::mem::forget(app.hold());
    Some(greeter)
}
