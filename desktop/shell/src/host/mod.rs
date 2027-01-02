//! The shell host: every open surface, its window and its web view. Views
//! come from one [`ShellViews`] (one context, one web process); pages come
//! from the embedded UI over `pikko://`. Surfaces exist only while open.
//!
//! The web hosting itself lives in the `pikko-web-host` crate (shared with
//! the lock screen and the greeter); it is re-exported here as `host::scheme`,
//! `host::view` and `host::layer`.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use futures_util::FutureExt;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use pikko_appmenu::server::{AppMenuServer, ExeCheck, MenuEvent};
use pikko_bridge::{
    AgentCard, Call, CannedAsk, Event, IndicatorKind, NetworkKind, OpenWithApp, OsdKind,
    PlugChoice, PowerAction, ResultAction, ResultKind, SearchMode, ShellTarget, SnippetView,
    Surface, WindowAction, WindowView,
};
use pikko_ipc::{Request, Response};
use pikko_shell_core::a11y::{A11yPrefs, web_zoom_level, xft_dpi};
use pikko_shell_core::agent::{AgentDown, AgentSignal};
use pikko_shell_core::cc::{BarPress, CcState};
use pikko_shell_core::clip as clipboard;
use pikko_shell_core::cmdbar::{ESC_GRACE, EscKeys, Escape, OneSearch, Turn, window_views};
use pikko_shell_core::control::{ControlState, DEFAULT_NIGHT_LIGHT_TEMPERATURE, tier_summary};
use pikko_shell_core::dock::{
    DOCK_HEIGHT, DockAgent, page_query, reserved_height, resting_input_height,
};
use pikko_shell_core::launcher::{self, Act, Candidate, Command, ResultTokens, Sources, Target};
use pikko_shell_core::menubar::{ABOUT_NAME, ask_placeholder, ask_placeholder_for, plain_text};
use pikko_shell_core::notify::HoldReason;
use pikko_shell_core::osd::{OSD_SHOWN, osd_event, stepped, volume_kind};
use pikko_shell_core::outputs::{
    DISPLAYS_FILE, Head, Layout, MirrorRestarts, MirrorWindows, NOT_CONNECTED, Screens,
    WindowMoves, heads_to_json, moved_toast, moved_windows,
};
use pikko_shell_core::phonelink::{LinkClient, PhoneConfig, PhoneWatch, connected_from};
use pikko_shell_core::privacy::{PrivacySource, PrivacyUse, PrivacyWatch};
use pikko_shell_core::protected::{self as protected_core, Rect as ProtectedRect, Snapshot};
use pikko_shell_core::recent::{self, SearchBudget};
use pikko_shell_core::screenshot;
use pikko_shell_core::snippets::{self, SnippetError};
use pikko_shell_core::test_state::SurfaceInfo;
use pikko_shell_core::toplevel::{ToplevelEvent, Toplevels};
use pikko_shell_core::wallpaper::{WALLPAPERS, choose as choose_wallpaper, picker_screens};
use pikko_shell_core::webproc::{Death, WebDeaths};
use pikko_shell_core::wifi::{WifiTokens, networks};
use serde_json::{Value, json};
use webkit6::WebView;
use webkit6::prelude::*;

pub use pikko_web_host::{layer, scheme, view};

mod appsgrid;
pub mod bin;
mod cc;
mod first_run;
mod hidden;
mod home;
pub mod native;
mod overview;
mod power;
mod ring;
mod sharedot;
mod shotbar;
pub(crate) mod teach;

use crate::assistant::{self, Assistant};
use crate::native::icons::DesktopIcons;
use crate::native::secret_prompt;
use crate::native::wallpaper::{self, MENU_BAR_HEIGHT, WallpaperSurface, Wallpapers};
use crate::protect;
use crate::services::clock::{self, ClockNews};
use crate::services::notifications::{self, Server as Notifications};
use crate::services::recorder::Recorder;
use crate::services::{
    a11y, apps, bluez, brightness, disk, idle, lid, lock, logind, night_light, nm, sleep_timer,
    sound, status, switchuser, sysnotice, systemd, upower,
};
use crate::surfaces::dock::{self, DockState};
use crate::surfaces::home as home_surface;
use crate::surfaces::menubar::{self, MenuBarState};
use crate::surfaces::panel::{self, PanelHost};
use crate::surfaces::{banners, cmdbar, dialog, osd};
use crate::wl::{GammaInfo, Toplevel, WlCommand, WlEvent, Worker, WorkerHandle};
use layer::LayerSpec;
use view::{Handler, ShellViews};

/// One open surface.
pub struct OpenSurface {
    pub surface: Surface,
    pub window: gtk4::Window,
    pub view: Option<WebView>,
    /// The native fields the page may ask for (lock, greeter, first-run).
    pub native: Option<Rc<native::NativeSurface>>,
}

/// What the shell keeps of its app menu service.
struct AppMenuHandle {
    server: AppMenuServer<ExeCheck>,
    /// `None` until the session bus has answered.
    conn: Option<zbus::Connection>,
}

pub struct Host {
    app: gtk4::Application,
    views: RefCell<ShellViews>,
    open: RefCell<Vec<OpenSurface>>,
    wallpapers: RefCell<Vec<WallpaperSurface>>,
    /// The desktop icons, on the main display's wallpaper.
    icons: RefCell<Option<DesktopIcons>>,
    /// Kept: the wallpaper picker follows the choice while it lives.
    wallpaper_settings: RefCell<Option<gio::Settings>>,
    /// Kept: tells the desktop icons when `desktop-icons` changes.
    icons_setting: RefCell<Option<gio::Settings>>,
    /// The dock hides itself (`dock-autohide`): it reserves no room and its
    /// page shows it only while the pointer rests at the bottom edge.
    dock_autohide: Cell<bool>,
    /// Kept: tells the dock when `dock-autohide` changes.
    dock_autohide_setting: RefCell<Option<gio::Settings>>,
    /// The lid inhibitor and Battery saver (started with the lid watch).
    lid_policy: RefCell<Option<Rc<lid::Lid>>>,
    /// App windows, as the Wayland worker reports them.
    windows: RefCell<Toplevels>,
    /// Built-in apps minimised long enough to release their web process.
    hidden: RefCell<pikko_shell_core::hidden::HiddenTracker>,
    hidden_ticking: Cell<bool>,
    wl: RefCell<Option<WorkerHandle>>,
    /// The apps' rights in the compositor and in `pap-rights.toml` (Task 24).
    pap_rights: RefCell<Option<Rc<crate::services::pap_rights::PapRights>>>,
    /// Which kinds of per-screen surface [`Host::watch_outputs`] keeps.
    wallpapers_on: Cell<bool>,
    menubars_on: Cell<bool>,
    docks_on: Cell<bool>,
    /// Screens whose connector name hasn't arrived yet (their menu bar
    /// opens when it does).
    unnamed: RefCell<Vec<gdk::Monitor>>,
    /// The screens' remembered layouts and the first-plug card (`None`:
    /// the shell doesn't arrange screens; test builds may turn it off).
    screens: RefCell<Option<Screens>>,
    /// The monitor the first-plug card is about, from the moment it is
    /// asked about until the card closes.
    card_head: RefCell<Option<String>>,
    /// The first-plug card's window and the unplug toast's (both are
    /// dialog surfaces; each is closed on its own).
    card_window: RefCell<Option<gtk4::Window>>,
    toast_window: RefCell<Option<gtk4::Window>>,
    /// The toast's words, and the timer that closes it.
    toast_text: RefCell<String>,
    toast_timer: RefCell<Option<glib::SourceId>>,
    /// The wl-mirror processes running now, by their argv, with when each
    /// started; when to start one again that stopped by itself, and those
    /// left stopped (until they are no longer wanted).
    mirrors: RefCell<Vec<(Vec<String>, gio::Subprocess, std::time::Instant)>>,
    mirror_restarts: RefCell<std::collections::HashMap<Vec<String>, MirrorRestarts>>,
    mirrors_given_up: RefCell<Vec<Vec<String>>>,
    /// wl-mirror's own window, kept off the list of windows.
    mirror_windows: RefCell<MirrorWindows>,
    /// Windows that just left their only screen (for the unplug toast).
    window_moves: RefCell<WindowMoves>,
    /// A panel the compositor closed (its screen went) while it was open:
    /// it opens again on the main display.
    panel_lost: RefCell<Option<(Surface, Option<gdk::Monitor>)>>,
    /// How the Apps grid opens next (or shows now): as the side panel (the
    /// dock's All apps) or as the whole grid. Its page is
    /// [`crate::surfaces::appsgrid::page_query`] of this.
    appsgrid_side: Cell<bool>,
    /// Notifications are held for presenting.
    presenting_held: Cell<bool>,
    /// The Slides app's slideshow hold (`Shell1.SetPresenting`): the bus name
    /// of the caller that turned it on, watched so the hold ends if that
    /// name disappears (a crash).
    slide_show: RefCell<Option<(String, gio::WatcherId)>>,
    /// What every menu bar shows, and the AI indicator.
    menubar: RefCell<MenuBarState>,
    indicator: Cell<IndicatorKind>,
    /// Who is using the camera and the microphone (the menu bar's privacy
    /// dots), as last read from PipeWire.
    privacy: RefCell<PrivacyUse>,
    /// The phones connected through the phone link now (the menu bar's phone dot).
    phones: RefCell<Vec<String>>,
    /// agentd's client and its runtime.
    assistant: RefCell<Option<Assistant>>,
    /// The ask bar's placeholder: "Ask to change {app}" after the menu bar's
    /// "Ask to change". It stays in the shell; agentd never sees it.
    ask_placeholder: RefCell<String>,
    /// The canned asks relayed to the dock, as wire names (test hooks).
    #[cfg(feature = "test-hooks")]
    canned_asks: RefCell<Vec<String>>,
    /// The dock's apps, and its side of agentd (which card is current,
    /// what was answered or undone).
    dock: RefCell<DockState>,
    dock_agent: RefCell<DockAgent>,
    /// Kept: `pinned-apps` changes are followed while it lives.
    dock_settings: RefCell<Option<gio::Settings>>,
    /// The screen recording, when one is running (the screenshot bar).
    recorder: RefCell<Recorder>,
    /// The host gave the dock the keyboard (Exclusive) and hasn't had it
    /// back yet.
    dock_engaged: Cell<bool>,
    /// The dock whose page is ready (said `surface_ready` and hasn't died
    /// or closed since): the only one cards are sent to. Until there is
    /// one, cards that ask nothing wait in `dock_backlog`; approvals wait
    /// in `dock_agent` (both are given to the page once it is ready).
    dock_page: RefCell<Option<gtk4::Window>>,
    dock_backlog: RefCell<Vec<Event>>,
    /// The conversation home replaces the dock and the desktop icons
    /// (set by `watch_outputs`).
    homes_on: Cell<bool>,
    /// The files the home's cards show, by the tokens the page has.
    home_tokens: RefCell<pikko_shell_core::home::FileTokens>,
    /// The standing jobs as agentd last listed them.
    home_jobs: RefCell<Vec<pikko_bridge::HomeJob>>,
    /// The count the menu bar's question mark shows now (0: none).
    question_mark: RefCell<pikko_shell_core::home::QuestionMark>,
    /// The home is a side panel next to an app opened from a card.
    home_panel: Cell<bool>,
    /// An app window has been seen since the panel went on.
    home_panel_saw_window: Cell<bool>,
    /// The host gave the home the keyboard (a Super tap, Ask Plutos,
    /// Super+D: the home replaced the dock) and hasn't had it back yet:
    /// the highest window id then, so a window that opens since takes it.
    home_engaged: Cell<Option<u32>>,
    /// Where the pointer was on the home lately, for whether it left for
    /// another screen (`home_pointer_left`).
    home_trail: RefCell<pikko_shell_core::home_pointer::PointerTrail>,
    /// The order the windows were last in front, for the home held over
    /// them.
    home_front: RefCell<pikko_shell_core::home::FrontOrder>,
    /// The web process's deaths (every page is loaded again; two close
    /// together exit the shell).
    web_deaths: RefCell<WebDeaths>,
    /// The menu bar the host gave the keyboard (Super+M), until it is
    /// given back.
    menubar_engaged: RefCell<Option<gtk4::Window>>,
    clock_settings: RefCell<Option<gio::Settings>>,
    /// The system's time zone (timedated); `None`: local time.
    clock_zone: RefCell<Option<glib::TimeZone>>,
    /// The timer for the next turn of the minute.
    clock_timer: RefCell<Option<glib::SourceId>>,
    /// Grows each time a wallpaper is drawn again: surfaces reload their
    /// glass slice with `?v=<it>`.
    glass_version: Cell<u32>,
    /// Kept: its `changed` signal stops when the last reference goes.
    app_monitor: RefCell<Option<gio::AppInfoMonitor>>,
    /// The app menus' D-Bus server and the connection it is served on
    /// (set when the bus answers).
    appmenu: RefCell<Option<AppMenuHandle>>,
    /// The Wi-Fi tokens each surface was given with its latest list.
    wifi_tokens: RefCell<WifiTokens>,
    /// The panels between opens (a view is freed a while after its panel
    /// closes), and what the control centre shows besides Wi-Fi.
    panel: RefCell<PanelHost>,
    control: RefCell<ControlState>,
    /// Kept: Focus and Night light follow the settings while it lives.
    control_settings: RefCell<Option<gio::Settings>>,
    /// Night light's gamma controls, as the Wayland worker last reported.
    gamma: RefCell<Vec<GammaInfo>>,
    /// Night light as last handed to the Wayland worker (test hooks).
    night_light_state: Cell<(bool, u32)>,
    /// The `org.freedesktop.Notifications` server and its store.
    notifications: Rc<Notifications>,
    /// Crash and out-of-memory notices, and the low-disk notice (kept
    /// while the shell runs).
    sysnotice: RefCell<Option<Rc<sysnotice::Watcher>>>,
    disk_monitor: RefCell<Option<Rc<disk::Monitor>>>,
    /// The OSD's last level, whether its page is ready, and the timer
    /// that closes it.
    osd_last: RefCell<Option<Event>>,
    osd_ready: Cell<bool>,
    osd_timer: RefCell<Option<glib::SourceId>>,
    /// Volume and brightness key presses not yet applied.
    volume_steps: Steps,
    brightness_steps: Steps,
    /// The tokens of the command bar's latest results, and the number of
    /// its latest search (an older one's results are never shown).
    results: RefCell<ResultTokens>,
    search_gen: Cell<u32>,
    /// The search reading files now, and those waiting for it (by search
    /// number), told whether to read (true) or that a newer one replaced
    /// them (false).
    file_search: RefCell<OneSearch>,
    file_turns: RefCell<std::collections::HashMap<u32, async_channel::Sender<bool>>>,
    /// The command bar's page said its Actions menu is open; the timer that
    /// closes the bar if the page doesn't close the menu on Esc.
    cmdbar_menu: Cell<bool>,
    esc_timer: RefCell<Option<glib::SourceId>>,
    /// The Esc presses on the command bar since it opened (a second one
    /// within a second always closes it).
    esc_keys: RefCell<EscKeys>,
    /// The command bar's mode and what was typed in it: a list that
    /// changes while that mode shows (clipboard, windows) is sent again.
    cmdbar_query: RefCell<(SearchMode, String)>,
    /// The clipboard history as the Wayland worker last sent it (`None`:
    /// no data control, so no history). Its contents never leave the
    /// shell, except back to the clipboard.
    clip_items: RefCell<Option<Vec<clipboard::Item>>>,
    /// The user's snippets, read when first needed.
    snippets: RefCell<Option<snippets::Store>>,
    /// The installed apps are being read off the main loop (for Windows
    /// mode's names).
    apps_loading: Cell<bool>,
    /// The compositor is Pikko's and can place windows (it offers
    /// `pikko_shell_control_v1`); false on stock labwc.
    can_place: Cell<bool>,
    /// Computer control: the bar's state and events, how many calls the
    /// service answered, the timer that looks for a share while a session
    /// or look runs, and its latest answer.
    cc: RefCell<CcState>,
    cc_calls: Cell<u32>,
    cc_poll_timer: RefCell<Option<glib::SourceId>>,
    cc_share: RefCell<Option<(std::time::Instant, bool)>>,
    /// The helper's bus name being watched, and the watchdog timer (Task 36).
    cc_watch: RefCell<Option<(String, gio::WatcherId)>>,
    cc_dog: RefCell<Option<glib::SourceId>>,
    /// The teach layer's marks and whether a picture hides it (PAP Task 31).
    teach: RefCell<teach::TeachState>,
    /// Shut down, Restart and Log out under way, the restart toast, and
    /// "Pikko was updated".
    power: RefCell<power::PowerState>,
    /// What rings, and its card.
    ring: RefCell<ring::RingState>,
    /// GNOME's accessibility settings as last read (Task 31), and what
    /// keeps them followed.
    a11y: Cell<A11yPrefs>,
    a11y_watch: RefCell<Option<a11y::Watch>>,
    /// The shell-owned spaces (named sets of windows, for this session)
    /// and what the overview keeps between its opens.
    spaces: RefCell<pikko_syscore::spaces::Spaces>,
    overview: RefCell<overview::OverviewState>,
    /// First-run (SP3): the gate's state, the overlay's covers, the tour chip.
    first_run: RefCell<first_run::FirstRunHost>,
}

/// Key presses that add up while one is being applied.
#[derive(Default)]
struct Steps {
    busy: Cell<bool>,
    pending: Cell<i32>,
}

impl Steps {
    /// Adds `step`; true when nothing is applying them (the caller starts).
    fn add(&self, step: i32) -> bool {
        let max = pikko_shell_core::shellctl::MAX_STEP;
        self.pending
            .set((self.pending.get().saturating_add(step)).clamp(-max, max));
        !self.busy.replace(true)
    }

    /// The steps to apply next, or `None` (and no longer busy) when there
    /// are none.
    fn next(&self) -> Option<i32> {
        let step = self.pending.replace(0);
        if step == 0 {
            self.busy.set(false);
            None
        } else {
            Some(step)
        }
    }
}

impl Host {
    /// The host for `app`, serving `assets` on `pikko://`. Refused while a
    /// WebKit inspector variable is set (builds without test hooks).
    pub fn new(
        app: &gtk4::Application,
        assets: &'static [scheme::Asset],
    ) -> Result<Rc<Host>, view::InspectorEnabled> {
        let views = ShellViews::new()?;
        // Keys the embedded assets lack: wallpaper slices and thumbnails, and
        // the menu bar's background items' icons.
        let dynamic = |key: &str| {
            Wallpapers::serve(key).or_else(|| crate::services::background::serve_icon(key))
        };
        scheme::register(views.context(), assets, Rc::new(dynamic));
        Ok(Rc::new(Host {
            app: app.clone(),
            views: RefCell::new(views),
            open: RefCell::new(Vec::new()),
            wallpapers: RefCell::new(Vec::new()),
            icons: RefCell::new(None),
            wallpaper_settings: RefCell::new(None),
            icons_setting: RefCell::new(None),
            dock_autohide: Cell::new(false),
            dock_autohide_setting: RefCell::new(None),
            lid_policy: RefCell::new(None),
            windows: RefCell::new(Toplevels::default()),
            hidden: RefCell::new(hidden::tracker()),
            hidden_ticking: Cell::new(false),
            wl: RefCell::new(None),
            pap_rights: RefCell::new(None),
            wallpapers_on: Cell::new(false),
            menubars_on: Cell::new(false),
            docks_on: Cell::new(false),
            unnamed: RefCell::new(Vec::new()),
            screens: RefCell::new(None),
            card_head: RefCell::new(None),
            card_window: RefCell::new(None),
            toast_window: RefCell::new(None),
            toast_text: RefCell::new(String::new()),
            toast_timer: RefCell::new(None),
            mirrors: RefCell::new(Vec::new()),
            mirror_restarts: RefCell::new(std::collections::HashMap::new()),
            mirrors_given_up: RefCell::new(Vec::new()),
            mirror_windows: RefCell::new(MirrorWindows::default()),
            window_moves: RefCell::new(WindowMoves::default()),
            can_place: Cell::new(false),
            panel_lost: RefCell::new(None),
            appsgrid_side: Cell::new(false),
            presenting_held: Cell::new(false),
            slide_show: RefCell::new(None),
            menubar: RefCell::new(MenuBarState::default()),
            indicator: Cell::new(IndicatorKind::Off),
            privacy: RefCell::new(PrivacyUse::default()),
            phones: RefCell::new(Vec::new()),
            assistant: RefCell::new(None),
            ask_placeholder: RefCell::new(ask_placeholder(None)),
            #[cfg(feature = "test-hooks")]
            canned_asks: RefCell::new(Vec::new()),
            dock: RefCell::new(DockState::default()),
            dock_agent: RefCell::new(DockAgent::new()),
            dock_settings: RefCell::new(None),
            recorder: RefCell::new(Recorder::default()),
            dock_engaged: Cell::new(false),
            dock_page: RefCell::new(None),
            dock_backlog: RefCell::new(Vec::new()),
            homes_on: Cell::new(false),
            home_tokens: RefCell::new(pikko_shell_core::home::FileTokens::default()),
            home_jobs: RefCell::new(Vec::new()),
            question_mark: RefCell::new(pikko_shell_core::home::QuestionMark::default()),
            home_panel: Cell::new(false),
            home_panel_saw_window: Cell::new(false),
            home_engaged: Cell::new(None),
            home_trail: RefCell::new(Default::default()),
            home_front: RefCell::new(Default::default()),
            web_deaths: RefCell::new(WebDeaths::default()),
            menubar_engaged: RefCell::new(None),
            clock_settings: RefCell::new(None),
            clock_zone: RefCell::new(None),
            clock_timer: RefCell::new(None),
            app_monitor: RefCell::new(None),
            appmenu: RefCell::new(None),
            glass_version: Cell::new(0),
            wifi_tokens: RefCell::new(WifiTokens::default()),
            panel: RefCell::new(PanelHost::default()),
            control: RefCell::new(ControlState::default()),
            control_settings: RefCell::new(None),
            gamma: RefCell::new(Vec::new()),
            night_light_state: Cell::new((false, 0)),
            notifications: Notifications::new(),
            sysnotice: RefCell::new(None),
            disk_monitor: RefCell::new(None),
            osd_last: RefCell::new(None),
            osd_ready: Cell::new(false),
            osd_timer: RefCell::new(None),
            volume_steps: Steps::default(),
            brightness_steps: Steps::default(),
            results: RefCell::new(ResultTokens::default()),
            search_gen: Cell::new(0),
            file_search: RefCell::new(OneSearch::default()),
            file_turns: RefCell::new(std::collections::HashMap::new()),
            cmdbar_menu: Cell::new(false),
            esc_timer: RefCell::new(None),
            esc_keys: RefCell::new(EscKeys::default()),
            cmdbar_query: RefCell::new((SearchMode::All, String::new())),
            clip_items: RefCell::new(None),
            snippets: RefCell::new(None),
            apps_loading: Cell::new(false),
            cc: RefCell::new(CcState::default()),
            cc_calls: Cell::new(0),
            cc_poll_timer: RefCell::new(None),
            cc_share: RefCell::new(None),
            cc_watch: RefCell::new(None),
            cc_dog: RefCell::new(None),
            teach: RefCell::new(teach::TeachState::default()),
            power: RefCell::new(power::PowerState::default()),
            ring: RefCell::new(ring::RingState::default()),
            a11y: Cell::new(A11yPrefs::default()),
            a11y_watch: RefCell::new(None),
            spaces: RefCell::new(pikko_syscore::spaces::Spaces::new()),
            overview: RefCell::new(overview::OverviewState::default()),
            first_run: RefCell::new(first_run::FirstRunHost::default()),
        }))
    }

