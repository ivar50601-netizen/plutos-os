use std::fs::File;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::{AppSink, AppSinkCallbacks, AppSrc};

use crate::microphone::{Microphone, source};
use crate::{NoSound, RATE, caps, lock};

const METER_SAMPLES: usize = RATE as usize / 10;
/// A computer that loses power loses no more than this, and the page that wasn't full yet.
const SYNC_EVERY: Duration = Duration::from_secs(1);
const LAST_PAGES: gst::ClockTime = gst::ClockTime::from_seconds(5);

/// What a tape says while it records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// About ten times a second: how long it is, and how loud from 0 to 100.
    Sound {
        ms: u64,
        level: u8,
    },
    MicrophoneGone,
    /// Nothing more is written. [`Tape::finish`] says why.
    CantWrite,
}

pub type Tell = Arc<dyn Fn(Heard) + Send + Sync>;

/// The end isn't in the file. All that is there still plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotWritten {
    pub disk_full: bool,
}

/// A recording that goes on. Each page of sound that is full is in the file at once, and plays.
pub struct Tape {
    pipeline: gst::Pipeline,
    input: AppSrc,
    out: Arc<Mutex<Out>>,
    samples: Arc<AtomicU64>,
    microphone: Option<Microphone>,
    tell: Tell,
}

impl Tape {
    /// Opens the microphone with PipeWire's name for it, or the one chosen in Settings.
    pub fn start(file: File, microphone: Option<&str>, tell: Tell) -> Result<Tape, NoSound> {
        gst::init()?;
        Tape::begin(file, &source(microphone)?, tell)
    }

    pub(crate) fn begin(file: File, source: &gst::Element, tell: Tell) -> Result<Tape, NoSound> {
        let out = Arc::new(Mutex::new(Out {
            file,
            synced: Instant::now(),
            failed: None,
        }));
        let written = out.clone();
        let callbacks = AppSinkCallbacks::builder().new_sample(move |sink| {
            let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
            let page = sample.buffer().ok_or(gst::FlowError::Error)?;
            let page = page.map_readable().map_err(|_| gst::FlowError::Error)?;
            lock(&written)
                .write(&page)
                .map_err(|_| gst::FlowError::Error)?;
            Ok(gst::FlowSuccess::Ok)
        });
        let sink = AppSink::builder()
            .sync(false)
            .callbacks(callbacks.build())
            .build();
        let input = AppSrc::builder()
            .caps(&caps())
            .format(gst::Format::Time)
            .max_bytes(0)
            .build();
        let encoder = gst::ElementFactory::make("opusenc").build()?;
        let pages = gst::ElementFactory::make("oggmux").build()?;
        let all: [&gst::Element; 4] = [input.upcast_ref(), &encoder, &pages, sink.upcast_ref()];
        let pipeline = gst::Pipeline::new();
        pipeline.add_many(all)?;
        gst::Element::link_many(all)?;
        let mut tape = Tape {
            pipeline,
            input,
            out,
            samples: Arc::default(),
            microphone: None,
            tell,
        };
        if let Some(bus) = tape.pipeline.bus() {
            let tell = tape.tell.clone();
            bus.set_sync_handler(move |_, message| {
                if message.type_() == gst::MessageType::Error {
                    tell(Heard::CantWrite);
                }
                gst::BusSyncReply::Pass
            });
        }
        tape.pipeline.set_state(gst::State::Playing)?;
        if let Err(e) = tape.listen(source) {
            // There is nothing to write, so nothing to wait for.
            let _ = tape.pipeline.set_state(gst::State::Null);
            return Err(e);
        }
        Ok(tape)
    }

    /// Goes on where it was paused, with this microphone.
    pub fn resume(&mut self, microphone: Option<&str>) -> Result<(), NoSound> {
        self.listen(&source(microphone)?)
    }

