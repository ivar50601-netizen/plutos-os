//! Plays a film with GStreamer's `playbin3`; its picture is a GTK paintable.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::{Either, select};
use gst::prelude::*;
use gstreamer as gst;
use gtk4::prelude::ApplicationExtManual as _;
use gtk4::{gdk, gio, glib};
use pikko_apps_core::video::{Format, Part, Stream, Trouble, format_of, is_list};

use super::player::{Engine, Heard};

/// Everything but the subtitles inside the file.
const FLAGS: &str = "soft-colorbalance+deinterlace+soft-volume+audio+video";

/// How long a closed app waits for a film to let go of its file.
const LET_GO: Duration = Duration::from_secs(2);

struct Playing {
    pipeline: gst::Element,
    watch: gst::bus::BusWatchGuard,
    seeks: Rc<Seeks>,
}

/// One seek runs at a time; of those asked for meanwhile, only the last one counts.
#[derive(Default)]
struct Seeks {
    going: Cell<Option<(u64, u16)>>,
    next: Cell<Option<(u64, u16)>>,
}

impl Seeks {
    fn go(&self, pipeline: &gst::Element, at: u64, speed: u16) {
        let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
        let sent = pipeline.seek(
            f64::from(speed) / 100.0,
            flags,
            gst::SeekType::Set,
            gst::ClockTime::from_mseconds(at),
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
        self.going.set(sent.is_ok().then_some((at, speed)));
    }

    fn done(&self, pipeline: &gst::Element) {
        self.going.set(None);
        if let Some((at, speed)) = self.next.take() {
            self.go(pipeline, at, speed);
        }
    }

    fn target(&self) -> Option<u64> {
        self.next.get().or(self.going.get()).map(|(at, _)| at)
    }
}

type Show = Box<dyn Fn(Option<&gdk::Paintable>)>;

pub struct GstEngine {
    now: RefCell<Option<Playing>>,
    show: Show,
    tell: Rc<dyn Fn(Heard)>,
}

fn part(name: &str) -> Result<gst::Element, Trouble> {
    gst::ElementFactory::make(name).build().map_err(|e| {
        eprintln!("pikko-app: video: {e}");
        Trouble::NoPlayer
    })
}

/// Whether GStreamer would use this to get something from outside the film's own file.
fn fetches(f: &gst::ElementFactory) -> bool {
    let klass = f.metadata(gst::ELEMENT_METADATA_KLASS).unwrap_or_default();
    let takes_list = || {
        f.static_pad_templates().iter().any(|t| {
            t.direction() == gst::PadDirection::Sink && t.caps().iter().any(|s| is_list(s.name()))
        })
    };
    (f.uri_type() == gst::URIType::Src && f.name().as_str() != "filesrc")
        || klass
            .split('/')
            .any(|k| matches!(k, "Network" | "Adaptive"))
        || (klass.contains("Demuxer") && takes_list())
}

/// A file can hold web addresses: with nothing here that fetches, opening one tells nobody.
fn stay_offline() {
    let registry = gst::Registry::get();
    for feature in registry.features(gst::ElementFactory::static_type()).iter() {
        if feature
            .downcast_ref::<gst::ElementFactory>()
            .is_some_and(fetches)
        {
            registry.remove_feature(feature);
        }
    }
}

const UNKNOWN: Trouble = Trouble::Format(Format {
    part: Part::File,
    name: None,
});

/// What an element's own message means for the film.
fn word_of(message: &gst::StructureRef) -> Option<Trouble> {
    match message.name().as_str() {
        // The file only says where the film is.
        "redirect" => return Some(Trouble::NotAVideo),
        "missing-plugin" => {}
        _ => return None,
    }
    if message.get::<&str>("type").is_ok_and(|t| t == "urisource") {
        return Some(Trouble::NotAVideo);
    }
    let caps = message.get::<gst::Caps>("detail").ok()?;
    let s = caps.structure(0)?;
    if is_list(s.name()) {
        return Some(Trouble::NotAVideo);
    }
    format_of(Stream {
        caps: s.name(),
        version: s.get("mpegversion").ok(),
        layer: s.get("layer").ok(),
        system: s.get("systemstream").unwrap_or(false),
    })
    .map(Trouble::Format)
}

/// What kind of element said `message`, as "Sink/Audio".
fn who(message: &gst::MessageRef) -> String {
    message
        .src()
        .and_then(|o| o.downcast_ref::<gst::Element>())
        .and_then(|e| e.factory())
        .and_then(|f| Some(f.metadata(gst::ELEMENT_METADATA_KLASS)?.to_owned()))
        .unwrap_or_default()
}

/// Why a film stopped, from GStreamer's error, the kind of element it came from, and what a
/// missing plugin means.
fn trouble_of(error: &glib::Error, who: &str, missing: &Trouble) -> Trouble {
    if let Some(gst::CoreError::MissingPlugin) = error.kind() {
        return missing.clone();
    }
    if who.contains("Sink") {
        return if who.contains("Audio") {
            Trouble::Sound
        } else {
            Trouble::Stopped
        };
    }
    match error.kind::<gst::ResourceError>() {
        Some(gst::ResourceError::NotFound) => return Trouble::Gone,
        Some(gst::ResourceError::NotAuthorized) => return Trouble::NotAllowed,
        Some(_) => return Trouble::Unreadable,
        None => {}
    }
    match error.kind::<gst::StreamError>() {
        Some(gst::StreamError::TypeNotFound | gst::StreamError::WrongType) => Trouble::NotAVideo,
        Some(_) => Trouble::Damaged,
        None => Trouble::Stopped,
    }
}

fn length_of(pipeline: &gst::Element) -> Option<u64> {
    pipeline
        .query_duration::<gst::ClockTime>()
        .map(|d| d.mseconds())
        .filter(|ms| *ms > 0)
}

fn can_seek(pipeline: &gst::Element) -> bool {
    let mut asked = gst::query::Seeking::new(gst::Format::Time);
    pipeline.query(&mut asked) && asked.result().0
}

impl GstEngine {
    /// `show` puts the picture on the screen; `tell` hears how the film does.
    pub fn new(
        show: impl Fn(Option<&gdk::Paintable>) + 'static,
        tell: impl Fn(Heard) + 'static,
    ) -> GstEngine {
        GstEngine {
            now: RefCell::new(None),
            show: Box::new(show),
            tell: Rc::new(tell),
        }
    }

