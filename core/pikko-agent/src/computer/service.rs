//! agentd's side of computer control: `look` with consent, redaction and the
//! helper's life (started on use, dropped 30 s after the last use).
//!
//! Screenshots never touch disk: a capture lives in memory from the helper's
//! answer until it has been redacted and sent, and is then dropped.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pap_tree::{Mirror, Risk, Role};
use tokio::sync::{Notify, mpsc, watch};
use uuid::Uuid;

use super::consent::{PendingStore, QUESTION_TTL, ScreenAccess};
pub use super::helper::HELPER_STOPPED;
use super::helper::{BarState, Capture, HelperError, HelperEvent, InputHelper, Permission};
use super::pap::ocr::{LabelCheck, TesseractCheck};
use super::pap::rights::{
    ALWAYS, NO, THIS_TIME, app_name, question_details, question_summary, site_question_details,
    site_question_summary,
};
use super::pap::undo::{AppUndo, ScreenChanges, ScreenToken};
use super::pap::{
    APP_REFUSED, CANT_READ_TREES, CHANGED, Mark, PapConfig, PapFiles, PapFilesQuery, PapInvoke,
    PapInvokeOutcome, PapRead, PapRights, PapScope, PapSettings, PapUpdate, hidden_elements,
};
use super::redact::{redact, redact_image, to_snapshot_jpeg};
use super::remote::{ChildLauncher, RemoteHelper, trusted_launcher};
use super::rules::{NeverShow, node_risk, path_to, tab_key, undo_verb};
use super::session::{
    CANT_HIDE, Clock, Session, SessionDeps, SessionState, StepLog, blackout_elements, outline,
    start_preview,
};
use super::session::{CANT_READ_ON_DEVICE, CANT_READ_SCREEN, look_mirror};
use super::{ComputerAction, Element, Point, Rect};
use crate::events::EventHub;
use crate::ipc::pap_rights::{FIRST_USE_NO, FIRST_USE_YES, valid_app_id};
use crate::ipc::{
    GrantUntil, PapReadingApp, PendingQuestion, Response, SessionPhase, SessionView, Settled, Where,
};
use crate::lock::{LOCKED_REFUSAL, LockWatch};
use crate::model::{Used, VisionHandle, VisionRoute, VisionSetupError};
use crate::tier::Policy;
use crate::undo::UndoError;

/// The sentence every look asks with (R11).
pub const CLOUD_LOOK_SENTENCE: &str =
    "This uses a cloud model. It will see your screen (with passwords hidden).";
/// The reply with "This device only" on (R11).
pub const DEVICE_ONLY_WORDS: &str = "This computer is set to keep everything on the device, and the on-device model arrives in an update. Turn off \"This device only\" to let me use a cloud model for this.";
const NO_TRUSTED_DISPLAY: &str =
    "I can't reach the screen yet because the desktop isn't ready. Try again in a moment.";
const SPENT_WORDS: &str = "You've reached your monthly limit for cloud AI.";
/// What a second `do` is told while one is running.
pub const BUSY_WORDS: &str = "I'm already using your computer for another job.";
/// What `do` is told while the screen is shared, unless the person allowed it.
pub const SHARED_WORDS: &str = "Your screen is being shared with someone else, so I stopped.";
const NOTHING_RUNNING: &str = "I'm not using your computer right now.";
/// An Always while the saved list of apps can't be read.
pub const NOT_KEPT: &str =
    "Your saved list of apps can't be read, so I couldn't keep this for next time.";
/// An answer that came after its job ended.
pub const JOB_ENDED: &str = "That job has ended, so nothing changed.";
/// What `approve_always` says to a question that has no Always.
pub const NO_ALWAYS: &str =
    "Only a question about letting Plutos see and use an app can be answered with Always.";
const STOPPED_WORDS: &str = "Stopped. I won't do anything more.";
/// What a lesson's start question promises (Task 33).
pub const SHOW_ME_PROMISE: &str =
    "I'll point to each step on your screen, and you do it yourself. I won't click or type.";
/// "Stop reading" with no session reading anything (Task 25).
pub const NOT_READING: &str = "I'm not reading any app right now.";
const SWITCHED_OFF: &str = "You turned off screen access, so I stopped.";
/// What a cloud session says when "This device only" goes on while it runs.
pub const DEVICE_ONLY_STOPPED: &str =
    "You turned on \"This device only\", so I stopped. Nothing more goes to the cloud.";
/// How long a finished session's step log is kept in memory.
pub const LOG_KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The driver reads the bar's Pause and Stop this often, even mid model call.
const POLL: Duration = Duration::from_millis(25);
/// A picture's length for the cost estimate (a full screen, as the spending check assumes).
const ESTIMATE_IMAGE_BYTES: usize = 500_000;
/// Steps a small and a large job take, for the estimate (R17).
const ESTIMATE_STEPS: (f64, f64) = (8.0, 15.0);
/// The symbol when the spending cap carries none (R17).
const DEFAULT_SYMBOL: &str = "\u{20b9}";

/// "about ₹4–8 for this task" (R17).
pub fn estimate_text(low: f64, high: f64, symbol: &str) -> String {
    fn amount(v: f64) -> String {
        if v >= 1.0 {
            format!("{v:.0}")
        } else {
            format!("{v:.2}")
        }
    }
    format!(
        "about {symbol}{}\u{2013}{} for this task",
        amount(low),
        amount(high)
    )
}

/// The helper is dropped this long after its last use (R13).
pub const DEFAULT_IDLE_CLOSE: Duration = Duration::from_secs(30);

/// Where the screen-reading model comes from.
#[async_trait]
pub trait VisionSource: Send + Sync {
    fn device_only(&self) -> bool;
    /// The cloud model with its spending check.
    async fn cloud_route(&self) -> Result<VisionRoute, VisionSetupError>;
    /// The on-device text model for the text loop (`local_agent_model`,
    /// Task 38), with no spending check. A source without one says so.
    async fn local_route(&self) -> Result<VisionRoute, VisionSetupError> {
        Err(VisionSetupError(DEVICE_ONLY_WORDS.into()))
    }
}

/// The real source: the chooser and its `models.toml`.
pub struct ChooserVision(pub VisionHandle);

#[async_trait]
impl VisionSource for ChooserVision {
    fn device_only(&self) -> bool {
        self.0.is_device_only()
    }
    async fn cloud_route(&self) -> Result<VisionRoute, VisionSetupError> {
        self.0.route(false).await
    }
    async fn local_route(&self) -> Result<VisionRoute, VisionSetupError> {
        self.0.route_local_text().await
    }
}

/// Where a route's model runs, as questions and session views say it.
fn place_of(route: &VisionRoute) -> Where {
    match route.used {
        Used::Local => Where::Device,
        Used::Cloud => Where::Cloud,
    }
}

/// Starts a helper. Errors are plain words.
pub trait HelperFactory: Send + Sync {
    fn start(&self) -> Result<Arc<dyn InputHelper>, String>;
}

/// Starts the real helper with the trusted display from the runtime folder.
pub struct RemoteHelperFactory {
    base: ChildLauncher,
    runtime_dir: PathBuf,
}

impl RemoteHelperFactory {
    pub fn new(base: ChildLauncher, runtime_dir: PathBuf) -> Self {
        Self { base, runtime_dir }
    }
}

impl HelperFactory for RemoteHelperFactory {
    fn start(&self) -> Result<Arc<dyn InputHelper>, String> {
        let launcher = trusted_launcher(self.base.clone(), &self.runtime_dir)
            .map_err(|_| NO_TRUSTED_DISPLAY.to_string())?;
        Ok(Arc::new(RemoteHelper::new(Box::new(launcher))))
    }
}

enum Question {
    Look {
        window: Option<String>,
        route: VisionRoute,
    },
    /// The start of a `do`; a yes spawns the session.
    Start {
        goal: String,
        route: VisionRoute,
        estimate: Option<String>,
        allow_shared: bool,
        /// Do-it-yourself mode (Task 33): it points, the person acts.
        show_me: bool,
    },
    /// A risky click inside the running session `sid`; the driver waits on `answers`.
    Click {
        sid: u64,
        answers: mpsc::UnboundedSender<Answer>,
        /// A send, delete or spend on a web page (Task 44f): only this
        /// computer, whose card shows the real button, may say yes.
        computer_only: bool,
    },
    /// An app's first-use question in session `sid` (Task 24). The session
    /// carries on meanwhile, the app on today's screenshot step. With
    /// `site` (Task 44a), the question is about that site (as
    /// `pap_tree::Site` writes it) in browser `app_id`, and `name` is the
    /// site as people read it.
    Rights {
        sid: u64,
        app_id: String,
        name: String,
        rights: Arc<Mutex<PapRights>>,
        site: Option<String>,
    },
}

enum Answer {
    Yes,
    No,
}

/// The one running session, as `stop` and the busy check see it.
struct Active {
    sid: u64,
    stop: Arc<Notify>,
    finished: watch::Receiver<bool>,
    /// Its apps' rights (the looking dot's "Stop reading" changes them).
    rights: Arc<Mutex<PapRights>>,
}

#[derive(Default)]
struct Slot {
    helper: Option<Arc<dyn InputHelper>>,
    /// A lesson's flag (ADR-0040) may still be on in this helper: its end
    /// wasn't confirmed. It is replaced before anything uses it again.
    lesson_stale: bool,
    /// Bumped on every use; an idle timer only closes the helper if no use came after it.
    uses: u64,
}

