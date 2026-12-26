//! What only the app host has: the network (libsoup, one request at a time,
//! redirects left to the backend), the player (GStreamer, from a file only)
//! and the desktop's file chooser (GTK).

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gio::glib;
use gio::prelude::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gtk4::prelude::*;
use soup::prelude::*;

use crate::{Desktop, Fault, Hop, PlayerState, Podcasts};

const CHUNK: usize = 64 * 1024;
/// A list of shows bigger than this isn't one.
const MAX_LIST: usize = 8 << 20;
const TIMEOUT_SECS: u32 = 30;
const CANT_SAVE_LIST: &str = "Podcasts couldn't save the list there.";
const CANT_PLAY: &str = "This episode can't be played.";
/// What a test build asks in place of `https://podcasts.test`.
const TEST_HOST: &str = "https://podcasts.test/";

/// The Podcasts app the app host runs, on the library in the person's data
/// folder (`$XDG_DATA_HOME/plutos/podcasts`).
pub(crate) fn app() -> Podcasts<Host> {
    let root = glib::user_data_dir().join("plutos").join("podcasts");
    let host = Host::new();
    match Podcasts::open(&root, host) {
        Ok(p) => p,
        // The data folder can't be made: work from a folder that goes away.
        Err(_) => Podcasts::open(
            &std::env::temp_dir().join(format!("plutos-podcasts-{}", std::process::id())),
            Host::new(),
        )
        .expect("a folder for Podcasts"),
    }
}

fn test_env(name: &str) -> Option<String> {
    if cfg!(feature = "test-hooks") {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    } else {
        None
    }
}

pub(crate) struct Host {
    session: soup::Session,
    player: RefCell<Option<Player>>,
}

impl Host {
    fn new() -> Self {
        let session = soup::Session::new();
        session.set_timeout(TIMEOUT_SECS);
        session.set_user_agent("Plutos-Podcasts");
        Host {
            session,
            player: RefCell::default(),
        }
    }

    /// One request of `address`, redirects not followed.
    fn message(&self, address: &str) -> Result<soup::Message, Fault> {
        // A test build may answer for the made-up host from a local server.
        let address = match (
            test_env("PIKKO_TEST_PODCASTS_SERVER"),
            address.strip_prefix(TEST_HOST),
        ) {
            (Some(server), Some(rest)) => format!("{}/{rest}", server.trim_end_matches('/')),
            _ => address.to_owned(),
        };
        let msg = soup::Message::new("GET", &address).map_err(|_| Fault::NoAnswer)?;
        msg.set_flags(soup::MessageFlags::NO_REDIRECT);
        Ok(msg)
    }

    async fn send(&self, msg: &soup::Message) -> Result<(gio::InputStream, Hop), Fault> {
        let stream = self
            .session
            .send_future(msg, glib::Priority::DEFAULT)
            .await
            .map_err(|_| {
                if gio::NetworkMonitor::default().is_network_available() {
                    Fault::NoAnswer
                } else {
                    Fault::Offline
                }
            })?;
        let headers = msg.response_headers();
        let one = |name: &str| {
            headers
                .as_ref()
                .and_then(|h| h.one(name))
                .map(|v| v.to_string())
        };
        let hop = Hop {
            status: u16::try_from(msg.status_code()).unwrap_or(0),
            location: one("Location"),
            etag: one("ETag"),
            last_modified: one("Last-Modified"),
            retry_after: one("Retry-After"),
            content_type: one("Content-Type"),
            body: Vec::new(),
            written: 0,
        };
        Ok((stream, hop))
    }
}

async fn chunk(stream: &gio::InputStream) -> Result<glib::Bytes, Fault> {
    stream
        .read_bytes_future(CHUNK, glib::Priority::DEFAULT)
        .await
        .map_err(|_| Fault::NoAnswer)
}

async fn close(stream: &gio::InputStream) {
    let _ = stream.close_future(glib::Priority::DEFAULT).await;
}

