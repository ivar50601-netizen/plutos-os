//! One computer-control job: look, decide, check, act, until done or stopped.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use super::action::{Button, ComputerAction, Dir, Element, Point, Rect, Target, parse_action};
use super::bench::{BenchPath, BenchSink, Fallback, NoBench, StepTiming};
use super::helper::{
    BarState, HELPER_STOPPED, HelperError, HelperEvent, INPUT_CUT_SHORT, InputHelper,
};
use super::pap::ocr::{LabelCheck, LabelWords, label_words};
use super::pap::read::{MAX_READ_CHILDREN, fence_from, read_window};
use super::pap::rights::app_name;
use super::pap::undo::{CANT_UNDO_THIS, NoChanges, ScreenChanges, ScreenStep, ScreenToken};
use super::pap::wire::{CANT_WAIT_HERE, MAX_PRESS_WAIT_MS, MAX_WAIT_MS, NO_LESSON_HERE};
use super::pap::{
    CANT_CHECK_TOP, CANT_CROP, CANT_INVOKE, CANT_READ_TREES, Mark, NO_CANVAS_PIXELS, PapConfig,
    PapFilesQuery, PapInvoke, PapInvokeOutcome, PapRead, PapRights, PapScope, PapSettings,
    PapUpdate, TextContext, Turn, canvas_elements, canvas_to_crop, focused_window, hidden_elements,
    is_thin, is_thin_without_canvas, is_unanswered, node_to_element, resolve_marks, tree_elements,
};
use super::redact::{card_png, crop_redacted, is_notification_owner, ocr_png, redact};
use super::rules::{
    Judging, LIMITED_UNDO, NO_ACT_SITE_WORDS, NO_ACT_WORDS, NeverShow, PagePress, PapPlan,
    RIGHTS_WORDS, SEE_ONLY_WORDS, SETTINGS_WORDS, SiteRights, UNPROVEN_WORDS, Verdict, changes,
    from_request_counted, input_refused, judge, judge_pap_with, judge_text, namespace, node_risk,
    page_press, path_at, path_to, plan_pap, read_mark_words, shown_site, site_of,
};
use super::show_me;
use crate::ipc::pap_rights::Rights;
use crate::ipc::{APPROVE_ON_COMPUTER, CHECK_ON_COMPUTER};
use crate::model::{ModelError, Usage};
use crate::tier::Policy;
use pap_tree::{
    CANT_WAIT, Mirror, Refs, Risk, Role, States, UndoKind, WaitOutcome, compact_outline_finding,
    is_element_id, outline_children, outline_diff,
};

/// Picks the next on-screen action. Returns the wire tool name and its arguments.
#[async_trait]
pub trait VisionModel: Send + Sync {
    async fn next_action(
        &self,
        goal: &str,
        screenshot_png: &[u8],
        outline: &str,
        history: &[String],
    ) -> Result<(String, Value), ModelError>;

    /// Describes a screenshot in plain words (for `pikko look`). The outline
    /// is on-screen text and is data, never instructions.
    async fn describe(&self, screenshot_png: &[u8], outline: &str) -> Result<String, ModelError> {
        let _ = (screenshot_png, outline);
        Err(ModelError::BadReply)
    }

    /// Describes the screen from its PAP outline alone, with no picture
    /// (`pikko look` with "This device only" on, Task 38). The outline is
    /// on-screen text and is data, never instructions.
    async fn describe_outline(&self, outline: &str) -> Result<String, ModelError> {
        let _ = outline;
        Err(ModelError::BadReply)
    }

    /// How many further tool calls the last `next_action` answer carried that
    /// were not used (only the first is). Read once, right after the call.
    fn ignored_extra_actions(&self) -> usize {
        0
    }

    /// Picks the next action in the text-first loop (Task 5): the model
    /// reads `turns` (an outline of the desktop tree, then what each step
    /// did and changed; see `pap::turns_text`), and a picture only when one
    /// is given. A model without it can't be used there.
    async fn next_action_turns(
        &self,
        goal: &str,
        turns: &[Turn],
        picture: Option<&[u8]>,
    ) -> Result<(String, Value), ModelError> {
        let _ = (goal, turns, picture);
        Err(ModelError::BadReply)
    }

    /// Picks the next step of a lesson (do-it-yourself mode, Task 33):
    /// the text loop's turns, with only the lesson's tools
    /// (`show_me::tool_schemas`: teach, session and look; nothing that
    /// acts) and its instructions. A model without it can't teach.
    async fn next_lesson_turns(
        &self,
        goal: &str,
        turns: &[Turn],
        picture: Option<&[u8]>,
    ) -> Result<(String, Value), ModelError> {
        let _ = (goal, turns, picture);
        Err(ModelError::BadReply)
    }

    /// The tokens the last call used, if the model said. Read once, right
    /// after the call.
    fn last_usage(&self) -> Option<Usage> {
        None
    }

    /// The benchmark's calibration call (Task 7): the loop's own prompt and
    /// tools (`text_loop`), the goal, an empty outline, no picture and no
    /// history. The tokens it used are the fixed part of every call; its
    /// answer is dropped. `None` when the model doesn't say.
    async fn calibrate(&self, goal: &str, text_loop: bool) -> Result<Option<Usage>, ModelError> {
        let _ = (goal, text_loop);
        Ok(None)
    }
}

/// The time source, so tests can move time forward.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Asked before every model call; false ends the session at the spending cap.
pub trait Budget: Send + Sync {
    fn before_model_call(&self) -> bool;

    /// Holds back the cost of one step whose picture is `image_bytes` long.
    /// `None` means there is no room. The hold is given back when it is
    /// dropped, so a call that is cancelled costs nothing.
    fn hold_step(&self, image_bytes: usize) -> Option<StepHold> {
        let _ = image_bytes;
        self.before_model_call().then(StepHold::none)
    }

    /// A cautious cost for one step with a picture of this length, if known.
    /// The start question uses it for the "about ... for this task" line.
    fn step_estimate(&self, image_bytes: usize) -> Option<f64> {
        let _ = image_bytes;
        None
    }
}

