//! Voice recorder's backend: [`RecorderCore`] does the work, on a thread of its own.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
use std::thread;

use async_trait::async_trait;
use chrono::{Local, NaiveDateTime};
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::{
    AppCall, RecorderDeletedReply, RecorderEvent, RecorderItem, RecorderMic, RecorderNow,
    RecorderPlaying, RecorderView,
};
use pikko_apps_common::notify::banner;
use pikko_apps_core::private;
use pikko_apps_core::recorder::{
    FOLDER, Finished, GONE, KEPT_FILE, Microphone, Recordings, microphones, pick,
};
use pikko_recorder::{Heard, NoSound, NotWritten, Played, Player, Tape};
use pikko_settings::SoundPort;
use pikko_settings::backend::sound_sys::PipeWire;
use serde_json::{Value, json};

use super::files::trash::{GioTrash, RestoreError, TrashError, TrashStore};
use crate::backend::{AppBackend, AppCtx};
use crate::window::WindowHandle;

#[cfg(test)]
mod tests;

const NO_MIC: &str = "No microphone was found. Connect one, then try again.";
const MIC_FAILED: &str = "The microphone didn't start. Check that it is connected, or choose another one, then try again.";
const MIC_UNPLUGGED: &str = "That microphone isn't connected any more. Choose another one.";
const MIC_GONE: &str = "The microphone stopped working, so the recording is paused. Connect it again or choose another one, then press Resume.";
const ASLEEP: &str =
    "The computer went to sleep, so the recording is paused. Press Resume to go on.";
const MIC_NOT_KEPT: &str =
    "This microphone is used now, but your choice couldn't be saved for next time.";
const DISK_FULL: &str = "The disk is full, so the recording stopped. What was recorded until then is saved. Free up some space before you record again.";
const DISK_FULL_AT_ONCE: &str =
    "The disk is full, so nothing was recorded. Free up some space, then try again.";
const CUT_SHORT: &str = "The recording couldn't be written to the disk, so it stopped. What was recorded until then is saved.";
const NOTHING_HEARD: &str = "Nothing was recorded. Try again, or choose another microphone.";
const FILE_WENT: &str =
    "The file was moved or deleted while it was recorded. Look for it in Files, also in the Bin.";
const CANT_SAVE: &str = "I can't save in your Recordings folder. Check in Files that it can be changed, then try again.";
const CANT_LOOK: &str =
    "I can't open your Recordings folder, so this list may be old. Check the folder in Files.";
const CANT_PLAY: &str = "That recording can't be played. Its file may be damaged.";
const HEARS_ITSELF: &str = "Pause or stop the recording first. The microphone would hear this one.";
const NO_BIN: &str = "This recording is in a place that has no Bin, so it stays where it is. You can delete it in Files.";
const CANT_DELETE: &str = "It couldn't be moved to the Bin, so it is still here. Try again.";
const NOTHING_DELETED: &str = "There is nothing to bring back.";
const NAME_TAKEN: &str =
    "There is a recording with that name already. The deleted one is still in the Bin.";
const NOT_IN_BIN: &str = "It isn't in the Bin any more.";
const CANT_RESTORE: &str = "It couldn't be brought back. It is still in the Bin, in Files.";
const STOPPED: &str = "Voice recorder stopped working. Close it, then open it again.";

/// What records and plays: a [`Studio`], or a stand-in in the tests.
trait Sound {
    fn record(&mut self, file: File, mic: Option<&str>) -> Result<(), NoSound>;
    fn pause(&mut self);
    fn resume(&mut self, mic: Option<&str>) -> Result<(), NoSound>;
    fn recorded_ms(&self) -> u64;
    fn finish(&mut self) -> Result<(), NotWritten>;
    fn play(&mut self, file: &Path, from: u32) -> Result<(), NoSound>;
    fn stop_playing(&mut self);
}

struct Studio {
    tape: Option<Tape>,
    /// Made when something is played for the first time.
    player: Option<Player>,
    to: mpsc::Sender<Ask>,
}

impl Sound for Studio {
    fn record(&mut self, file: File, mic: Option<&str>) -> Result<(), NoSound> {
        let to = self.to.clone();
        let tell = Arc::new(move |heard| {
            let _ = to.send(Ask::Heard(heard));
        });
        self.tape = Some(Tape::start(file, mic, tell)?);
        Ok(())
    }