pub struct ComputerService {
    me: Weak<ComputerService>,
    access: Arc<dyn ScreenAccess>,
    lock: Arc<dyn LockWatch>,
    events: Arc<EventHub>,
    vision: Arc<dyn VisionSource>,
    factory: Arc<dyn HelperFactory>,
    clock: Arc<dyn Clock>,
    never_show: NeverShow,
    idle_close: Duration,
    questions: PendingStore<Question>,
    slot: Mutex<Slot>,
    /// One look at a time.
    busy: tokio::sync::Mutex<()>,
    /// At most one session at a time.
    active: Mutex<Option<Active>>,
    next_session: AtomicU64,
    /// The step log of the last session, kept in memory for `LOG_KEEP`.
    log: Mutex<Option<(Instant, Vec<StepLog>)>>,
    /// agentd's config file, whose `[pap]` table each session reads at
    /// its start; none: the defaults.
    pap_config: Mutex<Option<PathBuf>>,
    /// The student's saved tiers (the executor's own), read at each
    /// session's start; none: the defaults.
    policy: Mutex<Option<Arc<Mutex<Policy>>>>,
    /// Where sessions keep their changes (the executor's, Task 17a);
    /// none: nowhere, so nothing a session does can be put back.
    changes: Mutex<Option<Arc<dyn ScreenChanges>>>,
    /// `pap-rights.toml` (the shell writes it), read at each session's
    /// start; none: no rights gate (Task 24).
    pap_rights: Mutex<Option<PathBuf>>,
    /// Reads the words in an approval card's picture (Task 36): tesseract
    /// when it is installed, else none (no check).
    label_check: Mutex<Option<Arc<dyn LabelCheck>>>,
}

