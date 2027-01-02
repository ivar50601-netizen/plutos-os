//! The browser's windows: the chrome (a Plutos web app, `pikko://app/browser/`)
//! fills each, and the front tab's page view sits over the chrome's page area.
//!
//! The chrome's calls arrive through [`crate::bridge`]; the browser tells the
//! chrome what changed with one event, `browser_state`, and a few others
//! (`browser_first_run`, `browser_update`, `browser_resend`,
//! `browser_save_offer`, `browser_key`).
//!
//! "No sandbox, no web pages", in two steps. First, before any web view
//! exists, the application runs `--doctor`'s check in a child process
//! ([`doctor::probe_in_child`]): when Ubuntu's user-namespace limit blocks
//! bubblewrap, WebKit aborts the whole process instead of running without
//! the sandbox, so only a child can find that out. If the child dies or says
//! anything but "on", every window is plain GTK with the refusal and no web
//! view at all. Then each window loads `about:blank` in a check view of its
//! pages' own context, session and settings, and probes every web process
//! below it as `--doctor` does ([`doctor::probe_all`]). Until that says the
//! sandbox is on, no page loads (an address typed meanwhile waits); if it is
//! off, the pages' context and session are let go, no page view is ever
//! made, and the chrome shows the refusal.
//!
//! One process draws every window: the ordinary one, which keeps its tabs,
//! history and site settings in the profile, and any number of private
//! windows (Task 45e), each with a throwaway session of its own, no stores,
//! the app id `org.pikkoos.Browser.Private` and a locked title. A second
//! launch hands its command line to the running browser:
//! `pikko-browser [--private-window] [ADDRESS]`.
//!
//! Task 45g: an ordinary window is a PAP provider ([`crate::pap`]): its
//! chrome and its front tab's page, as one tree over the window's ring. A
//! private window and a web app's never are.
//!
//! A ready-made web app (`pikko-browser --web-app ID`, [`crate::webapp`]) is
//! a process of its own with one ordinary window and its own profile: the
//! chrome shows the app's name and the real site instead of an address bar,
//! and the calls that window has no button for are refused here too.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::OsString;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use pikko_app_bridge::{
    AppCall, AppId, BookmarkItem, BrowserState, BrowserTools, BrowserUpdate, MAX_TITLE_CHARS,
    MenuItem, Popover, TabOp, WebAppView, browser_state_event,
};
use pikko_browser_core::tabs::TabId;
use pikko_browser_core::zoom::ZoomStore;
use pikko_browser_core::{Origin, Profile};
use pikko_web_host::scheme::{self, Dynamic};
use pikko_web_host::view::{self, ShellViews};
use pikko_webapps::ready::ReadyApp;
use serde_json::{Value, json};
use webkit6::prelude::*;
use webkit6::{LoadEvent, WebView};

use crate::bridge::{
    self, CHECKING, Chrome, Command, NOT_UNDERSTOOD, OPEN_FIREFOX, REFUSED, REFUSED_WHY,
};
use crate::compat::{self, FirefoxError};
use crate::fill::{FillNote, PageFill, SharedKeyring};
use crate::passwords::{SecretServiceKeyring, WindowKind, save_offer_event};
use crate::permissions::SitePermissions;
use crate::restore::{self, Updates};
use crate::tabs::{Keep, PageHost, PageTabs};
use crate::views::PageViews;
use crate::{
    Opening, PageGate, assets, doctor, downloads, filters, find, pap, permissions, popover,
    private, reader, sites, verbs, webapp,
};

const TITLE: &str = "Plutos Browser";

/// A test hook's value: always `None` in a build without test hooks.
fn test_hook(name: &str) -> Option<OsString> {
    if cfg!(feature = "test-hooks") {
        std::env::var_os(name)
    } else {
        None
    }
}

/// How long the start-up check waits for its web process.
const CHECK_WAIT: Duration = Duration::from_secs(20);

/// Test hooks only: `PIKKO_BROWSER_TEST_SANDBOX=off` makes the window's own
/// check say the sandbox is off (the check itself still runs), without
/// breaking the sandbox.
fn sandbox_off_by_test_hook() -> bool {
    test_hook("PIKKO_BROWSER_TEST_SANDBOX").is_some_and(|v| v == "off")
}

/// Test hooks only: `PIKKO_BROWSER_TEST_CHECK_DELAY_MS` holds the window's
/// own check that long, so a test can type while it runs.
fn check_delay_by_test_hook() -> Duration {
    test_hook("PIKKO_BROWSER_TEST_CHECK_DELAY_MS")
        .and_then(|v| v.to_str()?.parse().ok())
        .map_or(Duration::ZERO, Duration::from_millis)
}

/// Where the page gate stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// The start-up check is running (or the tracker list is still being
    /// put on): nothing loads yet.
    Checking,
    Open,
    Refused,
}

thread_local! {
    /// Every window of this process (they are dropped when they close).
    static WINDOWS: RefCell<Vec<Rc<Browser>>> = const { RefCell::new(Vec::new()) };
    /// The probe child said the sandbox can't start: every window is the
    /// plain refusal.
    static REFUSED_AT_START: Cell<bool> = const { Cell::new(false) };
    /// The test hooks' bus object is on the first window.
    #[cfg(feature = "test-hooks")]
    static HOOKS_ON: Cell<bool> = const { Cell::new(false) };
}

/// The ordinary window, if one is open.
fn ordinary() -> Option<Rc<Browser>> {
    WINDOWS.with(|w| w.borrow().iter().find(|b| !b.private).cloned())
}

