//! The shows someone follows and what they've done with each episode, one JSON file per show.
//!
//! Following a show only records its address; it's due for a check at once, and the first
//! answer fills it in. Refreshing a feed never loses where someone stopped, what they played or
//! what they downloaded, also when the feed reorders, renames, changes its IDs or moves.

use super::feed::{self, Audio, Feed, FeedEpisode, FeedError};
use super::refresh::{self, Answer, Response, State};
use super::{fold, normalise_url, opml};
use crate::drafts::{sync_dir, write_atomic};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

/// How long an unfollowed show waits in the bin.
pub const BIN_DAYS: u64 = 30;
/// Episodes published longer ago than this aren't "new" when they first appear.
pub const NEW_FOR: i64 = 14 * 86_400;
/// The most search results.
pub const MAX_HITS: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Show {
    pub id: Uuid,
    pub url: String,
    /// The name from a list of shows, until the feed gives one.
    pub title_hint: Option<String>,
    pub title: String,
    pub author: String,
    pub description: String,
    pub link: Option<String>,
    pub image: Option<String>,
    pub added: i64,
    /// Newest first.
    pub episodes: Vec<Episode>,
    pub refresh: State,
}

impl Show {
    /// What to call the show: its title, the name it had in a list, or its server's name.
    pub fn name(&self) -> String {
        [Some(&self.title), self.title_hint.as_ref()]
            .into_iter()
            .flatten()
            .find(|t| !t.is_empty())
            .cloned()
            .unwrap_or_else(|| {
                let rest = self.url.split_once("://").map_or("", |(_, r)| r);
                rest.split(['/', '?'])
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
    }

    pub fn episode(&self, id: &str) -> Option<&Episode> {
        self.episodes.iter().find(|e| e.id == id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Episode {
    pub id: String,
    pub title: String,
    pub description: String,
    pub published: Option<i64>,
    pub audio: Audio,
    /// In seconds; from the feed, or from the player once it has played.
    pub duration: Option<u32>,
    pub image: Option<String>,
    pub season: Option<u32>,
    pub number: Option<u32>,
    pub link: Option<String>,
    pub first_seen: i64,
    /// Where someone stopped, in seconds.
    pub position: u32,
    pub played: bool,
    /// In the "New" list.
    pub new: bool,
    /// No longer in the feed; kept, as its audio often still plays.
    pub gone: bool,
    pub download: Option<Download>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    /// The file, relative to the downloads folder: see [`download_path`].
    pub file: String,
    pub bytes: u64,
    pub at: i64,
}

#[derive(Debug)]
pub enum LibraryError {
    NotAUrl,
    AlreadyFollowing(Uuid),
    NoSuchShow,
    NoSuchEpisode,
    Io(io::Error),
}

impl std::fmt::Display for LibraryError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            LibraryError::NotAUrl => f.write_str("That isn't a web address."),
            LibraryError::AlreadyFollowing(_) => f.write_str("You already follow this show."),
            LibraryError::NoSuchShow => f.write_str("This show isn't there any more."),
            LibraryError::NoSuchEpisode => f.write_str("This episode isn't there any more."),
            LibraryError::Io(e) => write!(f, "Couldn't save: {e}"),
        }
    }
}

impl std::error::Error for LibraryError {}

impl From<io::Error> for LibraryError {
    fn from(e: io::Error) -> Self {
        LibraryError::Io(e)
    }
}

type Result<T> = std::result::Result<T, LibraryError>;

/// A show to check: fetch `url` with `headers`, then hand the answer to [`Library::refreshed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub show: Uuid,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
}

/// What a refresh did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Refreshed {
    /// Episodes not seen before.
    pub added: usize,
    /// Of those, the ones put in the "New" list.
    pub new: usize,
    /// The show's new address, when it moved.
    pub moved_to: Option<String>,
    pub problem: Option<Problem>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// No answer, or an error from the server. It's tried again later.
    Failed,
    /// The answer wasn't a feed.
    NotAFeed,
    /// The server says the show is gone for good; it isn't checked again.
    Gone,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    pub already: usize,
    pub skipped: usize,
}

