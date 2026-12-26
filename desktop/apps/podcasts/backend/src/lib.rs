//! Podcasts' backend: the page's calls, on the store in
//! `pikko_apps_core::podcasts` (the shows followed, where someone stopped,
//! New, downloads and when a show may be checked).
//!
//! The rules it keeps (SPEC-0032):
//! - only the shows the person follows are fetched, and only the episodes
//!   they ask for;
//! - only over HTTPS ([`web::secure`]); a redirect never leaves HTTPS;
//! - nothing goes online until the person acts: following a show, opening
//!   the app (the page then asks `podcasts_check`), "Check now", Download
//!   and Play. A check takes only the shows the store says are due;
//! - the player reads downloaded files only.
//!
//! [`Desktop`] is what only the app host has (the network, the player, the
//! file chooser and the clock), so the tests run with a fake one.

pub mod web;

#[cfg(feature = "host")]
mod host;

/// The Podcasts app the app host runs: the library in the person's data
/// folder, libsoup, GStreamer and the desktop's file chooser.
#[cfg(feature = "host")]
pub fn new() -> impl App {
    host::app()
}

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pikko_apps_core::podcasts::library::{
    Check, Episode, Library, LibraryError, Problem, Show, download_path,
};
use pikko_apps_core::podcasts::opml;
use pikko_apps_core::podcasts::refresh::Response;
use plutos_app::{App, AppCtx, Call};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;
use uuid::Uuid;

/// The most a feed may be.
pub const MAX_FEED_BYTES: usize = 16 << 20;
/// The most an episode may be.
pub const MAX_EPISODE_BYTES: u64 = 2 << 30;
/// Where playing stopped is saved at least this often, in seconds.
pub const SAVE_EVERY: i64 = 10;
/// The most episodes of one show the page is sent.
pub const MAX_ROWS: usize = 500;
/// The longest description the page is sent, in characters.
pub const MAX_ABOUT: usize = 4000;
/// The speeds the player takes, in percent.
pub const SPEEDS: [u16; 6] = [80, 100, 120, 150, 180, 200];
/// How long played downloads may be kept, in days (0: always).
pub const KEEP_CHOICES: [u32; 4] = [0, 1, 7, 30];

const NOT_SECURE: &str =
    "This address isn't secure (it doesn't start with https), so Podcasts won't use it.";
const NOT_AN_ADDRESS: &str = "That isn't a show's address. Paste the address of its feed.";
const ALREADY: &str = "You already follow this show.";
const NO_SHOW: &str = "This show isn't there any more.";
const NO_EPISODE: &str = "This episode isn't there any more.";
const CANT_SAVE: &str = "Podcasts couldn't save that. Is the disk full?";
const NOT_A_LIST: &str = "That file isn't a list of shows (OPML).";
const OFFLINE: &str = "You're offline. Try again when you're connected.";
const NO_ANSWER: &str = "The show's server didn't answer. Try again later.";
const TOO_BIG: &str = "That file is too big for a podcast.";
const NOT_SOUND: &str = "This episode isn't a sound file.";
const CANT_PLAY: &str = "This episode can't be played.";
const NOT_A_FEED: &str = "That address isn't a podcast feed.";

/// What the Podcasts page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum PodcastsCall {
    /// The shows, New, the downloads and their space (a [`PodcastsView`]).
    PodcastsView,
    /// One show and its episodes, newest first (a [`PodcastsShowView`]).
    PodcastsShow {
        show: String,
    },
    /// Follows the show at the address the person pasted, and checks it at
    /// once. Answers `{ "show": id }`.
    PodcastsFollow {
        address: String,
    },
    /// Stops following a show; it waits in the bin, and Restore brings it back.
    PodcastsUnfollow {
        show: String,
    },
    PodcastsRestore {
        show: String,
    },
    /// Checks the shows that are due (a [`PodcastsChecked`]).
    PodcastsCheck,
    /// Downloads an episode, after any asked before it.
    PodcastsDownload {
        show: String,
        episode: String,
    },
    PodcastsDeleteDownload {
        show: String,
        episode: String,
    },
    /// Plays an episode from its download; downloads it first when needed.
    PodcastsPlay {
        show: String,
        episode: String,
    },
    PodcastsPause,
    PodcastsResume,
    /// Goes to this second of the episode playing.
    PodcastsSeek {
        seconds: u32,
    },
    /// Back (negative) or forward, in seconds.
    PodcastsSkip {
        seconds: i32,
    },
    /// The speed, in percent: one of [`SPEEDS`].
    PodcastsSpeed {
        percent: u16,
    },
    /// Pauses after this many minutes; 0 turns the timer off.
    PodcastsSleep {
        minutes: u16,
    },
    /// What is playing and downloading now (a [`PodcastsNow`]). The page asks
    /// every second while something plays or downloads.
    PodcastsNow,
    PodcastsPlayed {
        show: String,
        episode: String,
        played: bool,
    },
    /// Empties the New list.
    PodcastsClearNew,
    /// Shows and episodes whose words match (a list of [`PodcastsHit`]).
    PodcastsSearch {
        text: String,
    },
    /// Follows the shows in a list the person picks in the desktop's file
    /// chooser. Null when they picked none.
    PodcastsImport,
    /// Saves the list of shows where the person picks. Answers whether it was saved.
    PodcastsExport,
    /// How many days played downloads are kept: one of [`KEEP_CHOICES`].
    PodcastsKeep {
        days: u32,
    },
}