impl ComputerService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        access: Arc<dyn ScreenAccess>,
        lock: Arc<dyn LockWatch>,
        events: Arc<EventHub>,
        vision: Arc<dyn VisionSource>,
        factory: Arc<dyn HelperFactory>,
        clock: Arc<dyn Clock>,
        idle_close: Duration,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| ComputerService {
            me: me.clone(),
            access,
            lock,
            events,
            vision,
            factory,
            clock,
            never_show: NeverShow::default(),
            idle_close,
            questions: PendingStore::new(QUESTION_TTL),
            slot: Mutex::new(Slot::default()),
            busy: tokio::sync::Mutex::new(()),
            active: Mutex::new(None),
            next_session: AtomicU64::new(1),
            log: Mutex::new(None),
            pap_config: Mutex::new(None),
            policy: Mutex::new(None),
            changes: Mutex::new(None),
            pap_rights: Mutex::new(None),
            label_check: Mutex::new(
                TesseractCheck::installed().map(|t| Arc::new(t) as Arc<dyn LabelCheck>),
            ),
        })
    }

    /// Sessions read the words in approval cards' pictures with this
    /// (none: no check). By default tesseract, when it is installed.
    pub fn set_label_check(&self, check: Option<Arc<dyn LabelCheck>>) {
        *self.label_check.lock().unwrap_or_else(|e| e.into_inner()) = check;
    }

    /// Sessions go by the apps' rights saved here (`pap-rights.toml`), read
    /// at each session's start, with the answers given during it (Task 24).
    pub fn set_pap_rights(&self, path: PathBuf) {
        *self.pap_rights.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    fn session_rights(&self) -> PapRights {
        match &*self.pap_rights.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(path) => PapRights::load(path, self.never_show.clone()),
            None => PapRights::open(),
        }
    }

    /// Sessions keep the task's file copy and their changes here (Task
    /// 17a), so the student can put them back.
    pub fn use_changes(&self, changes: Arc<dyn ScreenChanges>) {
        *self.changes.lock().unwrap_or_else(|e| e.into_inner()) = Some(changes);
    }

    /// Sessions read their `[pap]` values from this config file (the one
    /// with `[models]`), each at its start.
    pub fn set_pap_config(&self, path: PathBuf) {
        *self.pap_config.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    /// Sessions judge by these tiers (the ones the student saved, which
    /// `set_tier` changes), as they are when each session starts.
    pub fn use_policy(&self, policy: Arc<Mutex<Policy>>) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = Some(policy);
    }

    /// The `[pap]` values of agentd's config file (a missing file or key
    /// is the default: the text loop on). A service given no config file
    /// (tests of other things) keeps today's loop.
    fn session_pap(&self) -> PapSettings {
        self.pap_config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .map(PapSettings::load)
            .unwrap_or_else(|| PapSettings {
                text_loop: false,
                ..PapSettings::default()
            })
    }

    fn session_policy(&self) -> Policy {
        self.policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or_else(Policy::defaults, |p| {
                p.lock().unwrap_or_else(|e| e.into_inner()).clone()
            })
    }

    /// True while a helper process exists.
    pub fn helper_running(&self) -> bool {
        self.slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .helper
            .is_some()
    }

    /// One waiting question, as the person is asked it.
    pub fn pending_one(&self, id: Uuid) -> Option<PendingQuestion> {
        self.pending().into_iter().find(|q| q.id == id)
    }

    /// The questions waiting for an answer.
    pub fn pending(&self) -> Vec<PendingQuestion> {
        self.questions.list(self.clock.now())
    }

    fn refused(message: impl Into<String>) -> Response {
        Response::Refused {
            message: message.into(),
            place: None,
        }
    }

    /// The refusals every look goes through, in order, before anything starts.
    fn gate(&self) -> Option<Response> {
        if !self.access.allowed() {
            return Some(Self::refused(
                Permission::PikkoScreenAccess.how_to_turn_on(),
            ));
        }
        if self.lock.locked() {
            return Some(Self::refused(LOCKED_REFUSAL));
        }
        None
    }

    /// The model a look or a session uses: the cloud's, or with "This
    /// device only" on the on-device text model (Task 38), which reads the
    /// apps' trees and never a picture. So the device's needs `[pap]
    /// text_loop` on (else today's refusal) and `local_agent_model` set on
    /// this computer (else the route's own words, which say how).
    async fn route(&self) -> Result<VisionRoute, Response> {
        if self.vision.device_only() {
            if !self.session_pap().text_loop {
                return Err(Self::refused(DEVICE_ONLY_WORDS));
            }
            return self
                .vision
                .local_route()
                .await
                .map_err(|e| Self::refused(e.to_string()));
        }
        self.vision
            .cloud_route()
            .await
            .map_err(|e| Self::refused(e.to_string()))
    }

    pub async fn look(&self, window: Option<String>) -> Response {
        if let Some(refusal) = self.gate() {
            return refusal;
        }
        let route = match self.route().await {
            Ok(r) => r,
            Err(refusal) => return refusal,
        };
        // Every look asks first (R11); on the cloud, with the sentence.
        let id = Uuid::new_v4();
        let cloud = route.used == Used::Cloud;
        let question = PendingQuestion {
            id,
            summary: "Look at your screen".into(),
            details: cloud
                .then(|| CLOUD_LOOK_SENTENCE.to_string())
                .into_iter()
                .collect(),
            approve_label: Some("Look".into()),
            place: Some(place_of(&route)),
        };
        self.questions.add(
            question.clone(),
            Question::Look { window, route },
            self.clock.now(),
        );
        self.publish_question(&question);
        Self::needs_approval(&question)
    }

    /// `do`: the refusals in order, then the question that starts the session.
    pub async fn start(&self, goal: String, allow_while_shared: bool) -> Response {
        self.start_mode(goal, allow_while_shared, false).await
    }

    /// `do`, or with `show_me` a lesson (Task 33): the session points at
    /// each step and waits for the person to do it; it never acts.
    pub async fn start_mode(
        &self,
        goal: String,
        allow_while_shared: bool,
        show_me: bool,
    ) -> Response {
        if let Some(refusal) = self.gate() {
            return refusal;
        }
        if self.session_active() {
            return Self::refused(BUSY_WORDS);
        }
        let route = match self.route().await {
            Ok(r) => r,
            Err(refusal) => return refusal,
        };
        if !allow_while_shared {
            let helper = match self.helper() {
                Ok(h) => h,
                Err(words) => return Self::refused(words),
            };
            let shared = helper.shared().await;
            drop(helper);
            self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses += 1;
            self.schedule_idle_close();
            match shared {
                Ok(false) => {}
                Ok(true) => return Self::refused(SHARED_WORDS),
                Err(e) => return helper_failure(e),
            }
        }
        let estimate = route
            .budget
            .step_estimate(ESTIMATE_IMAGE_BYTES)
            .map(|c| estimate_text(c * ESTIMATE_STEPS.0, c * ESTIMATE_STEPS.1, DEFAULT_SYMBOL));
        let mut details = vec![start_preview(&goal)];
        if show_me {
            details.push(SHOW_ME_PROMISE.into());
        }
        if route.used == Used::Cloud {
            details.push(CLOUD_LOOK_SENTENCE.into());
        }
        details.extend(estimate.clone());
        let summary = if show_me {
            format!("Show you how to: {}", goal.trim())
        } else {
            format!("Use your computer to: {}", goal.trim())
        };
        let question = PendingQuestion {
            id: Uuid::new_v4(),
            summary,
            details,
            approve_label: Some("Start".into()),
            place: Some(place_of(&route)),
        };
        self.questions.add(
            question.clone(),
            Question::Start {
                goal,
                route,
                estimate,
                allow_shared: allow_while_shared,
                show_me,
            },
            self.clock.now(),
        );
        self.publish_question(&question);
        Self::needs_approval(&question)
    }

    /// True while a session is running or waiting for an answer.
    pub fn session_active(&self) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// A yes to the start question: the session's driver task starts.
    async fn begin(
        &self,
        goal: String,
        route: VisionRoute,
        estimate: Option<String>,
        allow_shared: bool,
        show_me: bool,
    ) -> Response {
        let Some(me) = self.me.upgrade() else {
            return Self::refused("I can't start that right now.");
        };
        // Busy first: fetching the helper may replace one (a lesson's flag
        // not confirmed ended), which must never be one a session still uses.
        if self.session_active() {
            return Self::refused(BUSY_WORDS);
        }
        let helper = match self.helper() {
            Ok(h) => h,
            Err(words) => return Self::refused(words),
        };
        let stop = Arc::new(Notify::new());
        let (done_tx, done_rx) = watch::channel(false);
        // The apps' rights: the saved ones, and this session's answers.
        let rights = Arc::new(Mutex::new(self.session_rights()));
        let sid = {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if active.is_some() {
                return Self::refused(BUSY_WORDS);
            }
            let sid = self.next_session.fetch_add(1, Ordering::SeqCst);
            *active = Some(Active {
                sid,
                stop: stop.clone(),
                finished: done_rx,
                rights: rights.clone(),
            });
            sid
        };
        let started = SessionView {
            phase: SessionPhase::Starting,
            text: "Starting.".into(),
            step: 0,
            place: Some(place_of(&route)),
            estimate: estimate.clone(),
        };
        tokio::spawn(async move {
            me.drive(
                sid,
                goal,
                route,
                helper,
                estimate,
                allow_shared,
                show_me,
                stop,
                rights,
            )
            .await;
            let _ = done_tx.send(true);
        });
        Response::Session(started)
    }

    /// `stop`: ends the running session and hides the bar before it answers.
    pub async fn stop(&self) -> Response {
        let found = {
            let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            active
                .as_ref()
                .map(|a| (a.stop.clone(), a.finished.clone()))
        };
        let Some((stop, mut finished)) = found else {
            return Response::Done {
                message: NOTHING_RUNNING.into(),
                place: None,
                change_id: None,
                result: None,
            };
        };
        stop.notify_one();
        let _ =
            tokio::time::timeout(Duration::from_secs(10), finished.wait_for(|done| *done)).await;
        Response::Done {
            message: STOPPED_WORDS.into(),
            place: None,
            change_id: None,
            result: None,
        }
    }

    /// The step log of the last session, while it is still within `LOG_KEEP`.
    pub fn last_session_log(&self) -> Vec<StepLog> {
        let now = self.clock.now();
        let mut log = self.log.lock().unwrap_or_else(|e| e.into_inner());
        if log
            .as_ref()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= LOG_KEEP)
        {
            *log = None;
        }
        log.as_ref()
            .map(|(_, steps)| steps.clone())
            .unwrap_or_default()
    }

    /// The session's driver: steps until it is over, asks risky questions
    /// through the pending store, and reads the bar's Pause and Stop every
    /// 25 ms even while a model call is in flight.
    #[allow(clippy::too_many_arguments)]
    async fn drive(
        self: Arc<Self>,
        sid: u64,
        goal: String,
        route: VisionRoute,
        helper: Arc<dyn InputHelper>,
        estimate: Option<String>,
        allow_shared: bool,
        show_me: bool,
        stop: Arc<Notify>,
        rights: Arc<Mutex<PapRights>>,
    ) {
        let tee = Arc::new(Tee::new(helper.clone()));
        if allow_shared {
            // `--even-while-sharing`: the helper's own check lets this session through.
            let _ = tee.allow_shared(true).await;
        }
        let place = place_of(&route);
        let mut deps = SessionDeps::from_route(tee.clone(), route);
        deps.never_show = self.never_show.clone();
        deps.clock = self.clock.clone();
        deps.pap = self.session_pap();
        // `[pap] bench_log`: each step's timings go there (Task 7).
        deps.bench = super::bench::sink_for(&deps.pap);
        deps.policy = self.session_policy();
        deps.rights = rights.clone();
        deps.label_check = self
            .label_check
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(c) = self
            .changes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            deps.changes = c;
        }
        // The cloud indicator is on for as long as the session can send a
        // picture; on the device's route nothing leaves it.
        let cloud = (place == Where::Cloud).then(|| self.events.cloud_use());
        let mut session = Session::new(&goal);
        if show_me {
            session.show_me();
        }
        session.approve(1);
        let mut last: Option<SessionView> = None;
        self.publish_view(&mut last, &session, &estimate, place);
        let mut final_note: Option<&str> = None;
        let mut stopped = false;
        // "This device only" switched on while a cloud session runs: it
        // stops before its next model call, and sends nothing more.
        let device_only_now = || place == Where::Cloud && self.vision.device_only();
        while !stopped && !session.is_over() {
            // Apps the last step saw with no answer yet: asked, once each.
            self.ask_rights(sid, &rights);
            if !self.access.allowed() {
                session.stop();
                final_note = Some(SWITCHED_OFF);
                break;
            }
            if device_only_now() {
                session.stop();
                final_note = Some(DEVICE_ONLY_STOPPED);
                break;
            }
            if let SessionState::WaitingApproval { id, preview } = session.state().clone() {
                let (tx, mut rx) = mpsc::unbounded_channel();
                // A send, delete or spend by name: what it would press, for
                // this computer's card only, and its lines, which every card
                // shows, with the picture or without it (Task 36).
                let mut card = session.card().cloned().unwrap_or_default();
                // A spend, however it was found, is this computer's to say
                // yes to, and every card says so (D6).
                let computer_only = super::rules::approve_on_computer_only(&preview, &card.notes);
                if computer_only
                    && !card
                        .notes
                        .iter()
                        .any(|n| n == crate::ipc::APPROVE_ON_COMPUTER)
                {
                    card.notes.push(crate::ipc::APPROVE_ON_COMPUTER.to_string());
                }
                let question = PendingQuestion {
                    id: Uuid::new_v4(),
                    summary: preview,
                    details: card.notes,
                    approve_label: Some("Click".into()),
                    place: Some(place),
                };
                self.questions.add(
                    question.clone(),
                    Question::Click {
                        sid,
                        answers: tx,
                        computer_only,
                    },
                    self.clock.now(),
                );
                if let Some(png) = &card.picture {
                    use base64::Engine as _;
                    // Before the question, as `PapAsk`: the card has it
                    // when it shows. Never in `Pending` or `QuestionDetails`,
                    // and held back from subscribers while locked.
                    self.events.publish(Response::QuestionPicture {
                        id: question.id,
                        png_base64: base64::engine::general_purpose::STANDARD.encode(png),
                    });
                }
                self.publish_question(&question);
                self.publish_view(&mut last, &session, &estimate, place);
                loop {
                    tokio::select! {
                        answer = rx.recv() => {
                            // A question that expired is a no.
                            match answer {
                                Some(Answer::Yes) => session.approve(id),
                                _ => session.decline(id),
                            }
                            break;
                        }
                        _ = stop.notified() => { stopped = true; break; }
                        _ = tokio::time::sleep(POLL) => {
                            if tee.poll_stop().await || tee.gone() { stopped = true; break; }
                        }
                    }
                }
                // Answered, it is gone already; left open by a Stop, it is
                // closed for every client (the dock drops its picture).
                self.close_clicks(sid);
            } else {
                let running = session.state() == &SessionState::Running;
                {
                    let step = session.step(&deps);
                    tokio::pin!(step);
                    loop {
                        tokio::select! {
                            _ = &mut step => break,
                            _ = stop.notified() => { stopped = true; break; }
                            _ = tokio::time::sleep(POLL) => {
                                if device_only_now() {
                                    // Drops the step, and a model call in flight with it.
                                    final_note = Some(DEVICE_ONLY_STOPPED);
                                    stopped = true;
                                    break;
                                }
                                if tee.poll_stop().await || tee.gone() { stopped = true; break; }
                            }
                        }
                    }
                }
                if !running && !stopped {
                    // Paused or handed over: wait for the bar's Resume without spinning.
                    tokio::time::sleep(POLL).await;
                }
            }
            self.publish_view(&mut last, &session, &estimate, place);
            // The looking dot: the apps this step read.
            self.publish_reading(&rights);
        }
        if stopped {
            session.stop();
        }
        // From here an answer to its first-use questions changes nothing:
        // the shell is about to end the session's grants. Nothing is read
        // any more, and the looking dot is told so.
        rights.lock().unwrap_or_else(|e| e.into_inner()).close();
        self.publish_reading(&rights);
        if tee.gone() {
            // The helper died: there is no one to hide the bar (the shell's
            // watchdog does it) and no new helper is started just for that.
            if stopped {
                final_note = Some(HELPER_STOPPED);
            }
        } else {
            if allow_shared {
                let _ = helper.allow_shared(false).await;
            }
            // The bar goes away on every path, and the apps' trees aren't
            // watched with no session to read them.
            let _ = helper.bar(BarState::Hidden).await;
            if session.read_trees() && !session.lesson_flag_sent() {
                let _ = helper.pap_end().await;
            }
        }
        // A lesson's flag lasts its session (ADR-0040): it is ended even
        // when a call found the display gone (the helper may still run).
        // If that isn't confirmed, the helper is replaced before its next use.
        if session.lesson_flag_sent() && helper.pap_end().await.is_err() {
            self.slot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .lesson_stale = true;
        }
        let mut view = view_of(&session, &estimate, place);
        if let Some(note) = final_note {
            view.text = note.into();
        }
        if last.as_ref() != Some(&view) {
            self.publish_session(view);
        }
        self.close_clicks(sid);
        // An unanswered first-use question goes with its session.
        for id in self
            .questions
            .drain_where(|q| matches!(q, Question::Rights { sid: s, .. } if *s == sid))
        {
            self.events.publish(Response::QuestionClosed {
                id,
                how: Settled::Expired,
            });
        }
        *self.log.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((self.clock.now(), session.steps().to_vec()));
        drop(deps);
        drop(tee);
        drop(helper);
        // The indicator goes off before the session is seen to be over.
        drop(cloud);
        {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if active.as_ref().is_some_and(|a| a.sid == sid) {
                *active = None;
            }
        }
        // The helper is dropped after its idle time, like after a look.
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses += 1;
        self.schedule_idle_close();
    }

    /// Closes session `sid`'s open click question, if any, for every client
    /// (`QuestionClosed`): a Stop, the helper going away or the session's end
    /// leaves nothing waiting, and the dock drops its card and picture.
    fn close_clicks(&self, sid: u64) {
        for id in self
            .questions
            .drain_where(|q| matches!(q, Question::Click { sid: s, .. } if *s == sid))
        {
            self.events.publish(Response::QuestionClosed {
                id,
                how: Settled::Expired,
            });
        }
    }

    /// The apps the session reads, when that changed since the shell was
    /// last told (`PapReading`, for the looking dot).
    fn publish_reading(&self, rights: &Arc<Mutex<PapRights>>) {
        let news = {
            let mut r = rights.lock().unwrap_or_else(|e| e.into_inner());
            r.reading_news().map(|ids| {
                ids.into_iter()
                    .map(|app_id| {
                        let site = r.reading_site(&app_id);
                        (app_id, site)
                    })
                    .collect::<Vec<_>>()
            })
        };
        if let Some(ids) = news {
            let apps = ids
                .into_iter()
                .map(|(app_id, site)| PapReadingApp {
                    name: app_name(&app_id),
                    app_id,
                    site,
                })
                .collect();
            self.events.publish(Response::PapReading { apps });
        }
    }

    /// The looking dot's "Stop reading <App>": the running session reads
    /// and uses that app no more (as a no), from its next step to its end.
    /// Nothing is saved; the shell takes the app's rights away in the
    /// compositor for the session too.
    pub fn stop_reading(&self, app_id: &str) -> Response {
        let done = |message: String| Response::Done {
            message,
            place: None,
            change_id: None,
            result: None,
        };
        if !valid_app_id(app_id) {
            return done(NOT_READING.into());
        }
        let rights = self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|a| a.rights.clone());
        let Some(rights) = rights else {
            return done(NOT_READING.into());
        };
        if !rights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop_reading(app_id)
        {
            return done(NOT_READING.into());
        }
        self.publish_reading(&rights);
        done(format!("Okay, I've stopped reading {}.", app_name(app_id)))
    }

    /// A session view, and the same step as a plain `Progress` event.
    fn publish_session(&self, view: SessionView) {
        self.events.publish(Response::Progress {
            phase: view.phase,
            step: view.step,
            text: view.text.clone(),
        });
        self.events.publish(Response::Session(view));
    }

    /// Publishes the session's view when it differs from the last one.
    fn publish_view(
        &self,
        last: &mut Option<SessionView>,
        session: &Session,
        estimate: &Option<String>,
        place: Where,
    ) {
        let view = view_of(session, estimate, place);
        if last.as_ref() != Some(&view) {
            *last = Some(view.clone());
            self.publish_session(view);
        }
    }

    /// Tells subscribers (the desktop, a phone) a question is waiting.
    fn publish_question(&self, q: &PendingQuestion) {
        self.events.publish(Self::needs_approval(q));
        self.events.publish(Response::Question {
            id: q.id,
            summary: q.summary.clone(),
            approve_label: q.approve_label.clone(),
            place: q.place,
            expires_in_secs: QUESTION_TTL.as_secs(),
        });
    }

    /// Tells subscribers about questions that ran out of time. The daemon
    /// calls this on its timer, like the executor's sweep.
    pub fn sweep_expired(&self) {
        for id in self.questions.drain_expired(self.clock.now()) {
            self.events.publish(Response::QuestionClosed {
                id,
                how: Settled::Expired,
            });
        }
    }

    fn needs_approval(q: &PendingQuestion) -> Response {
        Response::NeedsApproval {
            id: q.id,
            summary: q.summary.clone(),
            details: q.details.clone(),
            not_run: Vec::new(),
            approve_label: q.approve_label.clone(),
            place: q.place,
        }
    }

    /// Why a yes from a phone (a request `OnBehalf` of one) to question `id`
    /// is refused: a send, delete or spend on a web page is said yes to on
    /// this computer, which shows the real button (Task 44f). The question
    /// stays open. None for any other question.
    pub fn refuses_remote_yes(&self, id: Uuid) -> Option<Response> {
        let only = self.questions.peek(id, self.clock.now(), |q| {
            matches!(
                q,
                Question::Click {
                    computer_only: true,
                    ..
                }
            )
        });
        (only == Some(true)).then(|| Self::refused(crate::ipc::APPROVE_ON_COMPUTER))
    }

    /// A yes to one of this service's questions. `None` when the id is not
    /// one of ours (unknown, answered already, or expired).
    pub async fn approve(&self, id: Uuid) -> Option<Response> {
        let (_, what) = self.questions.take(id, self.clock.now())?;
        self.events.publish(Response::QuestionClosed {
            id,
            how: Settled::Approved,
        });
        // A risky click inside the running session: the driver carries on.
        if let Question::Click { answers, .. } = &what {
            let _ = answers.send(Answer::Yes);
            return Some(Response::Done {
                message: "Okay, I'll go ahead.".into(),
                place: None,
                change_id: None,
                result: None,
            });
        }
        // "This time": the app is read and used for the rest of the session.
        if let Question::Rights {
            app_id,
            name,
            rights,
            site,
            ..
        } = &what
        {
            return Some(self.grant(app_id, site.as_deref(), name, rights, GrantUntil::Session));
        }
        // The switch, the lock and "This device only" are read again: they may have changed while it waited.
        if let Some(refusal) = self.gate() {
            return Some(refusal);
        }
        // "This device only" may have been switched on while it waited
        // (R11): a question for the cloud is then refused. One for the
        // device's model stands either way.
        let cloud = match &what {
            Question::Look { route, .. } | Question::Start { route, .. } => {
                route.used == Used::Cloud
            }
            // A first-use question (Task 24) is answered above; neither
            // it nor a click asks a model anything.
            Question::Click { .. } | Question::Rights { .. } => false,
        };
        if cloud && self.vision.device_only() {
            return Some(Self::refused(DEVICE_ONLY_WORDS));
        }
        Some(match what {
            Question::Look { window, route } => self.do_look(window, route).await,
            Question::Start {
                goal,
                route,
                estimate,
                allow_shared,
                show_me,
            } => {
                self.begin(goal, route, estimate, allow_shared, show_me)
                    .await
            }
            Question::Click { .. } | Question::Rights { .. } => unreachable!("answered above"),
        })
    }

    /// "Always" to an app's first-use question: the yes of "This time", and
    /// the shell saves it. Any other question is refused and keeps waiting.
    pub async fn approve_always(&self, id: Uuid) -> Response {
        let now = self.clock.now();
        let rights_question = self
            .questions
            .peek(id, now, |q| matches!(q, Question::Rights { .. }));
        if rights_question != Some(true) {
            return Response::Error {
                message: NO_ALWAYS.into(),
            };
        }
        let Some((
            _,
            Question::Rights {
                app_id,
                name,
                rights,
                site,
                ..
            },
        )) = self.questions.take(id, now)
        else {
            return Response::Error {
                message: NO_ALWAYS.into(),
            };
        };
        self.events.publish(Response::QuestionClosed {
            id,
            how: Settled::Approved,
        });
        self.grant(&app_id, site.as_deref(), &name, &rights, GrantUntil::Always)
    }

    /// A yes to an app's first-use question: the session reads and uses it
    /// from its next step, and the shell is told (`PapGrant`), which gives
    /// the app its rights in the compositor (and, for always, saves them).
    fn grant(
        &self,
        app_id: &str,
        site: Option<&str>,
        name: &str,
        rights: &Arc<Mutex<PapRights>>,
        until: GrantUntil,
    ) -> Response {
        let until = {
            // Held until the grant is published: the session's end (which
            // closes these rights first) can't come between the two, so the
            // shell never hears of a grant after it ended the session's.
            let mut r = rights.lock().unwrap_or_else(|e| e.into_inner());
            // The job ended while the answer was on its way: nothing to give.
            let given = match site {
                Some(site) => r.grant_site(site, FIRST_USE_YES),
                None => r.grant(app_id, FIRST_USE_YES),
            };
            if !given {
                return Response::Done {
                    message: JOB_ENDED.into(),
                    place: None,
                    change_id: None,
                    result: None,
                };
            }
            // A saved list that can't be read is never written over: this
            // job only, and said so.
            let until = match until {
                GrantUntil::Always if r.is_damaged() => None,
                u => Some(u),
            };
            self.events.publish(Response::PapGrant {
                app_id: app_id.to_string(),
                rights: FIRST_USE_YES.bits(),
                until: until.unwrap_or(GrantUntil::Session),
                site: site.map(str::to_string),
            });
            until
        };
        let message = match until {
            Some(GrantUntil::Session) => format!("Okay, I'll read and use {name} for this job."),
            Some(GrantUntil::Always) => format!("Okay, I'll read and use {name} from now on."),
            None => format!("Okay, I'll read and use {name} for this job. {NOT_KEPT}"),
        };
        Response::Done {
            message,
            place: None,
            change_id: None,
            result: None,
        }
    }

    /// Asks about each app, then each site, the session saw with no answer
    /// yet (once each).
    fn ask_rights(&self, sid: u64, rights: &Arc<Mutex<PapRights>>) {
        let (asks, site_asks) = {
            let mut r = rights.lock().unwrap_or_else(|e| e.into_inner());
            (r.take_asks(), r.take_site_asks())
        };
        let apps = asks.into_iter().map(|app_id| {
            let name = app_name(&app_id);
            let summary = question_summary(&name);
            let details = question_details(&name);
            (app_id, name, None, summary, details)
        });
        // A site is named as its browser reported it, never by the page.
        let sites = site_asks.into_iter().filter_map(|ask| {
            let site = pap_tree::Site::parse(&ask.site)?;
            let name = site.shown_host();
            let summary = site_question_summary(&name);
            Some((
                ask.browser,
                name,
                Some(ask.site),
                summary,
                site_question_details(),
            ))
        });
        for (app_id, name, site, summary, details) in apps.chain(sites) {
            let question = PendingQuestion {
                id: Uuid::new_v4(),
                summary,
                details: vec![details],
                approve_label: Some(THIS_TIME.into()),
                place: None,
            };
            self.questions.add(
                question.clone(),
                Question::Rights {
                    sid,
                    app_id,
                    name,
                    rights: rights.clone(),
                    site,
                },
                self.clock.now(),
            );
            // Before the question itself: the dock then offers the three
            // answers ("This time", "Always", "No").
            self.events.publish(Response::PapAsk {
                id: question.id,
                always_label: ALWAYS.into(),
                decline_label: NO.into(),
            });
            self.publish_question(&question);
        }
    }

    pub fn decline(&self, id: Uuid) -> Option<Response> {
        let (_, what) = self.questions.take(id, self.clock.now())?;
        self.events.publish(Response::QuestionClosed {
            id,
            how: Settled::Declined,
        });
        if let Question::Click { answers, .. } = &what {
            let _ = answers.send(Answer::No);
            return Some(Response::Done {
                message: "Okay, I'll skip that.".into(),
                place: None,
                change_id: None,
                result: None,
            });
        }
        // "No": the app is hidden whole for the rest of the session; a
        // site's pages are closed.
        if let Question::Rights {
            app_id,
            name,
            rights,
            site,
            ..
        } = &what
        {
            let mut r = rights.lock().unwrap_or_else(|e| e.into_inner());
            let given = match site {
                Some(site) => r.grant_site(site, FIRST_USE_NO),
                None => r.grant(app_id, FIRST_USE_NO),
            };
            if !given {
                return Some(Response::Done {
                    message: JOB_ENDED.into(),
                    place: None,
                    change_id: None,
                    result: None,
                });
            }
            return Some(Response::Done {
                message: format!("Okay, I won't read or use {name}."),
                place: None,
                change_id: None,
                result: None,
            });
        }
        Some(Response::Done {
            message: "Okay, I won't do that.".into(),
            place: None,
            change_id: None,
            result: None,
        })
    }

    fn helper(&self) -> Result<Arc<dyn InputHelper>, String> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        // A helper that may still hold a lesson's flag would refuse every
        // action and the person's Undo: a new one starts without it.
        if std::mem::take(&mut slot.lesson_stale) {
            slot.helper = None;
        }
        if slot.helper.is_none() {
            slot.helper = Some(self.factory.start()?);
        }
        slot.uses += 1;
        Ok(slot.helper.clone().expect("just set"))
    }

    /// Drops the helper `idle_close` after this use unless it is used again.
    fn schedule_idle_close(&self) {
        let uses = self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses;
        let (me, wait) = (self.me.clone(), self.idle_close);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(me) = me.upgrade() {
                let mut slot = me.slot.lock().unwrap_or_else(|e| e.into_inner());
                if slot.uses == uses {
                    slot.helper = None;
                }
            }
        });
    }

    /// One redacted, shrunk JPEG of the screen for the phone link. Nothing
    /// goes to a model, so it asks no question; it is refused whenever a look
    /// would be (screen access off, locked). It uses the same helper capture
    /// and the same redaction as a look, and the picture is never written to disk.
    pub async fn snapshot(&self) -> Response {
        if let Some(refusal) = self.gate() {
            return refusal;
        }
        let _one = self.busy.lock().await;
        let helper = match self.helper() {
            Ok(h) => h,
            Err(words) => return Self::refused(words),
        };
        // The "looking" dot shows while the picture is taken, unless a session
        // is running (its own bar is up, and must not be hidden here).
        let session = self.session_active();
        let mut told = false;
        let result = self.snapshot_with(&*helper, !session, &mut told).await;
        if told {
            self.trees_done(&*helper).await;
        }
        if !session {
            let _ = helper.bar(BarState::Hidden).await;
        }
        drop(helper);
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses += 1;
        self.schedule_idle_close();
        result
    }

    async fn snapshot_with(
        &self,
        helper: &dyn InputHelper,
        dot: bool,
        told: &mut bool,
    ) -> Response {
        use base64::Engine as _;
        if dot && let Err(e) = helper.bar(BarState::Looking).await {
            return helper_failure(e);
        }
        let rights = match self.picture_rights(helper, told).await {
            Ok(r) => r,
            Err(refusal) => return refusal,
        };
        let capture = match helper.capture(None).await {
            Ok(c) => c,
            Err(e) => return helper_failure(e),
        };
        let elements = match helper.elements().await {
            Ok(e) => e,
            Err(e) => return helper_failure(e),
        };
        let (_, hide) = rights.apply(elements);
        let img = redact_image(&capture, &hide, &rights.never_show);
        drop(capture);
        let Some((jpeg, width, height)) = img.as_ref().and_then(to_snapshot_jpeg) else {
            return Self::refused(CANT_HIDE);
        };
        Response::Snapshot {
            width,
            height,
            jpeg_base64: base64::engine::general_purpose::STANDARD.encode(jpeg),
        }
    }

    /// `pikko pap dump`: the merged desktop tree as JSON, redacted the way
    /// the model's own reads are (see [`dump_tree`]). It is refused whenever
    /// a look would be (screen access off, locked), asks nothing (nothing
    /// goes to a model or off this device) and leaves no trace in a running
    /// session: its answer carries its own strings (F5) and it reads into a
    /// mirror of its own. `window` keeps only windows with that title.
    pub async fn pap_dump(&self, window: Option<String>) -> Response {
        if let Some(refusal) = self.gate() {
            return refusal;
        }
        let _one = self.busy.lock().await;
        let helper = match self.helper() {
            Ok(h) => h,
            Err(words) => return Self::refused(words),
        };
        // The "looking" dot shows while the tree is read, unless a session
        // is running (its own bar is up, and must not be hidden here).
        let session = self.session_active();
        let result = self.dump_with(&*helper, window.as_deref(), !session).await;
        if !session {
            let _ = helper.bar(BarState::Hidden).await;
        }
        self.trees_done(&*helper).await;
        drop(helper);
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses += 1;
        self.schedule_idle_close();
        result
    }

    /// A read outside a session is over: the helper stops watching the
    /// apps' trees, unless a session needs them now.
    async fn trees_done(&self, helper: &dyn InputHelper) {
        if !self.session_active() {
            let _ = helper.pap_end().await;
        }
    }

    async fn dump_with(
        &self,
        helper: &dyn InputHelper,
        window: Option<&str>,
        dot: bool,
    ) -> Response {
        if dot && let Err(e) = helper.bar(BarState::Looking).await {
            return helper_failure(e);
        }
        let read = PapRead {
            keep: false,
            since: None,
            scope: PapScope::All,
            shape: self.session_pap().shape(),
        };
        let update = match helper.pap_read(read).await {
            Ok(u) => u,
            Err(HelperError::Failed(w)) if w == CANT_READ_TREES => {
                return Self::refused("I can't read what's on the screen on this computer yet.");
            }
            Err(e) => return helper_failure(e),
        };
        match dump_tree(&update, window, MAX_DUMP_BYTES) {
            Ok(json) => Response::PapDump { json },
            Err(DumpError::Unreadable) => Self::refused(CANT_READ_SCREEN),
            Err(DumpError::TooBig) => Self::refused(DUMP_TOO_BIG),
        }
    }

    /// The rights a picture or a read outside a session's own steps goes
    /// by: a running session's (a copy, so nothing it asks or reads
    /// changes), else the saved ones, read now. True when no session runs,
    /// so the helper is told this read's rights itself.
    fn picture_gate(&self) -> (PapRights, bool) {
        let running = self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|a| a.rights.clone());
        match running {
            Some(r) => (r.lock().unwrap_or_else(|e| e.into_inner()).clone(), false),
            None => (self.session_rights(), true),
        }
    }

    /// What a look or the phone's snapshot blacks out besides password
    /// boxes and the never-show list: what the apps' and sites' rights don't
    /// let be seen, as a session's screenshot step does (Tasks 24 and 44a).
    /// The tree is read and gated first; with no session running the helper
    /// is told the sites' and apps' rights before the picture (`told`: it
    /// is told the read is over after). A tree that can't be read: only the
    /// apps whose rights let them be seen show, as after a session's failed
    /// read (fail closed).
    async fn picture_rights(
        &self,
        helper: &dyn InputHelper,
        told: &mut bool,
    ) -> Result<PictureRights, Response> {
        let (mut rights, own) = self.picture_gate();
        let mut out = PictureRights {
            hide: Vec::new(),
            blackout: Vec::new(),
            never_show: self.never_show.clone(),
            unread: None,
        };
        if rights.is_open() {
            return Ok(out);
        }
        if own {
            *told = true;
            helper
                .pap_sites(rights.helper_sites())
                .await
                .map_err(helper_failure)?;
        }
        let read = PapRead {
            keep: false,
            since: None,
            scope: PapScope::All,
            shape: self.session_pap().shape(),
        };
        let tree = match helper.pap_read(read).await {
            Ok(u) => look_mirror(&u),
            Err(HelperError::Failed(_)) => None,
            Err(e) => return Err(helper_failure(e)),
        };
        let Some(m) = tree else {
            if own {
                helper
                    .pap_rights(std::collections::BTreeMap::new())
                    .await
                    .map_err(helper_failure)?;
            }
            out.unread = Some(rights);
            return Ok(out);
        };
        let gated = rights.gate_for(&m, true);
        if gated.cant_hide {
            return Err(Self::refused(CANT_HIDE));
        }
        if own {
            helper
                .pap_rights(gated.decided.clone())
                .await
                .map_err(helper_failure)?;
        }
        out.hide = hidden_elements(&gated.tree);
        out.hide.extend(blackout_elements(&gated.blackout));
        out.never_show = rights.never_show_with(&self.never_show, &gated.hidden);
        out.blackout = gated.blackout;
        Ok(out)
    }

    async fn do_look(&self, window: Option<String>, route: VisionRoute) -> Response {
        let _one = self.busy.lock().await;
        let helper = match self.helper() {
            Ok(h) => h,
            Err(words) => return Self::refused(words),
        };
        let result = match route.used {
            Used::Cloud => {
                let mut told = false;
                let r = self
                    .look_with(&*helper, window.as_deref(), &route, &mut told)
                    .await;
                if told {
                    self.trees_done(&*helper).await;
                }
                r
            }
            Used::Local => {
                let r = self
                    .look_on_device(&*helper, window.as_deref(), &route)
                    .await;
                self.trees_done(&*helper).await;
                r
            }
        };
        // The dot goes away on every path.
        let _ = helper.bar(BarState::Hidden).await;
        drop(helper);
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses += 1;
        self.schedule_idle_close();
        result
    }

    /// A look with "This device only" on (Task 38): the apps' trees, read
    /// as the text loop reads them, described by the on-device model. No
    /// picture is taken; `window` keeps only windows with that title.
    async fn look_on_device(
        &self,
        helper: &dyn InputHelper,
        window: Option<&str>,
        route: &VisionRoute,
    ) -> Response {
        if let Err(e) = helper.bar(BarState::Looking).await {
            return helper_failure(e);
        }
        let shape = self.session_pap().shape();
        // The apps' and sites' rights, as a session on the device reads by
        // them (Tasks 24 and 44a).
        let (mut rights, own) = self.picture_gate();
        if own
            && !rights.is_open()
            && let Err(e) = helper.pap_sites(rights.helper_sites()).await
        {
            return helper_failure(e);
        }
        let read = PapRead {
            keep: false,
            since: None,
            scope: PapScope::All,
            shape: shape.clone(),
        };
        let update = match helper.pap_read(read).await {
            Ok(u) => u,
            Err(HelperError::Failed(w)) if w == CANT_READ_TREES => {
                return Self::refused(CANT_READ_ON_DEVICE);
            }
            Err(e) => return helper_failure(e),
        };
        let Some(m) = look_mirror(&update) else {
            return Self::refused(CANT_READ_SCREEN);
        };
        let m = rights.gate_for(&m, false).tree;
        let m = match window {
            Some(title) => only_window(&m, title),
            None => m,
        };
        let outline = pap_tree::compact_outline(&m, &shape, &pap_tree::Refs::new(&m));
        match route.model.describe_outline(&outline).await {
            Ok(description) => Response::Looked {
                description,
                place: Some(Where::Device),
            },
            Err(e) => Response::Error {
                message: e.to_string(),
            },
        }
    }

    async fn look_with(
        &self,
        helper: &dyn InputHelper,
        window: Option<&str>,
        route: &VisionRoute,
        told: &mut bool,
    ) -> Response {
        if let Err(e) = helper.bar(BarState::Looking).await {
            return helper_failure(e);
        }
        let rights = match self.picture_rights(helper, told).await {
            Ok(r) => r,
            Err(refusal) => return refusal,
        };
        let capture = match helper.capture(window).await {
            Ok(c) => c,
            Err(e) => return helper_failure(e),
        };
        let elements = match helper.elements().await {
            Ok(e) => e,
            Err(e) => return helper_failure(e),
        };
        let (shown, hide) = rights.apply(elements);
        let png = redact(&capture, &hide, &rights.never_show);
        drop(capture);
        if png.is_empty() {
            return Self::refused(CANT_HIDE);
        }
        let outline = outline(&shown, &rights.never_show);
        let Some(_hold) = route.budget.hold_step(png.len()) else {
            return Self::refused(SPENT_WORDS);
        };
        let _cloud = self.events.cloud_use();
        match route.model.describe(&png, &outline).await {
            Ok(description) => Response::Looked {
                description,
                place: Some(Where::Cloud),
            },
            Err(e) => Response::Error {
                message: e.to_string(),
            },
        }
    }
}

