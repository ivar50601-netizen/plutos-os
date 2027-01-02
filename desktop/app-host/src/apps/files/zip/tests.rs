//! Zip files in Files, without a window: each test has a home folder, a Bin
//! and drives of its own.

mod making;
#[path = "../../../../../apps-core/tests/zipmaker/mod.rs"]
mod zipmaker;

use std::os::unix::fs::symlink;
use std::sync::mpsc;
use std::time::Instant;

use async_trait::async_trait;
use pikko_app_bridge::{AppCall, OpenReply, Preview};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zipmaker::{Item, Maker};

use super::*;
use crate::apps::files::drives::{Drive, DriveSource, MediaDirs, STILL_COPYING};
use crate::apps::files::trash::{RestoreError, TrashEntry, TrashError, TrashStore};
use crate::apps::files::{LINK_OUTSIDE, NOT_A_FOLDER_HERE, OUTSIDE, launch_view};
use crate::backend::AppBackend;
use crate::window::Launch;

/// A Bin that is a folder, and the places that have none (as some drives).
struct Bin(PathBuf, RefCell<Vec<PathBuf>>);

impl Bin {
    fn covers(&self, p: &Path) -> bool {
        !self.1.borrow().iter().any(|none| p.starts_with(none))
    }
}

#[async_trait(?Send)]
impl TrashStore for Bin {
    async fn trash(&self, paths: &[PathBuf]) -> Vec<Result<Option<String>, TrashError>> {
        paths
            .iter()
            .map(|p| {
                if !self.covers(p) {
                    return Err(TrashError::Unsupported);
                }
                fs::rename(p, self.0.join(p.file_name().unwrap()))
                    .map(|()| None)
                    .map_err(|e| TrashError::Failed(e.to_string()))
            })
            .collect()
    }

    async fn has_bin(&self, p: &Path) -> bool {
        self.covers(p)
    }

    async fn list(&self) -> Result<Vec<TrashEntry>, String> {
        Ok(Vec::new())
    }

    async fn restore(&self, _id: &str, _to: &Path) -> Result<(), RestoreError> {
        Err(RestoreError::Gone)
    }

    async fn delete(&self, _id: &str) -> Result<(), String> {
        Err("not in this test".into())
    }

    fn owns(&self, _id: &str) -> bool {
        false
    }
}

/// The drives that are plugged in, by where they are.
#[derive(Default)]
struct Sticks(RefCell<Vec<PathBuf>>);

#[async_trait(?Send)]
impl DriveSource for Sticks {
    fn drives(&self) -> Vec<Drive> {
        let drive = |at: &PathBuf| Drive {
            id: at.display().to_string(),
            label: "STICK".into(),
            mount_point: Some(at.clone()),
            removable: true,
        };
        self.0.borrow().iter().map(drive).collect()
    }

    async fn mount(&self, _id: &str) -> Result<PathBuf, String> {
        Err("not in this test".into())
    }

    async fn eject(&self, _id: &str) -> Result<(), String> {
        Err("not in this test".into())
    }
}

/// Files with a home folder of its own, and a window that has no page. The
/// tests of copy and move use it too.
pub(crate) struct Desk {
    pub(crate) root: PathBuf,
    pub(crate) home: PathBuf,
    sticks: Rc<Sticks>,
    bin: Rc<Bin>,
    files: Files,
    pub(crate) ctx: AppCtx,
    /// How often a page would have heard that its jobs changed.
    told: Rc<Cell<u32>>,
    /// The notifications.
    said: Rc<RefCell<Vec<String>>>,
    main: glib::MainContext,
    _dir: tempfile::TempDir,
}

impl Desk {
    pub(crate) fn new() -> Desk {
        Desk::after(|_| {})
    }

    /// `before`: what lies there already when Files starts.
    fn after(before: impl FnOnce(&Path)) -> Desk {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        for folder in ["home", "bin", "media", "mail"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        before(&root);
        let sticks = Rc::<Sticks>::default();
        let told = Rc::<Cell<u32>>::default();
        let said = Rc::<RefCell<Vec<String>>>::default();
        let undo = Rc::<RefCell<UndoStack>>::default();
        let (telling, saying) = (told.clone(), said.clone());
        let jobs = Jobs {
            tell: Box::new(move |_| telling.set(telling.get() + 1)),
            notify: Box::new(move |text| saying.borrow_mut().push(text)),
            ..Jobs::new(undo.clone(), root.join("state/files-jobs.json"))
        };
        let home = root.join("home");
        let bin = Rc::new(Bin(root.join("bin"), RefCell::default()));
        Desk {
            files: Files {
                undo,
                jobs: Rc::new(jobs),
                ..Files::with_parts(
                    bin.clone(),
                    sticks.clone(),
                    MediaDirs(vec![root.join("media")]),
                )
            },
            ctx: AppCtx::test(&home),
            root,
            home,
            sticks,
            bin,
            told,
            said,
            main: glib::MainContext::new(),
            _dir: dir,
        }
    }

    /// What the page gets for `call`.
    pub(crate) fn call<T: DeserializeOwned>(&mut self, call: AppCall) -> Result<T, String> {
        let drives = self.ctx.shared.drives.borrow().clone();
        self.ctx.roots = self.ctx.roots.with_drives(drives);
        let reply = self.main.block_on(self.files.handle(call, &self.ctx))?;
        Ok(serde_json::from_value(reply).unwrap())
    }

    pub(crate) fn token(&self, at: &Path) -> String {
        let target = TokenTarget::Path(at.to_path_buf());
        self.ctx.tokens.borrow_mut().issue(target)
    }

    fn target(&self, token: &str) -> TokenTarget {
        self.ctx.tokens.borrow().get(token).cloned().unwrap()
    }

    /// Puts a zip at `at`, seen from the folder all of the test is in.
    fn zip(&self, at: &str, zip: &Maker) -> String {
        let at = self.root.join(at);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, zip.bytes()).unwrap();
        self.token(&at)
    }

    fn look(&mut self, token: &str) -> Result<ZipView, String> {
        let token = token.to_owned();
        self.call(AppCall::FilesZipLook { token })
    }