impl Call for PodcastsCall {
    fn namespace(&self) -> &'static str {
        "podcasts"
    }

    fn check(&self) -> Result<(), String> {
        let long = |s: &str, max: usize| {
            if s.len() > max {
                Err(format!("{} bytes, over {max}", s.len()))
            } else {
                Ok(())
            }
        };
        match self {
            PodcastsCall::PodcastsShow { show }
            | PodcastsCall::PodcastsUnfollow { show }
            | PodcastsCall::PodcastsRestore { show } => long(show, 64),
            PodcastsCall::PodcastsFollow { address } => long(address, 2048),
            PodcastsCall::PodcastsDownload { show, episode }
            | PodcastsCall::PodcastsDeleteDownload { show, episode }
            | PodcastsCall::PodcastsPlay { show, episode }
            | PodcastsCall::PodcastsPlayed { show, episode, .. } => {
                long(show, 64).and_then(|()| long(episode, 4096))
            }
            PodcastsCall::PodcastsSearch { text } => long(text, 200),
            PodcastsCall::PodcastsSpeed { percent } if !SPEEDS.contains(percent) => {
                Err(format!("speed {percent}"))
            }
            PodcastsCall::PodcastsSleep { minutes } if *minutes > 240 => {
                Err(format!("sleep {minutes}"))
            }
            PodcastsCall::PodcastsKeep { days } if !KEEP_CHOICES.contains(days) => {
                Err(format!("keep {days}"))
            }
            _ => Ok(()),
        }
    }
}

/// A show in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsShowRow {
    pub id: String,
    pub name: String,
    pub author: String,
    /// Episodes in New.
    pub new: u32,
    /// Not checked yet, or the last check failed: words for the person.
    pub note: Option<String>,
}

/// An episode, as a line of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsEpisodeRow {
    pub show: String,
    pub show_name: String,
    pub episode: String,
    pub title: String,
    /// Plain text, never HTML.
    pub about: String,
    /// Seconds since 1970.
    #[ts(type = "number | null")]
    pub published: Option<i64>,
    /// In seconds, when known.
    pub duration: Option<u32>,
    /// Where it stopped, in seconds.
    pub position: u32,
    pub played: bool,
    pub new: bool,
    /// No longer in the show's feed.
    pub gone: bool,
    /// The download's size, when downloaded.
    #[ts(type = "number | null")]
    pub downloaded: Option<u64>,
}

/// The reply to `podcasts_view`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsView {
    pub shows: Vec<PodcastsShowRow>,
    /// Newest first.
    pub new: Vec<PodcastsEpisodeRow>,
    pub downloads: Vec<PodcastsEpisodeRow>,
    /// Bytes the downloads take.
    #[ts(type = "number")]
    pub space: u64,
    /// Days played downloads are kept; 0: always.
    pub keep_days: u32,
}

/// The reply to `podcasts_show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsShowView {
    pub id: String,
    pub name: String,
    pub author: String,
    pub about: String,
    pub note: Option<String>,
    /// Newest first, at most [`MAX_ROWS`].
    pub episodes: Vec<PodcastsEpisodeRow>,
}

/// The reply to `podcasts_check`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsChecked {
    /// Shows asked.
    pub checked: u32,
    /// New episodes put in New.
    pub new: u32,
    /// Shows that couldn't be read, by name.
    pub failed: Vec<String>,
}

