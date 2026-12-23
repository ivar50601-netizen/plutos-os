//! The followed shows on the disk, for the page and the player. No toolkit and no network.

use pikko_app_bridge::{
    PodcastsAbout, PodcastsEpisode, PodcastsFollowed, PodcastsImported, PodcastsListReply,
    PodcastsShow, PodcastsWhich,
};
use pikko_apps_core::podcasts::feed::{self, Feed, FeedError};
use pikko_apps_core::podcasts::library::{
    Brief, Check, Episode, Library, LibraryError, download_path, kind, picture_name,
};
use pikko_apps_core::podcasts::normalise_url;
use pikko_apps_core::podcasts::refresh::{Response, State};
use pikko_apps_core::private;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

use pikko_fetch::Got;

const MAX_KEPT_BYTES: u64 = 1 << 20;
/// The most episodes that wait to be downloaded, and the longest name of a version.
const MAX_WANTED: usize = 200;
const MAX_TAG: usize = 256;
/// The space a download leaves free, so the computer goes on working.
const SPARE: u64 = 500 << 20;
pub const MAX_EPISODE: u64 = 4 << 30;
/// How long a picture that couldn't be used isn't asked for again.
const NO_USE: Duration = Duration::from_secs(7 * 86_400);

const NOT_A_SHOW: &str = "There's no show at that address. Look on the show's website for a link called RSS, and paste its address here.";
const REFUSED: &str = "The show's server didn't let Plutos in. If you pay for this show, copy your own address from its website again.";
const NOT_FOUND: &str =
    "The show's server says there's nothing at that address. Check it, and try again.";
const TROUBLE: &str = "The show's server has a problem at the moment. Try again later.";

const CLOSED: &str = "This show's address is closed for good, so nothing new comes from it. If the show has moved, add it again from its new address.";
const NOT_YET: &str = "This show couldn't be reached so far. Plutos keeps trying.";
const NOT_LATELY: &str =
    "This show can't be checked for new episodes at the moment. Plutos keeps trying.";
const ENOUGH: &str = "Many episodes wait to be downloaded already. Try again when some are here.";

/// Where everything is kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Folders {
    pub library: PathBuf,
    pub downloads: PathBuf,
    /// The small copies of the shows' pictures.
    pub art: PathBuf,
    /// The file of [`Kept`].
    pub kept: PathBuf,
}

impl Folders {
    pub fn of(home: &Path, env: impl Fn(&str) -> Option<String>) -> Folders {
        let base = |name: &str, or: &str| match env(name).map(PathBuf::from) {
            Some(dir) if dir.is_absolute() => dir,
            _ => home.join(or),
        };
        let library = base("XDG_DATA_HOME", ".local/share").join("pikko/podcasts");
        Folders {
            downloads: library.join("downloads"),
            library,
            art: base("XDG_CACHE_HOME", ".cache").join("pikko/podcasts/art"),
            kept: private::state_file(env("XDG_STATE_HOME").as_deref(), home, "podcasts.json"),
        }
    }
}

/// Written every half minute while something plays, so it is a small file of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    speed: u8,
    last: Option<Place>,
    /// The show doesn't have that place yet.
    ahead: bool,
    /// What is to be downloaded, in order.
    wanted: Vec<Wanted>,
    /// Played downloads are deleted after this many days; `None` is never.
    keep_days: Option<u16>,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept {
            speed: 100,
            last: None,
            ahead: false,
            wanted: Vec::new(),
            keep_days: Some(7),
        }
    }
}

/// An episode to download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub show: Uuid,
    pub episode: String,
    /// What the server called the version of which a part is here.
    pub tag: Option<String>,
}

impl Wanted {
    pub fn is(&self, show: Uuid, episode: &str) -> bool {
        self.show == show && self.episode == episode
    }
}

/// A download to begin, or to go on with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub wanted: Wanted,
    pub url: String,
    /// Where it goes until it is whole.
    pub part: PathBuf,
    /// The most it may take: [`MAX_EPISODE`], or less when the disk is nearly full.
    pub most: u64,
}

/// Where someone is in an episode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub show: Uuid,
    pub episode: String,
    pub at: u32,
    pub length: Option<u32>,
    /// It was heard to its end.
    pub ended: bool,
}

/// An episode to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub show: Uuid,
    pub episode: String,
    pub title: String,
    pub show_name: String,
    pub url: String,
    /// Its download, which is played instead.
    pub file: Option<PathBuf>,
    pub length: Option<u32>,
    pub at: u32,
}

