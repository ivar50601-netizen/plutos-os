//! Voice recorder's backend. It records from the microphone into
//! `~/Recordings` ([`shelf`]), one Ogg Opus file each, and plays them back.
//!
//! - **The microphone needs the person's yes.** The answer is kept where the
//!   camera's is, in the portal's permission store (`devices`, `microphone`),
//!   so Settings, Apps, shows it and can take it away. Nothing records until
//!   it is yes. The page asks in a part an assistant can read but not press.
//! - **The microphone is never on in secret.** The menu bar's dot shows any
//!   app that uses it, named for the app's sound stream ("Voice recorder").
//! - **A recording survives a crash.** It is written in small pages to a
//!   hidden `.part` file, which Stop names; at the next start, one a crash
//!   left behind is named "<name> (recovered)".
//! - Calls carry names, never paths: [`shelf::Shelf::file`] checks each.
//!
//! [`Recorder`] has no toolkit in it: everything the desktop does is a
//! [`Desktop`], so the tests need no display. `new()`, with the `host`
//! feature, gives it GStreamer, the permission store and the Trash.

pub mod shelf;

#[cfg(feature = "host")]
mod host;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use plutos_app::{App, AppCtx, Call};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

use crate::shelf::Shelf;

/// The id the person's yes is kept under.
pub const APP_ID: &str = "org.pikkoos.Recorder";

/// What Voice recorder's page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum RecorderCall {
    /// Everything the page shows (a [`RecorderView`]).
    RecorderView,
    /// The person's answer to "Let Voice recorder use the microphone?". The
    /// page asks in a part only the person can press.
    RecorderAllow {
        allow: bool,
    },
    /// The microphone to record from next: one of the view's `microphones`,
    /// or null for the computer's own choice.
    RecorderMicrophone {
        id: Option<String>,
    },
    /// Starts recording, as "Recording N".
    RecorderStart,
    RecorderPause {
        paused: bool,
    },
    /// Stops and saves the recording.
    RecorderStop,
    /// Plays a recording from the start.
    RecorderPlay {
        name: String,
    },
    RecorderPlayPause {
        paused: bool,
    },
    RecorderSeek {
        seconds: u32,
    },
    RecorderPlayStop,
    RecorderRename {
        name: String,
        to: String,
    },
    /// Moves a recording to the Trash.
    RecorderDelete {
        name: String,
    },
}

/// The longest text a call may carry, in bytes.
const MAX_TEXT: usize = 1024;

impl Call for RecorderCall {
    fn namespace(&self) -> &'static str {
        "recorder"
    }

    fn check(&self) -> Result<(), String> {
        let long = |s: &str| s.len() > MAX_TEXT;
        let too_long = match self {
            RecorderCall::RecorderMicrophone { id: Some(id) } => long(id),
            RecorderCall::RecorderPlay { name } | RecorderCall::RecorderDelete { name } => {
                long(name)
            }
            RecorderCall::RecorderRename { name, to } => long(name) || long(to),
            _ => false,
        };
        if too_long {
            return Err("a text over the limit".into());
        }
        Ok(())
    }
}

/// Whether the person let Voice recorder use the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum RecorderConsent {
    /// Not asked yet.
    Ask,
    Allowed,
    Denied,
}

/// A microphone the computer has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct RecorderMicrophone {
    /// Stands for it in `recorder_microphone`.
    pub id: String,
    /// Its name, plain text.
    pub name: String,
}

/// One recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct RecorderItem {
    pub name: String,
    /// Its length in whole seconds (0 when unknown).
    pub seconds: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    /// When it was made, in seconds since 1970.
    #[ts(type = "number")]
    pub made: u64,
}

/// The recording being made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct RecorderNow {
    pub name: String,
    pub seconds: u32,
    pub paused: bool,
}

/// The recording being played.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct RecorderPlaying {
    pub name: String,
    pub seconds: u32,
    /// Its length in whole seconds (0 until known).
    pub length: u32,
    pub paused: bool,
}

