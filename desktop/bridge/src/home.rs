//! The conversation home's own types.
//!
//! The job types mirror `pikko_ipc`'s (agentd's wire types, which stay free
//! of ts-rs) with the same serde shapes, so the host converts with
//! `serde_json` and a test here checks each pair reads the other's JSON.
//! Times are seconds since 1970 as `u32` (no 64-bit numbers cross the bridge).

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::event::RingKind;

/// What a standing job's run may touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeScope {
    Files,
    Documents,
    Apps,
    Storage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeDay {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

/// When a job runs, in the person's local time. `at` is "HH:MM".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeSchedule {
    Daily { at: String },
    Weekly { day: HomeDay, at: String },
    Manual,
}

/// A job as the confirmed card gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeJobSpec {
    pub name: String,
    pub what: String,
    pub schedule: HomeSchedule,
    pub looks_at: Vec<HomeScope>,
    pub does: String,
    pub asks_first: Vec<String>,
    pub never: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeJobState {
    Idle,
    Running,
    Waiting,
    Paused,
}

/// One job in the rail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeJob {
    pub id: Uuid,
    pub name: String,
    pub what: String,
    pub schedule: HomeSchedule,
    pub looks_at: Vec<HomeScope>,
    pub does: String,
    pub asks_first: Vec<String>,
    pub never: Vec<String>,
    /// `"brief"` for the morning brief.
    pub builtin: Option<String>,
    pub state: HomeJobState,
    pub step: Option<u32>,
    pub of: Option<u32>,
    /// One line of plain words about what it is doing or did last.
    pub status: String,
    pub last_run_unix: Option<u32>,
    pub next_run_unix: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeJobEventKind {
    Started,
    Progress,
    Result,
    Question,
    Failed,
    Brief,
    /// Agent mode: a run's changes grew or changed (counts only; the lines
    /// come from `review_open`).
    Review,
}

/// What a suggestion for a repeated job offers (`pikko_ipc::OfferKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeOfferKind {
    /// Run a job the person runs by hand on a schedule.
    Schedule,
    /// A small app that keeps a job's results on one page.
    App,
}

/// The person's answer to a suggestion card (`pikko_ipc::OfferChoice`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeOfferAnswer {
    Make,
    NotNow,
    Never,
}

/// What a job card's button does to a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeJobAct {
    Pause,
    Resume,
    Delete,
    RunNow,
}

/// Which app a file card's button opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeOpenWith {
    /// The app the desktop uses for that kind of file (Office, Viewer…).
    Default,
    /// Files, showing the folder it is in.
    Files,
    /// A terminal.
    Terminal,
}

/// One file in an answer. `token` is the host's own handle for it (valid for
/// this session and kept in the saved thread by the host); the page never
/// sees a path. `folder` is the last two folders' names, for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeFile {
    pub token: String,
    pub name: String,
    pub folder: String,
    pub size_kb: Option<u32>,
    pub modified_unix: Option<u32>,
}

/// An alarm or a timer in an answer. `name` is the person's own text, shown as
/// a text node only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeClockRow {
    pub id: u32,
    pub kind: RingKind,
    /// "7:00", or "10 minute timer".
    pub title: String,
    /// "Weekdays", or "Ready at 15:20".
    pub when: String,
    pub on: bool,
    pub name: Option<String>,
}

/// What a button on the row of an alarm or a timer does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeClockAct {
    /// Opens Clock, at this alarm.
    Change,
    /// Switches the alarm off, or stops the timer.
    TurnOff,
}

/// How the assistant runs, for the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeAssistantMode {
    /// In the cloud, with the person's key.
    Cloud,
    /// On this computer only (no key, or "This device only").
    Device,
    /// agentd isn't running.
    Off,
}

// -------------------------------------------------------------- the review
//
// Agent mode's Review card.
// These mirror `pikko_ipc`'s review types with the same serde shapes; sizes
// and times are narrowed here (`size_kb`, `u32` seconds), so the host
// converts field by field and a test checks the enums read each other's JSON.

/// Where a review card stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeReviewState {
    Open,
    Accepted,
    PartlyUndone,
    AllUndone,
    /// Left unanswered for 60 days: the changes stay.
    ClosedKept,
}

/// What kind of change a review line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeChange {
    Created,
    Edited,
    Moved,
    Ran,
    Screen,
    Drafted,
    Scheduled,
    Trashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeLineState {
    Kept,
    Undone,
    FailedToUndo,
    Conflict,
}

/// What the person chose for a change they edited after the run did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum HomeConflict {
    KeepMine,
    PutOriginalBack,
}

/// One change in a review. Folders are home-relative names, never a path
/// the page could open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeReviewLine {
    pub id: Uuid,
    pub what: HomeChange,
    pub label: String,
    pub app: String,
    pub state: HomeLineState,
    pub summary_line: String,
    pub from_dir: Option<String>,
    pub to_dir: Option<String>,
    pub size_kb: Option<u32>,
    /// The first lines of a small text file.
    pub preview: Option<String>,
}

/// An undo waiting for a yes: it also puts back `also` later changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeReviewAsk {
    pub line: Uuid,
    pub also: u32,
}

/// A run's review: the reply to `review_open`, `review_undo` and
/// `review_accept`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct HomeReview {
    pub run: Uuid,
    pub job: Option<Uuid>,
    pub label: String,
    pub state: HomeReviewState,
    pub lines: Vec<HomeReviewLine>,
    /// Some of what the run did could not be read back from disk.
    pub damaged: bool,
    /// When the undo area lets go of the originals (30 days after accepting).
    pub keep_until_unix: Option<u32>,
    pub ask: Option<HomeReviewAsk>,
    /// A plain sentence about what the last request did.
    pub notice: String,
}