    /// Opens `pikko://shell/<dir>/<query>` (the surface's own folder) on a new layer
    /// window of `size`. The window is shown once the page has loaded and is
    /// forgotten when it closes.
    pub fn open_web(
        self: &Rc<Self>,
        surface: Surface,
        spec: &LayerSpec,
        size: (i32, i32),
        query: &str,
    ) -> gtk4::Window {
        let window = layer::layer_window(&self.app, spec);
        window.set_default_size(size.0, size.1);
        let view = self.web_view_in(surface, &window);
        // A surface that may ask for native fields shows its page in an
        // overlay (made by `web_view_in`), so the fields can be drawn above it.
        let native = if native::has_native_slots(surface) {
            window
                .child()
                .and_then(|c| c.downcast::<gtk4::Overlay>().ok())
                .map(|overlay| Rc::new(native::NativeSurface::new(&overlay)))
        } else {
            None
        };

        // A panel hides on close (its own handler, after this one) and
        // stays listed; anything else is forgotten.
        let host: Weak<Host> = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if !panel::is_panel(surface)
                && let Some(host) = host.upgrade()
            {
                host.open.borrow_mut().retain(|o| &o.window != w);
                // A home or dock that goes (a layout switch, its screen
                // went) changes where the home's questions are seen.
                if matches!(surface, Surface::Home | Surface::Dock) {
                    host.refresh_question_mark();
                }
            }
            glib::Propagation::Proceed
        });
        self.open.borrow_mut().push(OpenSurface {
            surface,
            window: window.clone(),
            view: Some(view.clone()),
            native,
        });
        if matches!(surface, Surface::Home | Surface::Dock) {
            self.refresh_question_mark();
        }
        protect_window(surface, &window);
        view.load_uri(&format!("{}{query}", scheme::surface_prefix(surface)));
        window
    }

    /// A new view for `surface`, the child of `window`, shown once its
    /// page has loaded (the caller loads it).
    fn web_view_in(self: &Rc<Self>, surface: Surface, window: &gtk4::Window) -> WebView {
        let view = self.views.borrow_mut().create(surface);
        // The page scales its own text (the a11y event): WebKit's zoom by
        // GTK's font DPI is undone.
        view.set_zoom_level(web_zoom_level(font_dpi()));
        view::bridge_attach(
            &view,
            surface,
            handler(Rc::downgrade(self), surface, Some(window.downgrade())),
        );
        // A surface that may ask for native fields shows its page in an
        // overlay, so the fields can be drawn above it; a page made again
        // after a web process death goes into the same overlay.
        if native::has_native_slots(surface) {
            let overlay = window
                .child()
                .and_then(|c| c.downcast::<gtk4::Overlay>().ok())
                .unwrap_or_else(|| {
                    let o = gtk4::Overlay::new();
                    window.set_child(Some(&o));
                    o
                });
            overlay.set_child(Some(&view));
        } else {
            window.set_child(Some(&view));
        }
        // WebKit keeps a text widget of its own inside each view (for input
        // methods), with no name: no place for a screen reader to land
        // (Task 31). Hidden from assistive technology once it exists.
        view.connect_map(|v| hide_inner_text(v.upcast_ref()));
        view::present_when_loaded(&view, window);
        // A page that dies can't give back a keyboard the host gave it;
        // then it is loaded again (or the shell exits; see `web_died`).
        // The page it shows (with its query), kept here: a view whose web
        // process died no longer says.
        let page = Rc::new(RefCell::new(String::new()));
        let p = page.clone();
        view.connect_load_changed(move |v, e| {
            if e == webkit6::LoadEvent::Committed
                && let Some(uri) = v.uri().filter(|u| u.starts_with(scheme::SHELL_PREFIX))
            {
                *p.borrow_mut() = uri.to_string();
            }
        });
        let w = window.downgrade();
        let host = Rc::downgrade(self);
        let loaded = Cell::new(self.web_deaths.borrow().generation());
        view.connect_web_process_terminated(move |v, reason| {
            if let Some(w) = w.upgrade() {
                release_keyboard(&w);
                // Its page's PAP tree goes with it, before the view is made
                // again (the new page opens a fresh one).
                crate::pap::release(&w);
                if let Some(host) = host.upgrade() {
                    let page = page.borrow().clone();
                    host.web_died(surface, v, &w, &loaded, page, reason);
                }
            }
        });
        view
    }

    /// A page's web process died. All surfaces share it, so every view is
    /// told; whatever keyboard its surface held is given back at once
    /// (the host's own books too). Then each page is made again on a new
    /// web process (one for all, as at start): a new view in the same
    /// window loading `page` again, which once ready is given its state
    /// again (`surface_ready`). A hidden panel's view is freed instead (it
    /// loads when the panel opens) and the OSD closes. A second death
    /// within [`WEB_DEATH_WINDOW`] exits the shell with an error: systemd
    /// restarts it, then the safe desktop takes over (pikko-shell.service's
    /// start limit).
    ///
    /// [`WEB_DEATH_WINDOW`]: pikko_shell_core::webproc::WEB_DEATH_WINDOW
    fn web_died(
        self: &Rc<Self>,
        surface: Surface,
        view: &WebView,
        window: &gtk4::Window,
        loaded: &Cell<u64>,
        page: String,
        reason: webkit6::WebProcessTerminationReason,
    ) {
        let before = self.web_deaths.borrow().generation();
        let death = self
            .web_deaths
            .borrow_mut()
            .died(loaded.get(), std::time::Instant::now());
        let after = self.web_deaths.borrow().generation();
        loaded.set(after);
        if death == Death::Exit {
            eprintln!(
                "pikko-shell: the web process died again ({reason:?}) soon after the last time; \
                 exiting so the shell is started again"
            );
            std::process::exit(1);
        }
        if after != before {
            eprintln!("pikko-shell: the web process died ({reason:?}); loading every page again");
            // Views made from now on start a new web process, together
            // (reloading the old views would start one each).
            self.views.borrow_mut().process_died();
        }
        match surface {
            Surface::Dock | Surface::Home => self.release_dock_keyboard(),
            Surface::MenuBar if self.menubar_engaged.borrow().as_ref() == Some(window) => {
                self.release_menubar_keyboard();
            }
            _ => {}
        }
        if self.dock_page.borrow().as_ref() == Some(window) {
            self.dock_page.take();
        }
        if surface == Surface::Osd {
            self.osd_ready.set(false);
        }
        // After the signal: every view is told (and gives back its
        // keyboard) first.
        let host = Rc::downgrade(self);
        let (view, window) = (view.downgrade(), window.downgrade());
        glib::idle_add_local_once(move || {
            if let (Some(host), Some(view), Some(window)) =
                (host.upgrade(), view.upgrade(), window.upgrade())
            {
                host.remake_page(surface, &window, &view, page);
            }
        });
    }

    /// Makes `old`'s page in `window` again, as [`web_died`](Self::web_died)
    /// says (unless the window closed or got another view since).
    fn remake_page(
        self: &Rc<Self>,
        surface: Surface,
        window: &gtk4::Window,
        old: &WebView,
        page: String,
    ) {
        let still = self
            .open
            .borrow()
            .iter()
            .any(|o| &o.window == window && o.view.as_ref() == Some(old));
        if !still {
            return;
        }
        if surface == Surface::Osd {
            window.close();
            return;
        }
        if panel::is_panel(surface) && !window.is_visible() {
            self.free_panel_view(surface);
            return;
        }
        let uri = if page.is_empty() {
            scheme::surface_prefix(surface)
        } else {
            page
        };
        let view = self.web_view_in(surface, window);
        for o in self.open.borrow_mut().iter_mut() {
            if &o.window == window {
                o.view = Some(view.clone());
            }
        }
        view.load_uri(&uri);
    }

    /// A panel's window and view, open or hidden.
    fn panel_entry(&self, surface: Surface) -> Option<(gtk4::Window, Option<WebView>)> {
        self.open
            .borrow()
            .iter()
            .find(|o| o.surface == surface)
            .map(|o| (o.window.clone(), o.view.clone()))
    }

    /// Super+C, or the menu bar's button: the control centre opens on
    /// `monitor` (the compositor's choice when `None`), or closes when it
    /// is open.
    pub fn toggle_control_centre(self: &Rc<Self>, monitor: Option<gdk::Monitor>) {
        self.toggle_panel(Surface::ControlCentre, monitor);
    }

    /// Super+N, or the menu bar's clock: the notification history opens on
    /// `monitor` (the compositor's choice when `None`), or closes when it
    /// is open.
    pub fn toggle_notifications(self: &Rc<Self>, monitor: Option<gdk::Monitor>) {
        self.toggle_panel(Surface::NotificationHistory, monitor);
    }

    /// Super+Space: the command bar opens on the
    /// screen in use (the compositor's choice: the one under the pointer),
    /// or closes when it is open.
    pub fn toggle_command_bar(self: &Rc<Self>) {
        self.toggle_panel(Surface::CommandBar, None);
    }

    /// The home's All apps: the whole Apps grid opens on the screen in use,
    /// or closes when it is open.
    pub fn toggle_apps_grid(self: &Rc<Self>) {
        self.toggle_appsgrid(false);
    }

    /// The dock's All apps: the Apps grid opens as the side panel on the
    /// screen in use, or closes when it is open (either way: its own All
    /// apps turns the panel into the whole grid on the page itself).
    pub fn toggle_apps_side(self: &Rc<Self>) {
        self.toggle_appsgrid(true);
    }

    fn toggle_appsgrid(self: &Rc<Self>, side: bool) {
        let showing = self.panel_entry(Surface::AppsGrid).is_some_and(|(w, _)| {
            w.is_visible() && !self.panel.borrow().is_closing(Surface::AppsGrid)
        });
        // Closing leaves the way it opened as it was.
        if !showing {
            self.appsgrid_side.set(side);
        }
        self.toggle_panel(Surface::AppsGrid, None);
    }

    /// What follows a panel's page: for the Apps grid, the way it opens.
    fn panel_query(&self, surface: Surface) -> &'static str {
        if surface == Surface::AppsGrid {
            crate::surfaces::appsgrid::page_query(self.appsgrid_side.get())
        } else {
            ""
        }
    }

    /// The page a panel loads.
    fn panel_page(&self, surface: Surface) -> String {
        format!(
            "{}{}",
            scheme::surface_prefix(surface),
            self.panel_query(surface)
        )
    }

    fn toggle_panel(self: &Rc<Self>, surface: Surface, monitor: Option<gdk::Monitor>) {
        match self.panel_entry(surface) {
            // A panel that is already playing its exit opens again.
            Some((w, _)) if w.is_visible() && !self.panel.borrow().is_closing(surface) => {
                self.hide_panel(&w);
            }
            _ => self.open_panel(surface, monitor),
        }
    }

    fn open_panel(self: &Rc<Self>, surface: Surface, monitor: Option<gdk::Monitor>) {
        // One panel at a time: another one open closes.
        for other in panel::PANELS.into_iter().filter(|s| *s != surface) {
            // At once: the other one's exit would overlap this one's enter
            // with two exclusive keyboards.
            if let Some((w, _)) = self.panel_entry(other) {
                self.hide_panel_now(&w);
            }
        }
        // Opened again while it was playing its exit: that is cancelled.
        self.panel.borrow_mut().cancel_closing(surface);
        // The command bar's view is kept from its first open, not its close.
        if panel::frees_after_close(surface) {
            self.panel.borrow_mut().cancel_free(surface);
        }
        if let Some((w, view)) = self.panel_entry(surface) {
            let here = layer::layer_spec(&w).map(|s| s.monitor);
            if here.as_ref() == Some(&monitor) {
                match view {
                    // Hidden a moment ago but asked for the other way (the
                    // Apps grid as the side panel, or the whole grid): its
                    // page loads again that way.
                    Some(view)
                        if surface == Surface::AppsGrid
                            && view.uri().is_some_and(|u| {
                                crate::surfaces::appsgrid::is_side_page(&u)
                                    != self.appsgrid_side.get()
                            }) =>
                    {
                        w.present();
                        view.load_uri(&self.panel_page(surface));
                    }
                    // Hidden a moment ago: back at once, as it was.
                    Some(view) => {
                        w.present();
                        // Its page plays the enter again (a stale exit is
                        // cleared too, so it is never left invisible).
                        view::motion(&view, view::Motion::Enter);
                        self.panel_opened(surface);
                    }
                    // Freed: the page loads again in the same window.
                    None => {
                        let view = self.web_view_in(surface, &w);
                        for o in self.open.borrow_mut().iter_mut() {
                            if o.window == w {
                                o.view = Some(view.clone());
                            }
                        }
                        view.load_uri(&self.panel_page(surface));
                        self.panel_view_created(surface);
                    }
                }
                return;
            }
            // Asked for on another screen: start again there.
            self.panel.borrow_mut().cancel_free(surface);
            self.panel.borrow_mut().take_expired(surface);
            self.open.borrow_mut().retain(|o| o.window != w);
            w.destroy();
        }
        let size = panel::size(monitor.as_ref());
        let query = self.panel_query(surface);
        let window = self.open_web(
            surface,
            &panel::spec(surface, monitor.as_ref()),
            size,
            query,
        );
        self.panel_view_created(surface);
        // The user's ways of closing it (its keys, the page's Close, another
        // panel) hide it directly: a close asked of the window while it
        // shows is the compositor's (its screen went), so it opens again on
        // the main display.
        let host = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if let Some(host) = host.upgrade() {
                if w.is_visible() {
                    host.panel_was_lost(surface, w);
                } else {
                    host.hide_panel(w);
                }
            }
            glib::Propagation::Stop
        });
        // Esc always closes it, even if the page is stuck: seen here first.
        // The command bar's page gets it only while its Actions menu is
        // open, and only for a moment (see `cmdbar_escape`).
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let host = Rc::downgrade(self);
        keys.connect_key_pressed(move |c, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(host) = host.upgrade()
                && let Some(w) = c.widget().and_downcast::<gtk4::Window>()
            {
                if surface == Surface::CommandBar && host.cmdbar_escape(&w) {
                    return glib::Propagation::Proceed;
                }
                host.hide_panel(&w);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        // Each time it shows, the page has the keyboard (Esc, the arrows).
        window.connect_map(|w| {
            if let Some(child) = w.child() {
                child.grab_focus();
            }
        });
    }

    /// A panel's page is ready, or a hidden panel shows again: it gets
    /// what it shows.
    fn panel_opened(self: &Rc<Self>, surface: Surface) {
        match surface {
            Surface::ControlCentre => self.refresh_control(true),
            Surface::NotificationHistory => {
                let ev = self.notifications.history();
                self.emit_to(Surface::NotificationHistory, &ev);
            }
            // Opened: an empty field, and what shows before anything is
            // typed (the most used apps, recent files).
            Surface::CommandBar => {
                self.emit_to(Surface::CommandBar, &self.dock_shown_event());
                let host = self.clone();
                glib::MainContext::default().spawn_local(async move {
                    let _ = host.search(Surface::CommandBar, String::new()).await;
                });
            }
            Surface::WallpaperPicker => {
                self.emit_to(Surface::WallpaperPicker, &self.wallpaper_event(true));
            }
            Surface::Overview => self.overview_opened(),
            Surface::AppsGrid => {
                self.emit_to(Surface::AppsGrid, &self.dock_shown_event());
                self.appsgrid_opened();
            }
            Surface::ScreenshotBar => self.shotbar_opened(),
            _ => {}
        }
    }

    /// A panel got a new web view. The command bar's is kept
    /// [`cmdbar::keep`] from now, then freed (at once if it is closed then,
    /// else when it closes).
    fn panel_view_created(self: &Rc<Self>, surface: Surface) {
        if panel::frees_after_close(surface) {
            return;
        }
        self.panel.borrow_mut().take_expired(surface);
        let host = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(cmdbar::keep(), move || {
            let Some(host) = host.upgrade() else { return };
            // This timer is done; forget it rather than remove it.
            let _done = host.panel.borrow_mut().forget(surface);
            let closed = host
                .panel_entry(surface)
                .is_some_and(|(w, _)| !w.is_visible());
            if closed {
                host.free_panel_view(surface);
            } else {
                host.panel.borrow_mut().set_expired(surface);
            }
        });
        self.panel.borrow_mut().set_free(surface, timer);
    }

    /// The panel closes: its page plays its exit, then (after
    /// [`panel::EXIT`]) it is hidden by [`Self::hide_panel_now`]. A panel
    /// whose page isn't there (freed) or isn't on screen is hidden at once.
    fn hide_panel(self: &Rc<Self>, w: &gtk4::Window) {
        if !w.is_visible() {
            return;
        }
        let found = self
            .open
            .borrow()
            .iter()
            .find(|o| &o.window == w)
            .map(|o| (o.surface, o.view.clone()));
        let Some((surface, view)) = found else {
            return;
        };
        if self.panel.borrow().is_closing(surface) {
            return;
        }
        let Some(view) = view.filter(|_| w.is_mapped()) else {
            self.hide_panel_now(w);
            return;
        };
        view::motion(&view, view::Motion::Exit);
        let host = Rc::downgrade(self);
        let window = w.downgrade();
        let timer = glib::timeout_add_local_once(panel::EXIT, move || {
            if let Some(host) = host.upgrade() {
                // This timer is done; forget it rather than remove it.
                let _done = host.panel.borrow_mut().forget_closing(surface);
                if let Some(w) = window.upgrade() {
                    host.hide_panel_now(&w);
                }
            }
        });
        self.panel.borrow_mut().set_closing(surface, timer);
    }

    /// The panel is hidden now, its view freed after
    /// [`panel::FREE_AFTER`] unless it opens again first.
    fn hide_panel_now(self: &Rc<Self>, w: &gtk4::Window) {
        if !w.is_visible() {
            return;
        }
        let Some(surface) = self
            .open
            .borrow()
            .iter()
            .find(|o| &o.window == w)
            .map(|o| o.surface)
        else {
            return;
        };
        w.set_visible(false);
        if surface == Surface::CommandBar {
            self.cmdbar_closed();
        }
        // The overview's view goes at once (0 at rest), not after a minute.
        if panel::frees_at_once(surface) {
            self.panel.borrow_mut().cancel_free(surface);
            match surface {
                Surface::Overview => self.overview_closed(),
                Surface::ScreenshotBar => self.shotbar_closed(),
                _ => self.appsgrid_closed(),
            }
            return;
        }
        if !panel::frees_after_close(surface) {
            // Its time ran out while it was open: freed now.
            if self.panel.borrow_mut().take_expired(surface) {
                self.free_panel_view(surface);
            }
            return;
        }
        let host = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(panel::FREE_AFTER, move || {
            if let Some(host) = host.upgrade() {
                // This timer is done; forget it rather than remove it.
                let _done = host.panel.borrow_mut().forget(surface);
                host.free_panel_view(surface);
            }
        });
        self.panel.borrow_mut().set_free(surface, timer);
    }

    /// Drops the hidden panel's web view (the window stays, empty).
    fn free_panel_view(&self, surface: Surface) {
        let freed: Vec<(gtk4::Window, WebView)> = self
            .open
            .borrow_mut()
            .iter_mut()
            .filter(|o| o.surface == surface && !o.window.is_visible())
            .filter_map(|o| {
                let v = o.view.take()?;
                o.window.set_child(None::<&gtk4::Widget>);
                Some((o.window.clone(), v))
            })
            .collect();
        // The last references: the views (and their pages) go here, and
        // with them their PAP trees.
        for (w, _) in &freed {
            crate::pap::release(w);
        }
        drop(freed);
        // Its results go with it.
        self.results.borrow_mut().clear(surface);
    }

    /// The panel `surface` was closed by the compositor while open (its
    /// screen went): hidden, and opened again on the main display once the
    /// screens have settled (at the latest after [`PANEL_RETURN`]).
    fn panel_was_lost(self: &Rc<Self>, surface: Surface, w: &gtk4::Window) {
        let from = layer::layer_monitor(w);
        // The compositor already took it away: no exit to play.
        self.panel.borrow_mut().cancel_closing(surface);
        self.hide_panel_now(w);
        *self.panel_lost.borrow_mut() = Some((surface, from));
        let host = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(host) = host.upgrade() {
                host.restore_lost_panel(false);
            }
        });
        let host = Rc::downgrade(self);
        glib::timeout_add_local_once(PANEL_RETURN, move || {
            if let Some(host) = host.upgrade() {
                host.restore_lost_panel(true);
            }
        });
    }

    /// A lost panel opens again on the main display, with the keyboard (its
    /// Esc and keys work as ever). While its own screen still looks like
    /// the main display (the compositor's news not all in yet), it waits,
    /// unless `force`.
    fn restore_lost_panel(self: &Rc<Self>, force: bool) {
        let Some((surface, from)) = self.panel_lost.borrow().clone() else {
            return;
        };
        let current = current_monitors();
        let Some(main) = self.main_of(&current) else {
            return;
        };
        let from_here = from
            .as_ref()
            .is_some_and(|m| m.is_valid() && current.contains(m));
        if !force && from.as_ref() == Some(&main) && from_here {
            return;
        }
        self.panel_lost.take();
        // Closed by the user meanwhile (or open again): nothing to do.
        if self
            .panel_entry(surface)
            .is_some_and(|(w, _)| w.is_visible())
        {
            return;
        }
        self.open_panel(surface, Some(main));
    }

    /// A panel still showing on a screen that went is lost too (whether or
    /// not the compositor closed it).
    fn sync_panels(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let lost: Vec<(Surface, gtk4::Window)> = self
            .open
            .borrow()
            .iter()
            .filter(|o| panel::is_panel(o.surface) && o.window.is_visible())
            .filter(|o| {
                layer::layer_spec(&o.window)
                    .and_then(|s| s.monitor)
                    .is_some_and(|m| !m.is_valid() || !current.contains(&m))
            })
            .map(|o| (o.surface, o.window.clone()))
            .collect();
        for (surface, w) in lost {
            self.panel_was_lost(surface, &w);
        }
        self.restore_lost_panel(false);
    }

    /// The main display: the dock's, the banners' and the OSD's (and the
    /// desktop icons', Task 27).
    fn main_monitor(&self) -> Option<gdk::Monitor> {
        let current: Vec<gdk::Monitor> = gdk::Display::default()?
            .monitors()
            .iter::<gdk::Monitor>()
            .filter_map(Result::ok)
            .collect();
        self.main_of(&current)
    }

    /// The main display among `current`: the one the screens' layout says
    /// (see [`Host::arrange_screens`]), else the first one listed.
    fn main_of(&self, current: &[gdk::Monitor]) -> Option<gdk::Monitor> {
        let main = self.main_name();
        main.and_then(|name| {
            current
                .iter()
                .find(|m| m.connector().is_some_and(|c| c.as_str() == name))
        })
        .or_else(|| current.first())
        .cloned()
    }

    /// The main display's connector, when the shell arranges the screens.
    fn main_name(&self) -> Option<String> {
        self.screens
            .borrow()
            .as_ref()
            .and_then(|s| s.main().map(str::to_owned))
    }

    /// The notification store changed: the banners surface opens while a
    /// banner shows (and closes when none does), and the banners and the
    /// history panel get what they show now.
    fn notifications_changed(self: &Rc<Self>) {
        let showing = self.notifications.has_banners();
        if showing && !self.has_open(Surface::Banners) {
            if let Some(monitor) = self.main_monitor() {
                let window = self.open_web(
                    Surface::Banners,
                    &banners::spec(&monitor),
                    (banners::WIDTH, banners::START_HEIGHT),
                    "",
                );
                window.set_margin(Edge::Top, self.ring_above(&monitor));
            }
        } else if !showing {
            self.close_all(Surface::Banners);
        }
        self.emit_to(Surface::Banners, &self.notifications.banners());
        self.emit_to(Surface::NotificationHistory, &self.notifications.history());
        // A hold may have come on or gone (locked, presenting): presenting
        // keeps the screens on, what rings is the lock screen's or shows no
        // names, and the restart toast waits for the hold and for the card.
        idle::set_presenting(self.notifications.holding(HoldReason::Presenting));
        self.ring_sync();
        self.restart_toast_sync();
    }

    /// Closes (and forgets) every surface of kind `surface`.
    fn close_all(&self, surface: Surface) {
        let windows: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| o.surface == surface)
            .map(|o| o.window.clone())
            .collect();
        for w in windows {
            w.close();
        }
    }

    /// Closes a window that is not a panel (a dialog, a toast, the
    /// computer-control bar) the way [`Self::hide_panel`] hides one: its page
    /// plays its exit (`__pikkoMotion("exit")`), and after [`panel::EXIT`]
    /// the window closes. It closes at once when the person has reduced
    /// motion or animations off, when its page isn't drawn, or when the
    /// window isn't on screen.
    pub(super) fn close_with_exit(&self, w: &gtk4::Window) {
        self.close_with_exit_unless(w, || false);
    }

    /// [`Self::close_with_exit`], but the window stays open if `keep` says so
    /// when the exit is over (it was wanted again meanwhile).
    pub(super) fn close_with_exit_unless(
        &self,
        w: &gtk4::Window,
        keep: impl Fn() -> bool + 'static,
    ) {
        let prefs = self.a11y.get();
        let view = self
            .open
            .borrow()
            .iter()
            .find(|o| &o.window == w)
            .and_then(|o| o.view.clone());
        let Some(view) =
            view.filter(|_| w.is_mapped() && !prefs.reduced_motion && prefs.enable_animations)
        else {
            close_now(w);
            return;
        };
        view::motion(&view, view::Motion::Exit);
        let window = w.downgrade();
        glib::timeout_add_local_once(panel::EXIT, move || {
            if let Some(w) = window.upgrade()
                && !keep()
            {
                w.close();
            }
        });
    }

    /// A volume or brightness key changed `kind` to `percent`: the OSD
    /// shows it (opening on the main screen if it isn't open) and closes
    /// [`OSD_SHOWN`] after the last change.
    fn show_osd(self: &Rc<Self>, kind: OsdKind, percent: u8) {
        let ev = osd_event(kind, percent);
        *self.osd_last.borrow_mut() = Some(ev.clone());
        if self.has_open(Surface::Osd) {
            // Still loading: it shows the latest level once ready.
            if self.osd_ready.get() {
                self.emit_to(Surface::Osd, &ev);
                self.close_osd_after(OSD_SHOWN);
            }
            return;
        }
        let Some(monitor) = self.main_monitor() else {
            return;
        };
        self.osd_ready.set(false);
        self.open_web(Surface::Osd, &osd::spec(&monitor), osd::SIZE, "");
        // Timed from when its page is ready; closed anyway if it never is.
        self.close_osd_after(osd::LOAD_GRACE);
    }

    /// The OSD's page is ready: the level, and its time starts.
    fn osd_page_ready(self: &Rc<Self>) {
        self.osd_ready.set(true);
        let ev = self.osd_last.borrow().clone();
        if let Some(ev) = ev {
            self.emit_to(Surface::Osd, &ev);
        }
        self.close_osd_after(OSD_SHOWN);
    }

    fn close_osd_after(self: &Rc<Self>, after: std::time::Duration) {
        if let Some(t) = self.osd_timer.take() {
            t.remove();
        }
        let host = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(after, move || {
            if let Some(host) = host.upgrade() {
                // This timer is done; forget it rather than remove it.
                let _done = host.osd_timer.take();
                host.close_all(Surface::Osd);
            }
        });
        *self.osd_timer.borrow_mut() = Some(timer);
    }

    /// A volume key (`VolumeStep`): the volume moves by `step` points and
    /// the OSD shows it. Presses that come while one is being applied add
    /// up and are applied next, so none is lost.
    pub fn volume_step(self: &Rc<Self>, step: i32) {
        if !self.volume_steps.add(step) {
            return;
        }
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(step) = host.volume_steps.next() {
                let Some((now, muted)) = sound::level().await else {
                    continue;
                };
                let level = stepped(now, step);
                if sound::set_volume(level).await.is_err() {
                    continue;
                }
                host.control.borrow_mut().volume = Some(level);
                host.control_changed();
                host.show_osd(volume_kind(muted), level);
            }
        });
    }

    /// The mute key: muted or unmuted, and the OSD shows which.
    pub fn mute_toggle(self: &Rc<Self>) {
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            if sound::toggle_mute().await.is_err() {
                return;
            }
            if let Some((level, muted)) = sound::level().await {
                host.show_osd(volume_kind(muted), level);
            }
        });
    }

    /// A brightness key (`BrightnessStep`): as [`volume_step`](Self::volume_step),
    /// through logind. No backlight: nothing happens.
    pub fn brightness_step(self: &Rc<Self>, step: i32) {
        if !self.brightness_steps.add(step) {
            return;
        }
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(step) = host.brightness_steps.next() {
                let Some(b) = brightness::backlight() else {
                    continue;
                };
                // At least one level per press, even on a coarse backlight.
                let value = b.stepped_value(step);
                let Ok(shown) = brightness::set_value(b, value).await else {
                    continue;
                };
                host.control.borrow_mut().brightness = Some(shown);
                host.control_changed();
                host.show_osd(OsdKind::Brightness, shown);
            }
        });
    }

    /// Reads what the control centre shows (Bluetooth, sound, brightness)
    /// and sends it; `opened` when the panel has just opened.
    fn refresh_control(self: &Rc<Self>, opened: bool) {
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let bt = bluez::powered().await;
            let volume = sound::volume().await;
            let outputs = sound::outputs().await;
            let bright = brightness::backlight().map(|b| b.percent());
            let ev = {
                let mut c = host.control.borrow_mut();
                c.bluetooth = bt;
                c.volume = volume;
                c.outputs = outputs;
                c.brightness = bright;
                c.event(opened)
            };
            host.emit_to(Surface::ControlCentre, &ev);
        });
    }

    /// Sends the control centre what it shows now (nothing read again).
    fn control_changed(&self) {
        let ev = self.control.borrow().event(false);
        self.emit_to(Surface::ControlCentre, &ev);
    }

    /// Focus and Night light from Pikko's settings, followed from now on;
    /// Night light is applied once the Wayland worker runs.
    pub fn start_control_state(self: &Rc<Self>) {
        let settings = panel::settings();
        if let Some(s) = &settings {
            {
                let mut c = self.control.borrow_mut();
                c.focus = s.boolean("focus");
                c.night_light = s.boolean("night-light");
            }
            self.notifications
                .set_hold(HoldReason::Focus, s.boolean("focus"));
            let host = Rc::downgrade(self);
            s.connect_changed(None, move |s, key| {
                let Some(host) = host.upgrade() else { return };
                match key {
                    "focus" => {
                        let on = s.boolean("focus");
                        host.control.borrow_mut().focus = on;
                        host.notifications.set_hold(HoldReason::Focus, on);
                    }
                    "night-light" | "night-light-temperature" => {
                        host.control.borrow_mut().night_light = s.boolean("night-light");
                        host.apply_night_light();
                    }
                    _ => return,
                }
                host.control_changed();
            });
        }
        *self.control_settings.borrow_mut() = settings;
    }

    fn night_light_temperature(&self) -> u32 {
        self.control_settings
            .borrow()
            .as_ref()
            .map_or(DEFAULT_NIGHT_LIGHT_TEMPERATURE, |s| {
                s.uint("night-light-temperature")
            })
    }

    /// Night light as the state says, on every screen.
    fn apply_night_light(&self) {
        let on = self.control.borrow().night_light;
        let temperature = on.then(|| self.night_light_temperature());
        // Recorded at the same call that programs the ramp (the rig's
        // headless output has no usable ramp to read back).
        self.night_light_state.set((on, temperature.unwrap_or(0)));
        self.window_command(WlCommand::NightLight(temperature));
    }

    /// Night light as the schedule says (see `services::night_light`):
    /// nothing is stored, the control centre shows it and the screens
    /// follow. Switching it by hand afterwards still works.
    fn set_night_light_scheduled(&self, on: bool) {
        self.control.borrow_mut().night_light = on;
        self.apply_night_light();
        self.control_changed();
    }

    /// Follows the night light schedule: looked at now (after the Wayland
    /// worker started, so the screens follow at once) and then every
    /// minute, and whenever a schedule setting changes.
    pub fn start_night_light_schedule(self: &Rc<Self>) {
        let Some(driver) = night_light::Driver::new() else {
            return;
        };
        let driver = Rc::new(driver);
        let look = {
            let host = Rc::downgrade(self);
            let driver = driver.clone();
            move || {
                if let (Some(on), Some(host)) = (driver.tick(), host.upgrade()) {
                    host.set_night_light_scheduled(on);
                }
            }
        };
        look();
        let timer = look.clone();
        glib::timeout_add_local(night_light::tick_period(), move || {
            timer();
            glib::ControlFlow::Continue
        });
        let changed = driver.clone();
        driver.settings().connect_changed(None, move |_, _| {
            changed.reset();
            look();
        });
    }

    /// Night light as last programmed (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn night_light_state(&self) -> (bool, u32) {
        self.night_light_state.get()
    }

    fn set_night_light(&self, on: bool) {
        self.control.borrow_mut().night_light = on;
        if let Some(s) = self.control_settings.borrow().as_ref()
            && s.set_boolean("night-light", on).is_err()
        {
            eprintln!("pikko-shell: Night light not saved");
        }
        self.apply_night_light();
    }

    fn set_focus(&self, on: bool) {
        self.control.borrow_mut().focus = on;
        self.notifications.set_hold(HoldReason::Focus, on);
        if let Some(s) = self.control_settings.borrow().as_ref()
            && s.set_boolean("focus", on).is_err()
        {
            eprintln!("pikko-shell: Focus not saved");
        }
    }

    /// "Where the AI may run": agentd's `SetDeviceOnly`.
    async fn set_device_only(&self, on: bool) -> Result<Value, String> {
        match self.agent_request(Request::SetDeviceOnly { on }).await {
            Ok(Response::Done { .. }) => {
                self.control.borrow_mut().device_only = Some(on);
                self.control_changed();
                Ok(json!(true))
            }
            Ok(Response::Refused { message, .. } | Response::Error { message }) => Err(message),
            Ok(_) => Err(NOT_SWITCHED_AI.to_owned()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The read-only tier summary, from agentd's `Tiers`.
    async fn agent_tiers(&self) -> Result<Value, String> {
        match self.agent_request(Request::Tiers).await {
            Ok(Response::Tiers(items)) => {
                serde_json::to_value(tier_summary(&items)).map_err(|e| e.to_string())
            }
            Ok(Response::Error { message }) => Err(message),
            Ok(_) => Err(NO_TIERS.to_owned()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Serves `org.freedesktop.Notifications` on `conn` (the session bus);
    /// the lock holds notifications from now on, as Focus already does.
    /// Banners and the history panel follow the store from now on.
    pub fn start_notifications(self: &Rc<Self>, conn: &gio::DBusConnection) {
        let host = Rc::downgrade(self);
        self.notifications.on_change(move || {
            if let Some(host) = host.upgrade() {
                host.notifications_changed();
            }
        });
        if let Err(e) = self.notifications.start(conn) {
            eprintln!("pikko-shell: {} not served: {e}", notifications::NAME);
        }
        *self.sysnotice.borrow_mut() = Some(sysnotice::Watcher::start(self.notifications.clone()));
        // "Free up space" asks agentd through the dock, as Settings' does.
        let host = Rc::downgrade(self);
        *self.disk_monitor.borrow_mut() = Some(disk::Monitor::start(
            self.notifications.clone(),
            move || {
                if let Some(host) = host.upgrade()
                    && let Err(e) = host.canned_ask(CannedAsk::FreeUpSpace)
                {
                    eprintln!("pikko-shell: free up space: {e}");
                }
            },
        ));
    }

    /// `Call::CrashReport`: opens the report link for the crash notice
    /// `id`, then dismisses it. False if `id` isn't a crash notice.
    pub fn crash_report(&self, id: u32) -> bool {
        let sent = self
            .sysnotice
            .borrow()
            .as_ref()
            .is_some_and(|w| w.report(id));
        if sent {
            self.notifications.dismiss(id);
        }
        sent
    }

    /// The notification server (the lock's hold; test hooks).
    pub fn notifications(&self) -> &Rc<Notifications> {
        &self.notifications
    }

    /// Night light's gamma controls, as last reported (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn gamma(&self) -> Vec<GammaInfo> {
        self.gamma.borrow().clone()
    }

    /// Keeps a wallpaper (`wallpapers`) and a menu bar (`menubars`) on
    /// every screen, and the dock (`docks`) on the main one: attaches them
    /// to the screens there are now, then follows plugging and unplugging.
    pub fn watch_outputs(
        self: &Rc<Self>,
        wallpapers: bool,
        menubars: bool,
        docks: bool,
        homes: bool,
    ) {
        self.homes_on.set(homes);
        self.wallpapers_on.set(wallpapers);
        self.menubars_on.set(menubars);
        self.docks_on.set(docks);
        // Pin to dock follows (a page already open is told now).
        self.dock_shown_changed();
        // The glass slice is cut where the dock is drawn when it shows, hidden
        // or not.
        Wallpapers::set_dock_height(DOCK_HEIGHT);
        if docks {
            self.watch_dock_autohide();
        }
        if wallpapers {
            self.watch_wallpaper_choice();
            // The home is the desktop: no icons under it.
            if !homes {
                self.watch_desktop_icons();
            }
        }
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        self.sync_outputs(&monitors);
        let host = Rc::downgrade(self);
        monitors.connect_items_changed(move |list, _, _, _| {
            if let Some(host) = host.upgrade() {
                host.sync_outputs(list);
            }
        });
    }

    fn sync_outputs(self: &Rc<Self>, monitors: &gio::ListModel) {
        let current: Vec<gdk::Monitor> = monitors
            .iter::<gdk::Monitor>()
            .filter_map(Result::ok)
            .collect();
        // Wallpapers first: a menu bar's glass is cut from its screen's.
        if self.wallpapers_on.get() {
            self.sync_wallpapers(&current);
            if !self.homes_on.get() {
                self.sync_icons(&current);
            }
        }
        if self.menubars_on.get() {
            self.sync_menubars(&current);
        }
        if dock_shown(self.docks_on.get(), self.homes_on.get()) {
            self.sync_dock(&current);
        }
        if self.homes_on.get() {
            self.sync_home(&current);
        }
        self.sync_main_screen_surfaces(&current);
        self.cc_sync_bars(&current);
        self.teach_sync(&current);
        self.sync_card(&current);
        self.sync_panels(&current);
        // First-run's overlay follows the screens (it is made at start).
        self.sync_first_run(&current);
        self.wallpaper_changed();
        // A restart toast or something that rings, waiting for a screen,
        // shows now.
        self.restart_toast_sync();
        self.ring_sync();
        // Only the main screen's menu bar publishes a PAP tree.
        crate::pap::follow_main_menubar(self);
    }

    /// Whether a dock shows, for the pages that offer to pin to it.
    fn dock_shown_event(&self) -> Event {
        Event::DockShown {
            on: dock_shown(self.docks_on.get(), self.homes_on.get()),
        }
    }

    /// Tells the command bar and the apps grid whether a dock shows.
    fn dock_shown_changed(&self) {
        let ev = self.dock_shown_event();
        self.emit_to(Surface::CommandBar, &ev);
        self.emit_to(Surface::AppsGrid, &ev);
    }

    /// Lays the surfaces out again on the screens there are now (the main
    /// display changed).
    fn resync_outputs(self: &Rc<Self>) {
        if let Some(display) = gdk::Display::default() {
            self.sync_outputs(&display.monitors());
        }
    }

    /// The banners, the OSD and the card of what rings live on the main
    /// display: when theirs is gone or no longer main, they close, and
    /// banners and a card still showing open again on the main display. So do the shut-down dialog (moved, still
    /// asking) and the restart toast (closed here, opened again by
    /// `restart_toast_sync`).
    fn sync_main_screen_surfaces(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let main = self.main_of(current);
        let main = main.as_ref();
        self.power_follow_main(main);
        let stale: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| {
                matches!(
                    o.surface,
                    Surface::Banners | Surface::Osd | Surface::Ringing
                ) || self.toast_window.borrow().as_ref() == Some(&o.window)
            })
            .filter(|o| layer::layer_monitor(&o.window).as_ref() != main)
            .map(|o| o.window.clone())
            .collect();
        if stale.is_empty() {
            return;
        }
        for w in stale {
            w.close();
        }
        self.notifications_changed();
    }

    /// One dock, on the main display. When its screen goes or another one
    /// becomes main, it opens again on the main display.
    fn sync_dock(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let main = self.main_of(current);
        let main = main.as_ref();
        let docks: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| o.surface == Surface::Dock)
            .map(|o| o.window.clone())
            .collect();
        let mut kept = false;
        for w in docks {
            let here = layer::layer_monitor(&w);
            if !kept && main.is_some() && here.as_ref() == main {
                kept = true;
            } else {
                w.close();
            }
        }
        let Some(monitor) = main else { return };
        if kept {
            return;
        }
        let width = monitor.geometry().width().max(1);
        let query = monitor
            .connector()
            .map(|c| menubar::query(&c))
            .unwrap_or_default();
        let autohide = self.dock_autohide.get();
        let window = self.open_web(
            Surface::Dock,
            &dock::spec(monitor, autohide),
            (width, DOCK_HEIGHT as i32),
            &page_query(&query, autohide),
        );
        // Esc always gives back a keyboard the host gave, even if the page
        // is stuck: seen here first, before the page.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let host = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(host) = host.upgrade()
            {
                host.release_dock_keyboard();
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        // A dock that closes (its screen went) holds nothing any more, and
        // its page gets no more cards.
        let host = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if let Some(host) = host.upgrade() {
                host.dock_engaged.set(false);
                if host.dock_page.borrow().as_ref() == Some(w) {
                    host.dock_page.take();
                }
            }
            glib::Propagation::Proceed
        });
        // A dock page that dies gives the keyboard back too (`web_died`).
    }

    /// The conversation home on the main display (the dock's place): one
    /// window, kept while it is on the main display and made again where
    /// the main display went.
    fn sync_home(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let main = self.main_of(current);
        let main = main.as_ref();
        let homes: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| o.surface == Surface::Home)
            .map(|o| o.window.clone())
            .collect();
        let mut kept = false;
        for w in homes {
            let here = layer::layer_monitor(&w);
            if !kept && main.is_some() && here.as_ref() == main {
                kept = true;
            } else {
                w.close();
            }
        }
        let Some(monitor) = main else { return };
        if kept {
            return;
        }
        let geometry = monitor.geometry();
        let query = monitor
            .connector()
            .map(|c| menubar::query(&c))
            .unwrap_or_default();
        let window = self.open_web(
            Surface::Home,
            &home_surface::spec(monitor),
            (geometry.width().max(1), geometry.height().max(1)),
            &query,
        );
        if self.home_panel.get() {
            home_surface::set_panel(&window, true);
        }
        // Where the pointer goes on the home, and whether it leaves for
        // another screen while the home is held over the windows.
        let motion = gtk4::EventControllerMotion::new();
        motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let host = Rc::downgrade(self);
        motion.connect_enter(move |_, x, y| {
            if let Some(host) = host.upgrade() {
                host.home_trail.borrow_mut().clear();
                host.home_pointer_moved(x, y);
            }
        });
        let host = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(host) = host.upgrade() {
                host.home_pointer_moved(x, y);
            }
        });
        let host = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(host) = host.upgrade() {
                host.home_pointer_left();
            }
        });
        window.add_controller(motion);
        // Esc always gives back a keyboard the host gave, even if the page
        // is stuck: seen here first, before the page.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let host = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(host) = host.upgrade()
            {
                host.release_home_keyboard();
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let host = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if let Some(host) = host.upgrade() {
                host.home_engaged.set(None);
                if host.dock_page.borrow().as_ref() == Some(w) {
                    host.dock_page.take();
                }
            }
            glib::Propagation::Proceed
        });
    }

    /// The shell arranges the screens (wlr-output-management): remembered
    /// layouts from `~/.config/pikko/displays.json`, the first-plug card,
    /// and the main display the dock follows. Without it, the main display
    /// is the first screen listed. Call before the Wayland worker starts.
    pub fn arrange_screens(&self, on: bool) {
        *self.screens.borrow_mut() =
            on.then(|| Screens::load(glib::user_config_dir().join(DISPLAYS_FILE)));
    }

    /// The compositor reported the screens connected now: a new set is set
    /// up as remembered (or extended, with the first-plug card for a new
    /// monitor), the surfaces follow the main display, windows moved off an
    /// unplugged screen are told in a toast, and mirroring follows the
    /// layout.
    fn heads_changed(self: &Rc<Self>, heads: Vec<Head>) {
        if let Some(policy) = self.lid_policy.borrow().as_ref() {
            policy.set_external_head(heads.iter().any(|h| !h.internal));
        }
        let before = self.main_name();
        let step = {
            let mut screens = self.screens.borrow_mut();
            let Some(screens) = screens.as_mut() else {
                return;
            };
            screens.heads_changed(heads)
        };
        self.log_unsaved();
        // A mirror whose screen went stops first; its window is never one
        // of the windows counted.
        self.sync_mirrors();
        let moved = self.moved_off(&step.gone);
        if let Some(layout) = step.apply {
            self.window_command(WlCommand::ApplyLayout(layout));
        }
        if step.close_card || step.ask.is_some() {
            // Closed by the host: not an answer, nothing is remembered.
            self.card_head.take();
            self.close_card();
        }
        if let Some(head) = step.ask {
            *self.card_head.borrow_mut() = Some(head);
        }
        if self.main_name() != before {
            self.resync_outputs();
        } else {
            self.sync_card(&current_monitors());
        }
        if moved > 0 {
            self.show_moved_toast(moved);
        }
        self.presenting_changed();
        self.restore_lost_panel(false);
    }

    /// How many windows were on the screens in `gone` alone (the compositor
    /// moves them to another screen).
    fn moved_off(&self, gone: &[String]) -> usize {
        let now = std::time::Instant::now();
        let windows = self.windows.borrow();
        let moves = self.window_moves.borrow();
        gone.iter()
            .map(|g| moved_windows(&moves.before_loss(windows.all(), g, now), g))
            .sum()
    }

    /// The first-plug card shows on its monitor once GTK knows that
    /// screen, and closes when the screen goes.
    fn sync_card(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let Some(head) = self.card_head.borrow().clone() else {
            return;
        };
        let monitor = current
            .iter()
            .find(|m| m.connector().is_some_and(|c| c.as_str() == head));
        let open = self.card_window.borrow().is_some();
        match monitor {
            Some(m) if !open => self.open_card(m),
            // Its screen went: not an answer, nothing is remembered.
            None if open => {
                self.card_head.take();
                self.close_card();
            }
            _ => {}
        }
    }

    fn open_card(self: &Rc<Self>, monitor: &gdk::Monitor) {
        let window = self.open_web(Surface::Dialog, &dialog::spec(monitor), dialog::SIZE, "");
        *self.card_window.borrow_mut() = Some(window.clone());
        // Esc always closes it (keeping the default), seen here first.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        keys.connect_key_pressed(|c, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(w) = c.widget().and_downcast::<gtk4::Window>()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let host = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if let Some(host) = host.upgrade() {
                host.card_closed(w);
            }
            glib::Propagation::Proceed
        });
        window.connect_map(|w| {
            if let Some(child) = w.child() {
                child.grab_focus();
            }
        });
    }

    /// Closes the first-plug card (never the toast, the other dialog).
    fn close_card(&self) {
        let card = self.card_window.borrow().clone();
        if let Some(w) = card {
            self.close_with_exit(&w);
        }
    }

    /// The card closed: unanswered, its default stays and is remembered.
    /// Then the next new monitor waiting for its turn is asked about.
    fn card_closed(self: &Rc<Self>, w: &gtk4::Window) {
        {
            let mut card = self.card_window.borrow_mut();
            if card.as_ref() != Some(w) {
                return;
            }
            *card = None;
        }
        let Some(head) = self.card_head.take() else {
            return;
        };
        let next = {
            let mut screens = self.screens.borrow_mut();
            screens.as_mut().and_then(|s| {
                if s.asking() == Some(head.as_str()) {
                    s.dismiss();
                }
                s.next_card()
            })
        };
        self.log_unsaved();
        if let Some(next) = next {
            *self.card_head.borrow_mut() = Some(next);
            // Opened once this one has gone.
            let host = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(host) = host.upgrade() {
                    host.sync_card(&current_monitors());
                }
            });
        }
    }

    /// Sends the card what it shows now (its page is ready, or a change
    /// was made).
    fn card_changed(&self) {
        let Some(head) = self.card_head.borrow().clone() else {
            return;
        };
        let view = self.screens.borrow().as_ref().and_then(|s| s.view(&head));
        let card = self.card_window.borrow().clone();
        if let (Some(view), Some(w)) = (view, card) {
            self.emit_to_window(&w, &Event::FirstPlug(view));
        }
    }

    /// A Displays call is the open card's own, about its own monitor.
    fn card_call(&self, head: &str, window: Option<&gtk4::Window>) -> Result<(), String> {
        let card = self.card_window.borrow().clone();
        if card.is_none() || card.as_ref() != window {
            return Err(NO_CARD.to_owned());
        }
        if self.card_head.borrow().as_deref() == Some(head) {
            return Ok(());
        }
        let connected = self
            .screens
            .borrow()
            .as_ref()
            .is_some_and(|s| s.heads().iter().any(|h| h.name == head));
        let words = if connected { OTHER_CARD } else { NOT_CONNECTED };
        Err(words.to_owned())
    }

    /// One of the screens' changes (the card's, presenting): remembered,
    /// applied, and the surfaces follow the main display.
    fn arrange(
        self: &Rc<Self>,
        change: impl FnOnce(&mut Screens) -> Result<Layout, &'static str>,
    ) -> Result<Value, String> {
        let before = self.main_name();
        let layout = {
            let mut screens = self.screens.borrow_mut();
            let screens = screens.as_mut().ok_or(NOT_ARRANGING)?;
            change(screens).map_err(str::to_owned)?
        };
        self.log_unsaved();
        self.window_command(WlCommand::ApplyLayout(layout));
        if self.main_name() != before {
            self.resync_outputs();
        }
        self.card_changed();
        self.sync_mirrors();
        self.presenting_changed();
        Ok(json!(true))
    }

    /// The first-plug card's answer. Extend keeps the card open for the
    /// main display and left/right; the others close it (that card only).
    fn displays_choose(self: &Rc<Self>, head: &str, choice: PlugChoice) -> Result<Value, String> {
        let card = self.card_window.borrow().clone();
        let reply = self.arrange(|s| s.choose(head, choice))?;
        if choice != PlugChoice::Extend
            && let Some(card) = card
        {
            // After the reply has gone back to the page.
            glib::idle_add_local_once(move || card.close());
        }
        Ok(reply)
    }

    /// `Shell1.Heads()`: the screens connected now, as JSON (`[]` when the
    /// shell doesn't arrange screens or none is connected).
    pub fn heads_json(&self) -> String {
        heads_to_json(
            self.screens
                .borrow()
                .as_ref()
                .map_or(&[][..], Screens::heads),
        )
    }

    /// `Shell1.ReapplyDisplays()`: Settings wrote `displays.json`. It is
    /// read again and checked against the screens connected now; a file
    /// that isn't a layout for them is ignored and logged. Otherwise the
    /// layout is applied (test then apply, through the Wayland worker) and
    /// the surfaces follow the main display.
    pub fn reapply_displays(self: &Rc<Self>) {
        let before = self.main_name();
        let layout = {
            let mut screens = self.screens.borrow_mut();
            let Some(screens) = screens.as_mut() else {
                return;
            };
            match screens.reload() {
                Ok(layout) => layout,
                Err(why) => {
                    eprintln!("pikko-shell: displays not changed: {why}");
                    return;
                }
            }
        };
        let Some(layout) = layout else { return };
        self.window_command(WlCommand::ApplyLayout(layout));
        if self.main_name() != before {
            self.resync_outputs();
        }
        self.card_changed();
        self.sync_mirrors();
        self.presenting_changed();
    }

    /// The lid closed or opened: with another screen on, the laptop's own
    /// screen goes off (or comes back).
    pub fn start_lid_watch(self: &Rc<Self>) {
        // What closing the lid does, and Battery saver (Settings, Power).
        let policy = lid::Lid::new();
        policy.set_external_head(
            self.screens
                .borrow()
                .as_ref()
                .is_some_and(|s| s.heads().iter().any(|h| !h.internal)),
        );
        let host = Rc::downgrade(self);
        policy.on_change(move || {
            if let Some(host) = host.upgrade() {
                host.ring_machine();
            }
        });
        policy.start();
        *self.lid_policy.borrow_mut() = Some(policy);
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            upower::watch_lid(|closed| {
                let Some(host) = host.upgrade() else {
                    return false;
                };
                host.lid_changed(closed);
                true
            })
            .await;
        });
    }

    fn lid_changed(self: &Rc<Self>, closed: bool) {
        let before = self.main_name();
        let layout = self
            .screens
            .borrow_mut()
            .as_mut()
            .and_then(|s| s.set_lid(closed));
        let Some(layout) = layout else { return };
        self.window_command(WlCommand::ApplyLayout(layout));
        if self.main_name() != before {
            self.resync_outputs();
        }
        self.sync_mirrors();
        self.presenting_changed();
    }

    /// "Present on {monitor}" (the command bar) or the menu bar's item:
    /// `head` extends the desktop and notifications are held.
    fn present_on(self: &Rc<Self>, head: &str) -> Result<Value, String> {
        self.arrange(|s| s.present_on(head))
    }

    /// Presenting ends: notifications show again.
    fn stop_presenting(self: &Rc<Self>) {
        if let Some(s) = self.screens.borrow_mut().as_mut() {
            s.stop_presenting();
        }
        self.presenting_changed();
    }

    /// The menu bar's item, on the screen of `window` (its bar).
    fn present_set(
        self: &Rc<Self>,
        on: bool,
        window: Option<&gtk4::Window>,
    ) -> Result<Value, String> {
        if !on {
            self.stop_presenting();
            return Ok(json!(true));
        }
        let from = window
            .and_then(layer::layer_monitor)
            .and_then(|m| m.connector())
            .map(|c| c.to_string());
        let target = self
            .screens
            .borrow()
            .as_ref()
            .ok_or(NOT_ARRANGING)?
            .present_target(from.as_deref())
            .ok_or(NO_OTHER_SCREEN)?;
        self.present_on(&target)
    }

    /// Holds notifications while presenting, and tells the menu bars
    /// whether to offer "Present" or "Stop presenting".
    fn presenting_changed(&self) {
        let (available, on) = self.screens.borrow().as_ref().map_or((false, false), |s| {
            (s.can_present(), s.presenting().is_some())
        });
        if self.presenting_held.replace(on) != on {
            self.notifications.set_hold(HoldReason::Presenting, on);
        }
        self.emit_to(Surface::MenuBar, &Event::Present { available, on });
    }

    /// wl-mirror runs for each screen that mirrors another, only while it
    /// does (and both screens are on): started with its fixed argv, ended
    /// when the layout stops mirroring or a screen goes.
    fn sync_mirrors(self: &Rc<Self>) {
        let wanted = self
            .screens
            .borrow()
            .as_ref()
            .map(Screens::mirror_commands)
            .unwrap_or_default();
        // No longer wanted: its restarts start again from nothing.
        self.mirror_restarts
            .borrow_mut()
            .retain(|argv, _| wanted.contains(argv));
        self.mirrors_given_up
            .borrow_mut()
            .retain(|argv| wanted.contains(argv));
        let stale: Vec<gio::Subprocess> = {
            let mut running = self.mirrors.borrow_mut();
            let (keep, stale): (Vec<_>, Vec<_>) = running
                .drain(..)
                .partition(|(argv, _, _)| wanted.contains(argv));
            *running = keep;
            stale.into_iter().map(|(_, p, _)| p).collect()
        };
        for p in stale {
            stop_mirror(&p);
        }
        for argv in wanted {
            let running = self.mirrors.borrow().iter().any(|(a, _, _)| *a == argv);
            if running || self.mirrors_given_up.borrow().contains(&argv) {
                continue;
            }
            match spawn_mirror(&argv) {
                Ok(p) => {
                    let host = Rc::downgrade(self);
                    let (child, args) = (p.clone(), argv.clone());
                    p.wait_async(None::<&gio::Cancellable>, move |_| {
                        if let Some(host) = host.upgrade() {
                            host.mirror_exited(&child, &args);
                        }
                    });
                    let now = std::time::Instant::now();
                    self.mirrors.borrow_mut().push((argv, p, now));
                }
                Err(e) => eprintln!("pikko-shell: wl-mirror didn't start: {e}"),
            }
        }
    }

    /// A wl-mirror ended. One the shell stopped is forgotten already; one
    /// that stopped by itself while still wanted starts again after a
    /// short wait (growing; given up after a few quick stops in a row).
    fn mirror_exited(self: &Rc<Self>, child: &gio::Subprocess, argv: &[String]) {
        let started = {
            let mut running = self.mirrors.borrow_mut();
            let i = running.iter().position(|(_, q, _)| q == child);
            i.map(|i| running.remove(i).2)
        };
        let Some(started) = started else { return };
        let what = argv.get(2..).map(|a| a.join(" ")).unwrap_or_default();
        let wanted = self
            .screens
            .borrow()
            .as_ref()
            .is_some_and(|s| s.mirror_commands().iter().any(|a| a == argv));
        if !wanted {
            return;
        }
        let delay = self
            .mirror_restarts
            .borrow_mut()
            .entry(argv.to_vec())
            .or_default()
            .exited(started.elapsed());
        match delay {
            Some(delay) => {
                eprintln!("pikko-shell: wl-mirror stopped ({what}); starting it again");
                let host = Rc::downgrade(self);
                glib::timeout_add_local_once(delay, move || {
                    if let Some(host) = host.upgrade() {
                        host.sync_mirrors();
                    }
                });
            }
            None => {
                eprintln!("pikko-shell: wl-mirror keeps stopping ({what}); left stopped");
                self.mirrors_given_up.borrow_mut().push(argv.to_vec());
            }
        }
    }

    /// The unplug toast on the main display: "{n} window(s) moved to the
    /// {laptop screen | model}", with Dismiss only. It never takes the
    /// keyboard, and closes by itself after a while.
    fn show_moved_toast(self: &Rc<Self>, n: usize) {
        let text = {
            let screens = self.screens.borrow();
            let Some(to) = screens.as_ref().and_then(Screens::main_head) else {
                return;
            };
            moved_toast(n, to)
        };
        let Some(monitor) = self.main_monitor() else {
            return;
        };
        *self.toast_text.borrow_mut() = text;
        let open = self.toast_window.borrow().clone();
        match open {
            Some(w) if layer::layer_monitor(&w).as_ref() == Some(&monitor) => {
                self.emit_to_window(&w, &self.toast_event());
            }
            other => {
                if let Some(w) = other {
                    w.close();
                }
                let window = self.open_web(
                    Surface::Dialog,
                    &dialog::toast_spec(&monitor),
                    dialog::TOAST_SIZE,
                    dialog::TOAST_QUERY,
                );
                *self.toast_window.borrow_mut() = Some(window.clone());
                let host = Rc::downgrade(self);
                window.connect_close_request(move |w| {
                    if let Some(host) = host.upgrade() {
                        let mut toast = host.toast_window.borrow_mut();
                        if toast.as_ref() == Some(w) {
                            *toast = None;
                            if let Some(t) = host.toast_timer.take() {
                                t.remove();
                            }
                        }
                    }
                    glib::Propagation::Proceed
                });
            }
        }
        if let Some(t) = self.toast_timer.take() {
            t.remove();
        }
        let host = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(dialog::TOAST_SHOWN, move || {
            if let Some(host) = host.upgrade() {
                // This timer is done; forget it rather than remove it.
                let _done = host.toast_timer.take();
                let toast = host.toast_window.borrow().clone();
                if let Some(w) = toast {
                    host.close_with_exit(&w);
                }
            }
        });
        *self.toast_timer.borrow_mut() = Some(timer);
    }

    fn toast_event(&self) -> Event {
        Event::Toast {
            text: self.toast_text.borrow().clone(),
        }
    }

    /// A dialog page is ready: the card gets its monitor, the toast its
    /// words, the shut-down dialog what it shows (the restart toast needs
    /// nothing).
    fn dialog_ready(&self, w: &gtk4::Window) {
        if self.power_dialog_ready(w) {
            return;
        }
        if self.toast_window.borrow().as_ref() == Some(w) {
            self.emit_to_window(w, &self.toast_event());
        } else {
            self.card_changed();
        }
    }

    /// Sends `ev` to the surface in `w` only.
    fn emit_to_window(&self, w: &gtk4::Window, ev: &Event) {
        for o in self.open.borrow().iter().filter(|o| &o.window == w) {
            if let Some(v) = &o.view {
                view::emit(v, ev);
            }
        }
    }

    fn log_unsaved(&self) {
        if self
            .screens
            .borrow_mut()
            .as_mut()
            .is_some_and(Screens::take_unsaved)
        {
            eprintln!("pikko-shell: the screen layouts couldn't be saved");
        }
    }

    /// The desktop icons live on the main display's wallpaper: when it
    /// changes (another screen made main, its screen unplugged), they move.
    fn sync_icons(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let main = self.main_of(current);
        let target = self
            .wallpapers
            .borrow()
            .iter()
            .find(|w| main.as_ref() == Some(w.monitor()))
            .cloned();
        let mut icons = self.icons.borrow_mut();
        // Settings, Appearance: the icons can be switched off.
        if !crate::native::icons::enabled() {
            if let Some(old) = icons.take() {
                old.detach();
            }
            return;
        }
        if let (Some(i), Some(t)) = (icons.as_ref(), target.as_ref())
            && i.on(t)
        {
            return;
        }
        if let Some(old) = icons.take() {
            old.detach();
        }
        let Some(target) = target else { return };
        let host = Rc::downgrade(self);
        let open_picker: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(host) = host.upgrade() {
                let on = host.icons.borrow().as_ref().map(DesktopIcons::monitor);
                host.open_panel(Surface::WallpaperPicker, on);
            }
        });
        let host = Rc::downgrade(self);
        let open_bin: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(host) = host.upgrade() {
                host.open_bin_window();
            }
        });
        let attached = DesktopIcons::attach(&target, open_picker, open_bin);
        attached.set_bottom_reserved(reserved_height(self.dock_autohide.get()));
        *icons = Some(attached);
    }

    /// Follows `dock-autohide` (Settings, Appearance): reads it now, and when
    /// it changes the dock's room, its page and the desktop icons follow.
    fn watch_dock_autohide(self: &Rc<Self>) {
        let settings = dock::autohide_settings();
        self.dock_autohide.set(dock::autohide(settings.as_ref()));
        if let Some(s) = &settings {
            let host = Rc::downgrade(self);
            let s2 = s.clone();
            dock::watch_autohide(s, move || {
                if let Some(host) = host.upgrade() {
                    host.set_dock_autohide(dock::autohide(Some(&s2)));
                }
            });
        }
        *self.dock_autohide_setting.borrow_mut() = settings;
    }

    /// The dock starts or stops hiding itself: windows get the room back (or
    /// give it up), the desktop icons use it, and the page is told.
    fn set_dock_autohide(&self, on: bool) {
        if self.dock_autohide.replace(on) == on {
            return;
        }
        let reserved = reserved_height(on);
        if let Some((window, view)) = self.dock_window() {
            window.set_exclusive_zone(reserved as i32);
            if let Some(v) = &view {
                view::emit(v, &Event::DockAutohide { on });
            }
        }
        if let Some(icons) = self.icons.borrow().as_ref() {
            icons.set_bottom_reserved(reserved);
        }
    }

    /// Puts the desktop icons back or takes them away when Settings
    /// switches `desktop-icons`.
    fn watch_desktop_icons(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        let settings = crate::native::icons::watch_enabled(move || {
            let Some(host) = host.upgrade() else { return };
            let Some(display) = gdk::Display::default() else {
                return;
            };
            let current: Vec<gdk::Monitor> = display
                .monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .collect();
            host.sync_icons(&current);
        });
        *self.icons_setting.borrow_mut() = settings;
    }

    /// The desktop icons (test hooks: `DropOnBin`).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn icons(&self) -> Option<DesktopIcons> {
        self.icons.borrow().clone()
    }

    /// Follows the wallpaper choice for the picker.
    fn watch_wallpaper_choice(self: &Rc<Self>) {
        let Some(settings) = panel::wallpaper_settings() else {
            return;
        };
        let host = Rc::downgrade(self);
        settings.connect_changed(None, move |_, key| {
            if matches!(key, "wallpaper" | "wallpaper-per-output")
                && let Some(host) = host.upgrade()
            {
                host.wallpaper_changed();
            }
        });
        *self.wallpaper_settings.borrow_mut() = Some(settings);
    }

    /// What the wallpaper picker shows: the bundled wallpapers, and each
    /// screen plugged in now with the one it shows (`opened`: the picker
    /// has just opened).
    fn wallpaper_event(&self, opened: bool) -> Event {
        let screens = self.screen_labels();
        let (default, per_output) =
            wallpaper::read_choice(self.wallpaper_settings.borrow().as_ref());
        Event::Wallpaper {
            opened,
            choices: WALLPAPERS.iter().map(|n| (*n).to_owned()).collect(),
            screens: picker_screens(&screens, &default, &per_output),
        }
    }

    /// Each screen plugged in now, left to right as GDK lists them, as
    /// (connector, name for people): "laptop screen" or the model when the
    /// shell arranges the screens, else the connector. Two screens with
    /// the same name are told apart by their connectors.
    fn screen_labels(&self) -> Vec<(String, String)> {
        let screens = self.screens.borrow();
        let heads = screens.as_ref().map(|s| s.heads()).unwrap_or_default();
        let mut out: Vec<(String, String)> = current_monitors()
            .iter()
            .filter_map(|m| m.connector().map(|c| c.to_string()))
            .map(|c| {
                let label = heads
                    .iter()
                    .find(|h| h.name == c)
                    .map(|h| h.screen_name())
                    .unwrap_or_else(|| c.clone());
                (c, label)
            })
            .collect();
        let names: Vec<String> = out.iter().map(|(_, l)| l.clone()).collect();
        for (c, l) in &mut out {
            if names.iter().filter(|n| *n == l).count() > 1 {
                *l = format!("{l} ({c})");
            }
        }
        out
    }

    /// The choice or the screens changed: an open picker shows it.
    fn wallpaper_changed(&self) {
        if self.has_open(Surface::WallpaperPicker) {
            self.emit_to(Surface::WallpaperPicker, &self.wallpaper_event(false));
        }
    }

    /// The picker's choice: `name` for `output`, or for every screen.
    fn wallpaper_set(&self, name: &str, output: Option<&str>) -> Result<Value, String> {
        let settings = self.wallpaper_settings.borrow().clone().ok_or(NOT_YET)?;
        let connected: Vec<String> = self.screen_labels().into_iter().map(|(c, _)| c).collect();
        let (_, per_output) = wallpaper::read_choice(Some(&settings));
        let choice = choose_wallpaper(name, output, &connected, &per_output)?;
        if let Some(default) = choice.default {
            settings
                .set_string("wallpaper", default)
                .map_err(|_| NOT_SAVED.to_owned())?;
        }
        let map: std::collections::HashMap<String, String> =
            choice.per_output.into_iter().collect();
        settings
            .set_value("wallpaper-per-output", &map.to_variant())
            .map_err(|_| NOT_SAVED.to_owned())?;
        if output.is_none() {
            wallpaper::use_bundled_mode();
        }
        Ok(json!(true))
    }

    fn sync_wallpapers(&self, current: &[gdk::Monitor]) {
        self.wallpapers.borrow_mut().retain(|w| {
            let here = current.contains(w.monitor());
            if !here {
                w.close();
            }
            here
        });
        for monitor in current {
            if !self
                .wallpapers
                .borrow()
                .iter()
                .any(|w| w.monitor() == monitor)
            {
                let w = Wallpapers::attach(&self.app, monitor);
                self.wallpapers.borrow_mut().push(w);
            }
        }
    }

    /// One menu bar per screen: a screen that went takes its bar with it;
    /// a new screen gets one as soon as its connector name is known.
    fn sync_menubars(self: &Rc<Self>, current: &[gdk::Monitor]) {
        let gone: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| o.surface == Surface::MenuBar)
            .filter(|o| !layer::layer_monitor(&o.window).is_some_and(|m| current.contains(&m)))
            .map(|o| o.window.clone())
            .collect();
        for w in gone {
            w.close();
        }
        self.unnamed.borrow_mut().retain(|m| current.contains(m));
        for monitor in current {
            let has_bar = self.open.borrow().iter().any(|o| {
                o.surface == Surface::MenuBar
                    && layer::layer_monitor(&o.window).as_ref() == Some(monitor)
            });
            if has_bar {
                continue;
            }
            match monitor.connector() {
                Some(connector) => {
                    let width = monitor.geometry().width().max(1);
                    let window = self.open_web(
                        Surface::MenuBar,
                        &menubar::spec(monitor),
                        (width, MENU_BAR_HEIGHT as i32),
                        &menubar::query(&connector),
                    );
                    self.guard_menubar_keyboard(&window);
                }
                None if !self.unnamed.borrow().contains(monitor) => {
                    self.unnamed.borrow_mut().push(monitor.clone());
                    let host = Rc::downgrade(self);
                    monitor.connect_connector_notify(move |m| {
                        let Some(host) = host.upgrade() else { return };
                        if host.unnamed.borrow().contains(m) && m.connector().is_some() {
                            host.unnamed.borrow_mut().retain(|x| x != m);
                            if let Some(display) = gdk::Display::default() {
                                host.sync_outputs(&display.monitors());
                            }
                        }
                    });
                }
                None => {}
            }
        }
    }

    /// A keyboard the host gave this menu bar (Super+M) always comes back,
    /// even if its page is stuck: Esc is seen here first (and still reaches
    /// the page, which closes its menu), and a bar that closes or whose
    /// page dies holds nothing.
    fn guard_menubar_keyboard(self: &Rc<Self>, window: &gtk4::Window) {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let host = Rc::downgrade(self);
        keys.connect_key_pressed(move |c, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(host) = host.upgrade()
                && let Some(w) = c.widget().and_downcast::<gtk4::Window>()
                && host.menubar_engaged.borrow().as_ref() == Some(&w)
            {
                host.release_menubar_keyboard();
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let host = Rc::downgrade(self);
        window.connect_close_request(move |w| {
            if let Some(host) = host.upgrade() {
                host.menubar_released(w);
            }
            glib::Propagation::Proceed
        });
        // A bar whose page dies gives the keyboard back too (`web_died`).
    }

    /// Keeps the menu bars' clock, Wi-Fi and battery current, and names
    /// the front app again when apps are installed or removed.
    pub fn start_menu_bar_state(self: &Rc<Self>) {
        // The clock: now, at each turn of the minute, and when the clock
        // format changes.
        let settings = menubar::interface_settings();
        if let Some(s) = &settings {
            let host = Rc::downgrade(self);
            s.connect_changed(Some("clock-format"), move |_, _| {
                if let Some(host) = host.upgrade() {
                    host.tick();
                    host.ring_machine();
                }
            });
        }
        *self.clock_settings.borrow_mut() = settings;
        self.tick();
        // The time zone, and waking from sleep: the minute timer runs on the
        // monotonic clock, which stops while the computer sleeps.
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            clock::watch(|news| {
                let Some(host) = host.upgrade() else {
                    return false;
                };
                if let ClockNews::Zone(zone) = news {
                    *host.clock_zone.borrow_mut() = menubar::time_zone(zone.as_deref());
                }
                host.tick();
                true
            })
            .await;
        });

        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            status::watch(|s| {
                let Some(host) = host.upgrade() else {
                    return false;
                };
                let before = host.menubar.borrow().network();
                if host.menubar.borrow_mut().set_status(s) {
                    host.menubar_changed();
                }
                // Once each time a network turns out to want a sign-in.
                let now = host.menubar.borrow().network();
                if now != before {
                    host.home_network_changed();
                }
                if now == NetworkKind::Portal && before != NetworkKind::Portal {
                    host.portal_notice();
                }
                true
            })
            .await;
        });

        // A wallpaper drawn again (a new choice, size or scale): the bars'
        // glass is cut again, so they load it again.
        let host = Rc::downgrade(self);
        Wallpapers::connect_drawn(move || {
            if let Some(host) = host.upgrade() {
                let version = host.glass_version.get().wrapping_add(1);
                host.glass_version.set(version);
                host.emit_to(Surface::MenuBar, &Event::Glass { version });
                host.emit_to(Surface::Dock, &Event::Glass { version });
                host.emit_to(Surface::Home, &host.home_wallpaper());
            }
        });

        let host = Rc::downgrade(self);
        let apps = gio::AppInfoMonitor::get();
        apps.connect_changed(move |_| {
            if let Some(host) = host.upgrade() {
                host.menubar.borrow_mut().forget_apps();
                host.dock.borrow_mut().forget_apps();
                host.front_changed();
                host.appsgrid_changed();
            }
        });
        *self.app_monitor.borrow_mut() = Some(apps);

        // The dock's pinned apps follow the setting.
        let settings = dock::settings();
        self.dock.borrow_mut().set_pinned(settings.as_ref());
        if let Some(s) = &settings {
            let host = Rc::downgrade(self);
            s.connect_changed(Some("pinned-apps"), move |s, _| {
                if let Some(host) = host.upgrade() {
                    host.dock.borrow_mut().set_pinned(Some(s));
                    host.dock_changed();
                    host.appsgrid_changed();
                }
            });
        }
        *self.dock_settings.borrow_mut() = settings;
    }

    /// Redraws the clock and sets the timer for the next turn of the minute
    /// (replacing any timer already set).
    fn tick(self: &Rc<Self>) {
        let format = menubar::clock_format(self.clock_settings.borrow().as_ref());
        let (text, left) = menubar::now(format, self.clock_zone.borrow().as_ref());
        if self.menubar.borrow_mut().set_clock(text) {
            self.menubar_changed();
        }
        if let Some(old) = self.clock_timer.take() {
            old.remove();
        }
        let host = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local_once(left, move || {
            if let Some(host) = host.upgrade() {
                // This timer is done; forget it rather than remove it.
                let _done = host.clock_timer.take();
                host.tick();
            }
        });
        *self.clock_timer.borrow_mut() = Some(id);
    }

    /// The windows changed: the front app may have.
    fn front_changed(&self) {
        let changed = {
            let windows = self.windows.borrow();
            self.menubar.borrow_mut().set_windows(windows.all())
        };
        if changed {
            self.menubar_changed();
            self.app_menu_changed();
        }
        self.dock_changed();
        self.home_windows_changed();
    }

    /// Sends the dock its apps again, if they changed.
    fn dock_changed(&self) {
        if !self.has_open(Surface::Dock) {
            return;
        }
        let ev = {
            let windows = self.windows.borrow();
            self.dock.borrow_mut().changed(windows.all())
        };
        if let Some(ev) = ev {
            self.emit_to(Surface::Dock, &ev);
        }
    }

    fn has_open(&self, surface: Surface) -> bool {
        self.open.borrow().iter().any(|o| o.surface == surface)
    }

    /// Sends the menu bars the front app's menus (none when it has none).
    fn app_menu_changed(&self) {
        let ev = self.menubar.borrow().app_menu_event();
        self.emit_to(Surface::MenuBar, &ev);
    }

    /// Starts the app menu service: the name `org.pikkoos.AppMenu1` on the
    /// session bus, for the built-in apps (and only them: the caller's
    /// executable is checked). Menus come in on the bus's thread and are
    /// handed to this one.
    pub fn start_app_menus(self: &Rc<Self>) {
        let (tx, rx) = async_channel::unbounded::<MenuEvent>();
        #[cfg(feature = "test-hooks")]
        let check = ExeCheck::for_rig();
        #[cfg(not(feature = "test-hooks"))]
        let check = ExeCheck::production();
        let server = AppMenuServer::new(check, move |ev| {
            let _ = tx.try_send(ev);
        });
        *self.appmenu.borrow_mut() = Some(AppMenuHandle {
            server: server.clone(),
            conn: None,
        });
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(ev) = rx.recv().await {
                let Some(host) = host.upgrade() else { return };
                host.app_menu_event(ev);
            }
        });
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            match server.serve().await {
                Ok(conn) => {
                    if let Some(host) = host.upgrade()
                        && let Some(h) = host.appmenu.borrow_mut().as_mut()
                    {
                        h.conn = Some(conn);
                    }
                }
                Err(e) => eprintln!("pikko-shell: org.pikkoos.AppMenu1 not served: {e}"),
            }
        });
    }

    /// An app published, replaced or withdrew its menu.
    fn app_menu_event(&self, ev: MenuEvent) {
        let changed = match ev {
            MenuEvent::Published { app_id, groups } => {
                // The server already checked the menu; the bridge's own
                // type is the same shape.
                let groups = serde_json::to_value(&groups)
                    .and_then(serde_json::from_value::<Vec<pikko_bridge::MenuGroup>>);
                match groups {
                    Ok(groups) => self.menubar.borrow_mut().set_menu(&app_id, groups),
                    Err(_) => false,
                }
            }
            MenuEvent::Withdrawn { app_id } => self.menubar.borrow_mut().drop_menu(&app_id),
        };
        if changed {
            self.app_menu_changed();
        }
    }

    /// An item of the front app's menu was chosen in the bar: it goes to the
    /// app that published that menu, and to no other.
    fn app_menu_activate(&self, item: String) -> Result<Value, String> {
        const NOT_THERE: &str = "That menu isn't open any more.";
        if item.is_empty() || item.len() > 64 {
            return Err(NOT_THERE.to_owned());
        }
        let app_id = self
            .menubar
            .borrow()
            .front_menu_app()
            .map(str::to_owned)
            .ok_or(NOT_THERE)?;
        let (server, conn) = {
            let h = self.appmenu.borrow();
            let h = h.as_ref().ok_or(NOT_THERE)?;
            (h.server.clone(), h.conn.clone().ok_or(NOT_THERE)?)
        };
        glib::MainContext::default().spawn_local(async move {
            if let Err(e) = server.activate(&conn, &app_id, &item).await {
                eprintln!("pikko-shell: {app_id}: menu item {item}: {e}");
            }
        });
        Ok(json!(true))
    }

    fn menubar_changed(&self) {
        let ev = self.menubar.borrow().event();
        self.emit_to(Surface::MenuBar, &ev);
    }

    /// The menu bar's keyboard layout indicator follows the person's layouts
    /// and the one that types now.
    pub fn start_keyboard_layout(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        crate::services::kblayout::start(move |view| {
            if let Some(host) = host.upgrade() {
                host.emit_to(Surface::MenuBar, &Event::KeyboardLayout(view));
            }
        });
    }

    /// Starts following now playing and the tray icons for the menu bars.
    pub fn start_background(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        crate::services::background::start(move |view| {
            if let Some(host) = host.upgrade() {
                host.emit_to(Surface::MenuBar, &Event::Background(view));
            }
        });
    }

    /// Sends `ev` to every open surface of kind `surface`.
    fn emit_to(&self, surface: Surface, ev: &Event) {
        for o in self.open.borrow().iter().filter(|o| o.surface == surface) {
            if let Some(v) = &o.view {
                view::emit(v, ev);
            }
        }
    }

    /// A menu bar's page is ready: give it everything it shows.
    fn menubar_ready(&self, window: &gtk4::Window) {
        let ev = self.menubar.borrow().event();
        let app_menu = self.menubar.borrow().app_menu_event();
        let indicator = Event::Indicator {
            state: self.indicator.get().view(),
        };
        let glass = Event::Glass {
            version: self.glass_version.get(),
        };
        let (available, on) = self.screens.borrow().as_ref().map_or((false, false), |s| {
            (s.can_present(), s.presenting().is_some())
        });
        let present = Event::Present { available, on };
        let layouts = crate::services::kblayout::view().map(Event::KeyboardLayout);
        let background = Event::Background(crate::services::background::view());
        let privacy = self.privacy_event();
        let phone = self.phone_event();
        let reading = self.menubar.borrow().reading_event();
        for o in self.open.borrow().iter().filter(|o| &o.window == window) {
            if let Some(v) = &o.view {
                view::emit(v, &privacy);
                view::emit(v, &phone);
                view::emit(v, &reading);
                view::emit(v, &ev);
                view::emit(v, &app_menu);
                view::emit(v, &background);
                view::emit(v, &indicator);
                view::emit(v, &glass);
                view::emit(v, &present);
                if let Some(layouts) = &layouts {
                    view::emit(v, layouts);
                }
                view::emit(
                    v,
                    &Event::HomeQuestions {
                        waiting: self.question_mark.borrow().shown(),
                    },
                );
            }
        }
    }

    /// The dock's page is ready: its apps, the indicator and its glass,
    /// then every approval still waiting for an answer (a page made again
    /// loses none; each is armed again, so nothing is approved at once)
    /// and the cards that came while no page was ready.
    fn dock_ready(&self, window: &gtk4::Window) {
        let ev = {
            let windows = self.windows.borrow();
            let mut dock = self.dock.borrow_mut();
            let ev = dock.event(windows.all());
            let _ = dock.changed(windows.all());
            ev
        };
        let indicator = Event::Indicator {
            state: self.indicator.get().view(),
        };
        let glass = Event::Glass {
            version: self.glass_version.get(),
        };
        let autohide = Event::DockAutohide {
            on: self.dock_autohide.get(),
        };
        for o in self.open.borrow().iter().filter(|o| &o.window == window) {
            if let Some(v) = &o.view {
                view::emit(v, &autohide);
                view::emit(v, &ev);
                view::emit(v, &indicator);
                view::emit(v, &glass);
            }
        }
        *self.dock_page.borrow_mut() = Some(window.clone());
        // The tour's chip, if the tour is on.
        self.first_run_dock_ready(window);
        let cards = self.dock_agent.borrow().replay();
        if !cards.is_empty() {
            self.release_desktop_keyboard();
        }
        let backlog = std::mem::take(&mut *self.dock_backlog.borrow_mut());
        for ev in cards.iter().chain(&backlog) {
            self.emit_to_window(window, ev);
        }
    }

    /// Starts following agentd for the AI indicator and the dock (and keeps
    /// the one agentd client for the dock's asks).
    pub fn start_assistant(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        let host2 = Rc::downgrade(self);
        let assistant = assistant::start(
            move |kind| {
                if let Some(host) = host.upgrade() {
                    host.set_indicator(kind);
                }
            },
            move |s| {
                if let Some(host) = host2.upgrade() {
                    host.on_agent_signal(&s);
                    host.home_signal(&s);
                }
            },
        );
        *self.assistant.borrow_mut() = assistant;
    }

    /// Starts following PipeWire for the menu bar's privacy dots: every two
    /// seconds `pw-dump` is read, and the bars hear only when who is using
    /// the camera or the microphone changes.
    pub fn start_privacy(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let mut watch = PrivacyWatch::new();
            loop {
                let mut reading = Reading(crate::services::sound::graph_json().await);
                let Some(host) = host.upgrade() else { return };
                if let Some(now) = watch.poll(&mut reading) {
                    host.set_privacy(now);
                }
                drop(host);
                glib::timeout_future_seconds(PRIVACY_POLL_SECONDS).await;
            }
        });
    }

    /// Starts following the phone link for the menu bar's phone dot: every
    /// three seconds, while phone control is switched on, the link's control
    /// socket is asked who is connected, and the bars hear only when that
    /// changes. With the switch off nothing is asked: the socket is not even
    /// connected to. A failed question is said once on stderr (and again only
    /// after one has worked, or the switch has been off).
    pub fn start_phone(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let mut watch = PhoneWatch::new();
            let config = PhoneConfig::from_env();
            let mut said = false;
            loop {
                let mut names = Vec::new();
                if config.is_on() {
                    let Some(h) = host.upgrade() else { return };
                    let job = h.assistant.borrow().as_ref().map(|a| {
                        let link = LinkClient::beside(a.client.socket());
                        a.runtime.spawn(async move {
                            link.call(serde_json::json!({"cmd": "status"})).await
                        })
                    });
                    drop(h);
                    let failed = match job {
                        None => Some("the assistant's client is not started".to_owned()),
                        Some(job) => match job.await {
                            Ok(Ok(reply)) => {
                                names = connected_from(&reply);
                                None
                            }
                            Ok(Err(e)) => Some(e),
                            Err(e) => Some(format!("the question was cut short ({e})")),
                        },
                    };
                    match failed {
                        Some(why) if !said => {
                            said = true;
                            eprintln!("pikko-shell: phone control is on but the link did not answer: {why}");
                        }
                        Some(_) => {}
                        None => said = false,
                    }
                } else {
                    said = false;
                }
                let Some(h) = host.upgrade() else { return };
                if let Some(now) = watch.update(names) {
                    h.set_phones(now);
                }
                drop(h);
                glib::timeout_future_seconds(PHONE_POLL_SECONDS).await;
            }
        });
    }

    fn phone_event(&self) -> Event {
        Event::Phone {
            names: self.phones.borrow().clone(),
        }
    }

    fn set_phones(&self, now: Vec<String>) {
        if *self.phones.borrow() != now {
            *self.phones.borrow_mut() = now;
            self.emit_to(Surface::MenuBar, &self.phone_event());
        }
    }

    /// The phones the menu bar's dot names now (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn phones_now(&self) -> Vec<String> {
        self.phones.borrow().clone()
    }

    fn privacy_event(&self) -> Event {
        let p = self.privacy.borrow();
        let hidden = self
            .menubar
            .borrow()
            .never_show_names(p.camera.iter().chain(&p.microphone));
        Event::Privacy {
            camera: p.camera.clone(),
            microphone: p.microphone.clone(),
            // Never named to the assistant (the page calls each "an app").
            never_show: (!hidden.is_empty()).then_some(hidden),
        }
    }

    fn set_privacy(&self, now: PrivacyUse) {
        if self.privacy.replace(now) != *self.privacy.borrow() {
            self.emit_to(Surface::MenuBar, &self.privacy_event());
        }
    }

    /// What the privacy dots show now (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn privacy_now(&self) -> PrivacyUse {
        self.privacy.borrow().clone()
    }

    fn set_indicator(&self, kind: IndicatorKind) {
        if self.indicator.replace(kind) != kind {
            let ev = Event::Indicator { state: kind.view() };
            self.emit_to(Surface::MenuBar, &ev);
            self.emit_to(Surface::Dock, &ev);
        }
    }

    /// agentd's event stream, for the dock: its own cards (pushed
    /// approvals, safe mode, an agentd too old), which the dock queues
    /// behind the answer to the user's ask, and the latest change.
    fn on_agent_signal(&self, s: &AgentSignal) {
        // Grants, a session's end, agentd gone: the apps' rights first.
        let rights = self.pap_rights.borrow().clone();
        if let Some(rights) = rights {
            rights.on_agent(s);
            // The looking dot stays on for the whole screen session.
            let running = rights.running();
            if self.menubar.borrow_mut().set_session(running) {
                self.menubar_changed();
                // The card says whether it reads for a job.
                self.reading_changed();
            }
        }
        // The looking dot: what the screen session reads (Task 25).
        match s {
            AgentSignal::Event(Response::PapReading { apps }) => {
                let never_show = self.menubar.borrow().never_show_now();
                let list = pikko_shell_core::pap_rights::reading_list_with_sites(
                    apps.iter()
                        .map(|a| (a.app_id.as_str(), a.name.as_str(), a.site.as_deref())),
                    &never_show,
                );
                self.set_agentd_reading(list);
            }
            AgentSignal::Event(Response::Session(view))
                if crate::services::pap_rights::ended(view.phase) =>
            {
                self.set_agentd_reading(Vec::new());
            }
            AgentSignal::Up(_) | AgentSignal::Down | AgentSignal::TooOld => {
                self.set_agentd_reading(Vec::new());
            }
            AgentSignal::Event(_) => {}
        }
        let device_only = match s {
            AgentSignal::Up(status) => Some(Some(status.device_only)),
            AgentSignal::Down | AgentSignal::TooOld => Some(None),
            AgentSignal::Event(Response::DeviceOnly { on }) => Some(Some(*on)),
            AgentSignal::Event(_) => None,
        };
        if let Some(d) = device_only
            && self.control.borrow().device_only != d
        {
            self.control.borrow_mut().device_only = d;
            self.control_changed();
        }
        let card = self.dock_agent.borrow_mut().on_signal(s);
        // agentd went (its questions with it), or a question closed.
        self.refresh_question_mark();
        if let Some(card) = card {
            self.card_to_dock(Event::AgentCardPushed(card));
        }
        // A closed question's picture goes from the dock page too (Task 36).
        if let AgentSignal::Event(Response::QuestionClosed { id, .. }) = s {
            self.card_to_dock(Event::AgentCardClosed { id: *id });
        }
    }

    /// An approval an app's module handed over with `Shell1.ShowApproval`
    /// (already checked by `parse_show_approval`): the dock shows it as one
    /// of agentd's own pushed approvals, queued behind the card in front.
    pub fn show_pushed_approval(&self, approval: Response) {
        self.on_agent_signal(&AgentSignal::Event(approval));
    }

    /// `Shell1.SetPresenting` from `sender` (its unique bus name). On: banners
    /// are held (`HoldReason::SlideShow`) and the sender's name is watched, so
    /// the hold also ends if it vanishes. Off: only the caller that turned it
    /// on can turn it off.
    pub fn set_slide_show(self: &Rc<Self>, conn: &gio::DBusConnection, sender: &str, on: bool) {
        if on {
            let (same, old) = {
                let mut slot = self.slide_show.borrow_mut();
                let same = slot.as_ref().is_some_and(|(name, _)| name == sender);
                (same, if same { None } else { slot.take() })
            };
            if same {
                return;
            }
            if let Some((_, id)) = old {
                gio::bus_unwatch_name(id);
            }
            let host: Weak<Host> = Rc::downgrade(self);
            let watched = sender.to_owned();
            let name = watched.clone();
            // No borrow is held here: the vanished handler borrows the slot.
            let id = gio::bus_watch_name_on_connection(
                conn,
                sender,
                gio::BusNameWatcherFlags::NONE,
                |_, _, _| {},
                move |_, _| {
                    if let Some(host) = host.upgrade() {
                        host.end_slide_show(Some(&watched));
                    }
                },
            );
            *self.slide_show.borrow_mut() = Some((name, id));
            self.notifications.set_hold(HoldReason::SlideShow, true);
        } else {
            self.end_slide_show(Some(sender));
        }
    }

    /// Ends the slideshow hold, when `only_for` is the holder (or `None`).
    fn end_slide_show(&self, only_for: Option<&str>) {
        let mut slot = self.slide_show.borrow_mut();
        let holder_matches = slot
            .as_ref()
            .is_some_and(|(name, _)| only_for.is_none_or(|n| n == name));
        if !holder_matches {
            return;
        }
        let taken = slot.take();
        drop(slot);
        if let Some((_, id)) = taken {
            gio::bus_unwatch_name(id);
        }
        self.notifications.set_hold(HoldReason::SlideShow, false);
    }

    pub fn show_card(&self, card: AgentCard) {
        self.card_to_dock(Event::AgentCard(card));
    }

    /// A card for the dock. An approval puts the desktop icons back under
    /// the windows first (Super+Shift+D may have them on top), so nothing
    /// hides a question waiting for an answer.
    ///
    /// With no dock page ready (none yet, being made again, or loading
    /// again after its web process died), an approval waits in
    /// [`DockAgent`] and anything else in the backlog (the newest
    /// [`MAX_DOCK_BACKLOG`]); [`dock_ready`](Self::dock_ready) gives the
    /// page both.
    fn card_to_dock(&self, ev: Event) {
        let approval = matches!(
            &ev,
            Event::AgentCard(AgentCard::NeedsApproval { .. })
                | Event::AgentCardPushed(AgentCard::NeedsApproval { .. })
                | Event::AgentCardQueued(AgentCard::NeedsApproval { .. })
        );
        if approval {
            self.release_desktop_keyboard();
        }
        let page = self.dock_page.borrow().clone();
        match page {
            Some(w) => self.emit_to_window(&w, &ev),
            None if approval => {}
            None => {
                let mut backlog = self.dock_backlog.borrow_mut();
                backlog.push(ev);
                if backlog.len() > MAX_DOCK_BACKLOG {
                    backlog.remove(0);
                }
            }
        }
        self.refresh_question_mark();
    }

    /// The dock's ask: "Thinking…" at once, each route agentd names, then
    /// its answer (unless a newer ask started since).
    async fn dock_ask(self: Rc<Self>, text: String) {
        let seq = self.dock_agent.borrow_mut().begin();
        self.show_card(AgentCard::Working { place: None });
        let weak = Rc::downgrade(&self);
        let job = self.assistant.borrow().as_ref().map(|a| {
            a.ask(text, move |place| {
                if let Some(host) = weak.upgrade()
                    && host.dock_agent.borrow().show_working(seq)
                {
                    host.show_card(AgentCard::Working { place });
                }
            })
        });
        let r = match job {
            Some(job) => job.await,
            None => Err(AgentDown),
        };
        let card = self.dock_agent.borrow_mut().finish(seq, r);
        if let Some(card) = card {
            self.show_card(card);
        }
    }

    /// One approve for approval `id` (only one the host put on the dock,
    /// and only once): agentd's answer, as the card that takes its place.
    async fn dock_approve(self: Rc<Self>, id: uuid::Uuid) -> Result<AgentCard, String> {
        self.dock_agent
            .borrow_mut()
            .approve(id)
            .map_err(str::to_owned)?;
        self.refresh_question_mark();
        let r = self.agent_request(Request::Approve { id }).await;
        let card = self.dock_agent.borrow_mut().settle_answer(id, r);
        self.refresh_question_mark();
        Ok(card)
    }

    /// "Always" on a card that offers it (an app's first-use question), as
    /// for [`dock_approve`](Self::dock_approve). agentd refuses it while the
    /// screen is locked, and a phone can't send it.
    async fn dock_approve_always(self: Rc<Self>, id: uuid::Uuid) -> Result<AgentCard, String> {
        self.dock_agent
            .borrow_mut()
            .approve_always(id)
            .map_err(str::to_owned)?;
        self.refresh_question_mark();
        let r = self.agent_request(Request::ApproveAlways { id }).await;
        let card = self.dock_agent.borrow_mut().settle_answer(id, r);
        self.refresh_question_mark();
        Ok(card)
    }

    /// One decline (Not now, Esc), as for [`dock_approve`](Self::dock_approve).
    /// Its answer isn't shown: the card is already gone.
    async fn dock_decline(self: Rc<Self>, id: uuid::Uuid) -> Result<(), String> {
        self.dock_agent
            .borrow_mut()
            .decline(id)
            .map_err(str::to_owned)?;
        self.refresh_question_mark();
        let _ = self.agent_request(Request::Decline { id }).await;
        Ok(())
    }

    async fn agent_request(&self, req: Request) -> Result<pikko_ipc::Response, AgentDown> {
        let job = self.assistant.borrow().as_ref().map(|a| a.request(req));
        match job {
            Some(job) => job.await,
            None => Err(AgentDown),
        }
    }

    /// Undo of the change a card shows, once per change; never cancelled
    /// once sent. agentd's answer is the card that takes its place.
    async fn dock_undo(self: Rc<Self>, change_id: uuid::Uuid) -> Result<AgentCard, String> {
        let latest = self
            .dock_agent
            .borrow_mut()
            .undo(change_id)
            .map_err(str::to_owned)?;
        let job = self
            .assistant
            .borrow()
            .as_ref()
            .map(|a| a.undo(change_id, latest));
        let r = match job {
            Some(job) => job.await,
            None => Err(AgentDown),
        };
        let card = self.dock_agent.borrow_mut().settle(r);
        // The undo's answer may be a question, which `card_to_dock` never sees.
        self.refresh_question_mark();
        Ok(card)
    }

    fn dock_window(&self) -> Option<(gtk4::Window, Option<WebView>)> {
        self.open
            .borrow()
            .iter()
            .find(|o| o.surface == Surface::Dock)
            .map(|o| (o.window.clone(), o.view.clone()))
    }

    /// A Super tap: the keyboard goes to the dock's ask bar (the home's
    /// Ask Plutos line where the home replaced the dock), or, while the
    /// dock or the home holds it, comes back.
    pub fn toggle_ask_bar(self: &Rc<Self>) {
        if self.dock_engaged.get() || self.home_holds_keyboard() {
            self.release_dock_keyboard();
        } else {
            self.focus_ask_bar(None);
        }
    }

    /// Takes back the keyboard the host gave the dock (Esc, a second Super
    /// tap), telling the page. The screen comes back too, without waiting
    /// for the page (it may be stuck): the surface shrinks to the dock's
    /// strip and takes clicks only there; a page that is fine asks again
    /// for whatever room its card needs.
    /// The home's too, where it replaced the dock.
    pub fn release_dock_keyboard(&self) {
        self.release_home_keyboard();
        if !self.dock_engaged.replace(false) {
            return;
        }
        if let Some((window, view)) = self.dock_window() {
            release_keyboard(&window);
            let width = window.default_width().max(1);
            window.set_default_size(width, DOCK_HEIGHT as i32);
            // Until the page says where it is (it will, at once): the dock's
            // strip, or only the hot strip along the bottom edge while the
            // dock hides itself.
            let strip = resting_input_height(self.dock_autohide.get());
            layer::set_input_rects(
                &window,
                &[pikko_bridge::Rect {
                    x: 0,
                    y: DOCK_HEIGHT.saturating_sub(strip) as i32,
                    width: width.unsigned_abs(),
                    height: strip,
                }],
            );
            if let Some(v) = &view {
                view::emit(v, &Event::KeyboardReleased);
            }
        }
    }

    /// Puts the keyboard in the dock's ask bar (a Super tap; "Ask to
    /// change"), with `placeholder` (the default one when `None`), or in
    /// the home's Ask Plutos line where the home replaced the dock. False
    /// when there is neither.
    pub fn focus_ask_bar(self: &Rc<Self>, placeholder: Option<String>) -> bool {
        let placeholder = placeholder.unwrap_or_else(|| ask_placeholder(None));
        *self.ask_placeholder.borrow_mut() = placeholder.clone();
        let Some((window, view)) = self.dock_window() else {
            return self.focus_home(&Event::AskBarFocus { placeholder });
        };
        self.release_menubar_keyboard();
        self.release_desktop_keyboard();
        self.release_ring_keyboard();
        self.dock_engaged.set(true);
        // labwc gives an on-demand surface the keyboard only on a click
        // (and takes it away when a surface goes from exclusive back to on
        // demand): hold it exclusively until the page gives it back
        // (`surface_release_keyboard`: Esc, a click outside the dock, which
        // the page catches while it holds the keyboard, or opening an app)
        // or the host takes it back (Esc seen here, a second Super tap).
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        if let Some(v) = &view {
            v.grab_focus();
            view::emit(v, &Event::AskBarFocus { placeholder });
        }
        true
    }

    /// `org.pikkoos.Shell1.CannedAsk`: Settings asked for one of the fixed
    /// asks. It goes to the dock page only, as `dock_canned_ask`; the dock
    /// sends the one `agent_ask`. With no dock page ready the ask is refused
    /// (never kept for later: it would surprise the user when it came).
    pub fn canned_ask(&self, kind: CannedAsk) -> Result<(), String> {
        let page = self.dock_page.borrow().clone();
        let Some(w) = page else {
            return Err("the dock isn't ready".to_owned());
        };
        #[cfg(feature = "test-hooks")]
        if let Ok(serde_json::Value::String(name)) = serde_json::to_value(kind) {
            self.canned_asks.borrow_mut().push(name);
        }
        self.emit_to_window(&w, &Event::DockCannedAsk { kind });
        Ok(())
    }

    /// The canned asks accepted so far, as wire names.
    #[cfg(feature = "test-hooks")]
    pub fn canned_asks(&self) -> Vec<String> {
        self.canned_asks.borrow().clone()
    }

    /// Super+D: the keyboard goes to the dock's first app (labwc's own
    /// show-desktop isn't bound), the home's where the home replaced the
    /// dock, or, while the dock or the home holds it, comes back.
    /// Held like the ask bar's: Esc, a click elsewhere or a second Super+D
    /// gives it back.
    pub fn focus_dock(self: &Rc<Self>) {
        if self.dock_engaged.get() || self.home_holds_keyboard() {
            self.release_dock_keyboard();
            return;
        }
        let Some((window, view)) = self.dock_window() else {
            self.focus_home(&Event::KeyboardFocus);
            return;
        };
        self.release_menubar_keyboard();
        self.release_desktop_keyboard();
        self.release_ring_keyboard();
        self.dock_engaged.set(true);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        if let Some(v) = &view {
            v.grab_focus();
            view::emit(v, &Event::KeyboardFocus);
        }
    }

    /// Super+Shift+D (Task 31): the keyboard goes into the desktop icons
    /// (the first one), or, while they hold it, comes back. The dock and
    /// the menu bar give it up first.
    /// Where the home replaced the desktop icons, Super+Shift+D is
    /// Super+D.
    pub fn focus_desktop(self: &Rc<Self>) {
        if self.icons().is_none() && self.has_open(Surface::Home) {
            self.focus_dock();
            return;
        }
        self.release_dock_keyboard();
        self.release_menubar_keyboard();
        self.release_ring_keyboard();
        if let Some(icons) = self.icons() {
            icons.toggle_keyboard();
        }
    }

    /// Super+P: the keyboard goes into the card of what rings while it is up
    /// ([`Self::focus_ring`]), else into the first-plug card (the host's Esc
    /// closes it), or, while the card holds it, comes back. Neither card
    /// takes the keyboard by itself (an alarm or a plugged screen never
    /// takes the typing).
    pub fn focus_card(self: &Rc<Self>) {
        if self.focus_ring() {
            return;
        }
        let Some(w) = self.card_window.borrow().clone() else {
            // No card up: with two screens or more, Super+P asks about the
            // monitor now (Extend, Mirror, Use only the monitor), as a plug does.
            self.open_project_card();
            return;
        };
        if !w.is_visible() {
            return;
        }
        if w.keyboard_mode() == KeyboardMode::Exclusive {
            release_keyboard(&w);
            return;
        }
        self.release_dock_keyboard();
        self.release_menubar_keyboard();
        self.release_desktop_keyboard();
        w.set_keyboard_mode(KeyboardMode::Exclusive);
        if let Some(child) = w.child() {
            child.grab_focus();
        }
    }

    /// Super+P with no card up: the card about the monitor opens on the main
    /// display (a mirroring monitor shows the main display, so the card is
    /// seen either way) and takes the keyboard at once, since a key asked
    /// for it. Closing it (Esc) changes nothing.
    fn open_project_card(self: &Rc<Self>) {
        let target = self
            .screens
            .borrow()
            .as_ref()
            .and_then(Screens::project_target);
        let (Some(head), Some(main)) = (target, self.main_monitor()) else {
            return;
        };
        if self
            .screens
            .borrow()
            .as_ref()
            .and_then(|s| s.view(&head))
            .is_none()
        {
            return;
        }
        *self.card_head.borrow_mut() = Some(head);
        self.open_card(&main);
        let card = self.card_window.borrow().clone();
        if let Some(w) = card {
            self.release_dock_keyboard();
            self.release_menubar_keyboard();
            self.release_desktop_keyboard();
            w.set_keyboard_mode(KeyboardMode::Exclusive);
        }
    }

    /// Takes back the keyboard Super+Shift+D gave the desktop icons.
    fn release_desktop_keyboard(&self) {
        if let Some(icons) = self.icons() {
            icons.release_keyboard();
        }
    }

    /// Follows GNOME's accessibility settings (Task 31): native GTK gets
    /// the text scale as its font DPI, every open page the a11y event, and
    /// each page that opens later gets it when it says it is ready. Call
    /// it before any surface opens.
    pub fn start_a11y(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        let (prefs, watch) = a11y::watch(move |p| {
            if let Some(h) = host.upgrade() {
                h.a11y_changed(p);
            }
        });
        *self.a11y_watch.borrow_mut() = Some(watch);
        self.a11y.set(prefs);
        Wallpapers::set_motion(!prefs.reduced_motion && prefs.enable_animations);
        set_font_dpi(prefs.text_scaling_factor);
        crate::hc::set(prefs.high_contrast);
        // Whoever changes GTK's font DPI (this, or the session's own
        // settings), WebKit's zoom by it is undone on every page once the
        // change has reached the views.
        if let Some(gtk) = gtk4::Settings::default() {
            let host = Rc::downgrade(self);
            gtk.connect_gtk_xft_dpi_notify(move |_| {
                let host = host.clone();
                glib::idle_add_local_once(move || {
                    if let Some(h) = host.upgrade() {
                        h.unzoom_pages();
                    }
                });
            });
        }
    }

    fn a11y_changed(&self, prefs: A11yPrefs) {
        Wallpapers::set_motion(!prefs.reduced_motion && prefs.enable_animations);
        if prefs == self.a11y.get() {
            return;
        }
        self.a11y.set(prefs);
        set_font_dpi(prefs.text_scaling_factor);
        crate::hc::set(prefs.high_contrast);
        self.unzoom_pages();
        let ev = prefs.event();
        for v in self.web_views() {
            view::emit(&v, &ev);
        }
    }

    /// Every page at 1:1: its own text scale is the only one.
    fn unzoom_pages(&self) {
        let level = web_zoom_level(font_dpi());
        for v in self.web_views() {
            if v.zoom_level() != level {
                v.set_zoom_level(level);
            }
        }
    }

    /// The menu bar the keyboard goes to: the main screen's.
    fn main_menubar(&self) -> Option<(gtk4::Window, Option<WebView>)> {
        let main = self.main_monitor();
        let open = self.open.borrow();
        let bars = || open.iter().filter(|o| o.surface == Surface::MenuBar);
        bars()
            .find(|o| main.is_some() && layer::layer_monitor(&o.window) == main)
            .or_else(|| bars().next())
            .map(|o| (o.window.clone(), o.view.clone()))
    }

    /// Super+M: the keyboard goes to the menu bar's Pikko menu, or, while
    /// the bar holds it, comes back. Until then the page takes every click
    /// on the screen (so a click elsewhere gives it back) and Esc, seen
    /// here first, always gives it back.
    pub fn focus_menu_bar(&self) {
        if self.menubar_engaged.borrow().is_some() {
            self.release_menubar_keyboard();
            return;
        }
        let Some((window, view)) = self.main_menubar() else {
            return;
        };
        self.release_dock_keyboard();
        self.release_desktop_keyboard();
        self.release_ring_keyboard();
        *self.menubar_engaged.borrow_mut() = Some(window.clone());
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        if let Some(v) = &view {
            v.grab_focus();
            view::emit(v, &Event::KeyboardFocus);
        }
    }

    /// The page gave the keyboard back (`surface_release_keyboard`).
    fn menubar_released(&self, w: &gtk4::Window) {
        let mut engaged = self.menubar_engaged.borrow_mut();
        if engaged.as_ref() == Some(w) {
            *engaged = None;
        }
    }

    /// Takes back the keyboard the host gave the menu bar, telling the
    /// page. The screen comes back without waiting for the page: the bar
    /// shrinks to its strip and takes clicks only there.
    pub fn release_menubar_keyboard(&self) {
        let Some(window) = self.menubar_engaged.borrow_mut().take() else {
            return;
        };
        release_keyboard(&window);
        let width = window.default_width().max(1);
        window.set_default_size(width, MENU_BAR_HEIGHT as i32);
        layer::set_input_rects(
            &window,
            &[pikko_bridge::Rect {
                x: 0,
                y: 0,
                width: width.unsigned_abs(),
                height: MENU_BAR_HEIGHT,
            }],
        );
        let view = self
            .open
            .borrow()
            .iter()
            .find(|o| o.window == window)
            .and_then(|o| o.view.clone());
        if let Some(v) = &view {
            view::emit(v, &Event::KeyboardReleased);
        }
    }

    /// Super+E: the home folder (`file://$HOME`) in the default
    /// `inode/directory` app, started like any app (its own scope, the
    /// apps' socket).
    pub fn open_home(&self) {
        let home = glib::home_dir();
        glib::MainContext::default().spawn_local(async move {
            if let Err(e) = apps::open_file(&home).await {
                eprintln!("pikko-shell: the home folder didn't open: {e:?}");
            }
        });
    }

    /// Ctrl+Comma: the Settings app, started as the dock starts it (its own
    /// scope, the apps' socket); one that is already open comes forward.
    pub fn open_settings(&self) {
        glib::MainContext::default().spawn_local(async move {
            match apps::launch(SETTINGS_APP).await {
                Ok(()) => count_launch(SETTINGS_APP),
                Err(e) => {
                    if let apps::LaunchError::Failed(why) = &e {
                        eprintln!("pikko-shell: {SETTINGS_APP} didn't start: {why}");
                    }
                }
            }
        });
    }

    /// Ctrl+Alt+Esc: the keyboard goes to the main screen's menu bar (as
    /// Super+M gives it) and the bar opens its Force quit dialog, the one the
    /// Plutos menu opens. The page asks the host for the list and for each
    /// quit, so what may be ended is decided there, not here. `pick` is the
    /// app picked when it opens, if it is in the list.
    pub fn force_quit_dialog(&self, pick: Option<String>) {
        if self.menubar_engaged.borrow().is_none() {
            self.focus_menu_bar();
        }
        let view = self.main_menubar().and_then(|(_, v)| v);
        if let Some(v) = &view {
            view::emit(v, &Event::ForceQuitOpen { id: pick });
        }
    }

    /// Print: the main screen, saved to Pictures/Screenshots, and a
    /// notification that says so (its Open opens the file). The capture
    /// and the file are made off the main loop; the picture goes nowhere
    /// else.
    pub fn screenshot(self: &Rc<Self>) {
        self.take_screenshot(None);
    }

    /// A picture was taken and saved, or wasn't: the notification says so.
    fn screenshot_saved(
        self: &Rc<Self>,
        saved: Result<Result<std::path::PathBuf, String>, Box<dyn std::any::Any + Send>>,
    ) {
        match saved {
            Ok(Ok(path)) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notifications.notify_own(
                    screenshot::saved_notification(&name),
                    move |action| {
                        if action != screenshot::OPEN_ACTION {
                            return;
                        }
                        let path = path.clone();
                        glib::MainContext::default().spawn_local(async move {
                            if let Err(e) = apps::open_file(&path).await {
                                eprintln!("pikko-shell: the screenshot didn't open: {e:?}");
                            }
                        });
                    },
                );
            }
            Ok(Err(e)) => {
                eprintln!("pikko-shell: no screenshot: {e}");
                self.notifications.notify(screenshot::failed_notification());
            }
            Err(_) => {
                eprintln!("pikko-shell: no screenshot: the capture stopped");
                self.notifications.notify(screenshot::failed_notification());
            }
        }
    }

    /// What Esc does inside each surface, as a method (no key is bound to
    /// it): the command bar or panel on top closes; else a keyboard the
    /// host gave the menu bar or the dock comes back.
    pub fn close_top_surface(self: &Rc<Self>) {
        for surface in [
            Surface::CommandBar,
            Surface::ControlCentre,
            Surface::NotificationHistory,
            Surface::WallpaperPicker,
            Surface::Overview,
            Surface::AppsGrid,
            Surface::ScreenshotBar,
        ] {
            if let Some((w, _)) = self.panel_entry(surface)
                && w.is_visible()
            {
                self.hide_panel(&w);
                return;
            }
        }
        self.release_menubar_keyboard();
        self.release_dock_keyboard();
    }

    /// Acts on a window the dock shows. A minimised window is brought back
    /// before it is raised.
    fn window_act(&self, id: u32, action: WindowAction) -> Result<(), String> {
        let minimised = {
            let windows = self.windows.borrow();
            let w = windows
                .all()
                .iter()
                .find(|w| w.id == id)
                .ok_or("That window is closed.")?;
            w.minimised
        };
        if action.is_place() && !self.can_place.get() {
            return Err("This desktop can't place windows.".to_owned());
        }
        let cmds = match action {
            WindowAction::Activate if minimised => {
                vec![WlCommand::Unminimise(id), WlCommand::Activate(id)]
            }
            WindowAction::Activate => vec![WlCommand::Activate(id)],
            WindowAction::Minimise => vec![WlCommand::Minimise(id)],
            WindowAction::Maximise => vec![WlCommand::Maximise(id)],
            WindowAction::Close => vec![WlCommand::Close(id)],
            place => vec![WlCommand::Action(id, place)],
        };
        for c in cmds {
            self.window_command(c);
        }
        Ok(())
    }

    /// The network in use wants a sign-in: a notification whose action (or
    /// click) opens the sign-in page in the default browser.
    fn portal_notice(self: &Rc<Self>) {
        use pikko_shell_core::menubar::{
            PORTAL_ACTION, PORTAL_BODY, PORTAL_LABEL, PORTAL_TITLE, PORTAL_URL,
        };
        let incoming = pikko_shell_core::notify::Incoming {
            app_name: "Network".to_owned(),
            summary: PORTAL_TITLE.to_owned(),
            body: PORTAL_BODY.to_owned(),
            actions: vec![(PORTAL_ACTION.to_owned(), PORTAL_LABEL.to_owned())],
            expire_timeout: -1,
            replaces_id: 0,
            desktop_entry: None,
            critical: false,
        };
        self.notifications.notify_own(incoming, |action| {
            if action != PORTAL_ACTION && action != pikko_shell_core::notify::DEFAULT_ACTION {
                return;
            }
            // Started without waiting for it; its output isn't wanted.
            let argv: [&std::ffi::OsStr; 2] = [
                std::ffi::OsStr::new("xdg-open"),
                std::ffi::OsStr::new(PORTAL_URL),
            ];
            if let Err(e) = gio::Subprocess::newv(
                &argv,
                gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE,
            ) {
                eprintln!("pikko-shell: the sign-in page didn't open: {e}");
            }
        });
    }

    /// The Wi-Fi networks for `surface`, with fresh tokens (its earlier
    /// ones stop working), sent to it as an `Event::Wifi` and returned as
    /// that event's data.
    async fn wifi_list(&self, surface: Surface) -> Result<Value, String> {
        let now = nm::list().await?;
        let networks = self
            .wifi_tokens
            .borrow_mut()
            .issue(surface, networks(&now.aps));
        let ev = Event::Wifi {
            enabled: now.enabled,
            networks,
            available: now.available,
            switched_off: now.switched_off,
        };
        self.emit_to(surface, &ev);
        let mut v = serde_json::to_value(&ev).map_err(|e| e.to_string())?;
        Ok(v["data"].take())
    }

    /// Joins the network `token` stands for in `surface`'s latest list.
    async fn wifi_connect(&self, surface: Surface, token: &str) -> Result<Value, String> {
        let target = self
            .wifi_tokens
            .borrow()
            .resolve(surface, token)
            .cloned()
            .ok_or(STALE_WIFI_LIST)?;
        nm::connect(&target).await?;
        Ok(json!(true))
    }

    /// The command bar's search: what `text` finds in All mode, with fresh
    /// tokens for `surface` (its earlier ones stop working), sent to it as
    /// an `Event::Results` and returned as that event's data. A search
    /// that a newer one overtook shows nothing. Files are read off the main
    /// loop, within the name search's budget, one search at a time (one
    /// waiting at most: the newest). Nothing here goes to agentd or the
    /// network.
    async fn search(self: &Rc<Self>, surface: Surface, text: String) -> Result<Value, String> {
        let generation = match self.search_gen.get().wrapping_add(1) {
            0 => 1,
            n => n,
        };
        self.search_gen.set(generation);
        let query = clip(text.trim(), launcher::MAX_QUERY).to_owned();
        let home = glib::home_dir();
        let xbel = glib::user_data_dir().join("recently-used.xbel");
        if !self.file_turn(generation).await {
            return Err(SUPERSEDED.to_owned());
        }
        let (q, h) = (query.clone(), home.clone());
        let read = gio::spawn_blocking(move || {
            let recent = recent::recent_files(&xbel, RECENT_READ);
            let found = if q.chars().count() >= launcher::MIN_NAME_SEARCH {
                recent::name_search(&h, &q, SearchBudget::DEFAULT)
            } else {
                Vec::new()
            };
            (recent, found)
        })
        .await;
        self.pass_file_turn();
        let (recent, found) = read.unwrap_or_default();
        if self.search_gen.get() != generation {
            return Err(SUPERSEDED.to_owned());
        }
        let files = launcher::rank_files(&query, &recent, &found);
        let apps: Vec<Candidate> = apps::list()
            .into_iter()
            .map(|(id, name)| Candidate {
                id,
                name,
                keywords: Vec::new(),
            })
            .collect();
        let uses = launcher::load_uses(&launch_counts());
        let pinned = self.dock.borrow().pinned();
        let mut groups = launcher::all_groups(&Sources {
            query: &query,
            apps: &apps,
            uses: &uses,
            pinned: &pinned,
            files: &files,
            home: &home,
            answer: pikko_shell_core::calc::evaluate_now(&query),
        });
        // Files: the apps that open them, as GIO lists them.
        for (_, items) in &mut groups {
            for item in items.iter_mut() {
                if let Target::File(p) = &item.target {
                    item.open_with = apps::handlers(p, MAX_OPEN_WITH)
                        .into_iter()
                        .map(|(desktop_id, name)| OpenWithApp {
                            desktop_id,
                            name: plain_text(&name, launcher::MAX_TITLE),
                        })
                        .collect();
                }
            }
        }
        // "Present on {monitor}" / "Stop presenting", with the commands.
        let present = {
            let screens = self.screens.borrow();
            screens.as_ref().map_or_else(Vec::new, |s| {
                launcher::present_commands(&query, &s.present_choices(), s.presenting().is_some())
            })
        };
        if !present.is_empty() {
            match groups.iter_mut().find(|(k, _)| *k == ResultKind::Commands) {
                Some((_, items)) => {
                    items.extend(present);
                    items.truncate(launcher::MAX_PER_GROUP);
                }
                None => groups.push((ResultKind::Commands, present)),
            }
        }
        let groups = self.results.borrow_mut().issue(surface, groups);
        let ev = Event::Results {
            query_id: generation,
            groups,
        };
        self.emit_to(surface, &ev);
        let mut v = serde_json::to_value(&ev).map_err(|e| e.to_string())?;
        Ok(v["data"].take())
    }

    /// Opens the result `token` names in `surface`'s latest results.
    async fn search_open(self: &Rc<Self>, surface: Surface, token: &str) -> Result<Value, String> {
        let act = self
            .results
            .borrow()
            .act(surface, token, &ResultAction::Open)
            .map_err(str::to_owned)?;
        self.search_act(act).await
    }

    /// One of the Actions menu's entries on the result `token` names.
    async fn search_action(
        self: &Rc<Self>,
        surface: Surface,
        token: &str,
        action: &ResultAction,
    ) -> Result<Value, String> {
        let act = self
            .results
            .borrow()
            .act(surface, token, action)
            .map_err(str::to_owned)?;
        self.search_act(act).await
    }

    /// Does what a result's action does (already checked against what the
    /// host issued), then closes the bar; pinning keeps it open.
    async fn search_act(self: &Rc<Self>, act: Act) -> Result<Value, String> {
        let words = |e: apps::LaunchError| {
            if let apps::LaunchError::Failed(why) = &e {
                eprintln!("pikko-shell: didn't open: {why}");
            }
            e.words().to_owned()
        };
        match act {
            Act::Open(Target::App(id)) => {
                apps::launch(&id).await.map_err(words)?;
                count_launch(&id);
            }
            Act::Open(Target::File(path)) => apps::open_file(&path).await.map_err(words)?,
            Act::OpenWith(path, id) => apps::open_file_with(&path, &id).await.map_err(words)?,
            // The control centre opens on the bar's screen (and the bar,
            // one panel at a time, closes).
            Act::Open(Target::Setting(_)) => {
                let monitor = self
                    .panel_entry(Surface::CommandBar)
                    .and_then(|(w, _)| layer::layer_monitor(&w));
                self.open_panel(Surface::ControlCentre, monitor);
                return Ok(json!(true));
            }
            // Closed first: nothing of the bar stays over the lock or sleep.
            Act::Open(Target::Command(c)) => {
                self.close_command_bar();
                match c {
                    Command::Lock => lock::lock_now(),
                    Command::Sleep => logind::suspend().await.map_err(str::to_owned)?,
                    // The same flow as the menu bar's: apps asked to close
                    // first, then the apps still open listed.
                    Command::LogOut => return self.power_request(PowerAction::LogOut),
                    Command::Restart => return self.power_request(PowerAction::Restart),
                    Command::ShutDown => return self.power_request(PowerAction::ShutDown),
                    // Files opens at the Bin, where Empty Bin asks first.
                    Command::EmptyBin => self.open_bin_window(),
                    // The grid opens on the bar's screen (the bar closed).
                    Command::Apps => {
                        self.appsgrid_side.set(false);
                        self.open_panel(Surface::AppsGrid, None);
                    }
                }
                return Ok(json!(true));
            }
            Act::Open(Target::Answer(answer)) => copy_text(&answer),
            Act::Open(Target::Present(Some(head))) => {
                self.present_on(&head)?;
            }
            Act::Open(Target::Present(None)) => self.stop_presenting(),
            Act::CopyPath(path) => copy_text(&path.to_string_lossy()),
            Act::Pin(id) => {
                dock::pin(self.dock_settings.borrow().as_ref(), &id)?;
                return Ok(json!(true));
            }
        }
        self.close_command_bar();
        Ok(json!(true))
    }

    /// Closes (hides) the command bar, if it is open.
    fn close_command_bar(self: &Rc<Self>) {
        if let Some((w, _)) = self.panel_entry(Surface::CommandBar) {
            self.hide_panel(&w);
        }
    }

    /// Waits until search `generation` may read files: true to read now,
    /// false when a newer search replaced it (it reads nothing).
    async fn file_turn(&self, generation: u32) -> bool {
        let turn = self.file_search.borrow_mut().request(generation);
        match turn {
            Turn::Run => true,
            Turn::Wait { dropped } => {
                if let Some(old) = dropped
                    && let Some(tx) = self.file_turns.borrow_mut().remove(&old)
                {
                    let _ = tx.try_send(false);
                }
                let (tx, rx) = async_channel::bounded(1);
                self.file_turns.borrow_mut().insert(generation, tx);
                rx.recv().await.unwrap_or(false)
            }
        }
    }

    /// The search reading files is done: the one waiting reads next.
    fn pass_file_turn(&self) {
        loop {
            let next = self.file_search.borrow_mut().done();
            let Some(next) = next else { return };
            let tx = self.file_turns.borrow_mut().remove(&next);
            match tx {
                Some(tx) if tx.try_send(true).is_ok() => return,
                // Its search is gone: the turn goes on (never stuck).
                _ => continue,
            }
        }
    }

    /// Esc on the command bar (seen by the host first): true to let the
    /// page have it (its Actions menu or snippet editor is open: it closes
    /// that), with the bar closed anyway [`ESC_GRACE`] later unless the
    /// page says it closed (a held Esc's repeats don't put that off); false
    /// to close the bar now, as for a second Esc within a second.
    fn cmdbar_escape(self: &Rc<Self>, w: &gtk4::Window) -> bool {
        let press = self
            .esc_keys
            .borrow_mut()
            .press(std::time::Instant::now(), self.cmdbar_menu.get());
        match press {
            Escape::CloseNow => false,
            // A held Esc repeats: the first press's timer keeps running.
            Escape::PageFirst { start_timer: false } => true,
            Escape::PageFirst { start_timer: true } => {
                if let Some(t) = self.esc_timer.take() {
                    t.remove();
                }
                let host = Rc::downgrade(self);
                let w = w.downgrade();
                let timer = glib::timeout_add_local_once(ESC_GRACE, move || {
                    let Some(host) = host.upgrade() else { return };
                    // This timer is done; forget it rather than remove it.
                    let _done = host.esc_timer.take();
                    host.esc_keys.borrow_mut().timer_done();
                    if host.cmdbar_menu.get()
                        && let Some(w) = w.upgrade()
                    {
                        host.hide_panel(&w);
                    }
                });
                *self.esc_timer.borrow_mut() = Some(timer);
                true
            }
        }
    }

    /// The command bar's page says its Actions menu (or snippet editor)
    /// opened or closed.
    fn set_cmdbar_menu(&self, open: bool) {
        self.cmdbar_menu.set(open);
        if !open && let Some(t) = self.esc_timer.take() {
            t.remove();
            self.esc_keys.borrow_mut().timer_done();
        }
    }

    /// The command bar closed: no menu is open any more, its results stop
    /// working, and its page empties its field (`Results` with query_id 0)
    /// so it opens empty next time; nothing typed after it opens again is
    /// ever cleared.
    fn cmdbar_closed(&self) {
        self.set_cmdbar_menu(false);
        self.esc_keys.borrow_mut().reset();
        *self.cmdbar_query.borrow_mut() = (SearchMode::All, String::new());
        let groups = self
            .results
            .borrow_mut()
            .issue(Surface::CommandBar, Vec::new());
        self.emit_to(
            Surface::CommandBar,
            &Event::Results {
                query_id: 0,
                groups,
            },
        );
    }

    /// The command bar shows `mode`: a list in it changed (the clipboard,
    /// the windows), so it is sent again, matching what is typed.
    fn cmdbar_list_changed(self: &Rc<Self>, mode: SearchMode) {
        let visible = self
            .panel_entry(Surface::CommandBar)
            .is_some_and(|(w, _)| w.is_visible());
        let (shown, text) = self.cmdbar_query.borrow().clone();
        if !visible || shown != mode {
            return;
        }
        let ev = match mode {
            SearchMode::Clipboard => match self.clip_views(&text) {
                Ok(items) => Event::Clip { items },
                Err(_) => return,
            },
            SearchMode::Windows => Event::Windows {
                windows: self.window_list(&text),
                place: self.can_place.get(),
            },
            _ => return,
        };
        self.emit_to(Surface::CommandBar, &ev);
    }

    /// Remembers what the command bar shows (`surface` is the bar).
    fn cmdbar_shows(&self, surface: Surface, mode: SearchMode, text: &str) {
        if surface == Surface::CommandBar {
            *self.cmdbar_query.borrow_mut() = (mode, text.to_owned());
        }
    }

    /// The clipboard items matching `text`, as the command bar shows them.
    fn clip_views(&self, text: &str) -> Result<Vec<pikko_bridge::ClipView>, String> {
        let items = self.clip_items.borrow();
        let items = items.as_ref().ok_or(NO_CLIPBOARD)?;
        Ok(clipboard::matching(items, text)
            .into_iter()
            .map(clipboard::view)
            .collect())
    }

    /// Clipboard mode's list (also the reply to `clip_list`).
    fn clip_list(&self, surface: Surface, text: &str) -> Result<Value, String> {
        self.cmdbar_shows(surface, SearchMode::Clipboard, text);
        let items = self.clip_views(text)?;
        Ok(json!({ "items": items }))
    }

    /// Item `id` of the clipboard history, if it is still there.
    fn clip_known(&self, id: u32) -> Result<(), String> {
        let items = self.clip_items.borrow();
        let items = items.as_ref().ok_or(NO_CLIPBOARD)?;
        if items.iter().any(|i| i.id == id) {
            Ok(())
        } else {
            Err(clipboard::ClipError::Gone.words().to_owned())
        }
    }

    /// Runs `f` on the user's snippets (read from
    /// `$XDG_CONFIG_HOME/pikko/snippets.json` the first time).
    fn with_snippets<T>(&self, f: impl FnOnce(&mut snippets::Store) -> T) -> T {
        let mut store = self.snippets.borrow_mut();
        let store = store.get_or_insert_with(|| {
            snippets::Store::load(glib::user_config_dir().join(snippets::SNIPPETS_FILE))
        });
        f(store)
    }

    /// Snippets mode's list (also the reply to `snippet_list`).
    fn snippet_list(&self, surface: Surface, text: &str) -> Value {
        self.cmdbar_shows(surface, SearchMode::Snippets, text);
        let items: Vec<SnippetView> = self.with_snippets(|s| {
            s.search(text)
                .into_iter()
                .map(|s| SnippetView {
                    id: s.id,
                    short: s.short.clone(),
                    text: s.text.clone(),
                })
                .collect()
        });
        json!({ "items": items })
    }

    /// "Paste": the snippet goes to the clipboard (through data control
    /// when the worker has it, else GTK's clipboard).
    fn snippet_copy(&self, id: u32) -> Result<Value, String> {
        let text = self
            .with_snippets(|s| s.get(id).map(|s| s.text.clone()))
            .ok_or(SnippetError::Gone.words())?;
        if self.clip_items.borrow().is_some() {
            self.window_command(WlCommand::CopyText(text));
        } else {
            copy_text(&text);
        }
        Ok(json!(true))
    }

    /// The app windows matching `text`, as Windows mode shows them, named
    /// after the installed apps the dock already read. Never read here, on
    /// the main loop: until they are (off the main loop, once), windows go
    /// by their app ids, and the list is sent again when the names come.
    fn window_list(self: &Rc<Self>, text: &str) -> Vec<WindowView> {
        let windows = self.windows.borrow();
        let dock = self.dock.borrow();
        if let Some(apps) = dock.cached_installed() {
            return window_views(windows.all(), apps, text);
        }
        drop(dock);
        if !self.apps_loading.replace(true) {
            let host = Rc::downgrade(self);
            glib::MainContext::default().spawn_local(async move {
                let read = gio::spawn_blocking(|| (apps::installed(), apps::launchable())).await;
                let Some(host) = host.upgrade() else { return };
                host.apps_loading.set(false);
                if let Ok(apps) = read {
                    host.dock.borrow_mut().prime(apps);
                    host.cmdbar_list_changed(SearchMode::Windows);
                }
            });
        }
        window_views(windows.all(), &[], text)
    }

    /// The command bar's AI chat: one ask, its answer as the reply (the
    /// page threads them). Where it runs, as agentd names it, goes to the
    /// bar as `agent_card` Working events. Only the text typed in AI chat
    /// is sent. An answer that asks first is queued on the dock too, where
    /// approvals are answered.
    async fn cmdbar_ask(self: Rc<Self>, text: String) -> Result<Value, String> {
        let weak = Rc::downgrade(&self);
        let job = self.assistant.borrow().as_ref().map(|a| {
            a.ask(text, move |place| {
                if let Some(host) = weak.upgrade() {
                    host.emit_to(
                        Surface::CommandBar,
                        &Event::AgentCard(AgentCard::Working { place }),
                    );
                }
            })
        });
        let r = match job {
            Some(job) => job.await,
            None => Err(AgentDown),
        };
        // An approval goes to the dock's queue: never in front of, nor in
        // place of, the card the dock shows, and outside its asks' sequence
        // (no older answer of the dock's can replace it).
        let answer = self.dock_agent.borrow_mut().chat(r);
        if let Some(card) = answer.queue {
            self.card_to_dock(Event::AgentCardQueued(card));
        }
        serde_json::to_value(answer.reply).map_err(|e| e.to_string())
    }

    /// Every open surface with a web view: its kind, window and view (the
    /// test hooks look into them).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn surface_views(&self) -> Vec<(Surface, gtk4::Window, WebView)> {
        self.open
            .borrow()
            .iter()
            .filter_map(|o| Some((o.surface, o.window.clone(), o.view.clone()?)))
            .collect()
    }

    /// The web views open now.
    pub fn web_views(&self) -> Vec<WebView> {
        self.open
            .borrow()
            .iter()
            .filter_map(|o| o.view.clone())
            .collect()
    }

    /// The indicator's label as shown.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn indicator_label(&self) -> &'static str {
        self.indicator.get().label()
    }

    /// The ask bar's placeholder as last given to the dock.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn ask_placeholder(&self) -> String {
        self.ask_placeholder.borrow().clone()
    }

    /// Starts the Wayland worker on the shell's own display (the session's
    /// trusted socket, from trusted.env) and keeps [`Host::toplevels`]
    /// up to date from its events.
    pub fn start_wayland_worker(self: &Rc<Self>) {
        // Test hooks only: the worker may use another compositor than GTK
        // (the rig kills that one to check the disconnect path).
        #[cfg(feature = "test-hooks")]
        let display = std::env::var("PIKKO_TEST_WL_DISPLAY")
            .ok()
            .filter(|d| !d.is_empty())
            .or_else(|| std::env::var("WAYLAND_DISPLAY").ok());
        #[cfg(not(feature = "test-hooks"))]
        let display = std::env::var("WAYLAND_DISPLAY").ok();
        let display = match display {
            Some(d) if !d.is_empty() => d,
            _ => {
                eprintln!("pikko-shell: WAYLAND_DISPLAY is not set; windows are not tracked");
                return;
            }
        };
        let pins = glib::user_data_dir().join(clipboard::PINS_FILE);
        let (handle, events) = Worker::spawn(&display, Some(pins));
        // Idle: screens off, then the lock, through this worker.
        let idle_handle = handle.clone();
        idle::start(move |cmd| idle_handle.send(cmd));
        // Sleep after: its own idle watch on the same worker.
        let sleep_handle = handle.clone();
        sleep_timer::start(move |cmd| sleep_handle.send(cmd));
        idle::set_presenting(self.notifications.holding(HoldReason::Presenting));
        *self.wl.borrow_mut() = Some(handle);
        // Night light that was on stays on.
        if self.control.borrow().night_light {
            self.apply_night_light();
        }
        let host = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            // Disconnected, or the channel closed (the thread never started
            // or died): either way the worker is gone.
            while let Ok(event) = events.recv().await {
                let Some(host) = host.upgrade() else {
                    return;
                };
                match event {
                    WlEvent::Toplevel(ev) => {
                        // wl-mirror's window is never one of the user's.
                        let mirroring = !host.mirrors.borrow().is_empty();
                        let Some(ev) = host.mirror_windows.borrow_mut().filter(ev, mirroring)
                        else {
                            continue;
                        };
                        if let ToplevelEvent::Changed(after) = &ev {
                            let windows = host.windows.borrow();
                            if let Some(before) = windows.all().iter().find(|w| w.id == after.id) {
                                host.window_moves.borrow_mut().changed(
                                    before,
                                    after,
                                    std::time::Instant::now(),
                                );
                            }
                        }
                        let tracked = ev.clone();
                        let closed = match &ev {
                            ToplevelEvent::Closed(id) => Some(*id),
                            _ => None,
                        };
                        host.windows.borrow_mut().apply(ev);
                        // After the list has it, so the overview shows it.
                        host.spaces_track(&tracked);
                        host.hidden_windows_changed();
                        host.front_changed();
                        host.cmdbar_list_changed(SearchMode::Windows);
                        if let Some(id) = closed {
                            host.power_window_closed(id);
                        }
                    }
                    WlEvent::Gamma(infos) => *host.gamma.borrow_mut() = infos,
                    WlEvent::CanPlace(on) => {
                        host.can_place.set(on);
                        host.cmdbar_list_changed(SearchMode::Windows);
                    }
                    WlEvent::Clip(items) => {
                        *host.clip_items.borrow_mut() = Some(items);
                        host.cmdbar_list_changed(SearchMode::Clipboard);
                    }
                    WlEvent::Heads(heads) => host.heads_changed(heads),
                    WlEvent::Idle(idled) => idle::on_wayland(idled),
                    WlEvent::Idled { id } => sleep_timer::on_idled(id),
                    WlEvent::Resumed { id } => sleep_timer::on_resumed(id),
                    WlEvent::PapReading(reading) => host.set_compositor_reading(Some(reading)),
                    WlEvent::Disconnected => {
                        host.set_compositor_reading(None);
                        break;
                    }
                }
            }
            if let Some(host) = host.upgrade() {
                host.wayland_gone();
            }
        });
    }

    /// Starts the apps' rights (Task 24), after the Wayland worker: the
    /// saved rights, the built-in apps' defaults and the never-show apps go
    /// to the compositor through it, and again whenever they change.
    pub fn start_pap_rights(self: &Rc<Self>) {
        let host = Rc::downgrade(self);
        let rights = crate::services::pap_rights::PapRights::start(move |op| {
            if let Some(host) = host.upgrade() {
                host.window_command(WlCommand::PapRights(op));
            }
        });
        *self.pap_rights.borrow_mut() = Some(rights);
    }

    /// The menu bar's looking dot lists `list` (Task 25).
    /// What agentd's screen session reads (the looking dot).
    fn set_agentd_reading(&self, list: Vec<pikko_shell_core::pap_rights::ReadingApp>) {
        if self.menubar.borrow_mut().set_agentd_reading(list) {
            self.reading_changed();
        }
    }

    /// What the compositor says is read (the looking dot); `None` when it
    /// says nothing (older than admin version 3, or gone).
    fn set_compositor_reading(
        &self,
        reading: Option<pikko_shell_core::pap_rights::CompositorReading>,
    ) {
        if self.menubar.borrow_mut().set_compositor_reading(reading) {
            self.reading_changed();
        }
    }

    /// The looking dot's list changed: every menu bar is told.
    fn reading_changed(&self) {
        let reading = self.menubar.borrow().reading_event();
        self.emit_to(Surface::MenuBar, &reading);
        self.menubar_changed();
    }

    /// The names the looking dot listed, each list as shown, newest last
    /// (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn reading_seen(&self) -> Vec<Vec<String>> {
        self.menubar.borrow().reading_seen().to_vec()
    }

    /// Whether the menu bar's dot is on (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn menubar_dot(&self) -> bool {
        matches!(
            self.menubar.borrow().event(),
            Event::MenuBar { looking: true, .. }
        )
    }

    /// The apps the looking dot lists now, by id (test hooks).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn reading_now(&self) -> Vec<String> {
        self.menubar
            .borrow()
            .reading()
            .iter()
            .map(|a| a.app_id.clone())
            .collect()
    }

    /// The looking dot's "Stop reading <App>", for an app it lists: the
    /// app's `see` goes for the rest of the screen session, in the
    /// compositor at once (its scenes leave the reader) and in agentd (its
    /// windows are hidden whole from the next step). Nothing is saved.
    pub fn stop_reading(self: &Rc<Self>, app_id: &str) -> Result<Value, String> {
        if !self.menubar.borrow().reads(app_id) {
            return Err(NOT_READ_NOW.to_owned());
        }
        let rights = self.pap_rights.borrow().clone();
        if let Some(rights) = rights {
            rights.stop_reading(app_id);
        }
        // Gone from the list at once; the compositor and agentd confirm.
        if self.menubar.borrow_mut().stop_listing(app_id) {
            self.reading_changed();
        }
        let host = self.clone();
        let req = Request::PapStopReading {
            app_id: app_id.to_owned(),
        };
        glib::MainContext::default().spawn_local(async move {
            if host.agent_request(req).await.is_err() {
                eprintln!("pikko-shell: agentd didn't hear Stop reading");
            }
        });
        Ok(json!(true))
    }

    /// `Shell1.SetRights` from Settings (the caller was checked): saved in
    /// `pap-rights.toml`, and given to the app at once.
    pub fn set_pap_rights(&self, app_id: &str, rights: u8) -> Result<(), String> {
        let service = self.pap_rights.borrow().clone();
        match service {
            Some(s) => s.set_rights(app_id, rights),
            None => Err(pikko_shell_core::pap_rights::NOT_READY.into()),
        }
    }

    /// The worker ended: its windows can no longer be seen or acted on, so
    /// they are forgotten (no ghost windows) and commands go nowhere. The
    /// worker does not come back; the session restarts the shell with the
    /// compositor.
    fn wayland_gone(&self) {
        eprintln!("pikko-shell: Wayland worker disconnected; windows are no longer tracked");
        self.windows.borrow_mut().clear();
        *self.spaces.borrow_mut() = pikko_syscore::spaces::Spaces::new();
        self.can_place.set(false);
        *self.wl.borrow_mut() = None;
        *self.clip_items.borrow_mut() = None;
        self.front_changed();
    }

    /// The app windows open now, in the order they were first seen.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn toplevels(&self) -> Vec<Toplevel> {
        self.windows.borrow().all().to_vec()
    }

    /// Asks the compositor to act on a window (ignored while there is no
    /// worker, or for a window that is gone).
    pub fn window_command(&self, cmd: WlCommand) {
        if let Some(wl) = self.wl.borrow().as_ref() {
            wl.send(cmd);
        }
    }

    /// The bridge handler of the first open surface of this kind, or one
    /// with no window when none is open (the test hooks' `CallAs`).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    /// With `output`, the one on that screen; a dialog is the first-plug
    /// card when it is open (the toast is a dialog too).
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn handler_for(self: &Rc<Self>, surface: Surface, output: Option<&str>) -> Handler {
        let on = |w: &gtk4::Window| {
            output.is_none_or(|out| {
                layer::layer_monitor(w)
                    .and_then(|m| m.connector())
                    .is_some_and(|c| c.as_str() == out)
            })
        };
        let card = self
            .card_window
            .borrow()
            .clone()
            .filter(|w| surface == Surface::Dialog && on(w));
        let window = card
            .or_else(|| {
                self.open
                    .borrow()
                    .iter()
                    .find(|o| o.surface == surface && on(&o.window))
                    .map(|o| o.window.clone())
            })
            .map(|w| w.downgrade());
        handler(Rc::downgrade(self), surface, window)
    }

    /// Draws the native entry for `slot` on `window`'s surface (refused for a
    /// surface that has none).
    fn set_native_slot(
        &self,
        window: &gtk4::Window,
        slot: pikko_bridge::NativeSlot,
        rect: pikko_bridge::Rect,
    ) -> Result<(), String> {
        let native = self
            .open
            .borrow()
            .iter()
            .find(|o| &o.window == window)
            .and_then(|o| o.native.clone())
            .ok_or("This surface has no native fields.")?;
        native.set_slot(window, slot, rect);
        Ok(())
    }

    /// The native fields of the open surface `surface`, for the test hooks.
    #[cfg(feature = "test-hooks")]
    pub fn native_of(&self, surface: Surface) -> Option<Rc<native::NativeSurface>> {
        self.open
            .borrow()
            .iter()
            .find(|o| o.surface == surface)
            .and_then(|o| o.native.clone())
    }

    /// The web view in `window` now (a page made again after a web process
    /// death is a new view in the same window).
    pub(crate) fn view_in(&self, window: &gtk4::Window) -> Option<WebView> {
        self.open
            .borrow()
            .iter()
            .find(|o| &o.window == window)
            .and_then(|o| o.view.clone())
    }

    /// The main screen's menu bar window (the one whose PAP tree is
    /// published).
    pub(crate) fn main_menubar_window(&self) -> Option<gtk4::Window> {
        self.main_menubar().map(|(w, _)| w)
    }

    /// The window of the open surface `surface`, for the test hooks.
    #[cfg(feature = "test-hooks")]
    pub fn window_of(&self, surface: Surface) -> Option<gtk4::Window> {
        self.open
            .borrow()
            .iter()
            .find(|o| o.surface == surface)
            .map(|o| o.window.clone())
    }

    /// Whether `window` is the one of `surface` whose PAP tree is published:
    /// a menu bar is on every screen, and only the main screen's publishes
    /// (one `shell.menubar`). The dock, the home and the app grid have one
    /// window each.
    pub(crate) fn publishes_tree(&self, surface: Surface, window: &gtk4::Window) -> bool {
        match surface {
            Surface::MenuBar => self.main_menubar().is_some_and(|(main, _)| &main == window),
            _ => self
                .open
                .borrow()
                .iter()
                .any(|o| o.surface == surface && &o.window == window),
        }
    }

    /// The web view of the open surface `surface`, for the test hooks.
    #[cfg(feature = "test-hooks")]
    #[allow(dead_code)]
    pub fn view_of(&self, surface: Surface) -> Option<WebView> {
        self.open
            .borrow()
            .iter()
            .find(|o| o.surface == surface)
            .and_then(|o| o.view.clone())
    }

    /// Everything computer control must never touch, now (layout points),
    /// and whether the keyboard is in a window that holds some. Positions
    /// are read from the windows first, so a surface that moved since its
    /// last report (a dock that grew) is where it is, not where it was.
    pub fn protected_snapshot(&self) -> Snapshot {
        let now = std::time::Instant::now();
        for o in self.open.borrow().iter() {
            let name = protect::surface_name(o.surface);
            if protected_core::web_what(&name).is_none() || !o.window.is_mapped() {
                continue;
            }
            let origin = protect::origin_of(&o.window);
            let input = protect::input_region(&o.window);
            protect::with(|r| {
                r.set_origin(&name, origin);
                r.mark_surface_mapped(&name, &input, now);
            });
        }
        secret_prompt::refresh_protected();
        crate::native::prompt::refresh_protected();
        self.cc_refresh_protected();
        protect::with(|r| r.snapshot(now))
    }

    /// What is open, for the test hooks.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub fn surfaces(&self) -> Vec<SurfaceInfo> {
        let wallpapers = self.wallpapers.borrow();
        let wallpapers = wallpapers.iter().map(|w| SurfaceInfo {
            kind: "wallpaper".to_owned(),
            output: w.output(),
            visible: w.window().is_mapped(),
            has_view: false,
        });
        let prompt = secret_prompt::current()
            .or_else(crate::native::prompt::current)
            .map(|w| SurfaceInfo {
                kind: "secret_prompt".to_owned(),
                output: layer::layer_monitor(&w)
                    .and_then(|m| m.connector())
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
                visible: w.is_mapped(),
                has_view: false,
            });
        let icons = self.icons.borrow().clone();
        let confirm = icons.as_ref().and_then(DesktopIcons::confirm_window);
        let icons = icons.map(|i| SurfaceInfo {
            kind: "desktop_icons".to_owned(),
            output: i.output(),
            visible: true,
            has_view: false,
        });
        let confirm = confirm.map(|w| SurfaceInfo {
            kind: "bin_confirm".to_owned(),
            output: layer::layer_monitor(&w)
                .and_then(|m| m.connector())
                .map(|c| c.to_string())
                .unwrap_or_default(),
            visible: w.is_mapped(),
            has_view: false,
        });
        let toast = self.toast_window.borrow().clone();
        let (power_dialog, restart_toast) = self.power_windows();
        self.open
            .borrow()
            .iter()
            .map(|o| SurfaceInfo {
                // The toasts and the shut-down dialog are dialog surfaces;
                // told apart for the tests.
                kind: if toast.as_ref() == Some(&o.window) {
                    "toast".to_owned()
                } else if power_dialog.as_ref() == Some(&o.window) {
                    "power_dialog".to_owned()
                } else if restart_toast.as_ref() == Some(&o.window) {
                    "restart_toast".to_owned()
                } else {
                    serde_json::to_value(o.surface)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                },
                output: layer::layer_monitor(&o.window)
                    .and_then(|m| m.connector())
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
                visible: o.window.is_mapped(),
                has_view: o.view.is_some(),
            })
            .chain(wallpapers)
            .chain(icons)
            .chain(confirm)
            .chain(prompt)
            .chain(self.first_run_cover_infos())
            .collect()
    }
}

