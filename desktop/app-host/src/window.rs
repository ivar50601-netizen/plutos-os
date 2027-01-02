//! One app window: an undecorated `gtk::ApplicationWindow` (the compositor
//! draws the 40 px title bar, unless the app asks for a top of its own:
//! [`Top`]) with one web view at `pikko://app/<page>/`, a title the page
//! sets, and a focus that returns to the page.
//!
//! The window shows only after `LoadEvent::Finished` (no white flash). While
//! the app is hidden its view is destroyed (the web process exits with the
//! last one); the window keeps its size, and the state the page kept with
//! `app_save_state`, which the page's next `app_ready` gets back.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use futures_util::FutureExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::token::TokenTable;
use pikko_app_bridge::{AppCall, AppEnvelope, AppId, AppNs, CalendarNews, MAX_OFFICE_TABS, Reply};
use pikko_shell_core::agent::AgentClient;
use pikko_web_host::pap::{PapSurface, WaylandCarrier};
use pikko_web_host::scheme;
use pikko_web_host::view::{self, ShellViews, bridge_attach_raw, refused_with};
use plutos_app::DynApp;
use serde_json::{Value, json};
use webkit6::prelude::*;

use crate::apps::office::{self, Kind};
use crate::backend::{AppBackend, AppCtx, AppShared, TokenTarget};
use crate::cli::Place;
use crate::contrast;
use crate::events::{self, EventLog};
use crate::framework;
use crate::host_app::HostApp;
use crate::top::Top;

/// What a page may not do is refused with these words, and a page that is
/// gone gets no answer worth giving.
const GONE: &str = "This window is closing.";

/// What a page hears that marks a tab (`app_set_tab`) in a window whose bar
/// the compositor draws.
const NO_TABS: &str = "This window has no tabs.";

/// A window as a backend sees it: enough to close it, or send its page an
/// event, and nothing that keeps it alive.
#[derive(Clone)]
pub struct WindowHandle {
    window: glib::WeakRef<gtk4::ApplicationWindow>,
    view: Rc<RefCell<Option<webkit6::WebView>>>,
    events: Rc<EventLog>,
    /// Office: the tab this handle answers for. Its events carry `"tab": n`,
    /// which the page hands on to that tab's editor.
    tab: Option<u8>,
}

impl WindowHandle {
    /// No window at all, for a backend's tests.
    #[cfg(test)]
    pub fn none() -> WindowHandle {
        WindowHandle {
            window: glib::WeakRef::new(),
            view: Rc::default(),
            events: Rc::default(),
            tab: None,
        }
    }

    /// The same window, as one Office tab's editor sees it.
    pub fn for_tab(&self, tab: Option<u8>) -> WindowHandle {
        WindowHandle {
            tab,
            ..self.clone()
        }
    }

    /// Closes the window once the current call has been answered.
    pub fn close(&self) {
        let window = self.window.clone();
        glib::idle_add_local_once(move || {
            if let Some(w) = window.upgrade() {
                w.close();
            }
        });
    }

    /// The window itself, for a dialog that must sit above it (the native
    /// password prompt).
    pub fn parent(&self) -> Option<gtk4::Window> {
        self.window.upgrade().map(|w| w.upcast())
    }

    /// Whether there is a page to see something on: none while the app is
    /// hidden, and none once the window is closed.
    pub fn has_page(&self) -> bool {
        self.view.borrow().is_some()
    }

    /// Whether the window is still there.
    pub fn is_open(&self) -> bool {
        self.window
            .upgrade()
            .is_some_and(|w| w.application().is_some())
    }

    /// An event for the page (JSON text, see `view::emit_json`); nothing when
    /// the page is not loaded (the app is hidden).
    pub fn emit(&self, json: &str) {
        self.emit_tagged("", json);
    }

    /// [`emit`](Self::emit) with a short, non-secret label (a setting's key
    /// name, a node id) that the test log keeps beside the event's name. The
    /// payload itself is never logged.
    pub fn emit_tagged(&self, tag: &str, json: &str) {
        match self.tab {
            Some(tab) => {
                let tagged = tab_tagged(json, tab);
                events::emit(&self.events, self.view.borrow().as_ref(), &tagged, tag);
            }
            None => events::emit(&self.events, self.view.borrow().as_ref(), json, tag),
        }
    }
}

/// `json` (an event object) with `"tab": tab` added; an event that is not an
/// object is sent as it is.
fn tab_tagged(json: &str, tab: u8) -> String {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Object(mut o)) => {
            o.insert("tab".into(), json!(tab));
            Value::Object(o).to_string()
        }
        _ => json.to_owned(),
    }
}

