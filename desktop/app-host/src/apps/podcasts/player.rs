//! What plays, without a sound card or a toolkit.

use gtk4::glib;
use pikko_app_bridge::{PODCASTS_SPEEDS, PodcastsPlay, PodcastsPlayer};
use pikko_music_core::engine::Engine;
use pikko_music_core::source::{Fault, Source, SourceEvent};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use super::core::{Place, Track};

const FROM_THE_BEGINNING: &str =
    "This show's server only plays it from the beginning, at normal speed.";
const NOT_REACHED: &str =
    "This episode couldn't be reached. Check your connection, then press play again.";
const LOST: &str = "The connection was lost. Press play to carry on from here.";
const WRONG_KIND: &str = "This computer can't play this kind of episode.";
pub(super) const ELSEWHERE: &str = "This episode is at an address that isn't secure, or isn't on the internet, so Plutos doesn't open it.";
const NO_LUCK: &str = "This episode couldn't be played. Press play to try again.";

/// Where an episode is, once no redirect is left and each was to a secure place on the internet.
pub(super) fn find(uri: &str) -> Result<String, Fault> {
    if uri.starts_with("file:") {
        return Ok(uri.to_owned());
    }
    let found = pikko_fetch::find(uri, Duration::from_secs(30));
    glib::MainContext::new()
        .block_on(found)
        .map_err(|why| match why {
            pikko_fetch::Fault::Refused => Fault::Refused,
            _ => Fault::Unreachable,
        })
}

/// What makes the sound: see [`Engine`].
pub trait Sound {
    fn open(&self, s: &Source);
    fn listen(&self, on: bool);
    fn jump(&self, to: u32) -> bool;
    fn speed(&self, percent: u32) -> bool;
    fn place(&self) -> Option<u32>;
    fn stop(&self);
}

impl Sound for Engine {
    fn open(&self, s: &Source) {
        Engine::open(self, s, find);
    }
    fn listen(&self, on: bool) {
        Engine::listen(self, on);
    }
    fn jump(&self, to: u32) -> bool {
        Engine::jump(self, to)
    }
    fn speed(&self, percent: u32) -> bool {
        Engine::speed(self, percent)
    }
    fn place(&self) -> Option<u32> {
        Engine::place(self)
    }
    fn stop(&self) {
        Engine::stop(self);
    }
}

struct Now {
    track: Track,
    /// Its place when that was last known.
    at: u32,
    play: PodcastsPlay,
    /// It was heard since it was opened.
    begun: bool,
    /// Set when its server only gives it from the beginning: the place the person had, which an
    /// earlier one doesn't replace.
    had: Option<u32>,
    problem: Option<String>,
}

pub struct Player {
    sound: Option<Arc<dyn Sound>>,
    agent: &'static str,
    speed: u8,
    now: Option<Now>,
    /// Counts up, so what an earlier source still says is told apart.
    run: i64,
    open: bool,
}

impl Player {
    /// With the episode of last time, held.
    pub fn new(agent: &'static str, speed: u8, last: Option<Track>) -> Player {
        Player {
            sound: None,
            agent,
            speed,
            now: last.map(|track| Now::of(track, PodcastsPlay::Paused)),
            run: 0,
            open: false,
        }
    }

    pub fn plug(&mut self, sound: Arc<dyn Sound>) {
        self.sound = Some(sound);
    }

    pub fn speed(&self) -> u8 {
        match &self.now {
            Some(now) if now.had.is_some() => 100,
            _ => self.speed,
        }
    }

    pub fn play(&self) -> Option<PodcastsPlay> {
        self.now.as_ref().map(|n| n.play)
    }

    pub fn track(&self) -> Option<&Track> {
        self.now.as_ref().map(|n| &n.track)
    }

    pub fn is_on(&self, show: Uuid, episode: &str) -> bool {
        self.track()
            .is_some_and(|t| t.show == show && t.episode == episode)
    }