    fn pause(&mut self) {
        if let Some(tape) = &mut self.tape {
            tape.pause();
        }
    }

    fn resume(&mut self, mic: Option<&str>) -> Result<(), NoSound> {
        match &mut self.tape {
            Some(tape) => tape.resume(mic),
            None => Err(NoSound("nothing is recorded".into())),
        }
    }

    fn recorded_ms(&self) -> u64 {
        self.tape.as_ref().map_or(0, Tape::ms)
    }

    fn finish(&mut self) -> Result<(), NotWritten> {
        self.tape.take().map_or(Ok(()), Tape::finish)
    }

    fn play(&mut self, file: &Path, from: u32) -> Result<(), NoSound> {
        if self.player.is_none() {
            let to = self.to.clone();
            self.player = Some(Player::new(move |played| {
                let _ = to.send(Ask::Played(played));
            })?);
        }
        if let Some(player) = &self.player {
            player.play(file, from);
        }
        Ok(())
    }

    fn stop_playing(&mut self) {
        if let Some(player) = &self.player {
            player.stop();
        }
    }
}

struct RecorderCore<S> {
    all: Recordings,
    sound: S,
    now: RecorderNow,
    /// `None` while it isn't known which there are.
    mics: Option<Vec<Microphone>>,
    playing: Option<RecorderPlaying>,
    problem: Option<&'static str>,
}

impl<S: Sound> RecorderCore<S> {
    fn new(all: Recordings, sound: S) -> RecorderCore<S> {
        RecorderCore {
            all,
            sound,
            now: RecorderNow::Idle,
            mics: None,
            playing: None,
            problem: None,
        }
    }

    fn view(&self) -> RecorderView {
        let list = self.all.list().iter().map(|r| RecorderItem {
            id: r.id,
            name: r.name.clone(),
            ms: r.ms,
            made: r.made,
            rescued: r.rescued,
        });
        let mic = |m: &Microphone| RecorderMic {
            id: m.id,
            name: m.name.clone(),
        };
        RecorderView {
            now: self.now,
            ms: self.sound.recorded_ms(),
            mics: self.mics.as_ref().map(|all| all.iter().map(mic).collect()),
            mic: self.mic().map(|m| m.id),
            list: list.collect(),
            playing: self.playing,
            problem: self.problem.map(str::to_owned),
        }
    }

    fn handle(&mut self, call: AppCall, now: NaiveDateTime) -> Result<(), String> {
        match call {
            AppCall::RecorderState => {
                self.look();
                Ok(())
            }
            AppCall::RecorderChooseMic { mic } => self.choose_mic(mic),
            AppCall::RecorderStart => self.start(now),
            AppCall::RecorderPause => {
                self.pause();
                Ok(())
            }
            AppCall::RecorderResume => self.resume(),
            AppCall::RecorderStop => {
                self.stop();
                Ok(())
            }
            AppCall::RecorderPlay { id, at } => self.play(id, at),
            AppCall::RecorderStopPlaying => {
                self.stop_playing();
                Ok(())
            }
            AppCall::RecorderKeep { id } => self.all.keep(id),
            AppCall::RecorderRename { id, name } => self.all.rename(id, &name),
            _ => Err("That isn't something Voice recorder does.".into()),
        }
    }

    fn look(&mut self) {
        if self.all.look().is_err() {
            self.problem = Some(CANT_LOOK);
        } else if self.problem == Some(CANT_LOOK) {
            self.problem = None;
        }
        self.all.measure();
    }

    fn mic(&self) -> Option<&Microphone> {
        pick(self.mics.as_deref()?, self.all.microphone())
    }

    fn choose_mic(&mut self, id: u32) -> Result<(), String> {
        let mic = self.mics.iter().flatten().find(|m| m.id == id);
        let node = mic.ok_or(MIC_UNPLUGGED)?.node.clone();
        let kept = self.all.choose_microphone(&node);
        if self.now == RecorderNow::Recording {
            self.pause();
            self.resume()?;
        }
        kept.map_err(|e| {
            eprintln!("pikko-app: Voice recorder can't keep {KEPT_FILE}: {e}");
            MIC_NOT_KEPT.to_owned()
        })
    }