/// The reply to every call but `recorder_seek`: all the page shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct RecorderView {
    pub consent: RecorderConsent,
    pub microphones: Vec<RecorderMicrophone>,
    /// The microphone chosen; null for the computer's own choice.
    pub microphone: Option<String>,
    pub recording: Option<RecorderNow>,
    pub playing: Option<RecorderPlaying>,
    /// Newest first.
    pub recordings: Vec<RecorderItem>,
    /// Names given at this start to recordings a crash left unfinished.
    pub recovered: Vec<String>,
}

/// What the microphone's pipeline reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// Loudness, 0 to 100, about ten times a second.
    Level(u8),
    /// The microphone went away or failed; what was recorded is kept.
    Failed(String),
}

/// What the player reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Played {
    At { seconds: u32, length: u32 },
    Ended,
    Failed(String),
}

/// Everything Voice recorder needs from the desktop.
pub trait Desktop: 'static {
    /// The person's answer, from the permission store: None when not asked.
    fn consent(&self) -> impl Future<Output = Result<Option<bool>, String>>;
    fn set_consent(&self, allow: bool) -> impl Future<Output = Result<(), String>>;
    fn microphones(&self) -> Vec<RecorderMicrophone>;
    /// Starts recording from `mic` (None: the computer's choice) into `file`.
    fn record(
        &self,
        mic: Option<&str>,
        file: &Path,
        heard: Box<dyn Fn(Heard)>,
    ) -> Result<(), String>;
    fn pause_recording(&self, paused: bool) -> Result<(), String>;
    /// Ends the recording, so its file is complete.
    fn finish_recording(&self) -> Result<(), String>;
    fn play(&self, file: &Path, played: Box<dyn Fn(Played)>) -> Result<(), String>;
    fn pause_playing(&self, paused: bool);
    fn seek(&self, seconds: u32);
    fn stop_playing(&self);
    fn trash(&self, file: &Path) -> Result<(), String>;
}

const NOT_ALLOWED: &str =
    "Voice recorder may not use the microphone. Allow it here, or in Settings, Apps.";
const BUSY: &str = "Voice recorder is already recording.";
const NOT_RECORDING: &str = "Nothing is being recorded.";
const NOT_PLAYING: &str = "Nothing is playing.";
const NO_MIC: &str = "That microphone isn't connected any more.";
const NO_FOLDER: &str = "Voice recorder couldn't make the Recordings folder.";
const CANT_ASK: &str = "Voice recorder can't reach the list of permissions.";

/// How long a recording has run, without its pauses.
#[derive(Default)]
struct Clock {
    banked: Duration,
    since: Option<Instant>,
}

impl Clock {
    fn seconds(&self) -> u32 {
        let run = self.banked + self.since.map_or(Duration::ZERO, |s| s.elapsed());
        u32::try_from(run.as_secs()).unwrap_or(u32::MAX)
    }

    fn pause(&mut self, paused: bool) {
        match (paused, self.since) {
            (true, Some(s)) => {
                self.banked += s.elapsed();
                self.since = None;
            }
            (false, None) => self.since = Some(Instant::now()),
            _ => {}
        }
    }
}

struct Making {
    name: String,
    clock: Rc<RefCell<Clock>>,
}

/// Voice recorder: its folder, the desktop, and what it is doing now.
pub struct Recorder<D: Desktop> {
    shelf: Shelf,
    desk: D,
    making: RefCell<Option<Making>>,
    playing: Rc<RefCell<Option<RecorderPlaying>>>,
    microphone: RefCell<Option<String>>,
    recovered: Vec<String>,
    /// Each recording and each play gets the next number, so a late report
    /// from an old one is dropped.
    run: Rc<Cell<u32>>,
}

impl<D: Desktop> Recorder<D> {
    /// Voice recorder on the folder `dir`. Recordings a crash left
    /// unfinished there are named first.
    pub fn new(dir: std::path::PathBuf, desk: D) -> Self {
        let shelf = Shelf::new(dir);
        let recovered = shelf.recover();
        Recorder {
            shelf,
            desk,
            making: RefCell::default(),
            playing: Rc::default(),
            microphone: RefCell::default(),
            recovered,
            run: Rc::default(),
        }
    }

