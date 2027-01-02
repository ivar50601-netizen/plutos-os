//! The wire protocol between agentd and its clients (the `pikko` command and the
//! desktop shell): one JSON object per line.
//!
//! Compatibility rule: Pikko 0.3.0 is in the field, so changes are additive only.
//! Every new field is optional with a default and is left out of the JSON when it
//! holds its default, so unchanged messages are byte-identical to 0.3.0.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Bumped whenever the protocol gains something a client may want to detect.
///
/// 4: the `snapshot` request, `on_behalf` wrapper, `progress`, `question` and
/// `question_closed` events, and `by` on history items (phone control).
///
/// 5: `pap_dump` (Plutos Agent Protocol).
///
/// 6: `approve_always` and the `pap_grant` event (the rights of apps, PAP),
/// with the `pap_reading` event and `pap_stop_reading` (the looking dot),
/// and `show_me` on `do` (do-it-yourself mode), and the `question_picture`
/// event (approval cards that show the real button), and the `connector_*`
/// requests with the `connectors` reply (connectors, SPEC-0033; the
/// `connectors` feature word). Protocol 6 isn't in a release yet, so all of them are
/// in it.
pub const PROTOCOL_VERSION: u32 = 6;

/// The `features` word of an agentd that takes `show_me` on `do`. A client
/// checks for it first: an agentd from before it would read the line as an
/// ordinary `do`, and act.
pub const FEATURE_SHOW_ME: &str = "show_me";

/// The `features` word of an agentd that counts repeated jobs and answers
/// `Repeats`, `RepeatsSet`, `RepeatsClear` and `OfferAnswer`.
pub const FEATURE_REPEAT_OFFERS: &str = "repeat_offers";
/// The `features` word of an agentd that answers the `connector_*` requests.
pub const FEATURE_CONNECTORS: &str = "connectors";

pub mod app_rights;
pub mod pap_rights;
pub use pap_rights::GrantUntil;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    #[default]
    JustDoesIt,
    AsksFirst,
    Off,
    UserOnly,
}

/// Where a piece of work runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Where {
    Device,
    Cloud,
}

/// The tools an app may ask for with `Request::Invoke`. `music.play_mix`,
/// `apps.make`, `apps.change` and `docs.export` are deliberately absent: they
/// are reached only through the ask router, and the apps' own Export buttons
/// run `pikko-export` inside the module. agentd refuses any other tool, and
/// each app's own `Invoker` list is a subset of this one.
pub const INVOCABLE: &[&str] = &[
    "docs.create",
    "docs.rewrite",
    "apps.install",
    "apps.uninstall",
    "apps.update",
    "apps.remove_made",
];

/// A secret that never shows up in `Debug` output. On the wire it is a plain string.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(s: impl Into<String>) -> Self {
        SecretString(s.into())
    }

    /// The secret itself. Call only where it goes straight to its store.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[hidden]")
    }
}

/// The secret is overwritten before its memory is given back.
impl Drop for SecretString {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.0));
    }
}

/// Overwrites a string's bytes with zeros, then frees it. For text that held
/// a secret, such as the request line it arrived in.
pub fn wipe(s: String) {
    let mut bytes = s.into_bytes();
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, aligned, exclusive reference. A volatile
        // write is never optimised away, though the memory is freed next.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

/// The kind of work a model is chosen for. `Chat` always uses the default
/// model; the rest can each be given their own in agentd's `[models]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Chat,
    Document,
    Sheet,
    Slides,
    App,
    Rewrite,
}

/// An app the person made, as listed by `Request::MadeApps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeApp {
    pub id: String,
    pub name: String,
    pub version: u32,
    pub updated_unix: u64,
}

