use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::{AppSink, AppSinkCallbacks};

use crate::{NoSound, caps};

const FIRST_SOUND: gst::ClockTime = gst::ClockTime::from_seconds(5);
/// So many seconds without any sound, not even silence: the microphone isn't there any more.
const PATIENCE_S: u32 = if cfg!(test) { 1 } else { 3 };

/// `name` is PipeWire's. `None` is the one chosen in Settings.
pub fn source(name: Option<&str>) -> Result<gst::Element, NoSound> {
    #[cfg(feature = "test-hooks")]
    if crate::is_test() {
        return tone();
    }
    let source = gst::ElementFactory::make("pulsesrc")
        // The menu bar shows this name beside its dot.
        .property("client-name", "Voice recorder")
        .property("buffer-time", 1_000_000i64)
        .property("latency-time", 100_000i64)
        .property_if_some("device", name)
        .build()?;
    Ok(source)
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn tone() -> Result<gst::Element, NoSound> {
    let source = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .property("samplesperbuffer", 4_800)
        .property("volume", 0.5)
        .build()?;
    Ok(source)
}

/// An open microphone. Dropping it lets the microphone go.
pub struct Microphone {
    pipeline: gst::Pipeline,
    open: Arc<AtomicBool>,
}

impl Microphone {
    /// Waits for the first sound. `gone` is called when it stops by itself.
    pub fn open(
        source: &gst::Element,
        mut heard: impl FnMut(&[u8]) + Send + 'static,
        gone: impl FnOnce() + Send + 'static,
    ) -> Result<Microphone, NoSound> {
        let pieces = Arc::new(AtomicU64::new(0));
        let counted = pieces.clone();
        let callbacks = AppSinkCallbacks::builder().new_sample(move |sink| {
            let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
            let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
            let bytes = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
            heard(&bytes);
            if counted.fetch_add(1, Ordering::Relaxed) == 0 {
                let first = gst::Structure::new_empty("first-sound");
                let _ = sink.post_message(gst::message::Application::new(first));
            }
            Ok(gst::FlowSuccess::Ok)
        });
        let sink = AppSink::builder()
            .caps(&caps())
            .sync(false)
            .callbacks(callbacks.build())
            .build();
        let convert = gst::ElementFactory::make("audioconvert").build()?;
        let resample = gst::ElementFactory::make("audioresample").build()?;
        let all = [source, &convert, &resample, sink.upcast_ref()];
        let pipeline = gst::Pipeline::new();
        pipeline.add_many(all)?;
        gst::Element::link_many(all)?;

        let microphone = Microphone {
            open: Arc::new(AtomicBool::new(true)),
            pipeline,
        };
        let bus = microphone.pipeline.bus().ok_or(no_sound("no bus"))?;
        microphone.pipeline.set_state(gst::State::Playing)?;
        let first = bus.timed_pop_filtered(
            FIRST_SOUND,
            &[gst::MessageType::Application, gst::MessageType::Error],
        );
        match first.as_ref().map(|m| m.view()) {
            Some(gst::MessageView::Application(_)) => {}
            Some(gst::MessageView::Error(e)) => return Err(e.error().into()),
            _ => return Err(no_sound("no sound came")),
        }

        let open = microphone.open.clone();
        thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                let (mut before, mut quiet_s) = (0, 0);
                while quiet_s < PATIENCE_S {
                    let failed = bus
                        .timed_pop_filtered(gst::ClockTime::SECOND, &[gst::MessageType::Error])
                        .is_some();
                    if !open.load(Ordering::SeqCst) {
                        return;
                    }
                    if failed {
                        break;
                    }
                    let now = pieces.load(Ordering::Relaxed);
                    quiet_s = if now == before { quiet_s + 1 } else { 0 };
                    before = now;
                }
                gone();
            })?;
        Ok(microphone)
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn no_sound(why: &str) -> NoSound {
    NoSound(why.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    fn open(source: &gst::Element) -> (Result<Microphone, NoSound>, Receiver<&'static str>) {
        let (tx, rx) = channel();
        let gone = tx.clone();
        let microphone = Microphone::open(
            source,
            move |bytes| {
                assert!(!bytes.is_empty());
                let _ = tx.send("sound");
            },
            move || {
                let _ = gone.send("gone");
            },
        );
        (microphone, rx)
    }

    /// The first word that isn't "sound".
    fn news(rx: &Receiver<&'static str>) -> Option<&'static str> {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok("sound") => {}
                Ok(word) => return Some(word),
                Err(_) => return None,
            }
        }
    }

    #[test]
    fn it_is_let_go_when_dropped() {
        gst::init().expect("GStreamer starts");
        let source = tone().expect("a tone");
        let (microphone, rx) = open(&source);
        let microphone = microphone.expect("open");
        assert_eq!(source.current_state(), gst::State::Playing);
        drop(microphone);
        assert_eq!(source.current_state(), gst::State::Null);
        // Everything that could still say something has ended, and nobody was told it is gone.
        assert_eq!(news(&rx), None);
    }

    #[test]
    fn one_that_goes_silent_or_breaks_is_noticed() {
        gst::init().expect("GStreamer starts");
        let silent = |source: &gst::Element| {
            let _ = source.set_state(gst::State::Null);
        };
        let broken = |source: &gst::Element| {
            gst::element_error!(source, gst::ResourceError::Read, ["unplugged"]);
        };
        for unplug in [silent as fn(&gst::Element), broken] {
            let source = tone().expect("a tone");
            let (microphone, rx) = open(&source);
            let _microphone = microphone.expect("open");
            unplug(&source);
            assert_eq!(news(&rx), Some("gone"));
        }
    }

    #[test]
    fn without_a_sound_system_it_says_so_at_once() {
        gst::init().expect("GStreamer starts");
        let source = source(Some("a microphone")).expect("made");
        source.set_property("server", "unix:/nowhere");
        let (microphone, rx) = open(&source);
        assert!(microphone.is_err());
        assert_eq!(news(&rx), None);
    }
}