    fn listen(&mut self, source: &gst::Element) -> Result<(), NoSound> {
        let (input, samples) = (self.input.clone(), self.samples.clone());
        let (tell, gone) = (self.tell.clone(), self.tell.clone());
        let mut meter = Meter::default();
        let heard = move |bytes: &[u8]| {
            let begins = samples.load(Ordering::SeqCst);
            let ends = begins + bytes.len() as u64 / 2;
            samples.store(ends, Ordering::SeqCst);
            let mut piece = gst::Buffer::from_slice(bytes.to_vec());
            if let Some(piece) = piece.get_mut() {
                piece.set_pts(time_of(begins));
                piece.set_duration(time_of(ends) - time_of(begins));
            }
            // This fails after `CantWrite`, which was told already.
            let _ = input.push_buffer(piece);
            if let Some(level) = meter.hear(bytes) {
                tell(Heard::Sound {
                    ms: ends * 1000 / RATE,
                    level,
                });
            }
        };
        let microphone = Microphone::open(source, heard, move || gone(Heard::MicrophoneGone))?;
        self.microphone = Some(microphone);
        Ok(())
    }

    /// Lets the microphone go.
    pub fn pause(&mut self) {
        self.microphone = None;
    }

    pub fn ms(&self) -> u64 {
        self.samples.load(Ordering::SeqCst) * 1000 / RATE
    }