    /// `Ok(None)` is the computer's own choice, while it isn't known which there are.
    fn mic_to_open(&self) -> Result<Option<String>, String> {
        match (self.mic(), &self.mics) {
            (None, Some(_)) => Err(NO_MIC.into()),
            (mic, _) => Ok(mic.map(|m| m.node.clone())),
        }
    }

    fn start(&mut self, now: NaiveDateTime) -> Result<(), String> {
        if self.now != RecorderNow::Idle {
            return Ok(());
        }
        let mic = self.mic_to_open()?;
        self.stop_playing();
        self.problem = None;
        let file = self.all.begin(now).map_err(|e| match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => DISK_FULL_AT_ONCE,
            _ => CANT_SAVE,
        })?;
        if let Err(e) = self.sound.record(file, mic.as_deref()) {
            self.all.finish();
            return Err(mic_failed(&e));
        }
        self.now = RecorderNow::Recording;
        Ok(())
    }

    fn pause(&mut self) {
        if self.now == RecorderNow::Recording {
            self.sound.pause();
            self.now = RecorderNow::Paused;
        }
    }

    fn interrupt(&mut self, why: &'static str) {
        if self.now == RecorderNow::Recording {
            self.pause();
            self.problem = Some(why);
        }
    }

    fn resume(&mut self) -> Result<(), String> {
        if self.now != RecorderNow::Paused {
            return Ok(());
        }
        let mic = self.mic_to_open()?;
        self.stop_playing();
        self.sound
            .resume(mic.as_deref())
            .map_err(|e| mic_failed(&e))?;
        self.problem = None;
        self.now = RecorderNow::Recording;
        Ok(())
    }

    /// Saves what was recorded. What went wrong with it is the view's `problem`.
    fn stop(&mut self) {
        if self.now == RecorderNow::Idle {
            return;
        }
        let written = self.sound.finish();
        self.now = RecorderNow::Idle;
        let saved = self.all.finish();
        self.all.measure();
        self.problem = match (saved, written) {
            (Finished::Saved(_), Ok(())) => None,
            (Finished::Saved(_), Err(NotWritten { disk_full: true })) => Some(DISK_FULL),
            (Finished::Saved(_), Err(_)) => Some(CUT_SHORT),
            (Finished::Empty, Err(NotWritten { disk_full: true })) => Some(DISK_FULL_AT_ONCE),
            (Finished::Empty, _) => Some(NOTHING_HEARD),
            (Finished::Gone, _) => Some(FILE_WENT),
        };
    }

    fn play(&mut self, id: u32, at: u32) -> Result<(), String> {
        if self.now == RecorderNow::Recording {
            return Err(HEARS_ITSELF.into());
        }
        let file = self.all.path_of(id).filter(|file| file.is_file());
        let Some(file) = file else {
            self.look();
            return Err(GONE.into());
        };
        self.problem = None;
        self.sound.play(&file, at).map_err(|e| {
            eprintln!("pikko-app: Voice recorder can't play: {}", e.0);
            CANT_PLAY
        })?;
        self.playing = Some(RecorderPlaying { id, at });
        Ok(())
    }

    fn stop_playing(&mut self) {
        if self.playing.take().is_some() {
            self.sound.stop_playing();
        }
    }

    /// The file of a recording that is about to go to the Bin.
    fn let_go_of(&mut self, id: u32) -> Option<PathBuf> {
        if self.playing.is_some_and(|p| p.id == id) {
            self.stop_playing();
        }
        self.all.path_of(id)
    }

    /// Gives what the page hears at once. Anything else is in the view.
    fn heard(&mut self, heard: Heard) -> Option<RecorderEvent> {
        match (heard, self.now) {
            (Heard::Sound { ms, level }, RecorderNow::Recording) => {
                return Some(RecorderEvent::RecorderSound { ms, level });
            }
            (Heard::MicrophoneGone, RecorderNow::Recording) => {
                self.interrupt(MIC_GONE);
            }
            (Heard::CantWrite, _) => self.stop(),
            _ => {}
        }
        None
    }

    fn played(&mut self, played: Played) -> Option<RecorderEvent> {
        let playing = self.playing.as_mut()?;
        if let Played::At(at) = played {
            playing.at = at;
            return Some(RecorderEvent::RecorderPlayed { at });
        }
        self.playing = None;
        if played == Played::CantPlay {
            self.problem = Some(CANT_PLAY);
        }
        None
    }
}

