//! What Podcasts' page shows ([`PodcastsView`]), hears ([`PodcastsEvent`]) and gets back.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// The longest address and episode ID, in bytes.
pub const MAX_PODCASTS_ADDRESS: usize = 2048;
/// The longest search, in characters.
pub const MAX_PODCASTS_QUERY: usize = 200;
/// The most episodes one list holds.
pub const MAX_PODCASTS_LISTED: u32 = 10_000;
/// The slowest and the fastest, in percent.
pub const PODCASTS_SPEEDS: std::ops::RangeInclusive<u8> = 80..=200;
/// The longest sleep timer, in minutes.
pub const MAX_PODCASTS_SLEEP: u8 = 120;
/// The longest played downloads can be kept before they are deleted, in days.
pub const MAX_PODCASTS_KEEP: u16 = 365;

/// The reply to `PodcastsState`, and the event `podcasts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsView {
    /// Another number whenever a show or an episode changed, so an open list is asked for again.
    pub revision: u32,
    /// By name.
    pub shows: Vec<PodcastsShow>,
    /// How many episodes are in the "New" list.
    pub new: u32,
    pub player: Option<PodcastsPlayer>,
    /// What is to be downloaded, in order.
    pub downloads: Vec<PodcastsDownload>,
    /// The space the downloaded episodes take, in bytes.
    #[ts(type = "number")]
    pub space: u64,
    /// Played downloads are deleted after this many days; null is never.
    pub keep_days: Option<u16>,
}

/// An episode on its way to this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsDownload {
    pub show: Uuid,
    pub episode: String,
    /// It is the one that is being fetched.
    pub on: bool,
    /// In bytes.
    #[ts(type = "number")]
    pub done: u64,
    #[ts(type = "number | null")]
    pub size: Option<u64>,
    /// Why it stopped, in words.
    pub problem: Option<String>,
    /// It waits for the person, as the connection may cost money.
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsShow {
    pub id: Uuid,
    pub name: String,
    /// Its picture, relative to the page.
    pub art: Option<String>,
    pub new: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PodcastsPlay {
    Paused,
    /// It is meant to play, and waits for the server.
    Waiting,
    Playing,
}

/// The episode in the player, when this was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsPlayer {
    pub show: Uuid,
    pub episode: String,
    pub title: String,
    pub show_name: String,
    pub play: PodcastsPlay,
    pub position_s: u32,
    pub length_s: Option<u32>,
    /// In percent.
    pub speed: u8,
    /// What is left of the sleep timer.
    pub sleep_s: Option<u32>,
    /// Why it stopped, in words.
    pub problem: Option<String>,
}

/// A list of episodes the page can show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PodcastsWhich {
    New,
    /// What is on this computer, or on its way.
    Downloads,
    Show(Uuid),
    Search(String),
}

/// The reply to `PodcastsList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsListReply {
    /// For one show: who makes it and what it is about.
    pub about: Option<PodcastsAbout>,
    /// For a search: the shows it found.
    pub shows: Vec<Uuid>,
    pub episodes: Vec<PodcastsEpisode>,
    /// How many there are in all.
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsAbout {
    pub author: String,
    /// Plain text, with line breaks.
    pub text: String,
    /// Why there is nothing new, when checking the show keeps failing.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsEpisode {
    pub show: Uuid,
    pub id: String,
    pub title: String,
    /// In seconds since 1970.
    #[ts(type = "number | null")]
    pub published: Option<i64>,
    pub length_s: Option<u32>,
    /// Where the person stopped.
    pub position_s: u32,
    pub played: bool,
    pub new: bool,
    /// The size of its file, when it is on this computer.
    #[ts(type = "number | null")]
    pub bytes: Option<u64>,
    /// This computer can play its kind.
    pub can_play: bool,
}

/// The reply to `PodcastsFollow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsFollowed {
    pub show: Uuid,
    /// It was followed before.
    pub already: bool,
}

/// The reply to `PodcastsImport`; null when the person chose no file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PodcastsImported {
    pub added: u32,
    pub already: u32,
    /// Lines that aren't the address of a show.
    pub skipped: u32,
}

/// What the host tells Podcasts' page on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PodcastsEvent {
    Podcasts(PodcastsView),
    /// How far a download is.
    PodcastsDownload(PodcastsDownload),
}