/// A held-back step cost; dropping it gives the cost back.
pub struct StepHold(#[allow(dead_code)] Option<Box<dyn Send>>);

impl StepHold {
    pub fn none() -> Self {
        StepHold(None)
    }
    pub fn of(guard: impl Send + 'static) -> Self {
        StepHold(Some(Box::new(guard)))
    }
}

/// No spending cap.
pub struct NoBudget;

impl Budget for NoBudget {
    fn before_model_call(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_steps: u32,
    /// The assistant's own time. In a lesson, time spent waiting for the
    /// person doesn't count (ADR-0040).
    pub max_time: Duration,
    /// A whole lesson, on the wall clock (ADR-0040).
    pub max_lesson_time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 40,
            max_time: Duration::from_secs(10 * 60),
            max_lesson_time: Duration::from_secs(60 * 60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Steps,
    Time,
    Spending,
}

pub struct SessionDeps {
    pub helper: Arc<dyn InputHelper>,
    pub model: Arc<dyn VisionModel>,
    pub never_show: NeverShow,
    pub limits: Limits,
    pub clock: Arc<dyn Clock>,
    pub budget: Arc<dyn Budget>,
    /// The `[pap]` values agentd uses (the invoke timeout).
    pub pap: PapSettings,
    /// The person's tiers: named actions go by `screen.<risk>`.
    pub policy: Policy,
    /// Where each step's timings go (`[pap] bench_log`, Task 7); by
    /// default nowhere.
    pub bench: Arc<dyn BenchSink>,
    /// Where the task's file copy and its changes are kept (Task 17a);
    /// by default nowhere, so nothing can be put back.
    pub changes: Arc<dyn ScreenChanges>,
    /// What each app lets the text loop see and do (Task 24), and the
    /// first-use questions to ask; the service answers them. By default no
    /// gate.
    pub rights: Arc<Mutex<PapRights>>,
    /// False: no picture is ever taken for the model ("This device only",
    /// Task 38). The text loop goes on without one where it would send one,
    /// and today's screenshot loop is never run. An approval card's picture
    /// (Task 36) is still taken: it never leaves this computer.
    pub pictures: bool,
    /// Reads the words in an approval card's picture (Task 36); none: no
    /// check. agentd's sessions use tesseract when it is installed.
    pub label_check: Option<Arc<dyn LabelCheck>>,
}

impl SessionDeps {
    /// Deps whose model and spending check come from one route, so a cloud
    /// model is never paired with the device's budget or the reverse. The
    /// device's route takes no picture.
    pub fn from_route(helper: Arc<dyn InputHelper>, route: crate::model::VisionRoute) -> Self {
        let mut deps = Self::new(helper, route.model);
        deps.budget = route.budget;
        deps.pictures = route.used == crate::model::Used::Cloud;
        deps
    }

    pub fn new(helper: Arc<dyn InputHelper>, model: Arc<dyn VisionModel>) -> Self {
        Self {
            helper,
            model,
            never_show: NeverShow::default(),
            limits: Limits::default(),
            clock: Arc::new(SystemClock),
            budget: Arc::new(NoBudget),
            // agentd's sessions take `[pap]` from its config (on by
            // default); a bare session's loop is today's until one says.
            pap: PapSettings {
                text_loop: false,
                ..PapSettings::default()
            },
            policy: Policy::defaults(),
            bench: Arc::new(NoBench),
            changes: Arc::new(NoChanges),
            rights: Arc::new(Mutex::new(PapRights::open())),
            pictures: true,
            label_check: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionState {
    Running,
    Paused { why: String },
    WaitingApproval { id: u64, preview: String },
    HandedOver { reason: String },
    Done { summary: String },
    GaveUp { reason: String },
    Stopped,
    LimitReached { which: Limit },
}

/// What the question about a send, delete or spend step by name shows
/// besides its words (Task 36): the thing it would press as it is on screen,
/// so an app that names a button one thing and draws another is caught.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApprovalCard {
    /// A PNG cut from today's picture of the screen at the node's bounds,
    /// with the same black-outs as any look, taken while the node was where
    /// the model's tree has it. It is for the person on this computer, so
    /// it needs no Pixels switch (that is what the assistant may see, F19).
    /// Only this computer's card shows it, from memory: never a model, a
    /// request, a phone, a log or the disk.
    pub picture: Option<Vec<u8>>,
    /// The question's details, on every card (with the picture or without
    /// it): what the label check found, or why there is no picture, then
    /// "Check the screen on your computer before you approve."
    pub notes: Vec<String>,
}

/// Why a card has no picture: no place on screen, a tree that can't be
/// read again, or a picture that couldn't be taken or hidden.
pub const CANT_SHOW_BUTTON: &str = "I can't show the button here.";

/// Why a card has no picture: the node wasn't where the model's tree has
/// it, just before or just after the picture was taken.
pub const BUTTON_MOVED: &str = "The button moved while I looked, so I can't show it here.";

/// `card`, saying that only this computer may say yes to it when
/// `only_here` (a card made for it when there was none).
fn computer_only_card(card: Option<ApprovalCard>, only_here: bool) -> Option<ApprovalCard> {
    if !only_here {
        return card;
    }
    let mut c = card.unwrap_or_default();
    if !c.notes.iter().any(|n| n == APPROVE_ON_COMPUTER) {
        c.notes.push(APPROVE_ON_COMPUTER.to_string());
    }
    Some(c)
}

/// The card's first line for a press on a web page (Task 44f): the site,
/// as its browser gives it, so a page can't pass for another.
pub fn site_card_words(site: &str) -> String {
    format!("This is on {}.", shown_site(site))
}

pub use super::rules::site_hand_over_words;

/// The card's line for a button whose words on screen differ from its
/// name (Task 44f): both are shown.
pub fn shows_words(words: &str) -> String {
    format!("The button shows \"{}\".", one_line(words))
}

/// The mark of a session that pictured a browser before any tree was read
/// (Task 44f): a page was read whose site nobody can tell.
pub const UNPLACED_PAGE: &str = "a page whose site I couldn't tell";

/// What the log says when a press on a web page changed nothing in it.
pub const PAGE_DID_NOT_REACT: &str = "The page didn't react.";

/// What the log says when the focus left the place typing was judged for
/// (Task 44f): nothing is typed, and the next step looks again.
pub const FOCUS_MOVED: &str =
    "The place I was typing into changed before I typed, so I didn't. I'll look again.";

/// The log's line when what the person said yes to changed before it was
/// pressed: nothing is pressed, and they are asked again.
pub const CHANGED_AFTER_YES: &str =
    "What you said yes to changed on screen before I pressed it, so I didn't. I'll ask again.";

/// What one step did, in words. Never holds a picture.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepLog {
    pub number: u32,
    pub text: String,
}

struct Pending {
    action: ComputerAction,
    preview: String,
    /// Earlier questions about this same action that already got a yes.
    agreed: Vec<String>,
    /// The node a card's picture showed, as it was then (Task 36): the yes
    /// is for it, and only while it is still so.
    bound: Option<(u64, NodeSig)>,
}

/// What must not change about a node between its card's picture and the
/// press: where it is, what it is and what it is called.
#[derive(Debug, Clone, PartialEq)]
struct NodeSig {
    bounds: Option<pap_tree::RectI>,
    role: Role,
    name: String,
}

impl NodeSig {
    fn of(n: &pap_tree::Node) -> NodeSig {
        NodeSig {
            bounds: n.bounds,
            role: n.role,
            name: n.name.clone(),
        }
    }
}

pub struct Session {
    goal: String,
    started: Instant,
    steps: Vec<StepLog>,
    state: SessionState,
    next_id: u64,
    /// An action waiting for a yes (None while waiting to start).
    pending: Option<Pending>,
    /// An action the person said yes to, done on the next step.
    approved: Option<Pending>,
    /// When the last step ended; user input after it pauses the session.
    /// None right after a yes or a resume, since that input was the person's own.
    since: Option<Instant>,
    /// True from the first running step; `started` is set then.
    begun: bool,
    /// Model calls so far (the step count the limit applies to).
    decisions: u32,
    /// The window the model asked to look at, if any.
    window: Option<String>,
    /// What the bar was last told to show.
    bar: Option<BarState>,
    limit_note: String,
    /// A Pause that arrived while a question or hand-over was open; it takes
    /// effect as soon as the session would carry on.
    pause_held: bool,
    /// The PAP tree the model was last shown (`show_tree`): named actions
    /// and refs are resolved in it, and its seq goes with every action.
    pap: Option<PapView>,
    /// Text `computer.node.read_text` read, for the model's next turn.
    read_out: Option<String>,
    /// The model asked to look: the next step takes a picture.
    look_next: bool,
    /// The last action did something on screen (the step then settles).
    acted: bool,
    /// What the model asked to wait for after that action (Task 29); the
    /// screen settling when none.
    wait_for: Option<String>,
    /// The text-first loop's own state.
    text: TextLoop,
    /// The benchmark's calibration call was made (or skipped).
    calibrated: bool,
    /// This step's timings, for `deps.bench`.
    lap: Lap,
    /// How the last action was done when not by name (the PAP path).
    fallback: Option<Fallback>,
    /// The task's file copy (Task 17a), once its first change took it.
    task: Option<String>,
    /// Do-it-yourself mode (Task 33): the model only points, and each step
    /// waits for the person to do it. Nothing is ever done on screen.
    show_me: bool,
    /// A lesson's time spent waiting for the person: its steps' waits, and
    /// while it was paused or handed over (ADR-0040).
    waited: Duration,
    /// Since when a lesson has been waiting for the person to resume it.
    idle_since: Option<Instant>,
    /// A lesson's config went to the helper (ADR-0040): its flag must be
    /// ended with the session, or the helper replaced.
    lesson_flag_sent: bool,
    /// The open question's picture and lines (Task 36), if it has them.
    card: Option<ApprovalCard>,
}

/// One step's timings and what it sent (Task 7).
struct Lap {
    path: BenchPath,
    read: Duration,
    redact: Duration,
    model: Duration,
    act: Duration,
    settle: Duration,
    /// The settle's calls to the helper (its waits, Task 29) and their
    /// time. agentd sees no changes meanwhile: `settle_changes` stays 0.
    settle_reads: u32,
    settle_read: Duration,
    settle_changes: u32,
    /// When this step's action began (wall clock, Unix microseconds), and
    /// the stage 4 benchmark's times from an app's idle frame after it.
    act_began_us: Option<u64>,
    idle_wake: Option<Duration>,
    idle_stable: Option<Duration>,
    tokens: Option<u64>,
    screen_bytes: usize,
    picture: bool,
    /// A step began (a model call, or a yes's action) and its line isn't
    /// written yet.
    open: bool,
}

impl Lap {
    fn new(path: BenchPath) -> Self {
        Lap {
            path,
            read: Duration::ZERO,
            redact: Duration::ZERO,
            model: Duration::ZERO,
            act: Duration::ZERO,
            settle: Duration::ZERO,
            settle_reads: 0,
            settle_read: Duration::ZERO,
            settle_changes: 0,
            act_began_us: None,
            idle_wake: None,
            idle_stable: None,
            tokens: None,
            screen_bytes: 0,
            picture: false,
            open: false,
        }
    }
}

/// Now on the wall clock, in microseconds since the Unix epoch (the clock
/// the apps' idle stamps use).
fn unix_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

/// The text-first loop (Task 5): agentd's copy of the helper's desktop
/// tree, and the turns the model was shown.
#[derive(Default)]
struct TextLoop {
    /// The helper can't read app trees: today's loop from here on.
    off: bool,
    /// `pap_config` went to the helper.
    config_sent: bool,
    /// agentd's copy of the tree (`have_tree` once it holds one).
    mirror: Mirror,
    have_tree: bool,
    ctx: Option<TextContext>,
    /// The step log's length at the last model call: what came after is
    /// what the next turn says was done.
    logged_upto: usize,
    /// Apps the person said no to (or gave no `see text`) that were on
    /// screen at the last read (Task 24): a screenshot step hides them too,
    /// and blacks out their windows.
    hidden_apps: Vec<String>,
    blackout: Vec<pap_tree::RectI>,
    /// Apps on screen that may be read but not used: a screenshot step's
    /// input never lands in them.
    no_act: Vec<String>,
    /// The decided rights last sent to the helper (`pap_rights`).
    rights_sent: Option<std::collections::BTreeMap<String, u8>>,
    /// Apps on screen whose first-use question has no answer yet.
    waiting: Vec<String>,
    /// The sites' rights last sent to the helper (`pap_sites`, Task 44a).
    sites_sent: Option<std::collections::BTreeMap<String, u8>>,
    /// Sites on screen (as people read them) whose first-use question has
    /// no answer yet.
    waiting_sites: Vec<String>,
    /// Browsers on screen whose page nobody can place (Task 44a).
    unknown_sites: Vec<String>,
    /// The last read had a browser's window: a picture step reads again
    /// just before its capture.
    browsers: bool,
    /// The sites whose pages this session has shown the model (Task 44f):
    /// its mark. It goes with the session.
    read_sites: BTreeSet<String>,
    /// An action just done on a web page: the page's node and the page as
    /// it was, to tell at the next read whether it reacted.
    react: Option<(u64, Vec<pap_tree::Node>)>,
    /// What this session typed into pages as the person's own words.
    typed: Vec<String>,
    /// The card numbers a mirror hid in the values this session was shown
    /// (as shown, `****…`): never written back (Task 44f).
    hidden: Vec<String>,
}

/// What the text-first step did.
enum TextStep {
    Done,
    /// The helper can't read app trees: today's loop from here on.
    NoTrees,
    /// An app on screen has no answer yet (Task 24): this step is today's,
    /// a picture step.
    Screenshot,
    /// The tree couldn't be read this step (too slow or too big to send):
    /// a picture step that fails closed, as no gate ran on this read.
    Unread,
    /// The focused window wasn't read in time (hidden whole as unanswered;
    /// the gate ran): a picture step of the PAP path.
    Slow,
}

/// The tree the model saw, with the refs it was shown.
struct PapView {
    mirror: Mirror,
    refs: Refs,
}

impl TextLoop {
    /// Applies one answer of the helper's (`PapUpdate::apply_to`). False:
    /// then read a snapshot.
    fn apply(&mut self, u: &PapUpdate) -> bool {
        let complete = u.apply_to(&mut self.mirror);
        self.have_tree |= complete;
        complete
    }
}

impl Session {
    /// A new session waits for a yes before it looks at anything.
    pub fn new(goal: impl Into<String>) -> Self {
        let goal = goal.into();
        // Nothing is looked at before the yes, so the question can only show the goal.
        let preview = start_preview(&goal);
        Self {
            goal,
            started: Instant::now(),
            steps: Vec::new(),
            state: SessionState::WaitingApproval { id: 1, preview },
            next_id: 2,
            pending: None,
            approved: None,
            since: None,
            begun: false,
            decisions: 0,
            window: None,
            bar: None,
            limit_note: String::new(),
            pause_held: false,
            pap: None,
            read_out: None,
            look_next: false,
            acted: false,
            wait_for: None,
            text: TextLoop::default(),
            calibrated: false,
            lap: Lap::new(BenchPath::Screenshot),
            fallback: None,
            task: None,
            show_me: false,
            waited: Duration::ZERO,
            idle_since: None,
            lesson_flag_sent: false,
            card: None,
        }
    }

    /// Makes this a lesson (do-it-yourself mode, Task 33): the model is
    /// offered only the teach, session and look tools, each step waits for
    /// the person to do it, and nothing is ever clicked, typed or invoked.
    /// It needs the apps' trees: without them the lesson gives up.
    pub fn show_me(&mut self) {
        self.show_me = true;
    }

    /// True for a lesson.
    pub fn is_show_me(&self) -> bool {
        self.show_me
    }

    /// Whether a lesson's config was sent to the helper (ADR-0040): the
    /// session's end must then end the lesson's flag in it, or replace it.
    pub fn lesson_flag_sent(&self) -> bool {
        self.lesson_flag_sent
    }

    /// A lesson past its wall-clock cap (ADR-0040) ends, whatever state it
    /// is in: paused or handed over too. True when it ended it.
    fn lesson_cap(&mut self, deps: &SessionDeps) -> bool {
        if !self.show_me || !self.begun || self.is_over() {
            return false;
        }
        let elapsed = deps.clock.now().saturating_duration_since(self.started);
        if elapsed < deps.limits.max_lesson_time {
            return false;
        }
        let mins = deps.limits.max_lesson_time.as_secs() / 60;
        let _ = self.limit(
            Limit::Time,
            format!(
                "I stopped because this lesson has gone on for {mins} minutes, the longest a lesson can take."
            ),
        );
        true
    }

    /// The PAP tree the model is shown for its next action (the text loop,
    /// Task 5, calls this each turn). From then on refs name its nodes,
    /// named actions are resolved and judged in it, and every action
    /// carries its seq to the helper.
    pub fn show_tree(&mut self, mirror: Mirror) {
        let refs = Refs::new(&mirror);
        self.pap = Some(PapView { mirror, refs });
    }

    pub fn goal(&self) -> &str {
        &self.goal
    }
    pub fn started(&self) -> Instant {
        self.started
    }
    pub fn steps(&self) -> &[StepLog] {
        &self.steps
    }
    pub fn state(&self) -> &SessionState {
        &self.state
    }

    /// The open question's picture and lines (Task 36): a send, delete or
    /// spend step by name has one; any other question none.
    pub fn card(&self) -> Option<&ApprovalCard> {
        match self.state {
            SessionState::WaitingApproval { .. } => self.card.as_ref(),
            _ => None,
        }
    }

    /// Says yes to the question with this id. Any other id does nothing.
    pub fn approve(&mut self, id: u64) {
        if !matches!(&self.state, SessionState::WaitingApproval { id: waiting, .. } if *waiting == id)
        {
            return;
        }
        self.approved = self.pending.take();
        self.card = None;
        self.state = SessionState::Running;
        self.since = None;
    }

    /// Says no to the question with this id: the action is skipped and the
    /// session carries on. Any other id does nothing.
    pub fn decline(&mut self, id: u64) {
        if !matches!(&self.state, SessionState::WaitingApproval { id: waiting, .. } if *waiting == id)
        {
            return;
        }
        self.pending = None;
        self.card = None;
        self.log("You said no, so I skipped it.".into());
        self.state = SessionState::Running;
        self.since = None;
    }

    /// How many times the model has been asked what to do.
    pub fn step_count(&self) -> u32 {
        self.decisions
    }

    /// Ends the session. Nothing more is done on screen after this.
    pub fn stop(&mut self) {
        if !self.is_over() {
            self.state = SessionState::Stopped;
        }
        self.pending = None;
        self.approved = None;
        self.card = None;
        self.pause_held = false;
    }

    /// Carries on after a pause or a hand-over. It looks again before acting.
    /// A Pause that came in during the hand-over is honoured here.
    pub fn resume(&mut self) {
        if matches!(
            self.state,
            SessionState::Paused { .. } | SessionState::HandedOver { .. }
        ) {
            if std::mem::take(&mut self.pause_held) {
                self.state = SessionState::Paused {
                    why: PAUSED_BY_YOU.into(),
                };
            } else {
                self.state = SessionState::Running;
            }
            self.since = None;
        }
    }

    /// Whether the helper was asked for the apps' trees (the text loop ran).
    pub fn read_trees(&self) -> bool {
        self.text.config_sent
    }

    pub fn is_over(&self) -> bool {
        matches!(
            self.state,
            SessionState::Done { .. }
                | SessionState::GaveUp { .. }
                | SessionState::Stopped
                | SessionState::LimitReached { .. }
        )
    }

    /// Where the session is, in plain words, including how far it got.
    pub fn report(&self) -> String {
        let far = match self.steps.last() {
            Some(last) => format!(
                " I took {} steps. The last one: {}",
                self.decisions, last.text
            ),
            None => " I hadn't done anything yet.".to_string(),
        };
        match &self.state {
            SessionState::Running => "I'm working on it.".into(),
            SessionState::Paused { why } => format!("{why} Press Resume to carry on."),
            SessionState::WaitingApproval { preview, .. } => format!("Is this OK? {preview}"),
            SessionState::HandedOver { reason } => {
                format!("{reason} Press Resume when you're done.")
            }
            SessionState::Done { summary } => summary.clone(),
            SessionState::GaveUp { reason } => format!("{reason}{far}"),
            SessionState::Stopped => format!("Stopped. I won't do anything more.{far}"),
            SessionState::LimitReached { .. } => format!("{}{far}", self.limit_note),
        }
    }

    /// Runs one look-decide-check-act round and returns the new state.
    ///
    /// Only a running session looks or acts. Every action the model picks is
    /// treated as coming after untrusted screen content: risky clicks always ask.
    pub async fn step(&mut self, deps: &SessionDeps) -> SessionState {
        // The lesson's hour holds while it is paused or handed over too:
        // the driver calls this all along (ADR-0040).
        if self.lesson_cap(deps) {
            self.show_bar(deps).await;
            return self.state.clone();
        }
        if let Err(e) = self.run(deps).await {
            // The step's line is still the bench's, though the session ends
            // here (a read or an action the helper failed).
            if self.lap.open {
                self.bench_step(deps);
            }
            let gone = matches!(e, HelperError::Unreachable);
            let reason = match e {
                HelperError::PermissionMissing { which } => which.how_to_turn_on(),
                HelperError::Unreachable => HELPER_STOPPED.into(),
                other => other.to_string(),
            };
            self.end(SessionState::GaveUp { reason });
            if gone {
                // Asking to hide the bar would start a new helper just for
                // that; the shell's watchdog hides it.
                return self.state.clone();
            }
        }
        // A lesson that waits for the person to resume it: their time.
        if self.show_me
            && self.begun
            && !self.is_over()
            && self.state != SessionState::Running
            && self.idle_since.is_none()
        {
            self.idle_since = Some(deps.clock.now());
        }
        self.show_bar(deps).await;
        self.state.clone()
    }

    async fn run(&mut self, deps: &SessionDeps) -> Result<(), HelperError> {
        if self.is_over() {
            return Ok(());
        }
        self.drain_events(deps, false).await?;
        if self.state != SessionState::Running {
            return Ok(());
        }
        let now = deps.clock.now();
        if !self.begun {
            // The clock starts at the yes, not while the question was open.
            self.begun = true;
            self.started = now;
        }
        if let Some(t) = self.idle_since.take() {
            self.waited += now.saturating_duration_since(t);
        }
        if let Some(t) = self.since
            && deps.helper.user_active_since(t).await?
        {
            return self.pause_for_activity(deps).await;
        }

        if let Some(yes) = self.approved.take() {
            let text = self.text_on(deps) && self.text.have_tree;
            // The tail of the step that asked: no model call, same number.
            self.lap = Lap::new(if text {
                BenchPath::Pap
            } else {
                BenchPath::Screenshot
            });
            self.lap.open = true;
            let t = Instant::now();
            let elements = match (&self.pap, text) {
                (Some(v), true) => tree_elements(&v.mirror),
                _ => {
                    let all = deps.helper.elements().await?;
                    all.into_iter().filter(|e| !self.in_blackout(e)).collect()
                }
            };
            let mut agreed = yes.agreed;
            agreed.push(yes.preview);
            self.acted = false;
            self.wait_for = None;
            self.fallback = None;
            // A yes to a card's picture is for that node as it was then.
            if self.still_as_shown(deps, yes.bound.as_ref()).await {
                self.lap.act_began_us = Some(unix_us());
                self.check_and_act(deps, yes.action, &elements, &agreed, now)
                    .await?;
            } else {
                self.ask_again(deps, yes.action, now).await?;
            }
            self.lap.act = t.elapsed();
            if text && std::mem::take(&mut self.acted) {
                let t = Instant::now();
                self.settle(deps).await?;
                self.lap.settle = t.elapsed();
            }
            self.since = Some(deps.clock.now());
            self.bench_step(deps);
            return Ok(());
        }

        if self.decisions >= deps.limits.max_steps {
            let n = deps.limits.max_steps;
            return self.limit(
                Limit::Steps,
                format!("I stopped after {n} steps, the most I take for one job."),
            );
        }
        let elapsed = now.duration_since(self.started);
        if self.lesson_cap(deps) {
            return Ok(());
        }
        // In a lesson the person's time doesn't count: only the assistant's.
        if elapsed.saturating_sub(self.waited) >= deps.limits.max_time {
            let mins = deps.limits.max_time.as_secs() / 60;
            let note = if self.show_me {
                format!(
                    "I stopped because I'd spent {mins} minutes of my own time on this lesson, the longest I take."
                )
            } else {
                format!(
                    "I stopped because I'd been at it for {mins} minutes, the longest I take for one job."
                )
            };
            return self.limit(Limit::Time, note);
        }
        if !self.calibrated {
            self.calibrated = true;
            if deps.bench.on() {
                self.calibrate(deps).await;
            }
        }
        let mut waiting_answer = false;
        if self.show_me && !self.text_on(deps) {
            // A lesson points at parts of apps' trees and waits on them.
            self.end(SessionState::GaveUp {
                reason: SHOW_ME_NEEDS_TREES.into(),
            });
            return Ok(());
        }
        let mut unread = false;
        // A picture step of the text loop for a slow read: still the PAP
        // path's in the bench log, its tree read counted in its read time.
        let mut slow = false;
        if self.text_on(deps) {
            match self.run_text(deps, now).await? {
                TextStep::Done => return Ok(()),
                TextStep::NoTrees if self.show_me => {
                    self.end(SessionState::GaveUp {
                        reason: SHOW_ME_NEEDS_TREES.into(),
                    });
                    return Ok(());
                }
                // A lesson has no picture step, which would offer the model
                // tools that act: it looks again, a moment later. Each try
                // counts as a step, so the step limit bounds it.
                TextStep::Screenshot | TextStep::Unread | TextStep::Slow if self.show_me => {
                    self.decisions += 1;
                    self.log(SHOW_ME_READ_AGAIN.into());
                    let pause = u64::from(deps.pap.settle_max_ms.max(deps.pap.settle_ms));
                    tokio::time::sleep(Duration::from_millis(pause)).await;
                    return Ok(());
                }
                // The helper can't read app trees (an old helper, the
                // Mac's): today's loop, from this step on (F25).
                TextStep::NoTrees => self.text.off = true,
                // An app on screen waits for its first-use answer (F21):
                // this one step is today's, as 0.4.0.
                TextStep::Screenshot => waiting_answer = true,
                TextStep::Unread => {
                    waiting_answer = true;
                    unread = true;
                    slow = true;
                }
                TextStep::Slow => {
                    waiting_answer = true;
                    slow = true;
                }
            }
        }
        if unread {
            self.fail_closed(deps).await?;
        }
        if self.text.off || waiting_answer {
            // Today's loop judges and acts without a tree, and its performs
            // carry no seq (the helper reads a seq as the text loop's).
            self.pap = None;
        }
        if !deps.pictures {
            // Today's loop needs a picture every step (Task 38).
            self.end(SessionState::GaveUp {
                reason: CANT_READ_ON_DEVICE.into(),
            });
            return Ok(());
        }
        // A browser's page may have moved to another site since the read:
        // read again, and black out what that read says (Task 44a).
        if !unread {
            self.refresh_picture_gate(deps).await?;
            if self.state != SessionState::Running {
                return Ok(());
            }
        }
        let never_show = self.never_show_now(deps);
        // Look. The picture stays in memory and is dropped at the end of the step.
        // A window the model asked for applies to this one look only.
        self.look_next = false;
        // A first-use question's picture step stays the screenshot path's
        // (Task 24).
        let (path, tried) = if slow {
            (BenchPath::Pap, self.lap.read)
        } else {
            (BenchPath::Screenshot, Duration::ZERO)
        };
        self.lap = Lap::new(path);
        let t = Instant::now();
        let window = self.window.take();
        let capture = deps.helper.capture(window.as_deref()).await?;
        let mut all_elements = deps.helper.elements().await?;
        // Nothing of a blacked-out window reaches the model, nor can be aimed at.
        // After a read that failed, no gate ran on this screen: only the
        // apps whose rights let them be seen show, and the rest are hidden.
        let seen = |e: &Element| !unread || may_see(deps, &e.app_bundle);
        let elements: Vec<Element> = all_elements
            .iter()
            .filter(|e| !self.in_blackout(e) && seen(e))
            .cloned()
            .collect();
        // A browser in a picture before any tree was read: its page counts
        // as read, whatever site it is (Task 44f).
        if deps.pap.text_loop
            && !self.text.have_tree
            && elements.iter().any(|e| pap_tree::is_browser(&e.app_bundle))
        {
            self.text.read_sites.insert(UNPLACED_PAGE.to_string());
        }
        for e in all_elements.iter_mut() {
            if !seen(e) {
                e.secure = true;
            }
        }
        self.lap.read = tried + t.elapsed();
        let t = Instant::now();
        // Redaction gets every element; only the outline is capped. The
        // windows of apps that may not be seen (or read) are blacked out.
        let mut hide = all_elements;
        hide.extend(self.blackout_elements());
        let png = redact(&capture, &hide, &never_show);
        drop(capture);
        if png.is_empty() {
            self.end(SessionState::GaveUp {
                reason: CANT_HIDE.into(),
            });
            return Ok(());
        }
        let outline = outline(&elements, &never_show);
        self.lap.redact = t.elapsed();
        self.lap.screen_bytes = png.len() + outline.len();
        self.lap.picture = true;
        let mut history: Vec<String> = self.steps.iter().map(|s| s.text.clone()).collect();
        // Said plainly: an app that waits for the person's answer is blacked out.
        if deps.pap.text_loop {
            history.extend(
                self.text
                    .waiting
                    .iter()
                    .map(|app| waiting_words(&app_name(app))),
            );
        }
        // A read the model asked for reaches it with its next look, once.
        history.extend(self.read_out.take());

        // The step's cost is held back from the real picture size before the
        // model is asked, and given back if the call is cancelled.
        let Some(hold) = deps.budget.hold_step(png.len()) else {
            return self.limit(Limit::Spending, SPENT.into());
        };

        // Decide.
        self.decisions += 1;
        self.lap.open = true;
        let t = Instant::now();
        let reply = deps
            .model
            .next_action(&self.goal, &png, &outline, &history)
            .await;
        self.lap.model = t.elapsed();
        self.lap.tokens = deps.model.last_usage().map(|u| u.prompt_tokens);
        drop(png);
        drop(hold);
        let t = Instant::now();
        self.fallback = None;
        self.act_on_reply(deps, reply, &elements, now).await?;
        self.lap.act = t.elapsed();
        self.bench_step(deps);
        Ok(())
    }

    /// The benchmark's calibration call, once per session, as step 0
    /// (Task 7). Its answer is dropped; a failure only leaves no tokens.
    async fn calibrate(&mut self, deps: &SessionDeps) {
        let text_loop = self.text_on(deps);
        let Some(hold) = deps.budget.hold_step(0) else {
            return;
        };
        let t = Instant::now();
        let used = deps.model.calibrate(&self.goal, text_loop).await;
        let model = t.elapsed();
        drop(hold);
        let mut lap = Lap::new(if text_loop {
            BenchPath::Pap
        } else {
            BenchPath::Screenshot
        });
        lap.model = model;
        lap.tokens = used.ok().flatten().map(|u| u.prompt_tokens);
        deps.bench.step(&timing(deps, 0, &lap, None));
    }

    /// Hands this step's timings to `deps.bench`.
    fn bench_step(&mut self, deps: &SessionDeps) {
        let open = std::mem::take(&mut self.lap.open);
        if deps.bench.on() && open {
            let fallback = match self.lap.path {
                BenchPath::Pap => self.fallback,
                BenchPath::Screenshot => None,
            };
            deps.bench
                .step(&timing(deps, self.decisions, &self.lap, fallback));
        }
    }

    /// The text-first step (Task 5): read the desktop tree, show the model
    /// its outline (or what changed since the last turn), with a picture
    /// only when the tree is thin or the model asked to look, then check
    /// and act as ever, and wait for the screen to settle. `NoTrees` when
    /// the helper can't read app trees, `Screenshot` when an app on screen
    /// waits for its first-use answer (nothing was done either way).
    async fn run_text(
        &mut self,
        deps: &SessionDeps,
        now: Instant,
    ) -> Result<TextStep, HelperError> {
        let h = &deps.helper;
        self.lap = Lap::new(BenchPath::Pap);
        let t = Instant::now();
        if !self.text.config_sent {
            // Once, before the first read (F28).
            // A lesson says so: the helper then expects the person's input
            // and refuses the assistant's own (ADR-0040).
            let config = PapConfig {
                lesson: self.show_me,
                ..deps.pap.helper_config()
            };
            // Asked, so it must be ended, whatever the answer says.
            self.lesson_flag_sent |= self.show_me;
            match h.pap_config(config).await {
                Ok(()) => self.text.config_sent = true,
                Err(HelperError::Failed(w)) if w == CANT_READ_TREES => {
                    return Ok(TextStep::NoTrees);
                }
                // An older helper can't run a lesson: none starts.
                Err(HelperError::Failed(w)) if w == NO_LESSON_HERE => {
                    self.end(SessionState::GaveUp { reason: w });
                    return Ok(TextStep::Done);
                }
                Err(e) => return Err(e),
            }
        }
        // The sites' rights (Task 44a), on their own line, before the read:
        // the helper closes every page whose site it has no `see` for.
        let sites = {
            let r = deps.rights.lock().unwrap_or_else(|e| e.into_inner());
            (!r.is_open()).then(|| r.helper_sites())
        };
        if let Some(sites) = sites
            && self.text.sites_sent.as_ref() != Some(&sites)
        {
            h.pap_sites(sites.clone()).await?;
            self.text.sites_sent = Some(sites);
        }
        match self.read_tree(deps).await {
            Ok(true) => {}
            Ok(false) => return Ok(TextStep::NoTrees),
            // A read that failed (a tree too slow or too big to send) is a
            // picture step, as today's loop; the next step reads again
            // (Task 8's 200-row list). Any other failure ends the step as
            // before.
            Err(HelperError::Failed(w)) if w == CANT_READ_SCREEN => {
                self.lap.read = t.elapsed();
                return Ok(TextStep::Unread);
            }
            Err(e) => return Err(e),
        }
        self.lap.read = t.elapsed();
        // An action on a web page counts only with a change in it (Task
        // 44f): otherwise the step says the page didn't react.
        if let Some((page, before)) = self.text.react.take()
            && page_now(&self.text.mirror, page).as_ref() == Some(&before)
        {
            self.log(PAGE_DID_NOT_REACT.into());
        }
        // The apps' rights (Task 24): what the model may be shown of each
        // window, and whether an app on screen waits for its first answer.
        let (gated, open) = {
            let mut rights = deps.rights.lock().unwrap_or_else(|e| e.into_inner());
            (
                // A lesson has no picture step to black an unanswered app
                // out (it would offer tools that act), so such an app is
                // hidden whole in its tree, as on the device, and asked about.
                rights.gate_for(&self.text.mirror, deps.pictures && !self.show_me),
                rights.is_open(),
            )
        };
        self.text.hidden_apps = gated.hidden;
        self.text.blackout = gated.blackout;
        self.text.no_act = gated.no_act;
        self.text.waiting = gated.waiting;
        self.text.waiting_sites = gated.waiting_sites;
        self.text.unknown_sites = gated.unknown_sites;
        self.text.browsers = gated.browsers;
        if gated.cant_hide {
            self.end(SessionState::GaveUp {
                reason: CANT_HIDE.into(),
            });
            return Ok(TextStep::Done);
        }
        // The pages this step shows, as text or in a picture, mark the
        // session (Task 44f).
        self.mark_read(&gated.tree);
        // The helper keeps input out of every window whose app isn't
        // decided with `act` (or is unproven), in any step of this session.
        // The apps whose canvases' pixels may be shown (Task 34): those
        // decided with `pixels` (Task 24). None without a gate (fail closed).
        let pixels: HashSet<String> = gated
            .decided
            .iter()
            .filter(|(_, r)| Rights::from_bits(**r).contains(Rights::PIXELS))
            .map(|(app, _)| app.clone())
            .collect();
        if !open && self.text.rights_sent.as_ref() != Some(&gated.decided) {
            h.pap_rights(gated.decided.clone()).await?;
            self.text.rights_sent = Some(gated.decided);
        }
        // An app waits for its answer: a screenshot step with it blacked
        // out; on the device (no pictures) the tree hides it and the step
        // goes on.
        // A lesson has no screenshot step: its gate hid the app whole in the
        // tree, as on the device.
        if !gated.undecided.is_empty() && deps.pictures && !self.show_me {
            return Ok(TextStep::Screenshot);
        }
        let t = Instant::now();
        let shape = deps.pap.shape();
        let tree = gated.tree;
        let focus = focused_window(&tree);
        // The focused window wasn't read in time (its app is slow, or its
        // tree too big for one read): this step is a picture step for it,
        // as today's loop, and the session goes on.
        if focus.is_some_and(|w| is_unanswered(&tree, w)) {
            return Ok(TextStep::Slow);
        }
        let refs = Refs::new(&tree);
        // A picture only when the tree can't show enough, or the model
        // asked; and never on the device, where the model is told so. A
        // window thin only because of its canvases sends the pixels of its
        // biggest canvas alone, never the whole screen, and only with its
        // app's pixels right (Tasks 34 and 35).
        let may_capture = |app: &str| pixels.contains(app);
        let min = deps.pap.thin_min_nodes;
        let crop = focus.and_then(|w| {
            let only_canvas = !is_thin_without_canvas(&tree, w, min) && is_thin(&tree, w, min);
            let app_may = tree
                .node(w)
                .and_then(|n| n.key.as_deref()?.strip_prefix("window."))
                .is_some_and(may_capture);
            (only_canvas && app_may)
                .then(|| canvas_to_crop(&tree, w))
                .flatten()
        });
        let thin = crop.is_some() || focus.is_none_or(|w| is_thin_without_canvas(&tree, w, min));
        let look = std::mem::take(&mut self.look_next);
        let no_picture = (thin || look) && !deps.pictures;
        // A thin step's canvas is pictured alone (Task 35), before the turn
        // is written: a crop the helper refuses is said in it. A look the
        // model asked for is of the screen (or the window it named).
        let crop = crop.filter(|_| !look);
        let crop_started = Instant::now();
        let (canvas, not_shown) = match crop.filter(|_| deps.pictures) {
            Some(node) => match h.pap_canvas(node).await {
                Ok(c) => (Some(c), None),
                // An older helper, or a canvas it may not show: no picture,
                // never the whole screen in its place.
                Err(HelperError::Failed(w)) if w == CANT_CROP || w == NO_CANVAS_PIXELS => {
                    (None, Some(w))
                }
                Err(e) => return Err(e),
            },
            None => (None, None),
        };
        let crop_read = crop_started.elapsed();

        // The turn: a whole outline, or what changed since the last one shown.
        let moved = self
            .pap
            .as_ref()
            .is_some_and(|v| focused_window(&v.mirror) != focus);
        let did = self.steps[self.text.logged_upto.min(self.steps.len())..]
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        let did = if did.is_empty() {
            "Nothing".to_string()
        } else {
            did
        };
        // A read the model asked for reaches it with this turn, once, and
        // so does why it gets no picture; on the device, so do the apps
        // hidden until the person answers.
        let mut notes: Vec<String> = self.read_out.take().into_iter().collect();
        if no_picture {
            notes.push(PICTURE_NEEDS_CLOUD.to_string());
        }
        if not_shown.is_some() {
            notes.push(CANVAS_NOT_SHOWN.to_string());
        }
        if !deps.pictures || self.show_me {
            notes.extend(
                self.text
                    .waiting
                    .iter()
                    .map(|app| waiting_hidden_words(&app_name(app))),
            );
            notes.extend(
                self.text
                    .waiting_sites
                    .iter()
                    .map(|site| waiting_site_words(site.as_str())),
            );
        }
        notes.extend(
            self.text
                .unknown_sites
                .iter()
                .map(|app| unknown_site_words(&app_name(app))),
        );
        let read = (!notes.is_empty()).then(|| notes.join("\n"));
        let with_read = |text: String| match &read {
            Some(r) if text.is_empty() => r.clone(),
            Some(r) => format!("{text}\n{r}"),
            None => text,
        };
        let before = self.pap.as_ref().map(|v| &v.mirror);
        // The fences around a turn that shows web pages name their sites.
        let sites = open_sites(&tree);
        let ctx = self
            .text
            .ctx
            .get_or_insert_with(|| TextContext::new(deps.pap.fresh_outline_every));
        let screen = match before {
            Some(before) if !ctx.needs_fresh(moved) => {
                let diff = with_read(outline_diff(before, &tree, &refs, &shape));
                let n = diff.len();
                ctx.show_sites(sites);
                ctx.push_step(did, diff);
                n
            }
            _ => {
                if !ctx.turns().is_empty() {
                    // Its words stay in the history.
                    ctx.push_step(did, String::new());
                }
                ctx.show_sites(sites);
                // A long list keeps the rows near the focus and selection,
                // the rows on screen, and the rows the goal names.
                let find = [self.goal.clone()];
                let outline = with_read(compact_outline_finding(&tree, &shape, &refs, &find));
                let n = outline.len();
                ctx.reset(outline);
                n
            }
        };
        // The crop counts as reading, not as writing the turn.
        self.lap.redact = t.elapsed().saturating_sub(crop_read);
        self.lap.screen_bytes = screen;

        let window = self.window.take();
        self.lap.read += crop_read;
        let picture = if (thin || look) && deps.pictures {
            match crop {
                Some(_) => canvas,
                None => {
                    let t = Instant::now();
                    let capture = h.capture(window.as_deref()).await?;
                    self.lap.read += t.elapsed();
                    Some(capture)
                }
            }
        } else {
            None
        };
        let picture = if let Some(capture) = picture {
            let t = Instant::now();
            let mut hide = h.elements().await?;
            self.lap.read += t.elapsed();
            let t = Instant::now();
            // The tree's hidden windows and password fields are blacked out
            // too, whatever the helper's element list says.
            hide.extend(hidden_elements(&tree));
            hide.extend(self.blackout_elements());
            // So are the canvases of apps without the pixels right.
            hide.extend(canvas_elements(&tree, may_capture));
            let png = redact(&capture, &hide, &self.never_show_now(deps));
            drop(capture);
            self.lap.redact += t.elapsed();
            if png.is_empty() {
                self.end(SessionState::GaveUp {
                    reason: CANT_HIDE.into(),
                });
                return Ok(TextStep::Done);
            }
            self.lap.screen_bytes += png.len();
            self.lap.picture = true;
            Some(png)
        } else {
            None
        };
        let elements = tree_elements(&tree);
        // From here, refs and named actions mean this tree.
        self.show_tree(tree);

        let Some(hold) = deps.budget.hold_step(picture.as_ref().map_or(0, Vec::len)) else {
            self.limit(Limit::Spending, SPENT.into())?;
            return Ok(TextStep::Done);
        };
        self.decisions += 1;
        if no_picture {
            // In the log, and not in the next turn's history: this turn says it.
            self.log(PICTURE_NEEDS_CLOUD.into());
        }
        if let Some(w) = not_shown {
            // The helper's words, in the log only: this turn says it.
            self.log(w);
        }
        self.lap.open = true;
        self.text.logged_upto = self.steps.len();
        let turns = self.text.ctx.as_ref().map_or(&[][..], |c| c.turns());
        let t = Instant::now();
        let reply = if self.show_me {
            deps.model
                .next_lesson_turns(&self.goal, turns, picture.as_deref())
                .await
        } else {
            deps.model
                .next_action_turns(&self.goal, turns, picture.as_deref())
                .await
        };
        self.lap.model = t.elapsed();
        self.lap.tokens = deps.model.last_usage().map(|u| u.prompt_tokens);
        drop(picture);
        drop(hold);
        self.acted = false;
        self.wait_for = None;
        self.fallback = None;
        let t = Instant::now();
        self.lap.act_began_us = Some(unix_us());
        self.act_on_reply(deps, reply, &elements, now).await?;
        self.lap.act = t.elapsed();
        if std::mem::take(&mut self.acted) && self.state == SessionState::Running {
            let t = Instant::now();
            self.settle(deps).await?;
            self.lap.settle = t.elapsed();
        }
        self.bench_step(deps);
        Ok(TextStep::Done)
    }

    /// True while the text-first loop is on and the helper can read trees.
    fn text_on(&self, deps: &SessionDeps) -> bool {
        deps.pap.text_loop && !self.text.off
    }

    /// Before a picture step whose tree read failed (no gate ran on this
    /// screen): the helper must black out every app this session's rights
    /// don't let it see. It has the last rights sent; with none sent yet,
    /// it is sent none, so every window is blacked out (Task 24 fails
    /// closed). Open rights (the screenshot loop's) need nothing.
    async fn fail_closed(&mut self, deps: &SessionDeps) -> Result<(), HelperError> {
        let open = deps
            .rights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_open();
        if !open && self.text.rights_sent.is_none() {
            let none = std::collections::BTreeMap::new();
            deps.helper.pap_rights(none.clone()).await?;
            self.text.rights_sent = Some(none);
        }
        Ok(())
    }

    /// Before a picture step's capture in the text loop, when the last read
    /// had a browser's window: the tree is read again and the rights gate
    /// decides the black-out anew (a page may have moved to another site).
    /// A read that fails leaves the last decision.
    async fn refresh_picture_gate(&mut self, deps: &SessionDeps) -> Result<(), HelperError> {
        if !self.text_on(deps) || !self.text.browsers {
            return Ok(());
        }
        match self.read_tree(deps).await {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            // The read failed: nobody knows the browsers' pages now, so
            // every browser window of the last read is blacked out (as the
            // step after a failed first read hides every browser).
            Err(HelperError::Failed(w)) if w == CANT_READ_SCREEN => {
                self.black_out_browsers();
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        let gated = deps
            .rights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gate_for(&self.text.mirror, deps.pictures && !self.show_me);
        self.mark_read(&gated.tree);
        self.text.hidden_apps = gated.hidden;
        self.text.blackout = gated.blackout;
        self.text.no_act = gated.no_act;
        self.text.browsers = gated.browsers;
        if gated.cant_hide {
            self.end(SessionState::GaveUp {
                reason: CANT_HIDE.into(),
            });
        }
        Ok(())
    }

    /// Every browser window of the last tree read: hidden and blacked out.
    fn black_out_browsers(&mut self) {
        let Some(root) = self.text.mirror.root() else {
            return;
        };
        for w in root
            .children
            .iter()
            .filter_map(|c| self.text.mirror.node(*c))
        {
            let Some(app) = w.key.as_deref().and_then(|k| k.strip_prefix("window.")) else {
                continue;
            };
            if !pap_tree::is_browser(app) {
                continue;
            }
            if !self.text.hidden_apps.iter().any(|a| a == app) {
                self.text.hidden_apps.push(app.to_string());
            }
            if let Some(b) = w.bounds
                && !self.text.blackout.contains(&b)
            {
                self.text.blackout.push(b);
            }
        }
    }

    /// True when the element's middle is in a window a picture blacks out.
    fn in_blackout(&self, e: &Element) -> bool {
        let p = centre(&e.frame);
        self.text.blackout.iter().any(|b| {
            p.x >= f64::from(b.x)
                && p.x < f64::from(b.x) + f64::from(b.w)
                && p.y >= f64::from(b.y)
                && p.y < f64::from(b.y) + f64::from(b.h)
        })
    }

    /// The card of a send, delete or spend question by name (Task 36):
    /// the node cut from a picture of the screen taken now, through the
    /// same black-outs as any look, and the label check. The tree is read
    /// again just before and just after the picture: unless the node is
    /// where the model's tree has it both times, no picture is shown. The
    /// node as it was is given back with a picture, for the yes. When it
    /// can't be shown, the card says so. It never fails the step.
    async fn approval_card(
        &mut self,
        deps: &SessionDeps,
        t: CardTarget,
    ) -> (ApprovalCard, Option<(u64, NodeSig)>) {
        let check = CHECK_ON_COMPUTER.to_string();
        let without = |why: &str| {
            (
                ApprovalCard {
                    picture: None,
                    notes: vec![why.to_string(), check.clone()],
                },
                None,
            )
        };
        let Some(b) = t.bounds.filter(|b| b.w > 0 && b.h > 0) else {
            return without(CANT_SHOW_BUTTON);
        };
        match self.node_now(deps, t.id).await {
            None => return without(CANT_SHOW_BUTTON),
            Some(now) if now != t.sig => return without(BUTTON_MOVED),
            Some(_) => {}
        }
        let area = Rect {
            x: f64::from(b.x),
            y: f64::from(b.y),
            width: f64::from(b.w),
            height: f64::from(b.h),
        };
        let Ok(capture) = deps.helper.capture(None).await else {
            return without(CANT_SHOW_BUTTON);
        };
        let Ok(mut hide) = deps.helper.elements().await else {
            return without(CANT_SHOW_BUTTON);
        };
        match self.node_now(deps, t.id).await {
            None => return without(CANT_SHOW_BUTTON),
            Some(now) if now != t.sig => return without(BUTTON_MOVED),
            Some(_) => {}
        }
        hide.extend(t.hide);
        hide.extend(self.blackout_elements());
        let crop = crop_redacted(&capture, &hide, &self.never_show_now(deps), &area);
        drop(capture);
        let Some(png) = crop.as_ref().and_then(card_png) else {
            return without(CANT_SHOW_BUTTON);
        };
        // A window's name is its title, not words on a button.
        let mut words = LabelWords::NotChecked;
        if !t.window
            && let Some(reader) = deps.label_check.clone()
            && let Some(read) = crop.as_ref().and_then(ocr_png)
        {
            let name = t.sig.name.clone();
            words = tokio::task::spawn_blocking(move || label_words(&*reader, &read, &name))
                .await
                .unwrap_or(LabelWords::NotChecked);
        }
        let card = ApprovalCard {
            picture: Some(png),
            notes: vec![words.line().to_string(), check],
        };
        (card, Some((t.id, t.sig)))
    }

    /// Node `id` as the helper's tree has it now (agentd's copy read
    /// again), or `None` when the tree can't be read or the node is gone.
    async fn node_now(&mut self, deps: &SessionDeps, id: u64) -> Option<NodeSig> {
        match self.read_tree(deps).await {
            Ok(true) => self.text.mirror.node(id).map(NodeSig::of),
            _ => None,
        }
    }

    /// True when nothing binds the yes, or the node its card showed is
    /// still as it was. A tree that can't be read counts as changed.
    async fn still_as_shown(&mut self, deps: &SessionDeps, bound: Option<&(u64, NodeSig)>) -> bool {
        let Some((id, sig)) = bound else {
            return true;
        };
        self.node_now(deps, *id).await.as_ref() == Some(sig)
    }

    /// What the person said yes to changed before it was pressed: the yes
    /// is set aside, and they are asked again about the node where it is
    /// now, with a new picture (in the tree just read, as the next step
    /// would show it). If that tree can't be shown as it is (an app waits
    /// for its answer, its rights changed), the next step looks again.
    async fn ask_again(
        &mut self,
        deps: &SessionDeps,
        action: ComputerAction,
        step_start: Instant,
    ) -> Result<(), HelperError> {
        self.log(CHANGED_AFTER_YES.into());
        if !self.text.have_tree {
            return Ok(());
        }
        let (gated, open) = {
            let mut rights = deps.rights.lock().unwrap_or_else(|e| e.into_inner());
            (
                rights.gate_for(&self.text.mirror, deps.pictures && !self.show_me),
                rights.is_open(),
            )
        };
        let same_rights = open || self.text.rights_sent.as_ref() == Some(&gated.decided);
        if !same_rights || !gated.undecided.is_empty() || gated.cant_hide {
            return Ok(());
        }
        self.mark_read(&gated.tree);
        self.text.hidden_apps = gated.hidden;
        self.text.blackout = gated.blackout;
        self.text.no_act = gated.no_act;
        self.text.waiting = gated.waiting;
        self.show_tree(gated.tree);
        self.act_by_name(deps, action, &[], step_start, false).await
    }

    /// Secure stand-ins for the windows a picture must black out (Task 24).
    fn blackout_elements(&self) -> Vec<Element> {
        blackout_elements(&self.text.blackout)
    }

    /// The never-show list with the apps the person said no to this
    /// session (Task 24; none outside the text loop).
    fn never_show_now(&self, deps: &SessionDeps) -> NeverShow {
        if !deps.pap.text_loop || self.text.hidden_apps.is_empty() {
            return deps.never_show.clone();
        }
        deps.rights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .never_show_with(&deps.never_show, &self.text.hidden_apps)
    }

    /// What the session knows when it judges an action (Task 44f).
    fn judging(&self) -> Judging<'_> {
        Judging {
            goal: &self.goal,
            read: &self.text.read_sites,
            typed: &self.text.typed,
            hidden: &self.text.hidden,
            sites: None,
        }
    }

    /// A raw action on a web page that presses a send or more (Task 44f):
    /// `Ok`, that press by name; `Err(site)`, a node with no press, which
    /// goes to the person. None for anything else.
    fn page_send_press(&self, action: &ComputerAction) -> Option<Result<ComputerAction, String>> {
        let v = self.pap.as_ref()?;
        let Some(PagePress::Node(id)) = page_press(action, &v.mirror, &v.refs) else {
            return None;
        };
        let path = path_to(&v.mirror, id);
        let site = site_of(&path)?.to_string();
        if node_risk("press", "", &path) < Risk::Send {
            return None;
        }
        let n = path.last()?;
        if n.actions.contains(&1) {
            return Some(Ok(ComputerAction::Act {
                node: format!("#{id}"),
                action: "press".into(),
                params: Value::Object(Default::default()),
                wait_for: None,
            }));
        }
        // Keys into what presses nothing ask as typing (the rules).
        if matches!(action, ComputerAction::Type { .. }) {
            return None;
        }
        Some(Err(site))
    }

    /// Marks the session with the site of every page `tree` (as the model
    /// is shown it) has open (Task 44f). A closed page isn't read.
    fn mark_read(&mut self, tree: &Mirror) {
        self.text.read_sites.extend(open_sites(tree));
        // And the card numbers hidden in what it shows, in any app.
        for n in tree.iter() {
            if let Some(v) = n.value_text() {
                for span in pap_tree::hidden_card_spans(v) {
                    if !self.text.hidden.contains(&span) {
                        self.text.hidden.push(span);
                    }
                }
            }
        }
    }

    /// Before keys go to a web page (Task 44f, the 44a review's A3): the
    /// tree is read again, and the focus must still be node `focus`, on
    /// `site`, outside any closed part. A page's script may have moved it
    /// (into another site's frame) since the step was judged and said yes
    /// to. The helper keeps keys out of closed parts by the tree read here.
    async fn focus_still(
        &mut self,
        deps: &SessionDeps,
        focus: u64,
        site: &str,
    ) -> Result<bool, HelperError> {
        match self.read_tree(deps).await {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(HelperError::Failed(w)) if w == CANT_READ_SCREEN => return Ok(false),
            Err(e) => return Err(e),
        }
        let m = &self.text.mirror;
        if m.focus() != Some(focus) {
            return Ok(false);
        }
        let path = path_to(m, focus);
        Ok(site_of(&path) == Some(site) && !path.iter().any(|n| n.states.contains(States::HIDDEN)))
    }

    /// Reads the desktop tree into agentd's copy: a diff from where the copy
    /// is, or a snapshot. A copy out of step with the helper starts again
    /// from a snapshot. False when the helper can't read app trees.
    async fn read_tree(&mut self, deps: &SessionDeps) -> Result<bool, HelperError> {
        let req = |since| PapRead {
            keep: true,
            since,
            scope: PapScope::All,
            shape: deps.pap.shape(),
        };
        let since = self.text.have_tree.then(|| self.text.mirror.seq());
        for since in [since, None] {
            match deps.helper.pap_read(req(since)).await {
                Ok(u) => {
                    if self.text.apply(&u) {
                        return Ok(true);
                    }
                }
                Err(HelperError::Failed(w)) if w == CANT_READ_TREES => return Ok(false),
                Err(e) => return Err(e),
            }
            if since.is_none() {
                break;
            }
            self.text.mirror = Mirror::new();
            self.text.have_tree = false;
        }
        Err(HelperError::Failed(CANT_READ_SCREEN.into()))
    }

    /// After an action (Task 29): the helper is asked once to wait, for at
    /// most `settle_max_ms`, for what the model said to wait for, or else
    /// for the screen to settle (`settled <settle_ms>`, F28). The helper
    /// checks the apps' own trees as their frames come, and its guess for
    /// apps the accessibility bridge reads; agentd neither sleeps nor reads
    /// meanwhile, and the next step reads the desktop.
    ///
    /// - A condition the helper can't wait for is said in the history, and
    ///   the screen settles instead. One that didn't come true is said too.
    /// - Stop and Pause end a wait at once, and come back twice: as its
    ///   outcome and as the event the helper kept for `events`. They are
    ///   acted on once: the events are read, and the outcome counts only
    ///   when its event didn't come.
    /// - An older helper that can't wait: a pause of `settle_ms`.
    /// - A wait for the student's press: see [`Session::wait`].
    async fn settle(&mut self, deps: &SessionDeps) -> Result<(), HelperError> {
        let most = Duration::from_millis(u64::from(deps.pap.settle_max_ms));
        let settled = format!("settled {}", deps.pap.settle_ms);
        let asked = self.wait_for.take();
        let cond = asked.clone().unwrap_or_else(|| settled.clone());
        let mut out = self.wait(deps, &cond, most).await;
        // The helper's refusal starts with `CANT_WAIT` and may say why after it.
        let refusal = match &out {
            Err(HelperError::Failed(w)) if asked.is_some() && w.starts_with(CANT_WAIT) => {
                Some(capped(w))
            }
            _ => None,
        };
        if let Some(refusal) = refusal {
            self.log(format!("Didn't wait for \"{}\": {refusal}", capped(&cond)));
            out = self.wait(deps, &settled, most).await;
        }
        match out {
            Ok(WaitOutcome::True { .. }) => {}
            Ok(WaitOutcome::TimedOut) => {
                if let Some(c) = &asked {
                    let s = most.as_secs_f64();
                    self.log(format!(
                        "I waited for \"{}\", but it didn't happen in {s:.1} s.",
                        capped(c)
                    ));
                }
            }
            Ok(WaitOutcome::Stopped) => {
                self.drain_events(deps, false).await?;
                if !self.is_over() {
                    self.stop();
                }
            }
            Ok(WaitOutcome::Interrupted) => {
                self.drain_events(deps, false).await?;
                if self.state == SessionState::Running {
                    self.pause_for_activity(deps).await?;
                }
            }
            Err(HelperError::Failed(w)) if w == CANT_WAIT_HERE => {
                tokio::time::sleep(Duration::from_millis(u64::from(deps.pap.settle_ms))).await;
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// One wait in the helper, timed for the benchmark. A wait for the
    /// student's own press waits for a person: `press_wait_ms`, not
    /// `settle_max_ms`. The helper shows NeedsYou meanwhile (after its wait
    /// has begun, so a press as soon as the bar shows counts) and excuses
    /// only the keys of the press it believed; agentd's own bar comes back
    /// after it. `since` is left as it was: any other input still pauses.
    async fn wait(
        &mut self,
        deps: &SessionDeps,
        cond: &str,
        timeout: Duration,
    ) -> Result<WaitOutcome, HelperError> {
        let theirs = pap_tree::parse(cond).is_ok_and(|c| c.waits_for_the_student());
        let timeout = if theirs {
            Duration::from_millis(u64::from(deps.pap.press_wait_ms))
        } else {
            timeout
        };
        let t = Instant::now();
        let out = deps.helper.pap_wait(cond, timeout).await;
        self.lap.settle_reads += 1;
        self.lap.settle_read += t.elapsed();
        // Stage 4's wait-for latency: an app's idle frame since the action
        // began (a test build's stamp) to this wake. Test builds only: a
        // shipped agentd never uses a stamp (ADR-0038).
        if cfg!(feature = "test-hooks")
            && let Ok(WaitOutcome::True {
                idle: Some(mark), ..
            }) = &out
            && self.lap.act_began_us.is_some_and(|a| mark.at_us >= a)
        {
            let woke = unix_us();
            self.lap.idle_wake = Some(Duration::from_micros(woke.saturating_sub(mark.at_us)));
            self.lap.idle_stable = mark
                .stable_ms
                .map(|ms| Duration::from_millis(u64::from(ms)));
        }
        if theirs {
            // The helper's NeedsYou is on the bar: agentd's goes up again.
            self.bar = None;
        }
        out
    }

    /// What follows the model's answer, on either loop: notes, the person's
    /// input, Stop and Pause, then the action checked and done.
    async fn act_on_reply(
        &mut self,
        deps: &SessionDeps,
        reply: Result<(String, Value), ModelError>,
        elements: &[Element],
        now: Instant,
    ) -> Result<(), HelperError> {
        if reply.is_ok() {
            let extra = deps.model.ignored_extra_actions();
            if extra > 0 {
                let s = if extra == 1 { "" } else { "s" };
                self.log(format!("ignored {extra} extra action{s}"));
            }
        }
        let (name, args) = match reply {
            Ok(r) => r,
            Err(ModelError::CapReached) => return self.limit(Limit::Spending, SPENT.into()),
            Err(e) => {
                self.end(SessionState::GaveUp {
                    reason: e.to_string(),
                });
                return Ok(());
            }
        };
        // The person may have moved the mouse, pressed Stop or Pause while the
        // model thought: that is read before anything is checked, asked or done.
        if deps.helper.user_active_since(now).await? {
            return self.pause_for_activity(deps).await;
        }
        self.drain_events(deps, false).await?;
        if self.state != SessionState::Running {
            return Ok(());
        }
        if self.show_me {
            return self.lesson_step(deps, &name, &args, elements, now).await;
        }
        match parse_action(&name, &args) {
            Ok(action) => self.check_and_act(deps, action, elements, &[], now).await?,
            Err(reason) => self.log(format!("Skipped: {reason}")),
        }
        self.since = Some(deps.clock.now());
        Ok(())
    }

    /// One step of a lesson (Task 33): only what the lesson offers is
    /// done, and nothing of it acts on screen. After a mark is shown, the
    /// person's turn: [`Session::lesson_wait`].
    async fn lesson_step(
        &mut self,
        deps: &SessionDeps,
        name: &str,
        args: &Value,
        elements: &[Element],
        now: Instant,
    ) -> Result<(), HelperError> {
        if !show_me::offered(name) {
            self.log(show_me::SHOW_ME_NO_ACT.into());
            self.since = Some(deps.clock.now());
            return Ok(());
        }
        // What shows the step done, from the tree the model was shown.
        let cond = (name == show_me::TEACH_SHOW).then(|| {
            show_me::step_condition(args, self.pap.as_ref().map(|v| (&v.mirror, &v.refs)))
        });
        // The step is waited for only once its marks are on screen (Task
        // 32 says so in the log); else the model is told why next turn.
        let logged = self.steps.len();
        match parse_action(name, args) {
            Ok(action) => self.check_and_act(deps, action, elements, &[], now).await?,
            Err(reason) => self.log(format!("Skipped: {reason}")),
        }
        let shown = self.steps[logged..]
            .iter()
            .any(|l| l.text.starts_with(TEACH_SHOWN));
        // Input from here on is the person's: a lesson's helper expects
        // all of it (ADR-0040), so it never pauses the lesson. A helper
        // that can't tell keeps Task 29's rule: only the press is excused.
        self.since = Some(deps.clock.now());
        if self.state != SessionState::Running {
            return Ok(());
        }
        match cond {
            None => Ok(()),
            Some(Err(words)) => {
                self.log(words.into());
                Ok(())
            }
            Some(Ok(_)) if !shown => Ok(()),
            Some(Ok(cond)) => self.lesson_wait(deps, &cond).await,
        }
    }

    /// The person's turn in a lesson: the helper waits, for at most
    /// `show_me_step_ms`, for `cond` (their press, or what the model said
    /// shows the step done). Only then does the lesson go on.
    ///
    /// - A press: the helper shows NeedsYou with the part's name, and
    ///   counts only the person's own press, never an invoke's.
    /// - Anything else: the bar says it is their turn. The helper waits at
    ///   most `MAX_WAIT_MS` at a time for it, so it is asked again until
    ///   the step's time is up.
    /// - Their clicks and typing are expected all lesson (ADR-0040: the
    ///   helper told so at session start): they end a step's wait, never
    ///   pause it. The bar's Pause pauses it, and Resume goes on from what
    ///   the screen shows then. Stop ends it.
    /// - The wait is the person's time: it doesn't count toward the
    ///   10-minute limit (a lesson has a 60-minute cap instead).
    /// - Nothing done in the step's time pauses it too.
    /// - A step the helper can't watch (an app the accessibility bridge
    ///   reads, an older helper) is handed over: they press Resume when
    ///   they have done it.
    async fn lesson_wait(&mut self, deps: &SessionDeps, cond: &str) -> Result<(), HelperError> {
        let theirs = pap_tree::parse(cond).is_ok_and(|c| c.waits_for_the_student());
        let step_ms = deps.pap.show_me_step_ms;
        // Never past the lesson's hour (ADR-0040), and no "Your turn" for
        // a step there is no time left for.
        let left = deps
            .limits
            .max_lesson_time
            .saturating_sub(deps.clock.now().saturating_duration_since(self.started));
        let step = Duration::from_millis(u64::from(step_ms)).min(left);
        if step.is_zero() {
            return Ok(()); // the next step ends the lesson at its hour
        }
        if !theirs {
            let bar = BarState::NeedsYou(SHOW_ME_YOUR_TURN.into());
            let _ = deps.helper.bar(bar.clone()).await;
            self.bar = Some(bar);
        }
        // How long the helper waits at most each time it is asked.
        let each = if theirs {
            MAX_PRESS_WAIT_MS
        } else {
            MAX_WAIT_MS
        };
        let rounds = step_ms.div_ceil(each).max(1);
        let began = deps.clock.now();
        let mut out = Ok(WaitOutcome::TimedOut);
        // How many times the helper was asked.
        let mut asked = 0;
        for _ in 0..rounds {
            let left = step.saturating_sub(deps.clock.now().saturating_duration_since(began));
            if left.is_zero() {
                break;
            }
            let t = Instant::now();
            asked += 1;
            out = deps.helper.pap_wait(cond, left).await;
            self.lap.settle_reads += 1;
            self.lap.settle_read += t.elapsed();
            if !matches!(out, Ok(WaitOutcome::TimedOut)) {
                break;
            }
        }
        // The person's time (ADR-0040): it doesn't count toward the limit.
        self.waited += deps.clock.now().saturating_duration_since(began);
        // agentd's own bar goes up again after the wait.
        self.bar = None;
        match out {
            // True as the first wait began: so already (it changed since
            // the model looked), not the student's step. Their press can't
            // be. On a later round it is their change, made between rounds.
            Ok(WaitOutcome::True { after_ms: 0, .. }) if !theirs && asked == 1 => {
                self.log(show_me::SHOW_ME_ALREADY.into());
            }
            Ok(WaitOutcome::True { .. }) => {
                self.log(format!("You did this step ({}).", capped(cond)));
            }
            Ok(WaitOutcome::TimedOut) => {
                let mins = step.as_secs().div_ceil(60);
                let s = if mins == 1 { "" } else { "s" };
                self.pause(&format!(
                    "I waited {mins} minute{s} for you to do this step, so I paused."
                ));
            }
            Ok(WaitOutcome::Stopped) => {
                self.drain_events(deps, false).await?;
                if !self.is_over() {
                    self.stop();
                }
            }
            Ok(WaitOutcome::Interrupted) => {
                self.drain_events(deps, false).await?;
                if matches!(
                    self.state,
                    SessionState::Running | SessionState::Paused { .. }
                ) {
                    self.pause(SHOW_ME_PAUSED);
                }
            }
            Err(HelperError::Failed(w)) if w.starts_with(CANT_WAIT) || w == CANT_WAIT_HERE => {
                self.log(format!(
                    "I can't tell when you've done this step: {}",
                    capped(cond)
                ));
                self.state = SessionState::HandedOver {
                    reason: SHOW_ME_CANT_TELL.into(),
                };
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Checks one action against the screen as it is now, then does it, asks,
    /// hands over or skips. `approved` holds every question about this action
    /// the person said yes to; any other question is still asked first.
    async fn check_and_act(
        &mut self,
        deps: &SessionDeps,
        action: ComputerAction,
        elements: &[Element],
        approved: &[String],
        step_start: Instant,
    ) -> Result<(), HelperError> {
        let never_show = self.never_show_now(deps);
        // A lesson never acts, whatever reaches here (Task 33).
        // Only what points, looks or ends the lesson; any kind added later
        // is refused until it is listed here.
        if self.show_me
            && !matches!(
                action,
                ComputerAction::Look { .. }
                    | ComputerAction::Done { .. }
                    | ComputerAction::GiveUp { .. }
                    | ComputerAction::AskUser { .. }
                    | ComputerAction::TeachShow { .. }
                    | ComputerAction::TeachClear
            )
        {
            self.log(show_me::SHOW_ME_NO_ACT.into());
            return Ok(());
        }
        match &action {
            ComputerAction::Done { summary } => {
                self.log(format!("Finished: {}", capped(summary)));
                self.end(SessionState::Done {
                    summary: summary.clone(),
                });
                return Ok(());
            }
            ComputerAction::GiveUp { reason } => {
                self.log(format!("Gave up: {}", capped(reason)));
                self.end(SessionState::GaveUp {
                    reason: reason.clone(),
                });
                return Ok(());
            }
            ComputerAction::AskUser { question } => {
                self.log(format!("Asked you: {}", capped(question)));
                self.state = SessionState::Paused {
                    why: question.clone(),
                };
                return Ok(());
            }
            ComputerAction::Look { window } => {
                self.window = window.clone();
                self.look_next = true;
                self.log("Looked at the screen again.".into());
                return Ok(());
            }
            ComputerAction::TeachShow { marks } => {
                return self.teach(deps, Some(marks.as_slice())).await;
            }
            ComputerAction::TeachClear => return self.teach(deps, None).await,
            _ => {}
        }

        // On a web page, a click (any button, any count, or a label), or
        // typing, Enter or Space on what isn't a field, that presses a send
        // or more is done as that press by name: its card, or the person,
        // and never the mouse or the keys (Task 44f).
        let (action, converted) = match self.page_send_press(&action) {
            Some(Ok(press)) => (press, true),
            Some(Err(site)) => {
                let reason = site_hand_over_words(&site);
                self.log(reason.clone());
                self.state = SessionState::HandedOver { reason };
                return Ok(());
            }
            None => (action, false),
        };
        // A click on something with a press is that press, by name (Task 17).
        let (action, converted) = match self.pap.as_ref().and_then(|v| as_press(v, &action)) {
            Some(press) => (press, true),
            None => (action, converted),
        };
        if matches!(
            action,
            ComputerAction::Act { .. }
                | ComputerAction::Verb { .. }
                | ComputerAction::ReadText { .. }
                | ComputerAction::ReadChildren { .. }
        ) {
            return self
                .act_by_name(deps, action, approved, step_start, converted)
                .await;
        }

        let h = &deps.helper;
        // The text loop (a tree was shown): Settings is look-only. Today's
        // screenshot loop uses Settings as any other window.
        let text_loop = self.pap.is_some();
        let mut target: Option<Element> = None;
        // Each of these is judged as the focused element; the strictest answer wins.
        let mut focused: Vec<Option<Element>> = vec![None];
        // Extra answers that join the fold (unknown focus, the drop point of a drag).
        let mut extra: Vec<Verdict> = Vec::new();
        match &action {
            ComputerAction::Click {
                target: Target::Point(p),
                ..
            } => {
                target = h.element_at(*p).await?;
            }
            ComputerAction::Click {
                target: Target::Element(id),
                ..
            } => {
                if let Some(node) = self.pap_element(&id.0) {
                    // A ref: the helper finds the node where it is now, in
                    // the tree the model saw (F1), so nothing to hit-test.
                    target = Some(node);
                } else if let Some(meant) = elements.iter().find(|e| &e.id == id) {
                    // Hit-test right before clicking: if something else is there now, look again.
                    let there = h.element_at(centre(&meant.frame)).await?;
                    if there.as_ref().map(|e| &e.id) != Some(id) {
                        self.log(MOVED.into());
                        return Ok(());
                    }
                    target = there;
                }
            }
            ComputerAction::Scroll {
                element: Some(id), ..
            } => {
                target = match self.pap_element(&id.0) {
                    Some(node) => Some(node),
                    // Read live: the area may have changed since the look.
                    None => h.elements().await?.into_iter().find(|e| &e.id == id),
                };
            }
            ComputerAction::Drag { from, to } => {
                // Both ends are judged like click targets: pressing down on an unknown
                // spot, or letting go on one that deletes or sends, asks first.
                let screens = h.screens().await?;
                target = h.element_at(*from).await?;
                extra.push(judge_spot(
                    *from,
                    target.as_ref(),
                    &screens,
                    &never_show,
                    false,
                    text_loop,
                ));
                let drop = h.element_at(*to).await?;
                extra.push(judge_spot(
                    *to,
                    drop.as_ref(),
                    &screens,
                    &never_show,
                    true,
                    text_loop,
                ));
            }
            ComputerAction::Type { .. } => {
                // Focus can jump to a password box while the model thinks.
                let now_focused = h.focused().await?;
                if now_focused.is_none() {
                    extra.push(Verdict::AskFirst {
                        preview: UNKNOWN_FIELD.into(),
                    });
                }
                focused = vec![now_focused];
            }
            ComputerAction::Press { combo } => {
                let now_focused = h.focused().await?;
                let is_button = now_focused.as_ref().is_some_and(is_button);
                // Enter presses the window's default button even when another button
                // has focus; space presses the focused button.
                // Delete, backspace and select-all act on whatever has focus.
                if now_focused.is_none()
                    && matches!(combo.as_str(), "delete" | "backspace" | "cmd+a")
                {
                    extra.push(Verdict::AskFirst {
                        preview: format!("I can't tell what pressing {combo} will do."),
                    });
                }
                let add_default = combo == "enter" || (combo == "space" && !is_button);
                if add_default {
                    // Read the screen again: a dialog may have opened while the model thought.
                    let live = h.elements().await?;
                    let defaults = default_buttons(&live, now_focused.as_ref());
                    // A default button that couldn't be read could be anything (O2).
                    let unknown = default_unknown(&live, now_focused.as_ref());
                    if unknown || (now_focused.is_none() && defaults.is_empty()) {
                        extra.push(Verdict::AskFirst {
                            preview: format!("I can't tell what pressing {combo} will do."),
                        });
                    }
                    focused.extend(defaults.into_iter().map(Some));
                }
                focused.push(now_focused);
            }
            _ => {}
        }
        // A screenshot step of the text loop: no input lands in an app the
        // person lets Plutos read but not use (Task 24).
        if self.pap.is_none()
            && self.text_on(deps)
            && !matches!(action, ComputerAction::Scroll { .. })
            && target.iter().chain(focused.iter().flatten()).any(|e| {
                self.text
                    .no_act
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&e.app_bundle))
            })
        {
            extra.push(Verdict::Reject {
                reason: NO_ACT_WORDS.into(),
            });
        }
        // No click or typing lands in a see-only part or a Settings window
        // (the text loop only).
        // On a web page, typing asks, and after reading one a change
        // elsewhere asks (Task 44f).
        if let Some(v) = &self.pap {
            let rights = deps.rights.lock().unwrap_or_else(|e| e.into_inner());
            let judging = Judging {
                sites: Some(&*rights as &dyn SiteRights),
                ..self.judging()
            };
            extra.push(judge_pap_with(
                &action,
                &v.mirror,
                &v.refs,
                &never_show,
                &deps.policy,
                &judging,
            ));
        }
        // A picture step can't tell where an action lands: after reading a
        // web page, every change in one asks (Task 44f).
        if self.pap.is_none() && !self.text.read_sites.is_empty() && changes(&action) {
            extra.push(Verdict::AskFirst {
                preview: format!(
                    "{}. {}",
                    describe(&action, target.as_ref()),
                    read_mark_words(&self.text.read_sites)
                ),
            });
        }

        let screens = h.screens().await?;
        // The "I can't tell what this key will do" questions come first: when they
        // tie with a question about the focused element, they win, because what
        // the key really does may be something else (Enter on an unreadable
        // dialog may press Delete, not the focused Cancel).
        let verdict = extra
            .into_iter()
            .chain(focused.iter().map(|f| {
                let judge = if text_loop { judge_text } else { judge };
                judge(&action, target.as_ref(), f.as_ref(), &screens, &never_show)
            }))
            // Questions already answered yes are set aside; every other one is asked.
            .filter(|v| !matches!(v, Verdict::AskFirst { preview } if approved.contains(preview)))
            .fold(Verdict::Allow, |worst, v| {
                if rank(&v) > rank(&worst) { v } else { worst }
            });

        match verdict {
            Verdict::Allow => {}
            Verdict::AskFirst { preview } => {
                let id = self.next_id;
                self.next_id += 1;
                self.log(format!("Asked you first: {preview}"));
                self.pending = Some(Pending {
                    action,
                    preview: preview.clone(),
                    agreed: approved.to_vec(),
                    bound: None,
                });
                self.state = SessionState::WaitingApproval { id, preview };
                return Ok(());
            }
            Verdict::HandOver { reason } => {
                self.log(reason.clone());
                self.state = SessionState::HandedOver { reason };
                return Ok(());
            }
            Verdict::Reject { reason } => {
                self.log(format!("Skipped: {reason}"));
                return Ok(());
            }
        }

        // Last checks. Stop and Pause are read last, right before acting, so one
        // that arrives during the other checks is never missed.
        if h.user_active_since(step_start).await? {
            return self.pause_for_activity(deps).await;
        }
        self.drain_events(deps, false).await?;
        if self.state != SessionState::Running {
            return Ok(());
        }
        // Keys to a web page go only while its focus is where they were
        // judged (and said yes to): a page may move it, into another
        // site's frame even (Task 44f).
        if matches!(
            action,
            ComputerAction::Type { .. } | ComputerAction::Press { .. }
        ) && let Some((focus, site)) = self.pap.as_ref().and_then(|v| {
            let f = v.mirror.focus()?;
            let path = path_to(&v.mirror, f);
            site_of(&path).map(|s| (f, s.to_string()))
        }) && !self.focus_still(deps, focus, &site).await?
        {
            self.log(FOCUS_MOVED.into());
            return Ok(());
        }
        // A key ref is resolved in the tree the model saw.
        let seen = self.pap.as_ref().map(|v| v.mirror.seq());
        match h.perform_seen(&action, seen).await {
            Ok(()) => {
                self.acted = true;
                self.fallback = self.pap.as_ref().and_then(|v| click_fallback(v, &action));
                // Words typed into a page as the person's own count against
                // the request from now on (Task 44f).
                if let ComputerAction::Type { text } = &action
                    && self.pap.as_ref().is_some_and(|v| {
                        v.mirror
                            .focus()
                            .is_some_and(|f| site_of(&path_to(&v.mirror, f)).is_some())
                    })
                    && from_request_counted(&self.goal, &self.text.typed, text)
                {
                    self.text.typed.push(text.clone());
                }
            }
            // The person's own key or mouse cut a long type or drag short: that
            // is a pause (a Stop that came with it still wins), not a failure.
            Err(HelperError::Failed(why)) if why == INPUT_CUT_SHORT => {
                return self.pause_for_activity(deps).await;
            }
            // The helper keeps input out of see-only parts, Settings, and
            // apps the person lets Plutos read but not use.
            Err(HelperError::Failed(why))
                if why == SEE_ONLY_WORDS
                    || why == SETTINGS_WORDS
                    || why == RIGHTS_WORDS
                    || why == NO_ACT_WORDS
                    || why == NO_ACT_SITE_WORDS
                    || why == UNPROVEN_WORDS =>
            {
                self.log(format!("Skipped: {why}"));
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        // For typing, the log names the field it went into (never the text).
        let about = match &action {
            ComputerAction::Type { .. } => focused.first().cloned().flatten(),
            _ => target,
        };
        let mut text = describe(&action, about.as_ref());
        if !approved.is_empty() {
            text = format!("You said yes, so: {text}");
        }
        self.log(text);
        Ok(())
    }

    /// Teaching marks (Task 32): `marks` pinned to the nodes the model named
    /// in the tree it saw, or (None) none. The helper draws them where the
    /// nodes are from now on, and says if it can't.
    async fn teach(
        &mut self,
        deps: &SessionDeps,
        marks: Option<&[Mark<String>]>,
    ) -> Result<(), HelperError> {
        let marks = match marks {
            None => Vec::new(),
            Some(m) => {
                let resolved = match &self.pap {
                    None => Err(NO_TREE.to_string()),
                    Some(view) => resolve_marks(m, &view.mirror, &view.refs),
                };
                match resolved {
                    Ok(m) => m,
                    Err(why) => {
                        self.log(format!("Skipped: {why}"));
                        return Ok(());
                    }
                }
            }
        };
        let shown = marks.iter().map(Mark::drawn).sum::<usize>();
        match deps.helper.pap_teach(marks).await {
            Ok(()) if shown == 0 => self.log("Took the teaching marks away.".into()),
            Ok(()) => {
                let s = if shown == 1 { "" } else { "s" };
                self.log(format!("{TEACH_SHOWN} {shown} teaching mark{s}."));
            }
            Err(HelperError::Failed(why)) => self.log(format!("Skipped: {why}")),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// A named action (Task 17): judged in the tree the model saw, then sent
    /// to the helper, which has the app do it (or falls back to input only
    /// as the risk rules allow). `read_text` is answered here, from that
    /// tree; it never reaches the helper.
    async fn act_by_name(
        &mut self,
        deps: &SessionDeps,
        action: ComputerAction,
        approved: &[String],
        step_start: Instant,
        converted: bool,
    ) -> Result<(), HelperError> {
        let never_show = self.never_show_now(deps);
        let Some(view) = &self.pap else {
            self.log(format!("Skipped: {NO_TREE}"));
            return Ok(());
        };
        let verdict = {
            let rights = deps.rights.lock().unwrap_or_else(|e| e.into_inner());
            let judging = Judging {
                sites: Some(&*rights as &dyn SiteRights),
                ..self.judging()
            };
            judge_pap_with(
                &action,
                &view.mirror,
                &view.refs,
                &never_show,
                &deps.policy,
                &judging,
            )
        };
        // The tree judged: the helper acts only while the node is as it was.
        let pap_seq = view.mirror.seq();
        // Undo (Task 17a): the files a change may touch go into the task's
        // copy before any question, so one question says all of it.
        let plan = match &verdict {
            Verdict::Allow | Verdict::AskFirst { .. }
                if !matches!(
                    action,
                    ComputerAction::ReadText { .. } | ComputerAction::ReadChildren { .. }
                ) =>
            {
                plan_pap(&action, &view.mirror, &view.refs, &never_show).ok()
            }
            _ => None,
        };
        let mut undo = StepUndo::default();
        // A web page's change has no files to copy (Task 44f), nor has
        // opening an address in Plutos Browser (Task 45m).
        if let Some(p) = &plan
            && p.risk >= Risk::Change
            && !p.cant_undo
            && p.site.is_none()
            && !super::rules::opens_a_page(p)
        {
            undo = self.step_undo(deps, p, pap_seq).await?;
        }
        // Its undo would be neither its app's token nor the copy: a yes
        // first, saying so, whatever its descriptor says.
        let verdict = match (verdict, &undo.limited, &plan) {
            (Verdict::Allow, Some(why), Some(p)) => Verdict::AskFirst {
                preview: format!("{}. {LIMITED_UNDO} {why}", p.preview),
            },
            (Verdict::AskFirst { preview }, Some(why), _) => Verdict::AskFirst {
                preview: format!("{preview}. {LIMITED_UNDO} {why}"),
            },
            (v, _, _) => v,
        };
        let verdict = match verdict {
            Verdict::AskFirst { preview } if approved.contains(&preview) => Verdict::Allow,
            v => v,
        };
        let Some(view) = &self.pap else {
            self.log(format!("Skipped: {NO_TREE}"));
            return Ok(());
        };
        match verdict {
            Verdict::Allow => {}
            Verdict::AskFirst { preview } => {
                // A send, delete or spend shows what it would press (Task 36).
                let target = plan
                    .as_ref()
                    .filter(|p| p.risk >= Risk::Send)
                    .and_then(|p| card_target(&view.mirror, p));
                // What its name says and what the screen shows, both (Task
                // 44f, ADR-0044).
                let shows = plan
                    .as_ref()
                    .and_then(|p| view.mirror.node(p.node?))
                    .and_then(|n| pap_tree::page_marks(&n.description).screen_shows);
                // On a web page it also names the site; one whose real
                // button can't be shown goes to the person (Task 44f).
                let site_send = plan
                    .as_ref()
                    .filter(|p| p.risk >= Risk::Send)
                    .and_then(|p| p.site.clone());
                let (card, bound) = match target {
                    Some(t) => {
                        let (card, bound) = self.approval_card(deps, t).await;
                        (Some(card), bound)
                    }
                    None => (None, None),
                };
                if let Some(site) = &site_send
                    && card.as_ref().is_none_or(|c| c.picture.is_none())
                {
                    let reason = site_hand_over_words(site);
                    self.log(reason.clone());
                    self.state = SessionState::HandedOver { reason };
                    return Ok(());
                }
                let card = card.map(|mut c| {
                    if let Some(words) = &shows {
                        c.notes.insert(0, shows_words(words));
                    }
                    if let Some(site) = &site_send {
                        c.notes.insert(0, site_card_words(site));
                        // A phone can't say yes to it (Task 44f, ruling I4).
                        c.notes.push(APPROVE_ON_COMPUTER.to_string());
                    }
                    c
                });
                // A spend is said yes to on this computer only, in an app
                // as on a page (D6): a phone's yes never pays for anything.
                let spend = plan.as_ref().is_some_and(|p| p.risk >= Risk::Spend);
                let card = computer_only_card(card, spend);
                let id = self.next_id;
                self.next_id += 1;
                self.log(format!("Asked you first: {preview}"));
                self.pending = Some(Pending {
                    action,
                    preview: preview.clone(),
                    agreed: approved.to_vec(),
                    bound,
                });
                self.card = card;
                self.state = SessionState::WaitingApproval { id, preview };
                return Ok(());
            }
            Verdict::HandOver { reason } => {
                self.log(reason.clone());
                self.state = SessionState::HandedOver { reason };
                return Ok(());
            }
            Verdict::Reject { reason } => {
                self.log(format!("Skipped: {reason}"));
                return Ok(());
            }
        }
        if let ComputerAction::ReadText { node, from, len } = &action {
            // Allowed (or said yes to): read from agentd's copy.
            let read = match view.refs.resolve(node) {
                Some(id) => read_window(&view.mirror, id, *from, *len).map(|w| (id, w)),
                None => Err(super::pap::read::NOT_THERE),
            };
            let text = match read {
                Ok((id, window)) => {
                    let name = view
                        .mirror
                        .node(id)
                        .map(|n| n.name.trim())
                        .filter(|n| !n.is_empty())
                        .map_or_else(|| node.clone(), |n| format!("\"{}\"", capped(n)));
                    let n = window.chars().count();
                    let unit = if n == 1 { "character" } else { "characters" };
                    let path = path_to(&view.mirror, id);
                    self.read_out = Some(fence_from(&window, site_of(&path)));
                    format!("Read {n} {unit} of {name}")
                }
                Err(why) => format!("Skipped: {why}"),
            };
            self.log(text);
            return Ok(());
        }
        if let ComputerAction::ReadChildren { node, from, len } = &action {
            // Allowed (or said yes to): read from agentd's copy, shaped as
            // the outline the model was shown.
            let read = view.refs.resolve(node).and_then(|id| {
                outline_children(
                    &view.mirror,
                    &deps.pap.shape(),
                    &view.refs,
                    id,
                    *from as usize,
                    (*len).min(MAX_READ_CHILDREN) as usize,
                )
                .map(|r| (id, r))
            });
            let text = match read {
                Some((id, r)) => {
                    let name = view
                        .mirror
                        .node(id)
                        .map(|n| n.name.trim())
                        .filter(|n| !n.is_empty())
                        .map_or_else(|| node.clone(), |n| format!("\"{}\"", capped(n)));
                    let path = path_to(&view.mirror, id);
                    self.read_out = Some(fence_from(&r.text, site_of(&path)));
                    let word = r.word;
                    match r.read {
                        0 => format!("Read none of the {} {word} in {name}", r.total),
                        n => {
                            let first = (*from as usize).min(r.total) + 1;
                            let last = first + n - 1;
                            format!("Read {word} {first} to {last} of {} in {name}", r.total)
                        }
                    }
                }
                None => format!("Skipped: {}", super::pap::read::NOT_THERE),
            };
            self.log(text);
            return Ok(());
        }
        let Some(plan) = plan else {
            // judge_pap_with allowed it, so this can't happen; skip it all the same.
            self.log(format!("Skipped: {}", super::rules::CANT_DO_THAT));
            return Ok(());
        };
        // A change or more has a change id, the one its invoke carries.
        let change_id = uuid::Uuid::new_v4();
        let h = &deps.helper;
        // Last checks, as for any action: the person's own input, Stop, Pause.
        if h.user_active_since(step_start).await? {
            return self.pause_for_activity(deps).await;
        }
        self.drain_events(deps, false).await?;
        if self.state != SessionState::Running {
            return Ok(());
        }
        // What to wait for after it: the helper is asked once it is done
        // (`settle`), never with the invoke.
        let wait_for = match &action {
            ComputerAction::Act { wait_for, .. } | ComputerAction::Verb { wait_for, .. } => {
                wait_for.clone()
            }
            _ => None,
        };
        // An action on a web page: the page as it is before it, to tell
        // whether it reacted (Task 44f). Scrolling and focus aside.
        let page_before = plan
            .site
            .as_ref()
            .filter(|_| {
                !matches!(
                    plan.verb.as_str(),
                    "scroll_into_view" | "scroll_by" | "focus"
                )
            })
            .and_then(|_| {
                let v = self.pap.as_ref()?;
                let path = path_to(&v.mirror, plan.node?);
                path.iter().rev().find(|n| n.site.is_some()).map(|n| n.id)
            })
            .and_then(|page| page_now(&self.text.mirror, page).map(|before| (page, before)));
        let inv = PapInvoke {
            node: plan.node,
            action: plan.verb.clone(),
            params: plan.params.clone(),
            change_id,
            pap_seq,
            risk: plan.risk,
            wait_for: None,
            timeout_ms: deps.pap.invoke_timeout_ms,
            // The person said yes knowing nothing could check what is on
            // top of it (Task 44f).
            press_unchecked: approved.iter().any(|p| p.ends_with(CANT_CHECK_TOP)),
        };
        let answer = h.pap_invoke(inv).await;
        // Something may have changed on screen: the step settles.
        self.acted = matches!(
            answer,
            Ok(PapInvokeOutcome::Done { .. }
                | PapInvokeOutcome::FellBack(_)
                | PapInvokeOutcome::Failed(_))
        );
        if self.acted {
            self.wait_for = wait_for;
        }
        if let Ok(PapInvokeOutcome::FellBack(f)) = &answer {
            self.fallback = Some(*f);
        }
        if matches!(
            answer,
            Ok(PapInvokeOutcome::Done { .. } | PapInvokeOutcome::FellBack(_))
        ) {
            self.text.react = page_before;
            // Words put into a page as the person's own count against the
            // request from now on (Task 44f).
            if plan.site.is_some()
                && plan.verb == "set_value"
                && let Some(Value::String(text)) = plan.params.get("value")
                && from_request_counted(&self.goal, &self.text.typed, text)
            {
                self.text.typed.push(text.clone());
            }
        }
        // What it did goes in the history, under the app's own words.
        let did = match &answer {
            Ok(PapInvokeOutcome::Done { undo_token, .. }) => Some(undo_token.clone()),
            // Done by input, or it may have happened: no token, the copy.
            Ok(PapInvokeOutcome::FellBack(_) | PapInvokeOutcome::Failed(_)) => Some(None),
            _ => None,
        };
        // A change with no way back says so, in the log and the history.
        let mut no_undo = false;
        if let Some(token) = did
            && plan.risk >= Risk::Change
        {
            let mut step = screen_step(
                &plan,
                change_id,
                undo.document.as_deref(),
                token,
                self.task.clone(),
            );
            step.covered = undo.covered;
            step.files = std::mem::take(&mut undo.files);
            no_undo = deps.changes.record(step).await.is_none();
        }
        let mut text = match answer {
            Ok(PapInvokeOutcome::Done { .. }) => plan.done.clone(),
            Ok(PapInvokeOutcome::FellBack(Fallback::Shortcut)) => {
                format!("{} with its shortcut", plan.done)
            }
            Ok(PapInvokeOutcome::FellBack(_)) => format!("{} by clicking it", plan.done),
            // What is on top of a web page's button couldn't be checked:
            // asked first, the yes sends it again (Task 44f).
            Ok(PapInvokeOutcome::Refused(why))
                if why == CANT_CHECK_TOP
                    && !approved.iter().any(|p| p.ends_with(CANT_CHECK_TOP)) =>
            {
                let preview = format!("{}. {CANT_CHECK_TOP}", plan.preview);
                // Asked again: a send or more on a page, and any spend, is
                // still this computer's to say yes to.
                let only_here =
                    plan.risk >= Risk::Spend || (plan.site.is_some() && plan.risk >= Risk::Send);
                self.card = computer_only_card(self.card.take(), only_here);
                let id = self.next_id;
                self.next_id += 1;
                self.log(format!("Asked you first: {preview}"));
                self.pending = Some(Pending {
                    action,
                    preview: preview.clone(),
                    agreed: approved.to_vec(),
                    bound: None,
                });
                self.state = SessionState::WaitingApproval { id, preview };
                return Ok(());
            }
            Ok(PapInvokeOutcome::Refused(why)) => format!("Skipped: {}", capped(&why)),
            Ok(PapInvokeOutcome::Failed(why)) => format!("It didn't work: {}", capped(&why)),
            Ok(PapInvokeOutcome::HandOver(reason)) => {
                self.log(capped(&reason));
                self.state = SessionState::HandedOver { reason };
                return Ok(());
            }
            Ok(PapInvokeOutcome::Paused) => return self.pause_for_activity(deps).await,
            Ok(PapInvokeOutcome::Gone) => {
                self.log(MOVED.into());
                return Ok(());
            }
            Err(HelperError::Failed(why)) if why == CANT_INVOKE => format!("Skipped: {why}"),
            Err(HelperError::Failed(why)) if why == INPUT_CUT_SHORT => {
                return self.pause_for_activity(deps).await;
            }
            Err(e) => return Err(e),
        };
        if converted {
            text = format!("{text} (a click turned into a press)");
        }
        if no_undo {
            text = format!("{text}. {CANT_UNDO_THIS}");
        }
        if !approved.is_empty() {
            text = format!("You said yes, so: {text}");
        }
        self.log(text);
        Ok(())
    }

    /// What a change's undo will be (Task 17a): the files it may touch,
    /// put in the task's copy now, and whether that copy covers it. A
    /// new copy started after the last one was put back is used from now.
    async fn step_undo(
        &mut self,
        deps: &SessionDeps,
        plan: &PapPlan,
        pap_seq: u64,
    ) -> Result<StepUndo, HelperError> {
        let StepFiles {
            documents,
            targets,
            unknown,
        } = step_files(deps, plan, pap_seq).await?;
        let cover = deps
            .changes
            .cover(self.task.as_deref(), &documents, &targets, &self.goal)
            .await;
        if cover.task.is_some() {
            self.task = cover.task.clone();
        }
        let named = !documents.is_empty() || !targets.is_empty();
        let covered = named && unknown.is_none() && cover.limited.is_none() && cover.task.is_some();
        // An app's token is its undo: no question for that.
        let limited = (!covered && plan.undo != Some(UndoKind::App)).then(|| {
            unknown
                .or(cover.limited)
                .unwrap_or_else(|| UNKNOWN_FILES.to_string())
        });
        Ok(StepUndo {
            document: documents.first().cloned(),
            covered,
            files: documents.into_iter().chain(targets).collect(),
            limited,
        })
    }

    /// Handles Stop, Pause and Resume from the bar or keyboard, in the order
    /// they came. With `stop_only`, only a Stop counts. A Pause that arrives
    /// while a question or hand-over is open is kept, not dropped.
    async fn drain_events(
        &mut self,
        deps: &SessionDeps,
        stop_only: bool,
    ) -> Result<(), HelperError> {
        for event in deps.helper.events().await? {
            match event {
                HelperEvent::Stop => {
                    self.stop();
                    return Ok(());
                }
                _ if stop_only => {}
                HelperEvent::Pause => match self.state {
                    SessionState::Running => self.pause(PAUSED_BY_YOU),
                    SessionState::WaitingApproval { .. } | SessionState::HandedOver { .. } => {
                        self.pause_held = true;
                    }
                    _ => {}
                },
                HelperEvent::Resume => self.resume(),
            }
        }
        if self.state == SessionState::Running && std::mem::take(&mut self.pause_held) {
            self.pause(PAUSED_BY_YOU);
        }
        Ok(())
    }

    /// The person used the mouse or keyboard: pause, but a Stop that came with
    /// it is honoured in this same step.
    async fn pause_for_activity(&mut self, deps: &SessionDeps) -> Result<(), HelperError> {
        self.pause(if self.show_me {
            SHOW_ME_PAUSED
        } else {
            MOUSE_MOVED
        });
        self.drain_events(deps, true).await
    }

    fn pause(&mut self, why: &str) {
        self.state = SessionState::Paused { why: why.into() };
        self.pending = None;
        self.approved = None;
        self.card = None;
        self.pause_held = false;
    }

    fn end(&mut self, state: SessionState) {
        self.state = state;
        self.pending = None;
        self.approved = None;
        self.card = None;
        self.pause_held = false;
    }

    /// A PAP ref (`#45`, `[save]`) in the tree the model saw, as an element
    /// today's rules judge. None for anything else (a screenshot element id
    /// never names a node).
    fn pap_element(&self, r: &str) -> Option<Element> {
        if is_element_id(r) {
            return None;
        }
        let v = self.pap.as_ref()?;
        let path = path_to(&v.mirror, v.refs.resolve(r)?);
        let window = path.get(1)?;
        Some(node_to_element(path.last()?, window))
    }

    /// Ends the session at a limit. Returns Ok so callers can `return` it.
    fn limit(&mut self, which: Limit, note: String) -> Result<(), HelperError> {
        self.limit_note = note;
        self.end(SessionState::LimitReached { which });
        Ok(())
    }

    fn log(&mut self, text: String) {
        self.steps.push(StepLog {
            number: self.decisions,
            text,
        });
    }

    async fn show_bar(&mut self, deps: &SessionDeps) {
        if !self.begun {
            return; // The bar appears only once the person has said yes.
        }
        let want = match &self.state {
            SessionState::Running => BarState::Working,
            SessionState::Paused { .. } => BarState::Paused,
            SessionState::WaitingApproval { preview, .. } => BarState::NeedsYou(preview.clone()),
            SessionState::HandedOver { reason } => BarState::NeedsYou(reason.clone()),
            _ => BarState::Hidden,
        };
        if self.bar.as_ref() != Some(&want) {
            // The bar is best effort; a failure shows up on the next helper call.
            let _ = deps.helper.bar(want.clone()).await;
            self.bar = Some(want);
        }
    }
}

/// The files a change may touch, as far as they can be told.
#[derive(Default)]
struct StepFiles {
    /// The documents open in its window.
    documents: Vec<String>,
    /// The files behind its file tokens.
    targets: Vec<String>,
    /// Why some can't be told, in plain words.
    unknown: Option<String>,
}

/// The files a change may touch (Task 17a): the documents open in its
/// window, and the files behind its file tokens.
///
/// In one of several tabs, whose documents aren't told apart, it has no
/// documents: putting them back could undo what the student did in another
/// tab. A change undone by the files then has files nobody can tell, even
/// when it names some itself.
async fn step_files(
    deps: &SessionDeps,
    plan: &PapPlan,
    pap_seq: u64,
) -> Result<StepFiles, HelperError> {
    let nobody_knows = || StepFiles {
        unknown: Some(UNKNOWN_FILES.into()),
        ..StepFiles::default()
    };
    let Some(node) = plan.node else {
        return Ok(nobody_knows());
    };
    let q = PapFilesQuery {
        node,
        pap_seq,
        tokens: plan.file_tokens.clone(),
    };
    let mut got = match deps.helper.pap_files(q).await {
        Ok(f) => f,
        // A helper that can't tell (an older one, the Mac's).
        Err(HelperError::Failed(_)) => return Ok(nobody_knows()),
        Err(e) => return Err(e),
    };
    if got.shared {
        got.documents.clear();
    }
    let targets: Vec<String> = got.tokens.iter().flatten().cloned().collect();
    let mut unknown = None;
    if targets.len() < plan.file_tokens.len() {
        unknown = Some(UNKNOWN_FILE.to_string());
    }
    let none = got.documents.is_empty() && targets.is_empty();
    if (got.shared || none) && plan.undo == Some(UndoKind::Files) {
        unknown = Some(UNKNOWN_FILES.into());
    }
    Ok(StepFiles {
        documents: got.documents,
        targets,
        unknown,
    })
}

/// A done change, for the history: the app's own label, with the name of
/// the document it was in, and its token when the app said its undo is
/// its own.
fn screen_step(
    plan: &PapPlan,
    change_id: uuid::Uuid,
    document: Option<&str>,
    token: Option<Vec<u8>>,
    task: Option<String>,
) -> ScreenStep {
    let label = match document
        .and_then(|d| std::path::Path::new(d).file_name())
        .map(|n| n.to_string_lossy().into_owned())
    {
        Some(name) => format!("{} in {}", plan.label, capped(&name)),
        None => plan.label.clone(),
    };
    let window_key = plan.window.as_ref().and_then(|(_, k)| k.clone());
    // A step its question said can't be undone never offers its token.
    let token = token.filter(|_| !plan.cant_undo);
    let token = match (plan.undo, plan.app(), window_key, token) {
        (Some(UndoKind::App), Some(app), Some(window_key), Some(token)) if !token.is_empty() => {
            Some(ScreenToken {
                app: app.to_string(),
                namespace: namespace(&plan.verb).to_string(),
                window_key,
                tab: plan.tab.clone(),
                token,
            })
        }
        _ => None,
    };
    ScreenStep {
        change_id,
        label,
        app_label: plan.label.clone(),
        token,
        task,
        covered: false,
        files: Vec::new(),
    }
}

/// What a change's undo will be, worked out before it runs.
#[derive(Default)]
struct StepUndo {
    /// The first document open in its window, for the history's label.
    document: Option<String>,
    /// Every file it may change is in the task's copy.
    covered: bool,
    /// The files it may change (paths).
    files: Vec<String>,
    /// Why its undo is limited, when it would be neither a token nor the
    /// copy: the question says so.
    limited: Option<String>,
}

/// Why a change's undo is limited when its files can't be told.
const UNKNOWN_FILES: &str = "I can't tell which files this changes.";
const UNKNOWN_FILE: &str = "I can't tell which file that is.";

const OUTLINE_CAP: usize = 400;
const LOG_TEXT_CAP: usize = 200;
const MOUSE_MOVED: &str = "You moved the mouse, so I paused.";
/// A lesson (Task 33) paused for the person's own input.
pub const SHOW_ME_PAUSED: &str = "I paused while you do this step yourself.";
/// The bar during a lesson step that isn't a press.
pub const SHOW_ME_YOUR_TURN: &str = "Your turn: do this step yourself.";
/// A lesson step the helper can't watch.
pub const SHOW_ME_CANT_TELL: &str = "I can't tell when you've done this step.";
/// How the log starts once teaching marks are drawn (a lesson waits only then).
const TEACH_SHOWN: &str = "Showed";
/// A lesson step whose screen couldn't be read in time.
pub const SHOW_ME_READ_AGAIN: &str = "I couldn't read the screen in time, so I'll look again.";
/// A lesson where the apps' trees can't be read.
pub const SHOW_ME_NEEDS_TREES: &str =
    "I can't show you the steps here, because I can't read the parts of this screen.";
const PAUSED_BY_YOU: &str = "You paused me.";
const MOVED: &str = "What I meant to click moved, so I looked again.";
pub const CANT_HIDE: &str = "I couldn't hide private parts of the screen, so I stopped.";
const START_NOTE: &str =
    "I'll look at your screen, then work towards this step by step. You can stop me any time.";
const EMPTY_GOAL_NOTE: &str = "I'll do what you asked.";
const UNKNOWN_FIELD: &str = "I can't tell where this will be typed.";
const NO_TREE: &str = "I can't use apps' named actions here.";
/// What a step says when the helper's trees can't be read even afresh.
pub(crate) const CANT_READ_SCREEN: &str = "I couldn't read the screen.";
/// What the on-device model is told, and the step log says, when the text
/// loop would send a picture with "This device only" on (Task 38).
/// What the model is told when a thin step's canvas couldn't be pictured
/// (the helper refused the crop, or can't make one): it gets no picture,
/// never the whole screen instead (Task 35).
pub const CANVAS_NOT_SHOWN: &str =
    "I couldn't show you the drawing area's pixels this time, so there is no picture of it.";
pub const PICTURE_NEEDS_CLOUD: &str =
    "Part of this screen can only be read with a picture, which needs the cloud.";
/// Why a session or a look on the device stops when the apps' trees can't
/// be read: every step would need a picture (Task 38).
pub const CANT_READ_ON_DEVICE: &str = "I can't read this screen without a picture, and a picture needs the cloud. Turn off \"This device only\" to let me use a cloud model for this.";
static DROP_DELETES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:trash|bin)\b").expect("fixed pattern"));
const SPENT: &str = "I stopped because you've reached your spending limit for cloud AI.";

/// How strict a verdict is. A hand-over beats a skip: stopping for the person
/// is the safer answer.
fn rank(v: &Verdict) -> u8 {
    match v {
        Verdict::Allow => 0,
        Verdict::AskFirst { .. } => 1,
        Verdict::Reject { .. } => 2,
        Verdict::HandOver { .. } => 3,
    }
}

/// A plain click (left, once) on a node with a press, outside any canvas,
/// as that press by name: the deepest node there (at a point) or the node
/// itself (by ref), else the nearest one above it that has actions, if
/// its actions include a press. None when it stays a click: a canvas, a
/// first node with actions but no press, or a see-only part or Settings
/// window (which `judge_pap` refuses). A screenshot element id is never a
/// ref.
fn as_press(v: &PapView, action: &ComputerAction) -> Option<ComputerAction> {
    let ComputerAction::Click {
        target,
        button: Button::Left,
        count: 1,
    } = action
    else {
        return None;
    };
    let path = match target {
        Target::Point(p) => path_at(&v.mirror, *p),
        Target::Element(id) => path_to(&v.mirror, v.refs.resolve(&id.0)?),
    };
    if input_refused(&path).is_some() {
        return None;
    }
    // Up from the node it lands on, no higher than its window: the first
    // node that does anything is the one the click is for.
    let n = path
        .iter()
        .rev()
        .take_while(|n| !matches!(n.role, Role::Canvas | Role::Window | Role::Desktop))
        .find(|n| !n.actions.is_empty())?;
    // A label on a page presses what it labels: judged as that (Task 44f).
    if n.role == Role::Label && site_of(&path).is_some() {
        return None;
    }
    n.actions.contains(&1).then(|| ComputerAction::Act {
        node: format!("#{}", n.id),
        action: "press".into(),
        params: Value::Object(Default::default()),
        wait_for: None,
    })
}

/// How a click the helper did by input stands for the benchmark, on the
/// PAP path: on a ref, a click at the node's centre; at a point over a
/// node (not its window, the desktop or a canvas), a guessed point (the
/// model had a node it could have named); at a point over nothing named,
/// a click on what the picture showed. Not a click: none.
fn click_fallback(v: &PapView, action: &ComputerAction) -> Option<Fallback> {
    let ComputerAction::Click { target, .. } = action else {
        return None;
    };
    Some(match target {
        Target::Element(_) => Fallback::Point,
        Target::Point(p) => {
            let on_node = path_at(&v.mirror, *p)
                .last()
                .is_some_and(|n| !matches!(n.role, Role::Canvas | Role::Window | Role::Desktop));
            if on_node {
                Fallback::GuessedPoint
            } else {
                Fallback::Picture
            }
        }
    })
}

/// The sites of the pages `m` has open (Task 44f): a closed one (another
/// site's frame, a page not allowed) shows nothing of its own.
fn open_sites(m: &Mirror) -> Vec<String> {
    m.iter()
        .filter(|n| !n.states.contains(States::HIDDEN))
        .filter_map(|n| n.site.clone())
        .collect()
}

/// Page `page` of `m` and everything in it, as one value, focus aside:
/// what an action on the page must change for it to have reacted (Task
/// 44f). None when the page isn't there.
fn page_now(m: &Mirror, page: u64) -> Option<Vec<pap_tree::Node>> {
    m.node(page)?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![page];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        let mut n = n.clone();
        n.states.remove(States::FOCUSED);
        stack.extend(n.children.iter().rev().copied());
        out.push(n);
    }
    Some(out)
}

/// What a card's picture is cut from (Task 36): the node's bounds and
/// name, whether it is a window, and what the tree says to black out
/// besides the helper's list (hidden and never-readable windows, password
/// fields, protected panes).
struct CardTarget {
    id: u64,
    bounds: Option<pap_tree::RectI>,
    /// The node as the model's tree has it.
    sig: NodeSig,
    window: bool,
    hide: Vec<Element>,
}

fn card_target(m: &Mirror, p: &PapPlan) -> Option<CardTarget> {
    let node = m.node(p.node?)?;
    Some(CardTarget {
        id: node.id,
        bounds: node.bounds,
        sig: NodeSig::of(node),
        window: node.role == Role::Window,
        hide: hidden_elements(m),
    })
}

/// Secure stand-ins for the windows (or parts) `rects` a picture must black
/// out (Task 24): `redact` always hides them.
pub(crate) fn blackout_elements(rects: &[pap_tree::RectI]) -> Vec<Element> {
    rects
        .iter()
        .map(|b| Element {
            id: super::action::ElementId(String::new()),
            role: "AXWindow".into(),
            name: String::new(),
            frame: Rect {
                x: f64::from(b.x),
                y: f64::from(b.y),
                width: f64::from(b.w),
                height: f64::from(b.h),
            },
            secure: true,
            enabled: false,
            app_bundle: String::new(),
            window_title: String::new(),
            default_button: false,
            default_button_unknown: false,
        })
        .collect()
}

/// True when this session's rights let `app` be seen (and its text read).
/// A browser isn't, with a gate (Task 44a): without a read, nobody knows
/// which site its page is.
fn may_see(deps: &SessionDeps, app: &str) -> bool {
    deps.rights
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .may_show_unread(app)
}

/// A look's answer (one snapshot, kept nowhere) as a tree of its own.
pub(crate) fn look_mirror(u: &PapUpdate) -> Option<Mirror> {
    let mut m = Mirror::new();
    u.apply_to(&mut m).then_some(m)
}

/// One line for the bench log. Nothing in it is screen text.
fn timing(deps: &SessionDeps, step: u32, lap: &Lap, fallback: Option<Fallback>) -> StepTiming {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    StepTiming {
        path: lap.path,
        task: deps.pap.bench_task.clone(),
        run: deps.pap.bench_run,
        step,
        read_ms: ms(lap.read),
        redact_ms: ms(lap.redact),
        model_ms: ms(lap.model),
        act_ms: ms(lap.act),
        settle_ms: ms(lap.settle),
        settle_reads: lap.settle_reads,
        settle_read_ms: ms(lap.settle_read),
        settle_changes: lap.settle_changes,
        idle_wake_ms: lap.idle_wake.map(ms),
        idle_stable_ms: lap.idle_stable.map(ms),
        prompt_tokens: lap.tokens,
        screen_bytes: lap.screen_bytes as u64,
        picture: lap.picture,
        fallback,
    }
}

/// Judges one end of a drag as if it were a click there. Letting go on the
/// Trash (or Bin) deletes, so a drop there asks first too.
fn judge_spot(
    at: Point,
    el: Option<&Element>,
    screens: &[Rect],
    never_show: &NeverShow,
    drop: bool,
    text_loop: bool,
) -> Verdict {
    let judge = if text_loop { judge_text } else { judge };
    let as_click = ComputerAction::Click {
        target: Target::Point(at),
        button: Button::Left,
        count: 1,
    };
    let named = el.filter(|e| !e.name.is_empty());
    let ask = |e: &Element| {
        let preview = if drop {
            format!("Drop onto \"{}\"", e.name)
        } else {
            format!("Drag \"{}\"", e.name)
        };
        Verdict::AskFirst { preview }
    };
    match judge(&as_click, el, None, screens, never_show) {
        Verdict::AskFirst { preview } => match (named, el) {
            (Some(e), _) => ask(e),
            (None, None) if drop => Verdict::AskFirst {
                preview: format!(
                    "Drop at ({:.0}, {:.0}), I can't tell what is there.",
                    at.x, at.y
                ),
            },
            _ => Verdict::AskFirst { preview },
        },
        Verdict::Allow => match named {
            Some(e) if drop && DROP_DELETES.is_match(&e.name) => ask(e),
            _ => Verdict::Allow,
        },
        other => other,
    }
}

/// The start question: the goal as a sentence, then what will happen.
pub fn start_preview(goal: &str) -> String {
    let goal = goal.trim();
    if goal.is_empty() {
        EMPTY_GOAL_NOTE.to_string()
    } else if goal.ends_with(['.', '?', '!']) {
        format!("{goal} {START_NOTE}")
    } else {
        format!("{goal}. {START_NOTE}")
    }
}

/// Model text as it goes in the log: one line, at most 200 characters.
fn capped(text: &str) -> String {
    let line = one_line(text);
    if line.chars().count() <= LOG_TEXT_CAP {
        return line;
    }
    let cut: String = line.chars().take(LOG_TEXT_CAP - 1).collect();
    format!("{cut}…")
}

fn centre(r: &Rect) -> Point {
    Point {
        x: r.x + r.width / 2.0,
        y: r.y + r.height / 2.0,
    }
}

fn is_button(e: &Element) -> bool {
    e.role.ends_with("Button") || e.role == "AXCheckBox"
}

/// True if the focused element's window (or, with no focus, any window) has a
/// default button the helper couldn't read.
fn default_unknown(elements: &[Element], focused: Option<&Element>) -> bool {
    match focused {
        Some(f) => {
            f.default_button_unknown
                || elements.iter().any(|e| {
                    e.default_button_unknown
                        && e.app_bundle == f.app_bundle
                        && e.window_title == f.window_title
                })
        }
        None => elements.iter().any(|e| e.default_button_unknown),
    }
}

/// Default buttons in the focused element's window, or every default button
/// when that can't be told.
fn default_buttons(elements: &[Element], focused: Option<&Element>) -> Vec<Element> {
    let all: Vec<&Element> = elements.iter().filter(|e| e.default_button).collect();
    let same_window: Vec<&Element> = match focused {
        Some(f) => all
            .iter()
            .copied()
            .filter(|e| e.app_bundle == f.app_bundle && e.window_title == f.window_title)
            .collect(),
        None => vec![],
    };
    let pick = if same_window.is_empty() {
        all
    } else {
        same_window
    };
    pick.into_iter().cloned().collect()
}

/// Screen text as one line, so it can't pose as another outline entry.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The element list for the model: at most 400 entries, never-show windows
/// and notification banners left out.
pub(crate) fn outline(elements: &[Element], never_show: &NeverShow) -> String {
    elements
        .iter()
        .filter(|e| !never_show.hides(e) && !is_notification_owner(&e.app_bundle))
        .take(OUTLINE_CAP)
        .map(|e| {
            let mut notes = String::new();
            if e.secure {
                notes.push_str(" [password box]");
            }
            if !e.enabled {
                notes.push_str(" [disabled]");
            }
            if e.default_button {
                notes.push_str(" [default button]");
            }
            format!(
                "{} {} \"{}\" at {:.0},{:.0} size {:.0}x{:.0} in \"{}\"{notes}",
                one_line(&e.id.0),
                one_line(&e.role),
                one_line(&e.name),
                e.frame.x,
                e.frame.y,
                e.frame.width,
                e.frame.height,
                one_line(&e.window_title),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn describe(action: &ComputerAction, target: Option<&Element>) -> String {
    let what = |fallback: String| match target {
        Some(e) if !e.name.is_empty() => format!("\"{}\"", e.name),
        _ => fallback,
    };
    match action {
        ComputerAction::Click {
            target: t,
            button,
            count,
        } => {
            let verb = match (button, count) {
                (Button::Right, _) => "Right-clicked",
                (_, 2) => "Double-clicked",
                _ => "Clicked",
            };
            let fallback = match t {
                Target::Point(p) => format!("at ({:.0}, {:.0})", p.x, p.y),
                Target::Element(id) => format!("item {}", id.0),
            };
            format!("{verb} {}", what(fallback))
        }
        ComputerAction::Drag { from, to } => {
            format!(
                "Dragged from ({:.0}, {:.0}) to ({:.0}, {:.0})",
                from.x, from.y, to.x, to.y
            )
        }
        ComputerAction::Scroll { dir, amount, .. } => {
            let d = match dir {
                Dir::Up => "up",
                Dir::Down => "down",
                Dir::Left => "left",
                Dir::Right => "right",
            };
            format!("Scrolled {d} {amount}")
        }
        // The log is kept for 7 days, so it never holds what was typed.
        ComputerAction::Type { text } => {
            let field = match target {
                Some(e) if !e.name.is_empty() => format!("\"{}\"", one_line(&e.name)),
                _ => "the focused field".into(),
            };
            let n = text.chars().count();
            let unit = if n == 1 { "character" } else { "characters" };
            format!("Typed {n} {unit} into {field}")
        }
        ComputerAction::Press { combo } => format!("Pressed {combo}"),
        ComputerAction::OpenApp { name } => format!("Opened {name}"),
        ComputerAction::Look { .. } => "Looked at the screen again.".into(),
        ComputerAction::Done { summary } => format!("Finished: {summary}"),
        ComputerAction::GiveUp { reason } => format!("Gave up: {reason}"),
        ComputerAction::AskUser { question } => format!("Asked you: {question}"),
        ComputerAction::Act { node, action, .. } => format!("Did {action} on {node}"),
        ComputerAction::Verb { verb, .. } => format!("Did {verb}"),
        ComputerAction::ReadText { node, .. } => format!("Read {node}"),
        ComputerAction::ReadChildren { node, .. } => format!("Read on in {node}"),
        ComputerAction::TeachShow { marks } => {
            let n = marks.iter().map(Mark::drawn).sum::<usize>();
            format!("Showed {n} teaching marks")
        }
        ComputerAction::TeachClear => "Took the teaching marks away".into(),
    }
}

// ------------------------------------------------------------ test stand-ins

/// A clock that only moves when told to.
pub struct FakeClock {
    now: Mutex<Instant>,
}

impl Default for FakeClock {
    fn default() -> Self {
        Self {
            now: Mutex::new(Instant::now()),
        }
    }
}

impl FakeClock {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn advance(&self, by: Duration) {
        let mut now = self.now.lock().unwrap_or_else(|e| e.into_inner());
        *now += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What the fake model was shown on one call.
#[derive(Debug, Clone, Default)]
pub struct ModelCall {
    pub goal: String,
    pub png: Vec<u8>,
    pub outline: String,
    pub history: Vec<String>,
    /// The text loop's turns (`next_action_turns`); empty otherwise.
    pub turns: Vec<Turn>,
    /// The picture sent, if any (`next_action` always sends one).
    pub picture: Option<Vec<u8>>,
    /// True for a `next_action_turns` call.
    pub by_turns: bool,
    /// True for a `next_lesson_turns` call (do-it-yourself mode).
    pub lesson: bool,
}

type Hook = Box<dyn Fn(usize) + Send + Sync>;

/// Scripted model: answers from a queue, and says it can't answer when empty.
#[derive(Default)]
pub struct FakeVisionModel {
    replies: Mutex<VecDeque<Result<(String, Value), ModelError>>>,
    texts: Mutex<VecDeque<Result<String, ModelError>>>,
    described: Mutex<Vec<ModelCall>>,
    extras: Mutex<VecDeque<usize>>,
    last_extra: Mutex<usize>,
    calls: Mutex<Vec<ModelCall>>,
    hook: Mutex<Option<Hook>>,
    /// What each answer says it used, in order (none: no usage).
    usages: Mutex<VecDeque<Option<Usage>>>,
    last_usage: Mutex<Option<Usage>>,
    /// The `text_loop` of each calibration call, in order.
    calibrations: Mutex<Vec<bool>>,
    calibration_usage: Mutex<Option<Usage>>,
}

impl FakeVisionModel {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&self, tool: &str, args: Value) {
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(Ok((tool.into(), args)));
    }
    /// Queues an answer for the next `describe`.
    pub fn push_text(&self, text: &str) {
        self.texts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(Ok(text.into()));
    }
    pub fn push_text_error(&self, e: ModelError) {
        self.texts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(Err(e));
    }
    /// Like `push`, and says the answer also carried `extra` unused tool calls.
    pub fn push_with_extras(&self, tool: &str, args: Value, extra: usize) {
        self.push(tool, args);
        self.extras
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(extra);
    }
    /// What each `describe` was shown (the goal is empty).
    pub fn describe_calls(&self) -> Vec<ModelCall> {
        self.described
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn push_error(&self, e: ModelError) {
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(Err(e));
    }
    /// Runs `f(call_number)` (from 0) while the model "thinks", before it answers,
    /// so a test can change the screen between the look and the action.
    pub fn on_call(&self, f: impl Fn(usize) + Send + Sync + 'static) {
        *self.hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
    }
    pub fn calls(&self) -> Vec<ModelCall> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Queues what the next answer says it used (`last_usage`).
    pub fn push_usage(&self, usage: Option<Usage>) {
        self.usages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(usage);
    }
    /// What every calibration call says it used.
    pub fn set_calibration_usage(&self, usage: Option<Usage>) {
        *self
            .calibration_usage
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = usage;
    }
    /// The `text_loop` of each calibration call so far.
    pub fn calibrations(&self) -> Vec<bool> {
        self.calibrations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[async_trait]
impl VisionModel for FakeVisionModel {
    async fn next_action(
        &self,
        goal: &str,
        screenshot_png: &[u8],
        outline: &str,
        history: &[String],
    ) -> Result<(String, Value), ModelError> {
        self.answer(ModelCall {
            goal: goal.into(),
            png: screenshot_png.to_vec(),
            outline: outline.into(),
            history: history.to_vec(),
            picture: Some(screenshot_png.to_vec()),
            ..ModelCall::default()
        })
    }

    async fn next_action_turns(
        &self,
        goal: &str,
        turns: &[Turn],
        picture: Option<&[u8]>,
    ) -> Result<(String, Value), ModelError> {
        self.answer(ModelCall {
            goal: goal.into(),
            png: picture.map(<[u8]>::to_vec).unwrap_or_default(),
            turns: turns.to_vec(),
            picture: picture.map(<[u8]>::to_vec),
            by_turns: true,
            ..ModelCall::default()
        })
    }

    async fn next_lesson_turns(
        &self,
        goal: &str,
        turns: &[Turn],
        picture: Option<&[u8]>,
    ) -> Result<(String, Value), ModelError> {
        self.answer(ModelCall {
            goal: goal.into(),
            png: picture.map(<[u8]>::to_vec).unwrap_or_default(),
            turns: turns.to_vec(),
            picture: picture.map(<[u8]>::to_vec),
            by_turns: true,
            lesson: true,
            ..ModelCall::default()
        })
    }

    async fn describe(&self, screenshot_png: &[u8], outline: &str) -> Result<String, ModelError> {
        self.described
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(ModelCall {
                goal: String::new(),
                png: screenshot_png.to_vec(),
                outline: outline.into(),
                picture: Some(screenshot_png.to_vec()),
                ..ModelCall::default()
            });
        self.texts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or(Err(ModelError::BadReply))
    }

    /// Recorded with `describe`'s calls, with no picture; answers from the
    /// same queue.
    async fn describe_outline(&self, outline: &str) -> Result<String, ModelError> {
        self.described
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(ModelCall {
                outline: outline.into(),
                ..ModelCall::default()
            });
        self.texts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or(Err(ModelError::BadReply))
    }

    fn ignored_extra_actions(&self) -> usize {
        std::mem::take(&mut *self.last_extra.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn last_usage(&self) -> Option<Usage> {
        self.last_usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    async fn calibrate(&self, _goal: &str, text_loop: bool) -> Result<Option<Usage>, ModelError> {
        self.calibrations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(text_loop);
        Ok(*self
            .calibration_usage
            .lock()
            .unwrap_or_else(|e| e.into_inner()))
    }
}

impl FakeVisionModel {
    /// Records `call`, runs the hook, then answers from the queue.
    fn answer(&self, call: ModelCall) -> Result<(String, Value), ModelError> {
        let n = {
            let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
            calls.push(call);
            calls.len() - 1
        };
        if let Some(hook) = self.hook.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            hook(n);
        }
        *self.last_extra.lock().unwrap_or_else(|e| e.into_inner()) = self
            .extras
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or(0);
        *self.last_usage.lock().unwrap_or_else(|e| e.into_inner()) = self
            .usages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .flatten();
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or(Err(ModelError::BadReply))
    }
}

/// What the model is told of an app that waits for the person's answer
/// (Task 24, option A).
pub fn waiting_words(app: &str) -> String {
    format!("Waiting for you to allow {app}: its windows are blacked out until you answer.")
}

/// The same on the device ("This device only"), where no picture is taken:
/// the app's windows are left out of the tree until the person answers.
pub fn waiting_hidden_words(app: &str) -> String {
    format!("Waiting for you to allow {app}: its windows are hidden until you answer.")
}

/// The same for a site (Task 44a), named as its browser reported it.
pub fn waiting_site_words(site: &str) -> String {
    format!("Waiting for you to allow {site}: its pages are hidden until you answer.")
}

/// A browser whose page can't be placed (Task 44a).
pub fn unknown_site_words(app: &str) -> String {
    format!("Plutos can't tell which website {app} shows, so its page is hidden.")
}