    fn launch(&self, target: TokenTarget) -> Value {
        let launch = Launch {
            targets: vec![target],
            ..Launch::default()
        };
        let view = launch_view(&launch, &self.ctx.roots, &self.ctx.tokens);
        self.main.block_on(view)
    }

    /// Everything under `folder`, as paths in it.
    pub(crate) fn tree(&self, folder: &str) -> Vec<String> {
        fn add(top: &Path, at: &Path, all: &mut Vec<String>) {
            for entry in fs::read_dir(at).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                all.push(path.strip_prefix(top).unwrap().display().to_string());
                if entry.file_type().unwrap().is_dir() {
                    add(top, &path, all);
                }
            }
        }
        let top = self.root.join(folder);
        let mut all = Vec::new();
        add(&top, &top, &mut all);
        all.sort();
        all
    }
}

fn goa() -> Maker {
    Maker::of([
        Item::file("notes.txt", b"Bring the blue towel.\n"),
        Item::file("day 1/beach.txt", b"Sand everywhere.\n"),
    ])
}

const DAMAGED: &str = "This zip is damaged, so nothing was extracted.";
const GONE: &str = "The zip or its folder isn't there any more, so nothing was extracted.";
const NOTHING: &str = "There's nothing to undo.";

// ------------------------------------------------- shown, and nothing more

#[test]
fn opening_a_zip_writes_nothing() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let opened = desk.call(AppCall::FilesOpen {
        token: token.clone(),
    });
    assert_eq!(opened, Ok(OpenReply::Zip));
    let preview = desk.call(AppCall::FilesPreview {
        token: token.clone(),
    });
    assert_eq!(preview, Ok(Preview::Zip));
    assert!(desk.look(&token).is_ok());
    assert_eq!(desk.tree("home"), ["Goa trip.zip"]);
    assert_eq!(desk.tree("mail"), [""; 0]);
}

#[test]
fn a_word_file_is_not_a_zip() {
    let mut desk = Desk::new();
    for (name, zip) in [
        ("a.docx", false),
        ("b.epub", false),
        ("c.zip", true),
        ("a zip without an ending", true),
        ("d.txt", false),
    ] {
        let token = desk.zip(&format!("home/{name}"), &goa());
        let preview: Preview = desk.call(AppCall::FilesPreview { token }).unwrap();
        assert_eq!(preview == Preview::Zip, zip, "{name}");
    }
}

#[test]
fn a_look_says_what_is_inside() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let look = desk.look(&token).unwrap();
    assert_eq!((look.files, look.folders, look.size), (2, 1, 39));
    assert_eq!(look.names, ["day 1/beach.txt", "notes.txt"]);

    let many = Maker::of((1..=120).map(|n| Item::stored(format!("photo {n}.jpg"), b"x")));
    let token = desk.zip("home/many.zip", &many);
    let look = desk.look(&token).unwrap();
    assert_eq!(look.files, 120);
    assert_eq!(look.names.len(), 7);
    assert_eq!(look.names[6], "photo 7.jpg");

    fs::write(desk.home.join("bad.zip"), b"This is not a zip.").unwrap();
    let token = desk.token(&desk.home.join("bad.zip"));
    assert_eq!(desk.look(&token), Err(DAMAGED.into()));
    let token = desk.token(&desk.home.join("gone.zip"));
    assert!(desk.look(&token).is_err());
    let token = desk.token(&desk.home.clone());
    assert!(desk.look(&token).is_err());
}

#[test]
fn a_new_look_ends_the_one_before() {
    let mut desk = Desk::new();
    let first = desk.files.jobs.new_look(1);
    let other_window = desk.files.jobs.new_look(2);
    let second = desk.files.jobs.new_look(1);
    let ended = [&first, &second, &other_window].map(|stop| stop.load(Relaxed));
    assert_eq!(ended, [true, false, false]);
    desk.call::<Value>(AppCall::FilesZipLookStop).unwrap();
    let ended = [&first, &second, &other_window].map(|stop| stop.load(Relaxed));
    assert_eq!(ended, [true, true, false]);

    // A look that has to stop does.
    let token = desk.zip("home/Goa trip.zip", &goa());
    let zip = Source::of(&desk.ctx, &token).unwrap();
    let look = desk.main.block_on(read_list(&zip, first));
    assert_eq!(look.map(|_| ()), Err(STOPPED.into()));
}

#[test]
fn a_zip_from_outside_is_only_this_windows_own() {
    let mut desk = Desk::new();
    let token = desk.zip("mail/Goa trip.zip", &goa());
    let other = desk.zip("mail/other.zip", &goa());
    assert_eq!(desk.look(&token), Err(OUTSIDE.into()));
    desk.ctx.launch = vec![TokenTarget::Path(desk.root.join("mail/Goa trip.zip"))];
    assert_eq!(desk.look(&token).unwrap().files, 2);
    assert_eq!(desk.look(&other), Err(OUTSIDE.into()));
    // Not a file of anyone's, whatever was asked for.
    for at in ["/proc/self/status", "/dev/zero"] {
        desk.ctx.launch = vec![TokenTarget::Path(at.into())];
        let token = desk.token(Path::new(at));
        assert_eq!(desk.look(&token), Err(OUTSIDE.into()), "{at}");
    }
}

#[test]
fn launch_shows_the_zip_in_its_folder() {
    let desk = Desk::new();
    desk.zip("home/Post/Goa trip.zip", &goa());
    let at = desk.home.join("Post/Goa trip.zip");
    let uri = gio::File::for_path(&at).uri().to_string();
    for target in [TokenTarget::Path(at.clone()), TokenTarget::Uri(uri)] {
        let view = desk.launch(target);
        let folder = desk.target(view["folder"].as_str().unwrap());
        assert_eq!(folder, TokenTarget::Path(desk.home.join("Post")));
        let entry = &view["zip"]["entry"];
        assert_eq!(entry["name"], "Goa trip.zip");
        let zip = desk.target(entry["token"].as_str().unwrap());
        assert_eq!(zip, TokenTarget::Path(at.clone()));
        assert_eq!(view["zip"]["into"], Value::Null);
        assert_eq!(view["notice"], Value::Null);
    }
    assert_eq!(desk.tree("home"), ["Post", "Post/Goa trip.zip"]);
}