/// A search result: a show, or one of its episodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub show: Uuid,
    pub episode: Option<String>,
}

/// What a search found: shows by name, episodes newest first and without their descriptions.
#[derive(Debug, Default)]
pub struct Found {
    pub shows: Vec<Uuid>,
    pub episodes: Vec<(Uuid, Episode)>,
}

/// A show without its episodes, for a list of all of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Brief {
    pub id: Uuid,
    pub url: String,
    pub name: String,
    pub image: Option<String>,
    /// Its episodes in the "New" list.
    pub new: usize,
    pub downloads: usize,
    /// The space its downloads take.
    pub bytes: u64,
    pub refresh: State,
}

impl Brief {
    fn of(s: &Show) -> Brief {
        let files = || s.episodes.iter().filter_map(|e| e.download.as_ref());
        Brief {
            id: s.id,
            url: s.url.clone(),
            name: s.name(),
            image: s.image.clone(),
            new: s.episodes.iter().filter(|e| e.new).count(),
            downloads: files().count(),
            bytes: files().map(|d| d.bytes).sum(),
            refresh: s.refresh.clone(),
        }
    }
}

pub struct Library {
    root: PathBuf,
    /// Kept in memory, so a question about every show doesn't read every episode again.
    briefs: RefCell<HashMap<Uuid, Brief>>,
    /// The shows in the bin by their addresses, once someone asked.
    bin: RefCell<Option<HashMap<String, Uuid>>>,
}

fn without_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest)
}

impl Library {
    pub fn open(root: &Path) -> io::Result<Library> {
        fs::create_dir_all(root.join("shows"))?;
        fs::create_dir_all(root.join("deleted"))?;
        let mut briefs = HashMap::new();
        each_json(&root.join("shows"), |s: Show| {
            briefs.insert(s.id, Brief::of(&s));
        })?;
        Ok(Library {
            root: root.to_path_buf(),
            briefs: RefCell::new(briefs),
            bin: RefCell::default(),
        })
    }

    /// The shows without their episodes, by name.
    pub fn briefs(&self) -> Vec<Brief> {
        let mut out: Vec<Brief> = self.briefs.borrow().values().cloned().collect();
        out.sort_by_cached_key(|b| (fold(&b.name), b.id));
        out
    }

    /// The shows where `f` holds, by name.
    fn ids(&self, f: impl Fn(&Brief) -> bool) -> Vec<Uuid> {
        self.briefs().into_iter().filter(f).map(|b| b.id).collect()
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.root.join("shows").join(format!("{id}.json"))
    }

    fn bin_path(&self, id: Uuid) -> PathBuf {
        self.root.join("deleted").join(format!("{id}.json"))
    }

    fn save(&self, show: &Show) -> Result<()> {
        let json = serde_json::to_vec_pretty(show).map_err(io::Error::other)?;
        write_atomic(&self.path(show.id), &json)?;
        self.briefs.borrow_mut().insert(show.id, Brief::of(show));
        Ok(())
    }

    /// The shows, by name. A file that can't be read is left alone and not listed.
    pub fn shows(&self) -> io::Result<Vec<Show>> {
        let mut out: Vec<Show> = Vec::new();
        each_json(&self.root.join("shows"), |s| out.push(s))?;
        out.sort_by_cached_key(|s| (fold(&s.name()), s.id));
        Ok(out)
    }

