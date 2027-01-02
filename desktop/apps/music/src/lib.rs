//! The module behind the Music app. It owns the index of `~/Music`, the background scan, the
//! play queue and the playback engine, and answers in plain JSON. It holds no GTK and no
//! network code: nothing here reaches the internet or an account, and the music files are only
//! ever read.
//!
//! The engine lives here, in the host process, so playback keeps going while the window is
//! hidden (only the web view is released) and ends with the process when the window closes.
//! The same module answers MPRIS (`org.mpris.MediaPlayer2.pikko-music`) and, as the
//! `MixSink`, `org.pikkoos.Music1.PlayMix`, which accepts only the seven fixed mix names.
//!
//! The page never sees a path. It names songs by library number, and album art is read from
//! the song's own embedded tags and handed out as a small JPEG.
#![allow(
    clippy::collapsible_if,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

use pikko_music_core::engine::{Deck, Engine, Sink};
use pikko_music_core::mpris::{self, Status, Transport};
use pikko_music_core::music1::{self, MixSink};
use pikko_music_core::{Library, Mix, Queue, Repeat, Track, build_mix};
use serde_json::{Value, json};
use std::io::Cursor;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The most songs one search answers with.
pub const MAX_RESULTS: usize = 100;
/// The longest search, in characters.
pub const MAX_QUERY_CHARS: usize = 100;
/// The most songs a mix queues.
pub const MIX_LIMIT: usize = 100;
/// The long edge of album art, in pixels.
pub const ART_EDGE: u32 = 512;
/// Embedded pictures bigger than this are not read.
const MAX_ART_BYTES: usize = 16 * 1024 * 1024;
/// The most queue entries a reply lists.
const MAX_QUEUE_SHOWN: usize = 200;
/// Album pictures kept ready.
const ART_CACHE: usize = 16;

const GONE: &str = "That song isn't in the library any more.";
const NO_MIX: &str = "There are no songs for that mix yet.";
const NO_LIBRARY: &str = "The music library couldn't be opened.";
const NO_ENGINE: &str = "Music couldn't start the player.";
const LONG_QUERY: &str = "That search is too long.";

/// The seven mixes in the order the page shows them: (wire name, title).
pub const MIXES: [(&str, &str, Mix); 7] = [
    ("recently_added", "Recently added", Mix::RecentlyAdded),
    ("on_repeat", "On repeat", Mix::OnRepeat),
    ("focus", "Focus", Mix::Focus),
    ("evening", "Evening", Mix::Evening),
    ("workout", "Workout", Mix::Workout),
    ("tamil", "Tamil", Mix::Tamil),
    ("hindi", "Hindi", Mix::Hindi),
];

#[derive(Debug, Default, Clone, Copy)]
struct ScanState {
    running: bool,
    seen: u32,
    cancelled: bool,
}

struct Inner {
    root: PathBuf,
    db_path: PathBuf,
    reader: Mutex<Library>,
    deck: Arc<Deck>,
    scan: Mutex<ScanState>,
    cancel: AtomicBool,
    /// What the last search listed: `MusicPlay` queues these after the chosen song.
    listed: Mutex<Vec<Track>>,
    /// The queue before it was shuffled, so shuffling off puts it back.
    original: Mutex<Option<Vec<Track>>>,
    shuffled: AtomicBool,
    volume: AtomicU8,
    /// The song last counted as played (so a pause and resume is not a second play).
    counted: AtomicI64,
    art: Mutex<Vec<(i64, Option<Arc<Vec<u8>>>)>>,
    /// Wakes the bus thread when the status or the song changed.
    ping: async_channel::Sender<()>,
    /// The other end of `ping`, taken by the bus thread.
    pings: Mutex<Option<async_channel::Receiver<()>>>,
}

pub struct MusicModule {
    inner: Arc<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The current thread at a low priority (the scan, so the window stays quick).
fn lower_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: setpriority takes plain integers; who 0 is the calling thread on Linux.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
}

fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
}

fn track_json(t: &Track) -> Value {
    json!({
        "id": t.id,
        "title": t.title,
        "artist": t.artist,
        "album": t.album,
        "duration": t.duration_s,
        "art": format!("pikko://app/music/art/{}", t.id),
    })
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Playing => "playing",
        Status::Paused => "paused",
        Status::Stopped => "stopped",
    }
}