    pub fn at(&self) -> u32 {
        let told = self.sound.as_ref().filter(|_| self.open);
        told.and_then(|s| s.place())
            .or(self.now.as_ref().map(|n| n.at))
            .unwrap_or(0)
    }

    pub fn view(&self, sleep_s: Option<u32>) -> Option<PodcastsPlayer> {
        let now = self.now.as_ref()?;
        Some(PodcastsPlayer {
            show: now.track.show,
            episode: now.track.episode.clone(),
            title: now.track.title.clone(),
            show_name: now.track.show_name.clone(),
            play: now.play,
            position_s: self.at(),
            length_s: now.track.length,
            speed: self.speed(),
            sleep_s,
            problem: now.problem.clone(),
        })
    }

    /// Where the person is, to be kept.
    pub fn place(&self) -> Option<Place> {
        let at = self.at();
        let now = self.now.as_ref()?;
        now.had
            .is_none_or(|had| at > had)
            .then(|| now.place(at, false))
    }

    /// Plays another episode. Gives the place in the one before.
    pub fn start(&mut self, track: Track) -> Option<Place> {
        let before = self.leave();
        self.now = Some(Now::of(track, PodcastsPlay::Waiting));
        self.open();
        before
    }

    fn open(&mut self) {
        let (Some(now), Some(sound)) = (&mut self.now, &self.sound) else {
            return;
        };
        let whole = now.had.is_some();
        self.run += 1;
        self.open = true;
        now.play = PodcastsPlay::Waiting;
        now.begun = false;
        let file = now.track.file.as_ref();
        let file = file.and_then(|f| glib::filename_to_uri(f, None).ok());
        sound.open(&Source {
            id: self.run,
            uri: file.map_or_else(|| now.track.url.clone(), String::from),
            start_s: if whole { 0 } else { now.at },
            speed: if whole { 100 } else { self.speed.into() },
            agent: self.agent.to_owned(),
        });
    }

    pub fn resume(&mut self) {
        let (Some(now), Some(sound)) = (&mut self.now, &self.sound) else {
            return;
        };
        if now.play != PodcastsPlay::Paused {
            return;
        }
        now.problem = None;
        if !self.open {
            if now.had.is_some() {
                now.at = 0;
            }
            return self.open();
        }
        now.play = match sound.place() {
            Some(_) => PodcastsPlay::Playing,
            None => PodcastsPlay::Waiting,
        };
        sound.listen(true);
    }

    pub fn pause(&mut self) -> Option<Place> {
        let at = self.at();
        let now = self.now.as_mut()?;
        if now.play == PodcastsPlay::Paused {
            return None;
        }
        now.at = at;
        now.play = PodcastsPlay::Paused;
        if let Some(sound) = &self.sound {
            sound.listen(false);
        }
        self.place()
    }

    /// Lets go of an episode that has been held for a while. It is opened again at its place.
    pub fn rest(&mut self) {
        if self.play() == Some(PodcastsPlay::Paused) {
            self.stop();
        }
    }

    fn stop(&mut self) {
        let at = self.at();
        if let Some(now) = &mut self.now {
            now.at = at;
        }
        if let Some(sound) = self.sound.as_ref().filter(|_| self.open) {
            sound.stop();
        }
        self.open = false;
    }

    /// The episode has a file now, or has none any more. One that plays goes on as it does.
    pub fn has_file(&mut self, file: Option<PathBuf>) {
        let Some(now) = &mut self.now else { return };
        now.track.file = file;
        if now.play == PodcastsPlay::Paused {
            self.stop();
            if let Some(now) = &mut self.now
                && let Some(had) = now.had.take()
            {
                now.at = now.at.max(had);
                now.problem = None;
            }
        }
    }

    /// Nothing is in the player any more. Gives the place in what was.
    pub fn leave(&mut self) -> Option<Place> {
        self.stop();
        let place = self.place();
        self.now = None;
        place
    }

