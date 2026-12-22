//! The playback engine (GStreamer `playbin3`, audio only) and the `Deck` that
//! walks a queue with it. A fresh pipeline is built for every track, so a late
//! message from the last track can never be taken for the next one.

use crate::library::Track;
use crate::mpris::{NowPlaying, Status, Transport};
use crate::offline::keep_sources;
use crate::queue::Queue;
use crate::source::{Run, SourceEvent};
use gst::prelude::*;
use gstreamer as gst;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// The one sentence shown for a song that cannot be played.
pub const CANT_PLAY: &str = "That song can't be played any more.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sink {
    /// The system's audio output.
    Auto,
    /// A clocked `fakesink`: plays in real time, makes no sound. For tests.
    Fake,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    Started(i64),
    Paused,
    Ended,
    Error(String),
    Position(u32),
    /// From what [`Engine::open`] plays, with its id.
    Source(i64, SourceEvent),
}

pub(crate) struct Shared {
    /// Bumped whenever the current pipeline stops being the current one.
    pub(crate) generation: AtomicU64,
    current: Mutex<Option<gst::Element>>,
    pub(crate) run: Mutex<Option<Run>>,
    volume: Mutex<f64>,
    tx: async_channel::Sender<EngineEvent>,
}

impl Shared {
    pub(crate) fn send(&self, e: EngineEvent) {
        let _ = self.tx.try_send(e);
    }

    /// Ends generation `epoch` if it is still the current one. Returns whether
    /// it was (so a pipeline stopped by `stop()` stays quiet).
    fn finish(&self, epoch: u64, pipeline: &gst::Element) -> bool {
        if self
            .generation
            .compare_exchange(epoch, epoch + 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        *self.current.lock().unwrap() = None;
        let _ = pipeline.set_state(gst::State::Null);
        true
    }
}

pub struct Engine {
    sink: Sink,
    pub(crate) shared: Arc<Shared>,
    rx: async_channel::Receiver<EngineEvent>,
}

impl Engine {
    pub fn new(sink: Sink) -> Engine {
        gst::init().expect("GStreamer failed to start");
        let (tx, rx) = async_channel::unbounded();
        Engine {
            sink,
            shared: Arc::new(Shared {
                generation: AtomicU64::new(0),
                current: Mutex::new(None),
                run: Mutex::new(None),
                volume: Mutex::new(1.0),
                tx,
            }),
            rx,
        }
    }

    pub fn events(&self) -> async_channel::Receiver<EngineEvent> {
        self.rx.clone()
    }

    /// Stops whatever is playing; its pipeline goes quiet.
    pub(crate) fn halt(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(p) = self.shared.current.lock().unwrap().take() {
            let _ = p.set_state(gst::State::Null);
        }
        if let Some(run) = self.shared.run.lock().unwrap().take() {
            run.close();
        }
    }

    /// `sources`: the only elements that may open what plays.
    pub(crate) fn build(&self, sources: &[&str]) -> Result<gst::Element, gst::glib::BoolError> {
        keep_sources(sources);
        let p = gst::ElementFactory::make("playbin3").build()?;
        // Audio only: any video stream goes nowhere.
        let video = gst::ElementFactory::make("fakesink").build()?;
        p.set_property("video-sink", &video);
        if self.sink == Sink::Fake {
            let audio = gst::ElementFactory::make("fakesink")
                .property("sync", true)
                .build()?;
            p.set_property("audio-sink", &audio);
        }
        p.set_property("volume", *self.shared.volume.lock().unwrap());
        Ok(p)
    }

    /// Plays `t`, found at `abs`. A missing or unreadable file gives
    /// `Error(CANT_PLAY)`; the caller moves on to the next song.
    pub fn play(&self, t: &Track, abs: &Path) {
        self.halt();
        if !abs.is_file() {
            self.shared.send(EngineEvent::Error(CANT_PLAY.into()));
            return;
        }
        let Ok(uri) = gst::glib::filename_to_uri(abs, None) else {
            self.shared.send(EngineEvent::Error(CANT_PLAY.into()));
            return;
        };
        let Ok(pipeline) = self.build(&["filesrc"]) else {
            self.shared.send(EngineEvent::Error(CANT_PLAY.into()));
            return;
        };
        pipeline.set_property("uri", uri.as_str());
        let epoch = self.shared.generation.load(Ordering::SeqCst);
        *self.shared.current.lock().unwrap() = Some(pipeline.clone());
        if pipeline.set_state(gst::State::Playing).is_err() {
            self.shared.finish(epoch, &pipeline);
            self.shared.send(EngineEvent::Error(CANT_PLAY.into()));
            return;
        }
        let shared = self.shared.clone();
        let id = t.id;
        let spawned = std::thread::Builder::new()
            .name("music-bus".into())
            .spawn(move || watch(shared, epoch, pipeline, id));
        if spawned.is_err() {
            self.halt();
            self.shared.send(EngineEvent::Error(CANT_PLAY.into()));
        }
    }

