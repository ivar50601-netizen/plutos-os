//! The recorder without a microphone, a loudspeaker or a window.

#[path = "../../../../apps-core/tests/opusmaker/mod.rs"]
mod opusmaker;

use std::fs;
use std::future::poll_fn;
use std::io::Write;
use std::sync::Mutex;
use std::task::Poll;
use std::time::{Duration, Instant};

use chrono::NaiveDate;
use opusmaker::{HALF_SECOND, LEAD_IN, opus, page};
use pikko_settings::backend::sound::MicStream;
use tempfile::TempDir;

use super::*;
use crate::apps::files::trash::TrashEntry;

/// Stands in for the microphone and the loudspeaker.
#[derive(Clone, Default)]
struct Desk(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    file: Option<File>,
    halves: u64,
    asked: Vec<String>,
    unplugged: bool,
    /// The microphone and the disk don't answer.
    stuck: bool,
    failed: Option<NotWritten>,
}

impl Desk {
    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }

    fn note(&self, what: String) {
        self.with(|s| s.asked.push(what));
    }

    /// What it was asked since the last time.
    fn asked(&self) -> Vec<String> {
        self.with(|s| std::mem::take(&mut s.asked))
    }

    /// Half seconds of sound come in.
    fn hear(&self, halves: u64) {
        self.with(|s| {
            let file = s.file.as_mut().expect("it records");
            for _ in 0..halves {
                s.halves += 1;
                let sound = page(LEAD_IN + s.halves * HALF_SECOND, b"sound");
                file.write_all(&sound).unwrap();
            }
        });
    }

    fn wait(&self) {
        let since = Instant::now();
        while self.with(|s| s.stuck) && since.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn open(&self) -> Result<(), NoSound> {
        self.wait();
        match self.with(|s| s.unplugged) {
            true => Err(NoSound("unplugged".into())),
            false => Ok(()),
        }
    }
}

impl Sound for Desk {
    fn record(&mut self, mut file: File, mic: Option<&str>) -> Result<(), NoSound> {
        self.note(format!("record {}", mic.unwrap_or("any")));
        self.open()?;
        file.write_all(&opus(0)).unwrap();
        self.with(|s| (s.file, s.halves) = (Some(file), 0));
        Ok(())
    }

    fn pause(&mut self) {
        self.note("pause".into());
    }

    fn resume(&mut self, mic: Option<&str>) -> Result<(), NoSound> {
        self.note(format!("resume {}", mic.unwrap_or("any")));
        self.open()
    }

    fn recorded_ms(&self) -> u64 {
        self.with(|s| s.file.as_ref().map_or(0, |_| s.halves * 500))
    }

    fn finish(&mut self) -> Result<(), NotWritten> {
        self.note("finish".into());
        self.wait();
        self.with(|s| {
            s.file = None;
            s.failed.take().map_or(Ok(()), Err)
        })
    }

    fn play(&mut self, file: &Path, from: u32) -> Result<(), NoSound> {
        let name = file.file_stem().unwrap().to_string_lossy();
        self.note(format!("play {name} {from}"));
        Ok(())
    }

    fn stop_playing(&mut self) {
        self.note("silence".into());
    }
}

struct Room {
    dir: TempDir,
    desk: Desk,
}