    pub fn show(&self, id: Uuid) -> Result<Show> {
        let bytes = fs::read(self.path(id)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => LibraryError::NoSuchShow,
            _ => LibraryError::Io(e),
        })?;
        serde_json::from_slice(&bytes).map_err(|e| LibraryError::Io(io::Error::other(e)))
    }

    fn change<T>(&self, id: Uuid, f: impl FnOnce(&mut Show) -> Result<T>) -> Result<T> {
        let mut show = self.show(id)?;
        let out = f(&mut show)?;
        self.save(&show)?;
        Ok(out)
    }

    /// The followed show at this address, in the form [`normalise_url`] gives.
    pub fn following(&self, url: &str) -> Option<Uuid> {
        let briefs = self.briefs.borrow();
        briefs.values().find(|b| b.url == url).map(|b| b.id)
    }

    /// The show from this address that is in the bin, with `http` or `https`.
    fn binned(&self, url: &str) -> io::Result<Option<Uuid>> {
        let mut bin = self.bin.borrow_mut();
        if bin.is_none() {
            let mut shows = Vec::new();
            each_json(&self.root.join("deleted"), |s: Show| {
                shows.push((s.url, s.id))
            })?;
            let since = |id: Uuid| {
                fs::metadata(self.bin_path(id))
                    .and_then(|m| m.modified())
                    .ok()
            };
            // The last to go wins.
            shows.sort_by_cached_key(|(_, id)| since(*id));
            let by_url = |(url, id): (String, Uuid)| (without_scheme(&url).to_string(), id);
            *bin = Some(shows.into_iter().map(by_url).collect());
        }
        let bin = bin.as_ref().and_then(|b| b.get(without_scheme(url)));
        Ok(bin.copied())
    }

    /// Follows the show at `url`, with everything as it was if it is in the bin. A new one is due
    /// for a check at once.
    pub fn follow(&self, url: &str, title_hint: Option<&str>, now: i64) -> Result<Uuid> {
        let url = normalise_url(url).ok_or(LibraryError::NotAUrl)?;
        if let Some(id) = self.following(&url) {
            return Err(LibraryError::AlreadyFollowing(id));
        }
        if let Some(id) = self.binned(&url)? {
            self.restore(id)?;
            return Ok(id);
        }
        let show = Show {
            id: Uuid::new_v4(),
            url,
            title_hint: title_hint.map(str::to_string).filter(|t| !t.is_empty()),
            added: now,
            ..Show::default()
        };
        self.save(&show)?;
        Ok(show.id)
    }

    /// Follows every show in a list from another app.
    pub fn import_opml(
        &self,
        bytes: &[u8],
        now: i64,
    ) -> std::result::Result<Imported, opml::OpmlError> {
        let read = opml::read(bytes)?;
        let mut out = Imported {
            skipped: read.skipped as usize,
            ..Imported::default()
        };
        for o in read.shows {
            match self.follow(&o.url, o.title.as_deref(), now) {
                Ok(_) => out.added += 1,
                Err(LibraryError::AlreadyFollowing(_)) => out.already += 1,
                Err(_) => out.skipped += 1,
            }
        }
        Ok(out)
    }

    pub fn export_opml(&self) -> io::Result<String> {
        let shows: Vec<(String, String)> =
            self.briefs().into_iter().map(|b| (b.name, b.url)).collect();
        Ok(opml::write("Podcasts", &shows))
    }

    pub fn export_to(&self, file: &Path) -> io::Result<()> {
        write_atomic(file, self.export_opml()?.as_bytes())
    }

    /// The shows to check now, the longest-waiting first.
    pub fn due(&self, now: i64) -> io::Result<Vec<Check>> {
        let mut shows: Vec<Brief> = self
            .briefs()
            .into_iter()
            .filter(|s| s.refresh.due(now))
            .collect();
        shows.sort_by_key(|s| s.refresh.next());
        Ok(shows
            .into_iter()
            .map(|s| Check {
                show: s.id,
                headers: s.refresh.headers(),
                url: s.url,
            })
            .collect())
    }

    /// Takes in the answer to a [`Check`].
    pub fn refreshed(&self, id: Uuid, r: &Response, now: i64) -> Result<Refreshed> {
        let feed = (r.status == 200).then(|| feed::read(r.body));
        self.refreshed_with(id, r, feed, now)
    }

    /// [`Library::refreshed`] with the feed that was in the answer, read before.
    pub fn refreshed_with(
        &self,
        id: Uuid,
        r: &Response,
        feed: Option<std::result::Result<Feed, FeedError>>,
        now: i64,
    ) -> Result<Refreshed> {
        let others: HashSet<String> = self
            .briefs()
            .into_iter()
            .filter(|s| s.id != id)
            .map(|s| s.url)
            .collect();
        self.change(id, |show| {
            let mut out = Refreshed::default();
            // A permanent redirect, unless another followed show is already there.
            let moved = r
                .moved_to
                .and_then(normalise_url)
                .filter(|u| *u != show.url);
            // The episodes already there on the first good answer aren't "new".
            let first = show.refresh.succeeded.is_none();
            match refresh::answer(&mut show.refresh, r, now) {
                Answer::Failed => {
                    out.problem = Some(Problem::Failed);
                    return Ok(out);
                }
                Answer::Gone => {
                    out.problem = Some(Problem::Gone);
                    return Ok(out);
                }
                Answer::Same => {}
                Answer::Feed(_) => match feed {
                    Some(Ok(feed)) => {
                        show.refresh.fed(r, now);
                        let (added, new) = merge(show, &feed, first, now);
                        out.added = added;
                        out.new = new;
                        show.refresh.feed_interval = feed.min_interval;
                        show.refresh.finished = feed.complete;
                        if let Some(to) = feed.new_url.filter(|u| *u != show.url) {
                            move_to(show, to, &others, &mut out);
                        }
                    }
                    _ => {
                        show.refresh.failed(now);
                        out.problem = Some(Problem::NotAFeed);
                        return Ok(out);
                    }
                },
            }
            if out.moved_to.is_none()
                && let Some(to) = moved
            {
                move_to(show, to, &others, &mut out);
            }
            Ok(out)
        })
    }

    fn episode_mut<T>(
        &self,
        show: Uuid,
        episode: &str,
        f: impl FnOnce(&mut Episode) -> T,
    ) -> Result<T> {
        self.change(show, |s| {
            let e = s
                .episodes
                .iter_mut()
                .find(|e| e.id == episode)
                .ok_or(LibraryError::NoSuchEpisode)?;
            Ok(f(e))
        })
    }

    /// Where playing stopped. With at most a minute and at most 5% left it counts as played, and
    /// the next play starts at the beginning. `duration` is what the player found, if it knows.
    pub fn set_position(
        &self,
        show: Uuid,
        episode: &str,
        secs: u32,
        duration: Option<u32>,
        _now: i64,
    ) -> Result<()> {
        self.episode_mut(show, episode, |e| {
            if let Some(d) = duration.filter(|d| *d > 0) {
                e.duration = Some(d);
            }
            e.new = false;
            let near_end = e.duration.filter(|d| *d > 0).is_some_and(|d| {
                let left = d.saturating_sub(secs);
                left <= 60 && u64::from(left) * 20 <= u64::from(d)
            });
            if near_end {
                e.played = true;
                e.position = 0;
            } else {
                e.position = secs.min(e.duration.unwrap_or(u32::MAX));
                if secs > 0 {
                    e.played = false;
                }
            }
        })
    }

    /// Marks an episode played or not played, by hand. Either way it starts from the beginning.
    pub fn set_played(&self, show: Uuid, episode: &str, played: bool) -> Result<()> {
        self.episode_mut(show, episode, |e| {
            e.played = played;
            e.position = 0;
            e.new = false;
        })
    }

    /// The "New" list: newest first.
    pub fn new_episodes(&self) -> io::Result<Vec<(Uuid, Episode)>> {
        let mut out = self.episodes_where(|b| b.new > 0, |e| e.new);
        out.sort_by_key(|(_, e)| std::cmp::Reverse((e.published, e.first_seen)));
        Ok(out)
    }

    fn episodes_where(
        &self,
        show: impl Fn(&Brief) -> bool,
        episode: impl Fn(&Episode) -> bool,
    ) -> Vec<(Uuid, Episode)> {
        let mut out = Vec::new();
        for id in self.ids(show) {
            // One that can't be read is left out, as in `shows`.
            let Ok(s) = self.show(id) else { continue };
            let some = s.episodes.into_iter().filter(|e| episode(e));
            out.extend(some.map(|e| (id, e)));
        }
        out
    }

    /// Empties the "New" list, of one show or of all.
    pub fn clear_new(&self, show: Option<Uuid>) -> Result<()> {
        let ids: Vec<Uuid> = match show {
            Some(id) => vec![id],
            None => self.ids(|b| b.new > 0),
        };
        for id in ids {
            self.change(id, |s| {
                s.episodes.iter_mut().for_each(|e| e.new = false);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The download finished: `bytes` are in the file at [`download_path`].
    pub fn downloaded(&self, show: Uuid, episode: &str, bytes: u64, now: i64) -> Result<()> {
        self.episode_mut(show, episode, |e| {
            e.download = Some(Download {
                file: download_path(show, e),
                bytes,
                at: now,
            });
        })
    }

    /// The downloaded episodes and those in `more`, newest first.
    pub fn downloads(&self, more: &HashSet<(Uuid, &str)>) -> Vec<(Uuid, Episode)> {
        let mut out = Vec::new();
        let some = |b: &Brief| b.downloads > 0 || more.iter().any(|(show, _)| *show == b.id);
        for id in self.ids(some) {
            let Ok(s) = self.show(id) else { continue };
            let listed = |e: &Episode| e.download.is_some() || more.contains(&(id, e.id.as_str()));
            out.extend(s.episodes.into_iter().filter(listed).map(|e| (id, e)));
        }
        out.sort_by_key(|(_, e)| std::cmp::Reverse((e.published, e.first_seen)));
        out
    }

    /// The file was deleted.
    pub fn download_removed(&self, show: Uuid, episode: &str) -> Result<()> {
        self.episode_mut(show, episode, |e| e.download = None)
    }

    /// Downloads to delete by themselves: played, and downloaded more than `keep_days` ago.
    /// The host deletes each file, then calls [`Library::download_removed`].
    pub fn downloads_to_delete(
        &self,
        now: i64,
        keep_days: u32,
    ) -> io::Result<Vec<(Uuid, String, String)>> {
        let before = now - i64::from(keep_days) * 86_400;
        Ok(self
            .episodes_where(|b| b.downloads > 0, |e| e.played)
            .into_iter()
            .filter_map(|(id, e)| {
                let d = e.download.filter(|d| d.at <= before)?;
                Some((id, e.id, d.file))
            })
            .collect())
    }

    /// The space downloads take, in bytes.
    pub fn download_space(&self) -> io::Result<u64> {
        Ok(self.briefs.borrow().values().map(|b| b.bytes).sum())
    }

    /// Shows and episodes that have every word of `query` in their title, author or
    /// description, ignoring case and accents: shows first, then episodes, newest first.
    pub fn search(&self, query: &str) -> io::Result<Vec<Hit>> {
        let found = self.find(query);
        let shows = found.shows.into_iter().map(|id| (id, None));
        let episodes = found.episodes.into_iter().map(|(id, e)| (id, Some(e.id)));
        Ok(shows
            .chain(episodes)
            .map(|(show, episode)| Hit { show, episode })
            .collect())
    }

    /// [`Library::search`], with the episodes themselves. At most [`MAX_HITS`] in all.
    pub fn find(&self, query: &str) -> Found {
        let words: Vec<String> = fold(query).split(' ').map(str::to_string).collect();
        let mut out = Found::default();
        if words.iter().all(|w| w.is_empty()) {
            return out;
        }
        let matches = |text: String| {
            let t = fold(&text);
            words.iter().all(|w| t.contains(w.as_str()))
        };
        // One show at a time: all of them together can be a lot of text.
        for id in self.ids(|_| true) {
            let Ok(show) = self.show(id) else { continue };
            if matches(format!(
                "{} {} {}",
                show.name(),
                show.author,
                show.description
            )) {
                out.shows.push(id);
            }
            for mut e in show.episodes {
                if matches(format!("{} {}", e.title, e.description)) {
                    e.description = String::new();
                    out.episodes.push((id, e));
                }
            }
            out.episodes
                .sort_by_key(|(_, e)| std::cmp::Reverse(e.published));
            out.episodes.truncate(MAX_HITS);
        }
        out.shows.truncate(MAX_HITS);
        out.episodes.truncate(MAX_HITS - out.shows.len());
        out
    }

    /// Stops following a show. It waits in the bin for [`BIN_DAYS`], with its downloads.
    pub fn unfollow(&self, id: Uuid) -> Result<()> {
        let from = self.path(id);
        if !from.exists() {
            return Err(LibraryError::NoSuchShow);
        }
        let to = self.bin_path(id);
        fs::rename(&from, &to)?;
        self.briefs.borrow_mut().remove(&id);
        self.bin.take();
        // The bin's age is the file's time.
        fs::File::options()
            .write(true)
            .open(&to)?
            .set_modified(SystemTime::now())?;
        sync_dir(&self.root.join("shows"))?;
        sync_dir(&self.root.join("deleted"))?;
        Ok(())
    }

    /// Follows a show from the bin again, with everything as it was.
    pub fn restore(&self, id: Uuid) -> Result<()> {
        if self.briefs.borrow().contains_key(&id) {
            return Ok(());
        }
        let from = self.bin_path(id);
        let bytes = fs::read(&from).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => LibraryError::NoSuchShow,
            _ => LibraryError::Io(e),
        })?;
        let show: Show = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if let Some(other) = self.following(&show.url) {
            return Err(LibraryError::AlreadyFollowing(other));
        }
        fs::rename(&from, self.path(id))?;
        self.briefs.borrow_mut().insert(id, Brief::of(&show));
        if let Some(bin) = self.bin.borrow_mut().as_mut() {
            bin.retain(|_, binned| *binned != id);
        }
        sync_dir(&self.root.join("deleted"))?;
        sync_dir(&self.root.join("shows"))?;
        Ok(())
    }

    /// Empties the bin of shows unfollowed more than [`BIN_DAYS`] ago. Returns their downloads,
    /// for the host to delete.
    pub fn purge_deleted(&self, now: SystemTime) -> io::Result<Vec<String>> {
        self.bin.take();
        let limit = Duration::from_secs(BIN_DAYS * 86_400);
        let mut files = Vec::new();
        for entry in fs::read_dir(self.root.join("deleted"))? {
            let path = entry?.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let age = fs::metadata(&path)?
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok());
            if age.is_some_and(|a| a > limit) {
                if let Ok(show) = serde_json::from_slice::<Show>(&fs::read(&path)?) {
                    files.extend(
                        show.episodes
                            .into_iter()
                            .filter_map(|e| e.download)
                            .map(|d| d.file),
                    );
                }
                fs::remove_file(&path)?;
            }
        }
        Ok(files)
    }
}