/// One browser window.
pub struct Browser {
    pub window: gtk4::ApplicationWindow,
    pub chrome: WebView,
    /// The chrome's context and session (pikko-web-host's): the chrome and
    /// the popover, never a page.
    pub chrome_views: RefCell<ShellViews>,
    /// Places the front page and the popover over the chrome.
    pub area: crate::area::PageArea,
    app: glib::WeakRef<gtk4::Application>,
    private: bool,
    /// The ready-made web app this window is, if it is one.
    web_app: Option<&'static ReadyApp>,
    /// A web app's notifications.
    pub notices: webapp::Notices,
    /// Why the last link out of a web app couldn't be opened.
    link_problem: RefCell<Option<String>>,
    profile: Profile,
    /// The pages' context and session; `None` when pages are refused.
    pages: RefCell<Option<Rc<PageViews>>>,
    gate: Cell<Gate>,
    /// What was typed in the address bar while the check ran.
    pending: RefCell<Option<String>>,
    /// The address the window was opened for (the command line).
    start_url: RefCell<Option<String>>,
    /// Made only once the check has said the sandbox is on.
    tabs: OnceCell<Rc<PageTabs>>,
    /// The chrome's events, to its view and (test hooks) to the rig.
    events: Rc<Chrome>,
    /// Check views made (test hooks report it).
    check_views: Cell<u32>,
    shown: Cell<bool>,
    chrome_ready: Cell<bool>,
    emit_pending: Cell<bool>,
    // Task 45d.
    pub zoom: Option<ZoomStore>,
    pub downloads: downloads::DownloadList,
    pub find: find::Find,
    pub permissions: SitePermissions,
    pub reader: reader::Reader,
    pub popover: popover::PopoverView,
    pub popover_kind: Cell<Option<Popover>>,
    /// The last `browser_state` sent (test hooks read it).
    pub last_state: RefCell<String>,
    /// The site of the page the front tab last left (a download it led to
    /// is named by it).
    departed: RefCell<Option<Origin>>,
    // Task 45i (ordinary windows only).
    keyring: Option<SharedKeyring>,
    /// Each tab view's saved-password helper.
    fills: RefCell<Vec<(WebView, Rc<PageFill>)>>,
    // Task 45c.
    updates: RefCell<Option<Rc<Updates>>>,
    /// Task 45g: the window's PAP provider (ordinary windows only).
    pap: OnceCell<Rc<pap::WindowPap>>,
}

/// The browser application (`org.pikkoos.Browser`), or a ready-made web
/// app's (`org.pikkoos.WebApp.<part>`). A second launch hands its command
/// line to the running one; a web app's then only comes to the front.
pub fn build(web_app: Option<&'static ReadyApp>) -> gtk4::Application {
    let id = web_app.map_or_else(|| AppId::Browser.app_id().to_owned(), ReadyApp::app_id);
    let app = gtk4::Application::builder()
        .application_id(id)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    app.connect_startup(move |app| {
        // Before any web view: the sandbox check in a child, which WebKit
        // may abort without taking this process with it.
        let report = doctor::probe_in_child();
        if PageGate::from(&report) == PageGate::Refuse {
            glib::g_warning!(
                "pikko-browser",
                "the web sandbox can't start, so no page will load: {report:?}"
            );
            REFUSED_AT_START.with(|r| r.set(true));
        }
        let action = gio::SimpleAction::new("new-private-window", None);
        let a = app.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(app) = a.upgrade() {
                private::open_private_window(&app);
            }
        });
        // A web app has no private window; its notifications' clicks come
        // back through an action.
        if web_app.is_none() {
            app.add_action(&action);
        } else {
            let click =
                gio::SimpleAction::new(webapp::NOTICE_ACTION, Some(glib::VariantTy::UINT64));
            click.connect_activate(|_, number| {
                if let Some(number) = number.and_then(|n| n.get::<u64>())
                    && let Some(b) = ordinary()
                {
                    b.notices.clicked(&b, number);
                }
            });
            app.add_action(&click);
        }
    });
    app.connect_shutdown(|_| filters::forget_run_only());

    app.connect_command_line(move |app, cmd| {
        if let Some(web) = web_app {
            match app.windows().first() {
                Some(w) => w.present(),
                None if REFUSED_AT_START.with(Cell::get) => {
                    plain_refusal(app, false, Some(web));
                }
                None => {
                    open(app, false, None, Some(web));
                }
            }
            return glib::ExitCode::SUCCESS;
        }
        let args: Vec<String> = cmd
            .arguments()
            .into_iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let Opening { private, url } = crate::parse_args(&args);
        if REFUSED_AT_START.with(Cell::get) {
            match app.windows().first() {
                Some(w) => w.present(),
                None => {
                    plain_refusal(app, private, None);
                }
            }
            return glib::ExitCode::SUCCESS;
        }
        if private {
            private::open_private_window_at(app, url.as_deref());
        } else if let Some(b) = ordinary() {
            if let Some(url) = url {
                b.open_from_outside(&url);
            }
            b.window.present();
        } else {
            open_window(app, false, url.as_deref());
        }
        glib::ExitCode::SUCCESS
    });
    app
}

/// Opens a window: the ordinary one, or a private one. Returns its GTK
/// window (the [`Browser`] lives until the window closes).
pub fn open_window(
    app: &gtk4::Application,
    private: bool,
    url: Option<&str>,
) -> gtk4::ApplicationWindow {
    open(app, private, url, None)
}

/// [`open_window`], or a ready-made web app's window.
fn open(
    app: &gtk4::Application,
    private: bool,
    url: Option<&str>,
    web_app: Option<&'static ReadyApp>,
) -> gtk4::ApplicationWindow {
    if REFUSED_AT_START.with(Cell::get) {
        return plain_refusal(app, private, web_app);
    }
    if private && !private::on_wayland() {
        eprintln!("pikko-browser: a private window needs a Wayland session");
        return plain_refusal(app, true, None);
    }
    let views = match ShellViews::new() {
        Ok(v) => v,
        // pikko-web-host has logged why (an inspector variable is set).
        Err(_) => std::process::exit(1),
    };
    let dynamic: Dynamic = Rc::new(|_| None);
    scheme::register_with_csp(views.context(), assets::ASSETS, dynamic, scheme::CSP);
    let b = Browser::new(app, views, private, url, web_app);
    let window = b.window.clone();
    WINDOWS.with(|w| w.borrow_mut().push(b.clone()));
    let gone = Rc::downgrade(&b);
    window.connect_destroy(move |_| {
        if let Some(b) = gone.upgrade() {
            WINDOWS.with(|w| w.borrow_mut().retain(|x| !Rc::ptr_eq(x, &b)));
        }
    });
    #[cfg(feature = "test-hooks")]
    if !HOOKS_ON.with(Cell::get)
        && let Some(conn) = app.dbus_connection()
    {
        HOOKS_ON.with(|h| h.set(true));
        if let Err(e) = crate::test_hooks::register(&b, &conn) {
            glib::g_warning!("pikko-browser", "test hooks: {e}");
        }
    }
    if private && cfg!(feature = "test-hooks") {
        eprintln!("pikko-browser: private window up");
    }
    window
}

