//! Making risky changes undoable: btrfs snapshots where available, otherwise
//! smaller-scope undo (staged files, remembered settings).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::appsrc_runner::AppSourceRunner;
use crate::computer::pap::undo::{AppUndo, ScreenToken};
use crate::platform::Platform;
use crate::tool::{ActionPlan, Outcome};

#[derive(Debug, thiserror::Error)]
pub enum UndoError {
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Unavailable(String),
    /// A helper program isn't installed. `detail` is the text shown as usual.
    #[error("{detail}")]
    CommandMissing { prog: String, detail: String },
    /// This restore point can never be used (files gone, or a conflict the user
    /// must sort out), so it is skipped from now on.
    #[error("{0}")]
    Unrecoverable(String),
    /// Something was changed and could not be fully put back.
    #[error("{0}")]
    PartiallyChanged(String),
    /// Not now: what this undo needs is busy (an app's undo while a screen
    /// session runs). Nothing was tried and nothing stands in for it; it
    /// can be undone later.
    #[error("{0}")]
    NotNow(String),
}

impl From<io::Error> for UndoError {
    fn from(e: io::Error) -> Self {
        UndoError::Failed(format!("A file operation didn't work ({})", plain_io(&e)))
    }
}

/// What went wrong with a file, in words for someone who has never used
/// Linux. Never the system's own text ("os error 13").
pub fn plain_io(e: &io::Error) -> String {
    // An error this crate made itself ("it contains a special file I can't
    // copy") already says it in plain words; only the system's are mapped.
    if e.raw_os_error().is_none() && e.get_ref().is_some() {
        return e.to_string();
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied => "I'm not allowed to change it",
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "the disk is full",
        io::ErrorKind::NotFound => "it isn't there",
        io::ErrorKind::ReadOnlyFilesystem => "that place is read-only",
        _ => "something unexpected went wrong",
    }
    .to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: String,
    pub label: String,
    pub created: SystemTime,
    pub kind: SnapshotKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SnapshotKind {
    System,
    /// Pairs of (original path, staged path).
    Files {
        staged: Vec<(PathBuf, PathBuf)>,
    },
    Setting {
        key: String,
        previous: String,
    },
    /// New files a change made. Undo moves them to the safe folder (never
    /// deletes them). Empty until the change has run.
    Created {
        created: Vec<PathBuf>,
    },
    /// A change to an app Pikko made. Undo needs the made-apps store.
    MadeApp {
        app: String,
        step: MadeAppStep,
    },
    /// An app installed from Ubuntu, the Snap Store or Flathub (or removed).
    /// Undo runs `step` through the same backend that did the change.
    SourceApp {
        app: pikko_appsrc::AppRef,
        step: SourceAppStep,
    },
    /// Changes the change journal wrote down (agent mode): created, moved,
    /// trashed or edited files. Undo goes through the journal, newest first.
    /// Empty until the change has run.
    Journal {
        run: Uuid,
        entries: Vec<Uuid>,
    },
    /// A change an app made for the agent (Task 17a), taken back by the
    /// app itself: undo sends `token` back as `<namespace>.undo` in a
    /// window of `app` keyed `window_key`, or in its tab `tab` (see
    /// `AppUndo`). `namespace` is the verb's (`doc`, `sheet`, `slides`,
    /// `notes`), `app` the app id (F23). `label` is the app's own words for
    /// the change.
    AppToken {
        app: String,
        namespace: String,
        window_key: String,
        /// Absent for a change made on the window itself, and in records
        /// from before it was kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab: Option<String>,
        token: Vec<u8>,
        label: String,
    },
    /// One task's copy of the files its steps touch (Task 17a): taken
    /// before its first change, added to by later steps, never moved.
    /// Undo puts each file back as it was when it was copied; whatever it
    /// replaces goes to the safe folder.
    TaskFiles {
        items: Vec<TaskItem>,
        /// What the copies hold, against [`TASK_SNAPSHOT_MAX_BYTES`] and
        /// [`TASK_SNAPSHOT_MAX_ENTRIES`].
        bytes: u64,
        entries: usize,
    },
}

/// One path in a task's file copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskItem {
    pub path: PathBuf,
    /// The copy in the safe folder; `None` when nothing was at `path`.
    pub copy: Option<PathBuf>,
    /// For a file: the files beside it named after it when it was copied
    /// (`Marks.pdf`, `Marks (2).pdf` beside `Marks.xlsx`). One made since
    /// (an export) is moved to the safe folder on undo. With
    /// `watch_folder`, everything that was in its folder.
    #[serde(default)]
    pub siblings: Option<Vec<PathBuf>>,
    /// A file an action names (a file token), not a document: anything new
    /// in its folder (the name it was renamed to) is moved to the safe
    /// folder on undo.
    #[serde(default)]
    pub watch_folder: bool,
    /// A step the agent did touched it. Only these are put back: a file
    /// copied for a step that never ran is left as it is.
    #[serde(default)]
    pub touched: bool,
    /// How it was right after the agent's last step that touched it
    /// (empty: nothing was there). Undo asks first when it is different
    /// now, and only moves aside what is in here: a file that appeared
    /// since (a download) is never touched.
    #[serde(default)]
    pub after: Option<Vec<Seen>>,
    /// The names beside it ([`Self::siblings`]' kind) right after that
    /// step. Only those not there before are moved aside on undo.
    #[serde(default)]
    pub after_beside: Option<Vec<PathBuf>>,
}

/// One file or folder at or under a task copy's path, as it was seen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    /// Its path under the item's (empty for the item itself).
    pub rel: PathBuf,
    pub dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Its content's SHA-256, for a file.
    pub hash: Option<String>,
}

/// The most a task's file copy may hold. A folder over it (a whole home
/// folder) is not copied: the step asks first and says undo is limited.
pub const TASK_SNAPSHOT_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// The most files and folders a task's copy may hold.
pub const TASK_SNAPSHOT_MAX_ENTRIES: usize = 20_000;

/// The action of a task's file copy (Task 17a).
///
/// It is always a copy in the staging folder, also on btrfs: it is not a
/// system action, so [`RoutedUndo`] never sends it to snapper. The
/// installer puts /home on its own subvolume (`@home`) and configures
/// snapper for root only (os/install/src/plan.rs,
/// os/install/src/system/configure.rs),
/// so a snapper rollback would not bring a student's files back while
/// saying it had.
pub const TASK_ACTION: &str = "screen.task";

/// The actions whose changes the journal keeps (agent mode).
/// The files a business starter kit made (`result.paths`): Undo removes
/// them. Each must be a plain absolute path to a file that is there now.
fn created_files_snapshot(plan: &ActionPlan, outcome: &Outcome) -> Option<Snapshot> {
    let Outcome::Done {
        result: Some(result),
        ..
    } = outcome
    else {
        return None;
    };
    let mut created = Vec::new();
    for p in result.get("paths")?.as_array()? {
        let path = PathBuf::from(p.as_str()?);
        let plain =
            path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir));
        if !plain || !fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        created.push(path);
    }
    (!created.is_empty()).then(|| Snapshot {
        id: Uuid::new_v4().simple().to_string(),
        label: format!("Before: {}", plan.summary),
        created: SystemTime::now(),
        kind: SnapshotKind::Created { created },
    })
}

pub fn is_journal_action(action: &str) -> bool {
    matches!(action, "files.write" | "files.move" | "files.delete")
}

/// How an install or removal of a source app is taken back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SourceAppStep {
    /// The app was installed: remove it. Its data and settings are kept.
    Uninstall,
    /// The app was removed: install it again.
    Install,
}

/// The actions on apps from Ubuntu, the Snap Store and Flathub.
pub fn is_source_app_action(action: &str) -> bool {
    matches!(action, "apps.install" | "apps.uninstall")
}

/// How a made-app change is taken back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MadeAppStep {
    /// The app was just made: move it (and its launcher) to the safe folder.
    Remove,
    /// A version was added or chosen: make this one current again.
    Revert { to: u32 },
}

/// The actions on made apps that have a restore point.
pub fn is_made_app_action(action: &str) -> bool {
    matches!(
        action,
        "apps.make" | "apps.change" | "apps.revert" | "apps.remove_made"
    )
}

/// Runs an external program with a fixed argv. Never goes through a shell.
pub trait CommandRunner: Send + Sync {
    fn run(&self, argv: &[&str]) -> Result<String, UndoError>;

    /// Like `run`, but the program may take up to `timeout`. A runner that
    /// can't stop a program on its own keeps this default and ignores the limit.
    fn run_with_timeout(&self, argv: &[&str], _timeout: Duration) -> Result<String, UndoError> {
        self.run(argv)
    }
}