/// WebKit keeps a text view of GTK's inside each web view, 0 px big, to
/// read the key bindings it borrows from GTK. It could take the keyboard:
/// Tab off the page's last part went there and stayed (Tab types into it),
/// and never reached the top. It is kept out of the Tab order; WebKit hands
/// it keys itself, wherever the keyboard is.
fn keep_out_of_tab_order(page: &gtk4::Widget) {
    if !page.is::<webkit6::WebView>() {
        return;
    }
    let mut child = page.first_child();
    while let Some(c) = child {
        if c.is::<gtk4::TextView>() || c.is::<gtk4::Text>() {
            c.set_focusable(false);
            c.set_can_focus(false);
        }
        child = c.next_sibling();
    }
}

/// How this window was asked for.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    pub place: Option<Place>,
    /// The Settings page asked for (`--page`), by id.
    pub page: Option<&'static str>,
    pub targets: Vec<TokenTarget>,
    /// `store --detail`: the app the store opens on.
    pub detail: Option<pikko_appsrc::AppRef>,
    /// `made <id>`: the made app this window runs.
    pub made: Option<String>,
    /// Office: the kind of blank file to start (`pikko-app docs` and the
    /// other old words).
    pub new_kind: Option<Kind>,
    /// A framework app's flags as its backend read them (`clock --alarm`):
    /// its page hears them as `launch` in its `app_ready` answer.
    pub app: Option<Value>,
}

/// Everything one `pikko-app` process shares.
pub struct AppEnv {
    pub app: HostApp,
    /// The folder of the page, `pikko://app/<page>/` (the app's name; in test
    /// builds PIKKO_APP_TEST_PAGE may name another).
    pub page: String,
    pub backend: Rc<dyn AppBackend>,
    /// A framework app's own backend, which answers the calls in its
    /// namespaces; `None` for an app on the old path.
    pub framework: Option<Box<dyn DynApp>>,
    pub views: RefCell<ShellViews>,
    pub shared: Rc<AppShared>,
    pub roots: Roots,
    pub agent: AgentClient,
    pub windows: RefCell<Vec<Rc<AppWindow>>>,
    pub hidden: Cell<bool>,
    /// Everything this process has sent to its pages (kept only in test builds).
    pub events: Rc<EventLog>,
    /// The Settings page last asked for, by id.
    pub settings_page: Cell<Option<&'static str>>,
    /// The window that was active last: the menu bar holds the keyboard
    /// while an item is chosen, so no window is active then.
    last_active: RefCell<Weak<AppWindow>>,
    next_id: Cell<u32>,
}

impl AppEnv {
    pub fn new(
        app: HostApp,
        page: String,
        backend: Rc<dyn AppBackend>,
        framework: Option<Box<dyn DynApp>>,
        views: ShellViews,
        roots: Roots,
        agent: AgentClient,
    ) -> Rc<AppEnv> {
        Rc::new(AppEnv {
            app,
            page,
            backend,
            framework,
            views: RefCell::new(views),
            shared: Rc::new(AppShared::default()),
            roots,
            agent,
            windows: RefCell::new(Vec::new()),
            hidden: Cell::new(false),
            events: Rc::new(EventLog::default()),
            settings_page: Cell::new(None),
            last_active: RefCell::new(Weak::new()),
            next_id: Cell::new(1),
        })
    }

    /// Settings: show page `page` (a Settings page id) in every window. The
    /// page hears it as the `open_page` event, and a window that is not
    /// loaded (the app is hidden) gets it with its next `app_ready`.
    pub fn open_page(&self, page: &'static str) {
        self.settings_page.set(Some(page));
        let json = json!({ "event": "open_page", "data": { "page": page } }).to_string();
        for w in self.windows.borrow().iter() {
            w.handle().emit_tagged(page, &json);
        }
    }