/// The [`PageHost`] of a window's tabs.
struct Host(Weak<Browser>);

impl PageHost for Host {
    fn add(&self, id: TabId, view: &WebView) {
        if let Some(b) = self.0.upgrade() {
            b.page_added(id, view);
        }
    }

    fn remove(&self, view: &WebView) {
        if let Some(b) = self.0.upgrade() {
            if let Some(p) = b.pap.get() {
                p.forget(view);
            }
            b.area.forget(view);
            // Its saved-password helper goes with the view.
            b.fills.borrow_mut().retain(|(v, _)| v != view);
        }
    }

    fn show(&self, view: &WebView) {
        let Some(b) = self.0.upgrade() else { return };
        // The front tab changes: the bars and menus were for the old one.
        if b.area.shown().as_ref() != Some(view.upcast_ref::<gtk4::Widget>()) {
            find::close(&b);
            permissions::page_left(&b);
            popover::close(&b);
            b.emit_raw(&save_offer_event(None));
            b.emit_raw(r#"{"event":"browser_key","data":{"offered":false}}"#);
        }
        b.area.show(view);
        b.area.set_blank(b.is_blank());
        if let Some(p) = b.pap.get() {
            p.set_front(Some(view));
        }
        b.changed();
    }

    fn changed(&self) {
        if let Some(b) = self.0.upgrade() {
            b.changed();
        }
    }

    fn event(&self, name: &str, data: Value) {
        if let Some(b) = self.0.upgrade() {
            b.events.emit(name, data);
        }
    }
}

impl Browser {
    fn new(
        app: &gtk4::Application,
        mut views: ShellViews,
        private: bool,
        url: Option<&str>,
        web_app: Option<&'static ReadyApp>,
    ) -> Rc<Browser> {
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title(web_app.map_or(TITLE, |a| a.name))
            .decorated(false)
            .default_width(1200)
            .default_height(800)
            .build();
        if private {
            private::mark(&window);
        } else {
            private::light(&window);
        }
        let prefix = scheme::app_prefix("browser");
        let chrome = views.create_in(prefix.clone());
        chrome.set_hexpand(true);
        chrome.set_vexpand(true);
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&chrome));
        overlay.set_vexpand(true);
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        column.append(&overlay);
        window.set_child(Some(&column));
        let area = crate::area::PageArea::new(&overlay);

        let profile = web_app.map_or_else(Profile::default_dirs, |a| Profile::for_web_app(a.id));
        // A private window opens no store in the profile.
        let sites = (!private).then(|| profile.data.join("sites.sqlite"));
        let zoom = sites.as_deref().and_then(|s| {
            ZoomStore::open(s)
                .inspect_err(|e| glib::g_warning!("pikko-browser", "zoom: {e}"))
                .ok()
        });
        let keyring = (!private).then(|| Arc::new(SecretServiceKeyring) as SharedKeyring);