/// Runs real programs. The argv is passed straight to the OS.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, argv: &[&str]) -> Result<String, UndoError> {
        self.run_with_timeout(argv, COMMAND_TIMEOUT)
    }

    fn run_with_timeout(&self, argv: &[&str], timeout: Duration) -> Result<String, UndoError> {
        use std::io::Read;
        use std::process::{Command, Stdio};
        let (prog, args) = argv
            .split_first()
            .ok_or_else(|| UndoError::Failed("No command given".into()))?;
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                let detail = format!("I couldn't start {prog} ({})", plain_io(&e));
                if e.kind() == std::io::ErrorKind::NotFound {
                    UndoError::CommandMissing {
                        prog: prog.to_string(),
                        detail,
                    }
                } else {
                    UndoError::Failed(detail)
                }
            })?;
        // Read output on its own thread so a chatty program can't fill the pipe.
        let mut stdout = child.stdout.take().expect("piped");
        let reader = std::thread::spawn(move || {
            let mut out = String::new();
            let _ = stdout.read_to_string(&mut out);
            out
        });
        let deadline = std::time::Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if std::time::Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(UndoError::Failed(format!(
                        "{prog} took too long, so I stopped it"
                    )));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => return Err(UndoError::Failed(format!("I lost track of {prog}"))),
            }
        };
        let out = reader.join().unwrap_or_default();
        if status.success() {
            Ok(out.trim().to_string())
        } else {
            Err(UndoError::Failed(format!("{prog} didn't finish properly")))
        }
    }
}

/// How long an external command may run before it is stopped.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs a command off the async threads, with a time limit.
pub async fn run_command(
    runner: &Arc<dyn CommandRunner>,
    argv: &[&str],
) -> Result<String, UndoError> {
    run_command_with(runner, argv, COMMAND_TIMEOUT).await
}

pub async fn run_command_with(
    runner: &Arc<dyn CommandRunner>,
    argv: &[&str],
    timeout: Duration,
) -> Result<String, UndoError> {
    let runner = runner.clone();
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let job = tokio::task::spawn_blocking(move || {
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        runner.run_with_timeout(&refs, timeout)
    });
    match tokio::time::timeout(timeout, job).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(UndoError::Failed("The command was interrupted".into())),
        Err(_) => Err(UndoError::Failed(
            "That took too long, so I stopped waiting".into(),
        )),
    }
}

/// Records every argv it is given and returns a fixed answer. For tests.
#[derive(Clone, Default)]
pub struct FakeRunner {
    output: String,
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    fail: Arc<Mutex<bool>>,
    missing: Option<String>,
    delay: Duration,
}

impl FakeRunner {
    pub fn new(output: &str) -> Self {
        FakeRunner {
            output: output.to_string(),
            ..Default::default()
        }
    }
    /// Pretends this program isn't installed.
    pub fn with_missing(mut self, prog: &str) -> Self {
        self.missing = Some(prog.to_string());
        self
    }

    /// Makes every command take this long, like a stuck program.
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
    pub fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
    pub fn set_fail(&self, fail: bool) {
        *self.fail.lock().unwrap() = fail;
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, argv: &[&str]) -> Result<String, UndoError> {
        self.calls
            .lock()
            .unwrap()
            .push(argv.iter().map(|s| s.to_string()).collect());
        std::thread::sleep(self.delay);
        if let Some(prog) = &self.missing
            && argv.first() == Some(&prog.as_str())
        {
            return Err(UndoError::CommandMissing {
                prog: prog.clone(),
                detail: format!("I couldn't start {prog} (No such file or directory (os error 2))"),
            });
        }
        if *self.fail.lock().unwrap() {
            return Err(UndoError::Failed("The command failed".into()));
        }
        Ok(self.output.clone())
    }
}

#[async_trait]
pub trait UndoStore: Send + Sync {
    fn can_undo(&self, action: &str) -> bool;
    async fn before(&self, plan: &ActionPlan) -> Result<Snapshot, UndoError>;
    async fn restore(&self, snap: &Snapshot) -> Result<(), UndoError>;
    /// A restore point for what a change made, taken once it has run, for
    /// changes that only create new files (the files can't be named before).
    async fn after(&self, _plan: &ActionPlan, _outcome: &Outcome) -> Option<Snapshot> {
        None
    }
    /// Adds files to a task's file copy (`TaskFiles`), skipping those it
    /// already holds; its id stays the same. `documents` are the files a
    /// window has open; `targets` the files an action names (a file
    /// token), whose folders are watched for new names too. Returns the
    /// copy as it is now and, when some file could not be added, why.
    async fn extend(
        &self,
        snap: &Snapshot,
        documents: &[String],
        targets: &[String],
    ) -> (Snapshot, Option<UndoError>) {
        if (documents.is_empty() && targets.is_empty()) || matches!(snap.kind, SnapshotKind::System)
        {
            return (snap.clone(), None);
        }
        (
            snap.clone(),
            Some(UndoError::Unavailable(
                "I can't keep a copy of those files on this computer".into(),
            )),
        )
    }
}

// ---------------------------------------------------------------- btrfs

pub struct BtrfsSnapper {
    pub runner: Arc<dyn CommandRunner>,
}

#[async_trait]
impl UndoStore for BtrfsSnapper {
    fn can_undo(&self, _action: &str) -> bool {
        true
    }

    async fn before(&self, plan: &ActionPlan) -> Result<Snapshot, UndoError> {
        let label = format!("Before: {}", plan.summary);
        let out = run_command(
            &self.runner,
            &[
                "snapper",
                "create",
                "--print-number",
                "--description",
                &label,
            ],
        )
        .await?;
        let id = out.trim().to_string();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            return Err(UndoError::Failed(
                "I couldn't save a restore point first".into(),
            ));
        }
        Ok(Snapshot {
            id,
            label,
            created: SystemTime::now(),
            kind: SnapshotKind::System,
        })
    }

    async fn restore(&self, snap: &Snapshot) -> Result<(), UndoError> {
        if !matches!(snap.kind, SnapshotKind::System) {
            return Err(UndoError::Unavailable(
                "That restore point isn't a system snapshot, so I can't use it here".into(),
            ));
        }
        let range = format!("{}..0", snap.id);
        run_command(&self.runner, &["snapper", "undochange", &range]).await?;
        Ok(())
    }
}

// ------------------------------------------------------------- fallback

/// Smaller-scope undo for systems without btrfs.
/// Works out the allowed folders at the moment they are needed.
pub type RootsFn = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

pub struct FallbackUndo {
    pub staging_dir: PathBuf,
    runner: Option<Arc<dyn CommandRunner>>,
    file_roots: Option<RootsFn>,
    platform: Platform,
    made: Option<pikko_genapp::Store>,
    sources: Option<Arc<dyn AppSourceRunner>>,
    journal: Option<Arc<crate::journal::Journal>>,
    /// The most a task's file copy may hold: bytes, files and folders.
    task_caps: (u64, usize),
}

impl FallbackUndo {
    pub fn new(staging_dir: PathBuf) -> Self {
        FallbackUndo {
            staging_dir,
            runner: None,
            file_roots: None,
            platform: Platform::current(),
            made: None,
            sources: None,
            journal: None,
            task_caps: (TASK_SNAPSHOT_MAX_BYTES, TASK_SNAPSHOT_MAX_ENTRIES),
        }
    }

    /// Sets the most a task's file copy may hold (bytes, entries). The
    /// defaults are [`TASK_SNAPSHOT_MAX_BYTES`] and
    /// [`TASK_SNAPSHOT_MAX_ENTRIES`].
    pub fn with_task_caps(mut self, bytes: u64, entries: usize) -> Self {
        self.task_caps = (bytes, entries);
        self
    }

    /// Lets the store put back the changes the journal wrote down.
    pub fn with_journal(mut self, journal: Arc<crate::journal::Journal>) -> Self {
        self.journal = Some(journal);
        self
    }

    /// Lets the store take back installs and removals of apps from the three sources.
    pub fn with_app_sources(mut self, runner: Arc<dyn AppSourceRunner>) -> Self {
        self.sources = Some(runner);
        self
    }

    /// Lets the store take back changes to apps Pikko made.
    pub fn with_made_apps(mut self, store: Arc<pikko_genapp::Store>) -> Self {
        self.made = Some((*store).clone());
        self
    }

    /// Lets the store read and put back display and sound settings.
    pub fn with_runner(mut self, runner: Arc<dyn CommandRunner>) -> Self {
        self.runner = Some(runner);
        self
    }

    /// Which system's commands to use for settings (defaults to this one).
    pub fn with_platform(mut self, platform: Platform) -> Self {
        self.platform = platform;
        self
    }