#[test]
fn launch_shows_a_zip_files_cannot_reach() {
    let mut desk = Desk::new();
    desk.zip("mail/Goa trip.zip", &goa());
    let at = TokenTarget::Path(desk.root.join("mail/Goa trip.zip"));
    let view = desk.launch(at.clone());
    assert_eq!(view["folder"], Value::Null);
    assert_eq!(view["notice"], Value::Null);
    // These tests have no Downloads folder, so it would be the home folder.
    assert_eq!(view["zip"]["into"], "Home");
    assert_eq!(view["zip"]["entry"]["name"], "Goa trip.zip");
    let token = view["zip"]["entry"]["token"].as_str().unwrap().to_owned();
    desk.ctx.launch = vec![at];
    assert_eq!(desk.look(&token).unwrap().files, 2);
    assert_eq!(desk.tree("mail"), ["Goa trip.zip"]);
}

#[test]
fn launch_with_anything_else_is_as_before() {
    let desk = Desk::new();
    fs::create_dir(desk.home.join("Post")).unwrap();
    fs::write(desk.home.join("Post/a.txt"), "a").unwrap();
    fs::write(desk.root.join("mail/a.txt"), "a").unwrap();
    for at in ["home/Post", "home/Post/a.txt"] {
        let view = desk.launch(TokenTarget::Path(desk.root.join(at)));
        let folder = desk.target(view["folder"].as_str().unwrap());
        assert_eq!(folder, TokenTarget::Path(desk.home.join("Post")), "{at}");
        assert_eq!(view["zip"], Value::Null);
    }
    for at in ["mail", "mail/a.txt", "mail/gone.zip"] {
        let view = desk.launch(TokenTarget::Path(desk.root.join(at)));
        assert_eq!(view["folder"], Value::Null, "{at}");
        assert_eq!(view["zip"], Value::Null, "{at}");
        assert_eq!(view["notice"], json!(NOT_A_FOLDER_HERE), "{at}");
    }
}

// ----------------------------------------------------------------- the jobs

/// What a test does while a job is at work, on the job's own thread.
pub(super) type Meanwhile = Box<dyn FnMut(&Far, Progress) + Send>;

pub(super) fn meanwhile(far: &Far, p: Progress) {
    if let Some(does) = far.meanwhile.lock().unwrap().as_mut() {
        does(far, p);
    }
}

impl Desk {
    fn extract(&mut self, token: &str) -> Result<ExtractReply, String> {
        self.call(AppCall::FilesZipExtract {
            token: token.to_owned(),
            anyway: false,
        })
    }

    fn start(&mut self, token: &str) {
        assert_eq!(self.extract(token), Ok(ExtractReply::Started));
    }

    /// Starts, and does `what` as soon as `files` files are out.
    fn start_and(&mut self, token: &str, files: u32, what: impl FnOnce(&Far) + Send + 'static) {
        let gate = self.files.jobs.gate.clone();
        let shut = gate.lock().unwrap();
        self.start(token);
        self.once(files, what);
        drop(shut);
    }

    /// Does `what` as soon as the first job is done with `files` files.
    fn once(&self, files: u32, what: impl FnOnce(&Far) + Send + 'static) {
        let mut what = Some(what);
        let does = move |far: &Far, p: Progress| {
            if p.files >= files
                && let Some(what) = what.take()
            {
                what(far);
            }
        };
        let far = self.files.jobs.line.borrow()[0].far.clone();
        *far.meanwhile.lock().unwrap() = Some(Box::new(does));
    }

    /// Plugs a stick in, or pulls them all out.
    pub(crate) fn stick(&mut self, at: Option<&Path>) {
        *self.sticks.0.borrow_mut() = at.into_iter().map(Path::to_path_buf).collect();
        self.call::<Value>(AppCall::FilesDrives).unwrap();
    }

    /// Plugs in a stick at each of `at`.
    pub(crate) fn sticks(&mut self, at: &[&Path]) {
        *self.sticks.0.borrow_mut() = at.iter().map(|p| p.to_path_buf()).collect();
        self.call::<Value>(AppCall::FilesDrives).unwrap();
    }

    /// `at` is on a drive that has no Bin.
    pub(crate) fn no_bin(&self, at: &Path) {
        self.bin.1.borrow_mut().push(at.to_path_buf());
    }

    /// What Undo says, and how much it took back.
    pub(crate) fn undo(&mut self, call: AppCall) -> (String, u32) {
        let undone: FilesDone = self.call(call).unwrap();
        (undone.message, undone.count)
    }

    fn until(&self, what: &str, is_so: impl Fn(&Desk) -> bool) {
        let from = Instant::now();
        while !is_so(self) {
            assert!(from.elapsed() < Duration::from_secs(120), "never: {what}");
            let a_moment = glib::timeout_future(Duration::from_millis(2));
            self.main.block_on(a_moment);
        }
    }

    fn jobs(&mut self) -> JobsView {
        self.call(AppCall::FilesJobs).unwrap()
    }

    /// Waits for all the jobs, and gives what the page is told of them.
    fn ends(&mut self) -> Vec<JobEnd> {
        self.until("the jobs end", |d| d.files.jobs.line.borrow().is_empty());
        let view = self.jobs();
        assert!(view.jobs.is_empty());
        // A result is given once.
        assert_eq!(self.jobs(), JobsView::default());
        view.ended
    }

    /// The same, and nothing is left that isn't whole.
    fn results(&mut self) -> Vec<JobEnd> {
        let ended = self.ends();
        assert_eq!(self.parts(), [""; 0]);
        ended
    }

    /// What every job said, in their order.
    fn messages(&mut self) -> Vec<String> {
        self.results().into_iter().map(|e| e.message).collect()
    }

    fn parts(&self) -> Vec<String> {
        read_parts(&self.root.join("state/files-jobs.json"))
    }
}