fn each_json<T: for<'de> Deserialize<'de>>(dir: &Path, mut f: impl FnMut(T)) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        if let Ok(Ok(v)) = fs::read(&path).map(|b| serde_json::from_slice(&b)) {
            f(v);
        }
    }
    Ok(())
}

fn move_to(show: &mut Show, to: String, others: &HashSet<String>, out: &mut Refreshed) {
    if !others.contains(&to) {
        show.url = to.clone();
        // What the old server said means nothing to the new one.
        show.refresh.etag = None;
        show.refresh.last_modified = None;
        out.moved_to = Some(to);
    }
}

/// Takes a feed into a show. Returns the episodes added, and how many of those are new.
fn merge(show: &mut Show, feed: &Feed, first: bool, now: i64) -> (usize, usize) {
    if !feed.title.is_empty() {
        show.title = feed.title.clone();
    }
    show.author = feed.author.clone();
    show.description = feed.description.clone();
    show.link = feed.link.clone();
    show.image = feed.image.clone();

    let by_id: HashMap<String, usize> = show
        .episodes
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    let by_audio: HashMap<String, usize> = show
        .episodes
        .iter()
        .enumerate()
        .map(|(i, e)| (e.audio.url.clone(), i))
        .collect();
    let mut matched = vec![false; show.episodes.len()];
    let mut added = Vec::new();
    for fe in &feed.episodes {
        // By ID first; a feed that changed its IDs still has the same audio.
        let found = by_id
            .get(&fe.id)
            .or_else(|| by_audio.get(&fe.audio.url))
            .copied()
            .filter(|i| !matched[*i]);
        match found {
            Some(i) => {
                matched[i] = true;
                update(&mut show.episodes[i], fe);
            }
            None => {
                let recent = fe.published.is_none_or(|p| p >= now - NEW_FOR);
                let mut e = Episode {
                    first_seen: now,
                    new: !first && recent,
                    ..Episode::default()
                };
                update(&mut e, fe);
                added.push(e);
            }
        }
    }
    for (e, m) in show.episodes.iter_mut().zip(&matched) {
        e.gone = !m;
    }
    let new = added.iter().filter(|e| e.new).count();
    let count = added.len();
    show.episodes.extend(added);
    show.episodes
        .sort_by_key(|e| std::cmp::Reverse((e.published, e.first_seen)));
    trim(show);
    (count, new)
}

