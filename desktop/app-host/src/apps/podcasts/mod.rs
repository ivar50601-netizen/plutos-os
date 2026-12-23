//! Podcasts: follows shows, and gets their episodes from the shows' own servers.

mod art;
mod core;
mod player;
mod shelf;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use chrono::Utc;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::{
    AppCall, PodcastsDownload, PodcastsEvent, PodcastsFollowed, PodcastsPlay, PodcastsView,
};
use pikko_apps_core::podcasts::library::Check;
use pikko_apps_core::podcasts::normalise_url;
use pikko_fetch::{Ask, Fault, Got, NotSaved, Save, Saved};
use pikko_music_core::Track as Shown;
use pikko_music_core::engine::{Engine, EngineEvent, Sink};
use pikko_music_core::mpris::{self, Identity, MprisHandle, NowPlaying, Status, Transport};
use pikko_music_core::source::decodes;
use pikko_shell_core::bin::TIME_SYNCED_FILE;
use pikko_web_host::scheme::Dynamic;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::OnceCell;
use uuid::Uuid;

use self::core::{
    Folders, Given, MAX_EPISODE, Order, Picture, Place, PodcastsCore, Rows, Track, Wanted,
    is_picture,
};
use self::player::{ELSEWHERE, Player};
use self::shelf::Shelf;
use crate::backend::{AppBackend, AppCtx};
use crate::pick::{self, PickKind};
use crate::window::WindowHandle;

const MAX_FEED: u64 = 32 << 20;
const MAX_PICTURE: u64 = 10 << 20;
const MAX_LIST: u64 = 8 << 20;
const PATIENCE: Duration = Duration::from_secs(60);
/// The most shows checked at the same time.
const AT_ONCE: usize = 3;
/// How long after a check that couldn't be made or kept the next is, in seconds.
const AGAIN: u32 = 15 * 60;
/// How often the page hears how far a download is.
const TELL: Duration = Duration::from_secs(1);
/// How often the place is noted while something plays, in seconds.
const NOTE: u32 = 30;
/// How long an episode that is held stays open, in seconds.
const REST: u32 = 5 * 60;
/// How far the media keys for the next and the last song go.
const AHEAD: i32 = 30;
const BACK: i32 = -15;

const BUS: Identity = Identity {
    suffix: "pikko-podcasts",
    name: "Podcasts",
    desktop_entry: "org.pikkoos.Podcasts",
};

const NOT_AN_ADDRESS: &str = "That isn't a web address. Copy the address of the show's RSS link from its website, and paste it here.";
const OFFLINE: &str = "This computer isn't connected to the internet. Connect it, and try again.";
const NO_ANSWER: &str =
    "The show's server didn't answer. Check the address, or try again in a while.";
const NOT_SECURE: &str = "Plutos only opens secure addresses, which begin with https, and this show's server didn't answer at one.";
const TOO_MUCH: &str =
    "There's far more at that address than a show has to say, so it wasn't added.";
const NOT_READ: &str = "That file couldn't be read. Choose it again, or another one.";
const NO_SOUND: &str = "Podcasts couldn't start the player. Close Podcasts and open it again.";
const NOT_ALLOWED: &str = "This app can't do that.";

const MAY_COST: &str =
    "It waits, as you may pay for what this connection uses. On another one it goes on by itself.";
const NO_INTERNET: &str = "It waits for the internet, and goes on by itself.";
const BROKEN_OFF: &str = "The show's server stopped answering. Plutos tries again in a while.";
const IS_GONE: &str = "This episode isn't on the show's server any more.";
const NOT_GIVEN: &str = "The show's server didn't let Plutos have this episode.";
const A_PAGE: &str = "The show's server sent a web page, not the episode. Try again later.";
const NO_ROOM: &str = "There isn't enough space for this episode. Make some space, and try again.";
const TOO_BIG: &str = "This episode is too big to download. You can still listen to it.";

fn now() -> i64 {
    Utc::now().timestamp()
}

/// Whether the clock was set from the internet since the computer started.
fn clock_is_right() -> bool {
    Path::new(TIME_SYNCED_FILE).exists()
}

/// One server that can't be found doesn't make this computer offline.
fn really(fault: Fault, online: bool) -> Fault {
    match fault {
        Fault::Offline if online => Fault::Failed,
        fault => fault,
    }
}

fn is_online() -> bool {
    gio::NetworkMonitor::default().is_network_available()
}

async fn fetch(ask: Ask) -> Result<Got, Fault> {
    let got = pikko_fetch::get(ask).await;
    got.map_err(|fault| really(fault, is_online()))
}

