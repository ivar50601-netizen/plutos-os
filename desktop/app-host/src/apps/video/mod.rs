//! The Video player: the film plays in this process, and the page over it is only the controls.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::{AppCall, VideoEvent, VideoStatus, VideoView};
use pikko_apps_core::private;
use pikko_apps_core::video::Trouble;
use serde_json::{Value, json};

use crate::apps::viewer::launched_path;
use crate::backend::{AppBackend, AppCtx, TokenTarget};
use crate::pick::{PickKind, pick_file};
use crate::top::{follow_contrast, tell_contrast};
use crate::window::WindowHandle;

mod engine;
mod player;
mod remote;
mod stage;

use engine::GstEngine;
use player::{VideoCore, look, read_track};
use remote::{Ask, Remote};
use stage::Stage;

/// How often the page and the media controls hear how far the film is.
const TICK: Duration = Duration::from_millis(500);
/// Every so many ticks the place is saved: a computer can lose its power.
const TICKS_A_SAVE: u32 = 120;
/// Opens the App store on a player for what this one can't play.
const STORE: [&str; 4] = [
    "/usr/bin/pikko-app",
    "store",
    "--detail",
    "flatpak:org.videolan.VLC",
];
const NOT_MINE: &str = "That isn't something the Video player does.";
const NO_STORE: &str = "I couldn't open the App store. Open it yourself and look for VLC.";

pub struct VideoApp(Rc<Inner>);

struct Inner {
    core: RefCell<VideoCore<GstEngine>>,
    stage: Rc<Stage>,
    window: glib::WeakRef<gtk4::ApplicationWindow>,
    page: RefCell<Option<WindowHandle>>,
    /// The page has asked how things stand, so the film it was opened with is on.
    started: Cell<bool>,
    /// Counts what was chosen: only the newest file opens.
    chosen: Cell<u64>,
    told: RefCell<Option<VideoView>>,
    contrast: RefCell<Option<gio::Settings>>,
    ticks: RefCell<Option<glib::SourceId>>,
    next_line: RefCell<Option<glib::SourceId>>,
    awake: Cell<Option<u32>>,
    remote: Remote,
    ask: Rc<dyn Fn(Ask)>,
}

impl VideoApp {
    pub fn new() -> VideoApp {
        let xdg = std::env::var("XDG_STATE_HOME").ok();
        let places = private::state_file(xdg.as_deref(), &glib::home_dir(), "video.json");
        VideoApp(Rc::new_cyclic(|me: &Weak<Inner>| {
            let stage = Stage::new();
            let (picture, heard, asked) = (stage.clone(), me.clone(), me.clone());
            let engine = GstEngine::new(
                move |p| picture.show(p),
                move |what| {
                    if let Some(me) = heard.upgrade() {
                        me.act(|core| core.heard(what));
                    }
                },
            );
            Inner {
                core: RefCell::new(VideoCore::new(engine, places)),
                stage,
                window: glib::WeakRef::new(),
                page: RefCell::default(),
                started: Cell::new(false),
                chosen: Cell::new(0),
                told: RefCell::default(),
                contrast: RefCell::default(),
                ticks: RefCell::default(),
                next_line: RefCell::default(),
                awake: Cell::new(None),
                remote: Remote::default(),
                ask: Rc::new(move |what| {
                    if let Some(me) = asked.upgrade() {
                        me.asked(what);
                    }
                }),
            }
        }))
    }
}

impl Inner {
    /// Changes the player, then tells everyone who shows it.
    fn act(self: &Rc<Self>, change: impl FnOnce(&mut VideoCore<GstEngine>)) {
        change(&mut self.core.borrow_mut());
        self.write();
        self.tell(false);
    }

    fn seek(self: &Rc<Self>, at: u64) {
        self.core.borrow_mut().seek(at);
        self.tell(true);
    }