fn mic_failed(e: &NoSound) -> String {
    eprintln!("pikko-app: the microphone didn't start: {}", e.0);
    MIC_FAILED.into()
}

type Answer = async_channel::Sender<Result<RecorderView, String>>;

enum Ask {
    /// What `pw-dump` says, when it says anything.
    Mics(Option<String>),
    Call(AppCall, Answer),
    LetGoOf(u32, async_channel::Sender<Option<PathBuf>>),
    Heard(Heard),
    Played(Played),
    /// The computer goes to sleep.
    Asleep,
    /// The window closed: save, and be quiet.
    Close(Answer),
    Quit,
}

#[derive(Default)]
struct Shared {
    /// There is a recording that isn't saved yet.
    busy: AtomicBool,
    /// There is a page to see the meter move.
    watched: AtomicBool,
}

/// Runs until [`Ask::Quit`], and then saves.
fn work<S: Sound>(
    mut core: RecorderCore<S>,
    asks: &mpsc::Receiver<Ask>,
    out: &async_channel::Sender<RecorderEvent>,
    shared: &Shared,
) {
    let mut told = None;
    let mut unmeasured = false;
    loop {
        let ask = if unmeasured {
            asks.try_recv()
        } else {
            asks.recv().map_err(mpsc::TryRecvError::from)
        };
        let mut answer = None;
        let moment = match ask {
            Ok(Ask::Quit) | Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => {
                unmeasured = core.all.measure();
                None
            }
            Ok(Ask::Mics(dump)) => {
                core.mics = dump.as_deref().and_then(microphones);
                None
            }
            Ok(Ask::Call(call, to)) => {
                answer = Some((to, core.handle(call, Local::now().naive_local())));
                unmeasured = true;
                None
            }
            Ok(Ask::LetGoOf(id, to)) => {
                let _ = to.try_send(core.let_go_of(id));
                None
            }
            Ok(Ask::Asleep) => {
                core.interrupt(ASLEEP);
                None
            }
            Ok(Ask::Close(to)) => {
                core.stop_playing();
                core.stop();
                answer = Some((to, Ok(())));
                None
            }
            Ok(Ask::Heard(heard)) => core.heard(heard),
            Ok(Ask::Played(played)) => core.played(played),
        };
        if let Some(event) = moment {
            if shared.watched.load(SeqCst) {
                let _ = out.try_send(event);
            }
            continue;
        }
        shared.busy.store(core.now != RecorderNow::Idle, SeqCst);
        let view = core.view();
        if told.as_ref() != Some(&view) {
            let _ = out.try_send(RecorderEvent::Recorder(view.clone()));
            told = Some(view.clone());
        }
        if let Some((to, done)) = answer {
            let _ = to.try_send(done.map(|()| view));
        }
    }
    core.stop();
}

pub struct RecorderApp(Rc<Inner>);

struct Inner {
    to: mpsc::Sender<Ask>,
    worker: RefCell<Option<thread::JoinHandle<()>>>,
    shared: Arc<Shared>,
    port: Rc<dyn SoundPort>,
    bin: Rc<dyn TrashStore>,
    /// The windows whose page has begun, by their numbers.
    windows: RefCell<Vec<(u32, WindowHandle)>>,
    /// What was deleted last: the Bin's name for it, and where it was.
    deleted: RefCell<Option<(String, PathBuf)>>,
    problem: RefCell<Option<String>>,
    /// While it records the computer doesn't go to sleep by itself.
    awake: Cell<Option<u32>>,
    /// The microphone is about to be opened.
    starting: Cell<bool>,
    sleep: RefCell<Option<gio::SignalSubscription>>,
}

struct Starting(Rc<Inner>);

impl Starting {
    fn begin(app: &Rc<Inner>) -> Starting {
        app.starting.set(true);
        Starting(app.clone())
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.0.starting.set(false);
    }
}

/// The app goes on without a window until this is dropped.
fn stay() -> Option<gio::ApplicationHoldGuard> {
    gio::Application::default().map(|app| app.hold())
}