/// Whether the connection may cost money.
fn is_metered() -> bool {
    let told = || std::env::var_os("PIKKO_TEST_METERED").is_some_and(|f| Path::new(&f).exists());
    gio::NetworkMonitor::default().is_network_metered() || (cfg!(feature = "test-hooks") && told())
}

/// Whether the player can play a kind of recording. One nobody knows is worth a try.
fn plays(kind: &str) -> bool {
    static KNOWN: LazyLock<Mutex<HashMap<&str, bool>>> = LazyLock::new(Mutex::default);
    let sound = match kind {
        "mp3" => "audio/mpeg, mpegversion=1, layer=3",
        "m4a" | "aac" | "mp4" | "m4v" | "mov" => "audio/mpeg, mpegversion=4",
        "opus" => "audio/x-opus",
        "flac" => "audio/x-flac",
        _ => return true,
    };
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    *known.entry(sound).or_insert_with(|| decodes(sound))
}

/// Read on a thread of its own: a feed can be long.
async fn read_feed(got: Got) -> Option<Given> {
    gio::spawn_blocking(move || Given::read(got)).await.ok()
}

/// Only secure addresses are opened, and nearly every server that is still written with `http`
/// has one.
fn secure(url: &str) -> String {
    match url.strip_prefix("http://") {
        Some(rest) if cfg!(feature = "test-hooks") && rest.starts_with("127.0.0.1:") => url.into(),
        Some(rest) => format!("https://{rest}"),
        None => url.into(),
    }
}

/// The address someone typed or pasted, with or without its beginning.
fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let whole = match typed.split_once(':') {
        Some((scheme, _)) if !scheme.contains(['.', '/']) => typed.to_owned(),
        _ => format!("https://{typed}"),
    };
    normalise_url(&whole).filter(|url| url.contains('.'))
}

/// Why a show wasn't added.
fn why(fault: Fault, url: &str) -> &'static str {
    match fault {
        Fault::Offline => OFFLINE,
        Fault::TooBig => TOO_MUCH,
        Fault::Refused => NOT_SECURE,
        _ if url != secure(url) => NOT_SECURE,
        Fault::TimedOut | Fault::Failed => NO_ANSWER,
    }
}

fn feed(url: &str, headers: Vec<(&'static str, String)>) -> Ask {
    let headers = headers.into_iter().map(|(n, v)| (n.to_owned(), v));
    Ask {
        url: secure(url),
        headers: headers.collect(),
        max_bytes: MAX_FEED,
        timeout: PATIENCE,
    }
}

/// Why a download of at most `most` bytes stopped.
fn why_not(e: NotSaved, most: u64) -> String {
    let why = match e {
        NotSaved::Disk(e) if !e.matches(gio::IOErrorEnum::NoSpace) => {
            return format!(
                "The episode couldn't be saved on this computer: {}",
                e.message()
            );
        }
        NotSaved::Disk(_) => NO_ROOM,
        NotSaved::Fault(Fault::TooBig) if most < MAX_EPISODE => NO_ROOM,
        NotSaved::Fault(Fault::TooBig) => TOO_BIG,
        NotSaved::Fault(Fault::Offline) => NO_INTERNET,
        NotSaved::Fault(Fault::Refused) => ELSEWHERE,
        NotSaved::Fault(Fault::TimedOut | Fault::Failed) => BROKEN_OFF,
        NotSaved::Status(408 | 429 | 500..) => BROKEN_OFF,
        NotSaved::Status(401..=403) => NOT_GIVEN,
        NotSaved::Status(_) => IS_GONE,
        NotSaved::Page => A_PAGE,
    };
    why.to_owned()
}

/// Whether a download that stopped can go on without anyone's help.
fn is_for_now(d: &PodcastsDownload) -> bool {
    matches!(d.problem.as_deref(), Some(NO_INTERNET | BROKEN_OFF))
}

fn read_list(file: &Path) -> Option<Vec<u8>> {
    let mut list = Vec::new();
    let read = File::open(file).ok()?.take(MAX_LIST).read_to_end(&mut list);
    read.is_ok().then_some(list)
}

fn to_value(reply: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(reply).map_err(|e| e.to_string())
}

/// Goes off once, unless it is stopped or set again before.
#[derive(Default)]
struct Timer(Rc<RefCell<Option<glib::SourceId>>>);

impl Timer {
    fn set(&self, seconds: u32, f: impl FnOnce() + 'static) {
        self.stop();
        let slot = self.0.clone();
        let id = glib::timeout_add_seconds_local_once(seconds, move || {
            slot.take();
            f();
        });
        self.0.replace(Some(id));
    }

    fn stop(&self) {
        if let Some(id) = self.0.take() {
            id.remove();
        }
    }

    fn is_set(&self) -> bool {
        self.0.borrow().is_some()
    }
}

/// A press outside the window: a media key, the menu bar, the lock screen.
#[derive(Clone, Copy, Debug)]
enum Press {
    Play,
    Pause,
    Turn,
    Skip(i32),
    Go(u32),
    Speed(u32),
}

/// What the rest of the desktop sees of the player.
struct Keys {
    engine: Arc<Engine>,
    shown: Mutex<(NowPlaying, u32)>,
    presses: async_channel::Sender<Press>,
}

impl Keys {
    fn shown(&self) -> MutexGuard<'_, (NowPlaying, u32)> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn press(&self, p: Press) {
        let _ = self.presses.try_send(p);
    }
}