/// What a look or a snapshot blacks out by the rights (see
/// [`ComputerService::picture_rights`]).
struct PictureRights {
    /// Secure stand-ins for the windows and parts to black out.
    hide: Vec<Element>,
    /// Those windows and parts: nothing in them is in the outline.
    blackout: Vec<pap_tree::RectI>,
    /// The never-show list with the apps not to be shown added.
    never_show: NeverShow,
    /// No tree was read: only the apps these rights let be seen show.
    unread: Option<PapRights>,
}

impl PictureRights {
    /// The helper's elements as `(shown, hide)`: those the outline may
    /// list, and every one with the black-outs for the picture (those of an
    /// app that may not be seen made secure).
    fn apply(&self, mut all: Vec<Element>) -> (Vec<Element>, Vec<Element>) {
        let seen = |e: &Element| {
            self.unread
                .as_ref()
                .is_none_or(|r| r.may_show_unread(&e.app_bundle))
        };
        let inside = |e: &Element| {
            let x = e.frame.x + e.frame.width / 2.0;
            let y = e.frame.y + e.frame.height / 2.0;
            self.blackout.iter().any(|b| {
                x >= f64::from(b.x)
                    && x < f64::from(b.x) + f64::from(b.w)
                    && y >= f64::from(b.y)
                    && y < f64::from(b.y) + f64::from(b.h)
            })
        };
        let shown = all
            .iter()
            .filter(|e| seen(e) && !inside(e))
            .cloned()
            .collect();
        for e in all.iter_mut() {
            if !seen(e) {
                e.secure = true;
            }
        }
        all.extend(self.hide.iter().cloned());
        (shown, all)
    }
}