    /// A new window, its view loading. It is shown when the page has loaded.
    pub fn open_window(self: &Rc<Self>, app: &gtk4::Application, launch: Launch) -> Rc<AppWindow> {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let (w, h) = self.app.default_size();
        let title = self
            .backend
            .window_title()
            .unwrap_or_else(|| self.app.title().to_owned());
        let tabs = self.top_tabs();
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title(title)
            .decorated(tabs.is_some())
            .default_width(w)
            .default_height(h)
            .build();
        let view = Rc::new(RefCell::new(None));
        // A framework app draws its own top when its manifest has `top_tabs`
        // (the registry has its icon then); its backend names the tabs.
        let top = tabs.zip(self.top_icon()).map(|(tabs, icon)| {
            let page = WindowHandle {
                window: window.downgrade(),
                view: view.clone(),
                events: self.events.clone(),
                tab: None,
            };
            Top::new(&window, icon, self.app.title(), tabs, page)
        });
        let stage = self.backend.stage(&window).map(|under| {
            let stage = gtk4::Overlay::new();
            stage.set_child(Some(&under));
            window.set_child(Some(&stage));
            stage
        });
        let contrast = contrast::follow(
            &window,
            WindowHandle {
                window: window.downgrade(),
                view: view.clone(),
                events: self.events.clone(),
                tab: None,
            },
        );
        if let Some(page) = launch.page {
            self.settings_page.set(Some(page));
        }
        let mut tokens = TokenTable::new();
        if let Some(p) = launch.place {
            tokens.issue(TokenTarget::Place(p.name().to_owned()));
        }
        for t in &launch.targets {
            tokens.issue(t.clone());
        }
        let page = self
            .backend
            .page_for(&launch)
            .unwrap_or_else(|| self.page.clone());
        let win = Rc::new(AppWindow {
            id,
            page,
            window,
            top,
            stage,
            contrast,
            view,
            state: RefCell::new(None),
            last_death: Cell::new(None),
            tokens: Rc::new(RefCell::new(tokens)),
            app_launch: RefCell::new(launch.app.clone()),
            opened: RefCell::new(launch.targets.clone()),
            launch,
            events: self.events.clone(),
            shown: Cell::new(false),
            page_ready: Cell::new(false),
            pending_open: RefCell::new(Vec::new()),
            tabs: RefCell::default(),
            pap: RefCell::new(None),
            dirty: Cell::new(0),
            close_asked: Cell::new(None),
            close_waits: Cell::new(false),
            force_close: Cell::new(false),
        });
        // The page owns the keyboard: whenever the window becomes active (or
        // Esc has moved focus off the page) focus goes back to the view.
        let weak = Rc::downgrade(&win);
        let env_weak = Rc::downgrade(self);
        win.window.connect_is_active_notify(move |w| {
            if w.is_active()
                && let Some(win) = weak.upgrade()
            {
                if let Some(env) = env_weak.upgrade() {
                    *env.last_active.borrow_mut() = Rc::downgrade(&win);
                }
                win.focus_page();
            }
        });
        let env = Rc::downgrade(self);
        let weak = Rc::downgrade(&win);
        win.window.connect_close_request(move |_| {
            if let (Some(env), Some(win)) = (env.upgrade(), weak.upgrade()) {
                // Office and Text editor: unsaved changes are the page's to ask
                // about. It is asked once; if it does not answer within a few
                // seconds (it is stuck) the window closes, as any would.
                if win.must_ask_before_closing(&env) {
                    return glib::Propagation::Stop;
                }
                win.release_view(false);
                env.windows.borrow_mut().retain(|w| !Rc::ptr_eq(w, &win));
                // Office: tabs the page didn't close itself ("Close without
                // saving" does). Text still kept for one is kept: a page that
                // is stuck, or has only just come back, asked nobody about it.
                let left = win.tabs.borrow_mut().close_all();
                for session in left {
                    env.backend.forget(session, true);
                }
                if env.app == AppId::Editor {
                    env.backend.forget(win.id, true);
                }
                // What was typed is kept; with no window left, so is the
                // rule that nothing nobody typed into stays.
                env.flush(env.windows.borrow().is_empty());
            }
            glib::Propagation::Proceed
        });
        self.windows.borrow_mut().push(win.clone());
        if !self.hidden.get() {
            win.attach_view(self);
        }
        win
    }

    /// The window an item chosen in the menu bar is for: the one that was
    /// active last, else the newest.
    fn menu_target(&self) -> Option<Rc<AppWindow>> {
        self.last_active
            .borrow()
            .upgrade()
            .filter(|w| self.windows.borrow().iter().any(|x| Rc::ptr_eq(x, w)))
            .or_else(|| self.windows.borrow().last().cloned())
    }

    /// An item of this app's menu was chosen in the menu bar. "New window" and
    /// the close items are the host's own; every other item goes to the page
    /// of the window it is for, as `{"event":"menu","data":{"item":…}}`,
    /// and the page does what the same key would do.
    pub fn menu_activate(self: &Rc<Self>, app: &gtk4::Application, item: &str) {
        match item {
            "file.new_window" => {
                self.set_hidden(false);
                self.open_window(app, Launch::default());
            }
            "file.close" | "file.close_window" => {
                if let Some(w) = self.menu_target() {
                    w.handle().close();
                }
            }
            _ => {
                if let Some(w) = self.menu_target() {
                    w.window.present();
                    w.handle()
                        .emit(&json!({"event": "menu", "data": {"item": item}}).to_string());
                }
            }
        }
    }

    /// A window is closing (`closing_last`: it was the last) or the app is
    /// being hidden (`false`): the backend keeps what was typed, a framework
    /// app's own backend included.
    /// The icon of the window's own top: a framework app's whose manifest
    /// has `top_tabs`. The compositor draws every other app's.
    fn top_icon(&self) -> Option<&'static [u8]> {
        match self.app {
            HostApp::Framework(entry) => entry.top_icon,
            HostApp::Legacy(_) => None,
        }
    }

    /// The tabs of the window's own top, which its backend names.
    fn top_tabs(&self) -> Option<&'static [&'static str]> {
        self.top_icon()?;
        self.framework.as_deref().map(|app| app.top_tabs())
    }

    fn flush(&self, closing_last: bool) {
        self.backend.flush(closing_last);
        if let Some(app) = &self.framework {
            app.flush(closing_last);
        }
    }

    /// The app is hidden (`true`): each window's view is destroyed, so the
    /// web process exits; or shown again (`false`): each view comes back and
    /// its page gets its kept state at `app_ready`.
    pub fn set_hidden(self: &Rc<Self>, hidden: bool) {
        if hidden && self.backend.keeps_pages() {
            self.backend.flush(false);
            return;
        }
        if self.hidden.replace(hidden) == hidden {
            return;
        }
        if hidden {
            self.flush(false);
        }
        let windows: Vec<_> = self.windows.borrow().clone();
        for w in windows {
            if hidden {
                w.release_view(true);
            } else {
                w.attach_view(self);
            }
        }
        if hidden {
            // Views that are gone hold no process; the next one starts a new one.
            self.views.borrow_mut().process_died();
        }
    }
}