#[test]
fn extract_then_undo() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    desk.start(&token);
    let mut results = desk.results();
    let end = results.pop().unwrap();
    assert!(results.is_empty());
    assert_eq!(end.message, "Goa trip is ready.");
    assert!(end.undoable);
    let made = end.made.unwrap();
    assert_eq!((made.name.as_str(), made.is_dir), ("Goa trip", true));
    let folder = desk.home.join("Goa trip");
    assert_eq!(desk.target(&made.token), TokenTarget::Path(folder.clone()));
    let place = desk.target(&end.place.unwrap());
    assert_eq!(place, TokenTarget::Place("home".into()));
    let whole = ["day 1", "day 1/beach.txt", "notes.txt"];
    assert_eq!(desk.tree("home/Goa trip"), whole);
    let notes = fs::read_to_string(folder.join("notes.txt")).unwrap();
    assert_eq!(notes, "Bring the blue towel.\n");

    // What was put in it since goes with it.
    fs::write(folder.join("mine.txt"), "mine").unwrap();
    let undone: FilesDone = desk.call(AppCall::FilesJobUndo { job: end.job }).unwrap();
    assert_eq!((undone.message.as_str(), undone.count), ("Undone.", 1));
    assert_eq!(desk.tree("home"), ["Goa trip.zip"]);
    assert!(desk.root.join("bin/Goa trip/mine.txt").is_file());
    // Once, and Ctrl+Z has nothing left to take back.
    for call in [
        AppCall::FilesJobUndo { job: end.job },
        AppCall::FilesJobUndo { job: 99 },
        AppCall::FilesUndo,
    ] {
        assert_eq!(desk.undo(call), (NOTHING.into(), 0));
    }
}

#[test]
fn a_job_is_undone_by_its_own_number() {
    let mut desk = Desk::new();
    let mut jobs = Vec::new();
    for name in ["one", "two", "three"] {
        let token = desk.zip(&format!("home/{name}.zip"), &goa());
        desk.start(&token);
        jobs.push(desk.results().pop().unwrap().job);
    }
    let undone: FilesDone = desk.call(AppCall::FilesJobUndo { job: jobs[0] }).unwrap();
    assert_eq!(undone.message, "Undone.");
    let left = |desk: &Desk| {
        let all = ["one", "two", "three"].into_iter();
        let there = all.filter(|n| desk.home.join(n).is_dir());
        there.collect::<Vec<_>>()
    };
    assert_eq!(left(&desk), ["two", "three"]);
    // Ctrl+Z goes on from the newest.
    desk.call::<FilesDone>(AppCall::FilesUndo).unwrap();
    assert_eq!(left(&desk), ["two"]);
}

/// The same zip again makes a folder with the same name, when the first one is
/// gone. The first one's Undo doesn't take that for its own.
#[test]
fn an_old_undo_leaves_a_new_folder_alone() {
    for by_hand in [false, true] {
        let mut desk = Desk::new();
        let token = desk.zip("home/Goa trip.zip", &goa());
        let folder = desk.home.join("Goa trip");
        desk.start(&token);
        let first = desk.results().pop().unwrap().job;
        if by_hand {
            fs::rename(&folder, desk.home.join("Mine")).unwrap();
        } else {
            assert_eq!(desk.undo(AppCall::FilesUndo), ("Undone.".into(), 1));
            fs::remove_dir_all(desk.root.join("bin/Goa trip")).unwrap();
            // A folder the person puts there isn't taken for it either.
            fs::create_dir(&folder).unwrap();
            let undone = desk.undo(AppCall::FilesJobUndo { job: first });
            assert_eq!(undone, (NOTHING.into(), 0));
            fs::remove_dir(&folder).unwrap();
        }
        desk.start(&token);
        let second = desk.results().pop().unwrap().job;
        let undone = desk.undo(AppCall::FilesJobUndo { job: first });
        assert_eq!(undone, (NOTHING.into(), 0));
        assert!(folder.join("notes.txt").is_file());
        let undone = desk.undo(AppCall::FilesJobUndo { job: second });
        assert_eq!(undone, ("Undone.".into(), 1));
        assert!(!folder.exists());
        assert_eq!(desk.home.join("Mine").exists(), by_hand);
    }
}

#[test]
fn another_stick_in_the_same_place_is_not_touched() {
    let mut desk = Desk::new();
    let stick = desk.root.join("media/STICK");
    let here = desk.zip("home/one.zip", &goa());
    let there = desk.zip("media/STICK/Goa trip.zip", &goa());
    desk.stick(Some(&stick));
    desk.start(&here);
    desk.start(&there);
    let job = desk.results()[1].job;
    desk.stick(None);
    // The next one has a folder with that name too.
    desk.stick(Some(&stick));
    let undone = desk.undo(AppCall::FilesJobUndo { job });
    assert_eq!(undone, (NOTHING.into(), 0));
    // Ctrl+Z says why, and doesn't take back something older instead.
    let undone = desk.undo(AppCall::FilesUndo);
    assert_eq!(undone, (ops::DRIVE_IS_GONE.into(), 0));
    assert!(stick.join("Goa trip/notes.txt").is_file());
    assert!(desk.home.join("one").is_dir());
    assert_eq!(desk.undo(AppCall::FilesUndo), ("Undone.".into(), 1));
    assert!(!desk.home.join("one").exists());
}

#[test]
fn the_same_zip_is_not_started_twice() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&token);
    desk.start(&token);
    assert_eq!(desk.jobs().jobs.len(), 1);
    drop(shut);
    assert_eq!(desk.messages(), ["Goa trip is ready."]);
    // Asked again later, it comes out again, and replaces nothing.
    desk.start(&token);
    assert_eq!(desk.messages(), ["Goa trip (2) is ready."]);
}