        let b = Rc::new(Browser {
            window,
            chrome,
            chrome_views: RefCell::new(views),
            area,
            app: app.downgrade(),
            private,
            web_app,
            notices: webapp::Notices::default(),
            link_problem: RefCell::new(None),
            pages: RefCell::new(None),
            gate: Cell::new(Gate::Checking),
            pending: RefCell::new(None),
            start_url: RefCell::new(url.map(str::to_owned)),
            tabs: OnceCell::new(),
            events: Chrome::new(),
            check_views: Cell::new(0),
            shown: Cell::new(false),
            chrome_ready: Cell::new(false),
            emit_pending: Cell::new(false),
            zoom,
            downloads: downloads::DownloadList::new(),
            find: find::Find::default(),
            permissions: SitePermissions::open(sites.as_deref()),
            reader: reader::Reader::default(),
            popover: popover::PopoverView::default(),
            popover_kind: Cell::new(None),
            last_state: RefCell::new(String::new()),
            departed: RefCell::new(None),
            keyring,
            fills: RefCell::new(Vec::new()),
            updates: RefCell::new(None),
            pap: OnceCell::new(),
            profile,
        });
        // The chrome and the front page, as one PAP tree (Task 45g): never a
        // private window's, nor a web app's.
        if !private && web_app.is_none() {
            let p = pap::WindowPap::new(
                AppId::Browser.app_id(),
                &b.window,
                &b.chrome,
                &overlay,
                sites::for_this_process(),
                assets::PAP_OUTSIDE_JS,
            );
            // The tab strip names only the allowed sites' pages.
            let weak = Rc::downgrade(&b);
            p.on_sites_changed(move || {
                if let Some(b) = weak.upgrade() {
                    b.changed();
                }
            });
            let _ = b.pap.set(p);
        }
        // Every event but the state goes to the chrome as it comes; the
        // state is sent by `emit`, with the window's tools.
        let weak = Rc::downgrade(&b);
        b.events.listen(move |name, data| {
            if name == "browser_state" {
                return;
            }
            if let Some(b) = weak.upgrade() {
                b.emit_raw(&json!({ "event": name, "data": data }).to_string());
            }
        });
        bridge::attach(&b, &b.chrome);
        // The tracker list's one-line notice, when it couldn't be put on.
        let weak = Rc::downgrade(&b);
        filters::when_ready(move || {
            if let Some(b) = weak.upgrade() {
                b.filters_notice();
            }
        });
        b.watch_chrome();
        b.keys();
        b.idle_input();
        // The tracker list starts with the window: in the profile's cache for
        // the ordinary one, for this run only for a private one.
        if private {
            filters::start_private();
        } else {
            filters::start(&b.profile.cache);
        }
        let page = if private {
            format!("{prefix}index.html?private=1")
        } else {
            format!("{prefix}index.html")
        };
        b.chrome.load_uri(&page);
        b.check_sandbox();
        b
    }

    // ----- the sandbox check -----

    /// Loads `about:blank` in a check view of the window's pages' own
    /// context, session and settings, then probes every web process below
    /// the browser with `--doctor`'s check. Never the doctor's result: this
    /// process's own.
    fn check_sandbox(self: &Rc<Self>) {
        let pages = Rc::new(if self.private {
            PageViews::private()
        } else {
            PageViews::new(&self.profile)
        });
        let view = pages.create();
        *self.pages.borrow_mut() = Some(pages);
        self.check_views.set(self.check_views.get() + 1);
        let finished = Rc::new(Cell::new(false));
        let f = finished.clone();
        view.connect_load_changed(move |_, event| {
            if event == LoadEvent::Finished {
                f.set(true);
            }
        });
        view.load_uri("about:blank");
        let earliest = Instant::now() + check_delay_by_test_hook();
        let deadline = earliest + CHECK_WAIT;
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(b) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if Instant::now() < earliest {
                return glib::ControlFlow::Continue;
            }
            let reports = doctor::probe_all(std::process::id(), Path::new("/proc"));
            // The chrome's web process and the check view's, both seen.
            let both = finished.get() && reports.len() >= 2;
            if !both && Instant::now() < deadline {
                return glib::ControlFlow::Continue;
            }
            let gate = if sandbox_off_by_test_hook() {
                PageGate::Refuse
            } else if both {
                PageGate::from_all(&reports)
            } else {
                PageGate::Refuse
            };
            view.terminate_web_process();
            b.checked(gate, &reports);
            glib::ControlFlow::Break
        });
    }

    /// The check is done: open the tabs once the tracker list is on, or let
    /// every page thing go.
    fn checked(self: &Rc<Self>, gate: PageGate, reports: &[doctor::SandboxReport]) {
        match gate {
            PageGate::Allow => {
                let weak = Rc::downgrade(self);
                filters::when_ready(move || {
                    if let Some(b) = weak.upgrade() {
                        b.open_tabs();
                    }
                });
            }
            PageGate::Refuse => {
                glib::g_warning!(
                    "pikko-browser",
                    "the web sandbox is off, so no page will load: {reports:?}"
                );
                self.gate.set(Gate::Refused);
                self.pending.replace(None);
                self.pages.replace(None);
            }
        }
        self.changed();
    }

    /// The gate is open: the window's tabs (the last session's, or one new
    /// tab), and what was typed or asked for meanwhile.
    fn open_tabs(self: &Rc<Self>) {
        let Some(pages) = self.pages.borrow().clone() else {
            return;
        };
        let host: Rc<dyn PageHost> = Rc::new(Host(Rc::downgrade(self)));
        let keep = self.web_app.map_or(Keep::Browser, |a| Keep::WebApp {
            home: start_page(a),
            resume: restore::resumed(),
        });
        let tabs = PageTabs::new(pages.clone(), &self.profile, host, keep);
        if self.tabs.set(tabs.clone()).is_err() {
            return;
        }
        downloads::attach_session(self, pages.network_session());
        #[cfg(feature = "test-hooks")]
        {
            crate::test_hooks::mock_position(self);
            if !self.private
                && let (Some(dir), Some(app)) = (
                    std::env::var_os("PIKKO_BROWSER_TEST_CONTROL"),
                    self.app.upgrade(),
                )
            {
                crate::testctl::start(dir.into(), &app, &tabs, &self.events);
            }
        }
        self.gate.set(Gate::Open);
        let url = self.start_url.borrow_mut().take();
        if let Some(url) = &url {
            self.downloads.approve(url);
        }
        tabs.start(url.as_deref());
        if let Some(input) = self.pending.borrow_mut().take() {
            let _ = self.navigate(&input);
        }
        if !self.private {
            let events = self.events.clone();
            let updates = Updates::start(&tabs, move || {
                events.emit(
                    "browser_update",
                    serde_json::to_value(BrowserUpdate {
                        restart: true,
                        note: None,
                    })
                    .unwrap_or_default(),
                );
            });
            self.updates.replace(Some(updates));
        }
        self.first_run();
        if self.web_app.is_some()
            && let Some(page) = self.page()
        {
            page.grab_focus();
        }
        self.changed();
    }

    /// Asks which search engine to use, once the chrome is there.
    fn first_run(&self) {
        if !self.chrome_ready.get() {
            return;
        }
        if let Some(first) = self.tabs().and_then(|t| t.first_run()) {
            self.events.emit(
                "browser_first_run",
                serde_json::to_value(first).unwrap_or_default(),
            );
        }
    }

    // ----- what the rest of the browser asks of the window -----

    /// The ready-made web app this window is.
    pub fn web_app(&self) -> Option<&'static ReadyApp> {
        self.web_app
    }

    pub fn application(&self) -> Option<gtk4::Application> {
        self.app.upgrade()
    }

    /// A link out of a web app: `url` opens in the person's web browser. A
    /// tab that was only on its way there closes.
    pub fn leave_app(self: &Rc<Self>, view: &WebView, url: &str) {
        if let Some(tabs) = self.tabs.get()
            && let Some(id) = tabs.id_of(view)
            && tabs.view_count() > 1
            && view
                .back_forward_list()
                .is_none_or(|l| l.current_item().is_none())
        {
            // Not inside the view's own signal.
            let tabs = tabs.clone();
            glib::idle_add_local_once(move || tabs.close(id));
        }
        let weak = Rc::downgrade(self);
        let url = url.to_owned();
        glib::MainContext::default().spawn_local(async move {
            let opened =
                firefox(move |token| compat::open_in_firefox(&url, false, token.as_deref())).await;
            if let Some(b) = weak.upgrade() {
                b.link_problem.replace(opened.err());
                b.changed();
            }
        });
    }

    /// The page in front is Google's refusal to sign in here.
    fn sign_in_refused(&self) -> bool {
        self.web_app.is_some()
            && self
                .tabs
                .get()
                .is_some_and(|t| webapp::sign_in_refused(&t.front_committed()))
    }

    fn web_app_view(&self) -> Option<WebAppView> {
        self.web_app.map(|a| WebAppView {
            name: a.name.to_owned(),
            notice: a.notice(),
            sign_in_refused: self.sign_in_refused(),
            problem: self.link_problem.borrow().clone(),
        })
    }

    /// The window's tabs, once the gate is open.
    pub fn tabs(&self) -> Option<&Rc<PageTabs>> {
        self.tabs.get()
    }

    /// The front tab's view.
    pub fn page(&self) -> Option<WebView> {
        let tabs = self.tabs.get()?;
        tabs.view(tabs.front())
    }

    /// The front tab shows the chrome's new tab page.
    pub fn is_blank(&self) -> bool {
        self.tabs.get().is_some_and(|t| t.is_blank(t.front()))
    }

    /// Whether `view` is the front tab's.
    pub fn is_front(&self, view: &WebView) -> bool {
        self.page().as_ref() == Some(view)
    }

    /// The site of the page `view` has committed (`None` while it is
    /// between pages): site permissions and zoom go by it.
    pub fn committed_origin_of(&self, view: &WebView) -> Option<Origin> {
        self.tabs.get()?.committed_origin(view)
    }

    /// The page a download was led to from: the front tab's committed one,
    /// or the one it is leaving.
    pub fn leading_origin(&self) -> Option<Origin> {
        self.page()
            .and_then(|p| self.committed_origin_of(&p))
            .or_else(|| self.departed.borrow().clone())
    }

    /// The pages' web context, once made.
    pub fn pages_context(&self) -> Option<webkit6::WebContext> {
        self.pages.borrow().as_ref().map(|p| p.context().clone())
    }

    /// Task 45d's name for [`Browser::changed`].
    pub fn emit_state(self: &Rc<Self>) {
        self.changed();
    }

    /// An address from outside (the command line): a new tab in front.
    fn open_from_outside(self: &Rc<Self>, url: &str) {
        match (self.gate.get(), self.tabs.get()) {
            (Gate::Open, Some(tabs)) => {
                self.downloads.approve(url);
                let front = tabs.front();
                tabs.open_tab(url, Some(front), true);
            }
            (Gate::Checking, _) => {
                self.start_url.replace(Some(url.to_owned()));
            }
            _ => {}
        }
    }

    // ----- each tab's view -----

    /// What the window keeps per tab's view: Task 45d's downloads, find,
    /// site permissions, reader view and zoom; Task 45i's saved passwords.
    fn page_added(self: &Rc<Self>, _id: TabId, view: &WebView) {
        downloads::attach_view(self, view);
        find::attach(self, view);
        permissions::attach(self, view);
        if let Some(app) = self.web_app {
            webapp::attach(self, app, view);
        }
        // The person's clicks on the page: a download within 5 seconds of
        // one is theirs (`downloads.rs`). Watched, never taken.
        let click = gtk4::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(b) = weak.upgrade() {
                b.downloads.clicked();
            }
        });
        view.add_controller(click);
        let weak = Rc::downgrade(self);
        view.connect_load_changed(move |v, event| {
            let Some(b) = weak.upgrade() else { return };
            reader::load_changed(&b, v, event);
            match event {
                LoadEvent::Started if b.is_front(v) => {
                    // The page that asked is going: its questions go too.
                    if let Some(o) = b.committed_origin_of(v) {
                        b.departed.replace(Some(o));
                    }
                    permissions::page_left(&b);
                    find::close(&b);
                }
                LoadEvent::Committed => {
                    // The site's zoom (never kept in a private window).
                    let level = match (&b.zoom, v.uri().and_then(|u| Origin::from_url(&u))) {
                        (Some(z), Some(o)) => z.get(&o),
                        _ => 1.0,
                    };
                    v.set_zoom_level(level);
                }
                _ => {}
            }
        });
        // Test rig only: plays a chrome that copies the page's title into
        // the window's (which this chrome never does), so
        // t_browser_private.sh can check a private window's title stays
        // locked.
        if self.private && test_hook("PIKKO_BROWSER_TEST_COPY_TITLE").is_some() {
            let w = self.window.downgrade();
            view.connect_title_notify(move |v| {
                if let (Some(w), Some(t)) = (w.upgrade(), v.title()) {
                    eprintln!("pikko-browser: test hook copied the page title into the window's");
                    w.set_title(Some(t.as_str()));
                }
            });
        }
        // Saved passwords: never in a private window.
        if let Some(keyring) = &self.keyring {
            let weak = Rc::downgrade(self);
            let fill_view = view.clone();
            let on_offer = move |offer: Option<&crate::passwords::SaveOffer>| {
                if let Some(b) = weak.upgrade()
                    && (offer.is_none() || b.is_front(&fill_view))
                {
                    b.emit_raw(&save_offer_event(offer));
                }
            };
            let weak = Rc::downgrade(self);
            let note_view = view.clone();
            let on_note = move |note: FillNote| {
                let Some(b) = weak.upgrade() else { return };
                let offered = match note {
                    FillNote::KeyOffered => b.is_front(&note_view),
                    FillNote::ChooserOpened { .. } => return,
                    _ => false,
                };
                b.emit_raw(
                    &json!({ "event": "browser_key", "data": { "offered": offered } }).to_string(),
                );
            };
            let fill = PageFill::attach(
                view,
                WindowKind::Normal,
                keyring.clone(),
                self.window.upcast_ref::<gtk4::Window>(),
                on_offer,
                on_note,
            );
            self.fills.borrow_mut().push((view.clone(), fill));
        }
    }

    /// The front tab's saved-password helper.
    fn front_fill(&self) -> Option<Rc<PageFill>> {
        let front = self.page()?;
        self.fills
            .borrow()
            .iter()
            .find(|(v, _)| *v == front)
            .map(|(_, f)| f.clone())
    }

    // ----- the chrome -----

    fn watch_chrome(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.chrome.connect_load_changed(move |v, event| {
            if event == LoadEvent::Finished
                && let Some(b) = weak.upgrade()
            {
                // Shown only once the chrome has drawn: no white flash.
                if !b.shown.replace(true) {
                    b.window.present();
                }
                // A web app has no address bar to start in.
                match b.web_app.and_then(|_| b.page()) {
                    Some(page) => page.grab_focus(),
                    None => v.grab_focus(),
                };
            }
        });
    }

    /// One chrome call.
    pub async fn run(self: &Rc<Self>, cmd: Command) -> Result<Value, String> {
        if let Some(tabs) = self.tabs.get() {
            tabs.note_input();
        }
        match cmd {
            Command::Ready => {
                self.chrome_ready.set(true);
                self.filters_notice();
                self.first_run();
                let state = self.state();
                self.dump(&state);
                serde_json::to_value(state).map_err(|_| NOT_UNDERSTOOD.to_owned())
            }
            // A web app's window has no address bar.
            Command::Navigate(_) if self.web_app.is_some() => Err(NOT_UNDERSTOOD.to_owned()),
            Command::Navigate(input) => self.navigate(&input).map(|()| Value::Null),
            Command::Back => {
                self.front_view()?.go_back();
                Ok(Value::Null)
            }
            Command::Forward => {
                self.front_view()?.go_forward();
                Ok(Value::Null)
            }
            Command::Reload => {
                self.front_view()?;
                if let Some(tabs) = self.tabs.get() {
                    tabs.reload();
                }
                Ok(Value::Null)
            }
            Command::Stop => {
                self.front_view()?.stop_loading();
                Ok(Value::Null)
            }
            Command::PageArea(rect) => {
                if self.gate.get() != Gate::Refused {
                    self.area.set_rect(rect);
                    self.changed_later();
                }
                Ok(Value::Null)
            }
            // Only the refusal screen offers it; the menu has its own item.
            Command::OpenFirefox if self.gate.get() == Gate::Refused => {
                let private = self.private;
                let url = self.web_app.map(|a| a.start);
                firefox(move |token| compat::open_firefox(url, private, token.as_deref())).await
            }
            Command::OpenFirefox => Err(NOT_UNDERSTOOD.to_owned()),
            Command::App(call) => self.app_call(call).await,
        }
    }

    /// Opens what was typed: an address, or a search (Task 45c's rules).
    fn navigate(self: &Rc<Self>, input: &str) -> Result<(), String> {
        match self.gate.get() {
            Gate::Refused => Err(REFUSED.to_owned()),
            // Opened as soon as the check says the sandbox is on.
            Gate::Checking => {
                self.pending.replace(Some(input.to_owned()));
                Ok(())
            }
            Gate::Open => {
                let tabs = self.tabs.get().ok_or_else(|| CHECKING.to_owned())?;
                popover::close(self);
                // The person typed it: a download from it is theirs.
                self.downloads.approve(input.trim());
                tabs.navigate(input)
            }
        }
    }

    /// The app frame's calls and every call past Task 45b's.
    async fn app_call(self: &Rc<Self>, call: AppCall) -> Result<Value, String> {
        // The chrome's tree (Task 45g); a window without a provider takes
        // none.
        if matches!(
            call,
            AppCall::PapOpen { .. }
                | AppCall::PapClose
                | AppCall::PapFrame { .. }
                | AppCall::PapResult { .. }
        ) {
            return match self.pap.get() {
                Some(p) => p.chrome_call(call),
                None => Err(NOT_UNDERSTOOD.to_owned()),
            };
        }
        match call {
            AppCall::AppReady => return Ok(json!({ "state": null })),
            // The window's title follows the page (see `emit`), not the chrome.
            AppCall::AppSetTitle { .. } | AppCall::AppSaveState { .. } => return Ok(Value::Null),
            AppCall::AppRequestClose => {
                let window = self.window.clone();
                glib::idle_add_local_once(move || window.close());
                return Ok(Value::Null);
            }
            _ => {}
        }
        if self.gate.get() == Gate::Refused {
            return Err(REFUSED.to_owned());
        }
        if self.web_app.is_some() && !web_app_takes(&call) {
            return Err(NOT_UNDERSTOOD.to_owned());
        }
        match call {
            AppCall::BrowserMenu {
                item: MenuItem::NewPrivateWindow,
            } => {
                popover::close(self);
                let app = self
                    .app
                    .upgrade()
                    .ok_or_else(|| NOT_UNDERSTOOD.to_owned())?;
                private::open_private_window(&app);
                Ok(Value::Null)
            }
            AppCall::BrowserMenu {
                item: MenuItem::OpenInFirefox,
            } => {
                popover::close(self);
                // The front page's own address, never a page's word (a web
                // app's start page when Google refused the sign-in: its
                // refusal is no use in another browser).
                let url = match self.web_app {
                    Some(a) if self.sign_in_refused() => a.start.to_owned(),
                    _ => self
                        .tabs
                        .get()
                        .map(|t| t.front_committed())
                        .unwrap_or_default(),
                };
                let private = self.private;
                firefox(move |token| compat::open_in_firefox(&url, private, token.as_deref())).await
            }
            AppCall::BrowserMenu { item } => bridge::menu(self, item),
            AppCall::BrowserBookmark { op } => bridge::bookmark(self, op),
            AppCall::BrowserDownloads { op } => downloads::op(self, op),
            AppCall::BrowserFind { text, backwards } => {
                find::search(self, &text, backwards);
                Ok(Value::Null)
            }
            AppCall::BrowserZoom { level } => {
                bridge::set_zoom(self, level);
                Ok(Value::Null)
            }
            AppCall::BrowserPermission { allow, remember } => {
                permissions::answer(self, allow, remember);
                Ok(Value::Null)
            }
            AppCall::BrowserSaveSignIn { save } => {
                if let Some(fill) = self.front_fill() {
                    fill.answer_save(save);
                }
                Ok(Value::Null)
            }
            AppCall::BrowserKey => {
                let fill = self
                    .front_fill()
                    .ok_or_else(|| "There's no saved sign-in here.".to_owned())?;
                fill.open_chooser();
                Ok(Value::Null)
            }
            // The assistant's verbs (Task 45m): never in a private window.
            AppCall::BrowserOpen { .. }
            | AppCall::BrowserDownload { .. }
            | AppCall::BrowserUndo { .. }
                if self.private =>
            {
                Err(verbs::NOT_HERE.to_owned())
            }
            AppCall::BrowserOpen { address, new_tab } => {
                let url = verbs::target(&address).map_err(str::to_owned)?;
                let tabs = self.tabs.get().ok_or_else(|| CHECKING.to_owned())?;
                popover::close(self);
                let front = tabs.front();
                let token = if new_tab {
                    let id = tabs.open_tab(&url, Some(front), true);
                    verbs::OpenToken {
                        tab: id.0,
                        new: true,
                    }
                } else {
                    tabs.open_in_front(&url)?;
                    verbs::OpenToken {
                        tab: front.0,
                        new: false,
                    }
                };
                Ok(json!({ "token": token.to_token() }))
            }
            AppCall::BrowserDownload { address } => {
                let url = verbs::target(&address).map_err(str::to_owned)?;
                let view = self.front_view()?;
                // As a click on a download link: Downloads takes it from the
                // session's `download-started`, and asks where only as it
                // would for the person.
                view.download_uri(&url)
                    .ok_or_else(|| "The download didn't start.".to_owned())?;
                Ok(Value::Null)
            }
            AppCall::BrowserUndo { token } => {
                let t =
                    verbs::OpenToken::parse(&token).ok_or_else(|| verbs::CANT_UNDO.to_owned())?;
                let tabs = self.tabs.get().ok_or_else(|| CHECKING.to_owned())?;
                let id = TabId(t.tab);
                let view = tabs.view(id).ok_or_else(|| verbs::CANT_UNDO.to_owned())?;
                if t.new {
                    tabs.close(id);
                } else if view.can_go_back() {
                    view.go_back();
                } else {
                    return Err(verbs::CANT_UNDO.to_owned());
                }
                Ok(Value::Null)
            }
            call @ (AppCall::BrowserTab { .. }
            | AppCall::BrowserSuggest { .. }
            | AppCall::BrowserStart
            | AppCall::BrowserFirstRun { .. }
            | AppCall::BrowserRestart
            | AppCall::BrowserResend { .. }) => {
                let tabs = self.tabs.get().ok_or_else(|| CHECKING.to_owned())?;
                if matches!(call, AppCall::BrowserTab { .. }) {
                    popover::close(self);
                }
                bridge::handle(tabs, call)
            }
            _ => Err(NOT_UNDERSTOOD.to_owned()),
        }
    }

    /// The front tab's view, or why there is none yet.
    fn front_view(&self) -> Result<WebView, String> {
        self.page().ok_or_else(|| match self.gate.get() {
            Gate::Refused => REFUSED.to_owned(),
            _ => CHECKING.to_owned(),
        })
    }

    /// The window's own keys, ahead of the chrome and the page: the address
    /// bar, back, forward and reload work wherever the focus is.
    fn keys(self: &Rc<Self>) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(b) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let mods = mods & gtk4::accelerator_get_default_mod_mask();
            let ctrl = mods == gdk::ModifierType::CONTROL_MASK;
            let alt = mods == gdk::ModifierType::ALT_MASK;
            let none = mods.is_empty();
            let has_address = b.web_app.is_none();
            let cmd = match key {
                gdk::Key::l | gdk::Key::L if ctrl && has_address => None,
                gdk::Key::d | gdk::Key::D if alt && has_address => None,
                gdk::Key::F6 if none && has_address => None,
                gdk::Key::Left if alt => Some(Command::Back),
                gdk::Key::Right if alt => Some(Command::Forward),
                gdk::Key::r | gdk::Key::R if ctrl => Some(Command::Reload),
                gdk::Key::F5 if none => Some(Command::Reload),
                _ => return glib::Propagation::Proceed,
            };
            match cmd {
                Some(cmd) => {
                    let b = b.clone();
                    glib::MainContext::default().spawn_local(async move {
                        let _ = b.run(cmd).await;
                    });
                }
                None => b.focus_address(),
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
    }

    /// Idle time, for the restart after an update (Task 45c): any key,
    /// click or pointer move in the window (chrome or page) starts it again.
    fn idle_input(self: &Rc<Self>) {
        let input = gtk4::EventControllerLegacy::new();
        input.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        input.connect_event(move |_, ev| {
            use gtk4::gdk::EventType as E;
            if matches!(
                ev.event_type(),
                E::KeyPress | E::ButtonPress | E::MotionNotify | E::Scroll | E::TouchBegin
            ) && let Some(b) = weak.upgrade()
                && let Some(t) = b.tabs.get()
            {
                t.note_input();
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(input);
    }

    fn focus_address(&self) {
        self.chrome.grab_focus();
        view::emit_json(&self.chrome, r#"{"event":"browser_focus_address"}"#);
    }

    // ----- the state -----

    /// Task 45d's part of the state, for the front tab.
    fn tools(&self) -> BrowserTools {
        let page = self.page();
        let url = self
            .tabs
            .get()
            .map(|t| t.front_committed())
            .unwrap_or_default();
        let bookmarks: Vec<BookmarkItem> = self
            .tabs
            .get()
            .and_then(|t| t.bookmarks())
            .map(|s| {
                s.list()
                    .into_iter()
                    .map(|m| BookmarkItem {
                        id: m.id.0,
                        title: m.title,
                        url: m.url,
                    })
                    .collect()
            })
            .unwrap_or_default();
        BrowserTools {
            zoom: page.as_ref().map_or(1.0, |p| p.zoom_level()),
            find: self.find.view(),
            ask: self.permissions.ask(),
            popover: self.popover_kind.get(),
            downloads: self.downloads.items(),
            bookmarked: !url.is_empty() && bookmarks.iter().any(|m| m.url == url),
            bookmarks,
            reader: self.reader.showing_in(page.as_ref()),
        }
    }

    pub fn state(&self) -> BrowserState {
        let mut state = match self.tabs.get() {
            // A tab is named to the assistant only on an allowed site, and
            // only in a window it may read at all (Task 45h).
            Some(tabs) => match self.pap.get() {
                Some(p) => tabs.state_with(&|url| p.readable(url)),
                None => tabs.state(),
            },
            None => BrowserState {
                window: 0,
                private: self.private,
                tabs: Vec::new(),
                front: 0,
                refused: self.gate.get() == Gate::Refused,
                web_app: None,
                tools: BrowserTools::default(),
            },
        };
        state.tools = self.tools();
        state.web_app = self.web_app_view();
        state
    }

    /// Tells the chrome to show the tracker list's notice, if the list
    /// couldn't be put on.
    fn filters_notice(&self) {
        if filters::failed() {
            let event =
                json!({ "event": "browser_filters", "data": { "notice": filters::NOTICE } });
            view::emit_json(&self.chrome, &event.to_string());
        }
    }

    /// Something changed: one `browser_state` on the next turn of the main
    /// loop, however many signals came.
    pub fn changed(self: &Rc<Self>) {
        if self.emit_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(b) = weak.upgrade() {
                b.emit_pending.set(false);
                b.emit();
            }
        });
    }

    /// [`Browser::changed`] once the window has been laid out again.
    fn changed_later(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(b) = weak.upgrade() {
                b.changed();
            }
        });
    }

    /// An event as JSON, to the chrome and the popover.
    fn emit_raw(&self, json: &str) {
        view::emit_json(&self.chrome, json);
        if let Some(p) = self.popover.view() {
            view::emit_json(&p, json);
        }
    }

    fn emit(&self) {
        let state = self.state();
        self.area.set_blank(self.is_blank());
        // The window's title names the site from the browser's own record of
        // the page on screen, never the page's words, so no page can dress
        // its window up as something else. A private window's title never
        // changes (`private::lock_title`).
        if let Some(app) = self.web_app {
            let committed = self.tabs.get().map(|t| t.front_committed());
            self.window
                .set_title(Some(&webapp::title(app, &committed.unwrap_or_default())));
        } else if !self.private {
            let title = self
                .tabs
                .get()
                .and_then(|t| Origin::from_url(&t.front_committed()))
                .map_or_else(
                    || TITLE.to_owned(),
                    |o| {
                        let host: String = o.host().chars().take(MAX_TITLE_CHARS).collect();
                        format!("{host} – {TITLE}")
                    },
                );
            self.window.set_title(Some(&title));
        }
        let json = browser_state_event(&state);
        self.emit_raw(&json);
        *self.last_state.borrow_mut() = json;
        self.events.emit(
            "browser_state",
            serde_json::to_value(&state).unwrap_or_default(),
        );
        self.dump(&state);
    }

    /// Test hooks only: every state sent, with what a rig test needs, as one
    /// JSON line appended to `$PIKKO_BROWSER_TEST_STATE`.
    fn dump(&self, state: &BrowserState) {
        let Some(path) = test_hook("PIKKO_BROWSER_TEST_STATE") else {
            return;
        };
        let rect = self
            .area
            .placed()
            .map(|r| json!([r.x, r.y, r.width, r.height]));
        let front = state.tabs.iter().find(|t| t.id == state.front);
        let counted = self.tabs.get().and_then(|t| t.front_controls());
        let line = json!({
            "page_views": self.tabs.get().map_or(0, |t| t.view_count()),
            "page_rect": rect,
            // Counted on the document the tab now shows, once it has loaded.
            "controls": front.and_then(|v| (!v.loading).then(|| counted.as_ref().map(|(_, n)| *n)).flatten()),
            "controls_href": counted.as_ref().map(|(h, _)| h.clone()),
            "gate": match self.gate.get() {
                Gate::Checking => "checking",
                Gate::Open => "open",
                Gate::Refused => "refused",
            },
            "check_views": self.check_views.get(),
            "state": state,
        });
        append_line(&path, &line);
    }
}