impl Room {
    fn new() -> Room {
        Room {
            dir: tempfile::tempdir().unwrap(),
            desk: Desk::default(),
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("Music/Recordings")
    }

    fn kept(&self) -> PathBuf {
        self.dir.path().join("state/recorder.json")
    }

    fn put(&self, name: &str, halves: u64) {
        fs::create_dir_all(self.folder()).unwrap();
        fs::write(self.folder().join(name), opus(halves)).unwrap();
    }

    fn core(&self) -> RecorderCore<Desk> {
        let all = Recordings::open(self.folder(), self.kept());
        let mut core = RecorderCore::new(all, self.desk.clone());
        core.mics = microphones(&dump(&["desk", "headset"]));
        core
    }
}

fn dump(mics: &[&str]) -> String {
    let node = |(n, name): (usize, &&str)| {
        json!({
            "id": 40 + n, "type": "PipeWire:Interface:Node",
            "info": { "props": { "media.class": "Audio/Source", "node.name": name } },
        })
    };
    Value::Array(mics.iter().enumerate().map(node).collect()).to_string()
}

fn ask(core: &mut RecorderCore<Desk>, call: AppCall) -> Result<(), String> {
    let day = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
    core.handle(call, day.and_hms_opt(14, 5, 30).unwrap())
}

fn does(core: &mut RecorderCore<Desk>, call: AppCall) {
    assert_eq!(ask(core, call), Ok(()));
}

#[test]
fn it_records_only_when_asked_and_saves_what_it_heard() {
    let room = Room::new();
    let mut core = room.core();
    does(&mut core, AppCall::RecorderState);
    assert_eq!(core.view().now, RecorderNow::Idle);
    assert_eq!(room.desk.asked(), [""; 0], "the microphone stays closed");
    assert!(!room.folder().exists());

    does(&mut core, AppCall::RecorderStart);
    room.desk.hear(3);
    let view = core.view();
    assert_eq!((view.now, view.ms), (RecorderNow::Recording, 1_500));
    assert_eq!(view.list, [], "it is in the list once it is saved");
    does(&mut core, AppCall::RecorderPause);
    assert_eq!(core.view().now, RecorderNow::Paused);
    does(&mut core, AppCall::RecorderResume);
    room.desk.hear(1);
    does(&mut core, AppCall::RecorderStop);

    let view = core.view();
    assert_eq!((view.now, view.ms), (RecorderNow::Idle, 0));
    assert_eq!(view.problem, None);
    let [saved] = &view.list[..] else {
        panic!("{:?}", view.list);
    };
    assert_eq!(saved.name, "Recording 2026-12-22 14.05.30");
    assert_eq!((saved.ms, saved.rescued), (Some(2_000), false));
    let asked = ["record desk", "pause", "resume desk", "finish"];
    assert_eq!(room.desk.asked(), asked);

    for call in [
        AppCall::RecorderPause,
        AppCall::RecorderResume,
        AppCall::RecorderStop,
    ] {
        does(&mut core, call);
    }
    assert_eq!(room.desk.asked(), [""; 0], "there is nothing to pause");
}

#[test]
fn it_uses_the_microphone_that_was_chosen() {
    let room = Room::new();
    let recorded_with = |core: &mut RecorderCore<Desk>| {
        does(core, AppCall::RecorderStart);
        does(core, AppCall::RecorderStop);
        room.desk.asked()[0].clone()
    };
    let mut core = room.core();
    assert_eq!(core.view().mic, Some(40));
    does(&mut core, AppCall::RecorderChooseMic { mic: 41 });
    assert_eq!(core.view().mic, Some(41));
    let gone = AppCall::RecorderChooseMic { mic: 99 };
    assert_eq!(ask(&mut core, gone), Err(MIC_UNPLUGGED.into()));

    does(&mut core, AppCall::RecorderStart);
    does(&mut core, AppCall::RecorderChooseMic { mic: 40 });
    assert_eq!(core.view().now, RecorderNow::Recording, "it goes on");
    does(&mut core, AppCall::RecorderChooseMic { mic: 41 });
    does(&mut core, AppCall::RecorderStop);
    let asked = [
        "record headset",
        "pause",
        "resume desk",
        "pause",
        "resume headset",
        "finish",
    ];
    assert_eq!(room.desk.asked(), asked);

    // Also the next time, and another one while it isn't connected.
    let mut core = room.core();
    assert_eq!(recorded_with(&mut core), "record headset");
    core.mics = microphones(&dump(&["desk"]));
    assert_eq!(recorded_with(&mut core), "record desk");
    core.mics = None;
    assert_eq!(recorded_with(&mut core), "record any");
    core.mics = microphones(&dump(&[]));
    let start = ask(&mut core, AppCall::RecorderStart);
    assert_eq!(start, Err(NO_MIC.into()));
    assert_eq!(room.desk.asked(), [""; 0]);
}

#[test]
fn what_goes_wrong_while_it_records_keeps_what_there_is() {
    let room = Room::new();
    let mut core = room.core();
    let full = NotWritten { disk_full: true };
    let broken = NotWritten { disk_full: false };
    for (halves, failed, problem, saved) in [
        (2, full, DISK_FULL, 1),
        (0, full, DISK_FULL_AT_ONCE, 1),
        (2, broken, CUT_SHORT, 2),
    ] {
        does(&mut core, AppCall::RecorderStart);
        room.desk.hear(halves);
        room.desk.with(|s| s.failed = Some(failed));
        assert_eq!(core.heard(Heard::CantWrite), None);
        let view = core.view();
        assert_eq!(view.now, RecorderNow::Idle);
        assert_eq!(view.problem.as_deref(), Some(problem));
        assert_eq!(view.list.len(), saved, "{problem}");
    }

    does(&mut core, AppCall::RecorderStart);
    assert_eq!(core.view().problem, None);
    room.desk.hear(2);
    core.heard(Heard::MicrophoneGone);
    assert_eq!(core.view().now, RecorderNow::Paused);
    assert_eq!(core.view().problem.as_deref(), Some(MIC_GONE));
    room.desk.with(|s| s.unplugged = true);
    let resume = ask(&mut core, AppCall::RecorderResume);
    assert_eq!(resume, Err(MIC_FAILED.into()));
    assert_eq!(core.view().now, RecorderNow::Paused);
    room.desk.with(|s| s.unplugged = false);
    does(&mut core, AppCall::RecorderResume);
    assert_eq!(core.view().problem, None);
    core.interrupt(ASLEEP);
    assert_eq!(core.view().now, RecorderNow::Paused);
    assert_eq!(core.view().problem.as_deref(), Some(ASLEEP));
    does(&mut core, AppCall::RecorderStop);
    core.interrupt(ASLEEP);
    assert_eq!(core.view().problem, None, "nothing was recorded then");
    assert_eq!(core.view().list.len(), 3);

    does(&mut core, AppCall::RecorderStart);
    does(&mut core, AppCall::RecorderStop);
    assert_eq!(core.view().problem.as_deref(), Some(NOTHING_HEARD));
    assert_eq!(core.view().list.len(), 3);

    does(&mut core, AppCall::RecorderStart);
    room.desk.hear(2);
    let file = room.folder().join("Recording 2026-12-22 14.05.30 (4).ogg");
    fs::rename(file, room.dir.path().join("elsewhere.ogg")).unwrap();
    does(&mut core, AppCall::RecorderStop);
    assert_eq!(core.view().problem.as_deref(), Some(FILE_WENT));
}

#[test]
fn a_start_that_fails_leaves_nothing_behind() {
    let room = Room::new();
    let mut core = room.core();
    room.desk.with(|s| s.unplugged = true);
    let start = ask(&mut core, AppCall::RecorderStart);
    assert_eq!(start, Err(MIC_FAILED.into()));
    assert_eq!(core.view().now, RecorderNow::Idle);
    assert_eq!(fs::read_dir(room.folder()).unwrap().count(), 0);

    fs::remove_dir(room.folder()).unwrap();
    fs::write(room.folder(), "a file is in the folder's place").unwrap();
    let start = ask(&mut core, AppCall::RecorderStart);
    assert_eq!(start, Err(CANT_SAVE.into()));
    does(&mut core, AppCall::RecorderState);
    assert_eq!(core.view().problem.as_deref(), Some(CANT_LOOK));
    fs::remove_file(room.folder()).unwrap();
    does(&mut core, AppCall::RecorderState);
    assert_eq!(core.view().problem, None);
}

#[test]
fn it_plays_one_at_a_time_and_never_into_an_open_microphone() {
    let room = Room::new();
    room.put("a.ogg", 8);
    room.put("b.ogg", 2);
    let mut core = room.core();
    does(&mut core, AppCall::RecorderState);
    let id = |name: &str| {
        let view = core.view();
        view.list.iter().find(|r| r.name == name).unwrap().id
    };
    let (a, b) = (id("a"), id("b"));
    let play = |id, at| AppCall::RecorderPlay { id, at };

    does(&mut core, play(a, 2));
    let at = RecorderPlaying { id: a, at: 2 };
    assert_eq!(core.view().playing, Some(at));
    let moved = core.played(Played::At(3));
    assert_eq!(moved, Some(RecorderEvent::RecorderPlayed { at: 3 }));
    does(&mut core, play(b, 0));
    assert_eq!(core.played(Played::Ended), None);
    assert_eq!(core.view().playing, None);
    assert_eq!(core.played(Played::At(1)), None, "it has ended");
    does(&mut core, play(a, 0));
    core.played(Played::CantPlay);
    assert_eq!(core.view().problem.as_deref(), Some(CANT_PLAY));
    assert_eq!(room.desk.asked(), ["play a 2", "play b 0", "play a 0"]);

    does(&mut core, play(b, 0));
    does(&mut core, AppCall::RecorderStart);
    assert_eq!(core.view().playing, None);
    assert_eq!(ask(&mut core, play(a, 0)), Err(HEARS_ITSELF.into()));
    does(&mut core, AppCall::RecorderPause);
    does(&mut core, play(a, 0));
    does(&mut core, AppCall::RecorderResume);
    assert_eq!(core.view().playing, None);
    let asked = [
        "play b 0",
        "silence",
        "record desk",
        "pause",
        "play a 0",
        "silence",
        "resume desk",
    ];
    assert_eq!(room.desk.asked(), asked);
    does(&mut core, AppCall::RecorderStop);

    does(&mut core, play(a, 0));
    assert_eq!(core.let_go_of(a), Some(room.folder().join("a.ogg")));
    assert_eq!(core.view().playing, None, "it is about to go to the Bin");
    fs::remove_file(room.folder().join("a.ogg")).unwrap();
    assert_eq!(ask(&mut core, play(a, 0)), Err(GONE.into()));
    assert!(core.view().list.iter().all(|r| r.name != "a"));
}

#[test]
fn every_change_is_told_and_the_meter_only_while_there_is_a_page() {
    for watched in [false, true] {
        let room = Room::new();
        let (to, asks) = mpsc::channel();
        let (out, events) = async_channel::unbounded();
        let (answer, answered) = async_channel::bounded(1);
        let sound = Heard::Sound { ms: 100, level: 40 };
        for ask in [
            Ask::Call(AppCall::RecorderStart, answer),
            Ask::Heard(sound),
            Ask::Quit,
        ] {
            to.send(ask).unwrap();
        }
        let shared = Shared {
            watched: watched.into(),
            ..Shared::default()
        };
        work(room.core(), &asks, &out, &shared);
        assert_eq!(room.desk.asked(), ["record desk", "finish"]);

        let view = answered.try_recv().unwrap().unwrap();
        assert_eq!(view.now, RecorderNow::Recording);
        let told: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let mut wanted = vec![RecorderEvent::Recorder(view)];
        if watched {
            wanted.push(RecorderEvent::RecorderSound { ms: 100, level: 40 });
        }
        assert_eq!(told, wanted);
    }
}

#[derive(Default)]
struct Tools {
    looks: Cell<u32>,
}

#[async_trait(?Send)]
impl SoundPort for Tools {
    async fn pw_dump(&self) -> Result<String, String> {
        self.looks.set(self.looks.get() + 1);
        Ok(dump(&["desk"]))
    }

