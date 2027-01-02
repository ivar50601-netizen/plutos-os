//! How much of the helper one app's rings may take (Task 22). What a frame
//! costs depends on the tree it changes, not on its size: thirty bytes can
//! have 50,000 nodes looked through. So the work is counted in time.
//!
//! - Frames are worked through in turns ([`Turns`]), by one ring at a time
//!   whichever app it is. After `turn_time` the sources are left alone for a
//!   while (`turn_rest`) and the next ring in line goes on. So a read, the
//!   compositor's word that an app may not be seen any more, and everything
//!   else the helper does get through between turns, whatever the rings do.
//! - Over a longer time each app has a [`Share`]. A ring of an app that used
//!   it up is dropped and rests ([`SceneStream::overworked`]).
//! - Memory has budgets for an app and for all
//!   ([`Sources::keep_within`](super::sources::Sources::keep_within)); a ring
//!   that goes over isn't read any more.
//!
//! Every platform tests it; `consumer` gives it the real rings.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pap_schema::pb;
use pap_tree::RectI;
use tokio::sync::{Mutex, MutexGuard, mpsc, watch};

use super::scene::{self, SceneStream};
use super::sources::{SharedSources, Sources};
use crate::pikko::config::RingLimits;

/// What a ring's tasks ask of the connection's.
#[derive(Debug)]
pub enum Ask {
    Invoke(u32, Box<pb::Invoke>),
    Snapshot(u32),
    /// This ring isn't read any more.
    Stop(u32),
}

/// What the compositor shows of a scene now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shown {
    /// The newest seq that is on screen.
    pub seq: u64,
    /// Where one of the shell's surfaces is with that picture.
    pub place: Option<RectI>,
}

/// What the compositor has said of a scene, as the connection pairs it up.
/// A shell surface's new place is followed by a `scene_committed`: the seq
/// its commit latched, or the one on screen again when only the place
/// changed. The two may come in different reads of the socket, so a place
/// waits for that seq and goes with it: a new place never pairs with an
/// older tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Said {
    pub shown: Shown,
    place: Option<Option<RectI>>,
}

impl Said {
    pub fn new(place: Option<RectI>) -> Said {
        Said {
            shown: Shown { seq: 0, place },
            place: None,
        }
    }

    /// `shell_scene_geometry`.
    pub fn place(&mut self, place: Option<RectI>) {
        self.place = Some(place);
    }

    /// `scene_committed`.
    pub fn committed(&mut self, seq: u64) {
        self.shown.seq = seq;
        if let Some(p) = self.place.take() {
            self.shown.place = p;
        }
    }
}

/// The time one app has for its rings' frames.
#[derive(Debug)]
pub struct Share {
    left: Duration,
    at: Instant,
}

impl Share {
    pub fn new(limits: &RingLimits, now: Instant) -> Share {
        Share {
            left: limits.app_burst,
            at: now,
        }
    }

    fn fill(&mut self, now: Instant, limits: &RingLimits) {
        let more = now.saturating_duration_since(self.at) / limits.app_share.max(1);
        self.left = (self.left + more).min(limits.app_burst);
        self.at = now;
    }

    /// Takes `d` from it; false when there wasn't that much.
    pub fn spend(&mut self, d: Duration, now: Instant, limits: &RingLimits) -> bool {
        self.fill(now, limits);
        let enough = d <= self.left;
        self.left = self.left.saturating_sub(d);
        enough
    }
}

struct Line {
    /// Time worked since the last rest.
    worked: Duration,
    /// When the last turn ended.
    at: Instant,
    apps: HashMap<String, Share>,
}

/// Whose turn it is, for all rings of a connection, first come first served.
pub struct Turns {
    limits: RingLimits,
    line: Mutex<Line>,
}

impl Turns {
    pub fn new(limits: RingLimits) -> Turns {
        Turns {
            limits,
            line: Mutex::new(Line {
                worked: Duration::ZERO,
                at: Instant::now(),
                apps: HashMap::new(),
            }),
        }
    }

    async fn next<'a>(&'a self, app: &'a str) -> Turn<'a> {
        let mut line = self.line.lock().await;
        let now = Instant::now();
        // Time nobody worked was a rest.
        let idle = now.saturating_duration_since(line.at) / self.limits.turn_rest.max(1);
        line.worked = line.worked.saturating_sub(idle);
        // An app with its whole share back is as one never seen.
        line.apps.retain(|_, s| {
            s.fill(now, &self.limits);
            s.left < self.limits.app_burst
        });
        Turn {
            line,
            limits: &self.limits,
            app,
            within: true,
        }
    }
}

