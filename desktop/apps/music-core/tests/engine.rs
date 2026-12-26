#![cfg(feature = "engine")]
use gst::prelude::*;
use gstreamer as gst;
use pikko_music_core::Track;
use pikko_music_core::engine::{CANT_PLAY, Engine, EngineEvent, Sink};
use std::path::Path;
use std::time::Duration;

/// A WAV of `secs` seconds of tone, made by `audiotestsrc` and `wavenc`.
fn make_wav(path: &Path, secs: u32) {
    gst::init().unwrap();
    let desc = format!(
        "audiotestsrc num-buffers={} samplesperbuffer=800 ! audio/x-raw,rate=8000,channels=1 ! wavenc ! filesink location={}",
        secs * 10,
        path.display()
    );
    let p = gst::parse::launch(&desc).unwrap();
    p.set_state(gst::State::Playing).unwrap();
    let bus = p.bus().unwrap();
    let msg = bus
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(20),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .expect("the WAV is written");
    assert!(
        matches!(msg.view(), gst::MessageView::Eos(_)),
        "wav writer failed: {msg:?}"
    );
    p.set_state(gst::State::Null).unwrap();
}

fn track(id: i64, rel: &str) -> Track {
    Track {
        id,
        rel_path: rel.into(),
        title: rel.into(),
        artist: String::new(),
        album: String::new(),
        genre: String::new(),
        year: None,
        bpm: None,
        duration_s: 0,
        added_unix: 0,
        plays: 0,
    }
}

fn next(rx: &async_channel::Receiver<EngineEvent>, within: u64) -> EngineEvent {
    loop {
        let ev = rx
            .recv_blocking_timeout(Duration::from_secs(within))
            .unwrap_or_else(|| panic!("no engine event within {within} s"));
        if !matches!(ev, EngineEvent::Position(_)) {
            return ev;
        }
    }
}

trait RecvTimeout {
    fn recv_blocking_timeout(&self, d: Duration) -> Option<EngineEvent>;
}
impl RecvTimeout for async_channel::Receiver<EngineEvent> {
    fn recv_blocking_timeout(&self, d: Duration) -> Option<EngineEvent> {
        let deadline = std::time::Instant::now() + d;
        loop {
            if let Ok(e) = self.try_recv() {
                return Some(e);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn plays_a_generated_wav_to_the_end_on_a_fake_sink() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("tone.wav");
    make_wav(&f, 1);
    let e = Engine::new(Sink::Fake);
    let rx = e.events();
    e.play(&track(7, "tone.wav"), &f);
    assert_eq!(next(&rx, 10), EngineEvent::Started(7));
    assert_eq!(next(&rx, 10), EngineEvent::Ended);
}

#[test]
fn deleted_file_gives_plain_error() {
    let dir = tempfile::tempdir().unwrap();
    let e = Engine::new(Sink::Fake);
    let rx = e.events();
    e.play(&track(1, "gone.wav"), &dir.path().join("gone.wav"));
    assert_eq!(
        next(&rx, 5),
        EngineEvent::Error("That song can't be played any more.".into())
    );
    assert_eq!(CANT_PLAY, "That song can't be played any more.");
}

#[test]
fn a_deleted_file_moves_the_queue_on() {
    use pikko_music_core::engine::Deck;
    use pikko_music_core::mpris::{Status, Transport};
    let dir = tempfile::tempdir().unwrap();
    make_wav(&dir.path().join("b.wav"), 5);
    let deck = Deck::start(Engine::new(Sink::Fake), dir.path().to_path_buf());
    deck.play_tracks(vec![track(1, "a-missing.wav"), track(2, "b.wav")]);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let np = deck.now_playing();
        if np.status == Status::Playing && np.track.as_ref().is_some_and(|t| t.id == 2) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the queue did not move past the missing song"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn seek_and_position() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("long.wav");
    make_wav(&f, 6);
    let e = Engine::new(Sink::Fake);
    let rx = e.events();
    e.play(&track(2, "long.wav"), &f);
    assert_eq!(next(&rx, 10), EngineEvent::Started(2));
    assert!(e.position() <= 1);
    e.seek(4);
    std::thread::sleep(Duration::from_millis(300));
    let p = e.position();
    assert!((4..=5).contains(&p), "position after seek(4) was {p}");
    e.pause();
    assert_eq!(next(&rx, 5), EngineEvent::Paused);
    e.stop();
}

#[test]
fn corrupt_file_errors_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("bad.mp3");
    std::fs::write(&f, b"this is not audio at all, just some text bytes").unwrap();
    let e = Engine::new(Sink::Fake);
    let rx = e.events();
    e.play(&track(3, "bad.mp3"), &f);
    match next(&rx, 10) {
        EngineEvent::Error(m) => assert_eq!(m, CANT_PLAY),
        other => panic!("expected an Error, got {other:?}"),
    }
}

/// A QuickTime file that only says where the song is.
fn elsewhere(url: &str) -> Vec<u8> {
    fn atom(kind: &[u8], inside: &[u8]) -> Vec<u8> {
        let size = (inside.len() as u32 + 8).to_be_bytes();
        [&size[..], kind, inside].concat()
    }
    let size = (url.len() as u32 + 1).to_be_bytes();
    let place = [&b"\0\0\0\0url "[..], &size, url.as_bytes(), b"\0"].concat();
    let moov = atom(b"rmra", &atom(b"rmda", &atom(b"rdrf", &place)));
    [atom(b"ftyp", b"qt  \0\0\0\0qt  "), atom(b"moov", &moov)].concat()
}

#[test]
fn a_file_that_only_holds_an_address_is_an_error_and_asks_nobody() {
    let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    site.set_nonblocking(true).unwrap();
    let url = format!("http://{}/song", site.local_addr().unwrap());
    let list = format!("#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n{url}\n#EXT-X-ENDLIST\n");
    let dir = tempfile::tempdir().unwrap();
    let e = Engine::new(Sink::Fake);
    let rx = e.events();
    for (name, bytes) in [
        ("list.mp3", list.into_bytes()),
        ("elsewhere.m4a", elsewhere(&url)),
    ] {
        let f = dir.path().join(name);
        std::fs::write(&f, bytes).unwrap();
        e.play(&track(4, name), &f);
        assert_eq!(
            next(&rx, 10),
            EngineEvent::Error(CANT_PLAY.into()),
            "{name}"
        );
        assert!(site.accept().is_err(), "{name} went online");
    }
}

/// A file with a picture and no sound: the pipeline gets to playing with
/// nothing for the speakers. Music must not count that as the song playing.
#[test]
fn a_file_with_no_sound_in_it_is_an_error() {
    gst::init().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("picture.avi");
    let desc = format!(
        "videotestsrc num-buffers=50 ! video/x-raw,width=64,height=48,framerate=10/1 ! jpegenc ! avimux ! filesink location={}",
        f.display()
    );
    let p = gst::parse::launch(&desc).unwrap();
    p.set_state(gst::State::Playing).unwrap();
    let msg = p
        .bus()
        .unwrap()
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(20),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .expect("the AVI is written");
    assert!(matches!(msg.view(), gst::MessageView::Eos(_)), "{msg:?}");
    p.set_state(gst::State::Null).unwrap();

    let e = Engine::new(Sink::Fake);
    let rx = e.events();
    e.play(&track(5, "picture.avi"), &f);
    assert_eq!(next(&rx, 10), EngineEvent::Error(CANT_PLAY.into()));
}