impl RecorderApp {
    pub fn new() -> RecorderApp {
        let home = glib::home_dir();
        let music = glib::user_special_dir(glib::UserDirectory::Music)
            .unwrap_or_else(|| home.join("Music"));
        let xdg = std::env::var("XDG_STATE_HOME").ok();
        let kept_in = private::state_file(xdg.as_deref(), &home, KEPT_FILE);
        let studio = |to| Studio {
            tape: None,
            player: None,
            to,
        };
        let port = Rc::new(PipeWire::new());
        let app = RecorderApp::with(music.join(FOLDER), kept_in, studio, port, Rc::new(GioTrash));
        app.0.follow_sleep();
        app
    }

    fn with<S: Sound + Send + 'static>(
        folder: PathBuf,
        kept_in: PathBuf,
        sound: impl FnOnce(mpsc::Sender<Ask>) -> S,
        port: Rc<dyn SoundPort>,
        bin: Rc<dyn TrashStore>,
    ) -> RecorderApp {
        let (to, asks) = mpsc::channel();
        let (out, events) = async_channel::unbounded();
        let (shared, sound) = (Arc::<Shared>::default(), sound(to.clone()));
        let theirs = shared.clone();
        let worker = thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let core = RecorderCore::new(Recordings::open(folder, kept_in), sound);
                work(core, &asks, &out, &theirs);
            });
        let app = Rc::new(Inner {
            to,
            worker: RefCell::new(worker.ok()),
            shared,
            port,
            bin,
            windows: RefCell::default(),
            deleted: RefCell::default(),
            problem: RefCell::default(),
            awake: Cell::new(None),
            starting: Cell::new(false),
            sleep: RefCell::default(),
        });
        let weak = Rc::downgrade(&app);
        glib::spawn_future_local(async move {
            while let Ok(event) = events.recv().await {
                let Some(app) = weak.upgrade() else { return };
                app.tell(&event);
            }
        });
        RecorderApp(app)
    }
}