pub struct AppWindow {
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))] // the test hooks list it
    pub id: u32,
    /// The folder of this window's page: the app's own, or the one its
    /// backend chose for how the window was launched (the Viewer's PDF page).
    page: String,
    pub window: gtk4::ApplicationWindow,
    /// The top the window draws itself, for an app that asks for one.
    pub top: Option<Top>,
    /// Holds what the app draws under its page, for one that does.
    stage: Option<gtk4::Overlay>,
    /// Kept for its signal: it tells the page when high contrast changes.
    contrast: Option<gio::Settings>,
    view: Rc<RefCell<Option<webkit6::WebView>>>,
    /// What the page last kept (`app_save_state`).
    state: RefCell<Option<String>>,
    pub tokens: Rc<RefCell<TokenTable<TokenTarget>>>,
    #[allow(dead_code)] // read by the test hooks, and by Files (Task 10)
    pub launch: Launch,
    events: Rc<EventLog>,
    shown: Cell<bool>,
    /// Office, Text editor and the framework apps with flags: the page is
    /// listening for events (its first `office_dirty`, `editor_…` call, or
    /// call to the app's own namespaces, since its `app_ready`).
    pub page_ready: Cell<bool>,
    /// A framework app's launch (what its backend made of its flags), until
    /// the page hears of it: with its `app_ready`, or as a second launch.
    pub app_launch: RefCell<Option<Value>>,
    /// Calendar: files it was opened with that aren't imported yet.
    opened: RefCell<Vec<TokenTarget>>,
    /// Office: files asked for (a second launch) while the page could not hear
    /// them; its first `office_dirty` (it is listening) gets them.
    pending_open: RefCell<Vec<Value>>,
    /// Office: the editor each tab is bound to (the first it called) and its
    /// session.
    tabs: RefCell<office::Tabs>,
    /// The window's PAP tree (F14), made on the page's first PAP call. Office's
    /// holds its own page's tree and each tab editor's, each in its own part.
    pap: RefCell<Option<PapSurface>>,
    /// Office: how many tabs have unsaved changes (what the page last said).
    dirty: Cell<u8>,
    /// Office and Text editor: when the window was last asked to close with
    /// unsaved changes and the page was asked what to do.
    close_asked: Cell<Option<std::time::Instant>>,
    /// The window was asked to close while no page could ask about it.
    close_waits: Cell<bool>,
    /// Office: the page has answered; close without asking again.
    force_close: Cell<bool>,
    /// When the page's web process last died (a second death within
    /// [`CRASH_LOOP_WINDOW`] shows the error page instead of reloading).
    last_death: Cell<Option<std::time::Instant>>,
}

/// Two web-process deaths within this show the error page, not another reload.
const CRASH_LOOP_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a page has to answer a close request when something is unsaved.
const CLOSE_ASK_PATIENCE: std::time::Duration = std::time::Duration::from_secs(4);

/// How long a page that isn't there yet has to come and ask.
const PAGE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(15);

impl AppWindow {
    pub fn handle(&self) -> WindowHandle {
        WindowHandle {
            window: self.window.downgrade(),
            view: self.view.clone(),
            events: self.events.clone(),
            tab: None,
        }
    }

    pub fn has_view(&self) -> bool {
        self.view.borrow().is_some()
    }

    /// With unsaved tabs (Office) and a page that can answer, or a backend
    /// that has something to ask about: asks the page (the `close_requested`
    /// event), once there is one, and says the window should stay open.
    fn must_ask_before_closing(self: &Rc<Self>, env: &Rc<AppEnv>) -> bool {
        let page = self.page_ready.get() && self.has_view();
        let asks = env.backend.unsaved(self.id) || (page && self.dirty.get() > 0);
        if self.force_close.get() || !asks {
            return false;
        }
        let patience = if page {
            CLOSE_ASK_PATIENCE
        } else {
            PAGE_PATIENCE
        };
        let before = self.close_asked.get();
        if before.is_some_and(|t| t.elapsed() > patience) {
            return false;
        }
        if page {
            self.ask_to_close();
        } else {
            self.close_waits.set(true);
            self.close_asked
                .set(before.or_else(|| Some(std::time::Instant::now())));
            env.set_hidden(false);
            self.window.present();
        }
        true
    }