    /// Limits file staging to these (canonical) folders. Anything else is refused.
    pub fn with_file_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.file_roots = Some(Arc::new(move || roots.clone()));
        self
    }

    /// Like `with_file_roots`, but the folders are looked up on every call, so
    /// folders created later are included and removed ones are not.
    pub fn with_file_roots_fn(mut self, roots: RootsFn) -> Self {
        self.file_roots = Some(roots);
        self
    }

    /// Turns "helper not installed" into the plain hint for this platform.
    fn explain_missing(&self, e: UndoError) -> UndoError {
        match &e {
            UndoError::CommandMissing { prog, .. } => match self.platform.missing_tool_hint(prog) {
                Some(hint) => UndoError::Unavailable(hint.into()),
                None => e,
            },
            _ => e,
        }
    }

    fn runner(&self) -> Result<&Arc<dyn CommandRunner>, UndoError> {
        self.runner
            .as_ref()
            .ok_or_else(|| UndoError::Unavailable("I can't read the current setting".into()))
    }
}

#[async_trait]
impl UndoStore for FallbackUndo {
    fn can_undo(&self, action: &str) -> bool {
        action == "storage.delete"
            || action == TASK_ACTION
            || (self.journal.is_some() && is_journal_action(action))
            || action.starts_with("docs.")
            || (self.made.is_some() && is_made_app_action(action))
            || (self.sources.is_some() && is_source_app_action(action))
            || action.starts_with("display.")
            || action.starts_with("audio.")
    }

    async fn before(&self, plan: &ActionPlan) -> Result<Snapshot, UndoError> {
        let label = format!("Before: {}", plan.summary);
        let id = Uuid::new_v4().simple().to_string();
        let kind = match plan.action.as_str() {
            "storage.delete" => {
                let dir = self.staging_dir.join(&id);
                let paths = plan.details.clone();
                let roots = self.file_roots.as_ref().map(|f| f());
                let summary = plan.summary.clone();
                let staged =
                    tokio::task::spawn_blocking(move || stage_files(dir, paths, roots, &summary))
                        .await
                        .map_err(|_| UndoError::Failed("The file work was interrupted".into()))??;
                SnapshotKind::Files { staged }
            }
            "display.text_scale" => {
                let argv = self.platform.text_scale_get();
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let out = run_command(self.runner()?, &refs)
                    .await
                    .map_err(|e| self.explain_missing(e))?;
                let previous = self.platform.parse_text_scale(&out).ok_or_else(|| {
                    UndoError::Unavailable("I can't read the current text size".into())
                })?;
                SnapshotKind::Setting {
                    key: plan.action.clone(),
                    previous: format!("{previous:.2}"),
                }
            }
            a if a.starts_with("display.") => {
                let argv = self.platform.brightness_get();
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let out = run_command(self.runner()?, &refs)
                    .await
                    .map_err(|e| self.explain_missing(e))?;
                let previous = self.platform.parse_brightness(&out).ok_or_else(|| {
                    UndoError::Unavailable("I can't read the current brightness".into())
                })?;
                SnapshotKind::Setting {
                    key: plan.action.clone(),
                    previous: previous.to_string(),
                }
            }
            a if a.starts_with("audio.") => {
                let argv = self.platform.volume_get();
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let out = run_command(self.runner()?, &refs)
                    .await
                    .map_err(|e| self.explain_missing(e))?;
                let (percent, muted) = self.platform.parse_volume(&out).ok_or_else(|| {
                    UndoError::Unavailable("I can't read the current volume".into())
                })?;
                // Remember the mute switch too, so Undo really unmutes.
                let previous = if muted {
                    format!("{percent} muted")
                } else {
                    percent.to_string()
                };
                SnapshotKind::Setting {
                    key: plan.action.clone(),
                    previous,
                }
            }
            // A task's file copy starts empty; each step adds its files (`extend`).
            TASK_ACTION => SnapshotKind::TaskFiles {
                items: Vec::new(),
                bytes: 0,
                entries: 0,
            },
            // The journal wrote the changes down itself; `after` names them.
            a if is_journal_action(a) && self.journal.is_some() => SnapshotKind::Journal {
                run: Uuid::nil(),
                entries: Vec::new(),
            },
            // The files don't exist yet; `after` names them.
            a if a.starts_with("docs.") => SnapshotKind::Created {
                created: Vec::new(),
            },
            // Nothing exists to name yet; `after` says what to put back.
            a if is_made_app_action(a) && self.made.is_some() => SnapshotKind::Created {
                created: Vec::new(),
            },
            // Likewise: `after` records what to undo once it really happened.
            a if is_source_app_action(a) && self.sources.is_some() => SnapshotKind::Created {
                created: Vec::new(),
            },
            _ => {
                return Err(UndoError::Unavailable(
                    "This can't be undone on this computer".into(),
                ));
            }
        };
        Ok(Snapshot {
            id,
            label,
            created: SystemTime::now(),
            kind,
        })
    }

    async fn after(&self, plan: &ActionPlan, outcome: &Outcome) -> Option<Snapshot> {
        if is_made_app_action(&plan.action) {
            return self.made_app_snapshot(plan, outcome);
        }
        if is_source_app_action(&plan.action) {
            return source_app_snapshot(plan, outcome);
        }
        if is_journal_action(&plan.action) {
            return journal_snapshot(plan, outcome);
        }
        if plan.action == crate::business::tool::STARTER_KIT {
            return created_files_snapshot(plan, outcome);
        }
        if !matches!(plan.action.as_str(), "docs.create" | "docs.export") {
            return None;
        }
        let Outcome::Done {
            result: Some(result),
            ..
        } = outcome
        else {
            return None;
        };
        let path = PathBuf::from(result.get("path")?.as_str()?);
        let plain =
            path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir));
        if !plain || !fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        Some(Snapshot {
            id: Uuid::new_v4().simple().to_string(),
            label: format!("Before: {}", plan.summary),
            created: SystemTime::now(),
            kind: SnapshotKind::Created {
                created: vec![path],
            },
        })
    }

    async fn extend(
        &self,
        snap: &Snapshot,
        documents: &[String],
        targets: &[String],
    ) -> (Snapshot, Option<UndoError>) {
        if !matches!(snap.kind, SnapshotKind::TaskFiles { .. })
            || (documents.is_empty() && targets.is_empty())
        {
            return (snap.clone(), None);
        }
        let dir = self.staging_dir.join(&snap.id);
        let (mut snap_now, documents, targets) =
            (snap.clone(), documents.to_vec(), targets.to_vec());
        let caps = self.task_caps;
        let job = tokio::task::spawn_blocking(move || {
            let why = add_task_files(&dir, &mut snap_now, &documents, &targets, caps);
            (snap_now, why)
        });
        match job.await {
            Ok((now, why)) => (now, why.map(UndoError::Unavailable)),
            Err(_) => (
                snap.clone(),
                Some(UndoError::Failed("The file work was interrupted".into())),
            ),
        }
    }

    async fn restore(&self, snap: &Snapshot) -> Result<(), UndoError> {
        match &snap.kind {
            SnapshotKind::TaskFiles { items, .. } => {
                let items = items.clone();
                let dir = self.staging_dir.join(&snap.id);
                tokio::task::spawn_blocking(move || restore_task_files(&dir, &items))
                    .await
                    .map_err(|_| UndoError::Failed("The file work was interrupted".into()))?
            }
            SnapshotKind::AppToken { label, .. } => Err(UndoError::Unavailable(format!(
                "I can't reach the app to take back \"{label}\""
            ))),
            SnapshotKind::Files { staged } => {
                let staged = staged.clone();
                let dir = self.staging_dir.join(&snap.id);
                tokio::task::spawn_blocking(move || {
                    restore_files(&staged)?;
                    mark_restored(&dir);
                    Ok(())
                })
                .await
                .map_err(|_| UndoError::Failed("The file work was interrupted".into()))?
            }
            SnapshotKind::Setting { key, previous } => {
                let runner = self.runner()?;
                let run = |argv: Vec<String>| async move {
                    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                    run_command(runner, &refs).await
                };
                if key == "display.text_scale" {
                    // Put back exactly what it was; refuse a value that isn't a sane scale.
                    let factor: f64 = previous
                        .parse()
                        .ok()
                        .filter(|f: &f64| f.is_finite() && (0.5..=3.0).contains(f))
                        .ok_or_else(|| {
                            UndoError::Unavailable("I lost track of the old text size".into())
                        })?;
                    run(self.platform.text_scale_set(factor))
                        .await
                        .map_err(|e| self.explain_missing(e))?;
                } else if key.starts_with("display.") {
                    let percent: u32 = previous.parse().unwrap_or(0);
                    run(self.platform.brightness_set(percent))
                        .await
                        .map_err(|e| self.explain_missing(e))?;
                } else if key.starts_with("audio.") {
                    let muted = previous.ends_with(" muted");
                    let percent: u32 = previous.trim_end_matches(" muted").parse().unwrap_or(0);
                    run(self.platform.volume_set(percent))
                        .await
                        .map_err(|e| self.explain_missing(e))?;
                    run(self.platform.mute_set(muted))
                        .await
                        .map_err(|e| self.explain_missing(e))?;
                }
                Ok(())
            }
            SnapshotKind::Created { created } => {
                let created = created.clone();
                let dir = self.staging_dir.join(&snap.id);
                tokio::task::spawn_blocking(move || move_created_aside(&dir, &created))
                    .await
                    .map_err(|_| UndoError::Failed("The file work was interrupted".into()))?
            }
            SnapshotKind::MadeApp { app, step } => {
                let store = self.made.clone().ok_or_else(|| {
                    UndoError::Unavailable("I can't reach your made apps right now".into())
                })?;
                let (app, step) = (app.clone(), step.clone());
                let dir = self.staging_dir.join(&snap.id);
                tokio::task::spawn_blocking(move || restore_made_app(&store, &app, &step, &dir))
                    .await
                    .map_err(|_| UndoError::Failed("The file work was interrupted".into()))?
            }
            SnapshotKind::SourceApp { app, step } => {
                let runner = self.sources.clone().ok_or_else(|| {
                    UndoError::Unavailable("I can't reach the app sources right now".into())
                })?;
                let (app, step) = (app.clone(), step.clone());
                tokio::task::spawn_blocking(move || {
                    restore_source_app(runner.as_ref(), &app, &step)
                })
                .await
                .map_err(|_| UndoError::Failed("The work was interrupted".into()))?
            }
            SnapshotKind::Journal { run, entries } => {
                let journal = self.journal.clone().ok_or_else(|| {
                    UndoError::Unavailable("I can't reach the undo journal right now".into())
                })?;
                let (run, entries) = (*run, entries.clone());
                tokio::task::spawn_blocking(move || restore_journal(&journal, run, &entries))
                    .await
                    .map_err(|_| UndoError::Failed("The file work was interrupted".into()))?
            }
            SnapshotKind::System => Err(UndoError::Unavailable(
                "That restore point belongs to the system snapshots".into(),
            )),
        }
    }
}