#[test]
fn the_second_waits_and_both_finish() {
    let mut desk = Desk::new();
    let one = desk.zip("home/one.zip", &goa());
    let two = desk.zip("home/Post/two.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&one);
    desk.start(&two);
    let jobs = desk.jobs().jobs;
    let seen: Vec<_> = jobs.iter().map(|j| (j.title.as_str(), j.state)).collect();
    let wanted = [
        ("Extracting one.zip", JobState::Running),
        ("Extracting two.zip", JobState::Waiting),
    ];
    assert_eq!(seen, wanted);
    assert_eq!((jobs[0].files, jobs[0].of, jobs[0].percent), (0, 2, 0));
    drop(shut);
    assert_eq!(desk.messages(), ["one is ready.", "two is ready."]);
    assert!(desk.home.join("Post/two/notes.txt").is_file());
}

#[test]
fn only_so_many_wait() {
    let mut desk = Desk::new();
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    for n in 0..=MAX_WAITING {
        let token = desk.zip(&format!("home/{n}.zip"), &goa());
        desk.start(&token);
    }
    let token = desk.zip("home/last.zip", &goa());
    assert_eq!(desk.extract(&token), Err(FULL_LINE.into()));
    drop(shut);
    assert_eq!(desk.results().len(), MAX_WAITING + 1);
}

#[test]
fn a_waiting_job_can_be_cancelled() {
    let mut desk = Desk::new();
    let one = desk.zip("home/one.zip", &goa());
    let two = desk.zip("home/two.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&one);
    desk.start(&two);
    let job = desk.jobs().jobs[1].job;
    desk.call::<Value>(AppCall::FilesJobCancel { job }).unwrap();
    let view = desk.jobs();
    assert_eq!(view.jobs.len(), 1);
    assert_eq!(
        (view.ended[0].job, view.ended[0].message.as_str()),
        (job, STOPPED)
    );
    drop(shut);
    assert_eq!(desk.messages(), ["one is ready."]);
    assert!(!desk.home.join("two").exists());
}

#[test]
fn cancel_leaves_nothing_behind() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&token);
    let job = desk.jobs().jobs[0].job;
    desk.call::<Value>(AppCall::FilesJobCancel { job }).unwrap();
    assert_eq!(desk.jobs().jobs[0].state, JobState::Stopping);
    // Asked again meanwhile, it is a new job.
    desk.start(&token);
    drop(shut);
    assert_eq!(desk.messages(), [STOPPED, "Goa trip is ready."]);
    // There is nothing of it to undo, and one press too many does nothing.
    let undone = desk.undo(AppCall::FilesJobUndo { job });
    assert_eq!(undone, (NOTHING.into(), 0));
    desk.call::<Value>(AppCall::FilesJobCancel { job }).unwrap();
    let top: Vec<_> = fs::read_dir(&desk.home).unwrap().collect();
    assert_eq!(top.len(), 2);
}

#[test]
fn cancel_halfway_leaves_nothing_behind() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let (say, at_work) = mpsc::channel();
    let (go_on, wait) = mpsc::channel::<()>();
    desk.start_and(&token, 1, move |_| {
        say.send(()).unwrap();
        wait.recv().unwrap();
    });
    desk.until("the job is halfway", |_| at_work.try_recv().is_ok());
    assert_eq!(fs::read_dir(half_made(&desk.home)).unwrap().count(), 1);
    assert_eq!(desk.parts().len(), 1);
    let now = desk.jobs().jobs.remove(0);
    assert_eq!((now.state, now.files), (JobState::Running, 1));
    desk.call::<Value>(AppCall::FilesJobCancel { job: now.job })
        .unwrap();
    assert_eq!(desk.jobs().jobs[0].state, JobState::Stopping);
    go_on.send(()).unwrap();
    assert_eq!(desk.messages(), [STOPPED]);
    assert_eq!(desk.tree("home"), ["Goa trip.zip"]);
}

#[test]
fn cancel_does_not_wait_for_a_slow_disk() {
    let (done, slow) = mpsc::channel::<()>();
    let asked = Cell::new(0);
    let go_on = || {
        asked.set(asked.get() + 1);
        asked.get() < 3
    };
    let stopped = or_stop(move || slow.recv(), &go_on);
    assert!(matches!(stopped, Err(ZipError::Stopped)), "{stopped:?}");
    drop(done);
    assert!(matches!(or_stop(|| 7, &|| true), Ok(7)));
}

#[test]
fn a_huge_zip_asks_first() {
    let mut desk = Desk::new();
    let huge = Maker::of([Item::file("zeros", b"").says(1_100_000_000)]);
    let token = desk.zip("home/zeros.zip", &huge);
    let bytes = zips::size_words(huge.bytes().len() as u64);
    let ask = ExtractReply::Ask {
        message: format!("This {bytes} zip holds 1.1 GB. Extract it anyway?"),
    };
    assert_eq!(desk.extract(&token), Ok(ask.clone()));
    // Before any folder is picked, too.
    let to = AppCall::FilesZipExtractTo {
        token: token.clone(),
        anyway: false,
    };
    assert_eq!(desk.call(to), Ok(ask));
    assert_eq!(desk.jobs(), JobsView::default());
    let anyway = AppCall::FilesZipExtract {
        token,
        anyway: true,
    };
    assert_eq!(desk.call(anyway), Ok(ExtractReply::Started));
    // It held less than it said.
    assert_eq!(desk.messages(), [DAMAGED]);
    assert_eq!(desk.tree("home"), ["zeros.zip"]);
}

/// Nobody was asked about the one that is in its place now.
#[test]
fn a_zip_that_turned_huge_while_it_waited_is_left_alone() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&token);
    let huge = Maker::of([Item::file("zeros", b"").says(1_100_000_000)]);
    desk.zip("home/Goa trip.zip", &huge);
    drop(shut);
    assert_eq!(desk.messages(), [GONE]);
    assert_eq!(desk.tree("home"), ["Goa trip.zip"]);
}

#[test]
fn no_room_says_why_and_never_asks() {
    let mut desk = Desk::new();
    let huge = Maker::of([Item::file("zeros", b"").says(1 << 50)]);
    let token = desk.zip("home/zeros.zip", &huge);
    let why = desk.extract(&token).unwrap_err();
    assert!(why.starts_with("This zip needs 1.1 PB, and only "), "{why}");
    assert_eq!(desk.jobs(), JobsView::default());
}

#[test]
fn a_waiting_job_whose_folder_is_gone_says_so() {
    let mut desk = Desk::new();
    let first = desk.zip("home/one.zip", &goa());
    let gone = desk.zip("home/Gone/two.zip", &goa());
    desk.zip("home/three.zip", &goa());
    let (inbox, mail) = (desk.home.join("Inbox"), desk.root.join("mail"));
    fs::create_dir(&inbox).unwrap();
    symlink(desk.home.join("three.zip"), inbox.join("three.zip")).unwrap();
    let moved = desk.token(&inbox.join("three.zip"));
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    for token in [&first, &gone, &moved] {
        desk.start(token);
    }
    fs::remove_dir_all(desk.home.join("Gone")).unwrap();
    // A link in the folder's place isn't followed.
    fs::remove_dir_all(&inbox).unwrap();
    symlink(&mail, &inbox).unwrap();
    drop(shut);
    assert_eq!(desk.messages(), ["one is ready.", GONE, GONE]);
    assert_eq!(desk.tree("mail"), [""; 0]);
}