struct Turn<'a> {
    line: MutexGuard<'a, Line>,
    limits: &'a RingLimits,
    app: &'a str,
    /// The app has some of its share left.
    within: bool,
}

impl Turn<'_> {
    fn spent(&mut self, d: Duration) {
        let now = Instant::now();
        self.line.worked += d;
        let share = match self.line.apps.get_mut(self.app) {
            Some(s) => s,
            None => self
                .line
                .apps
                .entry(self.app.to_owned())
                .or_insert_with(|| Share::new(self.limits, now)),
        };
        self.within &= share.spend(d, now, self.limits);
    }

    fn over(&self) -> bool {
        !self.within || self.line.worked >= self.limits.turn_time
    }

    /// Ends the turn; nobody has the next one before the rest is over.
    async fn end(mut self) {
        if self.line.worked >= self.limits.turn_time {
            tokio::time::sleep(self.line.worked * self.limits.turn_rest).await;
            self.line.worked = Duration::ZERO;
        }
        self.line.at = Instant::now();
    }
}

/// What [`Feed::work`] came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Worked {
    Done,
    /// Its app used up its share: don't read the ring before then.
    RestUntil(Instant),
    /// The scene went, or isn't read any more.
    Gone,
}

/// One ring's frames on their way to its source.
pub struct Feed {
    tag: u32,
    app: String,
    sources: SharedSources,
    turns: Arc<Turns>,
    shown: watch::Receiver<Shown>,
    asks: mpsc::UnboundedSender<Ask>,
    limits: RingLimits,
    stream: SceneStream,
    /// Frames read from the ring and not looked at yet.
    in_hand: VecDeque<Vec<u8>>,
    in_hand_bytes: usize,
}

/// What a frame in hand takes beside its bytes.
const FRAME_OVERHEAD: usize = 64;

/// At `at`; never when there is no such time.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

impl Feed {
    pub fn new(
        tag: u32,
        app: String,
        sources: SharedSources,
        turns: Arc<Turns>,
        shown: watch::Receiver<Shown>,
        asks: mpsc::UnboundedSender<Ask>,
        limits: RingLimits,
    ) -> Feed {
        Feed {
            tag,
            app,
            sources,
            turns,
            shown,
            asks,
            stream: SceneStream::new(limits.clone(), Instant::now()),
            limits,
            in_hand: VecDeque::new(),
            in_hand_bytes: 0,
        }
    }

    /// Reads the ring once with `read` (its frames, and whether some were
    /// dropped) when it is this ring's turn, and works through the frames
    /// and through what waited for a picture that is on screen now.
    pub async fn work(&mut self, read: impl FnOnce() -> (Vec<Vec<u8>>, bool)) -> Worked {
        let (turns, app) = (self.turns.clone(), self.app.clone());
        let mut read = Some(read);
        loop {
            let mut next = std::pin::pin!(turns.next(&app));
            let mut turn = loop {
                // Others may have the turn for longer than an old tree is good.
                let wake = match self.drop_stale() {
                    Some(at) => at,
                    None => return Worked::Gone,
                };
                tokio::select! {
                    biased;
                    turn = &mut next => break turn,
                    () = until(wake) => {}
                }
            };
            if let Some(read) = read.take() {
                let began = Instant::now();
                let (frames, dropped) = read();
                if dropped {
                    self.stream.resync(began);
                }
                self.in_hand_bytes = frames.iter().map(|f| f.len() + FRAME_OVERHEAD).sum();
                self.in_hand = frames.into();
                // It counts from now on: a rest may come before the first step.
                let there = self.count();
                turn.spent(began.elapsed());
                if !there {
                    turn.end().await;
                    return Worked::Gone;
                }
            }
            let mut more = true;
            while more && !turn.over() {
                let Some((m, took)) = self.step() else {
                    turn.end().await;
                    return Worked::Gone;
                };
                more = m;
                turn.spent(took);
            }
            if !turn.within {
                self.hear_answers();
                self.in_hand = VecDeque::new();
                self.in_hand_bytes = 0;
                let until = self.stream.overworked(Instant::now());
                let there = self.step().is_some();
                turn.end().await;
                return if there {
                    Worked::RestUntil(until)
                } else {
                    Worked::Gone
                };
            }
            turn.end().await;
            if !more {
                return Worked::Done;
            }
        }
    }