    fn ask_to_close(&self) {
        self.close_asked.set(Some(std::time::Instant::now()));
        self.window.present();
        self.handle().emit(
            &json!({"event": "close_requested", "data": {"unsaved": self.dirty.get()}}).to_string(),
        );
    }

    /// Office: a second launch asked for these files (or a blank one). The
    /// page opens them as tabs, or shows the tab that has them; a page that
    /// cannot hear yet gets them with its `app_ready`.
    pub fn office_forward(&self, launch: &Launch) {
        let view = office::launch_view(launch, &mut self.tokens.borrow_mut());
        if self.page_ready.get() && self.has_view() {
            self.handle()
                .emit(&json!({"event": "office_open", "data": view}).to_string());
        } else {
            self.pending_open.borrow_mut().push(view);
        }
    }

    /// A framework app was launched again with flags (`clock --alarm 7`),
    /// read by its backend into `launch`. A page that listens hears of it
    /// from the backend now; one that can't hear yet gets it with its
    /// `app_ready`, or when it begins to listen.
    pub fn launched_again(&self, env: &AppEnv, launch: Value) {
        match &env.framework {
            Some(app) if self.page_ready.get() && self.has_view() => {
                app.launched_again(launch, &self.app_ctx());
            }
            _ => *self.app_launch.borrow_mut() = Some(launch),
        }
    }

    /// Calendar: a second launch brought these files. A page that starts asks for them itself.
    pub fn open_files(&self, files: Vec<TokenTarget>) {
        if !files.is_empty() {
            self.opened.borrow_mut().extend(files);
            self.handle()
                .emit(&json!(CalendarNews::CalendarOpened).to_string());
        }
    }

    /// What a framework app's backend is handed with a call from this window.
    pub fn app_ctx(&self) -> plutos_app::AppCtx {
        crate::framework::page_ctx(self)
    }

    /// Shows `what` in the window: below its own top, if it draws one.
    fn set_content(&self, what: Option<&gtk4::Widget>) {
        if let Some(page) = what {
            keep_out_of_tab_order(page);
        }
        if let Some(stage) = &self.stage {
            if let Some(old) = stage
                .last_child()
                .filter(|w| Some(w) != stage.child().as_ref())
            {
                stage.remove_overlay(&old);
            }
            if let Some(new) = what {
                stage.add_overlay(new);
            }
            return;
        }
        match &self.top {
            Some(top) => top.set_page(what),
            None => self.window.set_child(what),
        }
    }

    /// Where the page starts in the window (px).
    fn page_origin(&self) -> (i32, i32) {
        (0, self.top.as_ref().map_or(0, Top::height))
    }

    pub fn focus_page(&self) {
        if let Some(v) = self.view.borrow().as_ref() {
            v.grab_focus();
        }
    }

    /// Makes the page's view (a new one after the app was hidden) and loads it.
    fn attach_view(self: &Rc<Self>, env: &Rc<AppEnv>) {
        if self.has_view() {
            return;
        }
        let prefix = scheme::app_prefix(&self.page);
        self.page_ready.set(false);
        let frames = env.backend.framed_pages().iter();
        let web = env.views.borrow_mut().create_with_frames(
            prefix.clone(),
            frames.map(|page| scheme::app_prefix(page)).collect(),
        );
        let weak_env = Rc::downgrade(env);
        let weak_win = Rc::downgrade(self);
        bridge_attach_raw(
            &web,
            Rc::new(move |raw| {
                let weak_env = weak_env.clone();
                let weak_win = weak_win.clone();
                async move {
                    match (raw, weak_env.upgrade(), weak_win.upgrade()) {
                        (Some(raw), Some(env), Some(win)) => {
                            handle_message(&env, &win, env.app, &raw).await
                        }
                        (None, ..) => refused_with(0, "I didn't understand that request.".into()),
                        _ => Reply::err(0, GONE.to_owned()),
                    }
                }
                .boxed_local()
            }),
        );
        let weak = Rc::downgrade(self);
        web.connect_load_changed(move |v, event| {
            if event == webkit6::LoadEvent::Finished
                && let Some(win) = weak.upgrade()
            {
                // First time only: a page that comes back after the app was
                // hidden does not raise a window the person put away.
                if !win.shown.replace(true) {
                    win.window.present();
                }
                v.grab_focus();
            }
        });
        // The web process died: a new view loads the page again, and its
        // `app_ready` gets the kept state back. A second death within 30 s
        // shows an error card with Reload instead of looping.
        let weak = Rc::downgrade(self);
        let weak_env = Rc::downgrade(env);
        web.connect_web_process_terminated(move |_, reason| {
            let (Some(win), Some(env)) = (weak.upgrade(), weak_env.upgrade()) else {
                return;
            };
            // Hiding ends the web process on purpose (`release_view(true)`):
            // that is not a crash, and a hidden app keeps no view.
            if reason == webkit6::WebProcessTerminationReason::TerminatedByApi || env.hidden.get() {
                return;
            }
            let now = std::time::Instant::now();
            let looping = win
                .last_death
                .replace(Some(now))
                .is_some_and(|t| now.saturating_duration_since(t) < CRASH_LOOP_WINDOW);
            eprintln!("pikko-app: the web process died ({reason:?}); looping: {looping}");
            // Not inside the dying view's own signal.
            glib::idle_add_local_once(move || {
                win.release_view(false);
                env.views.borrow_mut().process_died();
                if looping {
                    win.show_crash_card(&env);
                } else {
                    win.attach_view(&env);
                }
            });
        });
        let page = env
            .backend
            .start_page()
            .unwrap_or_else(|| "index.html".to_owned());
        web.load_uri(&format!("{prefix}{page}"));
        self.set_content(Some(web.upcast_ref()));
        *self.view.borrow_mut() = Some(web);
    }