/// The bridge handler for one surface's view. `window` is the surface's
/// window (weak: the handler must not keep it, or the host, alive).
pub fn handler(
    host: Weak<Host>,
    surface: Surface,
    window: Option<glib::WeakRef<gtk4::Window>>,
) -> Handler {
    Rc::new(move |envelope| {
        let window = window.as_ref().and_then(glib::WeakRef::upgrade);
        let host = host.upgrade();
        async move { handle(host, surface, envelope.body, window).await }.boxed_local()
    })
}

/// A dock shows when the dock is asked for and the conversation home, which
/// takes its place, is not (the shipped session has the home).
fn dock_shown(docks_on: bool, homes_on: bool) -> bool {
    docks_on && !homes_on
}

/// Closes `w` at once, as `close` does. GTK's `close` does nothing to a window it hasn't shown yet,
/// such as one whose page is still loading: that page would show it once loaded, and nothing would
/// close it then (a card that went at once came back so, and stayed). Such a window is told it
/// closes all the same, so its close-request handlers forget it, and destroyed.
fn close_now(w: &gtk4::Window) {
    if w.is_realized() {
        w.close();
    } else if !w.emit_by_name::<bool>("close-request", &[]) {
        w.destroy();
    }
}

/// A protected kind of surface (cards, banners) is followed from the moment
/// it maps: the 250 ms to report starts, the keyboard is tracked, and its
/// rectangles go when it unmaps.
fn protect_window(surface: Surface, window: &gtk4::Window) {
    let name = protect::surface_name(surface);
    if protected_core::web_what(&name).is_none() {
        return;
    }
    let n = name.clone();
    window.connect_map(move |w| {
        let input = protect::input_region(w);
        protect::with(|r| r.mark_surface_mapped(&n, &input, std::time::Instant::now()));
    });
    let n = name.clone();
    window.connect_is_active_notify(move |w| {
        protect::with(|r| r.set_keyboard_focus(&n, w.is_active()));
    });
    window.connect_unmap(move |_| protect::with(|r| r.remove(&name)));
}