#[test]
fn a_pulled_stick_says_so() {
    let mut desk = Desk::new();
    let stick = desk.root.join("media/STICK");
    let token = desk.zip("media/STICK/Goa trip.zip", &goa());
    desk.stick(Some(&stick));
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&token);
    fs::remove_dir_all(&stick).unwrap();
    desk.sticks.0.borrow_mut().clear();
    drop(shut);
    assert_eq!(desk.messages(), [DRIVE_GONE]);
}

/// What was half-made may still be on the stick: it stays on the list, also
/// when the person said Cancel just before.
#[test]
fn a_stick_pulled_halfway_says_so() {
    for cancelled in [false, true] {
        let mut desk = Desk::new();
        let stick = desk.root.join("media/STICK");
        let token = desk.zip("media/STICK/Goa trip.zip", &goa());
        desk.stick(Some(&stick));
        let (at, (say, part)) = (stick.clone(), mpsc::channel());
        desk.start_and(&token, 1, move |far| {
            say.send(half_made(&at)).unwrap();
            fs::remove_dir_all(&at).unwrap();
            far.stop.store(cancelled, Relaxed);
        });
        // Files hears of it after the job's first error.
        desk.sticks.0.borrow_mut().clear();
        let said: Vec<_> = desk.ends().into_iter().map(|e| e.message).collect();
        assert_eq!(said, [if cancelled { STOPPED } else { DRIVE_GONE }]);
        let left: Vec<_> = desk.parts().iter().map(|p| part_at(p).unwrap()).collect();
        assert_eq!(left, [part.recv().unwrap()]);
        assert!(!stick.exists());
    }
}

/// As no drive does.
#[test]
fn a_network_folder_is_not_disconnected_while_files_come_out() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let share = TokenTarget::Uri("smb://nas/photos".into());
    let share = desk.ctx.tokens.borrow_mut().issue(share);
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&token);
    desk.until("the job runs", |d| d.told.get() > 0);
    let eject = AppCall::FilesEject { token: share };
    assert_eq!(desk.call::<Value>(eject), Err(STILL_COPYING.into()));
    drop(shut);
    desk.results();
}

#[test]
fn what_a_job_leaves_on_a_stick_stays_on_the_list() {
    let desk = Desk::new();
    let part = desk.root.join("media/STICK/.Goa trip.1a2b.pikko-part");
    let jobs = &desk.files.jobs;
    jobs.parts.add(&part);
    // Its disk is gone, and the list is read again at the next start.
    jobs.parts.forget(&part);
    jobs.parts.clean(&desk.parts());
    assert_eq!(desk.parts().len(), 1);
    assert_eq!(part_at(&desk.parts()[0]), Some(part.clone()));
    // It is back.
    fs::create_dir_all(part.join("day 1")).unwrap();
    jobs.parts.forget(&part);
    assert_eq!(desk.parts().len(), 1);
    jobs.parts.clean(&desk.parts());
    assert_eq!(desk.parts(), [""; 0]);
    assert_eq!(desk.tree("media"), ["STICK"]);
}

#[test]
fn what_a_crash_left_is_removed_and_nothing_else() {
    let uri = |at: &Path| glib::filename_to_uri(at, None).unwrap().to_string();
    let mut desk = Desk::after(|root| {
        let home = root.join("home");
        for part in [
            ".Goa trip.1a2b.pikko-part/day 1",
            ".mine.pikko-part",
            "mine.pikko-part",
            "Documents",
        ] {
            fs::create_dir_all(home.join(part)).unwrap();
            fs::write(home.join(part).join("a.txt"), "a").unwrap();
        }
        fs::write(home.join(".Report.zip.1a2b.pikko-part"), "PK").unwrap();
        let link = home.join(".link.pikko-part");
        std::os::unix::fs::symlink(home.join("Documents"), link).unwrap();
        let list = [
            uri(&home.join(".Goa trip.1a2b.pikko-part")),
            uri(&home.join(".Report.zip.1a2b.pikko-part")),
            uri(&home.join("Documents")),
            uri(&home.join("mine.pikko-part")),
            uri(&home.join(".link.pikko-part")),
            uri(&root.join("media/GONE/.Goa trip.1a2b.pikko-part")),
            "nonsense".to_owned(),
        ];
        fs::create_dir(root.join("state")).unwrap();
        let list = serde_json::to_vec(&list).unwrap();
        fs::write(root.join("state/files-jobs.json"), list).unwrap();
    });
    assert_eq!(desk.parts().len(), 7);
    desk.call::<Value>(AppCall::FilesPlaces).unwrap();
    desk.until("the list is short", |d| d.parts().len() < 7);
    // A link is no job's, and the disk of the last one isn't there.
    let left = [
        uri(&desk.home.join(".link.pikko-part")),
        uri(&desk.root.join("media/GONE/.Goa trip.1a2b.pikko-part")),
    ];
    assert_eq!(desk.parts(), left);
    let there = [
        ".link.pikko-part",
        ".mine.pikko-part",
        ".mine.pikko-part/a.txt",
        "Documents",
        "Documents/a.txt",
        "mine.pikko-part",
        "mine.pikko-part/a.txt",
    ];
    assert_eq!(desk.tree("home"), there);
}

#[test]
fn bin_and_snap_in_the_home_folder_get_a_number() {
    let mut desk = Desk::new();
    for (at, made) in [
        ("home/bin.zip", "bin (2)"),
        ("home/snap.zip", "snap (2)"),
        ("home/Post/bin.zip", "bin"),
        ("home/Post/snap.zip", "snap"),
    ] {
        let token = desk.zip(at, &goa());
        desk.start(&token);
        assert_eq!(desk.messages(), [format!("{made} is ready.")]);
    }
    assert!(!desk.home.join("bin").exists());
    assert!(!desk.home.join("snap").exists());
}