    async fn wpctl(&self, _: &[String]) -> Result<String, String> {
        Err("not in this test".into())
    }

    async fn play(&self, _: &str) -> Result<(), String> {
        Err("not in this test".into())
    }

    fn mic_start(&self, _: u32) -> Result<Rc<dyn MicStream>, String> {
        Err("not in this test".into())
    }
}

/// A Bin that is a folder.
struct Bin(PathBuf);

#[async_trait(?Send)]
impl TrashStore for Bin {
    async fn trash(&self, paths: &[PathBuf]) -> Vec<Result<Option<String>, TrashError>> {
        let to_bin = |path: &PathBuf| {
            let name = path.file_name().unwrap().to_str().unwrap();
            fs::rename(path, self.0.join(name)).map_err(|_| TrashError::Unsupported)?;
            Ok(Some(name.to_owned()))
        };
        paths.iter().map(to_bin).collect()
    }

    async fn list(&self) -> Result<Vec<TrashEntry>, String> {
        Ok(Vec::new())
    }

    async fn restore(&self, id: &str, to: &Path) -> Result<(), RestoreError> {
        if to.exists() {
            return Err(RestoreError::Exists);
        }
        fs::rename(self.0.join(id), to).map_err(|_| RestoreError::Gone)
    }

    async fn delete(&self, _: &str) -> Result<(), String> {
        Err("not in this test".into())
    }