/// A page said where its protected elements are (surface pixels): the
/// registry adds the surface's place on the screen. Surfaces of kinds that
/// aren't protected are ignored.
fn set_protected_rects(surface: Surface, window: &gtk4::Window, rects: &[pikko_bridge::Rect]) {
    let name = protect::surface_name(surface);
    let Some(what) = protected_core::web_what(&name) else {
        return;
    };
    let rects: Vec<ProtectedRect> = rects
        .iter()
        .map(|r| {
            ProtectedRect::new(
                f64::from(r.x),
                f64::from(r.y),
                f64::from(r.width),
                f64::from(r.height),
            )
        })
        .collect();
    let origin = protect::origin_of(window);
    let input = protect::input_region(window);
    let now = std::time::Instant::now();
    protect::with(|reg| {
        if window.is_mapped() {
            reg.mark_surface_mapped(&name, &input, now);
        }
        reg.set_web(&name, origin, &rects, what, now);
    });
}

const NOT_OPEN: &str = "This surface isn't open.";
/// Ask Plutos with neither the dock nor the home open (yet).
const NO_ASK_BOX: &str = "The ask box isn't open yet.";
/// The teach layer's page asked for a clickable area.
const TEACH_TAKES_NO_CLICKS: &str = "The teach layer takes no clicks.";
/// An app's menu is chosen from in the menu bar only.
const NOT_FROM_MENU_BAR: &str = "That choice is in the menu bar.";
/// "Stop reading" for an app the looking dot doesn't list (any more).
const NOT_READ_NOW: &str = "Plutos isn't reading that app now.";
/// The screens' calls in a shell that doesn't arrange them (test builds).
const NOT_ARRANGING: &str = "Plutos isn't arranging the screens here.";
/// A Displays call from anything but the first-plug card that is open, or
/// about another monitor than the card's.
const NO_CARD: &str = "That card is closed.";
const OTHER_CARD: &str = "That card is about another screen.";
/// "Present" with no other screen to present on.
const NO_OTHER_SCREEN: &str = "Plug in another screen to present on it.";
/// How long a panel whose screen went waits, at most, for the screens to
/// settle before it opens again on the main display.
const PANEL_RETURN: std::time::Duration = std::time::Duration::from_millis(1500);
/// A search that a newer one overtook (its results are never shown).
const SUPERSEDED: &str = "A newer search took its place.";
/// How many recent files are read for a search, and how many apps a file
/// may be opened with.
const RECENT_READ: usize = 50;
const MAX_OPEN_WITH: usize = 6;