/// What a web app's window takes of the chrome's calls: what its own buttons
/// send. No new tab, search, bookmark, or private window.
fn web_app_takes(call: &AppCall) -> bool {
    match call {
        AppCall::BrowserMenu { item } => {
            !matches!(item, MenuItem::NewPrivateWindow | MenuItem::Bookmarks)
        }
        AppCall::BrowserTab { op } => !matches!(op, TabOp::New | TabOp::Reopen),
        AppCall::BrowserBookmark { .. }
        | AppCall::BrowserSuggest { .. }
        | AppCall::BrowserStart
        | AppCall::BrowserFirstRun { .. }
        // The assistant's verbs (Task 45m): a web app's chrome has none.
        | AppCall::BrowserOpen { .. }
        | AppCall::BrowserDownload { .. }
        | AppCall::BrowserUndo { .. } => false,
        _ => true,
    }
}

/// Where a web app opens. Test hooks only: `PIKKO_BROWSER_TEST_HOME` stands
/// in for the site, so the rig needs no network.
fn start_page(app: &ReadyApp) -> String {
    test_hook("PIKKO_BROWSER_TEST_HOME")
        .and_then(|v| v.into_string().ok())
        .unwrap_or_else(|| app.start.to_owned())
}

/// Opens Firefox off the GTK thread (Task 45j), with this launch's
/// activation token, and answers with its error in plain words.
async fn firefox(
    open: impl FnOnce(Option<String>) -> Result<(), FirefoxError> + Send + 'static,
) -> Result<Value, String> {
    let token = compat::activation_token();
    let (tx, rx) = async_channel::bounded(1);
    let started = compat::in_background(
        move || open(token),
        move |r| {
            let _ = tx.send_blocking(r);
        },
    );
    if started.is_err() {
        return Err(compat::NO_UNIT.to_owned());
    }
    match rx.recv().await {
        Ok(Ok(())) => Ok(Value::Null),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(compat::NO_UNIT.to_owned()),
    }
}