    fn owns(&self, _: &str) -> bool {
        false
    }
}

async fn soon(so: impl Fn() -> bool) {
    let since = Instant::now();
    while !so() {
        assert!(since.elapsed() < Duration::from_secs(5), "it never came");
        glib::timeout_future(Duration::from_millis(5)).await;
    }
}

#[test]
fn it_asks_before_closing_while_the_microphone_starts() {
    let room = Room::new();
    let ctx = AppCtx::test(room.dir.path());
    glib::MainContext::new().block_on(async {
        let bin = Rc::new(Bin(room.dir.path().join("bin")));
        let desk = room.desk.clone();
        let tools = Rc::<Tools>::default();
        let app = RecorderApp::with(room.folder(), room.kept(), |_| desk, tools, bin);
        room.desk.with(|s| (s.stuck, s.unplugged) = (true, true));
        let mut start = app.handle(AppCall::RecorderStart, &ctx);
        let waits = poll_fn(|c| Poll::Ready(start.as_mut().poll(c).is_pending())).await;
        assert!(waits && app.asks_before_closing());
        room.desk.with(|s| s.stuck = false);
        assert_eq!(start.await, Err(MIC_FAILED.into()));
        assert!(!app.asks_before_closing());
    });
}

#[test]
fn a_microphone_that_goes_is_looked_for() {
    let room = Room::new();
    let ctx = AppCtx::test(room.dir.path());
    glib::MainContext::new().block_on(async {
        let bin = Rc::new(Bin(room.dir.path().join("bin")));
        let (desk, tools) = (room.desk.clone(), Rc::<Tools>::default());
        let mut worker = None;
        let sound = |to| {
            worker = Some(to);
            desk
        };
        let app = RecorderApp::with(room.folder(), room.kept(), sound, tools.clone(), bin);
        app.handle(AppCall::RecorderStart, &ctx).await.unwrap();
        let looks = tools.looks.get();
        let gone = Ask::Heard(Heard::MicrophoneGone);
        worker.unwrap().send(gone).unwrap();
        soon(|| tools.looks.get() > looks).await;
    });
}

#[test]
fn deleting_is_undone_and_closing_saves_what_is_recorded() {
    let room = Room::new();
    room.put("Talk.ogg", 4);
    let bin = room.dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let main = glib::MainContext::new();
    let app = main.block_on(async {
        let bin = Rc::new(Bin(bin.clone()));
        let desk = room.desk.clone();
        RecorderApp::with(
            room.folder(),
            room.kept(),
            |_| desk,
            Rc::<Tools>::default(),
            bin,
        )
    });
    let ctx = AppCtx::test(room.dir.path());
    let call = |c| main.block_on(app.handle(c, &ctx));
    let list = || {
        let view = call(AppCall::RecorderState).unwrap();
        serde_json::from_value::<RecorderView>(view).unwrap().list
    };

    let delete = AppCall::RecorderDelete { id: list()[0].id };
    assert_eq!(call(delete.clone()), Ok(json!({ "undo": true })));
    assert_eq!(list(), []);
    assert_eq!(call(delete), Err(GONE.into()));
    assert_eq!(call(AppCall::RecorderUndo), Ok(Value::Null));
    assert_eq!(list()[0].name, "Talk");
    assert_eq!(call(AppCall::RecorderUndo), Err(NOTHING_DELETED.into()));

    let delete = AppCall::RecorderDelete { id: list()[0].id };
    call(delete).unwrap();
    room.put("Talk.ogg", 2);
    assert_eq!(call(AppCall::RecorderUndo), Err(NAME_TAKEN.into()));
    fs::remove_dir_all(&bin).unwrap();
    let delete = AppCall::RecorderDelete { id: list()[0].id };
    assert_eq!(call(delete), Err(NO_BIN.into()));
    assert_eq!(list().len(), 1);

    assert!(!app.asks_before_closing());
    call(AppCall::RecorderStart).unwrap();
    assert!(app.asks_before_closing());
    room.desk.hear(2);
    call(AppCall::RecorderPause).unwrap();
    assert!(app.asks_before_closing(), "it isn't saved yet");
    app.flush(false);
    assert!(app.asks_before_closing(), "it goes on without a window");
    room.desk.with(|s| s.stuck = true);
    main.block_on(async { app.flush(true) });
    assert!(app.asks_before_closing(), "it doesn't wait for the disk");
    room.desk.with(|s| s.stuck = false);
    main.block_on(soon(|| !app.asks_before_closing()));
    let mut core = room.core();
    does(&mut core, AppCall::RecorderState);
    let saved = core.view().list;
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().all(|r| r.ms == Some(1_000) && !r.rescued));
}
