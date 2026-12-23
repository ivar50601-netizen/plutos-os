//! One long recording, from a file or a server: from a place in it, faster or slower.

use crate::engine::{Engine, EngineEvent, Shared, failed};
use gst::prelude::*;
use gstreamer as gst;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: i64,
    pub uri: String,
    pub start_s: u32,
    /// In percent: 100 is as it was recorded.
    pub speed: u32,
    /// What a server is told is asking.
    pub agent: String,
}

/// Where an address leads, as the player itself follows no redirects. It may take a while.
pub type Find = fn(&str) -> Result<String, Fault>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceEvent {
    /// How long it is, in seconds.
    Length(u32),
    Playing,
    /// Nothing is heard until more of it arrives.
    Waiting,
    Ended,
    Failed {
        why: Fault,
        /// Where it was, if it had begun.
        at: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The server, or the file, isn't there or stopped answering.
    Unreachable,
    /// It isn't sound, or this computer can't play this kind.
    Format,
    /// The server only gives it from the beginning, at its own speed.
    NoSeeking,
    /// It is somewhere that isn't opened.
    Refused,
    Other,
}

enum Note {
    Message(gst::Message),
    Refused,
}

pub(crate) struct Run {
    epoch: u64,
    id: i64,
    pipeline: gst::Element,
    web: bool,
    to: gst::ClockTime,
    speed: u32,
    length: u32,
    wanted: bool,
    /// The pipeline knows what to open.
    found: bool,
    /// Enough is there to move in it.
    loaded: bool,
    /// It is where it was asked to go.
    ready: bool,
    filling: bool,
}

impl Run {
    pub(crate) fn close(self) {
        if let Some(bus) = self.pipeline.bus() {
            bus.unset_sync_handler();
        }
        let _ = self.pipeline.set_state(gst::State::Null);
    }

    fn go(&mut self) -> bool {
        // An exact place would read a server's whole file up to there.
        let exact = if self.web {
            gst::SeekFlags::empty()
        } else {
            gst::SeekFlags::ACCURATE
        };
        let went = self.pipeline.seek(
            f64::from(self.speed) / 100.0,
            gst::SeekFlags::FLUSH | exact,
            gst::SeekType::Set,
            self.to,
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
        self.ready &= went.is_err();
        went.is_ok()
    }

    fn settle(&self) {
        if !self.found {
            return;
        }
        let on = self.wanted && self.ready && !self.filling;
        let _ = self.pipeline.set_state(if on {
            gst::State::Playing
        } else {
            gst::State::Paused
        });
    }

    fn place(&self) -> Option<gst::ClockTime> {
        self.ready
            .then(|| self.pipeline.query_position::<gst::ClockTime>())?
    }

    fn failed(&self, why: Fault) -> SourceEvent {
        let at = self.place().map(|c| c.seconds() as u32);
        SourceEvent::Failed { why, at }
    }
}

impl Engine {
    /// Plays `s` as soon as enough of it is there. What happens comes as
    /// [`EngineEvent::Source`] with its id.
    pub fn open(&self, s: &Source, find: Find) {
        self.halt();
        let epoch = self.shared.generation.load(Ordering::SeqCst);
        let failed = || {
            let (why, at) = (Fault::Other, None);
            let e = SourceEvent::Failed { why, at };
            self.shared.send(EngineEvent::Source(s.id, e));
        };
        let Some((pipeline, bus)) = self
            .source_pipeline(s)
            .and_then(|p| p.bus().map(|bus| (p, bus)))
        else {
            return failed();
        };
        let (tx, notes) = mpsc::channel();
        let heard = tx.clone();
        bus.set_sync_handler(move |_, m| {
            if heeded(m) {
                let _ = heard.send(Note::Message(m.clone()));
            }
            gst::BusSyncReply::Drop
        });
        *self.shared.run.lock().unwrap() = Some(Run {
            epoch,
            id: s.id,
            pipeline,
            web: !s.uri.starts_with("file:"),
            to: gst::ClockTime::from_seconds(u64::from(s.start_s)),
            speed: s.speed,
            length: 0,
            wanted: true,
            found: false,
            loaded: false,
            ready: false,
            filling: false,
        });
        let (shared, uri) = (self.shared.clone(), s.uri.clone());
        let spawned = std::thread::Builder::new()
            .name("source-bus".into())
            .spawn(move || {
                if !shared.begin(epoch, find(&uri), tx) {
                    return;
                }
                while let Ok(note) = notes.recv() {
                    if !shared.heard(epoch, note) {
                        return;
                    }
                }
            });
        if spawned.is_err() {
            self.halt();
            failed();
        }
    }

    fn source_pipeline(&self, s: &Source) -> Option<gst::Element> {
        let p = self.build(&["filesrc", "souphttpsrc"]).ok()?;
        p.set_property_from_str("flags", "soft-volume+audio+buffering");
        let tempo = gst::ElementFactory::make("scaletempo").build().ok()?;
        p.set_property("audio-filter", &tempo);
        let agent = s.agent.clone();
        let opened = AtomicBool::new(false);
        p.connect("source-setup", false, move |args| {
            let source = args.get(1)?.get::<gst::Element>().ok()?;
            // Only what was found is opened, not an address that is in it.
            if opened.swap(true, Ordering::SeqCst) {
                source.set_property("location", "");
            }
            if source.has_property("user-agent") {
                source.set_property("user-agent", &agent);
            }
            if source.has_property("automatic-redirect") {
                source.set_property("automatic-redirect", false);
            }
            if source.has_property("iradio-mode") {
                source.set_property("iradio-mode", false);
            }
            None
        });
        Some(p)
    }

    fn with_run<T>(&self, f: impl FnOnce(&mut Run) -> T) -> Option<T> {
        self.shared.run.lock().unwrap().as_mut().map(f)
    }

    /// Plays the source, or holds it where it is.
    pub fn listen(&self, on: bool) {
        self.with_run(|r| {
            r.wanted = on;
            if on && (r.filling || !r.ready) {
                let e = SourceEvent::Waiting;
                self.shared.send(EngineEvent::Source(r.id, e));
            }
            r.settle();
        });
    }

    /// Goes to this second. `false` when the server only gives it from the beginning.
    pub fn jump(&self, s: u32) -> bool {
        self.with_run(|r| {
            r.to = gst::ClockTime::from_seconds(u64::from(s));
            !r.loaded || r.go()
        })
        .unwrap_or(true)
    }

    /// Goes on at this speed, in percent. `false` as for [`Engine::jump`].
    pub fn speed(&self, percent: u32) -> bool {
        self.with_run(|r| {
            let before = std::mem::replace(&mut r.speed, percent);
            r.to = r.place().unwrap_or(r.to);
            let went = !r.loaded || r.go();
            if !went {
                r.speed = before;
            }
            went
        })
        .unwrap_or(true)
    }

    /// Whole seconds into the source; `None` while it isn't at its place yet.
    pub fn place(&self) -> Option<u32> {
        self.with_run(|r| r.place())
            .flatten()
            .map(|c| c.seconds() as u32)
    }
}

/// Only what [`Shared::heard`] acts on wakes its thread.
fn heeded(m: &gst::Message) -> bool {
    match m.view() {
        gst::MessageView::Eos(_)
        | gst::MessageView::AsyncDone(_)
        | gst::MessageView::Buffering(_)
        | gst::MessageView::DurationChanged(_) => true,
        gst::MessageView::StateChanged(s) => {
            s.current() == gst::State::Playing && m.src().is_some_and(|o| o.parent().is_none())
        }
        view => failed(&view),
    }
}

impl Shared {
    /// Opens what was found. Returns whether more can follow.
    fn begin(&self, epoch: u64, found: Result<String, Fault>, tx: mpsc::Sender<Note>) -> bool {
        let mut slot = self.run.lock().unwrap();
        let Some(run) = slot.as_mut().filter(|r| r.epoch == epoch) else {
            return false;
        };
        let why = match found {
            Ok(uri) => {
                run.pipeline.set_property("uri", uri);
                run.found = true;
                if run.pipeline.set_state(gst::State::Paused).is_err() {
                    // Heard after the pipeline's own error, if it gave one.
                    let _ = tx.send(Note::Refused);
                }
                return true;
            }
            Err(why) => run.failed(why),
        };
        let id = run.id;
        if let Some(run) = slot.take() {
            run.close();
        }
        self.send(EngineEvent::Source(id, why));
        false
    }

    /// Takes in what the pipeline said. Returns whether more can follow.
    fn heard(&self, epoch: u64, note: Note) -> bool {
        let mut slot = self.run.lock().unwrap();
        let Some(run) = slot.as_mut().filter(|r| r.epoch == epoch) else {
            return false;
        };
        let id = run.id;
        let tell = |e| self.send(EngineEvent::Source(id, e));
        let length = |run: &mut Run| {
            let found = run.pipeline.query_duration::<gst::ClockTime>();
            let s = found.map_or(0, |d| d.seconds() as u32);
            // A guess from what has arrived so far moves a little all the time.
            if s.abs_diff(run.length) > 2 {
                run.length = s;
                tell(SourceEvent::Length(s));
            }
        };
        let last = match note {
            // Only the source is opened by then.
            Note::Refused => run.failed(Fault::Unreachable),
            Note::Message(m) => match m.view() {
                gst::MessageView::AsyncDone(_) => {
                    let first = !std::mem::replace(&mut run.loaded, true);
                    if first {
                        length(run);
                    }
                    if !first || (run.to == gst::ClockTime::ZERO && run.speed == 100) {
                        run.ready = true;
                        run.settle();
                        return true;
                    }
                    if run.go() {
                        return true;
                    }
                    run.failed(Fault::NoSeeking)
                }
                gst::MessageView::Buffering(b) => {
                    let filling = b.percent() < 100;
                    if filling != std::mem::replace(&mut run.filling, filling) {
                        run.settle();
                        if filling && run.wanted {
                            tell(SourceEvent::Waiting);
                        }
                    }
                    return true;
                }
                gst::MessageView::StateChanged(_) => {
                    tell(SourceEvent::Playing);
                    return true;
                }
                gst::MessageView::DurationChanged(_) => {
                    length(run);
                    return true;
                }
                gst::MessageView::Eos(_)
                    if run.place().is_none_or(|p| p == gst::ClockTime::ZERO) =>
                {
                    run.failed(if run.web {
                        Fault::Unreachable
                    } else {
                        Fault::Format
                    })
                }
                gst::MessageView::Eos(_) => SourceEvent::Ended,
                gst::MessageView::Error(e) => match fault_of(&e.error()) {
                    // A server that nobody answers at gives no better reason.
                    Fault::Other if run.web && !run.loaded => run.failed(Fault::Unreachable),
                    why => run.failed(why),
                },
                // It only says where the sound is.
                gst::MessageView::Element(_) => run.failed(Fault::Format),
                _ => return true,
            },
        };
        let run = slot.take();
        drop(slot);
        tell(last);
        // It may never end, when the file led elsewhere.
        if let Some(run) = run {
            run.close();
        }
        false
    }
}

/// Whether something here can play sound of this kind, written as GStreamer's caps.
pub fn decodes(kind: &str) -> bool {
    let Some(caps) = gst::init()
        .ok()
        .and_then(|()| kind.parse::<gst::Caps>().ok())
    else {
        return false;
    };
    let decoders = gst::ElementFactoryType::DECODER;
    let all = gst::ElementFactory::factories_with_type(decoders, gst::Rank::MARGINAL);
    all.iter().any(|f| f.can_sink_any_caps(&caps))
}

fn fault_of(e: &gst::glib::Error) -> Fault {
    use gst::ResourceError as R;
    if e.matches(R::Seek) {
        return Fault::NoSeeking;
    }
    if let Some(R::NotFound | R::OpenRead | R::Read | R::Failed | R::NotAuthorized) = e.kind::<R>()
    {
        return Fault::Unreachable;
    }
    let format = e
        .kind::<gst::StreamError>()
        .is_some_and(|s| s != gst::StreamError::Failed);
    if format || e.matches(gst::CoreError::MissingPlugin) {
        return Fault::Format;
    }
    Fault::Other
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Sink;

    #[test]
    fn an_end_before_anything_was_heard_is_a_failure() {
        for (uri, why) in [
            ("https://a.example/rye.mp3", Fault::Unreachable),
            ("file:///music/rye.mp3", Fault::Format),
        ] {
            let e = Engine::new(Sink::Fake);
            let s = Source {
                id: 7,
                uri: uri.into(),
                start_s: 0,
                speed: 100,
                agent: "test".into(),
            };
            // It is still looked for.
            e.open(&s, |_| {
                loop {
                    std::thread::park();
                }
            });
            let epoch = e.shared.generation.load(Ordering::SeqCst);
            let end = Note::Message(gst::message::Eos::new());
            assert!(!e.shared.heard(epoch, end));
            let failed = SourceEvent::Failed { why, at: None };
            assert_eq!(e.events().try_recv(), Ok(EngineEvent::Source(7, failed)));
        }
    }
}