impl Transport for Keys {
    fn play(&self) {
        self.press(Press::Play);
    }
    fn pause(&self) {
        self.press(Press::Pause);
    }
    fn play_pause(&self) {
        self.press(Press::Turn);
    }
    fn next(&self) {
        self.press(Press::Skip(AHEAD));
    }
    fn previous(&self) {
        self.press(Press::Skip(BACK));
    }
    fn now_playing(&self) -> NowPlaying {
        let mut now = self.shown().0.clone();
        now.position_s = self.engine.place().unwrap_or(now.position_s);
        now
    }
    fn can_seek(&self) -> bool {
        true
    }
    fn seek_by(&self, seconds: i64) {
        let by = seconds.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        self.press(Press::Skip(by));
    }
    fn seek_to(&self, seconds: u32) {
        self.press(Press::Go(seconds));
    }
    fn speed(&self) -> u32 {
        self.shown().1
    }
    fn set_speed(&self, percent: u32) {
        self.press(Press::Speed(percent));
    }
    fn speeds(&self) -> (u32, u32) {
        let all = pikko_app_bridge::PODCASTS_SPEEDS;
        ((*all.start()).into(), (*all.end()).into())
    }
}

/// The backend `pikko-app podcasts` runs.
pub struct PodcastsApp(Rc<Inner>);

struct Inner {
    shelf: Shelf,
    art: PathBuf,
    rows: RefCell<Rows>,
    player: RefCell<Player>,
    /// What was kept is in the two above.
    began: Cell<bool>,
    keys: OnceCell<Arc<Keys>>,
    bus: RefCell<Option<MprisHandle>>,
    /// The windows whose page has begun, by their numbers.
    windows: RefCell<Vec<(u32, WindowHandle)>>,
    checking: RefCell<HashSet<Uuid>>,
    next_check: Timer,
    pictures: RefCell<VecDeque<Picture>>,
    /// The download that is on, and those that stopped.
    downloads: RefCell<Vec<PodcastsDownload>>,
    /// Fetches them, one after the other.
    fetching: RefCell<Option<glib::JoinHandle<()>>>,
    /// The queue may have more than the last time it was asked.
    queued: Cell<bool>,
    fetch_again: Timer,
    /// What the person asked for while the connection may cost money.
    anyway: RefCell<HashSet<(Uuid, String)>>,
    note: Timer,
    rest: Timer,
    sleep: Timer,
    sleep_at: Cell<Option<Instant>>,
}

impl PodcastsApp {
    pub fn new() -> Result<PodcastsApp, String> {
        let folders = Folders::of(&glib::home_dir(), |name| std::env::var(name).ok());
        let art = folders.art.clone();
        let (told, rows) = async_channel::unbounded();
        let open = || {
            PodcastsCore::open(folders, clock_is_right().then(SystemTime::now), plays)
                .map_err(|e| format!("Podcasts can't open its folder: {e}"))
        };
        let app = Rc::new(Inner {
            shelf: Shelf::start(open, told).map_err(|e| format!("Podcasts couldn't start: {e}"))?,
            art,
            rows: RefCell::default(),
            player: RefCell::new(Player::new(pikko_fetch::USER_AGENT, 100, None)),
            began: Cell::new(false),
            keys: OnceCell::new(),
            bus: RefCell::default(),
            windows: RefCell::default(),
            checking: RefCell::default(),
            next_check: Timer::default(),
            pictures: RefCell::default(),
            downloads: RefCell::default(),
            fetching: RefCell::default(),
            queued: Cell::new(false),
            fetch_again: Timer::default(),
            anyway: RefCell::default(),
            note: Timer::default(),
            rest: Timer::default(),
            sleep: Timer::default(),
            sleep_at: Cell::new(None),
        });
        app.hear(rows, |app, mut rows, more| {
            // Many shows are often checked one after the other.
            while let Ok(newer) = more.try_recv() {
                rows = newer;
            }
            app.rows.replace(rows);
            app.tell();
        });
        let weak = Rc::downgrade(&app);
        let changed = move |net: &gio::NetworkMonitor| {
            if let Some(app) = weak.upgrade() {
                app.connected(net.is_network_available());
            }
        };
        let net = gio::NetworkMonitor::default();
        net.connect_network_metered_notify(changed.clone());
        net.connect_network_changed(move |net, _| changed(net));
        Ok(PodcastsApp(app))
    }
}