/// What is playing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsPlaying {
    pub show: String,
    pub show_name: String,
    pub episode: String,
    pub title: String,
    pub position: u32,
    pub duration: Option<u32>,
    pub paused: bool,
    /// In percent.
    pub speed: u16,
    /// Seconds before the sleep timer pauses it.
    pub sleep_left: Option<u32>,
}

/// An episode being downloaded, or waiting to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsGetting {
    pub show: String,
    pub episode: String,
    pub title: String,
    #[ts(type = "number")]
    pub done: u64,
    #[ts(type = "number | null")]
    pub total: Option<u64>,
    /// Waiting for the one before it.
    pub waiting: bool,
}

/// The reply to `podcasts_now`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsNow {
    pub playing: Option<PodcastsPlaying>,
    pub getting: Vec<PodcastsGetting>,
    /// What went wrong last, once: words for the person.
    pub problem: Option<String>,
}

/// A search result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct PodcastsHit {
    pub show: String,
    pub show_name: String,
    /// Null for the show itself.
    pub episode: Option<String>,
    pub title: String,
}

/// One answer from a server: what a single request got, redirects not followed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hop {
    pub status: u16,
    pub location: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub retry_after: Option<String>,
    pub content_type: Option<String>,
    /// The body of a feed (empty for a download, which went to its file).
    pub body: Vec<u8>,
    /// Bytes written, for a download.
    pub written: u64,
}

/// Why a request got no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Offline,
    NoAnswer,
    TooBig,
}

impl Fault {
    fn words(self) -> &'static str {
        match self {
            Fault::Offline => OFFLINE,
            Fault::NoAnswer => NO_ANSWER,
            Fault::TooBig => TOO_BIG,
        }
    }
}

/// What the player says now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerState {
    pub position: u32,
    pub duration: Option<u32>,
    pub paused: bool,
    pub ended: bool,
    pub failed: bool,
}

/// What only the app host has.
#[allow(async_fn_in_trait)]
pub trait Desktop: 'static {
    /// One GET of `address` (always HTTPS) with `headers`, redirects not
    /// followed; the body at most `max` bytes.
    async fn get(
        &self,
        address: &str,
        headers: &[(String, String)],
        max: usize,
    ) -> Result<Hop, Fault>;
    /// One GET of `address` whose body, on a 200, goes into the file `to`
    /// (at most `max` bytes); `progress` hears the bytes so far and the
    /// total when known.
    async fn download(
        &self,
        address: &str,
        to: &Path,
        max: u64,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<Hop, Fault>;
    /// Plays `file` from `from` seconds at `speed` percent, in place of anything playing.
    fn play(&self, file: &Path, from: u32, speed: u16) -> Result<(), String>;
    fn pause(&self);
    fn resume(&self);
    fn seek(&self, seconds: u32);
    fn speed(&self, percent: u16);
    fn stop(&self);
    fn player(&self) -> PlayerState;
    /// The bytes of a list of shows the person picks; `None` when they pick none.
    async fn pick_list(&self) -> Option<Vec<u8>>;
    /// Saves `text` where the person picks; `Ok(false)` when they pick nowhere.
    async fn save_list(&self, text: String) -> Result<bool, String>;
    /// Seconds since 1970.
    fn now(&self) -> i64;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    show: Uuid,
    episode: String,
    title: String,
    play_after: bool,
}

#[derive(Debug, Clone)]
struct Current {
    show: Uuid,
    show_name: String,
    episode: String,
    title: String,
    saved_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    keep_days: u32,
}

/// The Podcasts app.
pub struct Podcasts<D: Desktop> {
    library: Library,
    root: PathBuf,
    desktop: D,
    queue: RefCell<VecDeque<Job>>,
    getting: RefCell<Option<(Job, u64, Option<u64>)>>,
    working: Cell<bool>,
    checking: Cell<bool>,
    current: RefCell<Option<Current>>,
    speed: Cell<u16>,
    sleep_until: Cell<Option<i64>>,
    problem: RefCell<Option<String>>,
}

fn id_of(s: &str) -> Result<Uuid, String> {
    Uuid::parse_str(s).map_err(|_| NO_SHOW.to_owned())
}

fn lib_words(e: LibraryError) -> String {
    match e {
        LibraryError::NotAUrl => NOT_AN_ADDRESS,
        LibraryError::AlreadyFollowing(_) => ALREADY,
        LibraryError::NoSuchShow => NO_SHOW,
        LibraryError::NoSuchEpisode => NO_EPISODE,
        LibraryError::Io(_) => CANT_SAVE,
    }
    .to_owned()
}

fn io_words(_: std::io::Error) -> String {
    CANT_SAVE.to_owned()
}

