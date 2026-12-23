//! Voice recorder's sound: the microphone, the file that is written as it records, and playback.

mod microphone;
mod player;
mod tape;

use gstreamer as gst;

pub use player::{Played, Player};
pub use tape::{Heard, NotWritten, Tape, Tell};

/// The microphone or the sound system doesn't work. The words are for the log.
#[derive(Debug)]
pub struct NoSound(pub String);

impl<E: std::error::Error> From<E> for NoSound {
    fn from(e: E) -> NoSound {
        NoSound(e.to_string())
    }
}

const RATE: u64 = 48_000;

fn caps() -> gst::Caps {
    gst::Caps::builder("audio/x-raw")
        .field("format", "S16LE")
        .field("layout", "interleaved")
        .field("rate", RATE as i32)
        .field("channels", 1i32)
        .build()
}

fn lock<T>(what: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(feature = "test-hooks")]
fn is_test() -> bool {
    std::env::var_os("PIKKO_TEST_RECORDER_TONE").is_some()
}