/// `s` cut to at most `max` bytes, at a character boundary.
fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// `$XDG_STATE_HOME/pikko/launch-counts.json` (`~/.local/state` by default).
fn launch_counts() -> std::path::PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| glib::home_dir().join(".local/state"))
        .join(launcher::COUNTS_FILE)
}

/// One more launch of `desktop_id` from Pikko (the command bar ranks apps
/// by it).
fn count_launch(desktop_id: &str) {
    if let Err(e) = launcher::record_use(&launch_counts(), desktop_id) {
        eprintln!("pikko-shell: launch not counted: {e}");
    }
}

/// `text` to the clipboard (the shell's own surfaces hold the keyboard
/// when this is asked, so the compositor takes it).
fn copy_text(text: &str) {
    if let Some(display) = gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}
/// An approve or decline from anywhere but the dock.
const NOT_ON_DOCK: &str = "Approvals are answered on the dock.";
/// Undo from a surface that shows no change, or Start it from anywhere but
/// the dock.
const NOT_FROM_HERE: &str = "That isn't done from here.";
/// Cards kept for a dock page that isn't ready yet (approvals are kept
/// apart, all of them).
const MAX_DOCK_BACKLOG: usize = 8;
/// How often the phone link is asked who is connected (the phone dot).
const PHONE_POLL_SECONDS: u32 = 3;
/// How often PipeWire is read for the privacy dots.
const PRIVACY_POLL_SECONDS: u32 = 2;