    /// Made anew for every film: a late word about the last one is never taken for the next.
    fn build(&self, film: &Path) -> Result<Playing, Trouble> {
        gst::init().map_err(|_| Trouble::NoPlayer)?;
        // Every time: GStreamer lists a plugin's parts again when it loads the plugin.
        stay_offline();
        let uri = glib::filename_to_uri(film, None).map_err(|_| Trouble::NotAFile)?;
        let sink = part("gtk4paintablesink")?;
        (self.show)(Some(&sink.property::<gdk::Paintable>("paintable")));
        let pipeline = part("playbin3")?;
        pipeline.set_property("uri", uri.as_str());
        pipeline.set_property_from_str("flags", FLAGS);
        pipeline.set_property("video-sink", &sink);
        // Voices keep their pitch at another speed.
        pipeline.set_property("audio-filter", part("scaletempo")?);
        let bus = pipeline.bus().ok_or(Trouble::NoPlayer)?;
        let seeks = Rc::new(Seeks::default());
        let watch = bus
            .add_watch_local(self.listener(&pipeline, &seeks))
            .map_err(|_| Trouble::NoPlayer)?;
        // An error here is on the bus too.
        let _ = pipeline.set_state(gst::State::Paused);
        Ok(Playing {
            pipeline,
            watch,
            seeks,
        })
    }

