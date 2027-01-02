//! What only the app host has: GStreamer for the microphone and for playing
//! back, the portal's permission store for the person's yes, and GIO for
//! the Trash.
//!
//! Recording: the microphone ! audioconvert ! audioresample ! level !
//! opusenc ! oggmux ! filesink, writing a page at least every half second
//! straight to the file, so a crash loses at most that. The sound stream is
//! named "Voice recorder", which is what the menu bar's microphone dot says.
//!
//! Playing: filesrc ! oggdemux ! opusdec ! … ! the speakers. Only an Ogg
//! Opus file plays; nothing in a file can make it fetch anything.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gio::glib;
use gio::prelude::*;
use gst::prelude::*;
use gstreamer as gst;

use crate::{APP_ID, Desktop, Heard, Played, Recorder, RecorderMicrophone};

const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
const STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const TABLE: &str = "devices";
const RESOURCE: &str = "microphone";
/// The sound stream's name, which the menu bar shows.
const STREAM_NAME: &str = "Voice recorder";

const CANT_ASK: &str = "Voice recorder can't reach the list of permissions.";
const CANT_RECORD: &str = "Voice recorder couldn't start the microphone.";
const NO_MIC: &str = "That microphone isn't connected any more.";
const MIC_LOST: &str = "The microphone stopped. What was recorded so far is kept.";
const CANT_FINISH: &str = "The end of the recording may be missing.";
const CANT_PLAY: &str = "That recording can't be played.";
const CANT_TRASH: &str = "Voice recorder couldn't move that to the Trash.";
/// The longest microphone name shown, in characters.
const MAX_MIC_NAME: usize = 80;
/// How long the list of microphones is kept.
const MICS_FOR: Duration = Duration::from_secs(3);

struct Running {
    pipeline: gst::Pipeline,
    _watch: gst::bus::BusWatchGuard,
}

