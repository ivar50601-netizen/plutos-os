//! The player without its window: which film, how it stands, and where the person stopped.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use pikko_app_bridge::{MAX_VIDEO_SPEED, MIN_VIDEO_SPEED, VideoStatus, VideoView, VideoWords};
use pikko_apps_core::files::display_name;
use pikko_apps_core::private;
use pikko_apps_core::video::{self, Format, MAX_SUBTITLES, Places, Timeline, Trouble, Words};

use crate::apps::viewer::REFUSED;

const O_NONBLOCK: i32 = 0o4000;
/// The remembered places are a few kilobytes; a file over this isn't ours.
const MAX_PLACES_FILE: u64 = 256 * 1024;
const USUAL_SPEED: u16 = 100;
/// How long the page offers to start from the beginning instead, in milliseconds of the film.
const RESUMED_FOR: u64 = 60_000;
const NOT_KEPT: &str = "I can't remember where you stop";
const NO_LINES: &str = "I can't read those subtitles. Choose others, or play without them.";

/// What plays a film. A film is opened paused; the engine then says how that went.
pub trait Engine {
    fn load(&self, film: &Path) -> Result<(), Trouble>;
    fn unload(&self);
    fn run(&self, on: bool);
    fn seek(&self, at: u64, speed: u16);
    fn volume(&self, percent: u8, muted: bool);
    /// How far the film is, in milliseconds.
    fn at(&self) -> Option<u64>;
}

/// What an engine says of the film it was given last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Opened {
        length: Option<u64>,
        can_seek: bool,
        /// Its sound is in this, which there is nothing to play with.
        no_sound: Option<Format>,
    },
    Length(u64),
    Ended,
    Failed(Trouble),
}

/// A video file that is there and can be read, and the subtitles beside it.
#[derive(Debug)]
pub struct Film {
    path: PathBuf,
    id: String,
    tracks: Vec<(PathBuf, String)>,
    /// The one that shows from the start.
    first: Option<(u8, Timeline)>,
}

fn open(given: &Path) -> io::Result<(File, PathBuf)> {
    let path = fs::canonicalize(given)?;
    if REFUSED.iter().any(|p| path.starts_with(p)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(&path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((file, path))
}

fn trouble_of(e: io::Error) -> Trouble {
    match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Trouble::Gone,
        io::ErrorKind::PermissionDenied => Trouble::NotAllowed,
        io::ErrorKind::InvalidInput => Trouble::NotAFile,
        _ => Trouble::Unreadable,
    }
}

/// Looks at the file the person chose. Slow on a slow disk: for a worker thread.
pub fn look(given: &Path, languages: &[String]) -> Result<Film, Trouble> {
    let (mut file, path) = open(given).map_err(trouble_of)?;
    let id = video::film_id(&mut file).map_err(trouble_of)?;
    let (Some(folder), Some(name)) = (given.parent(), given.file_name()) else {
        return Err(Trouble::NotAFile);
    };
    let beside = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.file_name()));
    let found = video::subtitles_for(name, beside, languages);
    let first = video::shown_first(&found).and_then(|i| {
        let text = read_track(&folder.join(&found[i].file))?;
        Some((u8::try_from(i).ok()?, text))
    });
    Ok(Film {
        path,
        id,
        first,
        tracks: found
            .into_iter()
            .map(|s| (folder.join(s.file), s.label))
            .collect(),
    })
}

/// A subtitle file's text; `None` when there is none in it, or it can't be read.
pub fn read_track(file: &Path) -> Option<Timeline> {
    let (file, _) = open(file).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_SUBTITLES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_SUBTITLES {
        return None;
    }
    video::read_subtitles(&bytes)
}

/// The file the places are kept in. Lists come from two threads: one that comes late is dropped.
#[derive(Clone)]
pub struct Shelf {
    file: PathBuf,
    written: Arc<Mutex<u64>>,
}