/// `m` with only the windows titled `title` under the desktop (other
/// children of the desktop, such as Plutos's own panes, stay), as
/// [`dump_tree`] keeps them.
fn only_window(m: &Mirror, title: &str) -> Mirror {
    let root_id = m.root_id();
    let mut nodes: Vec<pap_tree::Node> = m.iter().cloned().collect();
    for n in nodes.iter_mut().filter(|n| n.id == root_id) {
        n.children.retain(|c| {
            m.node(*c)
                .is_none_or(|w| w.role != Role::Window || w.name == title)
        });
    }
    let mut out = Mirror::from_tree(m.seq(), root_id, nodes, m.focus());
    out.set_actions(m.actions().to_vec());
    out
}

/// The most a dump may be (the JSON text, in bytes).
pub const MAX_DUMP_BYTES: usize = 3 * 1024 * 1024;
/// What a dump over [`MAX_DUMP_BYTES`] says.
pub const DUMP_TOO_BIG: &str =
    "The screen is too big to print at once. Try one window: pikko pap dump --window TITLE";

/// Why [`dump_tree`] has no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpError {
    /// The answer isn't a whole, valid snapshot.
    Unreadable,
    /// The JSON would be over the cap.
    TooBig,
}

/// The app's own undo through the helper (Task 17a): `<namespace>.undo`
/// with the token, where the change was made ([`ComputerService::app_undo`]).
/// The helper is started if it is closed.
///
/// Not while a screen session runs ([`UndoError::NotNow`]): the invoke
/// names its window in a tree the helper keeps (the helper finds the node
/// only in a kept tree), so the undo's read is a keeping read, and a
/// keeping read can push out the tree a session's step was judged in.
#[async_trait]
impl AppUndo for ComputerService {
    async fn undo(&self, to: &ScreenToken) -> Result<(), UndoError> {
        if self.session_active() {
            return Err(UndoError::NotNow(APP_UNDO_BUSY.into()));
        }
        if let Some(refusal) = self.gate() {
            let words = match refusal {
                Response::Refused { message, .. } => message,
                _ => APP_UNDO_UNREACHABLE.into(),
            };
            return Err(UndoError::Unavailable(words));
        }
        let token = std::str::from_utf8(&to.token)
            .map_err(|_| UndoError::Unrecoverable(APP_UNDO_DAMAGED.into()))?;
        let helper = self.helper().map_err(UndoError::Unavailable)?;
        let answer = self.app_undo(&*helper, to, token).await;
        self.trees_done(&*helper).await;
        drop(helper);
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).uses += 1;
        self.schedule_idle_close();
        answer
    }
}

