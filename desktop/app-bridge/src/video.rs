//! What the Video player's page shows ([`VideoView`]) and hears ([`VideoEvent`]).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Half and double the usual speed, in percent.
pub const MIN_VIDEO_SPEED: u16 = 50;
pub const MAX_VIDEO_SPEED: u16 = 200;

/// The speed, in percent, that a media-controls rate (1.0 is the usual speed) asks for,
/// kept within the player's range. `None` for a rate that is no speed at all: not a
/// number, endless, zero or less (the player divides by its speed).
pub fn speed_of_rate(rate: f64) -> Option<u16> {
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    let (least, most) = (f64::from(MIN_VIDEO_SPEED), f64::from(MAX_VIDEO_SPEED));
    Some((rate * 100.0).round().clamp(least, most) as u16)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum VideoStatus {
    /// No video has been chosen.
    Empty,
    Opening,
    Playing,
    Paused,
    Ended,
    /// It can't play; the view's `words` say why.
    Failed,
}

/// Everything the page shows. Times are in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct VideoView {
    pub status: VideoStatus,
    /// The file's name, or nothing.
    pub name: String,
    #[ts(type = "number")]
    pub at: u64,
    /// Not every file says how long it is.
    #[ts(type = "number | null")]
    pub length: Option<u64>,
    pub can_seek: bool,
    pub volume: u8,
    pub muted: bool,
    /// In percent of the usual one.
    pub speed: u16,
    pub full_screen: bool,
    /// What each subtitle file beside the video is called.
    pub subtitles: Vec<String>,
    /// Which of them shows.
    pub track: Option<u8>,
    /// Where it carried on from, when it didn't start at the beginning.
    #[ts(type = "number | null")]
    pub resumed: Option<u64>,
    /// Why it can't play, or something else the person should know.
    pub words: Option<VideoWords>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct VideoWords {
    pub title: String,
    pub detail: String,
    /// Another player would help: `VideoGetPlayer` opens the App store on one.
    pub get_player: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum VideoEvent {
    /// Something other than the time has changed.
    Video(VideoView),
    /// How far it is.
    VideoAt {
        #[ts(type = "number")]
        at: u64,
    },
}
