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
use pikko_bridge::{
    AgentCard, Call, Event, HomeAssistantMode, HomeClockAct, HomeJob, HomeJobAct, HomeJobEventKind,
    HomeJobSpec, HomeOpenWith, RingKind, Surface,
};
use pikko_ipc::{Request, Response};
use pikko_ringer::client as ringer;
use pikko_shell_core::agent::{AgentDown, AgentSignal};
use pikko_shell_core::dock::{MAX_CARD_MESSAGE, card_text};
use pikko_shell_core::home::{
    ThreadStore, clean_text, home_clock, home_file, home_job, home_review, jobs_running,
};
use pikko_shell_core::wallpaper::DEFAULT_WALLPAPER;
use serde_json::{Value, json};

use super::Host;
use crate::native::wallpaper::Wallpapers;
use crate::services::apps;
use crate::surfaces::home;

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

    /// "Thinking…", then the answer: a card, files, or alarms and timers. The
    /// same one-answer rule as the dock's ask (a newer ask replaces an older
    /// one), but an alarm that is set is always shown.
    pub(super) async fn home_ask(self: Rc<Self>, text: String) {
        let seq = self.dock_agent.borrow_mut().begin();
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
            let _ = self.dock_agent.borrow_mut().finish(seq, shown_here(*place));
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
            if self.dock_agent.borrow().show_working(seq) {
                let shown = {
                    let mut tokens = self.home_tokens.borrow_mut();
                    files
                        .iter()
                        .take(50)
                        .map(|f| home_file(f, &mut tokens))
                        .collect::<Vec<_>>()
                };
                let _ = self.dock_agent.borrow_mut().finish(seq, shown_here(*place));
                self.emit_home(&Event::HomeFiles {
                    message: clean_text(message),
                    files: shown,
                    place: *place,
                });
            }
            return;
        }
        let card = self.dock_agent.borrow_mut().finish(seq, r);
        if let Some(card) = card {
            self.show_card(card);
        }
    }

    /// Opens a file card's file. Only a token the host issued; a folder's
    /// parent for Files; Terminal starts a terminal (it can't be told where).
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
        let r = match with {
            HomeOpenWith::Default => apps::open_file(&path)
                .await
                .map_err(|e| e.words().to_owned()),
            HomeOpenWith::Files => {
                let dir = path
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or(path);
                apps::open_file(&dir)
                    .await
                    .map_err(|e| e.words().to_owned())
            }
            HomeOpenWith::Terminal => crate::terminal::open_terminal(false)
                .await
                .map(|_| ())
                .map_err(|e| {
                    eprintln!("pikko-shell: terminal from the home didn't start: {e}");
                    COULDNT_OPEN.to_owned()
                }),
        };
        r.map(|()| json!(true))
    }

    /// The buttons of a row, which may be old: the ringer is asked first.
    /// "Change" opens Clock at the alarm of that row, or at its list when the
    /// number is another one's now. "Turn off" does what the assistant does.
    /// The reply is "opened", "off", "stopped", or "gone" when there is no
    /// such one any more; the error is in words.
    async fn home_clock_act(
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
                Ok(json!("opened"))
            }
            HomeClockAct::TurnOff => Ok(json!(ringer::turn_off(kind, id, title).await?)),
        }
    }

    /// Full width or a side panel.
    pub(super) fn set_home_panel(&self, on: bool) {
        if self.home_panel.replace(on) == on {
            return;
        }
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
            } => Self::home_clock_act(id, kind, &title, act).await,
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