/// The restore point for a journaled change, built from the ids the tool
/// reported. Nothing is kept unless something really changed.
fn journal_snapshot(plan: &ActionPlan, outcome: &Outcome) -> Option<Snapshot> {
    let Outcome::Done {
        result: Some(r), ..
    } = outcome
    else {
        return None;
    };
    let j = r.get("journal")?;
    let run = Uuid::parse_str(j.get("run")?.as_str()?).ok()?;
    let entries: Vec<Uuid> = j
        .get("entries")?
        .as_array()?
        .iter()
        .filter_map(|e| e.as_str().and_then(|s| Uuid::parse_str(s).ok()))
        .collect();
    if entries.is_empty() {
        return None;
    }
    Some(Snapshot {
        id: Uuid::new_v4().simple().to_string(),
        label: format!("Before: {}", plan.summary),
        created: SystemTime::now(),
        kind: SnapshotKind::Journal { run, entries },
    })
}

/// Puts back journaled entries, newest first. A line already put back is fine.
fn restore_journal(
    journal: &crate::journal::Journal,
    run: Uuid,
    entries: &[Uuid],
) -> Result<(), UndoError> {
    use crate::journal::JournalError;
    use pikko_ipc::LineState;
    let mut failed = Vec::new();
    for id in entries.iter().rev() {
        match journal.undo_line(run, *id, true, None) {
            Ok(r) if r.line == LineState::Undone => {}
            Ok(r) => failed.push(r.reason),
            Err(JournalError::AlreadyUndone) => {}
            Err(e) => failed.push(e.to_string()),
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(UndoError::PartiallyChanged(failed.join(" ")))
    }
}

impl FallbackUndo {
    /// The restore point for a made-app change, built from what the tool reported.
    fn made_app_snapshot(&self, plan: &ActionPlan, outcome: &Outcome) -> Option<Snapshot> {
        let store = self.made.as_ref()?;
        let Outcome::Done {
            result: Some(r), ..
        } = outcome
        else {
            return None;
        };
        let id = r.get("id")?.as_str()?;
        if !pikko_genapp::valid_id(id) {
            return None;
        }
        let label = format!("Before: {}", plan.summary);
        let (snap_id, kind) = match plan.action.as_str() {
            "apps.make" => (
                Uuid::new_v4().simple().to_string(),
                SnapshotKind::MadeApp {
                    app: id.into(),
                    step: MadeAppStep::Remove,
                },
            ),
            "apps.change" | "apps.revert" => {
                let to = u32::try_from(r.get("previous")?.as_u64()?).ok()?;
                (
                    Uuid::new_v4().simple().to_string(),
                    SnapshotKind::MadeApp {
                        app: id.into(),
                        step: MadeAppStep::Revert { to },
                    },
                )
            }
            // The tool moved the folder (and launcher) into a staging folder
            // named by this restore point; putting them back is a file restore.
            "apps.remove_made" => {
                let rp = r.get("restore_point")?.as_str()?;
                if rp.len() != 32 || !rp.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                let dir = self.staging_dir.join(rp);
                let mut staged = vec![(store.app_dir(id).ok()?, dir.join("0"))];
                if let Some(l) = store.launchers_dir()
                    && dir.join("1").symlink_metadata().is_ok()
                {
                    staged.push((pikko_genapp::launcher::entry_path(l, id), dir.join("1")));
                }
                if dir.join("0").symlink_metadata().is_err() {
                    return None;
                }
                (rp.to_string(), SnapshotKind::Files { staged })
            }
            _ => return None,
        };
        Some(Snapshot {
            id: snap_id,
            label,
            created: SystemTime::now(),
            kind,
        })
    }
}

/// The restore point for an install or removal, built from what the tool reported.
/// Nothing is kept unless the change really happened.
fn source_app_snapshot(plan: &ActionPlan, outcome: &Outcome) -> Option<Snapshot> {
    let Outcome::Done {
        result: Some(r), ..
    } = outcome
    else {
        return None;
    };
    let source: pikko_appsrc::Source = serde_json::from_value(r.get("source")?.clone()).ok()?;
    let app = pikko_appsrc::AppRef::parse(source, r.get("id")?.as_str()?).ok()?;
    let step = match plan.action.as_str() {
        "apps.install" => SourceAppStep::Uninstall,
        "apps.uninstall" => SourceAppStep::Install,
        _ => return None,
    };
    Some(Snapshot {
        id: Uuid::new_v4().simple().to_string(),
        label: format!("Before: {}", plan.summary),
        created: SystemTime::now(),
        kind: SnapshotKind::SourceApp { app, step },
    })
}

/// Takes an install or removal back through the same backend. Kept either way:
/// Flatpak data in `~/.var/app`, a Snap's data snapshot, apt configuration files,
/// and any program an install pulled in.
fn restore_source_app(
    runner: &dyn AppSourceRunner,
    app: &pikko_appsrc::AppRef,
    step: &SourceAppStep,
) -> Result<(), UndoError> {
    let (res, installing) = match step {
        SourceAppStep::Uninstall => (runner.uninstall(app), false),
        SourceAppStep::Install => (runner.install(app, &mut |_| {}), true),
    };
    match res {
        Ok(()) => Ok(()),
        Err(pikko_appsrc::SourceError::NotFound) if !installing => Err(UndoError::Unrecoverable(
            "That app is already gone, so there is nothing to put back.".into(),
        )),
        Err(e) => Err(UndoError::Failed(crate::tools::apps_install::words(
            &e, installing,
        ))),
    }
}

/// Puts a made app back as it was (see [`MadeAppStep`]). Nothing is deleted.
fn restore_made_app(
    store: &pikko_genapp::Store,
    app: &str,
    step: &MadeAppStep,
    dir: &Path,
) -> Result<(), UndoError> {
    match step {
        MadeAppStep::Revert { to } => store.revert(app, *to).map_err(|e| match e {
            pikko_genapp::StoreError::NotFound => UndoError::Unrecoverable(
                "That app is gone, so there is nothing to put back.".into(),
            ),
            other => UndoError::Failed(other.to_string()),
        }),
        MadeAppStep::Remove => {
            let from = store
                .app_dir(app)
                .map_err(|e| UndoError::Failed(e.to_string()))?;
            if !store.exists(app) {
                return Err(UndoError::Unrecoverable(
                    "That app is already gone, so there is nothing to put back.".into(),
                ));
            }
            let mut staged = vec![(from.clone(), dir.join("0"))];
            move_path(&from, &dir.join("0"))?;
            if let Some(launcher) = store.launcher_path(app) {
                let to = dir.join("1");
                if let Err(e) = move_path(&launcher, &to) {
                    let _ = move_path(&dir.join("0"), &from);
                    return Err(e);
                }
                staged.push((launcher, to));
            }
            // Kept, but marked as already taken back, so a restart doesn't list it as undoable.
            let mut m = Manifest::new("Made app moved aside", &staged);
            m.restored = true;
            write_manifest(dir, &m)
        }
    }
}

/// Writes the list a restart needs to offer Undo for files staged in `dir`.
pub(crate) fn write_staged_list(
    dir: &Path,
    summary: &str,
    staged: &[(PathBuf, PathBuf)],
) -> Result<(), UndoError> {
    write_manifest(dir, &Manifest::new(summary, staged))
}

/// Undo of new files: moves them into the safe folder, where they stay until
/// the usual clean-up. Nothing is deleted.
fn move_created_aside(dir: &Path, created: &[PathBuf]) -> Result<(), UndoError> {
    let mut gone = Vec::new();
    for (n, p) in created.iter().enumerate() {
        match fs::symlink_metadata(p) {
            Err(_) => gone.push(p.display().to_string()),
            Ok(m) if m.is_file() => {
                let name = p.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                move_path(p, &dir.join(n.to_string()).join(name))?;
            }
            Ok(_) => {
                return Err(UndoError::Unrecoverable(format!(
                    "{} isn't the file I made any more, so I left it alone.",
                    p.display()
                )));
            }
        }
    }
    if gone.is_empty() {
        Ok(())
    } else {
        Err(UndoError::Unrecoverable(format!(
            "It's already gone from {}, so there's nothing to put back.",
            gone.join(", ")
        )))
    }
}

/// `Ok(true)`: a regular file or folder to stage. `Ok(false)`: something
/// special (pipe, socket, device) that is left alone. `Err`: not allowed.
fn check_path(p: &Path, roots: Option<&[PathBuf]>) -> Result<bool, UndoError> {
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(UndoError::Failed(
            "I won't touch a file path that looks unsafe".into(),
        ));
    }
    let meta = fs::symlink_metadata(p)
        .map_err(|_| UndoError::Failed(format!("I couldn't find {}", p.display())))?;
    if meta.file_type().is_symlink() {
        return Err(UndoError::Failed(format!(
            "I won't move the link {}",
            p.display()
        )));
    }
    if let Some(roots) = roots {
        // The path must be its own canonical form, so no folder on the way is a link.
        let canonical = p.canonicalize()?;
        let inside = roots
            .iter()
            .any(|r| canonical.starts_with(r) && canonical != *r);
        if canonical != p || !inside {
            return Err(UndoError::Failed(format!(
                "I won't touch {} because it's outside the folders I clean",
                p.display()
            )));
        }
    }
    Ok(meta.is_file() || meta.is_dir())
}