    pub fn pause(&self) {
        if let Some(p) = self.shared.current.lock().unwrap().as_ref() {
            if p.set_state(gst::State::Paused).is_ok() {
                self.shared.send(EngineEvent::Paused);
            }
        }
    }

    pub fn resume(&self) {
        if let Some(p) = self.shared.current.lock().unwrap().as_ref() {
            let _ = p.set_state(gst::State::Playing);
        }
    }

    pub fn stop(&self) {
        self.halt();
    }

    pub fn seek(&self, s: u32) {
        if let Some(p) = self.shared.current.lock().unwrap().as_ref() {
            let _ = p.seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::ClockTime::from_seconds(u64::from(s)),
            );
        }
    }

    /// 0.0 to 1.0.
    pub fn volume(&self, v: f32) {
        let v = f64::from(v.clamp(0.0, 1.0));
        *self.shared.volume.lock().unwrap() = v;
        if let Some(p) = self.shared.current.lock().unwrap().as_ref() {
            p.set_property("volume", v);
        }
    }

    /// Whole seconds into the current song; 0 when nothing plays.
    pub fn position(&self) -> u32 {
        self.shared
            .current
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.query_position::<gst::ClockTime>())
            .map_or(0, |c| c.seconds() as u32)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.halt();
    }
}

/// A file that only says where the song is gives a `redirect`, and no error.
pub(crate) fn failed(view: &gst::MessageView) -> bool {
    match view {
        gst::MessageView::Error(_) => true,
        gst::MessageView::Element(e) => e.structure().is_some_and(|s| s.has_name("redirect")),
        _ => false,
    }
}

/// Reads one pipeline's bus until the song ends, fails or is replaced.
fn watch(shared: Arc<Shared>, epoch: u64, pipeline: gst::Element, id: i64) {
    let Some(bus) = pipeline.bus() else {
        if shared.finish(epoch, &pipeline) {
            shared.send(EngineEvent::Error(CANT_PLAY.into()));
        }
        return;
    };
    let me = pipeline.upcast_ref::<gst::Object>().clone();
    let mut started = false;
    let mut last = u32::MAX;
    loop {
        if shared.generation.load(Ordering::SeqCst) != epoch {
            return;
        }
        if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match msg.view() {
                gst::MessageView::StateChanged(s) => {
                    if !started && msg.src() == Some(&me) && s.current() == gst::State::Playing {
                        started = true;
                        if shared.generation.load(Ordering::SeqCst) == epoch {
                            shared.send(EngineEvent::Started(id));
                        }
                    }
                }
                gst::MessageView::Eos(_) => {
                    if shared.finish(epoch, &pipeline) {
                        shared.send(EngineEvent::Ended);
                    }
                    return;
                }
                view if failed(&view) => {
                    if shared.finish(epoch, &pipeline) {
                        shared.send(EngineEvent::Error(CANT_PLAY.into()));
                    }
                    return;
                }
                _ => {}
            }
        }
        if started {
            if let Some(c) = pipeline.query_position::<gst::ClockTime>() {
                let s = c.seconds() as u32;
                if s != last {
                    last = s;
                    shared.send(EngineEvent::Position(s));
                }
            }
        }
    }
}

struct DeckState {
    queue: Queue,
    status: Status,
    /// Songs in a row that failed; stops the walk when the whole queue is bad.
    failures: usize,
}