#[test]
fn a_link_to_a_zip_comes_out_beside_the_link() {
    let mut desk = Desk::new();
    desk.zip("home/Post/a3f9.zip", &goa());
    let link = desk.home.join("Goa trip.zip");
    symlink(desk.home.join("Post/a3f9.zip"), &link).unwrap();
    let token = desk.token(&link);
    desk.start(&token);
    assert_eq!(desk.messages(), ["Goa trip is ready."]);
    assert!(desk.home.join("Goa trip/notes.txt").is_file());
}

#[test]
fn a_zip_from_outside_comes_out_in_the_persons_files() {
    let mut desk = Desk::new();
    let token = desk.zip("mail/Goa trip.zip", &goa());
    assert_eq!(desk.extract(&token), Err(OUTSIDE.into()));
    desk.ctx.launch = vec![TokenTarget::Path(desk.root.join("mail/Goa trip.zip"))];
    desk.start(&token);
    assert_eq!(desk.messages(), ["Goa trip is ready."]);
    assert!(desk.home.join("Goa trip/notes.txt").is_file());
    assert_eq!(desk.tree("mail"), ["Goa trip.zip"]);
}

#[test]
fn a_folder_files_cannot_show_is_not_picked() {
    let desk = Desk::new();
    let (post, mail) = (desk.home.join("Post"), desk.root.join("mail"));
    fs::create_dir(&post).unwrap();
    fs::write(desk.home.join("a.txt"), "a").unwrap();
    symlink(&mail, desk.home.join("link")).unwrap();
    assert_eq!(picked(&desk.ctx, &post), Ok(post.clone()));
    for (at, why) in [
        (mail, OUTSIDE),
        (desk.home.join("link"), LINK_OUTSIDE),
        (desk.home.join("a.txt"), NOT_A_FOLDER),
    ] {
        assert_eq!(picked(&desk.ctx, &at), Err(why.into()));
    }
}

#[test]
fn progress_comes_at_most_five_times_a_second() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    let from = Instant::now();
    desk.start(&token);
    let far = desk.files.jobs.line.borrow()[0].far.clone();
    let a_while = |ms| {
        let time = glib::timeout_future(Duration::from_millis(ms));
        desk.main.block_on(time);
    };
    // Nothing yet: a small zip shows only its result.
    a_while(50);
    let told = desk.told.get();
    assert!(told == 0 || from.elapsed() >= TICK);
    for _ in 0..100 {
        far.bytes.fetch_add(1, Relaxed);
        a_while(10);
    }
    let most = from.elapsed().as_millis() as u32 / 200 + 1;
    let told = desk.told.get();
    assert!((2..=most).contains(&told), "{told} of {most}");
    // And it is quiet while nothing changes.
    a_while(300);
    let told = desk.told.get();
    a_while(500);
    assert_eq!(desk.told.get(), told);
    drop(shut);
    desk.results();
}

#[test]
fn a_new_window_takes_over_the_jobs_of_a_closed_one() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &goa());
    let gate = desk.files.jobs.gate.clone();
    let shut = gate.lock().unwrap();
    desk.start(&token);
    // The window of these tests counts as closed.
    desk.ctx.win_id = 2;
    assert_eq!(desk.jobs().jobs.len(), 1);
    drop(shut);
    assert_eq!(desk.messages(), ["Goa trip is ready."]);
}

#[test]
fn someone_without_a_page_gets_a_notification() {
    let mut desk = Desk::new();
    let links = [Item::link("a", "/etc"), Item::link("b", "/etc")];
    let token = desk.zip(
        "home/Goa trip.zip",
        &Maker::of(goa().items.into_iter().chain(links)),
    );
    desk.start(&token);
    let ready = "Goa trip is ready. 2 links were left out.";
    assert_eq!(desk.messages(), [ready]);
    let mut bad = goa();
    bad.items[0].crc ^= 1;
    let token = desk.zip("home/bad.zip", &bad);
    desk.start(&token);
    assert_eq!(desk.messages(), [DAMAGED]);
    let said = [ready.to_owned(), format!("bad.zip: {DAMAGED}")];
    assert_eq!(*desk.said.borrow(), said);
}

// ---------------------------------------- others write there at the same time

/// Four files, and two folders that have a date.
fn four() -> Maker {
    Maker::of([
        Item::file("a.txt", b"1"),
        Item::folder("x/"),
        Item::file("x/1", b"2"),
        Item::folder("x/y/"),
        Item::file("x/y/2", b"3"),
        Item::file("x/y/3", b"4"),
    ])
}

/// The folder in `at` that a job is filling.
fn half_made(at: &Path) -> PathBuf {
    let mut all = fs::read_dir(at).unwrap().map(|e| e.unwrap().path());
    all.find(|p| p.to_str().unwrap().ends_with(PART)).unwrap()
}

/// Another folder, where no job may go.
struct Mail(PathBuf);

/// All that is in it.
const MAIL: [&str; 2] = ["y", "y/keep.txt"];

impl Mail {
    fn of(desk: &Desk) -> Mail {
        let mail = Mail(desk.root.join("mail"));
        fs::create_dir(mail.0.join("y")).unwrap();
        fs::write(mail.0.join("y/keep.txt"), "mine").unwrap();
        mail
    }

    /// When it changed, and the folder in it.
    fn dates(&self) -> [SystemTime; 2] {
        ["", "y"].map(|at| fs::metadata(self.0.join(at)).unwrap().modified().unwrap())
    }
}

#[test]
fn a_link_in_a_folders_place_is_not_followed() {
    // What is still to come is the folder `x/y`, the file `x/y/3`, or only
    // the dates.
    for (files, says) in [(2, GONE), (3, GONE), (4, "Goa trip is ready.")] {
        let mut desk = Desk::new();
        let token = desk.zip("home/Goa trip.zip", &four());
        let mail = Mail::of(&desk);
        let dates = mail.dates();
        let (home, to) = (desk.home.clone(), mail.0.clone());
        desk.start_and(&token, files, move |_| {
            let part = half_made(&home);
            fs::rename(part.join("x"), part.join("z")).unwrap();
            symlink(to, part.join("x")).unwrap();
        });
        assert_eq!(desk.messages(), [says], "{files}");
        assert_eq!(desk.tree("mail"), MAIL);
        assert_eq!(mail.dates(), dates);
        if says == GONE {
            assert_eq!(desk.tree("home"), ["Goa trip.zip"]);
        }
    }
}