fn stage_files(
    dir: PathBuf,
    paths: Vec<String>,
    roots: Option<Vec<PathBuf>>,
    summary: &str,
) -> Result<Vec<(PathBuf, PathBuf)>, UndoError> {
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (n, raw) in paths.iter().enumerate() {
        let from = PathBuf::from(raw);
        let step = check_path(&from, roots.as_deref()).and_then(|regular| {
            if !regular {
                return Ok(None);
            }
            let to = dir.join(n.to_string());
            move_path(&from, &to)?;
            Ok(Some((from.clone(), to)))
        });
        match step {
            Ok(Some(pair)) => {
                staged.push(pair);
                // Keep the manifest current so a crash can be recovered by hand.
                // If it can't be written (a full disk), the item is already moved:
                // put everything back, or Undo could never find it.
                if let Err(cause) = write_manifest(&dir, &Manifest::new(summary, &staged)) {
                    return Err(roll_back(&dir, staged, cause));
                }
            }
            Ok(None) => {}
            Err(cause) => return Err(roll_back(&dir, staged, cause)),
        }
    }
    Ok(staged)
}

/// Puts already-staged items back after a failure, and says truthfully how it went.
fn roll_back(dir: &Path, staged: Vec<(PathBuf, PathBuf)>, cause: UndoError) -> UndoError {
    let mut stuck = Vec::new();
    for (orig, st) in staged.iter().rev() {
        if move_path(st, orig).is_err() {
            stuck.push(orig.display().to_string());
        }
    }
    let cause = cause.to_string();
    let cause = cause.trim_end_matches('.');
    if stuck.is_empty() {
        UndoError::Failed(format!("{cause}, so nothing was changed"))
    } else {
        UndoError::PartiallyChanged(format!(
            "{cause}. I also couldn't put these back where they were, but they're safe in {}: {}",
            dir.display(),
            stuck.join(", ")
        ))
    }
}

/// "1 item" or "3 items".
pub fn count_items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

/// Puts staged items back. Safe to run again after a failure: items that are
/// already back are skipped.
fn restore_files(staged: &[(PathBuf, PathBuf)]) -> Result<(), UndoError> {
    // (what happened, can it ever work?)
    let mut failed: Vec<(String, bool)> = Vec::new();
    for (orig, st) in staged {
        let orig_there = orig.symlink_metadata().is_ok();
        let st_there = st.symlink_metadata().is_ok();
        match (orig_there, st_there) {
            (true, false) => {}
            (true, true) => {
                if !same_tree(orig, st) {
                    failed.push((
                        format!(
                            "{} (something new is already there, so I left your old copy in the safe folder)",
                            orig.display()
                        ),
                        true,
                    ));
                }
            }
            (false, true) => {
                if let Err(e) = move_path(st, orig) {
                    failed.push((format!("{} ({e})", orig.display()), false));
                }
            }
            (false, false) => {
                failed.push((
                    format!("{} (it's no longer in the safe folder)", orig.display()),
                    true,
                ));
            }
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    let terminal = failed.iter().all(|(_, t)| *t);
    let text = format!(
        "I couldn't put back {} of {}: {}.",
        failed.len(),
        count_items(staged.len()),
        failed
            .iter()
            .map(|(m, _)| m.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    );
    if terminal {
        Err(UndoError::Unrecoverable(format!(
            "{text} I'll skip this one from now on."
        )))
    } else {
        Err(UndoError::Failed(format!(
            "{text} The rest are back, and you can try again."
        )))
    }
}

/// True when none of a file snapshot's staged items exist any more.
pub fn files_gone(snap: &Snapshot) -> bool {
    match &snap.kind {
        SnapshotKind::Files { staged } => {
            !staged.is_empty() && staged.iter().all(|(_, st)| st.symlink_metadata().is_err())
        }
        _ => false,
    }
}

/// What is written next to staged files so Undo survives a restart.
#[derive(Serialize, Deserialize)]
struct Manifest {
    summary: String,
    created_unix: u64,
    staged: Vec<(PathBuf, PathBuf)>,
    #[serde(default)]
    restored: bool,
}

impl Manifest {
    fn new(summary: &str, staged: &[(PathBuf, PathBuf)]) -> Self {
        let created_unix = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Manifest {
            summary: summary.to_string(),
            created_unix,
            staged: staged.to_vec(),
            restored: false,
        }
    }
}

/// Where things that Undo is holding came from: the original paths in every
/// saved restore list under `staging` that hasn't been put back yet.
pub fn held_originals(staging: &Path) -> std::collections::HashSet<PathBuf> {
    let mut out = std::collections::HashSet::new();
    let Ok(rd) = fs::read_dir(staging) else {
        return out;
    };
    for entry in rd.flatten() {
        let Ok(text) = fs::read_to_string(entry.path().join("manifest.json")) else {
            continue;
        };
        if let Ok(m) = serde_json::from_str::<Manifest>(&text)
            && !m.restored
        {
            out.extend(m.staged.into_iter().map(|(orig, _)| orig));
        }
    }
    out
}

fn mark_restored(dir: &Path) {
    let file = dir.join("manifest.json");
    if let Ok(text) = fs::read_to_string(&file)
        && let Ok(mut m) = serde_json::from_str::<Manifest>(&text)
    {
        m.restored = true;
        if let Ok(json) = serde_json::to_vec_pretty(&m) {
            let _ = crate::text::write_atomic(&file, &json);
        }
    }
}

/// Rebuilds the undo history for staged files from the manifests on disk,
/// oldest first: (what it was, when, the restore point). Every manifest that
/// can't be used is mentioned on stderr.
pub fn load_file_snapshots(staging: &Path) -> Vec<(String, SystemTime, Snapshot)> {
    let (found, skipped) = load_file_snapshots_reporting(staging);
    for reason in skipped {
        eprintln!("Skipping a saved undo entry: {reason}");
    }
    found
}

/// Like [`load_file_snapshots`], but returns the reasons instead of printing them.
pub fn load_file_snapshots_reporting(
    staging: &Path,
) -> (Vec<(String, SystemTime, Snapshot)>, Vec<String>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let Ok(rd) = fs::read_dir(staging) else {
        return (out, skipped);
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        if id == "cleanup" || !dir.is_dir() {
            continue;
        }
        let text = match fs::read_to_string(dir.join("manifest.json")) {
            Ok(t) => t,
            Err(e) => {
                skipped.push(format!("{id}: no readable manifest ({e})"));
                continue;
            }
        };
        let m = match serde_json::from_str::<Manifest>(&text) {
            Ok(m) => m,
            Err(e) => {
                skipped.push(format!("{id}: the manifest is unreadable ({e})"));
                continue;
            }
        };
        if m.restored {
            continue;
        }
        let created = SystemTime::UNIX_EPOCH + Duration::from_secs(m.created_unix);
        let snap = Snapshot {
            id: id.clone(),
            label: format!("Before: {}", m.summary),
            created,
            kind: SnapshotKind::Files { staged: m.staged },
        };
        if files_gone(&snap) {
            skipped.push(format!("{id}: its files are no longer in the safe folder"));
            continue;
        }
        out.push((m.summary, created, snap));
    }
    out.sort_by_key(|(_, at, _)| *at);
    (out, skipped)
}

/// Compares two files in chunks, so a huge file is never held in memory.
fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    use std::io::Read;
    let mut fa = fs::File::open(a)?;
    let mut fb = fs::File::open(b)?;
    let (mut ba, mut bb) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let na = read_full(&mut fa, &mut ba)?;
        let nb = read_full(&mut fb, &mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }

    fn read_full(f: &mut fs::File, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            let n = f.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        Ok(filled)
    }
}

fn same_tree(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    if ma.is_file() && mb.is_file() {
        return ma.len() == mb.len() && same_bytes(a, b).unwrap_or(false);
    }
    if ma.is_dir() && mb.is_dir() {
        let names = |p: &Path| -> Option<Vec<std::ffi::OsString>> {
            let mut v: Vec<_> = fs::read_dir(p)
                .ok()?
                .flatten()
                .map(|e| e.file_name())
                .collect();
            v.sort();
            Some(v)
        };
        let (Some(na), Some(nb)) = (names(a), names(b)) else {
            return false;
        };
        return na == nb && na.iter().all(|n| same_tree(&a.join(n), &b.join(n)));
    }
    false
}

fn write_manifest(dir: &Path, manifest: &Manifest) -> Result<(), UndoError> {
    let json = serde_json::to_vec_pretty(manifest)
        .map_err(|e| UndoError::Failed(format!("I couldn't write the restore list ({e})")))?;
    crate::text::write_atomic(&dir.join("manifest.json"), &json)?;
    Ok(())
}

/// Moves a file or folder. Uses rename; if the two places are on different
/// disks it copies first and only removes the original once the copy is done.
pub fn move_path(from: &Path, to: &Path) -> Result<(), UndoError> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_tree(from, to)?;
            let meta = fs::symlink_metadata(from)?;
            if meta.is_dir() {
                fs::remove_dir_all(from)?;
            } else {
                fs::remove_file(from)?;
            }
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

/// Copies a file or folder, keeping permissions and modification times, as a
/// move between disks must look the same as a move on one disk.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
    } else if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        // Last, so a read-only folder could still be filled, and so adding the
        // contents doesn't change the time.
        fs::set_permissions(to, meta.permissions())?;
        fs::File::open(to)?.set_modified(meta.modified()?)?;
    } else if meta.is_file() {
        fs::copy(from, to)?; // keeps the permissions
        fs::File::open(to)?.set_modified(meta.modified()?)?;
    } else {
        return Err(io::Error::other("it contains a special file I can't copy"));
    }
    Ok(())
}