impl Shelf {
    fn last(&self) -> u64 {
        *self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn write(&self, (n, bytes): (u64, Vec<u8>)) -> io::Result<()> {
        let mut last = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if n > *last {
            private::write(&self.file, &bytes)?;
            *last = n;
        }
        Ok(())
    }
}

pub struct VideoCore<E> {
    engine: E,
    pub shelf: Shelf,
    /// Read when the first film opens.
    places: Option<Places>,
    changes: u64,
    /// The list for [`Self::take_list`].
    list: Option<(u64, Vec<u8>)>,
    /// Where the film was when the engine last knew.
    seen: Cell<u64>,
    /// Counts the choices of subtitles: only the newest shows.
    choices: u64,
    /// The last write failed.
    unwritten: bool,
    said_not_kept: bool,
    film: Option<Film>,
    lines: Timeline,
    view: VideoView,
}

fn view_of(w: Words) -> VideoWords {
    VideoWords {
        title: w.title,
        detail: w.detail,
        get_player: w.get_player,
    }
}

fn no_film() -> VideoView {
    VideoView {
        status: VideoStatus::Empty,
        name: String::new(),
        at: 0,
        length: None,
        can_seek: false,
        volume: 100,
        muted: false,
        speed: USUAL_SPEED,
        full_screen: false,
        subtitles: Vec::new(),
        track: None,
        resumed: None,
        words: None,
    }
}

impl<E: Engine> VideoCore<E> {
    pub fn new(engine: E, places: PathBuf) -> Self {
        VideoCore {
            engine,
            shelf: Shelf {
                file: places,
                written: Arc::default(),
            },
            places: None,
            changes: 0,
            list: None,
            seen: Cell::new(0),
            choices: 0,
            unwritten: false,
            said_not_kept: false,
            film: None,
            lines: Timeline::default(),
            view: no_film(),
        }
    }

    pub fn view(&self) -> VideoView {
        let at = self.at();
        let resumed = self.view.resumed.filter(|from| at < from + RESUMED_FOR);
        VideoView {
            at,
            resumed,
            ..self.view.clone()
        }
    }

    fn at(&self) -> u64 {
        match self.view.status {
            VideoStatus::Ended => self.view.length.unwrap_or(self.view.at),
            VideoStatus::Playing | VideoStatus::Paused => {
                let at = self.engine.at().unwrap_or(self.seen.get());
                self.seen.set(at);
                self.view.length.map_or(at, |l| at.min(l))
            }
            _ => 0,
        }
    }

    /// Whether there is a film to play, seek in and show.
    pub fn has_film(&self) -> bool {
        matches!(
            self.view.status,
            VideoStatus::Playing | VideoStatus::Paused | VideoStatus::Ended
        )
    }

    /// The person chose `file`: the film before it goes.
    pub fn opening(&mut self, file: &Path) {
        self.save();
        self.engine.unload();
        self.film = None;
        self.lines = Timeline::default();
        self.seen.set(0);
        self.choices += 1;
        self.view = VideoView {
            status: VideoStatus::Opening,
            name: file.file_name().map(display_name).unwrap_or_default(),
            volume: self.view.volume,
            muted: self.view.muted,
            full_screen: self.view.full_screen,
            ..no_film()
        };
    }

    pub fn start(&mut self, looked: Result<Film, Trouble>) {
        let film = match looked {
            Ok(film) => film,
            Err(t) => return self.fail(&t),
        };
        if let Err(t) = self.engine.load(&film.path) {
            return self.fail(&t);
        }
        self.engine.volume(self.view.volume, self.view.muted);
        self.view.subtitles = film.tracks.iter().map(|(_, label)| label.clone()).collect();
        if let Some((track, lines)) = &film.first {
            self.view.track = Some(*track);
            self.lines = lines.clone();
        }
        self.film = Some(film);
    }