fn to_value<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|_| CANT_SAVE.to_owned())
}

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}

fn show_note(s: &Show) -> Option<String> {
    let r = &s.refresh;
    if r.gone {
        Some("This show has ended its feed.".to_owned())
    } else if r.failures > 0 {
        Some("The last check didn't work. Podcasts will try again later.".to_owned())
    } else if r.succeeded.is_none() {
        Some("Not checked yet.".to_owned())
    } else {
        None
    }
}

fn row(show: &Show, e: &Episode) -> PodcastsEpisodeRow {
    PodcastsEpisodeRow {
        show: show.id.to_string(),
        show_name: show.name(),
        episode: e.id.clone(),
        title: if e.title.is_empty() {
            "Untitled episode".to_owned()
        } else {
            e.title.clone()
        },
        about: cut(&e.description, MAX_ABOUT),
        published: e.published,
        duration: e.duration,
        position: e.position,
        played: e.played,
        new: e.new,
        gone: e.gone,
        downloaded: e.download.as_ref().map(|d| d.bytes),
    }
}

impl<D: Desktop> Podcasts<D> {
    /// The app on the library in `root` (its `downloads` folder beside it).
    pub fn open(root: &Path, desktop: D) -> std::io::Result<Self> {
        let library = Library::open(root)?;
        fs::create_dir_all(root.join("downloads"))?;
        Ok(Podcasts {
            library,
            root: root.to_path_buf(),
            desktop,
            queue: RefCell::default(),
            getting: RefCell::default(),
            working: Cell::new(false),
            checking: Cell::new(false),
            current: RefCell::default(),
            speed: Cell::new(100),
            sleep_until: Cell::new(None),
            problem: RefCell::default(),
        })
    }

    pub fn desktop(&self) -> &D {
        &self.desktop
    }

    fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }

    fn settings(&self) -> Settings {
        fs::read(self.root.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn say(&self, words: &str) {
        *self.problem.borrow_mut() = Some(words.to_owned());
    }

    /// Deletes a download's file (relative to the downloads folder). Only a
    /// name the store made is accepted: no `..`, no absolute path.
    fn remove_file(&self, rel: &str) {
        if rel
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return;
        }
        let _ = fs::remove_file(self.downloads().join(rel));
    }

    /// The housekeeping done when the app starts: the bin emptied of shows
    /// unfollowed long ago, played downloads past their days deleted, and
    /// partial downloads left by a crash removed.
    pub fn tidy(&self) {
        if let Ok(files) = self.library.purge_deleted(SystemTime::now()) {
            files.iter().for_each(|f| self.remove_file(f));
        }
        let keep = self.settings().keep_days;
        if keep > 0
            && let Ok(old) = self.library.downloads_to_delete(self.desktop.now(), keep)
        {
            for (show, episode, file) in old {
                self.remove_file(&file);
                let _ = self.library.download_removed(show, &episode);
            }
        }
        if self.working.get() {
            return;
        }
        if let Ok(dirs) = fs::read_dir(self.downloads()) {
            for d in dirs.flatten() {
                if let Ok(files) = fs::read_dir(d.path()) {
                    for f in files.flatten() {
                        if f.file_name().to_string_lossy().ends_with(".part") {
                            let _ = fs::remove_file(f.path());
                        }
                    }
                }
            }
        }
    }

    pub fn view(&self) -> Result<PodcastsView, String> {
        let shows = self.library.shows().map_err(io_words)?;
        let mut downloads = Vec::new();
        let rows: Vec<PodcastsShowRow> = shows
            .iter()
            .map(|s| {
                downloads.extend(
                    s.episodes
                        .iter()
                        .filter(|e| e.download.is_some())
                        .map(|e| row(s, e)),
                );
                PodcastsShowRow {
                    id: s.id.to_string(),
                    name: s.name(),
                    author: s.author.clone(),
                    new: s.episodes.iter().filter(|e| e.new).count() as u32,
                    note: show_note(s),
                }
            })
            .collect();
        let new = self
            .library
            .new_episodes()
            .map_err(io_words)?
            .into_iter()
            .filter_map(|(id, e)| shows.iter().find(|s| s.id == id).map(|s| row(s, &e)))
            .take(MAX_ROWS)
            .collect();
        downloads.sort_by_key(|r| std::cmp::Reverse(r.published));
        Ok(PodcastsView {
            shows: rows,
            new,
            downloads,
            space: self.library.download_space().map_err(io_words)?,
            keep_days: self.settings().keep_days,
        })
    }

    pub fn show(&self, id: &str) -> Result<PodcastsShowView, String> {
        let s = self.library.show(id_of(id)?).map_err(lib_words)?;
        Ok(PodcastsShowView {
            id: s.id.to_string(),
            name: s.name(),
            author: s.author.clone(),
            about: cut(&s.description, MAX_ABOUT),
            note: show_note(&s),
            episodes: s
                .episodes
                .iter()
                .take(MAX_ROWS)
                .map(|e| row(&s, e))
                .collect(),
        })
    }

    /// Follows the show at `address` (made HTTPS) and checks it at once.
    pub async fn follow(&self, address: &str) -> Result<Value, String> {
        let trimmed = address.trim();
        let Some(secure) = web::secure(trimmed) else {
            return Err(if trimmed.contains("://") || trimmed.starts_with("feed:") {
                NOT_SECURE
            } else {
                NOT_AN_ADDRESS
            }
            .to_owned());
        };
        let id = self
            .library
            .follow(&secure, None, self.desktop.now())
            .map_err(lib_words)?;
        let checked = self.check(Some(id)).await;
        if !checked.failed.is_empty() {
            // Nothing could be read there: it isn't kept.
            let show = self.library.show(id).map_err(lib_words)?;
            if show.refresh.succeeded.is_none() {
                let _ = self.library.unfollow(id);
                let said = self.problem.borrow_mut().take();
                return Err(said.unwrap_or_else(|| NOT_A_FEED.to_owned()));
            }
        }
        Ok(json!({ "show": id.to_string() }))
    }

    /// One fetch of a feed, following HTTPS redirects, as the store's [`Response`].
    async fn fetch_feed(&self, c: &Check) -> Result<(Hop, Option<String>), Fault> {
        let Some(mut at) = web::secure(&c.url) else {
            return Ok((Hop::default(), None));
        };
        let headers: Vec<(String, String)> = c
            .headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        let mut permanent = true;
        for _ in 0..=web::MAX_REDIRECTS {
            let hop = self.desktop.get(&at, &headers, MAX_FEED_BYTES).await?;
            if !matches!(hop.status, 301 | 302 | 303 | 307 | 308) {
                let moved = (permanent && at != c.url).then_some(at);
                return Ok((hop, moved));
            }
            permanent &= matches!(hop.status, 301 | 308);
            match hop.location.as_deref().and_then(|l| web::redirect(&at, l)) {
                Some(next) => at = next,
                // A redirect off HTTPS, or nowhere: no answer.
                None => return Ok((Hop::default(), None)),
            }
        }
        Ok((Hop::default(), None))
    }

    /// Checks the shows that are due (only `only`, when given), one at a time.
    pub async fn check(&self, only: Option<Uuid>) -> PodcastsChecked {
        let mut out = PodcastsChecked::default();
        if self.checking.replace(true) {
            return out;
        }
        let due = self.library.due(self.desktop.now()).unwrap_or_default();
        for c in due.into_iter().filter(|c| only.is_none_or(|o| o == c.show)) {
            out.checked += 1;
            let name = self
                .library
                .show(c.show)
                .map(|s| s.name())
                .unwrap_or_default();
            let got = self.fetch_feed(&c).await;
            let (hop, moved) = match got {
                Ok(h) => h,
                Err(f) => {
                    self.say(f.words());
                    (Hop::default(), None)
                }
            };
            let r = Response {
                status: hop.status,
                etag: hop.etag.as_deref(),
                last_modified: hop.last_modified.as_deref(),
                retry_after: hop.retry_after.as_deref(),
                moved_to: moved.as_deref(),
                body: &hop.body,
            };
            match self.library.refreshed(c.show, &r, self.desktop.now()) {
                Ok(done) => {
                    out.new += done.new as u32;
                    if let Some(p) = done.problem
                        && p != Problem::Gone
                    {
                        if p == Problem::NotAFeed {
                            self.say(NOT_A_FEED);
                        }
                        out.failed.push(name);
                    }
                }
                Err(_) => out.failed.push(name),
            }
        }
        self.checking.set(false);
        out
    }

    fn episode(&self, show: &str, episode: &str) -> Result<(Show, Episode), String> {
        let s = self.library.show(id_of(show)?).map_err(lib_words)?;
        let e = s.episode(episode).cloned().ok_or(NO_EPISODE.to_owned())?;
        Ok((s, e))
    }

    /// Puts an episode in the download queue, then downloads until the queue
    /// is empty (unless another call already is).
    pub async fn download(
        &self,
        show: &str,
        episode: &str,
        play_after: bool,
    ) -> Result<Value, String> {
        let (s, e) = self.episode(show, episode)?;
        let job = Job {
            show: s.id,
            episode: e.id.clone(),
            title: e.title.clone(),
            play_after,
        };
        {
            let running = self.getting.borrow();
            let mut q = self.queue.borrow_mut();
            let same = |j: &Job| j.show == job.show && j.episode == job.episode;
            if let Some(j) = q.iter_mut().find(|j| same(j)) {
                j.play_after |= play_after;
            } else if running.as_ref().is_none_or(|(j, ..)| !same(j)) {
                q.push_back(job);
            }
        }
        self.work().await;
        Ok(Value::Null)
    }

    async fn work(&self) {
        if self.working.replace(true) {
            return;
        }
        loop {
            let Some(job) = self.queue.borrow_mut().pop_front() else {
                break;
            };
            *self.getting.borrow_mut() = Some((job.clone(), 0, None));
            let got = self.get_one(&job).await;
            *self.getting.borrow_mut() = None;
            match got {
                Ok(()) if job.play_after => {
                    if let Err(w) = self.play(&job.show.to_string(), &job.episode) {
                        self.say(&w);
                    }
                }
                Ok(()) => {}
                Err(w) => self.say(&w),
            }
        }
        self.working.set(false);
    }

    async fn get_one(&self, job: &Job) -> Result<(), String> {
        let s = self.library.show(job.show).map_err(lib_words)?;
        let e = s
            .episode(&job.episode)
            .cloned()
            .ok_or(NO_EPISODE.to_owned())?;
        let rel = download_path(s.id, &e);
        let file = self.downloads().join(&rel);
        if e.download.is_some() && file.exists() {
            return Ok(());
        }
        let known = !rel.ends_with(".media");
        let part = file.with_extension(format!(
            "{}.part",
            file.extension().and_then(|x| x.to_str()).unwrap_or("media")
        ));
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(io_words)?;
        }
        let mut at = web::secure(&e.audio.url).ok_or(NOT_SECURE.to_owned())?;
        let progress = |done: u64, total: Option<u64>| {
            if let Some((_, d, t)) = self.getting.borrow_mut().as_mut() {
                *d = done;
                *t = total;
            }
        };
        for _ in 0..=web::MAX_REDIRECTS {
            let hop = self
                .desktop
                .download(&at, &part, MAX_EPISODE_BYTES, &progress)
                .await
                .map_err(|f| {
                    let _ = fs::remove_file(&part);
                    f.words().to_owned()
                })?;
            match hop.status {
                301 | 302 | 303 | 307 | 308 => {
                    let _ = fs::remove_file(&part);
                    at = hop
                        .location
                        .as_deref()
                        .and_then(|l| web::redirect(&at, l))
                        .ok_or(NOT_SECURE.to_owned())?;
                }
                200 => {
                    if !web::is_sound(hop.content_type.as_deref(), known) {
                        let _ = fs::remove_file(&part);
                        return Err(NOT_SOUND.to_owned());
                    }
                    fs::rename(&part, &file).map_err(io_words)?;
                    return self
                        .library
                        .downloaded(s.id, &e.id, hop.written, self.desktop.now())
                        .map_err(lib_words);
                }
                _ => {
                    let _ = fs::remove_file(&part);
                    return Err(NO_ANSWER.to_owned());
                }
            }
        }
        Err(NO_ANSWER.to_owned())
    }

    pub fn delete_download(&self, show: &str, episode: &str) -> Result<(), String> {
        let (s, e) = self.episode(show, episode)?;
        if self
            .current
            .borrow()
            .as_ref()
            .is_some_and(|c| c.show == s.id && c.episode == e.id)
        {
            self.stop_playing();
        }
        if let Some(d) = &e.download {
            self.remove_file(&d.file);
        }
        self.library
            .download_removed(s.id, &e.id)
            .map_err(lib_words)
    }

    /// Plays an episode from its download. Answers `{"downloading": true}`
    /// when it has to be downloaded first; it plays when that is done.
    pub fn play(&self, show: &str, episode: &str) -> Result<Value, String> {
        let (s, e) = self.episode(show, episode)?;
        let file = e.download.as_ref().map(|d| self.downloads().join(&d.file));
        let Some(file) = file.filter(|f| f.is_file()) else {
            if e.download.is_some() {
                let _ = self.library.download_removed(s.id, &e.id);
            }
            return Ok(json!({ "downloading": true }));
        };
        self.save_position();
        let from = if e.played { 0 } else { e.position };
        self.desktop.play(&file, from, self.speed.get())?;
        *self.current.borrow_mut() = Some(Current {
            show: s.id,
            show_name: s.name(),
            episode: e.id.clone(),
            title: e.title.clone(),
            saved_at: self.desktop.now(),
        });
        let _ = self
            .library
            .set_position(s.id, &e.id, from, None, self.desktop.now());
        Ok(json!({ "downloading": false }))
    }

    /// Keeps where the episode playing is now.
    fn save_position(&self) {
        let mut cur = self.current.borrow_mut();
        let Some(c) = cur.as_mut() else {
            return;
        };
        let p = self.desktop.player();
        let now = self.desktop.now();
        let _ = self
            .library
            .set_position(c.show, &c.episode, p.position, p.duration, now);
        c.saved_at = now;
    }

    fn stop_playing(&self) {
        self.save_position();
        self.desktop.stop();
        *self.current.borrow_mut() = None;
        self.sleep_until.set(None);
    }

    pub fn pause(&self) {
        self.desktop.pause();
        self.save_position();
    }

    /// What is playing and downloading now. Also where the timers run: the
    /// position is saved every [`SAVE_EVERY`] seconds, the sleep timer
    /// pauses, and an episode that ended is marked played.
    pub fn now(&self) -> PodcastsNow {
        let now = self.desktop.now();
        let mut p = self.desktop.player();
        if self.current.borrow().is_some() {
            if p.failed {
                self.say(CANT_PLAY);
                self.desktop.stop();
                *self.current.borrow_mut() = None;
            } else if p.ended {
                if let Some(c) = self.current.borrow_mut().take() {
                    let end = p.duration.unwrap_or(p.position).max(p.position);
                    let _ = self
                        .library
                        .set_position(c.show, &c.episode, end, Some(end), now);
                }
                self.desktop.stop();
                self.sleep_until.set(None);
            } else {
                if self.sleep_until.get().is_some_and(|t| t <= now) {
                    self.sleep_until.set(None);
                    self.desktop.pause();
                    p.paused = true;
                    self.save_position();
                }
                let stale = self
                    .current
                    .borrow()
                    .as_ref()
                    .is_some_and(|c| now - c.saved_at >= SAVE_EVERY);
                if stale {
                    self.save_position();
                }
            }
        }
        let playing = self.current.borrow().as_ref().map(|c| PodcastsPlaying {
            show: c.show.to_string(),
            show_name: c.show_name.clone(),
            episode: c.episode.clone(),
            title: c.title.clone(),
            position: p.position,
            duration: p.duration,
            paused: p.paused,
            speed: self.speed.get(),
            sleep_left: self
                .sleep_until
                .get()
                .map(|t| u32::try_from((t - now).max(0)).unwrap_or(0)),
        });
        let mut getting: Vec<PodcastsGetting> = self
            .getting
            .borrow()
            .iter()
            .map(|(j, done, total)| PodcastsGetting {
                show: j.show.to_string(),
                episode: j.episode.clone(),
                title: j.title.clone(),
                done: *done,
                total: *total,
                waiting: false,
            })
            .collect();
        getting.extend(self.queue.borrow().iter().map(|j| PodcastsGetting {
            show: j.show.to_string(),
            episode: j.episode.clone(),
            title: j.title.clone(),
            done: 0,
            total: None,
            waiting: true,
        }));
        PodcastsNow {
            playing,
            getting,
            problem: self.problem.borrow_mut().take(),
        }
    }

    pub fn search(&self, text: &str) -> Result<Vec<PodcastsHit>, String> {
        let hits = self.library.search(text).map_err(io_words)?;
        let shows = self.library.shows().map_err(io_words)?;
        Ok(hits
            .into_iter()
            .filter_map(|h| {
                let s = shows.iter().find(|s| s.id == h.show)?;
                let title = match &h.episode {
                    Some(e) => s.episode(e)?.title.clone(),
                    None => s.name(),
                };
                Some(PodcastsHit {
                    show: s.id.to_string(),
                    show_name: s.name(),
                    episode: h.episode,
                    title,
                })
            })
            .collect())
    }

    /// Follows the shows in a list, each made HTTPS. Nothing is fetched here:
    /// the page's next check does it.
    pub async fn import(&self) -> Result<Value, String> {
        let Some(bytes) = self.desktop.pick_list().await else {
            return Ok(Value::Null);
        };
        let read = opml::read(&bytes).map_err(|_| NOT_A_LIST.to_owned())?;
        let (mut added, mut already, mut skipped) = (0u32, 0u32, read.skipped);
        for o in read.shows {
            let Some(u) = web::secure(&o.url) else {
                skipped += 1;
                continue;
            };
            match self
                .library
                .follow(&u, o.title.as_deref(), self.desktop.now())
            {
                Ok(_) => added += 1,
                Err(LibraryError::AlreadyFollowing(_)) => already += 1,
                Err(LibraryError::Io(_)) => return Err(CANT_SAVE.to_owned()),
                Err(_) => skipped += 1,
            }
        }
        Ok(json!({ "added": added, "already": already, "skipped": skipped }))
    }

    pub async fn export(&self) -> Result<Value, String> {
        let text = self.library.export_opml().map_err(io_words)?;
        self.desktop.save_list(text).await.map(Value::Bool)
    }

    pub fn keep(&self, days: u32) -> Result<(), String> {
        let json =
            serde_json::to_vec(&Settings { keep_days: days }).map_err(|_| CANT_SAVE.to_owned())?;
        fs::write(self.root.join("settings.json"), json).map_err(io_words)?;
        self.tidy();
        Ok(())
    }
}