#[test]
fn a_pipe_in_a_folders_place_is_not_waited_for() {
    let mut desk = Desk::new();
    let token = desk.zip("home/Goa trip.zip", &four());
    let home = desk.home.clone();
    desk.start_and(&token, 4, move |_| {
        let part = half_made(&home);
        fs::rename(part.join("x"), part.join("z")).unwrap();
        rustix::fs::mkfifoat(CWD, part.join("x"), Mode::RWXU).unwrap();
    });
    assert_eq!(desk.messages(), ["Goa trip is ready."]);
}

/// The folder the zip is in gets another name, and perhaps something else its
/// old one. The files don't go there, and what was half-made goes away where
/// the folder is now.
#[test]
fn a_folder_that_moves_meanwhile_keeps_nothing_half_made() {
    for files in [1, 4] {
        for instead in ["nothing", "a link", "a folder"] {
            let mut desk = Desk::new();
            let token = desk.zip("home/Inbox/Goa trip.zip", &four());
            let mail = Mail::of(&desk).0;
            let [inbox, old] = ["Inbox", "Old"].map(|n| desk.home.join(n));
            desk.start_and(&token, files, move |_| {
                fs::rename(&inbox, old).unwrap();
                match instead {
                    "a link" => symlink(mail, inbox).unwrap(),
                    "a folder" => fs::create_dir(inbox).unwrap(),
                    _ => {}
                }
            });
            let said: Vec<_> = desk.ends().into_iter().map(|e| e.message).collect();
            assert_eq!(said, [GONE], "{files} {instead}");
            assert_eq!(desk.tree("home/Old"), ["Goa trip.zip"]);
            assert_eq!(desk.tree("mail"), MAIL);
            if instead == "a folder" {
                assert_eq!(desk.tree("home/Inbox"), [""; 0]);
            }
        }
    }
}

#[test]
fn nothing_is_reached_through_a_link() {
    let desk = Desk::new();
    let mail = Mail::of(&desk);
    let dates = mail.dates();
    let disk = Place::open(&desk.home).unwrap();
    let [new, link, near] = ["new", "link", "near"].map(|n| desk.home.join(n));
    fs::create_dir_all(new.join("y")).unwrap();
    symlink(&mail.0, &link).unwrap();
    symlink("new", &near).unwrap();
    let no = |done: io::Result<()>| assert_eq!(done.unwrap_err().kind(), io::ErrorKind::NotFound);
    for at in [
        // A link that leads out, somewhere on the way and as the last folder;
        // one that stays in the folder the job is for; and places outside.
        link.join("y"),
        link.clone(),
        near.join("y"),
        mail.0.clone(),
        desk.home.join("new/../../mail"),
    ] {
        no(disk.make_file(&at.join("a"), 0o600).map(drop));
        no(disk.make_folder(&at.join("a"), 0o700));
        no(disk.rename(&new, &at.join("a")));
        no(disk.rename(&at.join("keep.txt"), &desk.home.join("a")));
        no(disk.date_folder(&at, SystemTime::UNIX_EPOCH));
        disk.remove_file(&at.join("keep.txt"));
        disk.remove_folder(&at.join("y"));
        disk.remove_folder(&at);
    }
    assert_eq!(desk.tree("mail"), MAIL);
    assert_eq!(mail.dates(), dates);
    // Told to remove a link, it removes the link.
    assert_eq!(desk.tree("home"), ["near", "new", "new/y"]);
    // And no folder is opened through one.
    symlink(&desk.home, desk.root.join("short")).unwrap();
    assert!(Place::open(&desk.root.join("short")).is_err());
    assert!(Place::open(&desk.root.join("short/new")).is_err());
    assert!(Place::open(&new).is_ok());
}

#[test]
fn a_new_name_never_replaces_anything() {
    let desk = Desk::new();
    let disk = Place {
        zone: glib::TimeZone::utc(),
        ..Place::open(&desk.home).unwrap()
    };
    let [new, old, free] = ["new", "old", "free"].map(|n| desk.home.join(n));
    // Also on a disk that can't be told not to replace.
    for slow in [false, true] {
        let rename = |from: &Path, to: &Path| {
            if !slow {
                return disk.rename(from, to);
            }
            let ((from, old), (to, new)) = (disk.around(from)?, disk.around(to)?);
            take_name(&from, old, &to, new)
        };
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        let taken = rename(&new, &old).unwrap_err();
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        rename(&new, &free).unwrap();
        assert!(free.is_dir());
        assert_eq!(desk.tree("home"), ["free", "old"]);
        // A zip, where there is a folder or a file.
        fs::write(&new, "new").unwrap();
        for (at, has) in [(&old, None), (&free, Some("mine"))] {
            if let Some(text) = has {
                fs::remove_dir(at).unwrap();
                fs::write(at, text).unwrap();
            }
            let taken = rename(&new, at).unwrap_err();
            assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(at).ok().as_deref(), has);
        }
        fs::remove_file(&free).unwrap();
        rename(&new, &free).unwrap();
        assert_eq!(fs::read_to_string(&free).unwrap(), "new");
        assert_eq!(desk.tree("home"), ["free", "old"]);
        fs::remove_file(&free).unwrap();
        // Nothing is made when there is nothing to give a name to.
        rename(&new, &free).unwrap_err();
        assert_eq!(desk.tree("home"), ["old"]);
        fs::remove_dir(&old).unwrap();
    }
    assert!(Disk::free(&disk, &desk.home).is_some_and(|free| free > 0));

    let day = |month, day| LocalTime {
        year: 2025,
        month,
        day,
        hour: 9,
        minute: 30,
        second: 20,
    };
    assert_eq!(disk.local_time(day(7, 14)), Some(1_752_485_420));
    assert_eq!(disk.local_time(day(2, 30)), None);
    // The other way round, also before 1970, and where no clock goes.
    assert_eq!(disk.clock(1_752_485_420), Some(day(7, 14)));
    assert_eq!(disk.clock(-1).map(|t| (t.year, t.second)), Some((1969, 59)));
    assert_eq!(disk.clock(i64::MAX), None);
}