    fn fail(&mut self, trouble: &Trouble) {
        self.save();
        self.choices += 1;
        self.engine.unload();
        self.film = None;
        self.lines = Timeline::default();
        self.view = VideoView {
            status: VideoStatus::Failed,
            can_seek: false,
            subtitles: Vec::new(),
            track: None,
            resumed: None,
            words: Some(view_of(video::words(trouble))),
            ..self.view.clone()
        };
    }

    pub fn heard(&mut self, what: Heard) {
        match what {
            Heard::Opened {
                length,
                can_seek,
                no_sound,
            } => self.opened(length, can_seek, no_sound),
            Heard::Length(l) => self.view.length = Some(l),
            Heard::Ended if self.has_film() => {
                self.view.at = self.at();
                self.view.status = VideoStatus::Ended;
                self.engine.run(false);
                self.save();
            }
            Heard::Ended => {}
            Heard::Failed(t) => self.fail(&t),
        }
    }

    fn opened(&mut self, length: Option<u64>, can_seek: bool, no_sound: Option<Format>) {
        if self.view.status != VideoStatus::Opening {
            return;
        }
        self.view.length = length;
        self.view.can_seek = can_seek;
        self.view.words = no_sound.map(|f| view_of(video::no_sound(f.name)));
        let id = self.film.as_ref().map(|f| f.id.clone()).unwrap_or_default();
        let place = self.places().find(&id).filter(|_| can_seek);
        if let Some(at) = place.filter(|at| length.is_none_or(|l| *at < l)) {
            self.view.resumed = Some(at);
            self.engine.seek(at, USUAL_SPEED);
        }
        self.run(true);
        if self.view.words.is_none() {
            self.say_not_kept();
        }
    }

    fn run(&mut self, on: bool) {
        self.view.status = if on {
            VideoStatus::Playing
        } else {
            VideoStatus::Paused
        };
        self.engine.run(on);
    }

    pub fn play(&mut self, on: bool) {
        match (self.view.status, on) {
            (VideoStatus::Paused, true) => self.run(true),
            (VideoStatus::Playing, false) => {
                self.view.at = self.at();
                self.run(false);
                self.save();
            }
            (VideoStatus::Ended, true) => {
                self.view.resumed = None;
                self.engine.seek(0, self.view.speed);
                self.run(true);
            }
            _ => {}
        }
    }

    pub fn seek(&mut self, at: u64) {
        if !self.has_film() || !self.view.can_seek {
            return;
        }
        self.view.resumed = None;
        let at = self.view.length.map_or(at, |l| at.min(l));
        self.engine.seek(at, self.view.speed);
        if self.view.status == VideoStatus::Ended {
            self.run(true);
        }
    }

    pub fn speed(&mut self, percent: u16) {
        // Whoever asks, a speed outside the player's range (0 above all) is never taken.
        if !self.has_film()
            || !self.view.can_seek
            || !(MIN_VIDEO_SPEED..=MAX_VIDEO_SPEED).contains(&percent)
        {
            return;
        }
        self.view.speed = percent;
        if self.view.status != VideoStatus::Ended {
            self.engine.seek(self.at(), percent);
        }
    }

    /// Setting the volume is also how a person gets the sound back.
    pub fn volume(&mut self, percent: u8) {
        self.view.volume = percent.min(100);
        self.view.muted = false;
        self.engine.volume(self.view.volume, false);
    }

    pub fn mute(&mut self, on: bool) {
        self.view.muted = on;
        self.engine.volume(self.view.volume, on);
    }

    pub fn full_screen(&mut self, on: bool) {
        self.view.full_screen = on;
    }

    /// The person chose these subtitles: the file to read, and what to give [`Self::read`] with it.
    pub fn choose(&mut self, track: Option<u8>) -> Result<Option<(u64, PathBuf)>, String> {
        self.choices += 1;
        let Some(track) = track else {
            self.view.track = None;
            self.lines = Timeline::default();
            return Ok(None);
        };
        let tracks = self.film.as_ref().map(|f| &f.tracks);
        let (file, _) = tracks
            .and_then(|t| t.get(usize::from(track)))
            .ok_or(NO_LINES)?;
        Ok(Some((self.choices, file.clone())))
    }