/// What the windows always show of the followed shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub revision: u32,
    pub shows: Vec<PodcastsShow>,
    pub new: u32,
    pub wanted: Vec<Wanted>,
    pub space: u64,
    pub keep_days: Option<u16>,
}

/// A picture to fetch: its address, and the name of its small copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub show: Uuid,
    pub url: String,
    pub name: String,
}

/// What a show's server gave, with the feed in it.
pub struct Given {
    got: Got,
    feed: Option<Result<Feed, FeedError>>,
}

impl Given {
    /// Takes a while when the feed is long.
    pub fn read(mut got: Got) -> Given {
        let body = std::mem::take(&mut got.body);
        let feed = (got.status == 200).then(|| feed::read(&body));
        Given { got, feed }
    }
}

pub struct PodcastsCore {
    library: Library,
    folders: Folders,
    /// Whether the player can play a kind of recording.
    plays: fn(&str) -> bool,
    /// The small copies that are there.
    pictures: HashSet<String>,
    /// The pictures that couldn't be used. An empty file each.
    no_use: HashSet<String>,
    kept: Kept,
    revision: u32,
}

fn words(e: LibraryError) -> String {
    e.to_string()
}

fn count(n: usize) -> u32 {
    n.try_into().unwrap_or(u32::MAX)
}

fn part_of(file: &Path) -> PathBuf {
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    part.into()
}