impl Inner {
    /// Calls `f` for all that comes, for as long as the app is there.
    fn hear<T: 'static>(
        self: &Rc<Self>,
        from: async_channel::Receiver<T>,
        f: impl Fn(&Rc<Inner>, T, &async_channel::Receiver<T>) + 'static,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(it) = from.recv().await {
                let Some(app) = weak.upgrade() else { return };
                f(&app, it, &from);
            }
        });
    }

    /// Calls `f` when `timer` goes off, if the app is still there.
    fn later(self: &Rc<Self>, timer: &Timer, seconds: u32, f: impl FnOnce(&Rc<Inner>) + 'static) {
        let weak: Weak<Inner> = Rc::downgrade(self);
        timer.set(seconds, move || {
            if let Some(app) = weak.upgrade() {
                f(&app);
            }
        });
    }

    async fn ready(&self) -> Result<(), String> {
        if self.began.get() {
            return Ok(());
        }
        let kept = self
            .shelf
            .ask(|c| Ok((c.rows(), c.speed(), c.last())))
            .await?;
        if !self.began.replace(true) {
            let (rows, speed, last) = kept;
            self.rows.replace(rows);
            self.player
                .replace(Player::new(pikko_fetch::USER_AGENT, speed, last));
        }
        Ok(())
    }

    fn view(&self) -> PodcastsView {
        let rows = self.rows.borrow();
        let left = |at: Instant| at.saturating_duration_since(Instant::now()).as_secs();
        PodcastsView {
            revision: rows.revision,
            shows: rows.shows.clone(),
            new: rows.new,
            player: self
                .player
                .borrow()
                .view(self.sleep_at.get().map(|at| left(at) as u32)),
            downloads: rows.wanted.iter().map(|w| self.download_of(w)).collect(),
            space: rows.space,
            keep_days: rows.keep_days,
        }
    }

    /// Every window shows how things stand now.
    fn tell(&self) {
        self.emit(|| PodcastsEvent::Podcasts(self.view()));
    }

    fn emit(&self, event: impl FnOnce() -> PodcastsEvent) {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|(_, w)| w.has_page());
        if windows.is_empty() {
            return;
        }
        match serde_json::to_string(&event()) {
            Ok(event) => windows.iter().for_each(|(_, w)| w.emit(&event)),
            Err(e) => eprintln!("pikko-app: Podcasts' view can't be sent: {e}"),
        }
    }

    // The shows

    async fn follow(self: &Rc<Self>, typed: &str) -> Result<PodcastsFollowed, String> {
        let url = address(typed).ok_or(NOT_AN_ADDRESS)?;
        let same = url.clone();
        let followed = self.shelf.ask(move |c| Ok(c.followed(&same))).await?;
        if let Some(show) = followed {
            return Ok(PodcastsFollowed {
                show,
                already: true,
            });
        }
        let got = fetch(feed(&url, Vec::new())).await;
        let got = got.map_err(|fault| why(fault, &url))?;
        let given = read_feed(got).await.ok_or(NO_ANSWER)?;
        let url = secure(&url);
        let done = self
            .shelf
            .ask(move |c| {
                let done = c.follow(&url, given, now())?;
                Ok((c.picture(done.show), done))
            })
            .await?;
        self.fetch_picture(done.0);
        // One from the bin may have waited for some.
        self.fetch_downloads();
        Ok(done.1)
    }

    /// Checks the shows that are due, a few at a time, and is back when the next one is.
    fn look(self: &Rc<Self>) {
        let app = self.clone();
        let on = self
            .player
            .borrow()
            .track()
            .map(|t| (t.show, t.episode.clone()));
        glib::spawn_future_local(async move {
            let due = app.shelf.ask(move |c| {
                if clock_is_right() {
                    c.tidy(now(), on.as_ref());
                }
                c.due(now())
            });
            let Ok((due, next)) = due.await else {
                return;
            };
            let mut checking = app.checking.borrow_mut();
            for check in due {
                if checking.len() < AT_ONCE && checking.insert(check.show) {
                    glib::spawn_future_local(app.clone().check(check));
                }
            }
            if checking.is_empty()
                && let Some(next) = next
            {
                let wait = (next - now()).clamp(1, i64::from(u32::MAX)) as u32;
                app.later(&app.next_check, wait, Inner::look);
            }
        });
    }

    async fn check(self: Rc<Self>, check: Check) {
        let show = check.show;
        let got = fetch(feed(&check.url, check.headers)).await;
        let kept = if matches!(got, Err(Fault::Offline)) {
            Err(OFFLINE.to_owned())
        } else {
            let given = match got {
                Ok(got) => read_feed(got).await,
                Err(_) => None,
            };
            let keep = move |c: &mut PodcastsCore| {
                let any = given.is_some();
                c.answered(show, given, now())?;
                Ok(c.picture(show).filter(|_| any))
            };
            self.shelf.ask(keep).await
        };
        self.checking.borrow_mut().remove(&show);
        match kept {
            Ok(picture) => {
                self.fetch_picture(picture);
                self.look();
            }
            // Still due: at once would be again and again.
            Err(_) => self.later(&self.next_check, AGAIN, Inner::look),
        }
    }

    /// One at a time: a picture takes a lot of memory while it is made small.
    fn fetch_picture(self: &Rc<Self>, picture: Option<Picture>) {
        let Some(picture) = picture else { return };
        let mut waiting = self.pictures.borrow_mut();
        if waiting.contains(&picture) {
            return;
        }
        waiting.push_back(picture);
        if waiting.len() > 1 {
            return;
        }
        drop(waiting);
        let app = self.clone();
        glib::spawn_future_local(async move {
            while let Some(picture) = app.next_picture() {
                let got = fetch(Ask {
                    url: secure(&picture.url),
                    headers: Vec::new(),
                    max_bytes: MAX_PICTURE,
                    timeout: PATIENCE,
                })
                .await;
                // Another time it is no better.
                let for_good = match &got {
                    Ok(got) => !matches!(got.status, 408 | 429 | 500..),
                    Err(fault) => matches!(fault, Fault::TooBig | Fault::Refused),
                };
                let small = match got {
                    Ok(got) if got.status == 200 => {
                        let small = gio::spawn_blocking(move || art::shrink(&got.body));
                        small.await.ok().flatten()
                    }
                    _ => None,
                };
                let kept = app.shelf.ask(move |c| match small {
                    Some(small) => c.keep_picture(&picture, &small),
                    None if for_good => {
                        c.no_picture(&picture);
                        Ok(())
                    }
                    None => Ok(()),
                });
                if let Err(e) = kept.await {
                    eprintln!("pikko-app: Podcasts can't keep a picture: {e}");
                }
                app.pictures.borrow_mut().pop_front();
            }
        });
    }

    fn next_picture(&self) -> Option<Picture> {
        self.pictures.borrow().front().cloned()
    }

    // Downloads

    fn download_of(&self, w: &Wanted) -> PodcastsDownload {
        let downloads = self.downloads.borrow();
        let known = downloads.iter().find(|d| w.is(d.show, &d.episode));
        known.cloned().unwrap_or_else(|| {
            let held = is_metered() && !self.is_asked(w.show, &w.episode);
            PodcastsDownload {
                show: w.show,
                episode: w.episode.clone(),
                on: false,
                done: 0,
                size: None,
                problem: held.then(|| MAY_COST.to_owned()),
                held,
            }
        })
    }

    fn is_asked(&self, show: Uuid, episode: &str) -> bool {
        let anyway = self.anyway.borrow();
        anyway.iter().any(|(s, e)| *s == show && e == episode)
    }

    /// The computer is on another connection, or on none.
    fn connected(self: &Rc<Self>, online: bool) {
        if is_metered() {
            self.let_go(|d| d.on && !self.is_asked(d.show, &d.episode));
        } else {
            self.anyway.borrow_mut().clear();
        }
        if online {
            self.look();
            self.fetch_stopped();
        }
        self.tell();
    }

    fn fetch_downloads(self: &Rc<Self>) {
        self.queued.set(true);
        let mut fetching = self.fetching.borrow_mut();
        if fetching.is_some() {
            return;
        }
        let app = self.clone();
        *fetching = Some(glib::spawn_future_local(async move {
            while app.queued.replace(false) {
                while let Some(order) = app.next_order().await {
                    app.fetch_download(order).await;
                }
            }
            app.fetching.take();
        }));
    }

    /// The next in the queue that hasn't stopped and needn't wait. None while one waits for the
    /// internet.
    async fn next_order(&self) -> Option<Order> {
        let stopped = self.downloads.borrow().clone();
        let mut why = stopped.iter().filter_map(|d| d.problem.as_deref());
        if why.any(|p| p == NO_INTERNET) {
            return None;
        }
        let asked = is_metered().then(|| self.anyway.borrow().clone());
        let next = self.shelf.ask(move |c| {
            let may = |w: &Wanted| {
                let asked = asked.as_ref();
                asked.is_none_or(|a| a.contains(&(w.show, w.episode.clone())))
            };
            let on = |w: &Wanted| may(w) && !stopped.iter().any(|d| w.is(d.show, &d.episode));
            Ok(c.next_download(on))
        });
        next.await.ok().flatten()
    }

    async fn fetch_download(self: &Rc<Self>, order: Order) {
        let w = &order.wanted;
        let mut download = self.download_of(w);
        download.on = true;
        self.downloads.borrow_mut().push(download);
        self.tell();
        let what = Save {
            url: &order.url,
            file: &order.part,
            tag: w.tag.clone(),
            max_bytes: order.most,
            patience: PATIENCE,
        };
        let told = Cell::new(None);
        let done = pikko_fetch::save(what, |s| self.saved(&order, s, &told)).await;
        let done = match done {
            Ok(_) => {
                let order = order.clone();
                self.shelf.ask(move |c| c.arrived(&order, now())).await
            }
            Err(e) => {
                let e = match e {
                    NotSaved::Fault(fault) => NotSaved::Fault(really(fault, is_online())),
                    e => e,
                };
                Err(why_not(e, order.most))
            }
        };
        let mut downloads = self.downloads.borrow_mut();
        match done {
            Ok(file) => {
                downloads.retain(|d| !w.is(d.show, &d.episode));
                self.has_file(w.show, &w.episode, Some(file));
            }
            Err(why) => {
                let here = downloads.iter_mut().find(|d| w.is(d.show, &d.episode));
                if let Some(d) = here {
                    d.on = false;
                    d.problem = Some(why);
                    if is_for_now(d) {
                        self.later(&self.fetch_again, AGAIN, Inner::fetch_stopped);
                    }
                }
            }
        }
        drop(downloads);
        self.tell();
    }

    /// Hears how far a download is.
    fn saved(&self, order: &Order, s: &Saved, told: &Cell<Option<Instant>>) {
        let w = &order.wanted;
        if told.get().is_none() {
            let (order, tag) = (order.clone(), s.tag.clone());
            drop(self.shelf.ask(move |c| {
                c.tagged(&order, tag);
                Ok(())
            }));
        }
        let mut downloads = self.downloads.borrow_mut();
        let here = downloads.iter_mut().find(|d| w.is(d.show, &d.episode));
        let Some(d) = here else { return };
        (d.done, d.size) = (s.bytes, s.size);
        if told.get().is_none_or(|t| t.elapsed() >= TELL) {
            told.set(Some(Instant::now()));
            self.emit(|| PodcastsEvent::PodcastsDownload(d.clone()));
        }
    }

    /// Goes on with what stopped for a while.
    fn fetch_stopped(self: &Rc<Self>) {
        self.downloads.borrow_mut().retain(|d| !is_for_now(d));
        self.fetch_downloads();
    }

    /// Stops the download that is on, or about to be, and forgets why others stopped, where `f`
    /// holds.
    fn let_go(&self, f: impl Fn(&PodcastsDownload) -> bool) {
        let mut downloads = self.downloads.borrow_mut();
        if downloads.iter().find(|d| d.on).is_none_or(&f)
            && let Some(fetching) = self.fetching.take()
        {
            fetching.abort();
        }
        downloads.retain(|d| !f(d));
    }

    fn has_file(&self, show: Uuid, episode: &str, file: Option<PathBuf>) {
        let mut player = self.player.borrow_mut();
        if player.is_on(show, episode) {
            player.has_file(file);
        }
    }

    // The player

    /// Makes the player, the first time.
    async fn sound(self: &Rc<Self>) -> Result<(), String> {
        let made = self.keys.get_or_try_init(|| async {
            let sink = match std::env::var("PIKKO_MUSIC_SINK").as_deref() {
                Ok("fake") => Sink::Fake,
                _ => Sink::Auto,
            };
            let engine = gio::spawn_blocking(move || Engine::new(sink)).await;
            let engine = Arc::new(engine.map_err(|_| NO_SOUND)?);
            self.hear(engine.events(), |app, event, _| {
                if let EngineEvent::Source(run, what) = event {
                    let place = app.player.borrow_mut().hear(run, what);
                    app.keep(place);
                    app.settled();
                }
            });
            let (presses, pressed) = async_channel::unbounded();
            self.hear(pressed, |app, press, _| app.press(press));
            let shown = NowPlaying {
                status: Status::Stopped,
                track: None,
                position_s: 0,
            };
            self.player.borrow_mut().plug(engine.clone());
            Ok::<_, &str>(Arc::new(Keys {
                engine,
                shown: Mutex::new((shown, 100)),
                presses,
            }))
        });
        let keys = made.await?.clone();
        if self.bus.borrow().is_none() {
            // Without the bus only the media keys are missing.
            match mpris::serve_as(keys, BUS).await {
                Ok(bus) => drop(self.bus.replace(Some(bus))),
                Err(e) => eprintln!("pikko-app: Podcasts has no media keys: {e}"),
            }
        }
        Ok(())
    }

    async fn play(self: &Rc<Self>, show: Uuid, episode: String) -> Result<(), String> {
        self.sound().await?;
        if self.player.borrow().is_on(show, &episode) {
            self.press(Press::Play);
            return Ok(());
        }
        let track = self.shelf.ask(move |c| c.track(show, &episode)).await?;
        let before = self.player.borrow_mut().start(track);
        self.keep(before);
        // It isn't new any more.
        let place = self.player.borrow().place();
        self.keep(place);
        self.settled();
        Ok(())
    }

    fn press(self: &Rc<Self>, press: Press) {
        let mut player = self.player.borrow_mut();
        let plays = player.play().is_some_and(|p| p != PodcastsPlay::Paused);
        match press {
            Press::Play => player.resume(),
            Press::Turn if !plays => player.resume(),
            Press::Pause | Press::Turn => {
                let place = player.pause();
                self.keep(place);
            }
            Press::Skip(by) => {
                let place = player.skip(by);
                self.note(place);
            }
            Press::Go(to) => {
                let place = player.go(to);
                self.note(place);
            }
            Press::Speed(percent) => {
                if let Some(speed) = player.set_speed(percent) {
                    drop(self.shelf.ask(move |c| {
                        c.set_speed(speed);
                        Ok(())
                    }));
                }
            }
        }
        drop(player);
        self.settled();
    }

    /// Keeps a place with its show. Should that fail, the player says so.
    fn keep(self: &Rc<Self>, place: Option<Place>) {
        let Some(place) = place else { return };
        let kept = self.shelf.ask(move |c| c.keep_place(&place));
        let app = self.clone();
        glib::spawn_future_local(async move {
            if let Err(why) = kept.await {
                app.player.borrow_mut().say(why);
                app.tell();
            }
        });
    }

    fn note(&self, place: Option<Place>) {
        if let Some(place) = place {
            drop(self.shelf.ask(move |c| {
                c.note_place(&place);
                Ok(())
            }));
        }
    }

    /// After every change to the player.
    fn settled(self: &Rc<Self>) {
        let play = self.player.borrow().play();
        if play.is_some_and(|p| p != PodcastsPlay::Paused) {
            self.rest.stop();
            if !self.note.is_set() {
                self.note_again();
            }
        } else {
            self.note.stop();
            if !self.rest.is_set() {
                self.later(&self.rest, REST, |app| app.player.borrow_mut().rest());
            }
        }
        self.show_keys();
        self.tell();
    }

    fn note_again(self: &Rc<Self>) {
        self.later(&self.note, NOTE, |app| {
            let place = app.player.borrow().place();
            app.note(place);
            app.note_again();
        });
    }

    fn show_keys(&self) {
        let Some(keys) = self.keys.get() else { return };
        let player = self.player.borrow();
        let now = NowPlaying {
            status: match player.play() {
                None => Status::Stopped,
                Some(PodcastsPlay::Paused) => Status::Paused,
                Some(_) => Status::Playing,
            },
            track: player.track().map(shown),
            position_s: player.at(),
        };
        *keys.shown() = (now, player.speed().into());
        if let Some(bus) = &*self.bus.borrow() {
            bus.changed();
        }
    }

    fn sleep_after(self: &Rc<Self>, minutes: u8) {
        self.sleep.stop();
        let seconds = u32::from(minutes) * 60;
        self.sleep_at.set(None);
        if seconds > 0 {
            let at = Instant::now() + Duration::from_secs(seconds.into());
            self.sleep_at.set(Some(at));
            self.later(&self.sleep, seconds, |app| {
                app.sleep_at.set(None);
                app.press(Press::Pause);
            });
        }
        self.tell();
    }
}