fn parent() -> Option<gtk4::Window> {
    gio::Application::default()
        .and_downcast::<gtk4::Application>()
        .and_then(|a| a.active_window())
}

fn lists() -> gio::ListStore {
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some("Lists of shows (OPML)"));
    filter.add_pattern("*.opml");
    filter.add_pattern("*.OPML");
    filter.add_pattern("*.xml");
    let store = gio::ListStore::new::<gtk4::FileFilter>();
    store.append(&filter);
    store
}

impl Desktop for Host {
    async fn get(
        &self,
        address: &str,
        headers: &[(String, String)],
        max: usize,
    ) -> Result<Hop, Fault> {
        let msg = self.message(address)?;
        if let Some(h) = msg.request_headers() {
            for (k, v) in headers {
                h.append(k, v);
            }
        }
        let (stream, mut hop) = self.send(&msg).await?;
        if hop.status == 200 {
            loop {
                let b = match chunk(&stream).await {
                    Ok(b) => b,
                    Err(f) => {
                        close(&stream).await;
                        return Err(f);
                    }
                };
                if b.is_empty() {
                    break;
                }
                if hop.body.len() + b.len() > max {
                    close(&stream).await;
                    return Err(Fault::TooBig);
                }
                hop.body.extend_from_slice(&b);
            }
        }
        close(&stream).await;
        Ok(hop)
    }

    async fn download(
        &self,
        address: &str,
        to: &Path,
        max: u64,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<Hop, Fault> {
        let msg = self.message(address)?;
        let (stream, mut hop) = self.send(&msg).await?;
        if hop.status != 200 {
            close(&stream).await;
            return Ok(hop);
        }
        let total = msg
            .response_headers()
            .and_then(|h| h.one("Content-Length"))
            .and_then(|v| v.trim().parse::<u64>().ok());
        if total.is_some_and(|t| t > max) {
            close(&stream).await;
            return Err(Fault::TooBig);
        }
        let mut file = match std::fs::File::create(to) {
            Ok(f) => f,
            Err(_) => {
                close(&stream).await;
                return Err(Fault::NoAnswer);
            }
        };
        let mut done = 0u64;
        let result = loop {
            let b = match chunk(&stream).await {
                Ok(b) => b,
                Err(f) => break Err(f),
            };
            if b.is_empty() {
                break file.sync_all().map_err(|_| Fault::NoAnswer);
            }
            done += b.len() as u64;
            if done > max {
                break Err(Fault::TooBig);
            }
            if file.write_all(&b).is_err() {
                break Err(Fault::NoAnswer);
            }
            progress(done, total);
        };
        close(&stream).await;
        result?;
        hop.written = done;
        Ok(hop)
    }

    fn play(&self, file: &Path, from: u32, speed: u16) -> Result<(), String> {
        self.stop();
        let fake = test_env("PIKKO_TEST_PODCASTS_SINK").is_some_and(|v| v == "fake");
        let p = Player::open(file, from, speed, fake).ok_or_else(|| CANT_PLAY.to_owned())?;
        *self.player.borrow_mut() = Some(p);
        Ok(())
    }

    fn pause(&self) {
        if let Some(p) = self.player.borrow().as_ref() {
            p.set_paused(true);
        }
    }

    fn resume(&self) {
        if let Some(p) = self.player.borrow().as_ref() {
            p.set_paused(false);
        }
    }

    fn seek(&self, seconds: u32) {
        if let Some(p) = self.player.borrow().as_ref() {
            p.seek(Some(seconds));
        }
    }

    fn speed(&self, percent: u16) {
        if let Some(p) = self.player.borrow().as_ref() {
            p.rate.set(f64::from(percent) / 100.0);
            p.seek(None);
        }
    }

    fn stop(&self) {
        if let Some(p) = self.player.borrow_mut().take() {
            let _ = p.pipeline.set_state(gst::State::Null);
        }
    }

    fn player(&self) -> PlayerState {
        self.player
            .borrow()
            .as_ref()
            .map(Player::state)
            .unwrap_or_default()
    }

    async fn pick_list(&self) -> Option<Vec<u8>> {
        let file = match test_env("PIKKO_TEST_PODCASTS_LIST") {
            Some(path) => gio::File::for_path(path),
            None => {
                let d = gtk4::FileDialog::builder()
                    .title("Import a list of shows")
                    .modal(true)
                    .build();
                d.set_filters(Some(&lists()));
                d.open_future(parent().as_ref()).await.ok()?
            }
        };
        let size = file
            .query_info_future(
                gio::FILE_ATTRIBUTE_STANDARD_SIZE,
                gio::FileQueryInfoFlags::NONE,
                glib::Priority::DEFAULT,
            )
            .await
            .ok()?
            .size();
        if !usize::try_from(size).is_ok_and(|s| s <= MAX_LIST) {
            return Some(Vec::new());
        }
        let (bytes, _) = file.load_contents_future().await.ok()?;
        Some(bytes.to_vec())
    }

    async fn save_list(&self, text: String) -> Result<bool, String> {
        let file = match test_env("PIKKO_TEST_PODCASTS_EXPORT") {
            Some(path) => gio::File::for_path(path),
            None => {
                let d = gtk4::FileDialog::builder()
                    .title("Export your list of shows")
                    .modal(true)
                    .initial_name("Podcasts.opml")
                    .build();
                d.set_filters(Some(&lists()));
                match d.save_future(parent().as_ref()).await {
                    Ok(f) => f,
                    // Cancelled.
                    Err(_) => return Ok(false),
                }
            }
        };
        file.replace_contents_future(
            text.into_bytes(),
            None,
            false,
            gio::FileCreateFlags::REPLACE_DESTINATION,
        )
        .await
        .map(|_| true)
        .map_err(|_| CANT_SAVE_LIST.to_owned())
    }

    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
    }
}