    /// The card shown after repeated web-process deaths: what happened and a
    /// Reload button, which clears the count and makes the view again.
    fn show_crash_card(self: &Rc<Self>, env: &Rc<AppEnv>) {
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        card.add_css_class("stopped");
        card.set_valign(gtk4::Align::Center);
        card.set_halign(gtk4::Align::Center);
        let title = gtk4::Label::new(Some("This app stopped working"));
        title.add_css_class("title-2");
        // Only an app that keeps unsaved text can say so; for the rest, what
        // was saved is all that is certain.
        let body = gtk4::Label::new(Some(if env.backend.keeps_unsaved_work() {
            "Its page crashed twice in a row. Your work is kept."
        } else {
            "Its page crashed twice in a row. Anything you saved is safe."
        }));
        let reload = gtk4::Button::with_label("Reload");
        reload.set_halign(gtk4::Align::Center);
        card.append(&title);
        card.append(&body);
        card.append(&reload);
        let weak = Rc::downgrade(self);
        let weak_env = Rc::downgrade(env);
        reload.connect_clicked(move |_| {
            if let (Some(win), Some(env)) = (weak.upgrade(), weak_env.upgrade()) {
                win.last_death.set(None);
                win.set_content(None);
                win.attach_view(&env);
            }
        });
        self.set_content(Some(card.upcast_ref()));
        self.window.present();
        reload.grab_focus();
    }

    /// Destroys the view; the window stays. `terminate`: every view of the
    /// app is going (the app is hidden), so the shared web process is ended
    /// now instead of when the last view's last reference is dropped.
    fn release_view(self: &Rc<Self>, terminate: bool) {
        self.page_ready.set(false);
        // The page's tree goes with its view (closed, crashed, or the app
        // hidden): the window's scene goes, and the helper drops the
        // window's tree and reads the window through AT-SPI again. A new
        // view's page opens a new surface and sends a fresh snapshot.
        // In use right now (a page message being handled): taken as soon
        // as it is free, unless a new view has come by then (its page uses
        // the surface and snapshots afresh).
        if let Ok(mut pap) = self.pap.try_borrow_mut() {
            pap.take();
        } else {
            let weak = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(win) = weak.upgrade()
                    && win.view.borrow().is_none()
                    && let Ok(mut pap) = win.pap.try_borrow_mut()
                {
                    pap.take();
                }
            });
        }
        self.set_content(None);
        if let Some(v) = self.view.borrow_mut().take()
            && terminate
        {
            v.terminate_web_process();
        }
    }
}

/// How often a window's PAP surface ends what has run out of time (invokes
/// never answered, results waiting for a change that never came, a change
/// never finished), while it has any.
const PAP_TICK: std::time::Duration = std::time::Duration::from_millis(250);