    fn listener(
        &self,
        pipeline: &gst::Element,
        seeks: &Rc<Seeks>,
    ) -> impl FnMut(&gst::Bus, &gst::Message) -> glib::ControlFlow + 'static {
        let (weak, seeks, tell) = (pipeline.downgrade(), seeks.clone(), self.tell.clone());
        let mut no_sound = None;
        // It names no format when the file is a list of addresses.
        let mut missing = Trouble::NotAVideo;
        let mut opened = false;
        move |_, message| {
            let Some(pipeline) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            match message.view() {
                gst::MessageView::Element(e) => match e.structure().and_then(word_of) {
                    Some(Trouble::Format(f)) if f.part == Part::Sound => {
                        no_sound = Some(f);
                        missing = Trouble::Format(f);
                    }
                    // GStreamer would play the sound alone, or wait for ever if the file is cut short.
                    Some(t) => {
                        tell(Heard::Failed(t));
                        return glib::ControlFlow::Break;
                    }
                    None if e.has_name("missing-plugin") && missing == Trouble::NotAVideo => {
                        missing = UNKNOWN;
                    }
                    None => {}
                },
                gst::MessageView::AsyncDone(_) if !opened => {
                    opened = true;
                    tell(Heard::Opened {
                        length: length_of(&pipeline),
                        can_seek: can_seek(&pipeline),
                        no_sound,
                    });
                }
                gst::MessageView::AsyncDone(_) => seeks.done(&pipeline),
                gst::MessageView::DurationChanged(_) if opened => {
                    if let Some(l) = length_of(&pipeline) {
                        tell(Heard::Length(l));
                    }
                }
                gst::MessageView::Eos(_) => tell(Heard::Ended),
                gst::MessageView::Error(e) => {
                    eprintln!("pikko-app: video: {}", e.error());
                    tell(Heard::Failed(trouble_of(
                        &e.error(),
                        &who(message),
                        &missing,
                    )));
                    return glib::ControlFlow::Break;
                }
                gst::MessageView::Latency(_) => {
                    if let Some(p) = pipeline.downcast_ref::<gst::Pipeline>() {
                        let _ = p.recalculate_latency();
                    }
                }
                gst::MessageView::ClockLost(_) => {
                    let _ = pipeline.set_state(gst::State::Paused);
                    let _ = pipeline.set_state(gst::State::Playing);
                }
                _ => {}
            }
            glib::ControlFlow::Continue
        }
    }
}

/// Lets go of a film without waiting for its disk, which may not answer any more.
fn let_go(pipeline: gst::Element) {
    pipeline.set_property("mute", true);
    if pipeline.current_state() == gst::State::Playing {
        let _ = pipeline.set_state(gst::State::Paused);
    }
    let held = gio::Application::default().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let film = pipeline.clone();
        let stopped = gio::spawn_blocking(move || film.set_state(gst::State::Null));
        futures_util::pin_mut!(stopped);
        let late = select(stopped, glib::timeout_future(LET_GO)).await;
        drop(held);
        if let Either::Right((_, stopped)) = late {
            let _ = stopped.await;
        }
        // The last hold on the picture goes here: GTK wants that on this thread.
        drop(pipeline);
    });
}

impl Engine for GstEngine {
    fn load(&self, film: &Path) -> Result<(), Trouble> {
        self.unload();
        *self.now.borrow_mut() = Some(self.build(film)?);
        Ok(())
    }

    fn unload(&self) {
        if let Some(Playing {
            pipeline, watch, ..
        }) = self.now.borrow_mut().take()
        {
            drop(watch);
            let_go(pipeline);
        }
        (self.show)(None);
    }

    fn run(&self, on: bool) {
        if let Some(p) = self.now.borrow().as_ref() {
            let _ = p.pipeline.set_state(if on {
                gst::State::Playing
            } else {
                gst::State::Paused
            });
        }
    }

    fn seek(&self, at: u64, speed: u16) {
        if let Some(p) = self.now.borrow().as_ref() {
            if p.seeks.going.get().is_some() {
                p.seeks.next.set(Some((at, speed)));
            } else {
                p.seeks.go(&p.pipeline, at, speed);
            }
        }
    }

    fn volume(&self, percent: u8, muted: bool) {
        if let Some(p) = self.now.borrow().as_ref() {
            p.pipeline
                .set_property("volume", f64::from(percent) / 100.0);
            p.pipeline.set_property("mute", muted);
        }
    }