fn repeat_word(r: Repeat) -> &'static str {
    match r {
        Repeat::Off => "off",
        Repeat::All => "all",
        Repeat::One => "one",
    }
}

/// `rel` must be a plain relative path (it came from our own index, but it is checked again).
fn plain_relative(rel: &str) -> bool {
    Path::new(rel)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
}

impl Inner {
    fn track_path(&self, t: &Track) -> Option<PathBuf> {
        plain_relative(&t.rel_path).then(|| self.root.join(&t.rel_path))
    }

    fn start_queue(&self, q: Queue) {
        *lock(&self.original) = None;
        self.counted.store(-1, Ordering::SeqCst);
        self.shuffled.store(false, Ordering::SeqCst);
        self.deck.play_queue(q);
    }

    fn scan_status(&self) -> Value {
        let s = *lock(&self.scan);
        json!({ "running": s.running, "seen": s.seen, "cancelled": s.cancelled })
    }

    /// Counts a play once per song start, for the "On repeat" mix.
    fn count_play(&self) {
        let np = self.deck.now_playing();
        if let (Status::Playing, Some(t)) = (np.status, np.track) {
            if self.counted.swap(t.id, Ordering::SeqCst) != t.id {
                // off the deck's thread: a write can wait while a scan commits
                if let Ok(lib) = Library::open(&self.db_path) {
                    let _ = std::thread::Builder::new()
                        .name("music-count".into())
                        .spawn(move || lib.record_play(t.id));
                }
            }
        }
    }

    fn state(&self) -> Value {
        let np = self.deck.now_playing();
        let q = self.deck.queue();
        let shown: Vec<Value> = q
            .tracks()
            .iter()
            .take(MAX_QUEUE_SHOWN)
            .map(track_json)
            .collect();
        json!({
            "status": status_word(np.status),
            "now": np.track.as_ref().map(track_json),
            "position": np.position_s,
            "volume": self.volume.load(Ordering::SeqCst),
            "shuffle": self.shuffled.load(Ordering::SeqCst),
            "repeat": repeat_word(q.repeat),
            "index": q.position(),
            "queue": shown,
            "queue_total": q.len(),
            "scan": self.scan_status(),
        })
    }
}

impl MixSink for Inner {
    fn play_mix(&self, m: Mix) -> Result<(), String> {
        let tracks = build_mix(&lock(&self.reader), m, MIX_LIMIT);
        if tracks.is_empty() {
            return Err(NO_MIX.into());
        }
        self.start_queue(Queue::new(tracks));
        Ok(())
    }
}

impl MusicModule {
    /// Opens the index at `db_path` and starts the engine. `sink` is the system's sound output
    /// (a silent clocked sink only in the test rig).
    pub fn new(root: PathBuf, db_path: &Path, sink: Sink) -> Result<MusicModule, String> {
        let reader = Library::open(db_path).map_err(|_| NO_LIBRARY.to_owned())?;
        // The engine starts GStreamer, which panics when it cannot.
        let engine = std::panic::catch_unwind(move || Engine::new(sink))
            .map_err(|_| NO_ENGINE.to_owned())?;
        let deck = Deck::start(engine, root.clone());
        let (ping, pings) = async_channel::bounded::<()>(1);
        let inner = Arc::new(Inner {
            root,
            db_path: db_path.to_path_buf(),
            reader: Mutex::new(reader),
            deck: deck.clone(),
            scan: Mutex::new(ScanState::default()),
            cancel: AtomicBool::new(false),
            listed: Mutex::new(Vec::new()),
            original: Mutex::new(None),
            shuffled: AtomicBool::new(false),
            volume: AtomicU8::new(100),
            counted: AtomicI64::new(-1),
            art: Mutex::new(Vec::new()),
            ping,
            pings: Mutex::new(Some(pings)),
        });
        // The deck calls back from its own thread; the closure holds the module only weakly.
        let weak: Weak<Inner> = Arc::downgrade(&inner);
        deck.set_on_change(move || {
            if let Some(i) = weak.upgrade() {
                i.count_play();
                let _ = i.ping.try_send(());
            }
        });
        Ok(MusicModule { inner })
    }