/// One reading of PipeWire, already taken (the tool runs asynchronously; the
/// watch's rules are synchronous and tested with a fake source).
struct Reading(Option<String>);

impl PrivacySource for Reading {
    fn read(&mut self) -> Option<String> {
        self.0.take()
    }
}
/// First-run's page closing itself.
const NO_CLOSE: &str = "First-run closes when its steps are done.";
/// For things a later part of Pikko adds.
/// The Settings and App store apps the Pikko menu opens.
const SETTINGS_APP: &str = "org.pikkoos.Settings.desktop";
const APP_STORE_APP: &str = "org.pikkoos.AppStore.desktop";
const FORCE_QUIT_FAILED: &str = "Plutos couldn't force quit that app. Try again.";
const NOT_YET: &str = "That isn't in this preview of Plutos yet.";
/// A setting GSettings refused to write.
const NOT_SAVED: &str = "That couldn't be saved. Try again.";
/// A Wi-Fi token that isn't in the surface's latest list.
const STALE_WIFI_LIST: &str = "That list of networks is out of date. Look again.";
/// "Where the AI may run" is the control centre's.
const NOT_IN_CONTROL_CENTRE: &str = "That choice is in the control centre.";
const NOT_SWITCHED_AI: &str = "Plutos couldn't change where the AI may run. Try again.";
const NO_TIERS: &str = "Plutos couldn't read what the AI does without asking.";
/// An action on a notification that closed, or that it doesn't have.
const NOTIFICATION_GONE: &str = "That notification is gone.";
/// `surface_menu` from a surface whose menus the host doesn't follow.
const NO_MENU: &str = "Only the command bar tells the shell about its menus.";
/// The compositor gives the shell no data control (or the worker ended).
const NO_CLIPBOARD: &str = "Plutos can't see the clipboard right now.";