    fn at(&self) -> Option<u64> {
        let now = self.now.borrow();
        let p = now.as_ref()?;
        p.seeks.target().or_else(|| {
            let at = p.pipeline.query_position::<gst::ClockTime>()?;
            Some(at.mseconds())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_becomes_what_to_tell_the_person() {
        let of = |e: glib::Error| trouble_of(&e, "Source/File", &UNKNOWN);
        for (error, trouble) in [
            (
                glib::Error::new(gst::ResourceError::NotFound, "x"),
                Trouble::Gone,
            ),
            (
                glib::Error::new(gst::ResourceError::NotAuthorized, "x"),
                Trouble::NotAllowed,
            ),
            (
                glib::Error::new(gst::ResourceError::Read, "x"),
                Trouble::Unreadable,
            ),
            (
                glib::Error::new(gst::CoreError::Failed, "x"),
                Trouble::Stopped,
            ),
            (
                glib::Error::new(gst::StreamError::TypeNotFound, "x"),
                Trouble::NotAVideo,
            ),
            (
                glib::Error::new(gst::StreamError::Demux, "x"),
                Trouble::Damaged,
            ),
        ] {
            assert_eq!(of(error), trouble);
        }
        // A file that is only sound, in a format there is nothing for.
        let missing = glib::Error::new(gst::CoreError::MissingPlugin, "x");
        let aac = Format {
            part: Part::Sound,
            name: Some("AAC"),
        };
        assert_eq!(
            trouble_of(&missing, "", &Trouble::Format(aac)),
            Trouble::Format(aac)
        );
        assert!(matches!(of(missing), Trouble::Format(f) if f.name.is_none()));
        let damaged = glib::Error::new(gst::StreamError::Demux, "x");
        assert_eq!(
            trouble_of(&damaged, "", &Trouble::Format(aac)),
            Trouble::Damaged
        );
    }

    #[test]
    fn a_failing_loudspeaker_or_screen_is_not_the_files_fault() {
        let write = glib::Error::new(gst::ResourceError::Write, "x");
        for (who, trouble) in [
            ("Sink/Audio", Trouble::Sound),
            ("Sink/Audio/Video", Trouble::Sound),
            ("Sink/Video", Trouble::Stopped),
        ] {
            assert_eq!(trouble_of(&write, who, &UNKNOWN), trouble, "{who}");
        }
    }

    #[test]
    fn nothing_is_left_that_goes_online() {
        gst::init().unwrap();
        let has = |name: &str| gst::ElementFactory::find(name).is_some();
        assert!(
            has("souphttpsrc") && has("hlsdemux2"),
            "nothing to take away"
        );
        stay_offline();
        for name in [
            "souphttpsrc",
            "udpsrc",
            "rtspsrc",
            "giosrc",
            "hlsdemux2",
            "dashdemux2",
            "mssdemux2",
            "hlsdemux",
            "dashdemux",
            "sdpdemux",
        ] {
            assert!(!has(name), "{name}");
        }
        for uri in [
            "http://127.0.0.1/x",
            "https://example.org/x",
            "rtsp://127.0.0.1/x",
        ] {
            assert!(
                gst::Element::make_from_uri(gst::URIType::Src, uri, None).is_err(),
                "{uri}"
            );
        }
        for name in [
            "filesrc",
            "playbin3",
            "matroskademux",
            "qtdemux",
            "oggdemux",
            "vp8dec",
            "opusdec",
        ] {
            assert!(has(name), "{name}");
        }
        assert!(gst::Element::make_from_uri(gst::URIType::Src, "file:///x", None).is_ok());
    }

    #[test]
    fn a_missing_plugin_message_names_its_format() {
        gst::init().unwrap();
        let caps = gst::Caps::builder("audio/mpeg")
            .field("mpegversion", 4i32)
            .build();
        let said = gst::Structure::builder("missing-plugin")
            .field("type", "decoder")
            .field("detail", &caps)
            .build();
        let Some(Trouble::Format(aac)) = word_of(&said) else {
            panic!("no format");
        };
        assert_eq!(aac.name, Some("AAC"));
        let list = gst::Caps::new_empty_simple("application/x-hls");
        let list = gst::Structure::builder("missing-plugin")
            .field("type", "decoder")
            .field("detail", &list)
            .build();
        let address = gst::Structure::builder("missing-plugin")
            .field("type", "urisource")
            .field("detail", "http")
            .build();
        let elsewhere = gst::Structure::builder("redirect")
            .field("new-location", "http://127.0.0.1/x")
            .build();
        for said in [list, address, elsewhere] {
            assert_eq!(word_of(&said), Some(Trouble::NotAVideo));
        }
        let other = gst::Structure::builder("something-else")
            .field("detail", &caps)
            .build();
        assert_eq!(word_of(&other), None);
        let element = gst::Structure::builder("missing-plugin")
            .field("type", "element")
            .field("detail", "videoconvert")
            .build();
        assert_eq!(word_of(&element), None);
    }
}