struct Playback {
    pipeline: gst::Pipeline,
    _watch: gst::bus::BusWatchGuard,
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

pub(crate) struct Host {
    /// Test rig only: a test tone, and a silent sink.
    test_source: bool,
    /// Test rig only: a file in place of the permission store.
    consent_file: Option<PathBuf>,
    rec: RefCell<Option<Running>>,
    play: RefCell<Option<Playback>>,
    mics: RefCell<Option<(Instant, Vec<RecorderMicrophone>)>>,
}

pub(crate) fn recorder() -> Recorder<Host> {
    let test = |key: &str| {
        if cfg!(feature = "test-hooks") {
            std::env::var_os(key)
        } else {
            None
        }
    };
    let dir = test("PIKKO_TEST_RECORDER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::home_dir().join("Recordings"));
    let host = Host {
        test_source: test("PIKKO_TEST_RECORDER_SOURCE").is_some(),
        consent_file: test("PIKKO_TEST_RECORDER_CONSENT").map(PathBuf::from),
        rec: RefCell::default(),
        play: RefCell::default(),
        mics: RefCell::default(),
    };
    Recorder::new(dir, host)
}

/// The microphones GStreamer sees, without the "monitors" of speakers.
fn devices() -> Vec<gst::Device> {
    if gst::init().is_err() {
        return Vec::new();
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Source"), None);
    if monitor.start().is_err() {
        return Vec::new();
    }
    let out = monitor
        .devices()
        .into_iter()
        .filter(|d| text_prop(d, "device.class").as_deref() != Some("monitor"))
        .collect();
    monitor.stop();
    out
}

fn text_prop(d: &gst::Device, key: &str) -> Option<String> {
    d.properties()?.get::<String>(key).ok()
}

/// What stands for a microphone: its sound server's name for it.
fn token(d: &gst::Device) -> String {
    ["node.name", "device.name", "udev.id"]
        .iter()
        .find_map(|k| text_prop(d, k))
        .unwrap_or_else(|| d.display_name().to_string())
}

fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_MIC_NAME)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `level`'s loudness in decibels, as 0 (-60 dB or less) to 100 (0 dB).
fn level_of(s: &gst::StructureRef) -> Option<u8> {
    let rms = s.get::<glib::ValueArray>("rms").ok()?;
    let db = rms
        .iter()
        .filter_map(|v| v.get::<f64>().ok())
        .fold(f64::NEG_INFINITY, f64::max);
    if !db.is_finite() {
        return Some(0);
    }
    Some((((db + 60.0) / 60.0).clamp(0.0, 1.0) * 100.0).round() as u8)
}

fn make(factory: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(factory)
        .build()
        .map_err(|_| CANT_RECORD.to_owned())
}

fn make_for_play(factory: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(factory)
        .build()
        .map_err(|_| CANT_PLAY.to_owned())
}

impl Host {
    fn source(&self, mic: Option<&str>) -> Result<gst::Element, String> {
        if self.test_source {
            return gst::ElementFactory::make("audiotestsrc")
                .property("is-live", true)
                .build()
                .map_err(|_| CANT_RECORD.to_owned());
        }
        let source = match mic {
            Some(id) => devices()
                .into_iter()
                .find(|d| token(d) == id)
                .ok_or(NO_MIC)?
                .create_element(None)
                .map_err(|_| CANT_RECORD.to_owned())?,
            None => make("pulsesrc")?,
        };
        if source.find_property("client-name").is_some() {
            source.set_property("client-name", STREAM_NAME);
        }
        Ok(source)
    }
}

async fn session() -> Result<gio::DBusConnection, String> {
    gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|_| CANT_ASK.to_owned())
}

impl Desktop for Host {
    fn consent(&self) -> impl Future<Output = Result<Option<bool>, String>> {
        let file = self.consent_file.clone();
        async move {
            if let Some(file) = file {
                return Ok(
                    match std::fs::read_to_string(file).as_deref().map(str::trim) {
                        Ok("yes") => Some(true),
                        Ok("no") => Some(false),
                        _ => None,
                    },
                );
            }
            let conn = session().await?;
            let reply = conn
                .call_future(
                    Some(STORE),
                    STORE_PATH,
                    STORE,
                    "Lookup",
                    Some(&(TABLE, RESOURCE).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    5000,
                )
                .await;
            let reply = match reply {
                Ok(r) => r,
                // Nobody has been asked for a device yet: there is no table.
                Err(e)
                    if gio::DBusError::remote_error(&e)
                        .is_some_and(|n| n.ends_with(".NotFound")) =>
                {
                    return Ok(None);
                }
                Err(_) => return Err(CANT_ASK.to_owned()),
            };
            let table: HashMap<String, Vec<String>> =
                reply.child_value(0).get().unwrap_or_default();
            Ok(table
                .get(APP_ID)
                .and_then(|p| p.first())
                .map(|first| first == "yes"))
        }
    }

    fn set_consent(&self, allow: bool) -> impl Future<Output = Result<(), String>> {
        let file = self.consent_file.clone();
        async move {
            let answer = if allow { "yes" } else { "no" };
            if let Some(file) = file {
                return std::fs::write(file, answer).map_err(|_| CANT_ASK.to_owned());
            }
            let conn = session().await?;
            conn.call_future(
                Some(STORE),
                STORE_PATH,
                STORE,
                "SetPermission",
                Some(&(TABLE, true, RESOURCE, APP_ID, vec![answer]).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                5000,
            )
            .await
            .map(|_| ())
            .map_err(|_| CANT_ASK.to_owned())
        }
    }

    fn microphones(&self) -> Vec<RecorderMicrophone> {
        if self.test_source {
            return vec![RecorderMicrophone {
                id: "test".into(),
                name: "Test sound".into(),
            }];
        }
        if let Some((at, list)) = &*self.mics.borrow()
            && at.elapsed() < MICS_FOR
        {
            return list.clone();
        }
        let mut list: Vec<RecorderMicrophone> = devices()
            .iter()
            .map(|d| RecorderMicrophone {
                id: token(d),
                name: plain(&d.display_name()),
            })
            .filter(|m| !m.name.is_empty())
            .collect();
        list.dedup_by(|a, b| a.id == b.id);
        *self.mics.borrow_mut() = Some((Instant::now(), list.clone()));
        list
    }

    fn record(
        &self,
        mic: Option<&str>,
        file: &Path,
        heard: Box<dyn Fn(Heard)>,
    ) -> Result<(), String> {
        gst::init().map_err(|_| CANT_RECORD.to_owned())?;
        let location = file.to_str().ok_or(CANT_RECORD)?;
        let source = self.source(mic)?;
        let level = gst::ElementFactory::make("level")
            .property("interval", 100_000_000u64)
            .property("post-messages", true)
            .build()
            .map_err(|_| CANT_RECORD.to_owned())?;
        let mux = gst::ElementFactory::make("oggmux")
            .property("max-delay", 500_000_000u64)
            .property("max-page-delay", 500_000_000u64)
            .build()
            .map_err(|_| CANT_RECORD.to_owned())?;
        let sink = gst::ElementFactory::make("filesink")
            .property("location", location)
            .property("sync", false)
            .build()
            .map_err(|_| CANT_RECORD.to_owned())?;
        sink.set_property_from_str("buffer-mode", "unbuffered");
        let chain = [
            source,
            make("audioconvert")?,
            make("audioresample")?,
            level,
            make("opusenc")?,
            mux,
            sink,
        ];
        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many(&chain)
            .map_err(|_| CANT_RECORD.to_owned())?;
        gst::Element::link_many(&chain).map_err(|_| CANT_RECORD.to_owned())?;
        let failed = Cell::new(false);
        let watch = pipeline
            .bus()
            .ok_or(CANT_RECORD)?
            .add_watch_local(move |_, msg| {
                match msg.view() {
                    gst::MessageView::Element(el) => {
                        if let Some(s) = el.structure()
                            && s.name() == "level"
                            && let Some(l) = level_of(s)
                        {
                            heard(Heard::Level(l));
                        }
                    }
                    gst::MessageView::Error(_) => {
                        if !failed.replace(true) {
                            heard(Heard::Failed(MIC_LOST.into()));
                        }
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .map_err(|_| CANT_RECORD.to_owned())?;
        if pipeline.set_state(gst::State::Playing).is_err() {
            let _ = pipeline.set_state(gst::State::Null);
            let _ = std::fs::remove_file(file);
            return Err(CANT_RECORD.into());
        }
        *self.rec.borrow_mut() = Some(Running {
            pipeline,
            _watch: watch,
        });
        Ok(())
    }

    fn pause_recording(&self, paused: bool) -> Result<(), String> {
        let rec = self.rec.borrow();
        let r = rec.as_ref().ok_or(CANT_RECORD)?;
        let state = if paused {
            gst::State::Paused
        } else {
            gst::State::Playing
        };
        r.pipeline
            .set_state(state)
            .map(|_| ())
            .map_err(|_| CANT_RECORD.to_owned())
    }

    fn finish_recording(&self) -> Result<(), String> {
        let Some(r) = self.rec.borrow_mut().take() else {
            return Ok(());
        };
        // A paused pipeline must run to pass the end on to the file.
        let _ = r.pipeline.set_state(gst::State::Playing);
        r.pipeline.send_event(gst::event::Eos::new());
        let ended = r.pipeline.bus().and_then(|bus| {
            bus.timed_pop_filtered(
                gst::ClockTime::from_seconds(3),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
        });
        let _ = r.pipeline.set_state(gst::State::Null);
        match ended {
            Some(m) if matches!(m.view(), gst::MessageView::Eos(_)) => Ok(()),
            _ => Err(CANT_FINISH.into()),
        }
    }

    fn play(&self, file: &Path, played: Box<dyn Fn(Played)>) -> Result<(), String> {
        self.stop_playing();
        gst::init().map_err(|_| CANT_PLAY.to_owned())?;
        let location = file.to_str().ok_or(CANT_PLAY)?;
        let src = gst::ElementFactory::make("filesrc")
            .property("location", location)
            .build()
            .map_err(|_| CANT_PLAY.to_owned())?;
        let demux = make_for_play("oggdemux")?;
        let decode = make_for_play("opusdec")?;
        let out = if self.test_source {
            gst::ElementFactory::make("fakesink")
                .property("sync", true)
                .build()
                .map_err(|_| CANT_PLAY.to_owned())?
        } else {
            make_for_play("autoaudiosink")?
        };
        let rest = [
            decode.clone(),
            make_for_play("audioconvert")?,
            make_for_play("audioresample")?,
            out,
        ];
        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many([&src, &demux])
            .map_err(|_| CANT_PLAY.to_owned())?;
        pipeline.add_many(&rest).map_err(|_| CANT_PLAY.to_owned())?;
        src.link(&demux).map_err(|_| CANT_PLAY.to_owned())?;
        gst::Element::link_many(&rest).map_err(|_| CANT_PLAY.to_owned())?;
        let decode_in = decode.static_pad("sink").ok_or(CANT_PLAY)?;
        demux.connect_pad_added(move |_, pad| {
            if !decode_in.is_linked() {
                let _ = pad.link(&decode_in);
            }
        });

        let played: Rc<dyn Fn(Played)> = Rc::from(played);
        let ended = Rc::new(Cell::new(false));
        let (p, e) = (Rc::clone(&played), Rc::clone(&ended));
        let watch = pipeline
            .bus()
            .ok_or(CANT_PLAY)?
            .add_watch_local(move |_, msg| {
                match msg.view() {
                    gst::MessageView::Eos(_) if !e.replace(true) => p(Played::Ended),
                    gst::MessageView::Error(_) if !e.replace(true) => {
                        p(Played::Failed(CANT_PLAY.into()));
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .map_err(|_| CANT_PLAY.to_owned())?;

        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let (slot, weak) = (Rc::clone(&timer), pipeline.downgrade());
        let id = glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(pipeline) = weak.upgrade().filter(|_| !ended.get()) else {
                // The source ends here, so nobody removes it again.
                slot.borrow_mut().take();
                return glib::ControlFlow::Break;
            };
            let secs = |t: Option<gst::ClockTime>| {
                t.map_or(0, |t| u32::try_from(t.seconds()).unwrap_or(u32::MAX))
            };
            played(Played::At {
                seconds: secs(pipeline.query_position::<gst::ClockTime>()),
                length: secs(pipeline.query_duration::<gst::ClockTime>()),
            });
            glib::ControlFlow::Continue
        });
        *timer.borrow_mut() = Some(id);

        if pipeline.set_state(gst::State::Playing).is_err() {
            let _ = pipeline.set_state(gst::State::Null);
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            return Err(CANT_PLAY.into());
        }
        *self.play.borrow_mut() = Some(Playback {
            pipeline,
            _watch: watch,
            timer,
        });
        Ok(())
    }

    fn pause_playing(&self, paused: bool) {
        if let Some(p) = &*self.play.borrow() {
            let state = if paused {
                gst::State::Paused
            } else {
                gst::State::Playing
            };
            let _ = p.pipeline.set_state(state);
        }
    }

    fn seek(&self, seconds: u32) {
        if let Some(p) = &*self.play.borrow() {
            let _ = p.pipeline.seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
                gst::ClockTime::from_seconds(seconds.into()),
            );
        }
    }

    fn stop_playing(&self) {
        let Some(p) = self.play.borrow_mut().take() else {
            return;
        };
        if let Some(id) = p.timer.borrow_mut().take() {
            id.remove();
        }
        let _ = p.pipeline.set_state(gst::State::Null);
    }

    fn trash(&self, file: &Path) -> Result<(), String> {
        gio::File::for_path(file)
            .trash(gio::Cancellable::NONE)
            .map_err(|_| CANT_TRASH.to_owned())
    }
}
