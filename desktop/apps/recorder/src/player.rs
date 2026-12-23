use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use gstreamer as gst;
use pikko_music_core::engine::{Engine, EngineEvent, Sink};
use pikko_music_core::library::Track;

use crate::{NoSound, lock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Played {
    /// Seconds from the start.
    At(u32),
    Ended,
    CantPlay,
}

/// Plays one recording at a time, with Music's engine.
pub struct Player {
    engine: Arc<Engine>,
    turn: Arc<Mutex<Turn>>,
}

#[derive(Clone, Copy, Default)]
struct Turn {
    id: i64,
    from: u32,
}

impl Player {
    pub fn new(tell: impl Fn(Played) + Send + 'static) -> Result<Player, NoSound> {
        #[cfg(feature = "test-hooks")]
        if crate::is_test() {
            return Player::with(Sink::Fake, tell);
        }
        Player::with(Sink::Auto, tell)
    }

    fn with(sink: Sink, tell: impl Fn(Played) + Send + 'static) -> Result<Player, NoSound> {
        // The engine doesn't take no for an answer.
        gst::init()?;
        let engine = Arc::new(Engine::new(sink));
        let turn = Arc::<Mutex<Turn>>::default();
        let (events, weak, now) = (engine.events(), Arc::downgrade(&engine), turn.clone());
        thread::Builder::new()
            .name("recorder-player".into())
            .spawn(move || {
                let mut started = 0;
                while let Ok(event) = events.recv_blocking() {
                    let turn = *lock(&now);
                    match event {
                        EngineEvent::Started(id) => {
                            started = id;
                            if id == turn.id
                                && turn.from > 0
                                && let Some(engine) = weak.upgrade()
                            {
                                engine.seek(turn.from);
                                engine.volume(1.0);
                            }
                        }
                        EngineEvent::Error(_) => tell(Played::CantPlay),
                        // Left over from the one before.
                        _ if started != turn.id => {}
                        EngineEvent::Position(at) if at >= turn.from => tell(Played::At(at)),
                        EngineEvent::Ended => tell(Played::Ended),
                        EngineEvent::Position(_) | EngineEvent::Paused => {}
                    }
                }
            })?;
        Ok(Player { engine, turn })
    }

    pub fn play(&self, file: &Path, from: u32) {
        let id = {
            let mut turn = lock(&self.turn);
            *turn = Turn {
                id: turn.id + 1,
                from,
            };
            turn.id
        };
        // The engine begins at the start: that is heard only when it was asked for.
        self.engine.volume(if from > 0 { 0.0 } else { 1.0 });
        let track = Track {
            id,
            rel_path: String::new(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            genre: String::new(),
            year: None,
            bpm: None,
            duration_s: 0,
            added_unix: 0,
            plays: 0,
        };
        self.engine.play(&track, file);
    }

    pub fn stop(&self) {
        lock(&self.turn).id += 1;
        self.engine.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tape, microphone};
    use gst::prelude::*;
    use std::fs::File;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    fn player() -> (Player, Receiver<Played>) {
        let (tx, rx) = channel();
        let player = Player::with(Sink::Fake, move |played| {
            let _ = tx.send(played);
        });
        (player.expect("it starts"), rx)
    }

    fn next(rx: &Receiver<Played>) -> Played {
        rx.recv_timeout(Duration::from_secs(10))
            .expect("it says more")
    }

    /// Three seconds of silence.
    fn recording(path: &Path) {
        gst::init().expect("GStreamer starts");
        let made = gst::parse::launch(
            "audiotestsrc wave=silence samplesperbuffer=4800 num-buffers=30 ! \
             audio/x-raw,rate=48000,channels=1 ! opusenc ! oggmux ! filesink name=file",
        )
        .expect("a pipeline");
        let bin = made.downcast_ref::<gst::Bin>().expect("a bin");
        bin.by_name("file")
            .expect("there")
            .set_property("location", path.to_str().expect("text"));
        made.set_state(gst::State::Playing).expect("it runs");
        let done = made.bus().expect("a bus").timed_pop_filtered(
            gst::ClockTime::from_seconds(10),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
        assert_eq!(done.expect("done").type_(), gst::MessageType::Eos);
        made.set_state(gst::State::Null).expect("it stops");
    }

    #[test]
    fn it_plays_from_where_it_is_asked_to_the_end() {
        let tmp = tempfile::tempdir().expect("a folder");
        let file = tmp.path().join("a.ogg");
        recording(&file);
        let (player, rx) = player();
        player.play(&file, 0);
        assert_eq!(next(&rx), Played::At(0));
        player.play(&file, 2);
        // Whatever is left of the first one isn't taken for the second.
        assert_eq!(next(&rx), Played::At(2));
        let mut last = Played::At(2);
        while let Played::At(at) = last {
            assert!(at >= 2, "{at}");
            last = next(&rx);
        }
        assert_eq!(last, Played::Ended);
        // It can be played again after that.
        player.play(&file, 1);
        assert_eq!(next(&rx), Played::At(1));
        player.stop();
    }

    #[test]
    fn what_cant_be_played_is_said() {
        let tmp = tempfile::tempdir().expect("a folder");
        let (player, rx) = player();
        player.play(&tmp.path().join("gone.ogg"), 0);
        assert_eq!(next(&rx), Played::CantPlay);
        let words = tmp.path().join("words.ogg");
        std::fs::write(&words, "only words").expect("written");
        player.play(&words, 3);
        assert_eq!(next(&rx), Played::CantPlay);
    }

    #[test]
    fn a_new_recording_plays() {
        gst::init().expect("GStreamer starts");
        let tmp = tempfile::tempdir().expect("a folder");
        let path = tmp.path().join("new.ogg");
        let (tx, heard) = channel();
        let tell = Arc::new(move |h| {
            let _ = tx.send(h);
        });
        let file = File::create_new(&path).expect("made");
        let tone = microphone::tone().expect("a tone");
        let tape = Tape::begin(file, &tone, tell).expect("it records");
        for _ in 0..5 {
            heard.recv_timeout(Duration::from_secs(10)).expect("sound");
        }
        tape.finish().expect("written");
        let (player, rx) = player();
        player.play(&path, 0);
        assert_eq!(next(&rx), Played::At(0));
        assert_eq!(next(&rx), Played::Ended);
    }
}