    fn tell(self: &Rc<Self>, jumped: bool) {
        let view = self.core.borrow().view();
        self.show_line();
        let before = self.told.replace(Some(view.clone()));
        let moved = before.as_ref().is_some_and(|b| b.at != view.at);
        let same = before.is_some_and(|b| VideoView { at: view.at, ..b } == view);
        if same && !moved && !jumped {
            return;
        }
        if view.status != VideoStatus::Empty {
            self.remote.tell(&view, jumped, &self.ask);
        }
        if same {
            self.emit(&VideoEvent::VideoAt { at: view.at });
            return;
        }
        let playing = view.status == VideoStatus::Playing;
        self.keep_awake(playing);
        self.keep_time(playing);
        if let Some(w) = self.window.upgrade()
            && !view.name.is_empty()
        {
            w.set_title(Some(&view.name));
        }
        self.emit(&VideoEvent::Video(view));
        if self
            .page
            .borrow()
            .as_ref()
            .is_some_and(WindowHandle::has_page)
        {
            self.core.borrow_mut().shown();
        }
    }

    /// The page is there, for the first time or again.
    fn meet(&self, page: &WindowHandle) {
        *self.page.borrow_mut() = Some(page.clone());
        let mut contrast = self.contrast.borrow_mut();
        if contrast.is_none()
            && let Some(window) = self.window.upgrade()
        {
            *contrast = follow_contrast(&window, page.clone());
        }
        tell_contrast(contrast.as_ref(), page);
    }

    fn emit(&self, event: &VideoEvent) {
        if let Some(page) = self.page.borrow().as_ref() {
            page.emit(&json!(event).to_string());
        }
    }

    /// The subtitle for now, and a timer for the next one.
    fn show_line(self: &Rc<Self>) {
        if let Some(timer) = self.next_line.take() {
            timer.remove();
        }
        let core = self.core.borrow();
        let (line, next) = core.line();
        self.stage.say(line);
        // One further off than that comes up at a later tick.
        if let Some(wait) = next.filter(|w| *w < TICK * 2) {
            let me = Rc::downgrade(self);
            let timer = glib::timeout_add_local_once(wait, move || {
                if let Some(me) = me.upgrade() {
                    me.next_line.take();
                    me.show_line();
                }
            });
            self.next_line.replace(Some(timer));
        }
    }

    fn keep_awake(&self, on: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(app) = window.application() else {
            return;
        };
        match (on, self.awake.take()) {
            (true, None) => {
                let why = Some("A video is playing");
                let idle = gtk4::ApplicationInhibitFlags::IDLE;
                self.awake.set(Some(app.inhibit(Some(&window), idle, why)));
            }
            (true, held) => self.awake.set(held),
            (false, Some(held)) => app.uninhibit(held),
            (false, None) => {}
        }
    }

    fn keep_time(self: &Rc<Self>, on: bool) {
        if !on {
            if let Some(timer) = self.ticks.take() {
                timer.remove();
            }
            return;
        }
        if self.ticks.borrow().is_some() {
            return;
        }
        let me = Rc::downgrade(self);
        let mut n = 0;
        let timer = glib::timeout_add_local(TICK, move || {
            let Some(me) = me.upgrade() else {
                return glib::ControlFlow::Break;
            };
            n += 1;
            if n % TICKS_A_SAVE == 0 {
                me.act(VideoCore::save);
            } else {
                me.tell(false);
            }
            glib::ControlFlow::Continue
        });
        self.ticks.replace(Some(timer));
    }

    /// Writes the places, if they changed, without holding up the picture.
    fn write(self: &Rc<Self>) {
        let Some(list) = self.core.borrow_mut().take_list() else {
            return;
        };
        let shelf = self.core.borrow().shelf.clone();
        let me = self.clone();
        glib::spawn_future_local(async move {
            let kept = gio::spawn_blocking(move || shelf.write(list)).await;
            if !matches!(kept, Ok(Ok(()))) {
                me.act(VideoCore::not_kept);
            }
        });
    }

    fn open(self: &Rc<Self>, file: PathBuf) {
        self.started.set(true);
        let n = self.chosen.get() + 1;
        self.chosen.set(n);
        self.act(|core| core.opening(&file));
        let languages: Vec<String> = glib::language_names()
            .iter()
            .map(|l| l.to_string())
            .collect();
        let me = self.clone();
        glib::spawn_future_local(async move {
            let looked = gio::spawn_blocking(move || look(&file, &languages)).await;
            if me.chosen.get() == n {
                me.act(|core| core.start(looked.unwrap_or(Err(Trouble::Stopped))));
            }
        });
    }