fn append_line(path: &OsString, line: &Value) {
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| {
            use std::io::Write as _;
            writeln!(f, "{line}")
        });
    if let Err(e) = written {
        glib::g_warning!("pikko-browser", "test state not written: {e}");
    }
}

/// The window when WebKit's sandbox can't start: plain GTK, no web view and
/// so no web process, with the refusal and the way to Firefox (Task 45j's
/// hand-off, a private window from a private one).
fn plain_refusal(
    app: &gtk4::Application,
    private: bool,
    web_app: Option<&'static ReadyApp>,
) -> gtk4::ApplicationWindow {
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(web_app.map_or(TITLE, |a| a.name))
        .decorated(false)
        .default_width(720)
        .default_height(420)
        .build();
    if private {
        private::mark(&window);
    } else {
        private::light(&window);
    }
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    column.set_halign(gtk4::Align::Center);
    column.set_valign(gtk4::Align::Center);
    column.set_margin_start(32);
    column.set_margin_end(32);
    let heading = gtk4::Label::new(Some(REFUSED));
    heading.add_css_class("title-2");
    heading.set_wrap(true);
    heading.set_xalign(0.0);
    let why = gtk4::Label::new(Some(REFUSED_WHY));
    why.set_wrap(true);
    why.set_max_width_chars(60);
    why.set_xalign(0.0);
    let button = gtk4::Button::with_label(OPEN_FIREFOX);
    button.add_css_class("suggested-action");
    button.set_halign(gtk4::Align::Start);
    let note = gtk4::Label::new(None);
    note.set_xalign(0.0);
    let n = note.clone();
    button.connect_clicked(move |_| {
        let n = n.clone();
        glib::MainContext::default().spawn_local(async move {
            let url = web_app.map(|a| a.start);
            match firefox(move |token| compat::open_firefox(url, private, token.as_deref())).await {
                Ok(_) => n.set_text(""),
                Err(words) => n.set_text(&words),
            }
        });
    });
    column.append(&heading);
    column.append(&why);
    column.append(&button);
    column.append(&note);
    window.set_child(Some(&column));
    window.present();
    button.grab_focus();
    if let Some(path) = test_hook("PIKKO_BROWSER_TEST_STATE") {
        let state = BrowserState {
            window: 0,
            private,
            tabs: Vec::new(),
            front: 0,
            refused: true,
            web_app: None,
            tools: BrowserTools::default(),
        };
        let line = json!({ "plain_refusal": true, "page_views": 0, "state": state });
        append_line(&path, &line);
    }
    window
}