    /// What was in the file of a choice; nothing happens if there was another one since.
    pub fn read(&mut self, choice: u64, track: u8, lines: Option<Timeline>) -> Result<(), String> {
        if choice == self.choices {
            self.lines = lines.ok_or(NO_LINES)?;
            self.view.track = Some(track);
        }
        Ok(())
    }

    /// The subtitle to show now, and when another one comes.
    pub fn line(&self) -> (&str, Option<Duration>) {
        if !self.has_film() {
            return ("", None);
        }
        let at = self.at();
        let next = self
            .lines
            .next(at)
            .filter(|_| self.view.status == VideoStatus::Playing)
            .map(|t| Duration::from_millis((t - at) * 100 / u64::from(self.view.speed)));
        (self.lines.at(at), next)
    }

    fn places(&mut self) -> &mut Places {
        let file = &self.shelf.file;
        self.places.get_or_insert_with(|| {
            let bytes = private::read(file, MAX_PLACES_FILE).ok().flatten();
            Places::parse(&bytes.unwrap_or_default())
        })
    }

    /// Notes where the film is. [`Self::take_list`] has it for the disk.
    pub fn save(&mut self) {
        let Some(film) = self.film.as_ref().filter(|_| self.has_film()) else {
            return;
        };
        let ended = self.view.status == VideoStatus::Ended;
        let at = if ended { 0 } else { self.at() };
        let (id, length) = (film.id.clone(), self.view.length);
        if !self.places().keep(&id, at, length) && !self.unwritten {
            return;
        }
        self.changes += 1;
        self.unwritten = false;
        self.list = Some((self.changes, self.places().to_bytes()));
    }

    /// The list to write, away from the window's thread.
    pub fn take_list(&mut self) -> Option<(u64, Vec<u8>)> {
        self.list.take()
    }

    /// The list couldn't be written.
    pub fn not_kept(&mut self) {
        self.unwritten = true;
        self.say_not_kept();
    }

    /// Said once: every film would fail the same way.
    fn say_not_kept(&mut self) {
        if self.unwritten && self.has_film() && !self.said_not_kept {
            self.view.words = Some(VideoWords {
                title: NOT_KEPT.to_owned(),
                detail: "There may be no space left. Free some space in Settings, then pause the video to save your place.".to_owned(),
                get_player: false,
            });
        }
    }

    /// A page shows the view as it is.
    pub fn shown(&mut self) {
        self.said_not_kept |= self
            .view
            .words
            .as_ref()
            .is_some_and(|w| w.title == NOT_KEPT);
    }