// ------------------------------------------------------------ task copy

/// How a path joins a task copy.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    /// A document a window has open: files named after it are watched.
    Document,
    /// A file an action names: its whole folder is watched for new names.
    Target,
    /// A file named after a document, copied in case it is written over.
    Sibling,
}

/// Adds `documents` and `targets` to the task copy `snap`, whose copies
/// live in `dir`, within `caps` (bytes, entries). Returns why any couldn't
/// be added, in plain words.
fn add_task_files(
    dir: &Path,
    snap: &mut Snapshot,
    documents: &[String],
    targets: &[String],
    caps: (u64, usize),
) -> Option<String> {
    let SnapshotKind::TaskFiles {
        items,
        bytes,
        entries,
    } = &mut snap.kind
    else {
        return None;
    };
    let mut why: Vec<String> = Vec::new();
    let before = items.len();
    let mut room = Room {
        bytes,
        entries,
        caps,
    };
    let all = documents
        .iter()
        .map(|d| (d, Join::Document))
        .chain(targets.iter().map(|t| (t, Join::Target)));
    for (raw, join) in all {
        why.extend(add_task_path(dir, items, &mut room, Path::new(raw), join));
    }
    if items.len() > before {
        // The screen history isn't kept over a restart, so the list is
        // written as already used: a restart never offers it on its own.
        let staged: Vec<(PathBuf, PathBuf)> = items
            .iter()
            .filter_map(|i| i.copy.clone().map(|c| (i.path.clone(), c)))
            .collect();
        let mut m = Manifest::new("Files before a task on screen", &staged);
        m.restored = true;
        if fs::create_dir_all(dir).is_ok() {
            let _ = write_manifest(dir, &m);
        }
    }
    (!why.is_empty()).then(|| why.join(" "))
}

fn shown(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// True when `items` already hold `p` (itself, or a folder around it).
fn task_covers(items: &[TaskItem], p: &Path) -> bool {
    items.iter().any(|i| {
        i.path == p
            || (p.starts_with(&i.path)
                && i.copy
                    .as_ref()
                    .is_some_and(|c| fs::symlink_metadata(c).is_ok_and(|m| m.is_dir())))
    })
}

/// The files beside `p` named after it (`Marks.pdf`, `Marks (2).pdf`
/// beside `Marks.xlsx`), as they are now.
fn named_after(p: &Path) -> Vec<PathBuf> {
    let (Some(parent), Some(own), Some(stem)) = (p.parent(), p.file_name(), p.file_stem()) else {
        return Vec::new();
    };
    let stem = stem.to_string_lossy();
    let (dot, paren) = (format!("{stem}."), format!("{stem} ("));
    let Ok(rd) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_name() != own)
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with(&dot) || n.starts_with(&paren)
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// What a task copy holds, against its caps.
struct Room<'a> {
    bytes: &'a mut u64,
    entries: &'a mut usize,
    caps: (u64, usize),
}

/// The entries of `folder` now, if there are no more than `max`.
fn listing(folder: &Path, max: usize) -> Option<Vec<PathBuf>> {
    let mut out = Vec::new();
    for e in fs::read_dir(folder).ok()? {
        out.push(e.ok()?.path());
        if out.len() > max {
            return None;
        }
    }
    out.sort();
    Some(out)
}

/// Copies `p` into the task copy. Returns what went wrong, in plain words.
fn add_task_path(
    dir: &Path,
    items: &mut Vec<TaskItem>,
    room: &mut Room<'_>,
    p: &Path,
    join: Join,
) -> Vec<String> {
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return vec![format!(
            "I won't copy {} because its path looks unsafe.",
            shown(p)
        )];
    }
    if task_covers(items, p) {
        return Vec::new();
    }
    let meta = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Nothing there yet: whatever appears there is moved aside on undo.
            items.push(TaskItem {
                path: p.to_path_buf(),
                copy: None,
                siblings: None,
                watch_folder: false,
                touched: false,
                after: None,
                after_beside: None,
            });
            return Vec::new();
        }
        Err(_) => return vec![format!("I couldn't read {}.", shown(p))],
    };
    if meta.file_type().is_symlink() {
        return vec![format!("{} is a link, so I didn't copy it.", shown(p))];
    }
    if !meta.is_file() && !meta.is_dir() {
        return vec![format!("{} isn't a plain file or folder.", shown(p))];
    }
    if p.canonicalize().ok().as_deref() != Some(p) {
        return vec![format!(
            "A folder on the way to {} is a link, so I didn't copy it.",
            shown(p)
        )];
    }
    let left = (
        room.caps.0.saturating_sub(*room.bytes),
        room.caps.1.saturating_sub(*room.entries),
    );
    let Some((size, count)) = measure(p, left.0, left.1) else {
        return vec![format!("{} is too big for me to keep a copy of.", shown(p))];
    };
    // A file an action names may be renamed: its folder's names now.
    let watched = match (join, p.parent()) {
        (Join::Target, Some(folder)) => match listing(folder, left.1.saturating_sub(count)) {
            Some(l) => Some(l),
            None => {
                return vec![format!(
                    "The folder {} is in holds too much for me to watch.",
                    shown(p)
                )];
            }
        },
        _ => None,
    };
    let n = items.len();
    let to = dir
        .join(n.to_string())
        .join(p.file_name().unwrap_or_default());
    let copied = to
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| copy_tree(p, &to));
    if let Err(e) = copied {
        let _ = fs::remove_dir_all(dir.join(n.to_string()));
        return vec![format!("I couldn't copy {} ({}).", shown(p), plain_io(&e))];
    }
    *room.bytes += size;
    *room.entries += count + watched.as_ref().map_or(0, Vec::len);
    let named = (join == Join::Document && meta.is_file()).then(|| named_after(p));
    let watch_folder = watched.is_some();
    items.push(TaskItem {
        path: p.to_path_buf(),
        copy: Some(to),
        siblings: watched.or_else(|| named.clone()),
        watch_folder,
        touched: false,
        after: None,
        after_beside: None,
    });
    // A file named after a document may be written over (an export): it is
    // copied too.
    let mut why = Vec::new();
    for sib in named.unwrap_or_default() {
        if fs::symlink_metadata(&sib).is_ok_and(|m| m.is_file()) {
            why.extend(add_task_path(dir, items, room, &sib, Join::Sibling));
        }
    }
    why
}

