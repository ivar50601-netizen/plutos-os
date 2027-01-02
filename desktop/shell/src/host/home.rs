//! The conversation home's side of the host.
//!
//! The home page takes the dock's place for agentd's cards: it registers as
//! the page cards are sent to (`dock_page`), so asks, approvals (answered
//! once), undo and the backlog all run through the same [`DockAgent`]. What
//! is new here:
//!
//! - the saved thread (`home_thread_*`): a file the page never sees the path
//!   of; files in it are tokens ([`pikko_shell_core::home`]);
//! - asks that may answer with files (`home_ask`), each file a token;
//! - opening a file card's file in the default app, Files or a terminal;
//! - alarms and timers as rows (`home_clock`), and the two buttons on them;
//! - the standing jobs: agentd's list and events, forwarded to the page and
//!   counted for the menu bar's "N jobs running";
//! - the side panel layout while an app opened from a card is in front.
//!
//! The page asks nothing that names a path or a command: a token the host
//! issued, an id agentd gave, or plain text.

use std::path::PathBuf;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use pikko_bridge::{
    AgentCard, Call, Event, HomeAssistantMode, HomeClockAct, HomeJob, HomeJobAct, HomeJobEventKind,
    HomeJobSpec, HomeOfferAnswer, HomeOfferKind, HomeOpenWith, RingKind, Surface,
};
use pikko_ipc::{Request, Response};
use pikko_ringer::client as ringer;
use pikko_shell_core::agent::{AgentDown, AgentSignal};
use pikko_shell_core::dock::{MAX_CARD_MESSAGE, card_text};
use pikko_shell_core::home::{
    HomeScene, ThreadStore, clean_text, home_clock, home_file, home_job, home_review, jobs_running,
    open_apps,
};
use pikko_shell_core::home_pointer::sides_touched;
use pikko_shell_core::wallpaper::DEFAULT_WALLPAPER;
use serde_json::{Value, json};

use super::{Host, release_keyboard, view};
use crate::native::wallpaper::Wallpapers;
use crate::services::apps;
use crate::surfaces::home;
use crate::wl::WlCommand;

const NO_ASSISTANT: &str = "Plutos's assistant isn't running.";
const NO_JOBS: &str = "This version of the assistant doesn't keep jobs yet.";
const NO_REVIEW: &str = "This version of the assistant doesn't keep a list of changes.";
const NOT_A_FILE: &str = "That file isn't in the conversation any more.";
const COULDNT_OPEN: &str = "Plutos couldn't open that.";
const NOT_FROM_HOME: &str = "That is the conversation's.";

/// Where the thread lives: `$XDG_DATA_HOME/pikko/home`.
fn store() -> ThreadStore {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(glib::user_data_dir);
    ThreadStore::new(base.join("pikko").join("home"))
}

/// The person's first name for the greeting (the account's full name, its
/// first word); empty when there is none.
fn person_name() -> String {
    let full = glib::real_name().to_string_lossy().into_owned();
    let first = full.split_whitespace().next().unwrap_or("");
    if first.is_empty() || first == "Unknown" {
        return String::new();
    }
    clean_text(first)
}

/// The provider's name for "Your assistant: ...", made from the configured
/// model id (`<provider>/<model>`): the model's first word, else the
/// provider's. Nothing is named in the source; it is whatever is configured.
fn provider_name(model: &str) -> String {
    let (provider, name) = model.split_once('/').unwrap_or(("", model));
    let word = name
        .split(['-', '.', ':', '_'])
        .next()
        .filter(|w| !w.is_empty())
        .unwrap_or(provider);
    let mut chars = word.chars();
    match chars.next() {
        Some(c) => clean_text(&(c.to_uppercase().collect::<String>() + chars.as_str())),
        None => String::new(),
    }
}

/// A job card as agentd takes it: the same JSON.
fn ipc_spec(spec: &HomeJobSpec) -> Result<pikko_ipc::JobSpec, String> {
    serde_json::to_value(spec)
        .and_then(serde_json::from_value)
        .map_err(|e| e.to_string())
}