/// Caps that are a list of addresses, or a stream from elsewhere: decodebin
/// stops there, so nothing that fetches is ever plugged in.
fn fetches(caps: &str) -> bool {
    const WORDS: [&str; 14] = [
        "mpegurl", "hls", "dash", "uri-list", "sdp", "smil", "xspf", "scpls", "ms-sstr", "xges",
        "rtsp", "x-rtp", "x-mms", "ms-asx",
    ];
    let c = caps.to_ascii_lowercase();
    WORDS.iter().any(|w| c.contains(w))
}

/// One episode playing: `filesrc ! decodebin ! audioconvert ! scaletempo !
/// audioconvert ! audioresample ! sink`. The file's own contents can't make it
/// go online: decodebin is stopped at any list of addresses, and a file that
/// only says where the sound is (a `redirect`) is a failure.
struct Player {
    pipeline: gst::Pipeline,
    rate: Cell<f64>,
    paused: Cell<bool>,
    ended: Rc<Cell<bool>>,
    failed: Rc<Cell<bool>>,
    _watch: gst::bus::BusWatchGuard,
}

impl Player {
    fn open(file: &Path, from: u32, speed: u16, fake: bool) -> Option<Player> {
        gst::init().ok()?;
        let make = |name: &str| gst::ElementFactory::make(name).build().ok();
        let pipeline = gst::Pipeline::new();
        let src = make("filesrc")?;
        src.set_property("location", file.to_str()?);
        let decode = make("decodebin")?;
        let convert = make("audioconvert")?;
        let tempo = make("scaletempo")?;
        let convert2 = make("audioconvert")?;
        let resample = make("audioresample")?;
        let sink = if fake {
            gst::ElementFactory::make("fakesink")
                .property("sync", true)
                .build()
                .ok()?
        } else {
            make("autoaudiosink")?
        };
        pipeline
            .add_many([&src, &decode, &convert, &tempo, &convert2, &resample, &sink])
            .ok()?;
        src.link(&decode).ok()?;
        gst::Element::link_many([&convert, &tempo, &convert2, &resample, &sink]).ok()?;

        decode.connect("autoplug-continue", false, |args| {
            let go = args
                .get(2)
                .and_then(|v| v.get::<gst::Caps>().ok())
                .and_then(|c| c.structure(0).map(|s| !fetches(s.name().as_str())))
                .unwrap_or(false);
            Some(go.to_value())
        });
        let audio_in = convert.static_pad("sink")?;
        decode.connect_pad_added(move |_, pad| {
            let audio = pad
                .current_caps()
                .and_then(|c| {
                    c.structure(0)
                        .map(|s| s.name().as_str().starts_with("audio/"))
                })
                .unwrap_or(false);
            if audio && !audio_in.is_linked() {
                let _ = pad.link(&audio_in);
            }
        });

        let ended = Rc::new(Cell::new(false));
        let failed = Rc::new(Cell::new(false));
        let first = Cell::new(true);
        let start = (from > 0 || speed != 100).then_some((from, f64::from(speed) / 100.0));
        let weak = pipeline.downgrade();
        let (e, f) = (Rc::clone(&ended), Rc::clone(&failed));
        let watch = pipeline
            .bus()?
            .add_watch_local(move |_, msg| {
                match msg.view() {
                    gst::MessageView::Eos(_) => e.set(true),
                    gst::MessageView::Error(_) => f.set(true),
                    gst::MessageView::Element(el)
                        if el.structure().is_some_and(|s| s.has_name("redirect")) =>
                    {
                        f.set(true);
                    }
                    gst::MessageView::AsyncDone(_) if first.replace(false) => {
                        if let (Some((pos, rate)), Some(p)) = (start, weak.upgrade()) {
                            let _ = p.seek(
                                rate,
                                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                                gst::SeekType::Set,
                                gst::ClockTime::from_seconds(u64::from(pos)),
                                gst::SeekType::None,
                                gst::ClockTime::NONE,
                            );
                        }
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .ok()?;
        if failed.get() || pipeline.set_state(gst::State::Playing).is_err() {
            let _ = pipeline.set_state(gst::State::Null);
            return None;
        }
        Some(Player {
            pipeline,
            rate: Cell::new(f64::from(speed) / 100.0),
            paused: Cell::new(false),
            ended,
            failed,
            _watch: watch,
        })
    }

    fn position(&self) -> u32 {
        self.pipeline
            .query_position::<gst::ClockTime>()
            .map_or(0, |t| u32::try_from(t.seconds()).unwrap_or(u32::MAX))
    }

    fn set_paused(&self, paused: bool) {
        self.paused.set(paused);
        let _ = self.pipeline.set_state(if paused {
            gst::State::Paused
        } else {
            gst::State::Playing
        });
    }

    /// Goes to `to` seconds (or stays where it is) at the current rate.
    fn seek(&self, to: Option<u32>) {
        let at = to.unwrap_or_else(|| self.position());
        let _ = self.pipeline.seek(
            self.rate.get(),
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::SeekType::Set,
            gst::ClockTime::from_seconds(u64::from(at)),
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
    }

    fn state(&self) -> PlayerState {
        PlayerState {
            position: self.position(),
            duration: self
                .pipeline
                .query_duration::<gst::ClockTime>()
                .and_then(|t| u32::try_from(t.seconds()).ok()),
            paused: self.paused.get(),
            ended: self.ended.get(),
            failed: self.failed.get(),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::fetches;

    #[test]
    fn lists_of_addresses_are_never_followed() {
        for caps in [
            "application/x-hls",
            "application/dash+xml",
            "application/vnd.ms-sstr+xml",
            "application/sdp",
            "text/uri-list",
            "audio/x-mpegurl",
            "application/xspf+xml",
            "audio/x-scpls",
        ] {
            assert!(fetches(caps), "{caps}");
        }
        for caps in [
            "audio/mpeg",
            "audio/x-m4a",
            "video/quicktime",
            "application/ogg",
            "audio/x-wav",
        ] {
            assert!(!fetches(caps), "{caps}");
        }
    }
}