    pub fn shelf(&self) -> &Shelf {
        &self.shelf
    }

    async fn consent(&self) -> Result<RecorderConsent, String> {
        Ok(match self.desk.consent().await? {
            None => RecorderConsent::Ask,
            Some(true) => RecorderConsent::Allowed,
            Some(false) => RecorderConsent::Denied,
        })
    }

    async fn view(&self) -> Result<Value, String> {
        let consent = self.consent().await.unwrap_or(RecorderConsent::Ask);
        let view = RecorderView {
            consent,
            microphones: self.desk.microphones(),
            microphone: self.microphone.borrow().clone(),
            recording: self.making.borrow().as_ref().map(|m| RecorderNow {
                name: m.name.clone(),
                seconds: m.clock.borrow().seconds(),
                paused: m.clock.borrow().since.is_none(),
            }),
            playing: self.playing.borrow().clone(),
            recordings: self
                .shelf
                .list()
                .into_iter()
                .map(|i| RecorderItem {
                    name: i.name,
                    seconds: i.seconds,
                    bytes: i.bytes,
                    made: i.made,
                })
                .collect(),
            recovered: self.recovered.clone(),
        };
        Ok(serde_json::to_value(view).unwrap_or(Value::Null))
    }

    fn next_run(&self) -> u32 {
        let n = self.run.get().wrapping_add(1);
        self.run.set(n);
        n
    }

    async fn start(&self, ctx: &AppCtx) -> Result<(), String> {
        if self.making.borrow().is_some() {
            return Err(BUSY.into());
        }
        if self.desk.consent().await.map_err(|_| CANT_ASK.to_owned())? != Some(true) {
            return Err(NOT_ALLOWED.into());
        }
        let mic = self.microphone.borrow().clone();
        if let Some(id) = &mic
            && !self.desk.microphones().iter().any(|m| &m.id == id)
        {
            return Err(NO_MIC.into());
        }
        self.stop_playing();
        self.shelf.ensure().map_err(|_| NO_FOLDER.to_owned())?;
        let name = self.shelf.next_name();
        let clock = Rc::new(RefCell::new(Clock::default()));
        let run = self.next_run();
        let (ctx2, clock2, now) = (ctx.clone(), Rc::clone(&clock), Rc::clone(&self.run));
        let heard = Box::new(move |h: Heard| {
            if now.get() != run {
                return;
            }
            match h {
                Heard::Level(level) => ctx2.emit(
                    "recorder_level",
                    json!({ "level": level.min(100), "seconds": clock2.borrow().seconds() }),
                ),
                Heard::Failed(words) => ctx2.emit("recorder_failed", json!({ "message": words })),
            }
        });
        self.desk
            .record(mic.as_deref(), &self.shelf.part_of(&name), heard)?;
        clock.borrow_mut().pause(false);
        *self.making.borrow_mut() = Some(Making { name, clock });
        Ok(())
    }

    fn pause(&self, paused: bool) -> Result<(), String> {
        let making = self.making.borrow();
        let m = making.as_ref().ok_or(NOT_RECORDING)?;
        self.desk.pause_recording(paused)?;
        m.clock.borrow_mut().pause(paused);
        Ok(())
    }

    /// Ends the recording and names it. The file is kept even when the
    /// pipeline couldn't end cleanly: what reached the file plays.
    fn stop(&self) -> Result<String, String> {
        let m = self.making.borrow_mut().take().ok_or(NOT_RECORDING)?;
        self.next_run();
        let _ = self.desk.finish_recording();
        self.shelf.finish(&m.name).map_err(str::to_owned)
    }