impl Inner {
    fn tell(self: &Rc<Self>, event: &RecorderEvent) {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|(_, w)| w.is_open());
        let watched = windows.iter().any(|(_, w)| w.has_page());
        self.shared.watched.store(watched, SeqCst);
        match serde_json::to_string(event) {
            Ok(event) => windows.iter().for_each(|(_, w)| w.emit(&event)),
            Err(e) => eprintln!("pikko-app: Voice recorder's view can't be sent: {e}"),
        }
        if let RecorderEvent::Recorder(view) = event {
            self.stay_awake(view.now == RecorderNow::Recording);
            let seen = windows
                .iter()
                .any(|(_, w)| w.parent().is_some_and(|w| w.is_active()));
            let before = self.problem.replace(view.problem.clone());
            let Some(problem) = view.problem.clone().filter(|_| before != view.problem) else {
                return;
            };
            if problem == MIC_GONE {
                let app = self.clone();
                glib::spawn_future_local(async move { app.find_mics().await });
            }
            if !seen {
                let stay = stay();
                glib::spawn_future_local(async move {
                    let _ = banner("Voice recorder", &problem).await;
                    drop(stay);
                });
            }
        }
    }

    fn listen(&self, win_id: u32, window: WindowHandle) {
        self.shared.watched.store(true, SeqCst);
        let mut windows = self.windows.borrow_mut();
        if windows.iter().all(|(id, _)| *id != win_id) {
            windows.push((win_id, window));
        }
    }

    fn stay_awake(&self, on: bool) {
        let app = gio::Application::default().and_downcast::<gtk4::Application>();
        let Some(app) = app else { return };
        match (on, self.awake.get()) {
            (true, None) => {
                let cookie = app.inhibit(
                    app.windows().first(),
                    gtk4::ApplicationInhibitFlags::IDLE,
                    Some("Recording"),
                );
                self.awake.set(Some(cookie));
            }
            (false, Some(cookie)) => {
                app.uninhibit(cookie);
                self.awake.set(None);
            }
            _ => {}
        }
    }

    fn follow_sleep(self: &Rc<Self>) {
        let (weak, to) = (Rc::downgrade(self), self.to.clone());
        glib::spawn_future_local(async move {
            let bus = match gio::bus_get_future(gio::BusType::System).await {
                Ok(bus) => bus,
                Err(e) => {
                    eprintln!("pikko-app: Voice recorder can't hear when the computer sleeps: {e}");
                    return;
                }
            };
            bus.set_exit_on_close(false);
            let sleep = bus.subscribe_to_signal(
                Some("org.freedesktop.login1"),
                Some("org.freedesktop.login1.Manager"),
                Some("PrepareForSleep"),
                Some("/org/freedesktop/login1"),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    if signal.parameters.get::<(bool,)>() == Some((true,)) {
                        let _ = to.send(Ask::Asleep);
                    }
                },
            );
            if let Some(app) = weak.upgrade() {
                app.sleep.replace(Some(sleep));
            }
        });
    }

    async fn find_mics(&self) {
        let _ = self.to.send(Ask::Mics(self.port.pw_dump().await.ok()));
    }

    async fn ask(&self, call: AppCall) -> Result<RecorderView, String> {
        let (to, answer) = async_channel::bounded(1);
        let _ = self.to.send(Ask::Call(call, to));
        answer.recv().await.unwrap_or_else(|_| {
            self.shared.busy.store(false, SeqCst);
            Err(STOPPED.into())
        })
    }

    async fn delete(&self, id: u32) -> Result<Value, String> {
        let (to, file) = async_channel::bounded(1);
        let _ = self.to.send(Ask::LetGoOf(id, to));
        let file = file.recv().await.map_err(|_| STOPPED)?.ok_or(GONE)?;
        let binned = self.bin.trash(std::slice::from_ref(&file)).await.pop();
        self.ask(AppCall::RecorderState).await?;
        let in_bin = match binned {
            Some(Ok(in_bin)) => in_bin,
            Some(Err(TrashError::Unsupported)) => return Err(NO_BIN.into()),
            _ => return Err(CANT_DELETE.into()),
        };
        let undo = in_bin.is_some();
        *self.deleted.borrow_mut() = in_bin.map(|id| (id, file));
        Ok(json!(RecorderDeletedReply { undo }))
    }

    async fn undo(&self) -> Result<Value, String> {
        let (id, to) = self.deleted.take().ok_or(NOTHING_DELETED)?;
        let back = self.bin.restore(&id, &to).await;
        self.ask(AppCall::RecorderState).await?;
        match back {
            Ok(()) => Ok(Value::Null),
            Err(RestoreError::Exists) => Err(NAME_TAKEN.into()),
            Err(RestoreError::Gone) => Err(NOT_IN_BIN.into()),
            Err(RestoreError::Failed(_)) => Err(CANT_RESTORE.into()),
        }
    }

    /// The app stays until what was recorded is saved, however slow the disk is.
    fn close(self: &Rc<Self>) {
        let (stay, app) = (stay(), self.clone());
        let (to, saved) = async_channel::bounded(1);
        let _ = self.to.send(Ask::Close(to));
        glib::spawn_future_local(async move {
            if let Ok(Ok(view)) = saved.recv().await {
                app.tell(&RecorderEvent::Recorder(view));
            }
            drop(stay);
        });
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.to.send(Ask::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[async_trait(?Send)]
impl AppBackend for RecorderApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let app = &self.0;
        match call {
            AppCall::RecorderState => {
                app.listen(ctx.win_id, ctx.window.clone());
                let view = app.ask(call).await?;
                let app = app.clone();
                glib::spawn_future_local(async move { app.find_mics().await });
                serde_json::to_value(view).map_err(|e| e.to_string())
            }
            AppCall::RecorderDelete { id } => app.delete(id).await,
            AppCall::RecorderUndo => app.undo().await,
            _ => {
                let starts = matches!(call, AppCall::RecorderStart);
                let _starting = starts.then(|| Starting::begin(app));
                if matches!(call, AppCall::RecorderStart | AppCall::RecorderResume) {
                    app.find_mics().await;
                }
                app.ask(call).await.map(|_| Value::Null)
            }
        }
    }

    fn asks_before_closing(&self) -> bool {
        self.0.starting.get() || self.0.shared.busy.load(SeqCst)
    }

    fn flush(&self, closing_last: bool) {
        if closing_last {
            self.0.close();
        }
    }
}