fn shown(t: &Track) -> Shown {
    let mut id = DefaultHasher::new();
    (t.show, &t.episode).hash(&mut id);
    Shown {
        id: (id.finish() >> 1) as i64,
        rel_path: String::new(),
        title: t.title.clone(),
        artist: t.show_name.clone(),
        album: t.show_name.clone(),
        genre: String::new(),
        year: None,
        bpm: None,
        duration_s: t.length.unwrap_or(0),
        added_unix: 0,
        plays: 0,
    }
}

#[async_trait(?Send)]
impl AppBackend for PodcastsApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let app = &self.0;
        app.ready().await?;
        match call {
            AppCall::PodcastsState => {
                let mut windows = app.windows.borrow_mut();
                windows.retain(|(id, _)| *id != ctx.win_id);
                windows.push((ctx.win_id, ctx.window.clone()));
                drop(windows);
                app.look();
                app.fetch_downloads();
                return to_value(&app.view());
            }
            AppCall::PodcastsFollow { address } => return to_value(&app.follow(&address).await?),
            AppCall::PodcastsImport => {
                let Some(file) = pick::pick_file(PickKind::Any).await else {
                    return Ok(Value::Null);
                };
                let done = app.shelf.ask(move |c| {
                    let list = read_list(&file).ok_or(NOT_READ)?;
                    c.import(&list, now())
                });
                let done = done.await?;
                app.look();
                return to_value(&done);
            }
            AppCall::PodcastsExport => {
                let Some(file) = pick::save_file("Podcasts.opml").await else {
                    return Ok(Value::Null);
                };
                app.shelf.ask(move |c| c.export(&file)).await?;
                return Ok(Value::Bool(true));
            }
            AppCall::PodcastsUnfollow { show } => {
                let on = app.player.borrow().track().is_some_and(|t| t.show == show);
                if on {
                    let place = app.player.borrow_mut().leave();
                    app.keep(place);
                    app.settled();
                }
                app.let_go(|d| d.show == show);
                let gone = app.shelf.ask(move |c| c.unfollow(show)).await;
                app.fetch_downloads();
                gone?;
            }
            AppCall::PodcastsRestore { show } => {
                app.shelf.ask(move |c| c.restore(show)).await?;
                app.fetch_downloads();
            }
            AppCall::PodcastsList { which, many } => {
                return to_value(&app.shelf.ask(move |c| c.list(&which, many)).await?);
            }
            AppCall::PodcastsAbout { show, episode } => {
                let about = app.shelf.ask(move |c| c.about(show, &episode));
                return Ok(Value::String(about.await?));
            }
            AppCall::PodcastsClearNew => app.shelf.ask(|c| c.clear_new()).await?,
            AppCall::PodcastsPlay { show, episode } => app.play(show, episode).await?,
            AppCall::PodcastsPause => app.press(Press::Pause),
            AppCall::PodcastsResume => {
                app.sound().await?;
                app.press(Press::Play);
            }
            AppCall::PodcastsSkip { seconds } => app.press(Press::Skip(seconds)),
            AppCall::PodcastsSeek { seconds } => app.press(Press::Go(seconds)),
            AppCall::PodcastsSpeed { percent } => app.press(Press::Speed(percent.into())),
            AppCall::PodcastsSleep { minutes } => app.sleep_after(minutes),
            AppCall::PodcastsSetPlayed {
                show,
                episode,
                played,
            } => {
                if app.player.borrow().is_on(show, &episode) {
                    app.player.borrow_mut().leave();
                    app.settled();
                }
                let marked = app.shelf.ask(move |c| c.set_played(show, &episode, played));
                marked.await?;
            }
            AppCall::PodcastsDownload { show, episode } => {
                app.let_go(|d| !d.on && d.show == show && d.episode == episode);
                if is_metered() {
                    app.anyway.borrow_mut().insert((show, episode.clone()));
                }
                let wanted = app.shelf.ask(move |c| c.want(show, &episode)).await;
                app.fetch_stopped();
                app.tell();
                wanted?;
            }
            AppCall::PodcastsRemoveDownload { show, episode } => {
                app.let_go(|d| d.show == show && d.episode == episode);
                app.anyway.borrow_mut().remove(&(show, episode.clone()));
                let e = episode.clone();
                let gone = app.shelf.ask(move |c| c.remove_download(show, &e)).await;
                app.has_file(show, &episode, None);
                app.tell();
                app.fetch_downloads();
                gone?;
            }
            AppCall::PodcastsKeepDays { days } => {
                app.shelf.ask(move |c| c.set_keep_days(days)).await?;
            }
            _ => return Err(NOT_ALLOWED.to_owned()),
        }
        Ok(Value::Null)
    }

    /// `podcasts/art/<show>-<number>.jpg`: a show's picture, made small.
    fn dynamic(&self) -> Option<Dynamic> {
        let art = self.0.art.clone();
        Some(Rc::new(move |key: &str| {
            let name = key.strip_prefix("podcasts/art/");
            let bytes = std::fs::read(art.join(name.filter(|n| is_picture(n))?)).ok()?;
            Some((glib::Bytes::from_owned(bytes), "image/jpeg".to_owned()))
        }))
    }

    /// The last window closes: the program ends when the place is kept.
    fn flush(&self, closing_last: bool) {
        if closing_last {
            self.0.let_go(|_| true);
            let place = self.0.player.borrow_mut().leave();
            self.0.keep(place);
            self.0.shelf.hold_until_done();
        }
    }
}

#[cfg(test)]
mod tests;