/// The most one request line to agentd may take, newline included. A longer
/// line is refused with one error. agentd reads with it, and the browser
/// helper cuts page text to fit under it, so the two can't drift.
pub const MAX_REQUEST_LINE_BYTES: usize = 64 * 1024;

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ask {
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        stream: bool,
        /// Structured reply kinds this client can show (`"file_results"`,
        /// `"clock_rows"`).
        /// A 0.3.0 client never sends it, so its bytes are unchanged.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        accept: Vec<String>,
    },
    Approve {
        id: Uuid,
    },
    /// A yes that is kept: the answer "Always" to a question that offers it
    /// (an app's first-use question). Any other question is refused, and
    /// stays waiting. An older agentd answers `Error` to this unknown type.
    ApproveAlways {
        id: Uuid,
    },
    Decline {
        id: Uuid,
    },
    Undo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change_id: Option<Uuid>,
    },
    History,
    Tiers,
    SetTier {
        action: String,
        tier: Tier,
    },
    /// The user confirms their settings after damage was found.
    ClearSafeMode,
    /// Ask to permanently empty the recoverable area (goes through approval).
    EmptyStaging,
    /// The "This device only" switch.
    SetDeviceOnly {
        on: bool,
    },
    /// Ask for the daemon's current state.
    Status,
    /// Keep the connection open and receive events as they happen.
    Subscribe,
    /// Store the cloud key (goes straight to the secret store).
    SetCloudKey {
        key: SecretString,
    },
    /// An app asks for one of the few tools it may use (see agentd's
    /// `INVOCABLE` list). It goes through the same approval, snapshot and
    /// history path as any other action. An approval it raises belongs to the
    /// daemon, not to this connection: the shell answers it with `Approve` or
    /// `Decline` on its own connection.
    Invoke {
        tool: String,
        args: serde_json::Value,
    },
    /// Choose the model for one kind of work (written to agentd's config).
    SetJobModel {
        job: Job,
        model: String,
    },
    /// List the apps the person made.
    MadeApps,
    /// Summarise a web page's text (the browser extension asks for this).
    SummarisePage {
        title: String,
        text: String,
    },
    /// Ask for one single-line shell command and what each part means. The
    /// model is offered no tools and nothing is run. An older agentd answers
    /// `Error` to this unknown type.
    SuggestCommand {
        text: String,
    },
    /// Set the monthly cloud spending limit, in whole US dollars (1 to 1000).
    SetCloudCap {
        usd_per_month: u32,
    },
    /// The assistant's saved choices.
    GetPrefs,
    /// Change one saved choice.
    SetPref {
        pref: AiPref,
    },
    /// This month's cloud spend and the recent cloud calls.
    Spend,
    /// Ask the on-device model to sort open windows into named groups.
    GroupWindows {
        windows: Vec<WindowBrief>,
    },
    /// Look at the screen (or one window) and describe it. Asks first, with
    /// the per-look cloud sentence.
    Look {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<String>,
    },
    /// Work towards a goal on the screen, step by step.
    Do {
        goal: String,
        /// Allow this session while the screen is shared or a call is on.
        #[serde(default, skip_serializing_if = "is_false")]
        allow_while_shared: bool,
        /// Do-it-yourself mode: the assistant points at each step and the
        /// person does it; it never clicks or types. Left out when false, so
        /// an older line is byte-identical.
        #[serde(default, skip_serializing_if = "is_false")]
        show_me: bool,
    },
    /// Stop the running screen session.
    Stop,
    /// List the questions still waiting for an answer.
    Pending,
    /// Standing jobs (feature `standing_jobs`): make one from a confirmed
    /// job card. An older agentd answers `Error` to these unknown types.
    JobCreate {
        job: JobSpec,
    },
    /// The standing jobs, as `Response::Jobs`.
    JobList,
    /// Stop a job's schedule (a running run finishes). The morning brief is
    /// turned off this way.
    JobPause {
        id: Uuid,
    },
    JobResume {
        id: Uuid,
    },
    /// Delete a job (the built-in morning brief can only be paused).
    JobDelete {
        id: Uuid,
    },
    /// Run a job once now, whatever its schedule says ("Try it once now").
    JobRunNow {
        id: Uuid,
    },
    /// One picture of the screen for a client that shows it (the phone link):
    /// redacted exactly like what `Look` sends the model, about 720 pixels
    /// wide, JPEG at quality 60. Refused while screen access is off. Nothing
    /// goes to a model, so it asks nothing. An older agentd answers `Error`
    /// to this unknown type.
    Snapshot,
    /// The merged desktop tree as JSON, redacted exactly like what the model
    /// would read (`pikko pap dump`). `window` keeps only windows with that
    /// title. Refused while screen access is off. Nothing goes to a model or
    /// off the device, so it asks nothing. An older agentd answers `Error`
    /// to this unknown type.
    PapDump {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<String>,
    },
    /// The looking dot's "Stop reading <App>": the running screen session
    /// stops reading and using that app until it ends, as if the person had
    /// said no: see, see text, act and pixels are taken away, and only
    /// teach stays. Nothing is saved. It only ever takes rights away.
    /// Answered `Done` in plain words, also when no session runs. An older
    /// agentd answers `Error` to this unknown type.
    PapStopReading {
        app_id: String,
    },
    /// The full text of one waiting question, as a one-item `Pending` reply
    /// (empty when it is not waiting). Covers every kind of question, which
    /// `Pending` does not: it lists screen questions only.
    QuestionDetails {
        id: Uuid,
    },
    /// The approvals the assistant itself is holding (a cleanup, an app
    /// install, ...), as a `Pending` reply, oldest first; empty when none
    /// waits. `Pending` leaves these out and keeps doing so: a paired phone
    /// and the desktop read it, and what they see does not change. An older
    /// agentd answers `Error` to this unknown type.
    PendingApprovals,
    /// Run `request` on behalf of `from` (a phone's name), so History can say
    /// who asked. It changes nothing else: the request goes through the same
    /// tiers, approvals and limits. Wrapping a wrapper is refused. The name is
    /// cleaned and cut to 40 characters.
    OnBehalf {
        from: String,
        request: Box<Request>,
        /// The phone's own id at the link, which stays when its name changes.
        /// It tells apart two phones of the same name (what "cancel it" means
        /// is kept for each). An older link leaves it out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone: Option<String>,
    },
    /// Agent mode (feature `agent_mode`): the review of one run, as
    /// `Response::ReviewState`. An older agentd answers `Error`.
    ReviewOpen {
        run: Uuid,
    },
    /// Put back one change (`line`) or, with no line, every change the run
    /// made. A line that also needs later changes to the same place put back
    /// first is only done once `confirm` is true; until then the answer
    /// carries `ask` and nothing is changed. `choice` settles a line the
    /// person changed after the run did.
    ReviewUndo {
        run: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<Uuid>,
        #[serde(default, skip_serializing_if = "is_false")]
        confirm: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<ConflictChoice>,
    },
    /// Accept the run's changes: the card closes and the 30-day clock starts.
    ReviewAccept {
        run: Uuid,
    },
    /// Agent mode (feature `agent_mode`): stop every job at once. Pauses
    /// every job's schedule, cancels every running run (each closes its
    /// changes into a review), and declines every approval a job is waiting
    /// on. Answered with `Response::AllStopped`. It undoes nothing. An older
    /// agentd answers `Error`.
    StopAll,
    /// Suggestions for repeated jobs (feature `repeat_offers`): the answer to
    /// an offer card. `Make` puts the job on the offered schedule, or asks to
    /// make the offered app (`apps.make` still asks first). An older agentd
    /// answers `Error` to these unknown types.
    OfferAnswer {
        id: Uuid,
        answer: OfferChoice,
    },
    /// The switch, what was noticed and which jobs fill an app, as
    /// `Response::Repeats`.
    Repeats,
    /// Turn suggestions on or off (off by default). Off counts nothing.
    RepeatsSet {
        on: bool,
    },
    /// Forget everything noticed, every "don't suggest" and every job that
    /// fills an app. The switch stays as it is.
    RepeatsClear,
    /// Connectors (SPEC-0033): the remote MCP servers added, as
    /// `Response::Connectors`. An older agentd answers `Error` to these.
    ConnectorList,
    /// Add a remote MCP server by its address (`https`, or `http` to this
    /// computer). Its tools are listed and registered; nothing is called. A
    /// token the service gave goes straight to the key store.
    ConnectorAdd {
        address: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<SecretString>,
    },
    /// Remove a connector, its tools and its saved token.
    ConnectorRemove {
        id: String,
    },
    /// Let a connector's change tools be used (each still asks), or take
    /// that back. A new connector may only read.
    ConnectorAllowChanges {
        id: String,
        on: bool,
    },
    /// List a connector's tools again and accept what they say now (after
    /// "changed what its tools do").
    ConnectorRefresh {
        id: String,
    },
}