/// Runs `f` on the window's PAP surface, made on first use. Its frames go
/// to the helper through the window's ring (`pap::wayland`; while nobody
/// reads it there are none, and the page is not observed); events for a
/// page (invokes, observed) go to that page (an Office tab's to its editor).
/// A document a page names is a token this window issued for a file.
fn with_pap<R>(env: &AppEnv, win: &Rc<AppWindow>, f: impl FnOnce(&mut PapSurface) -> R) -> R {
    let mut slot = win.pap.borrow_mut();
    let surface = slot.get_or_insert_with(|| {
        let name = env.app.pap_name();
        let view = win.view.clone();
        let carrier = WaylandCarrier::new(&name, &win.window, move || {
            view.try_borrow().ok().and_then(|v| v.clone())
        });
        let surface = if env.app == AppId::Office {
            PapSurface::with_tabs(&name, carrier, MAX_OFFICE_TABS)
        } else {
            PapSurface::new(&name, carrier)
        };
        let handle = win.handle();
        surface.set_page_sink(move |source, json| {
            handle
                .for_tab(office::tab_of_pap_source(source))
                .emit_tagged("pap", json);
        });
        let tokens = win.tokens.clone();
        surface.set_documents(move |token| match tokens.borrow().get(token) {
            Some(TokenTarget::Path(p)) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        });
        // A timer only while something waits on time (an invoke, a result, a
        // split change): the surface asks for it, and its tick says when to
        // stop. An idle window never wakes.
        let weak = Rc::downgrade(win);
        surface.set_wake(move || {
            let weak = weak.clone();
            glib::timeout_add_local(PAP_TICK, move || {
                let Some(win) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let more = match win.pap.try_borrow() {
                    Ok(slot) => slot.as_ref().is_some_and(PapSurface::tick),
                    // In use right now: try again on the next tick.
                    Err(_) => true,
                };
                if more {
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });
        });
        surface
    });
    // The helper reads a window's places from the window's corner, and the
    // page gives its own from the page's.
    surface.set_origin(win.page_origin());
    f(surface)
}

/// One message from a page of `win`, as app `as_app`: a framework app's
/// goes through its route ([`framework::handle`]), any other's through
/// decode, the app's permissions and the handler. A refused message is
/// counted and replies `{err}`. The test hooks' `CallAs` uses this same path.
pub async fn handle_message(
    env: &Rc<AppEnv>,
    win: &Rc<AppWindow>,
    as_app: HostApp,
    raw: &str,
) -> Reply {
    let app = match as_app {
        HostApp::Framework(entry) => return framework::handle(env, win, entry, raw).await,
        HostApp::Legacy(app) => app,
    };
    let AppEnvelope { id, body, tab } = match framework::decode_legacy(app, raw) {
        Ok(e) => e,
        Err(e) => {
            glib::g_debug!("pikko-app", "refused: {e}");
            return refused_with(view::id_of(raw), e.words());
        }
    };
    match body {
        AppCall::OfficeDirty { count } => {
            // Only the page itself (Home's side), never a tab's editor.
            if tab.is_some() {
                return Reply::err(id, "This tab can't do that.".to_owned());
            }
            win.dirty.set(count);
            // Its first one says the page is listening: what a second launch
            // asked for while it was starting comes now.
            if !win.page_ready.replace(true) {
                let waiting: Vec<Value> = win.pending_open.borrow_mut().drain(..).collect();
                for view in waiting {
                    win.handle()
                        .emit(&json!({"event": "office_open", "data": view}).to_string());
                }
            }
            // The page has decided (or the count changed): a close asked
            // about before is asked about afresh.
            win.close_asked.set(None);
            Reply::ok(id, Value::Null)
        }
        AppCall::OfficeTabClosed {
            tab: closed,
            keep_draft,
        } => {
            // As above: only the page itself.
            if tab.is_some() {
                return Reply::err(id, "This tab can't do that.".to_owned());
            }
            let session = win.tabs.borrow_mut().close(closed);
            if let Some(session) = session {
                env.backend.forget(session, keep_draft);
            }
            Reply::ok(id, Value::Null)
        }
        // The host's own calls, the same for every app.
        body if matches!(body.namespace(), AppNs::App | AppNs::Pap) => {
            shared_call(env, win, id, body, tab).await
        }
        other => {
            // Text editor's page is there, and answers a close with a call.
            if env.app == AppId::Editor {
                win.page_ready.set(true);
                win.close_asked.set(None);
                if win.close_waits.take() && env.backend.unsaved(win.id) {
                    win.ask_to_close();
                }
            }
            // Office: every call has a tab or is Home's; a tab is held to the
            // one editor it first used, and has a session of its own.
            let mut session = win.id;
            let mut handle = win.handle();
            if env.app == AppId::Office {
                let allowed = win.tabs.borrow_mut().session_of(win.id, tab, &other);
                session = match allowed {
                    Ok(session) => session,
                    Err(why) => return Reply::err(id, why.to_owned()),
                };
                handle = handle.for_tab(tab);
            }
            let launch = match other {
                AppCall::CalendarOpened => win.opened.take(),
                _ => win.launch.targets.clone(),
            };
            let ctx = AppCtx {
                window: handle,
                win_id: session,
                tokens: win.tokens.clone(),
                shared: env.shared.clone(),
                // Home, plus the drives and network folders that are open now.
                roots: env.roots.with_drives(env.shared.drives.borrow().clone()),
                agent: env.agent.clone(),
                launch,
            };
            match env.backend.handle(other, &ctx).await {
                Ok(value) => Reply::ok(id, value),
                Err(message) => Reply::err(id, message),
            }
        }
    }
}

/// The calls the host answers itself for every app, `app_*` and `pap_*`;
/// both paths come here. A framework app's `app_ready` gets its kept state
/// only.
pub async fn shared_call(
    env: &Rc<AppEnv>,
    win: &Rc<AppWindow>,
    id: u32,
    body: AppCall,
    tab: Option<u8>,
) -> Reply {
    match body {
        AppCall::AppReady => {
            let mut reply = json!({ "state": win.state.borrow().clone() });
            // The contrast, each time a page starts (a page made anew after
            // the app was hidden or stopped too, and each Office tab's
            // editor). A page listens from its start (`startApp`), so it
            // hears this one before it can hear others.
            contrast::tell(win.contrast.as_ref(), &win.handle().for_tab(tab));
            // A framework app's page gets its kept state, and how it was
            // launched when it takes flags; its backend looks up now what its
            // answers need.
            if let HostApp::Framework(entry) = env.app {
                if let Some(app) = &env.framework {
                    app.starting();
                }
                // Once: a page that starts again doesn't hear it anew. It
                // can't hear events yet; its first call to the app's own
                // namespaces says when it can.
                if let Some(parse) = entry.launch {
                    let launch = win.app_launch.take().or_else(|| parse(&[]).ok());
                    reply["launch"] = launch.unwrap_or(Value::Null);
                    win.page_ready.set(false);
                }
                return Reply::ok(id, reply);
            }
            // Files also learns how its window was asked for (--place, a
            // folder argument), as tokens and words, never paths.
            if env.app == AppId::Files {
                env.backend.starting(&env.shared);
                let roots = env.roots.with_drives(env.shared.drives.borrow().clone());
                reply["launch"] =
                    crate::apps::files::launch_view(&win.launch, &roots, &win.tokens).await;
            }
            // The store learns which app's page it opens on (`--detail`): a
            // source word and an id that `AppRef::parse` already passed.
            if env.app == AppId::Store {
                reply["launch"] = json!({ "detail": win.launch.detail });
            }
            // Docs, Sheets and Slides learn the file they were asked to open (a command-line
            // argument or Files' hand-off) as a token, never a path. The
            // token is checked against the roots when `docs_open` resolves it.
            // (They run inside Office's tabs now; the Office page hands each
            // its own file, so this serves only a process built to run one.)
            if matches!(
                env.app.legacy(),
                Some(AppId::Docs | AppId::Sheets | AppId::Slides)
            ) {
                let open: Vec<String> = win
                    .launch
                    .targets
                    .iter()
                    .filter(|t| matches!(t, TokenTarget::Path(_)))
                    .take(1)
                    .map(|t| win.tokens.borrow_mut().issue(t.clone()))
                    .collect();
                reply["launch"] = json!({ "open": open });
            }
            // Office learns the files it was asked to open (tokens, kinds,
            // names) and what a second launch asked for while it was away.
            if env.app == AppId::Office {
                // The page cannot hear events yet: it says so with its first
                // `office_dirty`, and what was asked for in between comes then.
                reply["launch"] = office::launch_view(&win.launch, &mut win.tokens.borrow_mut());
                win.page_ready.set(false);
            }
            // Settings learns which page it was asked to open on, by id (a
            // page asked for since then, while this view was released, wins).
            if env.app == AppId::Settings {
                reply["launch"] = json!({ "page": env.settings_page.get() });
            }
            Reply::ok(id, reply)
        }
        AppCall::AppSetTitle { title } => {
            win.window.set_title(Some(&title));
            Reply::ok(id, Value::Null)
        }
        AppCall::AppSetTab { tab: shown } => {
            let marked = match &win.top {
                Some(top) => top.mark(shown),
                None => Err(NO_TABS),
            };
            match marked {
                Ok(()) => Reply::ok(id, Value::Null),
                Err(why) => Reply::err(id, why.to_owned()),
            }
        }
        AppCall::AppRequestClose => {
            // Office: the page has asked the person and the answer is to go.
            if env.app == AppId::Office && tab.is_none() {
                win.force_close.set(true);
            }
            win.handle().close();
            Reply::ok(id, Value::Null)
        }
        AppCall::AppSaveState { state } => {
            *win.state.borrow_mut() = Some(state);
            Reply::ok(id, Value::Null)
        }
        // PAP (F14): a page's tree, checked and encoded by its surface. An
        // Office tab's calls go to its own part of the window's tree, whatever
        // editor it is bound to.
        AppCall::PapOpen { token } => {
            let source = office::pap_source(tab);
            match with_pap(env, win, |s| s.source_open(source, &token)) {
                Ok(on) => Reply::ok(id, json!({ "on": on })),
                Err(e) => Reply::err(id, e.words()),
            }
        }
        AppCall::PapClose => {
            let source = office::pap_source(tab);
            with_pap(env, win, |s| s.source_close(source));
            Reply::ok(id, Value::Null)
        }
        AppCall::PapFrame { frame } => {
            let source = office::pap_source(tab);
            match with_pap(env, win, |s| s.source_frame(source, frame)) {
                Ok(()) => Reply::ok(id, Value::Null),
                Err(e) => {
                    glib::g_debug!("pikko-app", "pap frame refused: {e}");
                    Reply::err(id, e.words())
                }
            }
        }
        AppCall::PapResult { result } => {
            let source = office::pap_source(tab);
            with_pap(env, win, |s| s.source_result(source, result));
            Reply::ok(id, Value::Null)
        }
        // Only `App` and `Pap` calls come here.
        _ => Reply::err(id, "This app can't do that.".to_owned()),
    }
}