/// Deletes a file that may be gone already, and its show's folder with the last one.
fn delete(file: &Path) -> io::Result<()> {
    let gone = fs::remove_file(file);
    if let Some(folder) = file.parent() {
        let _ = fs::remove_dir(folder);
    }
    match gone {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether this is the name of a small copy, and nothing that leads elsewhere.
pub fn is_picture(name: &str) -> bool {
    let id = name.get(..36).and_then(|id| Uuid::try_parse(id).ok());
    let rest = name.get(36..).and_then(|r| r.strip_prefix('-'));
    let hash = rest.and_then(|r| r.strip_suffix(".jpg"));
    id.is_some_and(|id| name.starts_with(&id.to_string()))
        && hash.is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn response(got: Option<&Got>) -> Response<'_> {
    let Some(got) = got else {
        return Response::default();
    };
    Response {
        status: got.status,
        etag: got.header("ETag"),
        last_modified: got.header("Last-Modified"),
        retry_after: got.header("Retry-After"),
        moved_to: got.moved_to.as_deref(),
        body: &got.body,
    }
}

fn problem(s: &State) -> Option<String> {
    let why = match (s.gone, s.succeeded, s.failures) {
        (true, ..) => CLOSED,
        (_, None, 1..) => NOT_YET,
        // One evening without the server is nothing to worry about.
        (_, Some(_), 3..) => NOT_LATELY,
        _ => return None,
    };
    Some(why.to_owned())
}

fn row(show: Uuid, e: Episode, plays: fn(&str) -> bool) -> PodcastsEpisode {
    PodcastsEpisode {
        show,
        id: e.id,
        title: e.title,
        published: e.published,
        length_s: e.duration,
        position_s: e.position,
        played: e.played,
        new: e.new,
        bytes: e.download.map(|d| d.bytes),
        can_play: plays(kind(&e.audio)),
    }
}

impl PodcastsCore {
    /// Without `now` the clock may be wrong, and nothing is old enough to be deleted.
    pub fn open(
        folders: Folders,
        now: Option<SystemTime>,
        plays: fn(&str) -> bool,
    ) -> io::Result<PodcastsCore> {
        let library = Library::open(&folders.library)?;
        let left = now.map_or(Ok(Vec::new()), |now| library.purge_deleted(now));
        let left = left.unwrap_or_else(|e| {
            eprintln!("pikko-app: Podcasts can't empty its bin: {e}");
            Vec::new()
        });
        for file in left {
            let _ = delete(&folders.downloads.join(file));
        }
        fs::create_dir_all(&folders.art)?;
        let wanted: HashSet<String> = library
            .briefs()
            .iter()
            .filter_map(|b| Some(picture_name(b.id, b.image.as_deref()?)))
            .collect();
        let (mut pictures, mut no_use) = (HashSet::new(), HashSet::new());
        for file in fs::read_dir(&folders.art)?.flatten() {
            match file.file_name().into_string() {
                Ok(name) if wanted.contains(&name) => {
                    let about = file.metadata()?;
                    if about.len() > 0 {
                        pictures.insert(name);
                    } else if about.modified()?.elapsed().is_ok_and(|a| a < NO_USE) {
                        no_use.insert(name);
                    }
                }
                Ok(name) if is_picture(&name) => {
                    let _ = fs::remove_file(file.path());
                }
                _ => {}
            }
        }
        let kept = private::read(&folders.kept, MAX_KEPT_BYTES)
            .and_then(|b| Ok(b.map(|b| serde_json::from_slice::<Kept>(&b)).transpose()?));
        let lost = kept.is_err();
        let kept = kept.map(Option::unwrap_or_default).unwrap_or_else(|e| {
            eprintln!("pikko-app: Podcasts can't read where you were: {e}");
            // They may have chosen never.
            Kept {
                keep_days: None,
                ..Kept::default()
            }
        });
        let mut core = PodcastsCore {
            library,
            plays,
            pictures,
            no_use,
            kept,
            folders,
            revision: 0,
        };
        if core.kept.ahead
            && let Some(last) = core.kept.last.clone()
        {
            let _ = core.keep_place(&last);
        }
        if !lost {
            core.forget_parts();
        }
        Ok(core)
    }

    /// Lets go of what was to be downloaded from shows that left, and deletes the parts that
    /// nothing goes on with.
    fn forget_parts(&mut self) {
        let mut wanted = std::mem::take(&mut self.kept.wanted);
        let before = wanted.len();
        let mut parts = HashSet::new();
        wanted.retain(|w| self.file(w).map(|f| parts.insert(part_of(&f))).is_some());
        self.kept.wanted = wanted;
        if self.kept.wanted.len() != before {
            self.write_kept();
        }
        let folders = fs::read_dir(&self.folders.downloads).into_iter().flatten();
        for folder in folders.flatten() {
            let files = fs::read_dir(folder.path()).into_iter().flatten();
            for file in files.flatten().map(|f| f.path()) {
                if file.extension().is_some_and(|x| x == "part") && !parts.contains(&file) {
                    let _ = delete(&file);
                }
            }
        }
    }

    fn brief(&self, show: Uuid) -> Option<Brief> {
        self.library.briefs().into_iter().find(|b| b.id == show)
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn rows(&self) -> Rows {
        let mut rows = Rows {
            revision: self.revision,
            keep_days: self.kept.keep_days,
            ..Rows::default()
        };
        for b in self.library.briefs() {
            rows.space += b.bytes;
            let picture = b.image.as_deref().map(|i| picture_name(b.id, i));
            rows.new += count(b.new);
            rows.shows.push(PodcastsShow {
                id: b.id,
                name: b.name,
                art: picture
                    .filter(|p| self.pictures.contains(p))
                    .map(|p| format!("art/{p}")),
                new: count(b.new),
            });
        }
        let followed = |w: &&Wanted| rows.shows.iter().any(|s| s.id == w.show);
        let wanted = self.kept.wanted.iter().filter(followed).cloned();
        rows.wanted = wanted.collect();
        rows
    }

    pub fn list(&self, which: &PodcastsWhich, many: u32) -> Result<PodcastsListReply, String> {
        let mut about = None;
        let mut shows = Vec::new();
        let mut found = match which {
            PodcastsWhich::New => self
                .library
                .new_episodes()
                .map_err(|e| words(LibraryError::Io(e)))?,
            PodcastsWhich::Downloads => {
                let wanted = self.kept.wanted.iter();
                let wanted = wanted.map(|w| (w.show, w.episode.as_str())).collect();
                self.library.downloads(&wanted)
            }
            PodcastsWhich::Search(query) => {
                let found = self.library.find(query);
                shows = found.shows;
                found.episodes
            }
            PodcastsWhich::Show(id) => {
                let show = self.library.show(*id).map_err(words)?;
                about = Some(PodcastsAbout {
                    author: show.author,
                    text: show.description,
                    problem: problem(&show.refresh),
                });
                show.episodes.into_iter().map(|e| (*id, e)).collect()
            }
        };
        let total = count(found.len());
        found.truncate(many as usize);
        Ok(PodcastsListReply {
            about,
            shows,
            episodes: found
                .into_iter()
                .map(|(show, e)| row(show, e, self.plays))
                .collect(),
            total,
        })
    }

    /// What an episode is about.
    pub fn about(&self, show: Uuid, episode: &str) -> Result<String, String> {
        let show = self.library.show(show).map_err(words)?;
        let e = show.episode(episode).ok_or(LibraryError::NoSuchEpisode);
        Ok(e.map_err(words)?.description.clone())
    }

    /// The followed show at this address, written with `http` or `https`.
    pub fn followed(&self, url: &str) -> Option<Uuid> {
        let (_, rest) = url.split_once("://")?;
        ["https", "http"]
            .iter()
            .find_map(|scheme| self.library.following(&format!("{scheme}://{rest}")))
    }

    /// Follows the show at `url`, whose server gave `got`.
    pub fn follow(
        &mut self,
        url: &str,
        given: Given,
        now: i64,
    ) -> Result<PodcastsFollowed, String> {
        let Given { got, feed } = given;
        // Where it moved, it may be followed already.
        let moved = got.moved_to.as_deref().and_then(normalise_url);
        let url = moved.as_deref().unwrap_or(url);
        if let Some(show) = self.followed(url) {
            return Ok(PodcastsFollowed {
                show,
                already: true,
            });
        }
        let why = match got.status {
            200 if feed.as_ref().is_some_and(Result::is_ok) => None,
            200 => Some(NOT_A_SHOW),
            401..=403 => Some(REFUSED),
            404 | 410 => Some(NOT_FOUND),
            _ => Some(TROUBLE),
        };
        if let Some(why) = why {
            return Err(why.to_owned());
        }
        let show = self.library.follow(url, None, now).map_err(words)?;
        self.changed();
        let r = response(Some(&got));
        if let Err(e) = self.library.refreshed_with(show, &r, feed, now) {
            let _ = self.library.unfollow(show);
            return Err(words(e));
        }
        Ok(PodcastsFollowed {
            show,
            already: false,
        })
    }

    pub fn unfollow(&mut self, show: Uuid) -> Result<(), String> {
        self.changed();
        self.library.unfollow(show).map_err(words)
    }

    pub fn restore(&mut self, show: Uuid) -> Result<(), String> {
        self.changed();
        self.library.restore(show).map_err(words)
    }

    pub fn import(&mut self, list: &[u8], now: i64) -> Result<PodcastsImported, String> {
        let done = self.library.import_opml(list, now);
        self.changed();
        let done = done.map_err(|e| e.to_string())?;
        Ok(PodcastsImported {
            added: count(done.added),
            already: count(done.already),
            skipped: count(done.skipped),
        })
    }

    pub fn export(&self, file: &Path) -> Result<(), String> {
        self.library
            .export_to(file)
            .map_err(|e| words(LibraryError::Io(e)))
    }

    pub fn clear_new(&mut self) -> Result<(), String> {
        self.changed();
        self.library.clear_new(None).map_err(words)
    }

    pub fn set_played(&mut self, show: Uuid, episode: &str, played: bool) -> Result<(), String> {
        self.changed();
        self.library
            .set_played(show, episode, played)
            .map_err(words)?;
        let last = self.kept.last.as_ref();
        if last.is_some_and(|l| l.show == show && l.episode == episode) {
            self.kept.last = None;
            self.kept.ahead = false;
            self.write_kept();
        }
        Ok(())
    }

    /// The shows to check now, and when the next one is.
    pub fn due(&self, now: i64) -> Result<(Vec<Check>, Option<i64>), String> {
        let due = self.library.due(now);
        let shows = self.library.briefs();
        let next = shows.iter().filter_map(|b| {
            let next = b.refresh.next();
            next.filter(|t| *t > now)
        });
        Ok((due.map_err(|e| words(LibraryError::Io(e)))?, next.min()))
    }

    /// Takes in what a show's server gave for a check; `None` for no answer.
    pub fn answered(&mut self, show: Uuid, given: Option<Given>, now: i64) -> Result<(), String> {
        let failing = self.brief(show).is_some_and(|b| b.refresh.failures > 0);
        let (got, feed) = given.map_or((None, None), |g| (Some(g.got), g.feed));
        let r = response(got.as_ref());
        self.library
            .refreshed_with(show, &r, feed, now)
            .map_err(words)?;
        if failing || got.is_none_or(|g| g.status != 304) {
            self.changed();
        }
        Ok(())
    }

    /// The show's picture, when there is no small copy of it yet and it may be of use.
    pub fn picture(&self, show: Uuid) -> Option<Picture> {
        let url = self.brief(show)?.image?;
        let name = picture_name(show, &url);
        let known = self.pictures.contains(&name) || self.no_use.contains(&name);
        (!known).then_some(Picture { show, url, name })
    }

    pub fn keep_picture(&mut self, p: &Picture, small: &[u8]) -> Result<(), String> {
        // It may have left, or have another picture by now.
        if self.picture(p.show).as_ref() != Some(p) {
            return Ok(());
        }
        private::write(&self.folders.art.join(&p.name), small)
            .map_err(|e| words(LibraryError::Io(e)))?;
        let of_this = p.show.to_string();
        self.pictures.retain(|old| {
            let gone = old.starts_with(&of_this);
            if gone {
                let _ = fs::remove_file(self.folders.art.join(old));
            }
            !gone
        });
        self.pictures.insert(p.name.clone());
        Ok(())
    }

    /// The picture is there, but can't be used.
    pub fn no_picture(&mut self, p: &Picture) {
        if self.picture(p.show).as_ref() == Some(p) {
            let _ = private::write(&self.folders.art.join(&p.name), b"");
            self.no_use.insert(p.name.clone());
        }
    }

    pub fn track(&mut self, show: Uuid, episode: &str) -> Result<Track, String> {
        let show = self.library.show(show).map_err(words)?;
        let e = show.episode(episode).ok_or(LibraryError::NoSuchEpisode);
        let e = e.map_err(words)?;
        let file = e.download.as_ref();
        let file = file.map(|d| self.folders.downloads.join(&d.file));
        let here = file.as_ref().is_some_and(|f| f.is_file());
        if file.is_some() && !here {
            // Someone deleted it by hand.
            self.changed();
            let _ = self.library.download_removed(show.id, episode);
        }
        Ok(Track {
            file: file.filter(|_| here),
            show: show.id,
            episode: e.id.clone(),
            title: e.title.clone(),
            show_name: show.name(),
            url: super::secure(&e.audio.url),
            length: e.duration,
            at: e.position,
        })
    }

    /// The episode of last time, unless it was heard to its end.
    pub fn last(&mut self) -> Option<Track> {
        let last = self.kept.last.clone().filter(|l| !l.ended)?;
        self.track(last.show, &last.episode).ok()
    }

    /// Where a download goes. `None` when its show or it is gone.
    fn file(&self, w: &Wanted) -> Option<PathBuf> {
        let show = self.library.show(w.show).ok()?;
        let file = download_path(w.show, show.episode(&w.episode)?);
        Some(self.folders.downloads.join(file))
    }

    /// Puts an episode in the queue, unless it is there or on this computer already.
    pub fn want(&mut self, show: Uuid, episode: &str) -> Result<(), String> {
        let here = self.track(show, episode)?.file.is_some();
        let wanted = &mut self.kept.wanted;
        if here || wanted.iter().any(|w| w.is(show, episode)) {
            return Ok(());
        }
        if wanted.len() >= MAX_WANTED {
            return Err(ENOUGH.to_owned());
        }
        wanted.push(Wanted {
            show,
            episode: episode.to_owned(),
            tag: None,
        });
        self.changed();
        self.write_kept();
        Ok(())
    }

    /// The first download in the queue where `f` holds. One whose show left waits for it.
    pub fn next_download(&self, f: impl Fn(&Wanted) -> bool) -> Option<Order> {
        self.kept.wanted.iter().filter(|w| f(w)).find_map(|w| {
            let show = self.library.show(w.show).ok()?;
            let part = part_of(&self.file(w)?);
            fs::create_dir_all(part.parent()?).ok()?;
            let there = fs::metadata(&part).map_or(0, |m| m.len());
            Some(Order {
                wanted: w.clone(),
                url: super::secure(&show.episode(&w.episode)?.audio.url),
                most: self.room().saturating_add(there).min(MAX_EPISODE),
                part,
            })
        })
    }

    /// The server calls the version that comes by this name.
    pub fn tagged(&mut self, order: &Order, tag: Option<String>) {
        let w = &order.wanted;
        let wanted = &mut self.kept.wanted;
        if let Some(w) = wanted.iter_mut().find(|o| o.is(w.show, &w.episode)) {
            w.tag = tag.filter(|t| t.len() <= MAX_TAG);
            self.write_kept();
        }
    }

    /// The whole episode is in its part. Gives its file.
    pub fn arrived(&mut self, order: &Order, now: i64) -> Result<PathBuf, String> {
        let w = &order.wanted;
        let file = self.file(w).ok_or(LibraryError::NoSuchEpisode);
        let file = file.map_err(words)?;
        let io = |e| words(LibraryError::Io(e));
        let part = fs::File::open(&order.part).map_err(io)?;
        part.sync_all().map_err(io)?;
        let bytes = part.metadata().map_err(io)?.len();
        fs::rename(&order.part, &file).map_err(io)?;
        self.library
            .downloaded(w.show, &w.episode, bytes, now)
            .map_err(words)?;
        self.kept.wanted.retain(|o| !o.is(w.show, &w.episode));
        self.changed();
        self.write_kept();
        Ok(file)
    }

    /// The episode needn't be on this computer, whether it is or was on its way.
    pub fn remove_download(&mut self, show: Uuid, episode: &str) -> Result<(), String> {
        self.changed();
        let io = |e| words(LibraryError::Io(e));
        let on_its_way = self.kept.wanted.iter().position(|w| w.is(show, episode));
        if let Some(i) = on_its_way {
            let w = self.kept.wanted.remove(i);
            self.write_kept();
            if let Some(file) = self.file(&w) {
                delete(&part_of(&file)).map_err(io)?;
            }
        }
        if let Some(file) = self.track(show, episode)?.file {
            delete(&file).map_err(io)?;
            let gone = self.library.download_removed(show, episode);
            gone.map_err(words)?;
        }
        Ok(())
    }

    /// Deletes what was played and downloaded long enough ago, but not the episode that is `on`.
    pub fn tidy(&mut self, now: i64, on: Option<&(Uuid, String)>) {
        let Some(days) = self.kept.keep_days else {
            return;
        };
        let old = self.library.downloads_to_delete(now, days.into());
        for (show, episode, file) in old.unwrap_or_default() {
            if on.is_some_and(|(s, e)| *s == show && *e == episode) {
                continue;
            }
            self.changed();
            let gone = delete(&self.folders.downloads.join(file)).map_err(LibraryError::Io);
            let gone = gone.and_then(|()| self.library.download_removed(show, &episode));
            if let Err(e) = gone {
                eprintln!("pikko-app: Podcasts can't delete an old download: {e}");
            }
        }
    }

    pub fn set_keep_days(&mut self, days: Option<u16>) -> Result<(), String> {
        let before = std::mem::replace(&mut self.kept.keep_days, days);
        self.try_to_keep().map_err(|e| {
            self.kept.keep_days = before;
            words(LibraryError::Io(e))
        })
    }

    fn room(&self) -> u64 {
        match rustix::fs::statvfs(&self.folders.library) {
            Ok(d) if d.f_blocks > 0 => {
                let free = d.f_bavail.saturating_mul(d.f_frsize);
                free.saturating_sub(SPARE)
            }
            // A network folder that can't say.
            _ => u64::MAX,
        }
    }

    pub fn speed(&self) -> u8 {
        self.kept.speed
    }

    pub fn set_speed(&mut self, percent: u8) {
        self.kept.speed = percent;
        self.write_kept();
    }

    pub fn keep_place(&mut self, p: &Place) -> Result<(), String> {
        let done = match (p.ended, p.length) {
            (true, None) => self.library.set_played(p.show, &p.episode, true),
            (true, length @ Some(end)) => self
                .library
                .set_position(p.show, &p.episode, end, length, 0),
            (false, length) => self
                .library
                .set_position(p.show, &p.episode, p.at, length, 0),
        };
        self.changed();
        self.kept.last = Some(p.clone());
        self.kept.ahead = matches!(done, Err(LibraryError::Io(_)));
        self.write_kept();
        match done {
            Err(e @ LibraryError::Io(_)) => Err(words(e)),
            // It left with its show.
            _ => Ok(()),
        }
    }

    /// As [`keep_place`](Self::keep_place), but without writing the show again.
    pub fn note_place(&mut self, p: &Place) {
        self.kept.last = Some(p.clone());
        self.kept.ahead = true;
        self.write_kept();
    }

    fn try_to_keep(&self) -> io::Result<()> {
        private::write(&self.folders.kept, &serde_json::to_vec(&self.kept)?)
    }

    fn write_kept(&self) {
        if let Err(e) = self.try_to_keep() {
            eprintln!("pikko-app: Podcasts can't keep where you are: {e}");
        }
    }
}