/// The bytes and entries under `p`, if they fit in `max_bytes` and
/// `max_entries`. Stops as soon as they don't. Links count as entries.
fn measure(p: &Path, max_bytes: u64, max_entries: usize) -> Option<(u64, usize)> {
    let (mut size, mut count) = (0u64, 0usize);
    let mut todo = vec![p.to_path_buf()];
    while let Some(q) = todo.pop() {
        let m = fs::symlink_metadata(&q).ok()?;
        count += 1;
        if m.is_file() {
            size += m.len();
        } else if m.is_dir() {
            for e in fs::read_dir(&q).ok()? {
                todo.push(e.ok()?.path());
            }
        } else if !m.file_type().is_symlink() {
            return None;
        }
        if size > max_bytes || count > max_entries {
            return None;
        }
    }
    Some((size, count))
}

/// How `p` and everything under it is now (empty when nothing is there).
/// Links are seen, never followed. With `hashes`, each file's content is
/// hashed too.
fn state_of(p: &Path, hashes: bool) -> Vec<Seen> {
    let mut out = Vec::new();
    let mut todo = vec![PathBuf::new()];
    while let Some(rel) = todo.pop() {
        let at = joined(p, &rel);
        let Ok(m) = fs::symlink_metadata(&at) else {
            continue;
        };
        if m.is_dir()
            && let Ok(rd) = fs::read_dir(&at)
        {
            todo.extend(rd.flatten().map(|e| rel.join(e.file_name())));
        }
        out.push(Seen {
            rel,
            dir: m.is_dir(),
            size: if m.is_file() { m.len() } else { 0 },
            modified: m.modified().ok(),
            hash: (hashes && m.is_file()).then(|| file_hash(&at)).flatten(),
        });
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

/// `base` with `rel` under it; `base` itself for an empty `rel`.
fn joined(base: &Path, rel: &Path) -> PathBuf {
    if rel.as_os_str().is_empty() {
        base.to_path_buf()
    } else {
        base.join(rel)
    }
}

/// The SHA-256 of a file's content, in hex.
fn file_hash(p: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = fs::File::open(p).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    )
}

/// The names beside `item` that its undo watches, as they are now.
fn beside_now(item: &TaskItem) -> Option<Vec<PathBuf>> {
    item.siblings.as_ref()?;
    Some(if item.watch_folder {
        item.path
            .parent()
            .and_then(|f| listing(f, usize::MAX))
            .unwrap_or_default()
    } else {
        named_after(&item.path)
    })
}

/// Notes that a step the agent did touched `files` (paths) of the task
/// copy `snap`: those items, the files named after a document among them,
/// and a copied folder around any of them are marked touched, with how
/// they are right now. Blocking: run it off the async threads.
pub fn note_task_step(snap: &mut Snapshot, files: &[String]) {
    let SnapshotKind::TaskFiles { items, .. } = &mut snap.kind else {
        return;
    };
    let files: Vec<&Path> = files.iter().map(Path::new).collect();
    let mut hit: Vec<usize> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let around = item.copy.as_ref().is_some_and(|c| c.is_dir());
        if files
            .iter()
            .any(|f| *f == item.path || (around && f.starts_with(&item.path)))
        {
            hit.push(i);
        }
    }
    // A document's named files (an export may write over one).
    let named: Vec<PathBuf> = hit
        .iter()
        .filter(|&&i| !items[i].watch_folder)
        .filter_map(|&i| items[i].siblings.clone())
        .flatten()
        .collect();
    for (i, item) in items.iter().enumerate() {
        if named.contains(&item.path) && !hit.contains(&i) {
            hit.push(i);
        }
    }
    for i in hit {
        let item = &mut items[i];
        item.touched = true;
        item.after = Some(state_of(&item.path, true));
        item.after_beside = beside_now(item);
    }
}

/// How many of the files a task copy would put back were changed after the
/// agent's last step that touched them (by the person, another app, or a
/// step with no copy): files, not items, so a folder counts each file in
/// it. A file that is only new since is not counted: undo leaves it alone.
/// Blocking: run it off the async threads.
pub fn task_changed_since(snap: &Snapshot) -> usize {
    let SnapshotKind::TaskFiles { items, .. } = &snap.kind else {
        return 0;
    };
    items
        .iter()
        .filter(|i| i.touched)
        .map(|i| {
            let Some(after) = &i.after else {
                return 0;
            };
            let now = state_of(&i.path, false);
            if after.is_empty() {
                // Nothing was there after the step; something is now.
                return now
                    .iter()
                    .filter(|n| !n.dir)
                    .count()
                    .max(usize::from(!now.is_empty()));
            }
            after
                .iter()
                .filter(|was| {
                    let Some(is) = now.iter().find(|n| n.rel == was.rel) else {
                        // A file that went (a folder's files count each).
                        return !was.dir;
                    };
                    if is.dir != was.dir {
                        return true;
                    }
                    if is.dir {
                        return false;
                    }
                    if is.size != was.size {
                        return true;
                    }
                    is.modified != was.modified && file_hash(&joined(&i.path, &is.rel)) != was.hash
                })
                .count()
        })
        .sum()
}

/// Puts the files a task's steps touched back as they were copied, newest
/// copy first so the oldest wins. What it replaces is moved to the safe
/// folder, never deleted; what appeared after the agent's steps (a
/// download) is left where it is.
fn restore_task_files(dir: &Path, items: &[TaskItem]) -> Result<(), UndoError> {
    let mut aside = Aside {
        dir: dir.join(format!("replaced-{}", Uuid::new_v4().simple())),
        n: 0,
        failed: Vec::new(),
    };
    for item in items.iter().rev().filter(|i| i.touched) {
        if !parent_is_real(&item.path) {
            aside.failed.push(format!(
                "{} (a folder on the way to it is a link now)",
                item.path.display()
            ));
            continue;
        }
        // What the agent's steps left there: only that may be moved aside.
        let left: HashSet<PathBuf> = item
            .after
            .iter()
            .flatten()
            .map(|s| joined(&item.path, &s.rel))
            .collect();
        match &item.copy {
            None => {
                if left.contains(&item.path) && fs::symlink_metadata(&item.path).is_ok() {
                    aside.put(&item.path);
                }
            }
            Some(c) => restore_entry(&item.path, c, &left, &mut aside),
        }
        if let (Some(was), Some(made)) = (&item.siblings, &item.after_beside) {
            for now in beside_now(item).unwrap_or_default() {
                let held = was.contains(&now) || items.iter().any(|i| i.path == now);
                if !held && made.contains(&now) {
                    aside.put(&now);
                }
            }
        }
    }
    if aside.failed.is_empty() {
        return Ok(());
    }
    Err(UndoError::PartiallyChanged(format!(
        "I couldn't put back {}: {}. Anything I replaced is in the safe folder.",
        if aside.failed.len() == 1 {
            "one thing".to_string()
        } else {
            format!("{} things", aside.failed.len())
        },
        aside.failed.join("; ")
    )))
}

/// True when no folder on the way to `p` is a link (checked again just
/// before writing, as it may have become one since the copy).
fn parent_is_real(p: &Path) -> bool {
    let Some(parent) = p.parent() else {
        return false;
    };
    // The nearest folder on the way that is there now.
    let mut at = parent;
    loop {
        if fs::symlink_metadata(at).is_ok() {
            return at.canonicalize().ok().as_deref() == Some(at);
        }
        match at.parent() {
            Some(up) => at = up,
            None => return false,
        }
    }
}