    /// One frame: whether there may be more, and how long it took (the wait
    /// for the sources aside). None when the source has gone or isn't read
    /// any more.
    fn step(&mut self) -> Option<(bool, Duration)> {
        let mut all = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        let s = all.read_ring(self.tag)?;
        let began = Instant::now();
        let shown = *self.shown.borrow();
        self.stream.committed(shown.seq);
        let more = self.stream.apply_next(s, began)
            || match self.in_hand.pop_front() {
                Some(f) => {
                    self.in_hand_bytes -= f.len() + FRAME_OVERHEAD;
                    self.stream.frame(s, f, began);
                    true
                }
                None => false,
            };
        if self.stream.caught_up(s) {
            // Not before: the old tree goes with the old place.
            s.place = shown.place;
        }
        // After the frame: it may be what the stream waited for.
        self.stream.tick(s, began);
        self.count_in(&mut all).then(|| (more, began.elapsed()))
    }

    /// Says what this ring's frames take, and stops the rings that are over
    /// the memory budgets. False when this one is.
    fn count_in(&self, all: &mut Sources) -> bool {
        let Some(s) = all.read_ring(self.tag) else {
            return false;
        };
        s.queued = self.in_hand_bytes
            + self.stream.waiting_bytes()
            + self.stream.waiting() * FRAME_OVERHEAD;
        let mut there = true;
        for tag in all.keep_within(&self.limits) {
            there &= tag != self.tag;
            let _ = self.asks.send(Ask::Stop(tag));
        }
        there
    }

    fn count(&self) -> bool {
        let mut all = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        self.count_in(&mut all)
    }

    /// The answers among the frames in hand, which are about to be dropped:
    /// what the app did is done, and its asker has to hear so.
    fn hear_answers(&mut self) {
        let mut all = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = all.read_ring(self.tag) {
            for f in &self.in_hand {
                scene::hear(s, f);
            }
        }
    }

    /// A tree out of step for too long goes. Returns when to look again;
    /// None when the source has gone. A snapshot isn't given up here: its
    /// next parts may be in hand, or in the ring.
    fn drop_stale(&mut self) -> Option<Option<Instant>> {
        let now = Instant::now();
        let mut all = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        self.stream.drop_stale(all.read_ring(self.tag)?, now);
        Some(self.stream.stale_after(now))
    }

    /// What time alone changes, and the question for a fresh snapshot when
    /// it is due. Returns when to call this again if nothing comes before;
    /// None when the source has gone.
    pub fn tick(&mut self) -> Option<Option<Instant>> {
        let now = Instant::now();
        let mut all = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        self.stream.tick(all.read_ring(self.tag)?, now);
        drop(all);
        if self.stream.ask(now) {
            self.asks.send(Ask::Snapshot(self.tag)).ok()?;
        }
        Some(self.stream.wake_at(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32) -> Option<RectI> {
        Some(RectI {
            x,
            y: 0,
            w: 10,
            h: 10,
        })
    }

    #[test]
    fn a_place_waits_for_the_seq_after_it() {
        let mut s = Said::new(rect(0));
        s.committed(4);
        assert_eq!(
            s.shown,
            Shown {
                seq: 4,
                place: rect(0)
            }
        );
        // The socket was read between the two: the new place doesn't go with 4.
        s.place(rect(30));
        assert_eq!(
            s.shown,
            Shown {
                seq: 4,
                place: rect(0)
            },
            "not with the old tree"
        );
        s.committed(5);
        assert_eq!(
            s.shown,
            Shown {
                seq: 5,
                place: rect(30)
            }
        );
        // Only the place changed: the compositor says the seq on screen again.
        s.place(rect(60));
        s.committed(5);
        assert_eq!(
            s.shown,
            Shown {
                seq: 5,
                place: rect(60)
            }
        );
        // A commit in the same place leaves it.
        s.committed(6);
        assert_eq!(
            s.shown,
            Shown {
                seq: 6,
                place: rect(60)
            }
        );
        // Shown nowhere any more.
        s.place(None);
        s.committed(6);
        assert_eq!(s.shown.place, None);
    }
}