const APP_UNDO_UNREACHABLE: &str = "I can't reach the screen to ask the app.";
/// What an app undo says while a screen session runs.
pub const APP_UNDO_BUSY: &str =
    "I'm using the screen for a task right now. Undo this once the task is over.";
const APP_UNDO_DAMAGED: &str = "The app's undo note is damaged.";
const APP_UNDO_CLOSED: &str = "That app's window isn't open any more";
/// What an undo says when the app's window is open and offers no undo.
const APP_UNDO_NOT_OFFERED: &str = "That app's window can't take it back any more.";
/// What an undo says once the tab its change was made in is gone.
const APP_UNDO_TAB_CLOSED: &str = "That document isn't open any more.";
/// Added when every open document said no to a change made in a tab.
const APP_UNDO_NOT_THERE: &str = "The document may have been closed, or changed since.";
/// How long an undo looks for the page that made the change, and how often.
/// An app sends its tree a moment after a new helper starts, an Office
/// window one tab at a time.
const APP_UNDO_WAIT: Duration = Duration::from_secs(5);
const APP_UNDO_POLL: Duration = Duration::from_millis(200);

/// A place that offers `<namespace>.undo`: a window, or a tab of one.
struct UndoPlace {
    node: u64,
    /// The verb's index there: each page has its own, so it names the page.
    index: u32,
    risk: Risk,
    tab: Option<String>,
}