/// The person's answer to an offer card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfferChoice {
    Make,
    /// Hide this offer; the same job is quiet for 4 weeks.
    NotNow,
    /// Never offer anything for this job again, until Clear.
    Never,
}

/// What an offer is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfferKind {
    /// Run a job the person runs by hand on a schedule.
    Schedule,
    /// A small app that keeps a job's results on one page.
    App,
}

/// An offer for a job the person repeats (`Response::Offer`). Its words are a
/// fixed template and the job's own name; no model writes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferView {
    pub id: Uuid,
    /// The job it is about.
    pub job: Uuid,
    pub kind: OfferKind,
    pub text: String,
    /// The Make button's words ("Run it for me", "Make it").
    pub make_label: String,
}

/// One job Plutos noticed, for Settings: its name and on how many days in
/// the last 4 weeks it ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticedJob {
    pub job: Uuid,
    pub name: String,
    pub days: u32,
}

/// A job that fills a made app's data folder, with the person's yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobFeed {
    pub job: Uuid,
    pub name: String,
    pub app: String,
}

/// The reply to `Repeats`, `RepeatsSet` and `RepeatsClear`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepeatsView {
    pub on: bool,
    /// Why some offers can't come now, in plain words; empty when all can.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noticed: Vec<NoticedJob>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds: Vec<JobFeed>,
}