impl<D: Desktop> App for Podcasts<D> {
    type Call = PodcastsCall;

    async fn handle(&self, call: PodcastsCall, _ctx: &AppCtx) -> Result<Value, String> {
        use PodcastsCall as C;
        match call {
            C::PodcastsView => to_value(self.view()?),
            C::PodcastsShow { show } => to_value(self.show(&show)?),
            C::PodcastsFollow { address } => self.follow(&address).await,
            C::PodcastsUnfollow { show } => {
                let id = id_of(&show)?;
                if self.current.borrow().as_ref().is_some_and(|c| c.show == id) {
                    self.stop_playing();
                }
                self.library.unfollow(id).map_err(lib_words)?;
                Ok(Value::Null)
            }
            C::PodcastsRestore { show } => {
                self.library.restore(id_of(&show)?).map_err(lib_words)?;
                Ok(Value::Null)
            }
            C::PodcastsCheck => to_value(self.check(None).await),
            C::PodcastsDownload { show, episode } => self.download(&show, &episode, false).await,
            C::PodcastsDeleteDownload { show, episode } => {
                self.delete_download(&show, &episode).map(|()| Value::Null)
            }
            C::PodcastsPlay { show, episode } => {
                let r = self.play(&show, &episode)?;
                if r["downloading"] == true {
                    // The queue plays it once it's in; the page follows
                    // along with `podcasts_now`.
                    self.download(&show, &episode, true).await?;
                }
                Ok(r)
            }
            C::PodcastsPause => {
                self.pause();
                Ok(Value::Null)
            }
            C::PodcastsResume => {
                self.desktop.resume();
                Ok(Value::Null)
            }
            C::PodcastsSeek { seconds } => {
                self.desktop.seek(seconds);
                self.save_position();
                Ok(Value::Null)
            }
            C::PodcastsSkip { seconds } => {
                let p = self.desktop.player();
                let to = i64::from(p.position) + i64::from(seconds);
                let max = i64::from(p.duration.unwrap_or(u32::MAX));
                self.desktop.seek(to.clamp(0, max) as u32);
                Ok(Value::Null)
            }
            C::PodcastsSpeed { percent } => {
                self.speed.set(percent);
                self.desktop.speed(percent);
                Ok(Value::Null)
            }
            C::PodcastsSleep { minutes } => {
                self.sleep_until
                    .set((minutes > 0).then(|| self.desktop.now() + i64::from(minutes) * 60));
                Ok(Value::Null)
            }
            C::PodcastsNow => to_value(self.now()),
            C::PodcastsPlayed {
                show,
                episode,
                played,
            } => {
                self.library
                    .set_played(id_of(&show)?, &episode, played)
                    .map_err(lib_words)?;
                Ok(Value::Null)
            }
            C::PodcastsClearNew => {
                self.library.clear_new(None).map_err(lib_words)?;
                Ok(Value::Null)
            }
            C::PodcastsSearch { text } => to_value(self.search(&text)?),
            C::PodcastsImport => self.import().await,
            C::PodcastsExport => self.export().await,
            C::PodcastsKeep { days } => self.keep(days).map(|()| Value::Null),
        }
    }

    fn starting(&self) {
        self.tidy();
    }
}