/// Why `surface` may not send `call`, one of the buttons on an agentd card:
/// Approve and Not now are the dock's alone (approvals are answered on the
/// dock only); Undo is the dock card's and the command bar's AI chat's
/// (each shows the change it puts back; the Bin window's Put back is
/// answered before this); Start it is the dock's alone. The bridge lets
/// the control centre and the command bar into the whole agent namespace
/// for their own calls, so the host narrows these.
fn agent_card_refusal(surface: Surface, call: &Call) -> Option<&'static str> {
    match call {
        Call::AgentApprove { .. } | Call::AgentDecline { .. } => {
            (!matches!(surface, Surface::Dock | Surface::Home)).then_some(NOT_ON_DOCK)
        }
        // A kept yes (an app's first-use question): the dock's card, or the
        // home's in the dock's place.
        Call::AgentApproveAlways { .. } => {
            (!matches!(surface, Surface::Dock | Surface::Home)).then_some(NOT_ON_DOCK)
        }
        Call::AgentUndo { .. } => (!matches!(
            surface,
            Surface::Dock | Surface::Home | Surface::CommandBar | Surface::Overview
        ))
        .then_some(NOT_FROM_HERE),
        Call::AgentStartAssistant => {
            (!matches!(surface, Surface::Dock | Surface::Home)).then_some(NOT_FROM_HERE)
        }
        _ => None,
    }
}