/// What a connector's tool does, as Plutos reads it (never lower than its
/// words say, whatever the server claims).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorKind {
    Read,
    Change,
    Send,
    Delete,
    Pay,
}

/// One tool of a connector, as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorToolView {
    /// The server's name for it (its own word, cleaned).
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub kind: ConnectorKind,
    /// The assistant may use it now (it still asks each time).
    pub usable: bool,
    /// Why not, or what to know, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One connector, as listed. Never carries its token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorView {
    pub id: String,
    /// The name it gave itself, or its host.
    pub name: String,
    pub address: String,
    pub has_token: bool,
    pub changes_allowed: bool,
    pub added_unix: u64,
    /// A tool changed what it says it does; it is held until refreshed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub changed: bool,
    pub tools: Vec<ConnectorToolView>,
}

/// The reply to every `Connector*` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorsView {
    pub connectors: Vec<ConnectorView>,
    /// "This device only" is on, so no connector is used.
    pub device_only: bool,
    /// What just happened, in plain words, for the request that changed something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What the person chose for a change they edited after the run did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictChoice {
    /// Leave the file as it is now and close the line.
    KeepMine,
    /// The file as it is now goes to the undo area, and the original returns.
    PutOriginalBack,
}

/// Where a review card stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Open,
    Accepted,
    PartlyUndone,
    AllUndone,
    /// Left unanswered for 60 days: the changes stay.
    ClosedKept,
}

/// What kind of change a review line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeWhat {
    Created,
    Edited,
    Moved,
    Ran,
    Screen,
    Drafted,
    Scheduled,
    Trashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineState {
    Kept,
    Undone,
    FailedToUndo,
    Conflict,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    #[default]
    Direct,
    Pointer,
}