/// Where a restore moves what it replaces, and what it couldn't do.
struct Aside {
    dir: PathBuf,
    n: usize,
    failed: Vec<String>,
}

impl Aside {
    /// Moves `p` to the safe folder. False (and noted) if it couldn't.
    fn put(&mut self, p: &Path) -> bool {
        let to = self
            .dir
            .join(self.n.to_string())
            .join(p.file_name().unwrap_or_default());
        self.n += 1;
        match move_path(p, &to) {
            Ok(()) => true,
            Err(e) => {
                self.failed
                    .push(format!("{} (I couldn't move it aside: {e})", p.display()));
                false
            }
        }
    }
}

/// Makes `path` what `copy` is. Within a folder, only what differs
/// changes, and something there that is neither in the copy nor in `left`
/// (what the agent's steps left) is not the task's and stays.
fn restore_entry(path: &Path, copy: &Path, left: &HashSet<PathBuf>, aside: &mut Aside) {
    let Ok(cm) = fs::symlink_metadata(copy) else {
        aside.failed.push(format!(
            "{} (its copy is no longer in the safe folder)",
            path.display()
        ));
        return;
    };
    let now = fs::symlink_metadata(path).ok();
    if cm.is_dir() {
        if now.as_ref().is_some_and(|m| m.is_dir()) {
            if let Ok(rd) = fs::read_dir(path) {
                for e in rd.flatten() {
                    let theirs = !left.contains(&e.path());
                    if !theirs && fs::symlink_metadata(copy.join(e.file_name())).is_err() {
                        aside.put(&e.path());
                    }
                }
            }
            match fs::read_dir(copy) {
                Ok(rd) => {
                    for e in rd.flatten() {
                        restore_entry(&path.join(e.file_name()), &e.path(), left, aside);
                    }
                }
                Err(e) => aside
                    .failed
                    .push(format!("{} ({})", path.display(), plain_io(&e))),
            }
            return;
        }
        if now.is_some() && !aside.put(path) {
            return;
        }
    } else if now.is_some() {
        if same_tree(path, copy) {
            return;
        }
        if !aside.put(path) {
            return;
        }
    }
    // The folders on the way are checked again: never write through a link.
    if !parent_is_real(path) {
        aside.failed.push(format!(
            "{} (a folder on the way to it is a link now)",
            path.display()
        ));
        return;
    }
    if let Err(e) = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| copy_tree(copy, path))
    {
        aside
            .failed
            .push(format!("{} ({})", path.display(), plain_io(&e)));
    }
}

// --------------------------------------------------------------- router

fn is_system_action(action: &str) -> bool {
    // Made apps live in the person's own folders and have their own restore points.
    !is_made_app_action(action)
        && !is_source_app_action(action)
        && ["apps.", "system.", "packages."]
            .iter()
            .any(|p| action.starts_with(p))
}

/// Where an app's own undo is reached (`AppUndo`, the computer service).
/// Set once the service exists; it is held weakly, so it never keeps the
/// service alive.
#[derive(Default)]
pub struct AppUndoSlot(Mutex<Option<std::sync::Weak<dyn AppUndo>>>);

impl AppUndoSlot {
    pub fn set(&self, app: &Arc<dyn AppUndo>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(app));
    }
    fn get(&self) -> Option<Arc<dyn AppUndo>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
    }
}

/// Picks the undo method per action: system snapshots only for system-level
/// changes, file staging or remembered settings for everything else, and
/// an app's own undo for the changes it took a token for (Task 17a).
pub struct RoutedUndo {
    system: Option<Box<dyn UndoStore>>,
    fallback: Box<dyn UndoStore>,
    app: Arc<AppUndoSlot>,
}

impl RoutedUndo {
    pub fn new(system: Box<dyn UndoStore>, fallback: Box<dyn UndoStore>) -> Self {
        RoutedUndo {
            system: Some(system),
            fallback,
            app: Arc::default(),
        }
    }

    /// No system snapshots on this computer: only `fallback` (and apps).
    pub fn staging(fallback: Box<dyn UndoStore>) -> Self {
        RoutedUndo {
            system: None,
            fallback,
            app: Arc::default(),
        }
    }

    /// App tokens are sent back through whatever `slot` holds.
    pub fn with_app_undo(mut self, slot: Arc<AppUndoSlot>) -> Self {
        self.app = slot;
        self
    }

    fn store_for(&self, action: &str) -> &dyn UndoStore {
        // A task's file copy ([`TASK_ACTION`]) is never a system action, so
        // it always goes to the staging copy: snapper covers root, not
        // the `@home` subvolume a student's files are on.
        match &self.system {
            Some(s) if is_system_action(action) => s.as_ref(),
            _ => self.fallback.as_ref(),
        }
    }
}

#[async_trait]
impl UndoStore for RoutedUndo {
    fn can_undo(&self, action: &str) -> bool {
        self.store_for(action).can_undo(action)
    }

    async fn before(&self, plan: &ActionPlan) -> Result<Snapshot, UndoError> {
        self.store_for(&plan.action).before(plan).await
    }

    async fn extend(
        &self,
        snap: &Snapshot,
        documents: &[String],
        targets: &[String],
    ) -> (Snapshot, Option<UndoError>) {
        match (&snap.kind, &self.system) {
            (SnapshotKind::System, Some(s)) => s.extend(snap, documents, targets).await,
            _ => self.fallback.extend(snap, documents, targets).await,
        }
    }

    async fn restore(&self, snap: &Snapshot) -> Result<(), UndoError> {
        match (&snap.kind, &self.system) {
            (SnapshotKind::System, Some(s)) => s.restore(snap).await,
            (
                SnapshotKind::AppToken {
                    app,
                    namespace,
                    window_key,
                    tab,
                    token,
                    label,
                },
                _,
            ) => match self.app.get() {
                Some(a) => {
                    a.undo(&ScreenToken {
                        app: app.clone(),
                        namespace: namespace.clone(),
                        window_key: window_key.clone(),
                        tab: tab.clone(),
                        token: token.clone(),
                    })
                    .await
                }
                None => Err(UndoError::Unavailable(format!(
                    "I can't reach the app to take back \"{label}\""
                ))),
            },
            _ => self.fallback.restore(snap).await,
        }
    }

    async fn after(&self, plan: &ActionPlan, outcome: &Outcome) -> Option<Snapshot> {
        self.store_for(&plan.action).after(plan, outcome).await
    }
}

// ------------------------------------------------------------ detection

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
        .unwrap_or(false)
}

/// Picks btrfs snapshots when the root filesystem is btrfs and snapper exists.
pub fn detect_undo_store(
    staging: PathBuf,
    file_roots: RootsFn,
    made_apps: Option<Arc<pikko_genapp::Store>>,
    app_sources: Option<Arc<dyn AppSourceRunner>>,
    journal: Option<Arc<crate::journal::Journal>>,
    app_undo: Arc<AppUndoSlot>,
) -> Box<dyn UndoStore> {
    let is_btrfs = SystemRunner
        .run(&["findmnt", "-no", "FSTYPE", "/"])
        .map(|s| s.trim() == "btrfs")
        .unwrap_or(false);
    let mut fallback = FallbackUndo::new(staging)
        .with_runner(Arc::new(SystemRunner))
        .with_file_roots_fn(file_roots);
    if let Some(store) = made_apps {
        fallback = fallback.with_made_apps(store);
    }
    if let Some(sources) = app_sources {
        fallback = fallback.with_app_sources(sources);
    }
    if let Some(journal) = journal {
        fallback = fallback.with_journal(journal);
    }
    let routed = if is_btrfs && on_path("snapper") {
        RoutedUndo::new(
            Box::new(BtrfsSnapper {
                runner: Arc::new(SystemRunner),
            }),
            Box::new(fallback),
        )
    } else {
        RoutedUndo::staging(Box::new(fallback))
    };
    Box::new(routed.with_app_undo(app_undo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_that_cannot_be_written_puts_the_files_back() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let file = root.join("old.deb");
        fs::write(&file, b"bytes").unwrap();
        // A folder where the restore list belongs, so writing it fails, as it
        // does on a full disk.
        let dir = root.join("staging/batch");
        fs::create_dir_all(dir.join("manifest.json")).unwrap();

        let err = stage_files(
            dir.clone(),
            vec![file.display().to_string()],
            None,
            "Free up space",
        )
        .unwrap_err();

        assert!(matches!(err, UndoError::Failed(_)), "{err:?}");
        assert!(err.to_string().contains("nothing was changed"), "{err}");
        assert_eq!(fs::read(&file).unwrap(), b"bytes");
        assert!(!dir.join("0").exists());
    }
}