    fn open_first(self: &Rc<Self>, targets: &[TokenTarget]) {
        if targets.is_empty() {
            return;
        }
        match launched_path(targets) {
            Ok(file) => self.open(file),
            // An address on the web, for one: nothing is fetched.
            Err(_) => self.act(|core| {
                core.opening(&PathBuf::new());
                core.start(Err(Trouble::NotAFile));
            }),
        }
    }

    async fn show_track(self: &Rc<Self>, track: Option<u8>) -> Result<(), String> {
        let chosen = self.core.borrow_mut().choose(track)?;
        let Some((track, (choice, file))) = track.zip(chosen) else {
            self.tell(false);
            return Ok(());
        };
        let lines = gio::spawn_blocking(move || read_track(&file)).await;
        let mut done = Ok(());
        self.act(|core| done = core.read(choice, track, lines.ok().flatten()));
        done
    }

    fn full_screen(&self, on: bool) {
        if let Some(w) = self.window.upgrade() {
            if on { w.fullscreen() } else { w.unfullscreen() }
        }
    }

    fn asked(self: &Rc<Self>, what: Ask) {
        match what {
            Ask::Play(on) => self.act(|core| core.play(on)),
            Ask::PlayOrPause => self.act(|core| {
                let playing = core.view().status == VideoStatus::Playing;
                core.play(!playing);
            }),
            Ask::Skip(by) => {
                let at = self.core.borrow().view().at;
                self.seek(at.saturating_add_signed(by));
            }
            Ask::To(at) => self.seek(at),
            Ask::Volume(percent) => self.act(|core| core.volume(percent)),
            Ask::Speed(percent) => self.act(|core| core.speed(percent)),
            Ask::FullScreen(on) => self.full_screen(on),
            Ask::Show => {
                if let Some(w) = self.window.upgrade() {
                    w.present();
                }
            }
        }
    }
}

#[async_trait(?Send)]
impl AppBackend for VideoApp {
    fn stage(&self, window: &gtk4::ApplicationWindow) -> Option<gtk4::Widget> {
        self.0.window.set(Some(window));
        let me = Rc::downgrade(&self.0);
        window.connect_fullscreened_notify(move |w| {
            if let Some(me) = me.upgrade() {
                me.act(|core| core.full_screen(w.is_fullscreen()));
            }
        });
        Some(self.0.stage.widget())
    }

    fn relaunch(&self, targets: &[TokenTarget]) {
        self.0.open_first(targets);
    }

    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let me = &self.0;
        match call {
            AppCall::VideoState => {
                me.meet(&ctx.window);
                if !me.started.replace(true) {
                    me.open_first(&ctx.launch);
                }
                let view = json!(me.core.borrow().view());
                me.core.borrow_mut().shown();
                return Ok(view);
            }
            AppCall::VideoOpen => {
                if let Some(file) = pick_file(PickKind::Video).await {
                    me.open(file);
                }
            }
            AppCall::VideoPlay { on } => me.asked(Ask::Play(on)),
            AppCall::VideoSeek { at } => me.seek(at),
            AppCall::VideoVolume { percent } => me.asked(Ask::Volume(percent)),
            AppCall::VideoMute { on } => me.act(|core| core.mute(on)),
            AppCall::VideoSpeed { percent } => me.asked(Ask::Speed(percent)),
            AppCall::VideoFullScreen { on } => me.full_screen(on),
            AppCall::VideoSubtitles { track } => me.show_track(track).await?,
            AppCall::VideoControls { covers } => me.stage.cover(covers),
            AppCall::VideoGetPlayer => {
                let none = gio::SubprocessFlags::NONE;
                gio::Subprocess::newv(&STORE.map(OsStr::new), none).map_err(|_| NO_STORE)?;
            }
            _ => return Err(NOT_MINE.to_owned()),
        }
        Ok(Value::Null)
    }

    fn flush(&self, closing_last: bool) {
        if closing_last {
            self.0.core.borrow_mut().close();
        } else {
            self.0.act(VideoCore::save);
        }
    }
}