    fn play(&self, name: &str, ctx: &AppCtx) -> Result<(), String> {
        if self.making.borrow().is_some() {
            return Err(BUSY.into());
        }
        let file = self.shelf.file(name)?;
        self.stop_playing();
        let run = self.next_run();
        let (ctx2, playing, now) = (ctx.clone(), Rc::clone(&self.playing), Rc::clone(&self.run));
        let played = Box::new(move |p: Played| {
            if now.get() != run {
                return;
            }
            let mut slot = playing.borrow_mut();
            match p {
                Played::At { seconds, length } => {
                    if let Some(now) = slot.as_mut() {
                        now.seconds = seconds;
                        now.length = length;
                        ctx2.emit(
                            "recorder_playing",
                            serde_json::to_value(&*now).unwrap_or(Value::Null),
                        );
                    }
                }
                Played::Ended => {
                    if let Some(done) = slot.take() {
                        ctx2.emit("recorder_played", json!({ "name": done.name }));
                    }
                }
                Played::Failed(words) => {
                    *slot = None;
                    ctx2.emit("recorder_failed", json!({ "message": words }));
                }
            }
        });
        *self.playing.borrow_mut() = Some(RecorderPlaying {
            name: name.to_owned(),
            seconds: 0,
            length: shelf::seconds_of(&file),
            paused: false,
        });
        if let Err(e) = self.desk.play(&file, played) {
            *self.playing.borrow_mut() = None;
            return Err(e);
        }
        Ok(())
    }

    fn stop_playing(&self) {
        if self.playing.borrow_mut().take().is_some() {
            self.next_run();
            self.desk.stop_playing();
        }
    }

    fn rename(&self, name: &str, to: &str) -> Result<(), String> {
        let now = self.shelf.rename(name, to)?;
        if let Some(p) = self.playing.borrow_mut().as_mut()
            && p.name == name
        {
            p.name = now;
        }
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        let file = self.shelf.file(name)?;
        if self
            .playing
            .borrow()
            .as_ref()
            .is_some_and(|p| p.name == name)
        {
            self.stop_playing();
        }
        self.desk.trash(&file)
    }
}

impl<D: Desktop> Drop for Recorder<D> {
    /// The window closed while recording: the recording is ended and kept.
    fn drop(&mut self) {
        if self.making.borrow().is_some() {
            let _ = self.stop();
        }
    }
}

impl<D: Desktop> App for Recorder<D> {
    type Call = RecorderCall;

    async fn handle(&self, call: RecorderCall, ctx: &AppCtx) -> Result<Value, String> {
        match call {
            RecorderCall::RecorderView => {}
            RecorderCall::RecorderAllow { allow } => {
                self.desk.set_consent(allow).await?;
            }
            RecorderCall::RecorderMicrophone { id } => {
                if self.making.borrow().is_some() {
                    return Err(BUSY.into());
                }
                if let Some(id) = &id
                    && !self.desk.microphones().iter().any(|m| &m.id == id)
                {
                    return Err(NO_MIC.into());
                }
                *self.microphone.borrow_mut() = id;
            }
            RecorderCall::RecorderStart => self.start(ctx).await?,
            RecorderCall::RecorderPause { paused } => self.pause(paused)?,
            RecorderCall::RecorderStop => {
                self.stop()?;
            }
            RecorderCall::RecorderPlay { name } => self.play(&name, ctx)?,
            RecorderCall::RecorderPlayPause { paused } => {
                {
                    let mut slot = self.playing.borrow_mut();
                    slot.as_mut().ok_or(NOT_PLAYING)?.paused = paused;
                }
                self.desk.pause_playing(paused);
            }
            RecorderCall::RecorderSeek { seconds } => {
                let to = {
                    let mut slot = self.playing.borrow_mut();
                    let p = slot.as_mut().ok_or(NOT_PLAYING)?;
                    let to = if p.length > 0 {
                        seconds.min(p.length)
                    } else {
                        seconds
                    };
                    p.seconds = to;
                    to
                };
                self.desk.seek(to);
                return Ok(Value::Null);
            }
            RecorderCall::RecorderPlayStop => self.stop_playing(),
            RecorderCall::RecorderRename { name, to } => self.rename(&name, &to)?,
            RecorderCall::RecorderDelete { name } => self.delete(&name)?,
        }
        self.view().await
    }
}

/// Voice recorder as the app host runs it: `~/Recordings`, the microphone
/// through GStreamer, the person's yes in the permission store.
#[cfg(feature = "host")]
pub fn new() -> impl App {
    host::recorder()
}