    /// Claims the MPRIS name and `org.pikkoos.Music1` on the session bus, on a thread of its
    /// own. A failure (another player holds the name, or there is no session bus) leaves
    /// playback in the window working without them.
    pub fn serve_bus(&self) -> Result<(), String> {
        let pings = lock(&self.inner.pings)
            .take()
            .ok_or_else(|| "The bus is already served.".to_owned())?;
        let deck = self.inner.deck.clone();
        let sink: Arc<dyn MixSink> = self.inner.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("music-bus-host".into())
            .spawn(move || {
                futures_lite::future::block_on(async move {
                    let handle = match mpris::serve(deck as Arc<dyn Transport>).await {
                        Ok(h) => h,
                        Err(_) => {
                            let _ =
                                done_tx.send(Err("Music couldn't claim its player name.".into()));
                            return;
                        }
                    };
                    let _music1 = match music1::serve(sink).await {
                        Ok(c) => c,
                        Err(_) => {
                            let _ =
                                done_tx.send(Err("Music couldn't claim its service name.".into()));
                            return;
                        }
                    };
                    let _ = done_tx.send(Ok(()));
                    // lives until the module is dropped (the sender goes with it)
                    while pings.recv().await.is_ok() {
                        handle.changed();
                    }
                })
            })
            .map_err(|_| "Music couldn't start its bus thread.".to_owned())?;
        done_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| Err("The bus didn't answer.".into()))
    }

    /// Looks through the Music folder in the background (new and changed files only are read).
    pub fn start_scan(&self) {
        let i = self.inner.clone();
        {
            let mut s = lock(&i.scan);
            if s.running {
                return;
            }
            *s = ScanState {
                running: true,
                seen: 0,
                cancelled: false,
            };
        }
        i.cancel.store(false, Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("music-scan".into())
            .spawn({
                let i = i.clone();
                move || {
                    lower_priority();
                    // Without the folder the index is left as it is (an unplugged drive must not
                    // empty it).
                    if i.root.is_dir() {
                        // A scan has a connection of its own, so the page's reads never wait on it.
                        if let Ok(lib) = Library::open(&i.db_path) {
                            let rep =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    lib.scan(&i.root, &i.cancel, &mut |p| {
                                        lock(&i.scan).seen = p.seen.min(u32::MAX as usize) as u32;
                                    })
                                }));
                            lock(&i.scan).cancelled = rep.map(|r| r.cancelled).unwrap_or(false);
                        }
                    }
                    lock(&i.scan).running = false;
                }
            });
        if spawned.is_err() {
            lock(&i.scan).running = false;
        }
    }

    pub fn cancel_scan(&self) {
        self.inner.cancel.store(true, Ordering::SeqCst);
    }

    pub fn scan_status(&self) -> Value {
        self.inner.scan_status()
    }

    /// The seven mixes with how many songs each holds now.
    pub fn mixes(&self) -> Value {
        let lib = lock(&self.inner.reader);
        let mixes: Vec<Value> = MIXES
            .iter()
            .map(|(name, title, m)| {
                json!({
                    "name": name,
                    "title": title,
                    "count": build_mix(&lib, *m, MIX_LIMIT).len(),
                    "note": "Made on this device",
                })
            })
            .collect();
        drop(lib);
        json!({ "mixes": mixes, "scan": self.inner.scan_status() })
    }

    pub fn play_mix(&self, m: Mix) -> Result<Value, String> {
        self.inner.play_mix(m)?;
        Ok(self.inner.state())
    }

    /// At most 100 songs. An empty query lists the library from the top;
    /// `total` is how many match in all, so the page can say what it doesn't show.
    pub fn search(&self, query: &str) -> Result<Value, String> {
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(LONG_QUERY.into());
        }
        let reader = lock(&self.inner.reader);
        let found = reader.tracks(query, 0, MAX_RESULTS);
        let total = reader.count(query).max(found.len());
        drop(reader);
        let items: Vec<Value> = found.iter().map(track_json).collect();
        *lock(&self.inner.listed) = found;
        Ok(json!({ "items": items, "total": total, "scan": self.inner.scan_status() }))
    }

    /// Plays a song, with the songs last listed queued after it.
    pub fn play(&self, id: i64) -> Result<Value, String> {
        let listed = lock(&self.inner.listed).clone();
        let at = listed.iter().position(|t| t.id == id);
        let q = match at {
            Some(at) => {
                let mut q = Queue::new(listed);
                q.jump(at);
                q
            }
            None => {
                let t = lock(&self.inner.reader)
                    .track(id)
                    .ok_or_else(|| GONE.to_owned())?;
                Queue::new(vec![t])
            }
        };
        self.inner.start_queue(q);
        Ok(self.inner.state())
    }

    pub fn pause(&self) -> Value {
        Transport::pause(&*self.inner.deck);
        self.inner.state()
    }

    pub fn resume(&self) -> Value {
        Transport::play(&*self.inner.deck);
        self.inner.state()
    }

    pub fn next(&self) -> Value {
        Transport::next(&*self.inner.deck);
        self.inner.state()
    }

    pub fn previous(&self) -> Value {
        Transport::previous(&*self.inner.deck);
        self.inner.state()
    }

    /// Jumps to a second inside the song on (never past its end).
    pub fn seek(&self, seconds: u32) -> Value {
        let np = self.inner.deck.now_playing();
        if let Some(t) = &np.track {
            let end = t.duration_s.saturating_sub(1);
            self.inner.deck.engine().seek(seconds.min(end));
        }
        self.inner.state()
    }

    pub fn volume(&self, percent: u8) -> Value {
        let p = percent.min(100);
        self.inner.volume.store(p, Ordering::SeqCst);
        self.inner.deck.engine().volume(f32::from(p) / 100.0);
        self.inner.state()
    }

    pub fn queue(&self) -> Value {
        self.inner.state()
    }

    /// On: the queue is shuffled with the song on staying first. Off: the order it had comes back.
    pub fn shuffle(&self, on: bool) -> Value {
        let i = &self.inner;
        let was = i.shuffled.load(Ordering::SeqCst);
        let mut q = i.deck.queue();
        if on && !was {
            *lock(&i.original) = Some(q.tracks().to_vec());
            q.shuffle(seed());
            i.deck.set_queue(q);
            i.shuffled.store(true, Ordering::SeqCst);
        } else if !on && was {
            if let Some(orig) = lock(&i.original).take() {
                let repeat = q.repeat;
                let current = q.current().map(|t| t.id);
                let mut back = Queue::new(orig);
                back.repeat = repeat;
                if let Some(at) =
                    current.and_then(|id| back.tracks().iter().position(|t| t.id == id))
                {
                    back.jump(at);
                }
                i.deck.set_queue(back);
            }
            i.shuffled.store(false, Ordering::SeqCst);
        }
        i.state()
    }

    pub fn repeat(&self, mode: Repeat) -> Value {
        let mut q = self.inner.deck.queue();
        q.repeat = mode;
        self.inner.deck.set_queue(q);
        self.inner.state()
    }

    /// Album art for a song from its own embedded tags, as a JPEG of at most 512 px.
    /// `None` when the song has no picture.
    pub fn art_bytes(&self, id: i64) -> Option<Arc<Vec<u8>>> {
        let i = &self.inner;
        if let Some((_, hit)) = lock(&i.art).iter().find(|(k, _)| *k == id) {
            return hit.clone();
        }
        let path = {
            let t = lock(&i.reader).track(id)?;
            i.track_path(&t)?
        };
        // a decoder panic must not take the app down
        let bytes = std::panic::catch_unwind(move || read_art(&path))
            .ok()
            .flatten()
            .map(Arc::new);
        let mut cache = lock(&i.art);
        if cache.len() >= ART_CACHE {
            cache.remove(0);
        }
        cache.push((id, bytes.clone()));
        bytes
    }
}

/// The embedded cover (the front cover when there is one), shrunk to `ART_EDGE`.
fn read_art(path: &Path) -> Option<Vec<u8>> {
    use lofty::file::TaggedFileExt;
    use lofty::picture::PictureType;
    let file = lofty::probe::Probe::open(path).ok()?.read().ok()?;
    let tag = file.primary_tag().or_else(|| file.first_tag())?;
    let pic = tag
        .get_picture_type(PictureType::CoverFront)
        .or_else(|| tag.pictures().first())?;
    let data = pic.data();
    if data.is_empty() || data.len() > MAX_ART_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let small = img.thumbnail(ART_EDGE, ART_EDGE).to_rgb8();
    let mut out = Cursor::new(Vec::new());
    small.write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
    Some(out.into_inner())
}