/// One change in a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewLine {
    pub id: Uuid,
    pub what: ChangeWhat,
    /// The file or folder's name.
    pub label: String,
    pub app: String,
    #[serde(default, skip_serializing_if = "is_direct")]
    pub via: Via,
    pub state: LineState,
    /// One plain sentence about the line, or why it could not be put back.
    pub summary_line: String,
    /// Where it was and where it is, as home-relative folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The first lines of a small text file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_id: Option<Uuid>,
}

fn is_direct(v: &Via) -> bool {
    *v == Via::Direct
}

/// An undo that is waiting for a yes: it also puts back `also` later changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoAsk {
    pub line: Uuid,
    pub also: u32,
}

/// The review of one run (the reply to the `Review*` requests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewView {
    pub run: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Uuid>,
    pub label: String,
    pub state: ReviewStatus,
    pub lines: Vec<ReviewLine>,
    /// Some of what the run did could not be read back from disk.
    #[serde(default, skip_serializing_if = "is_false")]
    pub damaged: bool,
    /// When the undo area lets go of the originals (30 days after accepting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_until_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<UndoAsk>,
    /// A plain sentence about what the last request did, if it needs saying.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notice: String,
}

/// What a standing job's run may touch. Each is a fixed set of tools in
/// agentd; a tool outside the job's scopes is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Files,
    Documents,
    Apps,
    Storage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

/// When a standing job runs, in the person's local time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobSchedule {
    /// Every day at `at` ("08:00", 24 hour clock).
    Daily { at: String },
    /// Every week on `day` at `at`.
    Weekly { day: Weekday, at: String },
    /// Only when asked ("Try it once now").
    Manual,
}

/// A standing job as the person confirmed it on the job card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub name: String,
    /// What to do, in the person's own words.
    pub what: String,
    pub schedule: JobSchedule,
    /// What the run may touch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub looks_at: Vec<Scope>,
    /// What it does, in plain words (shown on the card).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub does: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks_first: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never: Vec<String>,
    /// Agent mode (feature `agent_mode`): what the job may change without
    /// asking. With none, every change asks, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<Box<RunGrant>>,
}

/// The run grant of a job (agent mode, design 7.1): reversible changes inside
/// it run without asking, and the review card is the approval. It is fixed
/// when the run starts; widening it takes a new job card.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RunGrant {
    /// Folders the file tools may change (at most 8; each inside the home
    /// folder, never the home folder itself).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// The kinds of work that may run without asking, such as `files`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// When the grant ends (unix seconds); none lasts as long as the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_unix: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Idle,
    Running,
    /// A run is waiting for the person's OK.
    Waiting,
    Paused,
}

/// One standing job, as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobView {
    pub id: Uuid,
    #[serde(flatten)]
    pub spec: JobSpec,
    /// `"brief"` for the built-in morning brief.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<String>,
    pub state: JobState,
    /// A running job's step and how many there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u32>,
    /// One line of plain words about what it is doing or did last.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub runs_today: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobEventKind {
    Started,
    Progress,
    Result,
    /// The run needs the person: `approval` is the executor's approval id.
    Question,
    Failed,
    /// The morning brief: `lines` are its bullets.
    Brief,
    /// Agent mode: the run's changes grew or changed. `text` counts them and
    /// never names a file; the details come from `Request::ReviewOpen`.
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Brief,
    Chatty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Formality {
    Friendly,
    Formal,
}

/// Whether a note may be sent to the cloud when the person presses
/// Summarise. `Ask` (the default) means they have not chosen yet, so nothing
/// is sent until they do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotesCloud {
    #[default]
    Ask,
    Allow,
    Never,
}

/// The exact `Refused` message agentd gives to a Notes Summarise request when
/// the person has not yet chosen whether notes may go to the cloud. The Notes
/// app answers it by asking them; nothing was sent.
pub const NOTES_CLOUD_CONSENT_NEEDED: &str = "pikko:notes-cloud-consent-needed";