    pub fn skip(&mut self, by: i32) -> Option<Place> {
        self.go(self.at().saturating_add_signed(by))
    }

    pub fn go(&mut self, to: u32) -> Option<Place> {
        let now = self.now.as_mut()?;
        let last = now.track.length.map(|l| l.saturating_sub(1));
        let to = to.min(last.unwrap_or(u32::MAX));
        let whole = now.had.is_some();
        let went = match self.sound.as_ref().filter(|_| self.open) {
            Some(sound) => !whole && sound.jump(to),
            None => !whole,
        };
        if !went {
            now.problem = Some(FROM_THE_BEGINNING.to_owned());
            return None;
        }
        now.at = to;
        self.place()
    }

    /// In percent. Gives the speed to keep.
    pub fn set_speed(&mut self, percent: u32) -> Option<u8> {
        let (slowest, fastest) = (*PODCASTS_SPEEDS.start(), *PODCASTS_SPEEDS.end());
        let percent = percent.clamp(slowest.into(), fastest.into());
        let at = self.at();
        if let (Some(now), Some(sound), true) = (&mut self.now, &self.sound, self.open) {
            if now.had.is_some() || !sound.speed(percent) {
                now.problem = Some(FROM_THE_BEGINNING.to_owned());
                return None;
            }
            now.at = at;
        }
        self.speed = percent as u8;
        Some(self.speed)
    }

    /// Something to say about what plays.
    pub fn say(&mut self, problem: String) {
        if let Some(now) = &mut self.now {
            now.problem = Some(problem);
        }
    }

    /// What the sound says. Gives a place to keep when it stopped.
    pub fn hear(&mut self, run: i64, what: SourceEvent) -> Option<Place> {
        if run != self.run || !self.open {
            return None;
        }
        let at = self.at();
        let now = self.now.as_mut()?;
        let held = now.play == PodcastsPlay::Paused;
        match what {
            SourceEvent::Length(s) => now.track.length = Some(s),
            SourceEvent::Playing => {
                now.at = at;
                now.begun = true;
                if !held {
                    now.play = PodcastsPlay::Playing;
                }
            }
            SourceEvent::Waiting => {
                now.at = at;
                if !held {
                    now.play = PodcastsPlay::Waiting;
                }
            }
            SourceEvent::Ended => {
                self.open = false;
                now.at = 0;
                now.play = PodcastsPlay::Paused;
                return Some(now.place(0, true));
            }
            SourceEvent::Failed {
                why: Fault::NoSeeking,
                ..
            } => {
                self.open = false;
                now.had = Some(now.at);
                now.at = 0;
                now.problem = Some(FROM_THE_BEGINNING.to_owned());
                if !held {
                    self.open();
                }
            }
            SourceEvent::Failed { why, at } => {
                self.open = false;
                now.at = at.unwrap_or(now.at);
                now.play = PodcastsPlay::Paused;
                now.problem = Some(words(why, now.begun).to_owned());
                return self.place();
            }
        }
        None
    }
}

impl Now {
    fn of(track: Track, play: PodcastsPlay) -> Now {
        Now {
            at: track.at,
            track,
            play,
            begun: false,
            had: None,
            problem: None,
        }
    }

    fn place(&self, at: u32, ended: bool) -> Place {
        Place {
            show: self.track.show,
            episode: self.track.episode.clone(),
            at,
            length: self.track.length,
            ended,
        }
    }
}

fn words(why: Fault, begun: bool) -> &'static str {
    match why {
        Fault::Unreachable if begun => LOST,
        Fault::Unreachable => NOT_REACHED,
        Fault::Format => WRONG_KIND,
        Fault::NoSeeking => FROM_THE_BEGINNING,
        Fault::Refused => ELSEWHERE,
        Fault::Other => NO_LUCK,
    }
}