/// Every page in `m` that offers the undo `to` needs, in windows keyed
/// `to.window_key`: those in the tab the change was made in first, then front
/// to back. None when no such window is open.
fn undo_places(m: &Mirror, to: &ScreenToken) -> Option<Vec<UndoPlace>> {
    let verb = undo_verb(&to.namespace);
    let mut windows = m
        .root()?
        .children
        .iter()
        .filter_map(|c| m.node(*c))
        .filter(|n| n.role == Role::Window && n.key.as_ref() == Some(&to.window_key))
        .map(|n| n.id)
        .peekable();
    windows.peek()?;
    let mut places: Vec<UndoPlace> = Vec::new();
    let mut seen = HashSet::new();
    for window in windows {
        // Parents before children: a tab and the page in it offer the same
        // verb, and the page is asked once, at its tab.
        let mut stack = vec![window];
        while let Some(id) = stack.pop() {
            let Some(n) = m.node(id).filter(|_| seen.insert(id)) else {
                continue;
            };
            let offered = n.actions.iter().filter_map(|i| m.action(*i));
            for a in offered.filter(|a| a.id == verb) {
                if places.iter().any(|p| p.index == a.index) {
                    continue;
                }
                let path = path_to(m, id);
                places.push(UndoPlace {
                    node: id,
                    index: a.index,
                    risk: a.risk.max(node_risk(&a.id, &a.label, &path)),
                    tab: tab_key(&path).map(str::to_string),
                });
            }
            stack.extend(n.children.iter().rev());
        }
    }
    places.sort_by_key(|p| to.tab.is_some() && p.tab != to.tab);
    Some(places)
}

impl ComputerService {
    /// Asks the pages that offer `<namespace>.undo` to take back `token`'s
    /// change, one at a time, until one says it did.
    ///
    /// - Only the page that issued a token has it, so every other says no
    ///   (refused: nothing happened) and the next is asked. Any other answer
    ///   may mean it happened, so it is the last: never a second try.
    /// - A change made in a tab is asked for only while a tab of that number
    ///   is open: a page keeps its number for as long as it is open, so
    ///   without it the page is gone.
    /// - That tab (or, with none kept, the first page to offer the undo) is
    ///   looked for until [`APP_UNDO_WAIT`].
    /// - A page that wasn't asked at all is asked again with a new read,
    ///   until then too: its ids changed since the read (`Gone`), or the
    ///   helper refused before it sent anything (a busy app, a tab with
    ///   another name by now). Only [`APP_REFUSED`] is the page's own no.
    async fn app_undo(
        &self,
        helper: &dyn InputHelper,
        to: &ScreenToken,
        token: &str,
    ) -> Result<(), UndoError> {
        let pap = self.session_pap();
        let until = tokio::time::Instant::now() + APP_UNDO_WAIT;
        let mut asked = HashSet::new();
        loop {
            // A session may have started while this waited.
            if self.session_active() {
                return Err(UndoError::NotNow(APP_UNDO_BUSY.into()));
            }
            let read = PapRead {
                since: None,
                scope: PapScope::App(to.app.clone()),
                keep: true,
                shape: pap.shape(),
            };
            let update = helper
                .pap_read(read)
                .await
                .map_err(|e| UndoError::Unavailable(format!("{APP_UNDO_CLOSED} ({e}).")))?;
            let closed = || UndoError::Unavailable(format!("{APP_UNDO_CLOSED}."));
            let m = look_mirror(&update).ok_or_else(closed)?;
            let places = undo_places(&m, to).ok_or_else(closed)?;
            let there = match &to.tab {
                Some(_) => places.iter().any(|p| p.tab == to.tab),
                None => !places.is_empty(),
            };
            let mut not_asked: Option<String> = None;
            for p in places.iter().filter(|_| there) {
                if asked.contains(&p.index) {
                    continue;
                }
                let inv = PapInvoke {
                    node: Some(p.node),
                    action: undo_verb(&to.namespace),
                    params: serde_json::json!({ "token": token }),
                    change_id: Uuid::new_v4(),
                    pap_seq: m.seq(),
                    risk: p.risk,
                    wait_for: None,
                    timeout_ms: pap.invoke_timeout_ms,
                    press_unchecked: false,
                };
                let maybe = match helper.pap_invoke(inv).await {
                    Ok(PapInvokeOutcome::Done { .. }) => return Ok(()),
                    Ok(PapInvokeOutcome::Refused(w)) if w == APP_REFUSED => {
                        asked.insert(p.index);
                        continue;
                    }
                    Ok(PapInvokeOutcome::Refused(w)) => {
                        not_asked.get_or_insert(w);
                        continue;
                    }
                    Ok(PapInvokeOutcome::Gone) => {
                        not_asked.get_or_insert_with(|| CHANGED.into());
                        break;
                    }
                    Ok(PapInvokeOutcome::Failed(w) | PapInvokeOutcome::HandOver(w)) => w,
                    // Input can't carry a token: it wasn't taken back.
                    Ok(PapInvokeOutcome::FellBack(_)) => APP_UNDO_NO_ANSWER.into(),
                    Ok(PapInvokeOutcome::Paused) => APP_UNDO_PAUSED.into(),
                    Err(e) => e.to_string(),
                };
                return Err(cant_take_back(&maybe));
            }
            if there && not_asked.is_none() {
                return Err(cant_take_back(&match to.tab {
                    Some(_) => format!("{APP_REFUSED} {APP_UNDO_NOT_THERE}"),
                    None => APP_REFUSED.into(),
                }));
            }
            if tokio::time::Instant::now() >= until {
                return Err(match (not_asked, &to.tab) {
                    (Some(why), _) => cant_take_back(&why),
                    (None, Some(_)) => UndoError::Unavailable(APP_UNDO_TAB_CLOSED.into()),
                    (None, None) => UndoError::Unavailable(APP_UNDO_NOT_OFFERED.into()),
                });
            }
            tokio::time::sleep(APP_UNDO_POLL).await;
        }
    }
}

fn cant_take_back(why: &str) -> UndoError {
    UndoError::Failed(format!("The app couldn't take it back: {why}"))
}

const APP_UNDO_NO_ANSWER: &str = "The app didn't answer.";
const APP_UNDO_PAUSED: &str = "You were using the mouse or keyboard, so I didn't ask the app.";