/// One assistant choice to change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiPref {
    CloudModel(String),
    SpendCapUsd(f64),
    Tone(Tone),
    Formality(Formality),
    AssistantName(String),
    WindowSort(bool),
    ShowMeHow(bool),
    NotesCloud(NotesCloud),
    CloudFolderAdd(String),
    CloudFolderRemove(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefsView {
    pub cloud_model: String,
    pub spend_cap_usd: f64,
    pub tone: Tone,
    pub formality: Formality,
    pub assistant_name: String,
    pub window_sort: bool,
    pub show_me_how: bool,
    #[serde(default)]
    pub notes_cloud: NotesCloud,
    pub cloud_folders: Vec<String>,
}

/// One cloud call, as shown in the log. Never holds the prompt or the reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudLogItem {
    pub at_unix: u64,
    pub model: String,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendView {
    pub month_usd: f64,
    pub cap_usd: f64,
    pub recent: Vec<CloudLogItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowBrief {
    pub id: u64,
    pub app: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowGroup {
    pub name: String,
    pub ids: Vec<u64>,
}

/// A question waiting for `approve <id>` or `decline <id>`, from any connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingQuestion {
    pub id: Uuid,
    pub summary: String,
    pub details: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve_label: Option<String>,
    #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Where>,
}

/// The last line of every question about a risky screen step (a send,
/// delete or spend by name), on every card: this computer's, which may
/// also show its picture (`QuestionPicture`), and a phone's, which never
/// does.
pub const CHECK_ON_COMPUTER: &str = "Check the screen on your computer before you approve.";

/// The last line of a question about a send, delete or spend on a web page
/// (Task 44f), and of every question about a spend, in an app as on a page
/// (Task 45m, D6): only this computer, which shows the real button, can say
/// yes to it. pikko-link refuses a phone's yes to a question with this
/// line, and agentd refuses one sent on behalf of a phone whatever it says.
pub const APPROVE_ON_COMPUTER: &str = "Approve this on your computer.";

/// Where a screen session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Starting,
    Running,
    Paused,
    HandedOver,
    Done,
    GaveUp,
    Stopped,
    LimitReached,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    pub phase: SessionPhase,
    pub text: String,
    pub step: u32,
    #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Where>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<String>,
}

/// What kind of thing a recorded change touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Files,
    Setting,
    System,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryItem {
    pub at_unix: u64,
    pub summary: String,
    pub undoable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ChangeKind>,
    /// Who asked, when it was not the person at the computer (a phone's name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierItem {
    pub action: String,
    pub tier: Tier,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusInfo {
    pub protocol: u32,
    pub version: String,
    pub device_only: bool,
    pub cloud_configured: bool,
    /// Set (with a plain-words reason) while the daemon is in safe mode.
    pub safe_mode: Option<String>,
    pub locked: bool,
    /// True while a cloud request is out, so a client that connects (or
    /// reconnects) mid-request shows the cloud from the start.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cloud_in_use: bool,
    /// Optional things this agentd can do (`suggest`, `file_results`), so a
    /// client can detect them. Left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// The monthly cloud spending limit in US dollars. Left out by an older
    /// agentd, which has a fixed limit it doesn't report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_usd_per_month: Option<f64>,
    /// A screen session is running (or waiting for an answer), so a client
    /// that connects mid-session knows (the shell keeps Settings from
    /// changing the apps' rights until it ends). Left out when false; an
    /// older agentd never says, and a client that must fail closed treats
    /// that as unknown.
    #[serde(default, skip_serializing_if = "is_false")]
    pub screen_session: bool,
}

/// One piece of a suggested command and what it means, in plain words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestionPart {
    pub bit: String,
    pub means: String,
}

/// One file found by the read-only file search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHit {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockKind {
    Alarm,
    Timer,
}