fn update(e: &mut Episode, fe: &FeedEpisode) {
    e.id = fe.id.clone();
    e.title = fe.title.clone();
    e.description = fe.description.clone();
    e.published = fe.published;
    e.audio = fe.audio.clone();
    if fe.duration.is_some() {
        e.duration = fe.duration;
    }
    e.image = fe.image.clone();
    e.season = fe.season;
    e.number = fe.number;
    e.link = fe.link.clone();
}

/// Keeps a show under [`feed::MAX_EPISODES`] by dropping its oldest episodes that are no longer in
/// the feed and that nobody has touched.
fn trim(show: &mut Show) {
    let mut over = show.episodes.len().saturating_sub(feed::MAX_EPISODES);
    if over == 0 {
        return;
    }
    let mut keep = vec![true; show.episodes.len()];
    for (i, e) in show.episodes.iter().enumerate().rev() {
        if over == 0 {
            break;
        }
        if e.gone && !e.new && e.position == 0 && e.download.is_none() {
            keep[i] = false;
            over -= 1;
        }
    }
    let mut k = keep.into_iter();
    show.episodes.retain(|_| k.next().unwrap_or(true));
}

/// Where an episode's download goes, relative to the downloads folder: a folder per show, and a
/// name from the episode, so it's always one safe file name.
pub fn download_path(show: Uuid, e: &Episode) -> String {
    let key = format!(
        "{:08x}{:08x}",
        crc32fast::hash(e.id.as_bytes()),
        crc32fast::hash(e.audio.url.as_bytes())
    );
    format!("{show}/{key}.{}", kind(&e.audio))
}

/// The name of the small copy of a show's picture: another one when the picture has another
/// address.
pub fn picture_name(show: Uuid, image: &str) -> String {
    format!("{show}-{:08x}.jpg", crc32fast::hash(image.as_bytes()))
}

/// What kind of recording it is, as the end of a file name.
pub fn kind(a: &Audio) -> &'static str {
    const KNOWN: [&str; 12] = [
        "mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "wav", "mp4", "m4v", "mov", "webm",
    ];
    let path = a.url.split(['?', '#']).next().unwrap_or_default();
    let from_url = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, x)| x.to_ascii_lowercase());
    if let Some(x) = from_url.and_then(|x| KNOWN.iter().find(|k| **k == x)) {
        return x;
    }
    match a.mime.as_deref().unwrap_or_default() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" => "flac",
        "video/mp4" => "mp4",
        "video/webm" | "audio/webm" => "webm",
        _ => "media",
    }
}