impl Host {
    /// The home page is ready: its assistant, jobs and layout, then what
    /// the dock page gets (each approval again, armed again; the cards that
    /// came while no page was ready).
    pub(super) fn home_ready(self: &Rc<Self>, window: &gtk4::Window) {
        let indicator = Event::Indicator {
            state: self.indicator.get().view(),
        };
        let layout = Event::HomeLayout {
            panel: self.home_panel.get(),
        };
        let install = Event::HomeInstall {
            available: crate::services::lockmgr::is_live(
                &std::fs::read_to_string("/proc/cmdline").unwrap_or_default(),
            ),
        };
        let jobs = Event::HomeJobs {
            jobs: self.home_jobs.borrow().clone(),
        };
        let (running, waiting) = jobs_running(&self.home_jobs.borrow());
        let count = self.jobs_count(running, waiting);
        let wallpaper = self.home_wallpaper();
        for ev in [&indicator, &layout, &wallpaper, &install, &jobs, &count] {
            self.emit_to_window(window, ev);
        }
        *self.dock_page.borrow_mut() = Some(window.clone());
        // The tour's chip belongs to the dock; the home is the tour's end.
        if self.first_run_tour_on() {
            self.first_run_tour_over();
        }
        let cards = self.dock_agent.borrow().replay();
        if !cards.is_empty() {
            self.release_desktop_keyboard();
        }
        let backlog = std::mem::take(&mut *self.dock_backlog.borrow_mut());
        for ev in cards.iter().chain(&backlog) {
            self.emit_to_window(window, ev);
        }
        self.home_refresh_assistant();
        self.home_refresh_jobs();
    }

    /// agentd's signals, for the home: its status (assistant, jobs), a job's
    /// events, an approval settled (a waiting job runs on).
    pub(super) fn home_signal(self: &Rc<Self>, s: &AgentSignal) {
        if !self.homes_on.get() {
            return;
        }
        match s {
            AgentSignal::Up(_) | AgentSignal::Event(Response::DeviceOnly { .. }) => {
                self.home_refresh_assistant();
                self.home_refresh_jobs();
            }
            AgentSignal::Down | AgentSignal::TooOld => {
                self.emit_home(&Event::HomeAssistant {
                    mode: HomeAssistantMode::Off,
                    name: String::new(),
                    provider: String::new(),
                    person: person_name(),
                    cloud_configured: false,
                    online: self.home_online(),
                });
                self.home_set_jobs(Vec::new());
            }
            AgentSignal::Event(Response::JobEvent {
                id,
                run,
                kind,
                text,
                lines,
                step,
                of,
                approval,
            }) => {
                let kind: HomeJobEventKind = serde_json::to_value(kind)
                    .and_then(serde_json::from_value)
                    .unwrap_or(HomeJobEventKind::Progress);
                self.emit_home(&Event::HomeJobEvent {
                    id: *id,
                    run: *run,
                    kind,
                    text: clean_text(text),
                    lines: lines.iter().map(|l| clean_text(l)).collect(),
                    step: *step,
                    of: *of,
                    approval: *approval,
                });
                self.home_refresh_jobs();
            }
            AgentSignal::Event(Response::Offer(o)) => {
                let kind = match o.kind {
                    pikko_ipc::OfferKind::Schedule => HomeOfferKind::Schedule,
                    pikko_ipc::OfferKind::App => HomeOfferKind::App,
                };
                self.emit_home(&Event::HomeOffer {
                    id: o.id,
                    job: o.job,
                    kind,
                    text: clean_text(&o.text),
                    make_label: clean_text(&o.make_label),
                });
            }
            AgentSignal::Event(Response::ApprovalSettled { .. }) => self.home_refresh_jobs(),
            AgentSignal::Event(_) => {}
        }
    }

    fn home_online(&self) -> bool {
        use pikko_bridge::NetworkKind;
        !matches!(
            self.menubar.borrow().network(),
            NetworkKind::Offline | NetworkKind::Limited
        )
    }

    /// The network changed: the home says whether it is online.
    pub(super) fn home_network_changed(self: &Rc<Self>) {
        if self.homes_on.get() {
            self.home_refresh_assistant();
        }
    }