/// Walks a queue with an [`Engine`]: moves on at the end of a song and after a
/// song that cannot be played. The production host and the test probe both use
/// it, and MPRIS drives it through [`Transport`].
pub struct Deck {
    engine: Engine,
    root: PathBuf,
    st: Mutex<DeckState>,
    on_change: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Deck {
    pub fn start(engine: Engine, root: PathBuf) -> Arc<Deck> {
        let events = engine.events();
        let deck = Arc::new(Deck {
            engine,
            root,
            st: Mutex::new(DeckState {
                queue: Queue::new(Vec::new()),
                status: Status::Stopped,
                failures: 0,
            }),
            on_change: Mutex::new(None),
        });
        let weak: Weak<Deck> = Arc::downgrade(&deck);
        std::thread::Builder::new()
            .name("music-deck".into())
            .spawn(move || {
                while let Ok(ev) = events.recv_blocking() {
                    let Some(d) = weak.upgrade() else { return };
                    d.handle(ev);
                }
            })
            .expect("the deck thread starts");
        deck
    }

    /// Called after every change of status or track (from any thread).
    pub fn set_on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.on_change.lock().unwrap() = Some(Box::new(f));
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Replaces the queue and plays its first song.
    pub fn play_queue(&self, q: Queue) {
        {
            let mut st = self.st.lock().unwrap();
            st.queue = q;
            st.failures = 0;
            match st.queue.current().cloned() {
                Some(t) => self.begin(&mut st, &t),
                None => {
                    self.engine.stop();
                    st.status = Status::Stopped;
                }
            }
        }
        self.changed();
    }

    /// A copy of the queue as it is now (for showing it and for reshuffling).
    pub fn queue(&self) -> Queue {
        self.st.lock().unwrap().queue.clone()
    }

    /// Swaps the queue without touching what is playing: the song on stays on,
    /// and the engine moves on from the new queue's current place.
    pub fn set_queue(&self, q: Queue) {
        self.st.lock().unwrap().queue = q;
        self.changed();
    }

    pub fn play_tracks(&self, tracks: Vec<Track>) {
        self.play_queue(Queue::new(tracks));
    }

    fn begin(&self, st: &mut DeckState, t: &Track) {
        st.status = Status::Playing;
        self.engine.play(t, &self.root.join(&t.rel_path));
    }

    fn advance(&self, st: &mut DeckState) {
        match st.queue.next().cloned() {
            Some(t) => self.begin(st, &t),
            None => st.status = Status::Stopped,
        }
    }

    fn changed(&self) {
        if let Some(f) = self.on_change.lock().unwrap().as_ref() {
            f();
        }
    }

    fn handle(&self, ev: EngineEvent) {
        {
            let mut st = self.st.lock().unwrap();
            match ev {
                EngineEvent::Started(_) => {
                    st.failures = 0;
                    st.status = Status::Playing;
                }
                EngineEvent::Paused => {}
                EngineEvent::Ended => self.advance(&mut st),
                EngineEvent::Error(_) => {
                    st.failures += 1;
                    if st.failures >= st.queue.len().max(1) {
                        st.status = Status::Stopped;
                    } else {
                        self.advance(&mut st);
                    }
                }
                EngineEvent::Position(_) | EngineEvent::Source(..) => return,
            }
        }
        self.changed();
    }
}

impl Transport for Deck {
    fn play(&self) {
        {
            let mut st = self.st.lock().unwrap();
            match st.status {
                Status::Playing => return,
                Status::Paused => {
                    self.engine.resume();
                    st.status = Status::Playing;
                }
                Status::Stopped => {
                    if let Some(t) = st.queue.current().cloned() {
                        st.failures = 0;
                        self.begin(&mut st, &t);
                    }
                }
            }
        }
        self.changed();
    }

    fn pause(&self) {
        {
            let mut st = self.st.lock().unwrap();
            if st.status != Status::Playing {
                return;
            }
            self.engine.pause();
            st.status = Status::Paused;
        }
        self.changed();
    }

    fn play_pause(&self) {
        let playing = self.st.lock().unwrap().status == Status::Playing;
        if playing {
            Transport::pause(self);
        } else {
            Transport::play(self);
        }
    }

    fn next(&self) {
        {
            let mut st = self.st.lock().unwrap();
            if let Some(t) = st.queue.next().cloned() {
                st.failures = 0;
                self.begin(&mut st, &t);
            }
        }
        self.changed();
    }

    fn previous(&self) {
        {
            let mut st = self.st.lock().unwrap();
            // A few seconds in, "previous" restarts the song, as players do.
            let t = if self.engine.position() > 3 {
                st.queue.current().cloned()
            } else {
                st.queue.previous().cloned()
            };
            if let Some(t) = t {
                st.failures = 0;
                self.begin(&mut st, &t);
            }
        }
        self.changed();
    }

    fn now_playing(&self) -> NowPlaying {
        let st = self.st.lock().unwrap();
        let track = if st.status == Status::Stopped {
            None
        } else {
            st.queue.current().cloned()
        };
        NowPlaying {
            status: st.status,
            track,
            position_s: self.engine.position(),
        }
    }
}