async fn handle(
    host: Option<Rc<Host>>,
    surface: Surface,
    call: Call,
    window: Option<gtk4::Window>,
) -> Result<Value, String> {
    match call {
        Call::SurfaceReady => {
            // The accessibility settings first, so the page draws with them.
            if let (Some(host), Some(w)) = (&host, &window) {
                host.emit_to_window(w, &host.a11y.get().event());
            }
            match (&host, &window, surface) {
                (Some(host), Some(w), Surface::MenuBar) => {
                    host.menubar_ready(w);
                    host.home_menubar_count(w);
                }
                (Some(host), Some(w), Surface::Dock) => host.dock_ready(w),
                (Some(host), Some(w), Surface::Home) => host.home_ready(w),
                (
                    Some(host),
                    Some(_),
                    Surface::ControlCentre
                    | Surface::NotificationHistory
                    | Surface::CommandBar
                    | Surface::WallpaperPicker
                    | Surface::Overview
                    | Surface::AppsGrid
                    | Surface::ScreenshotBar,
                ) => {
                    host.panel_opened(surface);
                }
                (Some(host), Some(_), Surface::Banners) => {
                    host.emit_to(Surface::Banners, &host.notifications.banners());
                }
                (Some(host), Some(_), Surface::Osd) => host.osd_page_ready(),
                (Some(host), Some(_), Surface::ComputerControlBar) => host.cc_bar_ready(),
                (Some(host), Some(w), Surface::Teach) => host.teach_ready(w),
                (Some(host), Some(w), Surface::Dialog) => host.dialog_ready(w),
                (Some(host), Some(w), Surface::FirstRun) => host.first_run_ready(w),
                (Some(host), Some(w), Surface::Ringing) => host.ring_ready(w),
                _ => {}
            }
            Ok(json!(true))
        }
        // Clicks pass through the teach layer everywhere, whatever its page
        // asks.
        Call::SurfaceSetInputRects { .. } if surface == Surface::Teach => {
            Err(TEACH_TAKES_NO_CLICKS.to_owned())
        }
        Call::SurfaceSetInputRects { rects } => {
            let w = window.ok_or(NOT_OPEN)?;
            layer::set_input_rects(&w, &rects);
            // Now it is known where the card is: banners there already go below it.
            if surface == Surface::Ringing
                && let Some(host) = &host
            {
                host.ring_move_banners();
            }
            Ok(json!(true))
        }
        Call::SurfaceSetProtectedRects { rects } => {
            let w = window.ok_or(NOT_OPEN)?;
            set_protected_rects(surface, &w, &rects);
            // A mark never draws over a card or a banner that just came.
            if let Some(host) = &host {
                host.teach_refresh();
            }
            Ok(json!(true))
        }
        Call::SurfaceRequestHeight { px } => {
            let w = window.ok_or(NOT_OPEN)?;
            let height = i32::try_from(px.clamp(1, max_height(&w))).unwrap_or(4096);
            w.set_default_size(w.default_width(), height);
            Ok(json!(true))
        }
        // First-run closes when its steps are over, not when its page says.
        Call::SurfaceClose if surface == Surface::FirstRun => Err(NO_CLOSE.to_owned()),
        Call::SurfaceClose => {
            let w = window.ok_or(NOT_OPEN)?;
            // A panel's page closing it is the user closing it.
            match &host {
                Some(host) if panel::is_panel(surface) => host.hide_panel(&w),
                // A dialog or toast plays its exit first.
                Some(host) => host.close_with_exit(&w),
                None => w.close(),
            }
            Ok(json!(true))
        }
        // Only the command bar has a menu the host follows.
        Call::SurfaceMenu { .. } if surface != Surface::CommandBar => Err(NO_MENU.to_owned()),
        Call::SurfaceMenu { open } => {
            if let Some(host) = &host {
                host.set_cmdbar_menu(open);
            }
            Ok(json!(true))
        }
        // PAP, see-only (Task 15): the dock's, the menu bar's, the app
        // grid's and the home's trees for the agent to read. Every other
        // surface is refused (the bridge refuses them first).
        Call::PapOpen => {
            let (host, w) = (host.ok_or(NOT_OPEN)?, window.ok_or(NOT_OPEN)?);
            crate::pap::open(&host, surface, &w).map(|on| json!({ "on": on }))
        }
        Call::PapFrame { frame } => {
            let (host, w) = (host.ok_or(NOT_OPEN)?, window.ok_or(NOT_OPEN)?);
            crate::pap::frame(&host, surface, &w, &frame).map(|()| Value::Null)
        }
        Call::SurfaceSetNativeSlot { slot, rect } => {
            let w = window.ok_or(NOT_OPEN)?;
            let host = host.ok_or(NOT_OPEN)?;
            // First-run's page may draw only the key field, only on its screen.
            if surface == Surface::FirstRun {
                host.first_run_slot_check(slot)?;
            }
            host.set_native_slot(&w, slot, rect)?;
            if surface == Surface::FirstRun {
                host.first_run_hook_submit();
            }
            Ok(json!(true))
        }
        Call::SurfaceReleaseKeyboard => {
            let w = window.ok_or(NOT_OPEN)?;
            release_keyboard(&w);
            match (&host, surface) {
                (Some(host), Surface::Dock) => host.dock_engaged.set(false),
                (Some(host), Surface::Home) => host.release_home_keyboard(),
                (Some(host), Surface::MenuBar) => host.menubar_released(&w),
                _ => {}
            }
            Ok(json!(true))
        }
        // The overview: Put back for a change its timeline listed (the
        // list is its history); nothing else of the assistant's.
        Call::AgentUndo { change_id } if surface == Surface::Overview => {
            let host = host.ok_or(NOT_OPEN)?;
            host.overview_undo(change_id).await
        }
        Call::AgentHistory if surface == Surface::Overview => {
            let host = host.ok_or(NOT_OPEN)?;
            host.overview_refresh().await
        }
        Call::AgentAsk { .. }
        | Call::AgentApprove { .. }
        | Call::AgentApproveAlways { .. }
        | Call::AgentDecline { .. }
        | Call::AgentStartAssistant
        | Call::AgentSetDeviceOnly { .. }
        | Call::AgentTiers
            if surface == Surface::Overview =>
        {
            Err(Host::overview_agent_refused())
        }
        // The command bar's AI chat: the answer is the reply.
        Call::AgentAsk { text } if surface == Surface::CommandBar => {
            let host = host.ok_or(NOT_OPEN)?;
            host.cmdbar_ask(text).await
        }
        Call::AgentAsk { text } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.dock_ask(text).await;
            Ok(json!(true))
        }
        // The conversation home's own calls (only its page may make them:
        // the bridge's table lets no other surface into the namespace).
        c @ (Call::HomeThreadLoad
        | Call::HomeThreadSave { .. }
        | Call::HomeThreadClear
        | Call::HomeAsk { .. }
        | Call::HomeOpenFile { .. }
        | Call::HomeClockAct { .. }
        | Call::HomeJobs
        | Call::HomeJobCreate { .. }
        | Call::HomeJobAct { .. }
        | Call::HomeOfferAnswer { .. }
        | Call::ReviewOpen { .. }
        | Call::ReviewUndo { .. }
        | Call::ReviewAccept { .. }
        | Call::HomeSidePanel { .. }) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.home_call(c).await
        }
        // Approval cards are the dock's: only the dock answers them; Undo
        // and Start it come only from where a card shows those buttons.
        ref c @ (Call::AgentApprove { .. }
        | Call::AgentApproveAlways { .. }
        | Call::AgentDecline { .. }
        | Call::AgentUndo { .. }
        | Call::AgentStartAssistant)
            if agent_card_refusal(surface, c).is_some() =>
        {
            Err(agent_card_refusal(surface, c)
                .unwrap_or(NOT_FROM_HERE)
                .to_owned())
        }
        Call::AgentApprove { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            let card = host.dock_approve(id).await?;
            serde_json::to_value(card).map_err(|e| e.to_string())
        }
        Call::AgentApproveAlways { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            let card = host.dock_approve_always(id).await?;
            serde_json::to_value(card).map_err(|e| e.to_string())
        }
        Call::AgentDecline { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.dock_decline(id).await.map(|()| json!(true))
        }
        Call::AgentUndo { change_id } => {
            let host = host.ok_or(NOT_OPEN)?;
            let card = host.dock_undo(change_id).await?;
            serde_json::to_value(card).map_err(|e| e.to_string())
        }
        Call::AgentStartAssistant => systemd::start_agentd()
            .await
            .map(|()| json!(true))
            .map_err(str::to_owned),
        Call::AgentSetDeviceOnly { .. } if surface != Surface::ControlCentre => {
            Err(NOT_IN_CONTROL_CENTRE.to_owned())
        }
        Call::AgentSetDeviceOnly { on } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.set_device_only(on).await
        }
        Call::AgentTiers => {
            let host = host.ok_or(NOT_OPEN)?;
            host.agent_tiers().await
        }
        // Nothing of the shell's shows agentd's history (Files' Bin has it).
        Call::AgentHistory => Err(NOT_YET.to_owned()),
        c @ (Call::SpacesList
        | Call::SpacesGo { .. }
        | Call::SpacesMove { .. }
        | Call::SpacesRename { .. }
        | Call::SpacesSort
        | Call::SpacesUndoSort
        | Call::TimelineList
        | Call::TimelineRestore { .. }) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.overview_call(surface, c).await
        }
        Call::AppsList => Ok(Value::Array(
            apps::list()
                .into_iter()
                .map(|(desktop_id, name)| json!({"desktop_id": desktop_id, "name": name}))
                .collect(),
        )),
        c @ (Call::AppsGridList | Call::AppsPin { .. } | Call::AppsRemove { .. }) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.appsgrid_call(surface, c)
        }
        c @ (Call::CaptureStart { .. } | Call::CaptureRect { .. } | Call::CaptureStopRecording) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.shotbar_call(surface, c)
        }
        Call::AppsLaunch { desktop_id } => apps::launch(&desktop_id)
            .await
            .map(|()| {
                count_launch(&desktop_id);
                // Opened from the Apps grid: the grid gets out of the way.
                if surface == Surface::AppsGrid
                    && let Some(host) = &host
                {
                    host.close_appsgrid();
                }
                // Chosen on the home held over the windows: an app already
                // open comes in front, and the home goes back.
                if surface == Surface::Home
                    && let Some(host) = &host
                {
                    host.home_launched(&desktop_id);
                }
                json!(true)
            })
            .map_err(|e| {
                if let apps::LaunchError::Failed(why) = &e {
                    eprintln!("pikko-shell: {desktop_id} didn't start: {why}");
                }
                e.words().to_owned()
            }),
        Call::WindowsAct { id, action } => {
            let host = host.ok_or(NOT_OPEN)?;
            // A window pressed in the overview: from its own space.
            if surface == Surface::Overview && action == WindowAction::Activate {
                return host.overview_bring(id);
            }
            host.window_act(id, action)?;
            // Switching from the command bar: the bar gets out of the way.
            if surface == Surface::CommandBar && action == WindowAction::Activate {
                host.close_command_bar();
            }
            Ok(json!(true))
        }
        Call::WindowsList => {
            let host = host.ok_or(NOT_OPEN)?;
            host.cmdbar_shows(surface, SearchMode::Windows, "");
            Ok(json!({ "windows": host.window_list(""), "place": host.can_place.get() }))
        }
        // The Pikko menu's Settings… and App store: the apps themselves,
        // started as the dock starts them.
        Call::ShellOpen {
            target: target @ (ShellTarget::Settings | ShellTarget::AppStore),
        } => {
            let id = match target {
                ShellTarget::Settings => SETTINGS_APP,
                _ => APP_STORE_APP,
            };
            apps::launch(id)
                .await
                .map(|()| {
                    count_launch(id);
                    json!(true)
                })
                .map_err(|e| {
                    if let apps::LaunchError::Failed(why) = &e {
                        eprintln!("pikko-shell: {id} didn't start: {why}");
                    }
                    e.words().to_owned()
                })
        }
        Call::ShellOpen { target } => shell_open(host.as_ref(), target, window.as_ref()),
        // Only the menu bar chooses from an app's menu (the Shell calls
        // are open to other surfaces too).
        Call::ShellAppMenuActivate { .. } if surface != Surface::MenuBar => {
            Err(NOT_FROM_MENU_BAR.to_owned())
        }
        Call::ShellAppMenuActivate { item } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.app_menu_activate(item)
        }
        // Agent mode's "Stop all jobs" is the menu bar's too.
        Call::ShellStopJobs if surface != Surface::MenuBar => Err(NOT_FROM_MENU_BAR.to_owned()),
        Call::ShellStopJobs => {
            let host = host.ok_or(NOT_OPEN)?;
            host.stop_all_jobs().await
        }
        // The looking dot's "Stop reading <App>" is the menu bar's too.
        Call::ShellStopReading { .. } if surface != Surface::MenuBar => {
            Err(NOT_FROM_MENU_BAR.to_owned())
        }
        Call::ShellStopReading { app_id } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.stop_reading(&app_id)
        }
        // The background items (now playing, tray icons) are the menu bar's.
        Call::BackgroundMedia { .. }
        | Call::BackgroundTrayActivate { .. }
        | Call::BackgroundTrayMenu { .. }
        | Call::BackgroundTrayChoose { .. }
            if surface != Surface::MenuBar =>
        {
            Err(NOT_FROM_MENU_BAR.to_owned())
        }
        call @ (Call::BackgroundMedia { .. }
        | Call::BackgroundTrayActivate { .. }
        | Call::BackgroundTrayMenu { .. }
        | Call::BackgroundTrayChoose { .. }) => crate::services::background::handle(call).await,
        // Only the menu bar and the command bar ask (the dialog surface
        // answers; it never starts anything).
        Call::PowerRequest { .. } if !matches!(surface, Surface::MenuBar | Surface::CommandBar) => {
            Err(power::NOT_FROM_HERE.to_owned())
        }
        Call::PowerRequest { action } => match action {
            // Every Log out, Restart and Shut down goes through the one
            // flow: apps asked to close, then the apps still open listed.
            PowerAction::LogOut | PowerAction::Restart | PowerAction::ShutDown => {
                let host = host.ok_or(NOT_OPEN)?;
                host.power_request(action)
            }
            // The menu bar's Lock: the same lock as Super+L.
            PowerAction::Lock => {
                lock::lock_now();
                Ok(json!(true))
            }
            // The menu bar's Sleep: what the command bar's Sleep does.
            // logind's Suspend, so the lock before sleep (sleepgate's delay
            // inhibitor) and every other sleep rule apply as for any sleep.
            PowerAction::Sleep => logind::suspend()
                .await
                .map(|()| json!(true))
                .map_err(str::to_owned),
            // Switch user: only from the menu bar's own item, only when the
            // item would show (two or more people).
            PowerAction::SwitchUser => {
                if surface != Surface::MenuBar {
                    return Err(power::NOT_FROM_HERE.to_owned());
                }
                if switchuser::menu_item().await.is_none() {
                    return Err(NOT_YET.to_owned());
                }
                if switchuser::fast() {
                    // Lock, wait for the cover, then the second greetd. No
                    // app is asked to close.
                    switchuser::switch()
                        .await
                        .map(|()| json!(true))
                        .map_err(|e| {
                            eprintln!("pikko-shell: {e}");
                            e.words().to_owned()
                        })
                } else {
                    // Log out to switch: the Log out flow, with its warning.
                    let host = host.ok_or(NOT_OPEN)?;
                    host.power_request(PowerAction::LogOut)
                }
            }
        },
        // Log out {name}…: the person's name, for the label only.
        Call::PowerUserName => {
            if surface != Surface::MenuBar {
                return Err(power::NOT_FROM_HERE.to_owned());
            }
            let name = plain_text(&glib::real_name().to_string_lossy(), 32);
            // glib answers "Unknown" when the account has no name.
            let name = (!name.is_empty() && name != "Unknown").then_some(name);
            Ok(json!({ "name": name }))
        }
        // Force quit an app…: only the menu bar's dialog.
        Call::PowerForceQuitList => {
            if surface != Surface::MenuBar {
                return Err(power::NOT_FROM_HERE.to_owned());
            }
            let units = systemd::app_units().await.map_err(|e| {
                eprintln!("pikko-shell: {e}");
                FORCE_QUIT_FAILED.to_owned()
            })?;
            let list = pikko_shell_core::forcequit::running(&units, apps::name_of);
            Ok(json!({
                "apps": list
                    .iter()
                    .map(|a| json!({ "id": a.id, "name": a.name }))
                    .collect::<Vec<_>>()
            }))
        }
        Call::PowerForceQuit { id } => {
            if surface != Surface::MenuBar {
                return Err(power::NOT_FROM_HERE.to_owned());
            }
            // The units are looked up again now: the app may be gone, or a
            // new one may have the id; only its own units are ever killed.
            let units = systemd::app_units().await.map_err(|e| {
                eprintln!("pikko-shell: {e}");
                FORCE_QUIT_FAILED.to_owned()
            })?;
            let targets =
                pikko_shell_core::forcequit::units_of(&units, &id).map_err(str::to_owned)?;
            let mut failed = false;
            for unit in &targets {
                if let Err(e) = systemd::kill_app_unit(unit).await {
                    eprintln!("pikko-shell: {e}");
                    failed = true;
                }
            }
            if failed {
                Err(FORCE_QUIT_FAILED.to_owned())
            } else {
                Ok(json!(true))
            }
        }
        Call::PowerSwitchItem => {
            if surface != Surface::MenuBar {
                return Err(power::NOT_FROM_HERE.to_owned());
            }
            Ok(match switchuser::menu_item().await {
                Some(i) => json!({ "label": i.label, "closes_apps": i.closes_apps }),
                None => Value::Null,
            })
        }
        // The lock screen's own call: pikko-lock answers it, not the shell.
        Call::LockFocusPassword | Call::LockAsk { .. } => Err(NOT_YET.to_owned()),
        // The greeter's own calls: pikko-greeter answers them, not the shell.
        Call::GreeterSelect { .. }
        | Call::GreeterBack
        | Call::GreeterPower { .. }
        | Call::GreeterAccess { .. }
        | Call::GreeterForgot { .. }
        | Call::GreeterFocusPassword => Err(NOT_YET.to_owned()),
        // First-run's calls (and the dock's one: the tour is over).
        c @ (Call::FirstRunNext
        | Call::FirstRunBack
        | Call::FirstRunSkip
        | Call::FirstRunSetPlaces { .. }
        | Call::FirstRunSetCap { .. }
        | Call::FirstRunSaveKey
        | Call::FirstRunLocation { .. }
        | Call::FirstRunImportFind { .. }
        | Call::FirstRunImportStart { .. }
        | Call::FirstRunTourDone) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.first_run_call(surface, c).await
        }
        // The shut-down dialog's and the restart toast's answers, each
        // taken only from its own window.
        c @ (Call::PowerConfirm
        | Call::PowerCancel
        | Call::PowerUpdateAnd { .. }
        | Call::PowerRestartToast { .. }) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.power_call(c, window.as_ref())
        }
        // What rings: the answers on its card.
        c @ (Call::RingerAnswer { .. } | Call::RingerDismiss { .. }) => {
            let host = host.ok_or(NOT_OPEN)?;
            host.ring_call(c, window.as_ref()).await
        }
        Call::NetWifiList => {
            let host = host.ok_or(NOT_OPEN)?;
            host.wifi_list(surface).await
        }
        Call::NetWifiSetEnabled { on } => nm::set_enabled(on)
            .await
            .map(|()| json!(true))
            .map_err(str::to_owned),
        Call::NetWifiConnect { ap_token } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.wifi_connect(surface, &ap_token).await
        }
        // The control centre's switches and sliders: the user acting
        // directly. None of these goes to agentd.
        Call::BtSetPowered { on } => {
            let host = host.ok_or(NOT_OPEN)?;
            bluez::set_powered(on).await.map_err(str::to_owned)?;
            host.control.borrow_mut().bluetooth = Some(on);
            host.control_changed();
            Ok(json!(true))
        }
        Call::SoundSetVolume { percent } => {
            let host = host.ok_or(NOT_OPEN)?;
            sound::set_volume(percent).await.map_err(str::to_owned)?;
            host.control.borrow_mut().volume = Some(percent.min(100));
            Ok(json!(true))
        }
        Call::SoundSetOutput { node } => {
            let host = host.ok_or(NOT_OPEN)?;
            let listed = host.control.borrow().outputs.clone();
            sound::set_output(node, &listed)
                .await
                .map_err(str::to_owned)?;
            host.refresh_control(false);
            Ok(json!(true))
        }
        Call::DisplaySetBrightness { percent } => {
            let host = host.ok_or(NOT_OPEN)?;
            let shown = brightness::set(percent).await.map_err(str::to_owned)?;
            host.control.borrow_mut().brightness = Some(shown);
            Ok(json!(shown))
        }
        Call::DisplayNightLight { on } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.set_night_light(on);
            Ok(json!(true))
        }
        Call::FocusSet { on } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.set_focus(on);
            Ok(json!(true))
        }
        // Banners and the history panel: the user acting on a notification
        // by the id the host gave it.
        Call::NotifyDismiss { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.notifications.dismiss(id);
            Ok(json!(true))
        }
        Call::NotifyAction { id, action } => {
            let host = host.ok_or(NOT_OPEN)?;
            if host.notifications.invoke(id, &action) {
                Ok(json!(true))
            } else {
                Err(NOTIFICATION_GONE.to_owned())
            }
        }
        Call::NotifyClearAll => {
            let host = host.ok_or(NOT_OPEN)?;
            host.notifications.clear_all();
            Ok(json!(true))
        }
        // "Send a report" on a crash notice: the host builds the link from
        // the crash it kept; the page supplies only the notice's id.
        Call::CrashReport { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            if host.crash_report(id) {
                Ok(json!(true))
            } else {
                Err(NOTIFICATION_GONE.to_owned())
            }
        }
        // The command bar: what is typed stays in the shell (AI chat sends
        // its asks with agent_ask, never as a search).
        Call::SearchQuery { text, mode } => {
            let host = host.ok_or(NOT_OPEN)?;
            let text = clip(text.trim(), launcher::MAX_QUERY).to_owned();
            match mode {
                SearchMode::All => {
                    host.cmdbar_shows(surface, mode, &text);
                    host.search(surface, text).await
                }
                SearchMode::Clipboard => host.clip_list(surface, &text),
                SearchMode::Snippets => Ok(host.snippet_list(surface, &text)),
                SearchMode::Windows => {
                    host.cmdbar_shows(surface, mode, &text);
                    Ok(json!({ "windows": host.window_list(&text), "place": host.can_place.get() }))
                }
            }
        }
        Call::SearchOpen { token } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.search_open(surface, &token).await
        }
        Call::SearchAction { token, action } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.search_action(surface, &token, &action).await
        }
        // Clipboard mode: by the ids of the latest list; the contents
        // never come from (or go back to) the page but as plain text shown.
        Call::ClipList => {
            let host = host.ok_or(NOT_OPEN)?;
            host.clip_list(surface, "")
        }
        Call::ClipPin { id, on } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.clip_known(id)?;
            host.window_command(WlCommand::ClipPin(id, on));
            Ok(json!(true))
        }
        Call::ClipCopy { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.clip_known(id)?;
            host.window_command(WlCommand::ClipCopy(id));
            Ok(json!(true))
        }
        Call::SnippetList => {
            let host = host.ok_or(NOT_OPEN)?;
            Ok(host.snippet_list(surface, ""))
        }
        Call::SnippetSave { id, short, text } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.with_snippets(|s| s.save(id, &short, &text))
                .map(|id| json!(id))
                .map_err(|e| e.words().to_owned())
        }
        Call::SnippetDelete { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.with_snippets(|s| s.delete(id))
                .map(|()| json!(true))
                .map_err(|e| e.words().to_owned())
        }
        Call::SnippetCopy { id } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.snippet_copy(id)
        }
        Call::CcPause => cc_pressed(host, BarPress::Pause),
        Call::CcResume => cc_pressed(host, BarPress::Resume),
        Call::CcStop => cc_pressed(host, BarPress::Stop),
        // The first-plug card: from the card that is open, about its own
        // monitor (by the connector name it was given), checked against
        // the screens plugged in now.
        Call::DisplaysChoose { head, choice } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.card_call(&head, window.as_ref())?;
            host.displays_choose(&head, choice)
        }
        Call::DisplaysMakeMain { head } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.card_call(&head, window.as_ref())?;
            host.arrange(|s| s.make_main(&head))
        }
        Call::DisplaysSide { head, side } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.card_call(&head, window.as_ref())?;
            host.arrange(|s| s.set_side(&head, side))
        }
        // The menu bar's Present item, on the screen of the bar it is in.
        Call::PresentSet { on } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.present_set(on, window.as_ref())
        }
        // The menu bar's layout picker: a layout of the person's list.
        Call::KeyboardLayoutSet { index } => {
            crate::services::kblayout::pick(index as usize).await?;
            Ok(json!(true))
        }
        // The picker's choice: a bundled name, for a screen plugged in now
        // or for every screen.
        Call::WallpaperSet { name, output } => {
            let host = host.ok_or(NOT_OPEN)?;
            host.wallpaper_set(&name, output.as_deref())
        }
    }
}

/// A button on the computer-control bar.
fn cc_pressed(host: Option<Rc<Host>>, what: BarPress) -> Result<Value, String> {
    host.ok_or(NOT_OPEN)?.cc_press(what);
    Ok(json!(true))
}

/// The tallest a surface may grow: its screen, less the menu bar for a
/// surface along the bottom (the dock grows upwards to it, never over it).
fn max_height(w: &gtk4::Window) -> u32 {
    let Some(screen) = layer::layer_monitor(w).map(|m| m.geometry().height()) else {
        return 4096;
    };
    let spec = layer::layer_spec(w);
    let from_bottom = spec.is_some_and(|s| s.anchors.bottom && !s.anchors.top);
    let reserved = if from_bottom {
        MENU_BAR_HEIGHT as i32
    } else {
        0
    };
    u32::try_from(screen - reserved).unwrap_or(1).clamp(1, 4096)
}

/// Hides every text box inside `w` (not `w` itself) from assistive
/// technology.
fn hide_inner_text(w: &gtk4::Widget) {
    let mut child = w.first_child();
    while let Some(c) = child {
        if c.accessible_role() == gtk4::AccessibleRole::TextBox {
            c.update_state(&[gtk4::accessible::State::Hidden(true)]);
        }
        hide_inner_text(&c);
        child = c.next_sibling();
    }
}

/// GTK's font DPI now (`gtk-xft-dpi`; -1 while unset).
fn font_dpi() -> i32 {
    gtk4::Settings::default().map_or(-1, |s| s.gtk_xft_dpi())
}

/// GTK's font DPI for the text scale `scale` (native surfaces draw their
/// text with it).
fn set_font_dpi(scale: f64) {
    if let Some(gtk) = gtk4::Settings::default() {
        let dpi = xft_dpi(scale);
        if gtk.gtk_xft_dpi() != dpi {
            gtk.set_gtk_xft_dpi(dpi);
        }
    }
}

/// The surface goes back to its own keyboard mode (on demand for the
/// dock), so a click on a window takes the keyboard again.
fn release_keyboard(w: &gtk4::Window) {
    if let Some(spec) = layer::layer_spec(w) {
        w.set_keyboard_mode(spec.keyboard);
    }
}

/// The screens GTK knows now.
fn current_monitors() -> Vec<gdk::Monitor> {
    gdk::Display::default()
        .map(|d| {
            d.monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .collect()
        })
        .unwrap_or_default()
}

/// Starts wl-mirror with `argv` (from `Screens::mirror_commands`: the fixed
/// program and options, two connector names checked against the screens
/// plugged in now; no shell). It goes with the shell if the shell dies.
fn spawn_mirror(argv: &[String]) -> Result<gio::Subprocess, glib::Error> {
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    // SAFETY: runs in the child between fork and exec; prctl is
    // async-signal-safe and touches nothing of the parent's.
    launcher.set_child_setup(|| unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    });
    let args: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    launcher.spawn(&args)
}

/// Ends a wl-mirror: SIGTERM now, killed if it is still there a moment
/// later (nothing happens if it has exited by then).
fn stop_mirror(p: &gio::Subprocess) {
    p.send_signal(libc::SIGTERM);
    let p = p.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || p.force_exit());
}

fn shell_open(
    host: Option<&Rc<Host>>,
    target: ShellTarget,
    window: Option<&gtk4::Window>,
) -> Result<Value, String> {
    match target {
        ShellTarget::About => Ok(json!({
            "name": ABOUT_NAME,
            "version": env!("CARGO_PKG_VERSION"),
        })),
        // "Ask to change": the ask bar names the app in front in its
        // placeholder. The name stays in the shell; nothing goes to agentd.
        ShellTarget::AskBar => {
            let host = host.ok_or(NOT_OPEN)?;
            // A never-show app in front is not named.
            let placeholder = {
                let bar = host.menubar.borrow();
                ask_placeholder_for(bar.front_name(), bar.front_never_show())
            };
            if !host.focus_ask_bar(Some(placeholder)) {
                return Err(NO_ASK_BOX.to_owned());
            }
            Ok(json!(true))
        }
        // On the screen of the menu bar it was asked from.
        ShellTarget::ControlCentre => {
            let host = host.ok_or(NOT_OPEN)?;
            host.toggle_control_centre(window.and_then(layer::layer_monitor));
            Ok(json!(true))
        }
        // The clock: the history, on its menu bar's screen.
        ShellTarget::Notifications => {
            let host = host.ok_or(NOT_OPEN)?;
            host.toggle_notifications(window.and_then(layer::layer_monitor));
            Ok(json!(true))
        }
        // The dock's All apps: on the screen in use.
        ShellTarget::CommandBar => {
            let host = host.ok_or(NOT_OPEN)?;
            host.toggle_command_bar();
            Ok(json!(true))
        }
        // On the screen of the surface it was asked from.
        ShellTarget::WallpaperPicker => {
            let host = host.ok_or(NOT_OPEN)?;
            host.open_panel(
                Surface::WallpaperPicker,
                window.and_then(layer::layer_monitor),
            );
            Ok(json!(true))
        }
        ShellTarget::BinWindow => {
            let host = host.ok_or(NOT_OPEN)?;
            host.open_bin_window();
            Ok(json!(true))
        }
        // The dock's Overview button: on the screen in use.
        ShellTarget::Overview => {
            let host = host.ok_or(NOT_OPEN)?;
            host.toggle_overview();
            Ok(json!(true))
        }
        // The home's All apps: the whole grid, on the screen in use.
        ShellTarget::AppsGrid => {
            let host = host.ok_or(NOT_OPEN)?;
            host.toggle_apps_grid();
            Ok(json!(true))
        }
        // The menu bar's mark: the home's question waiting, in sight.
        ShellTarget::Question => {
            let host = host.ok_or(NOT_OPEN)?;
            host.open_waiting_question();
            Ok(json!(true))
        }
        // The dock's All apps: the side panel, on the screen in use.
        ShellTarget::AppsSide => {
            let host = host.ok_or(NOT_OPEN)?;
            host.toggle_apps_side();
            Ok(json!(true))
        }
        // Started as apps, in `handle`, which can wait for the launch.
        ShellTarget::Settings | ShellTarget::AppStore => Err(NOT_YET.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #425: Pin is offered only where a dock shows, and the conversation
    /// home (the shipped session) takes the dock's place.
    #[test]
    fn a_dock_shows_only_without_the_home() {
        // The shipped session: the home, no dock.
        assert!(!dock_shown(false, true));
        // Test hooks: both asked for, the home wins.
        assert!(!dock_shown(true, true));
        // PIKKO_TEST_NO_HOME=1: the dock.
        assert!(dock_shown(true, false));
        // PIKKO_TEST_NO_DOCK=1 PIKKO_TEST_NO_HOME=1: neither.
        assert!(!dock_shown(false, false));
    }

    /// Final review (core m1): the bridge lets the control centre and the
    /// command bar use the whole agent namespace, so the host keeps a
    /// card's buttons to the surfaces that show them.
    #[test]
    fn card_buttons_only_from_the_surfaces_that_show_them() {
        let change = uuid::Uuid::from_u128(7);
        let undo = Call::AgentUndo { change_id: change };
        let approve = Call::AgentApprove { id: change };
        let decline = Call::AgentDecline { id: change };
        let always = Call::AgentApproveAlways { id: change };
        let start = Call::AgentStartAssistant;
        // The conversation home shows the same cards, in the dock's place.
        for call in [&undo, &approve, &decline, &always, &start] {
            assert_eq!(agent_card_refusal(Surface::Dock, call), None, "{call:?}");
            assert_eq!(agent_card_refusal(Surface::Home, call), None, "{call:?}");
        }
        // Undo: the AI chat's own Done card has it too.
        assert_eq!(agent_card_refusal(Surface::CommandBar, &undo), None);
        assert_eq!(
            agent_card_refusal(Surface::ControlCentre, &undo),
            Some(NOT_FROM_HERE)
        );
        for s in [Surface::ControlCentre, Surface::CommandBar] {
            assert_eq!(agent_card_refusal(s, &start), Some(NOT_FROM_HERE), "{s:?}");
            assert_eq!(agent_card_refusal(s, &approve), Some(NOT_ON_DOCK), "{s:?}");
            assert_eq!(agent_card_refusal(s, &decline), Some(NOT_ON_DOCK), "{s:?}");
            assert_eq!(agent_card_refusal(s, &always), Some(NOT_ON_DOCK), "{s:?}");
        }
        // Not a card's button: not this rule's.
        assert_eq!(
            agent_card_refusal(Surface::ControlCentre, &Call::AgentTiers),
            None
        );
    }
}