/// The dump's text: the helper's tree, applied to a mirror of its own (so a
/// secure node has no value, as for the model), then
/// - nothing under a node the helper hid (`HIDDEN`: a never-show window, a
///   window it couldn't read, a system prompt), which keeps the helper's
///   name for it (empty for never-show);
/// - with `window`, only windows named so (other children of the desktop,
///   such as Plutos's own panes, stay);
///
/// then written as the debug JSON of `pap_schema::frame_to_json`, a list of
/// snapshot frames, at most `cap` bytes.
pub fn dump_tree(
    update: &PapUpdate,
    window: Option<&str>,
    cap: usize,
) -> Result<String, DumpError> {
    dump_tree_inner(update, window, cap).ok_or(DumpError::Unreadable)?
}

fn dump_tree_inner(
    update: &PapUpdate,
    window: Option<&str>,
    cap: usize,
) -> Option<Result<String, DumpError>> {
    use pap_schema::{Body, StringTable, decode_frame, encode_parts, frame_to_json};
    use pap_tree::{Mirror, States};
    if update.frames.is_empty() {
        return None;
    }
    let mut got = Mirror::new();
    let mut complete = false;
    for f in &update.frames {
        let frame = decode_frame(f, pap_schema::MAX_PART_BYTES).ok()?;
        complete = got.apply(&frame).ok()?.complete;
    }
    if !complete {
        return None;
    }
    let root_id = got.root_id();
    let mut nodes: Vec<pap_tree::Node> = got.iter().cloned().collect();
    for n in &mut nodes {
        if n.states.contains(States::HIDDEN) {
            n.children.clear();
        }
        if n.id == root_id
            && let Some(title) = window
        {
            n.children.retain(|c| {
                got.node(*c)
                    .is_none_or(|w| w.role != pap_tree::Role::Window || w.name == title)
            });
        }
    }
    let focus = got.focus();
    let mut shown = Mirror::from_tree(got.seq(), root_id, nodes, focus);
    shown.set_actions(got.actions().to_vec());
    let mut strings = StringTable::default();
    let parts = shown.to_snapshot(&mut strings);
    let frames = encode_parts(1, &parts);
    let mut table = StringTable::default();
    let mut out = Vec::new();
    for f in &frames {
        let frame = decode_frame(f, pap_schema::MAX_PART_BYTES).ok()?;
        if let Body::Snapshot(s) = &frame.body {
            table.extend(&s.new_strings).ok()?;
        }
        out.push(frame_to_json(&frame, &table));
    }
    let text = serde_json::to_string_pretty(&out).ok()?;
    Some(if text.len() > cap {
        Err(DumpError::TooBig)
    } else {
        Ok(text)
    })
}

fn helper_failure(e: HelperError) -> Response {
    match e {
        HelperError::PermissionMissing { which } => {
            ComputerService::refused(which.how_to_turn_on())
        }
        other => Response::Error {
            message: other.to_string(),
        },
    }
}

/// A session's state in words for clients.
fn view_of(session: &Session, estimate: &Option<String>, place: Where) -> SessionView {
    let (phase, text) = match session.state() {
        SessionState::Running => (SessionPhase::Running, session.report()),
        // A question is open: the bar and the pending list ask; the phase stays Running.
        SessionState::WaitingApproval { .. } => (SessionPhase::Running, session.report()),
        SessionState::Paused { .. } => (SessionPhase::Paused, session.report()),
        SessionState::HandedOver { reason } => (
            SessionPhase::HandedOver,
            format!("This needs you: {reason}"),
        ),
        SessionState::Done { .. } => (SessionPhase::Done, session.report()),
        SessionState::GaveUp { .. } => (SessionPhase::GaveUp, session.report()),
        SessionState::Stopped => (SessionPhase::Stopped, session.report()),
        SessionState::LimitReached { .. } => (SessionPhase::LimitReached, session.report()),
    };
    SessionView {
        phase,
        text,
        step: session.step_count(),
        place: Some(place),
        estimate: estimate.clone(),
    }
}

/// Wraps the helper so the driver can read the bar's Pause and Stop between
/// model calls without the session losing the Pause and Resume it reads itself.
///
/// The helper takes one call at a time. The driver polls while the session's
/// step is parked, and the session is not run while a poll waits; so a poll
/// must never wait for a call the session has in flight. `in_call` counts the
/// session's calls: a poll that finds one skips (the session reads the same
/// events itself, and the next tick polls again).
struct Tee {
    inner: Arc<dyn InputHelper>,
    held: Mutex<Vec<HelperEvent>>,
    in_call: AtomicUsize,
    /// Set when any call found the helper gone: it died under the session.
    gone: AtomicBool,
}

/// Marks one of the session's helper calls as in flight, until dropped.
struct InCall<'a>(&'a AtomicUsize);

impl<'a> InCall<'a> {
    fn enter(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Self(n)
    }
}

impl Drop for InCall<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Tee {
    fn new(inner: Arc<dyn InputHelper>) -> Self {
        Self {
            inner,
            held: Mutex::new(Vec::new()),
            in_call: AtomicUsize::new(0),
            gone: AtomicBool::new(false),
        }
    }

    /// The helper hung up or was killed during this session.
    fn gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    /// Passes `r` on, remembering that the helper is gone.
    fn note<T>(&self, r: Result<T, HelperError>) -> Result<T, HelperError> {
        if matches!(r, Err(HelperError::Unreachable)) {
            self.gone.store(true, Ordering::SeqCst);
        }
        r
    }

    fn call(&self) -> InCall<'_> {
        InCall::enter(&self.in_call)
    }

    /// Reads the helper's events now. True if one was Stop; the rest are held
    /// for the session's next read. Skips (false) while the session has a call
    /// in flight.
    async fn poll_stop(&self) -> bool {
        if self.in_call.load(Ordering::SeqCst) > 0 {
            return false;
        }
        let Ok(events) = self.note(self.inner.events().await) else {
            return false;
        };
        let mut stop = false;
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        for e in events {
            if e == HelperEvent::Stop {
                stop = true;
            }
            held.push(e);
        }
        stop
    }
}

#[async_trait]
impl InputHelper for Tee {
    async fn screens(&self) -> Result<Vec<Rect>, HelperError> {
        let _call = self.call();
        self.note(self.inner.screens().await)
    }
    async fn capture(&self, window: Option<&str>) -> Result<Capture, HelperError> {
        let _call = self.call();
        self.note(self.inner.capture(window).await)
    }
    async fn elements(&self) -> Result<Vec<Element>, HelperError> {
        let _call = self.call();
        self.note(self.inner.elements().await)
    }
    async fn element_at(&self, p: Point) -> Result<Option<Element>, HelperError> {
        let _call = self.call();
        self.note(self.inner.element_at(p).await)
    }
    async fn focused(&self) -> Result<Option<Element>, HelperError> {
        let _call = self.call();
        self.note(self.inner.focused().await)
    }
    async fn perform(&self, a: &ComputerAction) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.perform(a).await)
    }
    async fn perform_seen(
        &self,
        a: &ComputerAction,
        pap_seq: Option<u64>,
    ) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.perform_seen(a, pap_seq).await)
    }
    async fn user_active_since(&self, t: Instant) -> Result<bool, HelperError> {
        let _call = self.call();
        self.note(self.inner.user_active_since(t).await)
    }
    async fn bar(&self, state: BarState) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.bar(state).await)
    }
    async fn events(&self) -> Result<Vec<HelperEvent>, HelperError> {
        let _call = self.call();
        let mut out = std::mem::take(&mut *self.held.lock().unwrap_or_else(|e| e.into_inner()));
        out.extend(self.note(self.inner.events().await)?);
        Ok(out)
    }
    async fn shared(&self) -> Result<bool, HelperError> {
        let _call = self.call();
        self.note(self.inner.shared().await)
    }
    async fn allow_shared(&self, allow: bool) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.allow_shared(allow).await)
    }
    async fn pap_read(&self, req: PapRead) -> Result<PapUpdate, HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_read(req).await)
    }
    async fn pap_read_lasting(
        &self,
        req: PapRead,
        strings: pap_schema::StringTable,
    ) -> Result<(PapUpdate, pap_schema::StringTable), HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_read_lasting(req, strings).await)
    }
    async fn pap_end(&self) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_end().await)
    }
    async fn pap_config(&self, c: PapConfig) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_config(c).await)
    }
    async fn pap_rights(
        &self,
        rights: std::collections::BTreeMap<String, u8>,
    ) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_rights(rights).await)
    }
    async fn pap_sites(
        &self,
        sites: std::collections::BTreeMap<String, u8>,
    ) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_sites(sites).await)
    }
    async fn pap_invoke(&self, inv: PapInvoke) -> Result<PapInvokeOutcome, HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_invoke(inv).await)
    }
    async fn pap_files(&self, q: PapFilesQuery) -> Result<PapFiles, HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_files(q).await)
    }
    async fn pap_wait(
        &self,
        cond: &str,
        timeout: Duration,
    ) -> Result<pap_tree::WaitOutcome, HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_wait(cond, timeout).await)
    }
    async fn pap_teach(&self, marks: Vec<Mark>) -> Result<(), HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_teach(marks).await)
    }
    async fn pap_canvas(&self, node: u64) -> Result<Capture, HelperError> {
        let _call = self.call();
        self.note(self.inner.pap_canvas(node).await)
    }
}