    /// The app ends: this waits for the disk.
    pub fn close(&mut self) {
        self.save();
        if self.shelf.last() < self.changes {
            let list = (self.changes, self.places().to_bytes());
            if let Err(e) = self.shelf.write(list) {
                eprintln!("pikko-app: video: the place wasn't saved: {e}");
            }
        }
        self.engine.unload();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pikko_apps_core::video::Part;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Fake {
        did: RefCell<Vec<String>>,
        at: Cell<u64>,
    }

    impl Engine for Rc<Fake> {
        fn load(&self, film: &Path) -> Result<(), Trouble> {
            self.say(format!("load {}", film.display()));
            self.at.set(0);
            Ok(())
        }
        fn unload(&self) {
            self.say("unload".to_owned());
        }
        fn run(&self, on: bool) {
            self.say(format!("run {on}"));
        }
        fn seek(&self, at: u64, speed: u16) {
            self.say(format!("seek {at} at {speed}"));
            self.at.set(at);
        }
        fn volume(&self, percent: u8, muted: bool) {
            self.say(format!("volume {percent} {muted}"));
        }
        fn at(&self) -> Option<u64> {
            Some(self.at.get())
        }
    }

    impl Fake {
        fn say(&self, what: String) {
            self.did.borrow_mut().push(what);
        }

        fn did(&self) -> Vec<String> {
            self.did.take()
        }
    }

    const MINUTE: u64 = 60_000;

    struct Desk {
        folder: tempfile::TempDir,
        fake: Rc<Fake>,
        core: VideoCore<Rc<Fake>>,
    }

    impl Desk {
        fn new() -> Desk {
            let folder = tempfile::tempdir().expect("a folder");
            let fake = Rc::new(Fake::default());
            let core = VideoCore::new(fake.clone(), folder.path().join("state/video.json"));
            Desk { folder, fake, core }
        }

        /// The app, started again.
        fn again(&mut self) {
            self.write();
            self.fake = Rc::new(Fake::default());
            self.core = VideoCore::new(
                self.fake.clone(),
                self.folder.path().join("state/video.json"),
            );
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let file = self.folder.path().join(name);
            fs::write(&file, bytes).expect("written");
            file
        }

        fn open(&mut self, name: &str) {
            let file = self.file(name, name.as_bytes());
            self.core.opening(&file);
            self.write();
            self.core.start(look(&file, &["en_GB".to_owned()]));
        }

        fn play(&mut self, name: &str) {
            self.open(name);
            self.core.heard(opened());
            self.fake.did();
        }

        /// What the window does with a list, but at once.
        fn write(&mut self) {
            if let Some(list) = self.core.take_list()
                && self.core.shelf.write(list).is_err()
            {
                self.core.not_kept();
            }
        }
    }

    /// An hour long.
    fn opened() -> Heard {
        Heard::Opened {
            length: Some(60 * MINUTE),
            can_seek: true,
            no_sound: None,
        }
    }

    fn format(part: Part, name: &'static str) -> Format {
        Format {
            part,
            name: Some(name),
        }
    }

    #[test]
    fn a_film_opens_and_plays_from_its_start() {
        let mut d = Desk::new();
        assert_eq!(d.core.view().status, VideoStatus::Empty);
        d.open("film.webm");
        let v = d.core.view();
        assert_eq!(
            (v.status, v.name.as_str()),
            (VideoStatus::Opening, "film.webm")
        );
        d.core.heard(opened());
        let v = d.core.view();
        assert_eq!(
            (v.status, v.at, v.length),
            (VideoStatus::Playing, 0, Some(60 * MINUTE))
        );
        assert_eq!((v.can_seek, v.resumed, v.words), (true, None, None));
        let did = d.fake.did();
        assert!(
            did[1].ends_with("film.webm") && did[1].starts_with("load"),
            "{did:?}"
        );
        assert_eq!(did[2..], ["volume 100 false", "run true"]);
    }

    #[test]
    fn it_carries_on_where_it_was_stopped() {
        let mut d = Desk::new();
        d.play("film.webm");
        d.fake.at.set(20 * MINUTE);
        d.core.play(false);
        assert_eq!(d.core.view().status, VideoStatus::Paused);
        d.again();
        d.open("film.webm");
        d.core.heard(opened());
        assert_eq!(d.core.view().resumed, Some(20 * MINUTE));
        assert_eq!(d.fake.did()[3..], ["seek 1200000 at 100", "run true"]);
        // After a minute it isn't worth offering the beginning any more.
        d.fake.at.set(21 * MINUTE - 1);
        assert_eq!(d.core.view().resumed, Some(20 * MINUTE));
        d.fake.at.set(21 * MINUTE);
        assert_eq!(d.core.view().resumed, None);
        d.fake.at.set(20 * MINUTE);
        d.core.seek(0);
        assert_eq!((d.core.view().at, d.core.view().resumed), (0, None));
    }

    #[test]
    fn every_way_to_leave_a_film_keeps_its_place() {
        let mut d = Desk::new();
        let ways: [fn(&mut Desk); 4] = [
            |d| d.core.save(),
            |d| d.core.close(),
            |d| d.core.opening(Path::new("/other.webm")),
            |d| d.core.heard(Heard::Failed(Trouble::Unreadable)),
        ];
        for (i, leave) in ways.into_iter().enumerate() {
            let at = (i as u64 + 1) * MINUTE;
            d.play("film.webm");
            d.fake.at.set(at);
            leave(&mut d);
            d.again();
            d.open("film.webm");
            d.core.heard(opened());
            assert_eq!(d.core.view().resumed, Some(at), "way {i}");
        }
    }

    #[test]
    fn a_finished_film_starts_from_the_beginning() {
        let mut d = Desk::new();
        d.play("film.webm");
        d.fake.at.set(30 * MINUTE);
        d.core.play(false);
        d.core.play(true);
        d.fake.at.set(59 * MINUTE);
        d.core.heard(Heard::Ended);
        let v = d.core.view();
        assert_eq!((v.status, v.at), (VideoStatus::Ended, 60 * MINUTE));
        d.fake.did();
        d.core.play(true);
        assert_eq!(d.fake.did(), ["seek 0 at 100", "run true"]);
        d.again();
        d.open("film.webm");
        d.core.heard(opened());
        assert_eq!(d.core.view().resumed, None);
    }

    #[test]
    fn an_older_list_never_replaces_a_newer_one() {
        let mut d = Desk::new();
        d.play("film.webm");
        d.fake.at.set(10 * MINUTE);
        d.core.save();
        let older = d.core.take_list().expect("changed");
        d.fake.at.set(11 * MINUTE);
        d.core.save();
        d.write();
        d.core.shelf.write(older).expect("nothing to do");
        d.again();
        d.open("film.webm");
        d.core.heard(opened());
        assert_eq!(d.core.view().resumed, Some(11 * MINUTE));
    }

    #[test]
    fn a_place_that_cant_be_saved_is_said_once_and_tried_again() {
        let mut d = Desk::new();
        let state = d.file("state", b"in the way");
        d.play("film.webm");
        d.fake.at.set(10 * MINUTE);
        d.core.play(false);
        assert_eq!(d.core.view().words, None, "the disk hasn't answered");
        d.write();
        let words = d.core.view().words.expect("said");
        assert!(
            words.title.contains("remember") && !words.get_player,
            "{words:?}"
        );
        fs::remove_file(state).expect("gone");
        d.core.save();
        d.again();
        d.open("film.webm");
        d.core.heard(opened());
        assert_eq!(d.core.view().resumed, Some(10 * MINUTE));
    }

    #[test]
    fn a_film_that_breaks_off_keeps_its_place() {
        let mut d = Desk::new();
        d.play("film.webm");
        d.fake.at.set(20 * MINUTE);
        d.core.heard(Heard::Failed(Trouble::Damaged));
        assert_eq!(d.core.view().status, VideoStatus::Failed);
        assert_eq!(d.fake.did(), ["unload"]);
        d.again();
        d.open("film.webm");
        d.core.heard(opened());
        assert_eq!(d.core.view().resumed, Some(20 * MINUTE));
    }

    #[test]
    fn a_place_that_wasnt_saved_as_the_film_went_is_said_over_the_next() {
        let mut d = Desk::new();
        d.file("state", b"in the way");
        d.play("film.webm");
        d.fake.at.set(10 * MINUTE);
        d.core.opening(Path::new("/other.webm"));
        d.write();
        d.play("other.webm");
        let words = d.core.view().words.expect("said");
        assert!(words.title.contains("remember"), "{words:?}");
        // Until a page has shown it.
        d.play("third.webm");
        assert_eq!(d.core.view().words, Some(words));
        d.core.shown();
        d.play("film.webm");
        assert_eq!(d.core.view().words, None);
    }

    #[test]
    fn a_picture_that_cant_be_shown_stops_the_film() {
        let mut d = Desk::new();
        d.open("film.mp4");
        d.fake.did();
        let h264 = format(Part::Picture, "H.264");
        d.core.heard(Heard::Failed(Trouble::Format(h264)));
        let v = d.core.view();
        assert_eq!(
            (v.status, v.name.as_str()),
            (VideoStatus::Failed, "film.mp4")
        );
        let words = v.words.expect("said");
        assert!(
            words.detail.contains("H.264") && words.get_player,
            "{words:?}"
        );
        assert_eq!(d.fake.did(), ["unload"], "no sound on its own");
        // Nothing to play, and nothing to remember.
        d.core.play(true);
        d.core.seek(5 * MINUTE);
        assert_eq!(d.fake.did(), Vec::<String>::new());
        d.core.save();
        assert_eq!(d.core.take_list(), None);
    }

    #[test]
    fn a_film_without_its_sound_still_plays() {
        let mut d = Desk::new();
        d.open("film.mkv");
        d.core.heard(Heard::Opened {
            length: Some(60 * MINUTE),
            can_seek: true,
            no_sound: Some(format(Part::Sound, "AAC")),
        });
        let v = d.core.view();
        assert_eq!(v.status, VideoStatus::Playing);
        assert!(v.words.expect("said").detail.contains("AAC"));
        // The next one has nothing to do with it.
        d.play("other.webm");
        assert_eq!(d.core.view().words, None);
    }

    #[test]
    fn seeking_stays_inside_the_film_and_plays_on_after_the_end() {
        let mut d = Desk::new();
        d.play("film.webm");
        d.core.seek(90 * MINUTE);
        assert_eq!(d.core.view().at, 60 * MINUTE);
        d.core.heard(Heard::Ended);
        d.fake.did();
        d.core.seek(59 * MINUTE);
        assert_eq!(d.fake.did(), ["seek 3540000 at 100", "run true"]);
        // One that can't be moved in stays where it is, at its own speed.
        d.open("live.webm");
        d.core.heard(Heard::Opened {
            length: None,
            can_seek: false,
            no_sound: None,
        });
        d.fake.did();
        d.core.seek(MINUTE);
        d.core.speed(200);
        assert_eq!(d.fake.did(), Vec::<String>::new());
        assert_eq!(d.core.view().speed, 100);
    }

    #[test]
    fn speed_and_volume() {
        let mut d = Desk::new();
        d.play("film.webm");
        d.fake.at.set(MINUTE);
        d.core.speed(150);
        d.core.seek(2 * MINUTE);
        d.core.mute(true);
        d.core.volume(40);
        assert_eq!(
            d.fake.did(),
            [
                "seek 60000 at 150",
                "seek 120000 at 150",
                "volume 100 true",
                "volume 40 false"
            ]
        );
        // A speed outside the range (0 above all: the timers divide by it) is never taken.
        for wrong in [0, MIN_VIDEO_SPEED - 1, MAX_VIDEO_SPEED + 1] {
            d.core.speed(wrong);
        }
        assert_eq!(d.core.view().speed, 150);
        assert_eq!(d.fake.did(), Vec::<String>::new());
        d.play("other.webm");
        let v = d.core.view();
        assert_eq!(
            (v.speed, v.volume),
            (100, 40),
            "the volume is the person's, not the film's"
        );
    }

    #[test]
    fn subtitles_beside_the_film() {
        const EN: &[u8] = b"1\n00:00:01,000 --> 00:00:03,000\nHello\n";
        const DE: &[u8] = b"1\n00:00:01,000 --> 00:00:03,000\nHallo\n";
        let mut d = Desk::new();
        d.file("film.en.srt", EN);
        d.file("film.de.srt", DE);
        d.file("film.fr.srt", b"nothing to show");
        d.play("film.webm");
        let v = d.core.view();
        assert_eq!(v.subtitles, ["English", "French", "German"]);
        assert_eq!(v.track, Some(0), "in the person's language");
        d.core.speed(200);
        assert_eq!(d.core.line(), ("", Some(Duration::from_millis(500))));
        d.fake.at.set(1_000);
        assert_eq!(d.core.line(), ("Hello", Some(Duration::from_secs(1))));
        d.core.play(false);
        assert_eq!(
            d.core.line(),
            ("Hello", None),
            "no timer while it stands still"
        );

        let (n, file) = d.core.choose(Some(2)).expect("there").expect("a file");
        assert_eq!(d.core.read(n, 2, read_track(&file)), Ok(()));
        assert_eq!((d.core.line().0, d.core.view().track), ("Hallo", Some(2)));
        let (n, file) = d.core.choose(Some(1)).expect("there").expect("a file");
        assert!(d.core.read(n, 1, read_track(&file)).is_err());
        assert_eq!((d.core.line().0, d.core.view().track), ("Hallo", Some(2)));
        assert_eq!(d.core.choose(None), Ok(None));
        assert_eq!((d.core.line().0, d.core.view().track), ("", None));
        assert!(d.core.choose(Some(3)).is_err());
        d.play("other.webm");
        assert_eq!(d.core.view().subtitles, Vec::<String>::new());
    }

    #[test]
    fn only_the_newest_choice_of_subtitles_counts() {
        const HELLO: &[u8] = b"1\n00:00:00,000 --> 00:00:03,000\nHello\n";
        let mut d = Desk::new();
        d.file("film.en.srt", HELLO);
        d.file("film.de.srt", HELLO);
        let later: [fn(&mut Desk); 4] = [
            |d| assert_eq!(d.core.choose(None), Ok(None)),
            |d| drop(d.core.choose(Some(1))),
            |d| d.play("other.webm"),
            |d| d.core.heard(Heard::Failed(Trouble::Damaged)),
        ];
        for (i, later) in later.into_iter().enumerate() {
            d.play("film.webm");
            let (n, file) = d.core.choose(Some(1)).expect("there").expect("a file");
            later(&mut d);
            let before = d.core.view();
            assert_eq!(d.core.read(n, 1, read_track(&file)), Ok(()), "{i}");
            assert_eq!(d.core.read(n, 1, None), Ok(()), "{i}: no error either");
            assert_eq!(d.core.view(), before, "{i}");
        }
    }

    #[test]
    fn only_a_plain_file_that_is_there_opens() {
        let d = Desk::new();
        let look = |p: &Path| look(p, &[]).map(|_| ());
        assert_eq!(look(&d.folder.path().join("gone.webm")), Err(Trouble::Gone));
        assert_eq!(look(d.folder.path()), Err(Trouble::NotAFile));
        assert_eq!(look(Path::new("/dev/zero")), Err(Trouble::NotAFile));
        let link = d.folder.path().join("film.webm");
        std::os::unix::fs::symlink("/proc/self/mem", &link).expect("a link");
        assert_eq!(look(&link), Err(Trouble::NotAFile));
        assert_eq!(
            look(&d.file("empty.webm", b"")),
            Ok(()),
            "the engine says what is in it"
        );
        // The same for subtitles.
        assert_eq!(read_track(&link), None);
        let big = vec![b'a'; MAX_SUBTITLES as usize + 1];
        assert_eq!(read_track(&d.file("film.srt", &big)), None);
    }

    #[test]
    fn subtitles_are_looked_for_where_the_person_sees_the_film() {
        let mut d = Desk::new();
        let real = d.folder.path().join("disk");
        fs::create_dir(&real).expect("made");
        fs::write(real.join("0001.webm"), b"film").expect("written");
        let link = d.folder.path().join("film.webm");
        std::os::unix::fs::symlink(real.join("0001.webm"), &link).expect("a link");
        d.file("film.srt", b"1\n00:00:00,000 --> 00:00:03,000\nHello\n");
        d.core.opening(&link);
        d.core.start(look(&link, &[]));
        d.core.heard(opened());
        assert_eq!(d.core.view().name, "film.webm");
        assert_eq!(d.core.line().0, "Hello");
    }
}