    fn emit_home(&self, ev: &Event) {
        self.emit_to(Surface::Home, ev);
    }

    /// Asks agentd how the assistant runs and what it is called.
    pub(super) fn home_refresh_assistant(self: &Rc<Self>) {
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let status = host.agent_request(Request::Status).await;
            if let Ok(Response::Status(s)) = &status {
                // Whether agent mode is on decides the menu bar's jobs menu.
                let changed = host.overview.borrow_mut().set_features(s.features.clone());
                if changed {
                    let (running, waiting) = jobs_running(&host.home_jobs.borrow());
                    host.emit_to(Surface::MenuBar, &host.jobs_count(running, waiting));
                }
            }
            let (mode, cloud) = match status {
                Ok(Response::Status(s)) => (
                    if s.device_only || !s.cloud_configured {
                        HomeAssistantMode::Device
                    } else {
                        HomeAssistantMode::Cloud
                    },
                    s.cloud_configured,
                ),
                _ => (HomeAssistantMode::Off, false),
            };
            let (name, provider) = match host.agent_request(Request::GetPrefs).await {
                Ok(Response::Prefs(p)) => (
                    clean_text(&p.assistant_name),
                    if cloud {
                        provider_name(&p.cloud_model)
                    } else {
                        String::new()
                    },
                ),
                _ => (String::new(), String::new()),
            };
            host.emit_home(&Event::HomeAssistant {
                mode,
                name,
                provider,
                person: person_name(),
                cloud_configured: cloud,
                online: host.home_online(),
            });
        });
    }

    /// Asks agentd for the jobs again.
    pub(super) fn home_refresh_jobs(self: &Rc<Self>) {
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            if let Ok(Response::Jobs(list)) = host.agent_request(Request::JobList).await {
                host.home_set_jobs(list.iter().filter_map(home_job).collect());
            }
        });
    }

    /// The jobs count for the menu bar and the home. With agent mode on (agentd
    /// lists the `agent_mode` feature) the menu bar's item offers "Stop all
    /// jobs"; with it off the event is the one it always was.
    fn jobs_count(&self, running: u32, waiting: u32) -> Event {
        let stoppable = self.overview.borrow().agent_mode().then_some(true);
        Event::JobsRunning {
            running,
            waiting,
            stoppable,
        }
    }

    /// "Stop all jobs" (agent mode): agentd pauses every job, stops every run
    /// and declines what jobs wait on. The reply counts them for the menu.
    pub(super) async fn stop_all_jobs(self: &Rc<Self>) -> Result<serde_json::Value, String> {
        match self.agent_request(Request::StopAll).await {
            Ok(Response::AllStopped {
                jobs,
                runs,
                approvals,
            }) => {
                self.home_refresh_jobs();
                Ok(json!({ "jobs": jobs, "runs": runs, "approvals": approvals }))
            }
            Ok(Response::Refused { message, .. }) | Ok(Response::Error { message }) => {
                Err(clean_text(&message))
            }
            Ok(_) => Err(NO_JOBS.to_owned()),
            Err(AgentDown) => Err(NO_ASSISTANT.to_owned()),
        }
    }

    /// The jobs are these: to the home, and the count to the menu bar.
    fn home_set_jobs(&self, jobs: Vec<HomeJob>) {
        let (running, waiting) = jobs_running(&jobs);
        *self.home_jobs.borrow_mut() = jobs.clone();
        self.emit_home(&Event::HomeJobs { jobs });
        let count = self.jobs_count(running, waiting);
        self.emit_home(&count);
        self.emit_to(Surface::MenuBar, &count);
    }

    /// The menu bar's page is ready: how many jobs run.
    pub(super) fn home_menubar_count(&self, window: &gtk4::Window) {
        let (running, waiting) = jobs_running(&self.home_jobs.borrow());
        self.emit_to_window(window, &self.jobs_count(running, waiting));
    }

    /// "Thinking…", then the answer: a card, files, or alarms and timers.
    /// A conversation, so every ask's answer is shown, an earlier one's too
    /// when a newer ask started since ([`DockAgent::finish_kept`]); only the
    /// newest ask's "Thinking…" lines are.
    ///
    /// [`DockAgent::finish_kept`]: pikko_shell_core::dock::DockAgent::finish_kept
    pub(super) async fn home_ask(self: Rc<Self>, text: String) {
        // Older questions stay in the thread, and still wait.
        let seq = self.dock_agent.borrow_mut().begin_home();
        self.show_card(AgentCard::Working { place: None });
        let weak = Rc::downgrade(&self);
        let job = self.assistant.borrow().as_ref().map(|a| {
            a.ask_home(text, move |place| {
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
        // For an answer that is shown here: the dock agent counts it as the
        // ask's.
        let shown_here = |place| {
            Ok(Response::Done {
                message: String::new(),
                place,
                change_id: None,
                result: None,
            })
        };
        if let Ok(Response::ClockRows {
            message,
            rows,
            place,
        }) = &r
        {
            let _ = self
                .dock_agent
                .borrow_mut()
                .finish_kept(seq, shown_here(*place));
            self.emit_home(&Event::HomeClock {
                message: card_text(message, MAX_CARD_MESSAGE),
                rows: home_clock(rows),
                place: *place,
            });
            return;
        }
        if let Ok(Response::FileResults {
            message,
            files,
            place,
        }) = &r
        {
            let shown = {
                let mut tokens = self.home_tokens.borrow_mut();
                files
                    .iter()
                    .take(50)
                    .map(|f| home_file(f, &mut tokens))
                    .collect::<Vec<_>>()
            };
            let _ = self
                .dock_agent
                .borrow_mut()
                .finish_kept(seq, shown_here(*place));
            self.emit_home(&Event::HomeFiles {
                message: clean_text(message),
                files: shown,
                place: *place,
            });
            return;
        }
        let card = self.dock_agent.borrow_mut().finish_kept(seq, r);
        self.show_card(card);
    }

    /// Opens a file card's file. Only a token the host issued; a folder's
    /// parent for Files; Terminal starts a terminal (it can't be told where).
    /// Opened in an app that is already open, while the home holds the
    /// keyboard, that app comes in front with it (`home_launched`).
    async fn home_open_file(
        self: Rc<Self>,
        token: String,
        with: HomeOpenWith,
    ) -> Result<Value, String> {
        let path = self
            .home_tokens
            .borrow()
            .path(&token)
            .map(std::path::Path::to_path_buf)
            .ok_or_else(|| NOT_A_FILE.to_owned())?;
        let opened_in = match with {
            HomeOpenWith::Default => {
                apps::open_file(&path)
                    .await
                    .map_err(|e| e.words().to_owned())?;
                apps::opener_of(&path)
            }
            HomeOpenWith::Files => {
                let dir = path
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or(path);
                apps::open_file(&dir)
                    .await
                    .map_err(|e| e.words().to_owned())?;
                apps::opener_of(&dir)
            }
            // A new window each time, which puts the home back.
            HomeOpenWith::Terminal => {
                crate::terminal::open_terminal(false).await.map_err(|e| {
                    eprintln!("pikko-shell: terminal from the home didn't start: {e}");
                    COULDNT_OPEN.to_owned()
                })?;
                None
            }
        };
        if let Some(id) = opened_in {
            self.home_launched(&id);
        }
        Ok(json!(true))
    }

    /// The buttons of a row, which may be old: the ringer is asked first.
    /// "Change" opens Clock at the alarm of that row, or at its list when the
    /// number is another one's now (in front with the keyboard if it is open
    /// already and the home holds the keyboard: `home_launched`). "Turn off"
    /// does what the assistant does. The reply is "opened", "off", "stopped",
    /// or "gone" when there is no such one any more; the error is in words.
    async fn home_clock_act(
        &self,
        id: u32,
        kind: RingKind,
        title: &str,
        act: HomeClockAct,
    ) -> Result<Value, String> {
        match act {
            HomeClockAct::Change => {
                let at = match ringer::look(kind, id, title).await? {
                    ringer::Row::Gone => return Ok(json!("gone")),
                    ringer::Row::Same if kind == RingKind::Alarm => Some(id),
                    ringer::Row::Same | ringer::Row::Changed => None,
                };
                let opened = apps::open_clock(at).await;
                opened.map_err(|e| e.words().to_owned())?;
                self.home_launched(apps::CLOCK_APP);
                Ok(json!("opened"))
            }
            HomeClockAct::TurnOff => Ok(json!(ringer::turn_off(kind, id, title).await?)),
        }
    }

    /// The home's window and page, when there is one.
    fn home_window(&self) -> Option<(gtk4::Window, Option<webkit6::WebView>)> {
        self.open
            .borrow()
            .iter()
            .find(|o| o.surface == Surface::Home)
            .map(|o| (o.window.clone(), o.view.clone()))
    }

    /// The keys that lead to the dock lead here in the session where the
    /// home replaced it (a Super tap, the menu bar's Ask Plutos: `ev` is
    /// `AskBarFocus`; Super+D and Super+Shift+D: `KeyboardFocus`). The home
    /// holds the keyboard (Exclusive) and, so that what has it is always in
    /// sight, is the whole home on the Top layer, over the windows (the
    /// Overlay layer over a full-screen one), until it is given back: Esc
    /// (seen by the host first), a second press, a window that opens, an
    /// app chosen on it, or a file or Clock opened from it, that is already
    /// open, the pointer going to another screen (`home_pointer_left`), or
    /// the page. False when there is no home.
    pub(super) fn focus_home(self: &Rc<Self>, ev: &Event) -> bool {
        let Some((window, view)) = self.home_window() else {
            return false;
        };
        self.release_menubar_keyboard();
        self.release_desktop_keyboard();
        self.release_ring_keyboard();
        let newest = self.windows.borrow().all().iter().map(|t| t.id).max();
        self.home_engaged.set(Some(newest.unwrap_or(0)));
        if self.home_panel.get() {
            self.emit_home(&Event::HomeLayout { panel: false });
        }
        // Over open windows the page is plain white and says what is open.
        let open = {
            let apps = self.menubar.borrow_mut().apps();
            open_apps(self.windows.borrow().all(), &apps)
        };
        self.emit_home(&Event::HomeHeld {
            held: !open.is_empty(),
            open,
        });
        let over_full_screen = self.full_screen_on(&window);
        home::hold(&window, true, self.home_panel.get(), over_full_screen);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        if over_full_screen {
            home::send_over_full_screen(&window);
        }
        self.home_trail.borrow_mut().clear();
        if let Some(v) = &view {
            v.grab_focus();
            view::emit(v, ev);
        }
        // Held over the windows, its questions are in sight.
        self.refresh_question_mark();
        true
    }

    /// The window in front on `window`'s screen is full screen.
    fn full_screen_on(&self, window: &gtk4::Window) -> bool {
        let Some(output) = pikko_web_host::layer::layer_monitor(window).and_then(|m| m.connector())
        else {
            return false;
        };
        let windows = self.windows.borrow();
        self.home_front
            .borrow()
            .full_screen_on(windows.all(), output.as_str())
    }

    /// The pointer moved on the home (or came onto it) at (x, y).
    pub(super) fn home_pointer_moved(&self, x: f64, y: f64) {
        let now = u64::try_from(glib::monotonic_time() / 1000).unwrap_or(0);
        self.home_trail.borrow_mut().moved(now, x, y);
    }

    /// The pointer left the home. While the home holds the keyboard, a
    /// pointer that went to another screen on purpose puts it back, so a
    /// click there lands on the window under the pointer, which gets the
    /// keyboard, as any click does; a nudge doesn't (`PointerTrail`,
    /// plutos-os issue 757). Under the menu bar the top of the home isn't
    /// its screen's edge: leaving there is for the menu bar.
    pub(super) fn home_pointer_left(&self) {
        let trail = self.home_trail.take();
        if !self.home_holds_keyboard() {
            return;
        }
        let Some((window, _)) = self.home_window() else {
            return;
        };
        let Some(monitor) = pikko_web_host::layer::layer_monitor(&window) else {
            return;
        };
        let rect = |m: &gtk4::gdk::Monitor| {
            let g = m.geometry();
            (g.x(), g.y(), g.width(), g.height())
        };
        let others: Vec<_> = super::current_monitors()
            .iter()
            .filter(|m| **m != monitor)
            .map(rect)
            .collect();
        let mut sides = sides_touched(rect(&monitor), &others);
        sides.top &= window.layer() == gtk4_layer_shell::Layer::Overlay;
        let size = (f64::from(window.width()), f64::from(window.height()));
        if trail.left_for_another_screen(size, sides) {
            self.release_home_keyboard();
        }
    }

    /// The page started `desktop_id` (`apps_launch`), or opened a file or
    /// Clock in it. While the home holds the keyboard and the app is open
    /// already, its window comes in front with the keyboard and the home
    /// goes back: an app with one window shows the one it has, so no new
    /// window would put the home back.
    pub(super) fn home_launched(&self, desktop_id: &str) {
        if !self.home_holds_keyboard() {
            return;
        }
        let apps = self.menubar.borrow_mut().apps();
        let id = {
            let windows = self.windows.borrow();
            self.home_front
                .borrow()
                .front_of_app(windows.all(), &apps, desktop_id)
        };
        let Some(id) = id else {
            // Not open: its new window puts the home back.
            return;
        };
        let minimised = self.windows.borrow().get(id).is_some_and(|w| w.minimised);
        if minimised {
            self.window_command(WlCommand::Unminimise(id));
        }
        self.window_command(WlCommand::Activate(id));
        self.release_home_keyboard();
    }

    /// Takes back the keyboard the host gave the home: it goes under the
    /// windows again, in its own shape, and the window in front has the
    /// keyboard again.
    pub(super) fn release_home_keyboard(&self) {
        if self.home_engaged.take().is_none() {
            return;
        }
        // Under the windows again: its questions may be covered.
        self.refresh_question_mark();
        let Some((window, view)) = self.home_window() else {
            return;
        };
        release_keyboard(&window);
        let panel = self.home_panel.get();
        home::hold(&window, false, panel, false);
        self.emit_home(&Event::HomeHeld {
            held: false,
            open: Vec::new(),
        });
        if panel {
            self.emit_home(&Event::HomeLayout { panel: true });
        }
        if let Some(v) = &view {
            view::emit(v, &Event::KeyboardReleased);
        }
    }

    /// The home held over the windows on the layer its screen needs now
    /// (`home::cover`).
    fn home_covers_again(&self) {
        if let Some((window, _)) = self.home_window() {
            cover_again(&window, self.full_screen_on(&window));
        }
    }

    /// The home holds the keyboard (`focus_home`).
    pub(super) fn home_holds_keyboard(&self) -> bool {
        self.home_engaged.get().is_some()
    }

    /// Full width or a side panel.
    pub(super) fn set_home_panel(&self, on: bool) {
        if self.home_panel.replace(on) == on {
            return;
        }
        // An app opened from a card, or the last window closed: the home
        // gives back the keyboard first, and goes where it belongs.
        self.release_home_keyboard();
        self.home_panel_saw_window.set(false);
        let windows: Vec<gtk4::Window> = self
            .open
            .borrow()
            .iter()
            .filter(|o| o.surface == Surface::Home)
            .map(|o| o.window.clone())
            .collect();
        for w in &windows {
            home::set_panel(w, on);
        }
        self.emit_home(&Event::HomeLayout { panel: on });
        self.refresh_question_mark();
    }

    /// The menu bar's mark for the home's questions waiting while windows
    /// cover the home: sent when the count it shows changes. Never with a
    /// dock, which is drawn over the windows itself.
    pub(super) fn refresh_question_mark(&self) {
        let scene = HomeScene {
            home: self
                .open
                .borrow()
                .iter()
                .any(|o| o.surface == Surface::Home),
            dock: self.dock_window().is_some(),
            panel: self.home_panel.get(),
            held: self.home_holds_keyboard(),
        };
        let waiting = self.dock_agent.borrow().waiting();
        let changed = {
            let windows = self.windows.borrow();
            self.question_mark
                .borrow_mut()
                .update(waiting, windows.all(), scene)
        };
        if let Some(waiting) = changed {
            self.emit_to(Surface::MenuBar, &Event::HomeQuestions { waiting });
        }
    }

    /// The menu bar's mark was pressed: the side panel opens over the
    /// windows, and the home shows its oldest question with the focus on
    /// it.
    pub(super) fn open_waiting_question(&self) {
        if self.dock_agent.borrow().waiting() == 0 {
            // All answered meanwhile: the mark goes.
            self.refresh_question_mark();
            return;
        }
        let covered = self.windows.borrow().all().iter().any(|w| !w.minimised);
        if covered {
            self.set_home_panel(true);
        }
        self.emit_home(&Event::HomeShowQuestion);
    }

    /// What the home is drawn on: the main display's wallpaper.
    pub(super) fn home_wallpaper(&self) -> Event {
        let main = self.main_of(&super::current_monitors());
        let wallpapers = self.wallpapers.borrow();
        let name = match wallpapers
            .iter()
            .find(|w| main.as_ref() == Some(w.monitor()))
        {
            Some(w) => w.shown(),
            None => Some(DEFAULT_WALLPAPER),
        };
        Event::HomeWallpaper {
            name: name.map(str::to_owned),
        }
    }

    /// The windows changed: a panel that has had an app window and has none
    /// now goes back to full width.
    pub(super) fn home_windows_changed(&self) {
        Wallpapers::set_covered(self.windows.borrow().all().iter().any(|w| !w.minimised));
        self.home_front
            .borrow_mut()
            .seen(self.windows.borrow().all());
        // A window that opened while the home held the keyboard gets it
        // (it would open under the home otherwise).
        if let Some(newest) = self.home_engaged.get()
            && self.windows.borrow().all().iter().any(|t| t.id > newest)
        {
            self.release_home_keyboard();
        }
        // Still held: a window that went full screen, or left it, meanwhile.
        if self.home_holds_keyboard() {
            self.home_covers_again();
        }
        self.refresh_question_mark();
        if !self.home_panel.get() {
            return;
        }
        let any = !self.windows.borrow().all().is_empty();
        if any {
            self.home_panel_saw_window.set(true);
        } else if self.home_panel_saw_window.get() {
            self.set_home_panel(false);
        }
    }

    /// One of agent mode's review requests: the reply is the run's review,
    /// made plain for the page.
    async fn review_request(&self, req: Request) -> Result<Value, String> {
        match self.agent_request(req).await {
            Ok(Response::ReviewState(v)) => home_review(&v)
                .ok_or_else(|| NO_REVIEW.to_owned())
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
            Ok(Response::Refused { message, .. }) | Ok(Response::Error { message }) => {
                Err(clean_text(&message))
            }
            Ok(_) => Err(NO_REVIEW.to_owned()),
            Err(AgentDown) => Err(NO_ASSISTANT.to_owned()),
        }
    }

    /// The answer to a suggestion card. What agentd says back goes into the
    /// thread as the answer to an ask would: words, or the approval card of
    /// `apps.make`.
    async fn home_offer_answer(
        self: Rc<Self>,
        id: uuid::Uuid,
        answer: HomeOfferAnswer,
    ) -> Result<Value, String> {
        let answer = match answer {
            HomeOfferAnswer::Make => pikko_ipc::OfferChoice::Make,
            HomeOfferAnswer::NotNow => pikko_ipc::OfferChoice::NotNow,
            HomeOfferAnswer::Never => pikko_ipc::OfferChoice::Never,
        };
        let r = match self
            .agent_request(Request::OfferAnswer { id, answer })
            .await
        {
            Ok(r) => r,
            Err(AgentDown) => return Err(NO_ASSISTANT.to_owned()),
        };
        if let Response::Refused { message, .. } | Response::Error { message } = &r {
            return Err(clean_text(message));
        }
        let seq = self.dock_agent.borrow_mut().begin_home();
        let card = self.dock_agent.borrow_mut().finish(seq, Ok(r));
        if let Some(card) = card {
            self.show_card(card);
        }
        self.home_refresh_jobs();
        Ok(json!(true))
    }

    /// One of the home's own calls.
    pub(super) async fn home_call(self: Rc<Self>, call: Call) -> Result<Value, String> {
        match call {
            Call::HomeThreadLoad => {
                let loaded = store().load(&mut self.home_tokens.borrow_mut());
                Ok(json!({ "json": loaded.json, "damaged": loaded.damaged }))
            }
            Call::HomeThreadSave { json } => {
                let keep = {
                    let tokens = self.home_tokens.borrow();
                    store().save(&json, &tokens)?
                };
                self.home_tokens.borrow_mut().retain_only(&keep);
                Ok(json!(true))
            }
            Call::HomeThreadClear => {
                store().clear().map_err(|e| e.to_string())?;
                self.home_tokens.borrow_mut().retain_only(&[]);
                Ok(json!(true))
            }
            Call::HomeAsk { text } => {
                self.home_ask(text).await;
                Ok(json!(true))
            }
            Call::HomeOpenFile { token, with } => self.home_open_file(token, with).await,
            Call::HomeClockAct {
                id,
                kind,
                title,
                act,
            } => self.home_clock_act(id, kind, &title, act).await,
            Call::HomeJobs => {
                self.home_refresh_jobs();
                Ok(json!(true))
            }
            Call::HomeJobCreate { job } => {
                let spec = ipc_spec(&job)?;
                match self.agent_request(Request::JobCreate { job: spec }).await {
                    Ok(Response::Jobs(list)) => {
                        self.home_set_jobs(list.iter().filter_map(home_job).collect());
                        Ok(json!(true))
                    }
                    Ok(Response::Refused { message, .. }) | Ok(Response::Error { message }) => {
                        Err(clean_text(&message))
                    }
                    Ok(_) => Err(NO_JOBS.to_owned()),
                    Err(AgentDown) => Err(NO_ASSISTANT.to_owned()),
                }
            }
            Call::HomeJobAct { id, act } => {
                let req = match act {
                    HomeJobAct::Pause => Request::JobPause { id },
                    HomeJobAct::Resume => Request::JobResume { id },
                    HomeJobAct::Delete => Request::JobDelete { id },
                    HomeJobAct::RunNow => Request::JobRunNow { id },
                };
                match self.agent_request(req).await {
                    Ok(Response::Jobs(list)) => {
                        self.home_set_jobs(list.iter().filter_map(home_job).collect());
                        Ok(json!(true))
                    }
                    Ok(Response::Refused { message, .. }) | Ok(Response::Error { message }) => {
                        Err(clean_text(&message))
                    }
                    Ok(_) => {
                        self.home_refresh_jobs();
                        Ok(json!(true))
                    }
                    Err(AgentDown) => Err(NO_ASSISTANT.to_owned()),
                }
            }
            Call::HomeOfferAnswer { id, answer } => self.home_offer_answer(id, answer).await,
            Call::ReviewOpen { run } => self.review_request(Request::ReviewOpen { run }).await,
            Call::ReviewUndo {
                run,
                line,
                confirm,
                choice,
            } => {
                let choice = choice
                    .and_then(|c| serde_json::to_value(c).ok())
                    .and_then(|v| serde_json::from_value(v).ok());
                self.review_request(Request::ReviewUndo {
                    run,
                    line,
                    confirm,
                    choice,
                })
                .await
            }
            Call::ReviewAccept { run } => self.review_request(Request::ReviewAccept { run }).await,
            Call::HomeSidePanel { on } => {
                self.set_home_panel(on);
                Ok(json!(true))
            }
            _ => Err(NOT_FROM_HOME.to_owned()),
        }
    }
}

/// `home::cover` for the home already held, sent at once when it goes
/// over a full-screen window (`home::send_over_full_screen`).
fn cover_again(window: &gtk4::Window, over_full_screen: bool) {
    let was_over = window.layer() == gtk4_layer_shell::Layer::Overlay;
    home::cover(window, over_full_screen);
    if over_full_screen && !was_over {
        home::send_over_full_screen(window);
    }
}