    /// Lets the microphone go and writes what is left. Dropping it does the same.
    pub fn finish(mut self) -> Result<(), NotWritten> {
        self.end();
        match lock(&self.out).failed {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    fn end(&mut self) {
        self.pause();
        let _ = self.input.end_of_stream();
        let done = self.pipeline.bus().and_then(|bus| {
            bus.timed_pop_filtered(
                LAST_PAGES,
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
        });
        let _ = self.pipeline.set_state(gst::State::Null);
        let mut out = lock(&self.out);
        if done.is_none_or(|m| m.type_() != gst::MessageType::Eos) && out.failed.is_none() {
            out.failed = Some(NotWritten { disk_full: false });
        }
        if let Err(e) = out.file.sync_all() {
            out.failed.get_or_insert(NotWritten::from(&e));
        }
    }
}

impl Drop for Tape {
    fn drop(&mut self) {
        if self.pipeline.current_state() != gst::State::Null {
            self.end();
        }
    }
}

struct Out {
    file: File,
    synced: Instant,
    failed: Option<NotWritten>,
}

impl Out {
    fn write(&mut self, page: &[u8]) -> Result<(), NotWritten> {
        if let Some(why) = self.failed {
            return Err(why);
        }
        let written = self.file.write_all(page).and_then(|()| {
            if self.synced.elapsed() < SYNC_EVERY {
                return Ok(());
            }
            self.synced = Instant::now();
            self.file.sync_data()
        });
        written.map_err(|e| *self.failed.insert(NotWritten::from(&e)))
    }
}

impl From<&io::Error> for NotWritten {
    fn from(e: &io::Error) -> NotWritten {
        NotWritten {
            disk_full: matches!(
                e.kind(),
                io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
            ),
        }
    }
}

fn time_of(samples: u64) -> gst::ClockTime {
    gst::ClockTime::from_nseconds(samples * 1_000_000 / 48)
}

#[derive(Default)]
struct Meter {
    peak: u16,
    samples: usize,
}

impl Meter {
    /// How loud it was, once there is enough to tell.
    fn hear(&mut self, bytes: &[u8]) -> Option<u8> {
        for sample in bytes.chunks_exact(2) {
            let sample = i16::from_le_bytes([sample[0], sample[1]]);
            self.peak = self.peak.max(sample.unsigned_abs());
        }
        self.samples += bytes.len() / 2;
        if self.samples < METER_SAMPLES {
            return None;
        }
        let level = loudness(self.peak);
        *self = Meter::default();
        Some(level)
    }
}

/// From 0 to 100 in even steps for the ear: 60 dB below the loudest there can be is 0.
fn loudness(peak: u16) -> u8 {
    let db = 20.0 * (f32::from(peak) / 32_768.0).log10();
    ((db + 60.0) / 0.6).round().clamp(0.0, 100.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microphone::tone;
    use pikko_apps_core::recorder::sound;
    use std::sync::mpsc::{Receiver, channel};

    fn begin(file: File) -> (Tape, Receiver<Heard>) {
        gst::init().expect("GStreamer starts");
        let (tx, rx) = channel();
        let tell = Arc::new(move |heard| {
            let _ = tx.send(heard);
        });
        let tape = Tape::begin(file, &tone().expect("a tone"), tell).expect("it records");
        (tape, rx)
    }

    fn new_file() -> (tempfile::TempDir, std::path::PathBuf, File) {
        let tmp = tempfile::tempdir().expect("a folder");
        let path = tmp.path().join("a.ogg");
        let file = File::create_new(&path).expect("made");
        (tmp, path, file)
    }

    fn until(rx: &Receiver<Heard>, mut done: impl FnMut(Heard) -> bool) {
        while !done(
            rx.recv_timeout(Duration::from_secs(10))
                .expect("it says more"),
        ) {}
    }

    fn length(path: &std::path::Path) -> u64 {
        let mut file = File::open(path).expect("there");
        sound(&mut file).expect("read").expect("Ogg Opus").ms
    }

    #[test]
    fn what_was_heard_is_in_the_file_and_a_pause_leaves_no_gap() {
        let (_tmp, path, file) = new_file();
        let (mut tape, rx) = begin(file);
        until(&rx, |heard| match heard {
            Heard::Sound { ms, level } => {
                // A tone at half of what there can be: 6 dB below it.
                assert!((85..=95).contains(&level), "{level}");
                ms >= 700
            }
            _ => panic!("{heard:?}"),
        });
        tape.pause();
        let paused = tape.ms();
        // It takes a while until there is sound again, which isn't in the file.
        tape.listen(&tone().expect("a tone")).expect("it goes on");
        until(
            &rx,
            |heard| matches!(heard, Heard::Sound { ms, .. } if ms >= paused + 700),
        );
        tape.pause();
        let ms = tape.ms();
        tape.finish().expect("written");
        let written = length(&path);
        assert!(written.abs_diff(ms) <= 25, "{written} of {ms} ms");
    }

    #[test]
    fn a_crash_loses_less_than_a_second() {
        let (_tmp, path, file) = new_file();
        let (tape, rx) = begin(file);
        let mut heard_ms = 0;
        until(&rx, |heard| {
            if let Heard::Sound { ms, .. } = heard {
                heard_ms = ms;
            }
            heard_ms >= 2_500
        });
        // What is there now is what a crash would leave.
        let left = path.with_file_name("left.ogg");
        std::fs::copy(&path, &left).expect("copied");
        let written = length(&left);
        assert!(written + 1_000 > heard_ms, "{written} of {heard_ms} ms");
        drop(tape);
        assert!(length(&path) >= heard_ms, "dropping it saves the rest");
    }

    #[test]
    fn a_disk_that_is_full_ends_it_and_what_was_written_plays() {
        let full = File::options()
            .write(true)
            .open("/dev/full")
            .expect("there");
        let (tape, rx) = begin(full);
        until(&rx, |heard| heard == Heard::CantWrite);
        assert_eq!(tape.finish(), Err(NotWritten { disk_full: true }));

        // One that fills up while it records.
        let (_tmp, path, file) = new_file();
        let (tape, rx) = begin(file);
        until(
            &rx,
            |heard| matches!(heard, Heard::Sound { ms, .. } if ms >= 1_500),
        );
        lock(&tape.out).file = File::options()
            .write(true)
            .open("/dev/full")
            .expect("there");
        until(&rx, |heard| heard == Heard::CantWrite);
        assert_eq!(tape.finish(), Err(NotWritten { disk_full: true }));
        assert!(length(&path) >= 500);
    }

    #[test]
    fn the_meter_goes_from_silence_to_the_loudest() {
        assert_eq!(
            [0, 33, 327, 3277, 32_768].map(loudness),
            [0, 0, 33, 67, 100]
        );
        let mut meter = Meter::default();
        let quiet = vec![0; METER_SAMPLES * 2 - 2];
        assert_eq!(meter.hear(&quiet), None);
        assert_eq!(meter.hear(&i16::MIN.to_le_bytes()), Some(100));
        assert_eq!(meter.hear(&quiet), None, "it begins anew");
        assert_eq!(meter.hear(&[0, 0]), Some(0));
    }
}
