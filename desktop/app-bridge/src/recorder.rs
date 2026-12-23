//! Voice recorder's page: what it shows ([`RecorderView`]), hears ([`RecorderEvent`]) and gets back.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The longest name of a recording, in characters.
pub const MAX_RECORDING_NAME: usize = 200;

/// Everything Voice recorder shows: the reply to `RecorderState`, and the event `recorder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct RecorderView {
    pub now: RecorderNow,
    /// How long the recording is so far.
    #[ts(type = "number")]
    pub ms: u64,
    /// Nothing while it isn't known which there are.
    pub mics: Option<Vec<RecorderMic>>,
    /// The one that is used, when there is one.
    pub mic: Option<u32>,
    /// The newest first.
    pub list: Vec<RecorderItem>,
    pub playing: Option<RecorderPlaying>,
    /// Something went wrong while nobody asked for anything: what, and what to do.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum RecorderNow {
    Idle,
    /// The microphone is on. It is off in the others.
    Recording,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct RecorderMic {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct RecorderItem {
    pub id: u32,
    pub name: String,
    /// Nothing while it isn't known.
    #[ts(type = "number | null")]
    pub ms: Option<u64>,
    /// In seconds since 1970.
    #[ts(type = "number")]
    pub made: u64,
    /// A crash cut it short, and the person hasn't said yet whether to keep it.
    pub rescued: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct RecorderPlaying {
    pub id: u32,
    /// Seconds from its start.
    pub at: u32,
}

/// The reply to `RecorderDelete`: it is in the Bin, and whether `RecorderUndo` brings it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct RecorderDeletedReply {
    pub undo: bool,
}

/// What the host tells Voice recorder's page on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum RecorderEvent {
    /// After every change.
    Recorder(RecorderView),
    /// About ten times a second while it records: how long it is, and how loud from 0 to 100.
    RecorderSound {
        #[ts(type = "number")]
        ms: u64,
        level: u8,
    },
    /// Each second while one plays.
    RecorderPlayed { at: u32 },
}