/// An alarm or a timer, as a row that can be changed or turned off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockRow {
    /// Its number in `org.pikkoos.Ringer1`.
    pub id: u32,
    pub kind: ClockKind,
    /// "7:00", or "10 minute timer".
    pub title: String,
    /// "Weekdays", or "Ready at 15:20".
    pub when: String,
    /// A timer always is.
    pub on: bool,
    /// What the person called it. Only for a client at the computer itself,
    /// and only while it isn't locked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// How an approval ended; see [`Response::ApprovalSettled`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settled {
    Approved,
    Declined,
    Expired,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Response {
    Done {
        message: String,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change_id: Option<Uuid>,
        /// What a tool produced for the caller, when it produced anything.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
    },
    NeedsApproval {
        id: Uuid,
        summary: String,
        details: Vec<String>,
        /// Other things asked for in the same request that haven't been run yet.
        #[serde(default)]
        not_run: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approve_label: Option<String>,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    Refused {
        message: String,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    /// The answer to `SuggestCommand`. Never run by agentd.
    Suggestion {
        command: String,
        parts: Vec<SuggestionPart>,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    /// The answer to an `Ask` that accepted `"file_results"`, when the answer
    /// is a list of files found by the read-only file search.
    FileResults {
        message: String,
        files: Vec<FileHit>,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    /// The answer to an `Ask` that accepted `"clock_rows"`, when it is about
    /// alarms or timers. `message` is what to say with the rows, perhaps
    /// nothing. Any other client gets the same in words, as `Done`.
    ClockRows {
        message: String,
        rows: Vec<ClockRow>,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    History(Vec<HistoryItem>),
    Tiers(Vec<TierItem>),
    Error {
        message: String,
    },
    /// Event: work has started, and where it runs once that is known.
    Working {
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    Status(StatusInfo),
    MadeApps(Vec<MadeApp>),
    Prefs(PrefsView),
    Spend(SpendView),
    WindowGroups(Vec<WindowGroup>),
    /// Event: the cloud is (or has stopped being) in use.
    CloudUse {
        active: bool,
    },
    /// Event: the "This device only" switch changed.
    DeviceOnly {
        on: bool,
    },
    /// Event: something was changed (or undone).
    Changed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change_id: Option<Uuid>,
        summary: String,
    },
    /// What the screen looked like, in words.
    Looked {
        description: String,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
    },
    /// Where a screen session is.
    Session(SessionView),
    /// The questions waiting for an answer.
    Pending(Vec<PendingQuestion>),
    /// Event: an approval ended (approved and run, declined, expired or
    /// failed). `id` is the one in the `NeedsApproval` it settles, so the app
    /// that raised it can match. `result` is the tool's result, at most 4 KB.
    ApprovalSettled {
        id: Uuid,
        how: Settled,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change_id: Option<Uuid>,
    },
    /// The standing jobs (the reply to `JobList`, `JobCreate` and the other
    /// job requests, and an event whenever any of them changes).
    Jobs(Vec<JobView>),
    /// The connectors (the reply to every `Connector*` request).
    Connectors(ConnectorsView),
    /// A run's review (the reply to the `Review*` requests).
    ReviewState(ReviewView),
    /// The reply to `StopAll`: how many jobs were paused, how many running
    /// runs were stopped, and how many waiting approvals were declined.
    AllStopped {
        jobs: u32,
        runs: u32,
        approvals: u32,
    },
    /// Event: a standing job's run reports (see [`JobEventKind`]).
    JobEvent {
        id: Uuid,
        /// One run's id: every event of a run carries it.
        run: Uuid,
        kind: JobEventKind,
        text: String,
        /// The brief's bullets, or a result's list; left out when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<u32>,
        /// With `Question`: the approval waiting, the same id as the
        /// `NeedsApproval` event published with it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<Uuid>,
    },
    /// Event: a session moved on. The plain-words text of the step and the
    /// phase, for a client that only wants progress. Sent with every change of
    /// the `Session` view.
    Progress {
        phase: SessionPhase,
        step: u32,
        text: String,
    },
    /// Event: a question is waiting for `approve <id>` or `decline <id>`.
    /// `summary` is the question's short sentence; its `details` can name
    /// files, so they are not in events: `QuestionDetails` asks for them.
    /// `expires_in_secs` is how long it waits.
    Question {
        id: Uuid,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approve_label: Option<String>,
        #[serde(rename = "where", default, skip_serializing_if = "Option::is_none")]
        place: Option<Where>,
        expires_in_secs: u64,
    },
    /// Event, just before the `NeedsApproval` of question `id` (a send,
    /// delete or spend of a screen session by name): what it would press,
    /// as it was on screen when the question was asked. One PNG, base64
    /// text, cut from the same picture of the screen a look takes, with the
    /// same parts blacked out (password fields, never-readable and hidden
    /// windows, protected panes). It is for the person on this computer, so
    /// no Pixels switch is needed. It is never in `Pending` or
    /// `QuestionDetails`, pikko-link never passes it to a phone, no model is
    /// sent it, and no subscriber is sent it while the screen is locked. The
    /// dock drops it when the question closes (`QuestionClosed`). A client
    /// that doesn't know it shows the question without it; the question's
    /// own lines still say to check the screen.
    QuestionPicture {
        id: Uuid,
        png_base64: String,
    },
    /// Event: that question was answered (from anywhere), or ran out of time.
    QuestionClosed {
        id: Uuid,
        how: Settled,
    },
    /// The answer to `Snapshot`: one JPEG, base64 text, with its size in pixels.
    Snapshot {
        width: u32,
        height: u32,
        jpeg_base64: String,
    },
    /// The answer to `PapDump`: the tree as JSON text.
    PapDump {
        json: String,
    },
    /// Event: the person let Plutos read and use an app (its first-use
    /// question): `rights` is a bitmask of [`pap_rights::Rights`], for this
    /// screen session or `always`. The shell, the only writer of the rights
    /// table and of `pap-rights.toml`, passes it on.
    ///
    /// With `site` (Task 44a), the person let Plutos read and use that site
    /// (`https://mail.example.com`, as the browser reported it) in browser
    /// `app_id`: the shell keeps it under `[sites]`. A site never has more
    /// rights than its browser. An older shell would ignore the field and
    /// take it as a grant to the browser itself, which could raise a browser
    /// that may only be read; agentd and the shell ship together, so none
    /// meets the other.
    PapGrant {
        app_id: String,
        rights: u8,
        until: GrantUntil,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<String>,
    },
    /// Event, just before the `NeedsApproval` of question `id`: it takes
    /// a third answer, "Always" (`ApproveAlways`), and its decline is
    /// called `decline_label` (an app's first-use question: "This time",
    /// "Always", "No"). A client that doesn't know it shows two answers.
    PapAsk {
        id: Uuid,
        always_label: String,
        decline_label: String,
    },
    /// Event: the apps whose windows the running screen session reads now
    /// (its trees, natively or through accessibility), sent each time the
    /// list changes, and empty when it reads none or the session ends. The
    /// shell's looking dot shows while it isn't empty, and offers "Stop
    /// reading" for each (`PapStopReading`).
    PapReading {
        apps: Vec<PapReadingApp>,
    },
    /// Event, right after the `Result` of the run that made the repeat: an
    /// offer for a job the person repeats (feature `repeat_offers`).
    Offer(OfferView),
    /// The reply to `Repeats`, `RepeatsSet` and `RepeatsClear`.
    Repeats(RepeatsView),
}

/// One app a screen session reads (`Response::PapReading`): its id (as the
/// rights name it) and its name for people (the desktop entry's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PapReadingApp {
    pub app_id: String,
    pub name: String,
    /// For a browser, the site of the page read (`mail.example.com`, as
    /// people read it), so the looking dot names it (Task 44a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
}
