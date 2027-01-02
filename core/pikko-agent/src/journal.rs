//! The change journal (agent mode): every change an agent run makes is written down before it
//! happens, so it can be reviewed, put back, or accepted, and so a crash
//! never leaves a file half changed.
//!
//! Layout, under one folder (0700, files 0600):
//!
//! ```text
//! index.json            the runs (a cache; rebuilt from runs/ when damaged)
//! runs/<run>.jsonl      one record per line, appended and fsynced first
//! blobs/<sha256>        before-copies of edited files
//! trash/<run>/<n>/      things the run moved out of the way, with their names
//! ```
//!
//! The order for every change is: write the entry as `planned` (fsync), take
//! any before-copy (fsync), do the change with one atomic step (a rename),
//! mark the entry `done` (fsync). If the process dies in between, the next
//! [`Journal::open`] looks at the disk and either completes the entry or
//! rolls it back, so each file is fully changed or not changed at all.
//!
//! Nothing here is ever sent anywhere, and nothing is ever deleted except by
//! the 30-day sweep ([`Journal::sweep`]).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use pikko_ipc::{
    ChangeWhat, ConflictChoice, LineState, ReviewLine, ReviewStatus, ReviewView, UndoAsk, Via,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Days the originals are kept after the person accepts (or puts a line back).
pub const KEEP_DAYS: i64 = 30;
/// Days after which an unanswered review gets one nudge in the thread.
pub const NUDGE_DAYS: i64 = 14;
/// Days after which an unanswered review is closed as kept.
pub const UNREVIEWED_DAYS: i64 = 60;
const DAY: i64 = 86_400;

/// How much the journal may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// One before-copy (an edited file).
    pub per_file: u64,
    /// What one run may keep (before-copies and trashed files).
    pub per_run: u64,
    pub per_run_entries: usize,
    pub per_run_trashed: usize,
    /// The whole journal.
    pub total: u64,
    /// Also never more than a tenth of the free space on the journal's disk.
    pub free_tenth: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            per_file: 25 * 1024 * 1024,
            per_run: 200 * 1024 * 1024,
            per_run_entries: 300,
            per_run_trashed: 100,
            total: 2 * 1024 * 1024 * 1024,
            free_tenth: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JournalError {
    #[error("I need space to keep your originals. Free up some room or empty the undo history.")]
    Full,
    #[error("That file is too big for me to change and keep a way back, so I left it alone.")]
    TooBig,
    #[error("That is more changes than I make in one go, so I stopped.")]
    TooMany,
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Io(String),
    #[error("That change isn't in my records.")]
    Unknown,
    #[error("That was already put back.")]
    AlreadyUndone,
    /// A failure injected by a test at a named step.
    #[error("stopped at {0}")]
    Injected(String),
}

impl From<io::Error> for JournalError {
    fn from(e: io::Error) -> Self {
        JournalError::Io(format!(
            "A file operation didn't work ({})",
            crate::undo::plain_io(&e)
        ))
    }
}

/// How far one entry got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryState {
    Planned,
    Done,
    Failed,
    RolledBack,
}

/// What a file looked like when the run left it, to tell later whether the
/// person changed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: u64,
    pub mtime_ns: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Op {
    Created {
        path: PathBuf,
        #[serde(default)]
        is_dir: bool,
        /// The temporary name a file is written under before it is linked in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tmp: Option<PathBuf>,
    },
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    Trashed {
        path: PathBuf,
        trash: PathBuf,
    },
    Edited {
        path: PathBuf,
        tmp: PathBuf,
        /// The sha256 of the file before; also the name of its blob.
        before: String,
    },
}

impl Op {
    pub fn what(&self) -> ChangeWhat {
        match self {
            Op::Created { .. } => ChangeWhat::Created,
            Op::Moved { .. } => ChangeWhat::Moved,
            Op::Trashed { .. } => ChangeWhat::Trashed,
            Op::Edited { .. } => ChangeWhat::Edited,
        }
    }

    /// Where the thing is after the change.
    fn place(&self) -> &Path {
        match self {
            Op::Created { path, .. } | Op::Edited { path, .. } | Op::Trashed { path, .. } => path,
            Op::Moved { to, .. } => to,
        }
    }

    /// Every path the change names (the journal's own folder excluded).
    fn touched(&self) -> Vec<&Path> {
        match self {
            Op::Created { path, .. } | Op::Edited { path, .. } | Op::Trashed { path, .. } => {
                vec![path]
            }
            Op::Moved { from, to } => vec![from, to],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: Uuid,
    pub seq: u32,
    pub at: i64,
    pub op: Op,
    pub label: String,
    pub app: String,
    pub state: EntryState,
    pub line: LineState,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Fingerprint>,
    /// Bytes the journal holds for this entry (a blob or a trashed file).
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undone_at: Option<i64>,
    /// What the journal still holds after an undo (a file the undo moved aside).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMeta {
    pub run: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Uuid>,
    pub label: String,
    pub started: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    pub review: ReviewStatus,
    /// When the 30-day clock started: accept, or closed as kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<i64>,
    #[serde(default)]
    pub nudged: bool,
    /// Some of the run file could not be read.
    #[serde(default)]
    pub damaged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
enum Rec {
    Run {
        meta: RunMeta,
    },
    Entry {
        entry: Entry,
    },
    State {
        id: Uuid,
        state: EntryState,
        #[serde(default)]
        after: Option<Fingerprint>,
        #[serde(default)]
        size: u64,
    },
    Line {
        id: Uuid,
        line: LineState,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        undone_at: Option<i64>,
        #[serde(default)]
        retained: Option<PathBuf>,
    },
    Review {
        status: ReviewStatus,
        #[serde(default)]
        accepted_at: Option<i64>,
    },
    Nudged,
    Ended {
        at: i64,
    },
}

struct Run {
    meta: RunMeta,
    entries: Vec<Entry>,
}

impl Run {
    fn apply(&mut self, rec: Rec) {
        match rec {
            Rec::Run { meta } => self.meta = meta,
            Rec::Entry { entry } => self.entries.push(entry),
            Rec::State {
                id,
                state,
                after,
                size,
            } => {
                if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
                    e.state = state;
                    e.after = after;
                    e.size = size;
                }
            }
            Rec::Line {
                id,
                line,
                reason,
                undone_at,
                retained,
            } => {
                if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
                    e.line = line;
                    e.reason = reason;
                    if undone_at.is_some() {
                        e.undone_at = undone_at;
                    }
                    if retained.is_some() {
                        e.retained = retained;
                    }
                }
            }
            Rec::Review {
                status,
                accepted_at,
            } => {
                self.meta.review = status;
                if accepted_at.is_some() {
                    self.meta.accepted_at = accepted_at;
                }
            }
            Rec::Nudged => self.meta.nudged = true,
            Rec::Ended { at } => self.meta.ended = Some(at),
        }
    }
}

/// The run a change belongs to, carried by the task that makes it.
#[derive(Debug, Clone)]
pub struct RunCtx {
    pub run: Uuid,
    pub job: Option<Uuid>,
    pub label: String,
}

tokio::task_local! {
    /// The run the current task works for. The executor sets it around every
    /// tool it runs, so a tool never has to be told.
    pub static RUN: RunCtx;
}

/// The run of the current task, if it works for one.
pub fn current_run() -> Option<RunCtx> {
    RUN.try_with(|r| r.clone()).ok()
}

/// What a sweep did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Runs whose originals were let go (30 days after accept).
    pub purged: Vec<Uuid>,
    /// Open reviews that are 14 days old and have not been nudged yet:
    /// (run, job, how many changes).
    pub nudges: Vec<(Uuid, Option<Uuid>, usize)>,
    /// Open reviews closed as kept at day 60.
    pub closed_kept: Vec<Uuid>,
    pub freed_bytes: u64,
}

/// A step a test can stop at. In a debug build the same names can also be
/// asked for with `PIKKO_JOURNAL_FAILPOINT=name[:n]`, which aborts the whole
/// process (a kill) on the n-th time that step is reached.
#[derive(Debug, Clone)]
pub struct Failpoint {
    pub name: String,
    pub nth: u32,
}

struct Inner {
    runs: BTreeMap<Uuid, Run>,
    hits: BTreeMap<String, u32>,
}

type Notify = Arc<dyn Fn(Uuid) + Send + Sync>;
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct Journal {
    dir: PathBuf,
    home: Option<PathBuf>,
    inner: Mutex<Inner>,
    limits: Limits,
    clock: Clock,
    notify: Mutex<Option<Notify>>,
    failpoint: Mutex<Option<Failpoint>>,
    env_failpoint: Option<Failpoint>,
    /// Notes from the last open (a run file that was set aside).
    pub open_notes: Mutex<Vec<String>>,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn private_dir(p: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if !p.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)?;
    }
    fs::set_permissions(p, fs::Permissions::from_mode(0o700))
}
#[cfg(not(unix))]
fn private_dir(p: &Path) -> io::Result<()> {
    fs::create_dir_all(p)
}

#[cfg(unix)]
fn private_file(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn private_file(_p: &Path) {}

fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

fn hash_file(p: &Path) -> io::Result<String> {
    let mut f = fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn fingerprint(p: &Path, with_hash: bool) -> io::Result<Fingerprint> {
    let meta = fs::symlink_metadata(p)?;
    Ok(Fingerprint {
        size: if meta.is_file() { meta.len() } else { 0 },
        mtime_ns: mtime_ns(&meta),
        hash: if with_hash && meta.is_file() {
            Some(hash_file(p)?)
        } else {
            None
        },
    })
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn dir_is_empty(p: &Path) -> bool {
    fs::read_dir(p)
        .map(|mut d| d.next().is_none())
        .unwrap_or(false)
}

/// The size of a file, or of everything in a folder.
fn tree_size(p: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(p) else {
        return 0;
    };
    if meta.is_dir() {
        fs::read_dir(p)
            .map(|d| d.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// `name`, or `name (2)`, `name (3)`... that doesn't exist in `dir`.
pub fn unique_in(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2u32..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !exists(p))
        .expect("an unused name")
}

fn append_line(path: &Path, rec: &Rec) -> io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    private_file(path);
    let mut line = serde_json::to_vec(rec).map_err(io::Error::other)?;
    line.push(b'\n');
    f.write_all(&line)?;
    f.sync_all()
}

/// Writes `bytes` to `path` through a temporary name, so a reader (or a
/// crash) sees the old file or the whole new one.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        private_file(&tmp);
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // the field types differ between systems
fn free_bytes(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `st` a valid out pointer.
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
    (rc == 0).then(|| (st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}
#[cfg(not(unix))]
fn free_bytes(_p: &Path) -> Option<u64> {
    None
}

/// File kinds a rename must never turn a plain file into, or out of.
const RUNNABLE: &[&str] = &[
    "exe", "bat", "cmd", "com", "scr", "msi", "sh", "command", "app", "deb", "rpm", "appimage",
    "jar", "ps1", "vbs", "pkg", "dmg", "desktop",
];

pub fn is_runnable_ext(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| RUNNABLE.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// What a piece of new content is.
pub enum Content<'a> {
    Folder,
    Text(&'a [u8]),
    CopyOf(&'a Path),
}

/// The result of one change, for the tool to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub entry: Uuid,
    pub run: Uuid,
    pub path: PathBuf,
}

/// What an undo did to one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoResult {
    pub line: LineState,
    pub reason: String,
}

impl Journal {
    /// Opens (and recovers) the journal in `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Journal> {
        let dir = dir.into();
        private_dir(&dir)?;
        for sub in ["runs", "blobs", "trash"] {
            private_dir(&dir.join(sub))?;
        }
        let env_failpoint = if cfg!(debug_assertions) {
            std::env::var("PIKKO_JOURNAL_FAILPOINT").ok().map(|v| {
                let (name, nth) = v.split_once(':').unwrap_or((&v, "1"));
                Failpoint {
                    name: name.to_string(),
                    nth: nth.parse().unwrap_or(1),
                }
            })
        } else {
            None
        };
        let j = Journal {
            dir,
            home: None,
            inner: Mutex::new(Inner {
                runs: BTreeMap::new(),
                hits: BTreeMap::new(),
            }),
            limits: Limits::default(),
            clock: Arc::new(unix_now),
            notify: Mutex::new(None),
            failpoint: Mutex::new(None),
            env_failpoint,
            open_notes: Mutex::new(Vec::new()),
        };
        j.load()?;
        Ok(j)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Home-relative folder names in review lines are made against this.
    pub fn with_home(mut self, home: PathBuf) -> Self {
        self.home = Some(home.canonicalize().unwrap_or(home));
        self
    }

    /// The home folder this journal was opened for, if it was told.
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// Called (outside any lock) with the run's id whenever its changes or its
    /// review change.
    pub fn on_change(&self, f: Notify) {
        *self.notify.lock().unwrap() = Some(f);
    }

    /// Stops the process (as an error) at the nth time step `name` is reached.
    pub fn set_failpoint(&self, fp: Option<Failpoint>) {
        *self.failpoint.lock().unwrap() = fp;
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fire(&self, run: Uuid) {
        let f = self.notify.lock().unwrap().clone();
        if let Some(f) = f {
            f(run);
        }
    }

    fn fp(&self, inner: &mut Inner, name: &str) -> Result<(), JournalError> {
        let n = {
            let c = inner.hits.entry(name.to_string()).or_insert(0);
            *c += 1;
            *c
        };
        if let Some(f) = self.failpoint.lock().unwrap().as_ref()
            && f.name == name
            && f.nth == n
        {
            return Err(JournalError::Injected(name.to_string()));
        }
        if let Some(f) = &self.env_failpoint
            && f.name == name
            && f.nth == n
        {
            std::process::abort();
        }
        Ok(())
    }

    fn run_path(&self, run: Uuid) -> PathBuf {
        self.dir.join("runs").join(format!("{run}.jsonl"))
    }

    fn trash_dir(&self, run: Uuid) -> PathBuf {
        self.dir.join("trash").join(run.to_string())
    }

    fn blob_path(&self, hash: &str) -> PathBuf {
        self.dir.join("blobs").join(hash)
    }

    // ------------------------------------------------------------ loading

    fn load(&self) -> io::Result<()> {
        let index = self.dir.join("index.json");
        if let Ok(text) = fs::read_to_string(&index)
            && serde_json::from_str::<Vec<RunMeta>>(&text).is_err()
        {
            let _ = fs::rename(&index, self.dir.join("index.json.bad"));
            self.open_notes
                .lock()
                .unwrap()
                .push("The undo index was damaged, so I rebuilt it from my run records.".into());
        }
        let mut found = BTreeMap::new();
        for entry in fs::read_dir(self.dir.join("runs"))?.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if let Some(run) = self.read_run(&path) {
                found.insert(run.meta.run, run);
            }
        }
        self.lock().runs = found;
        self.recover();
        self.write_index();
        Ok(())
    }

    /// Reads one run file. Unreadable lines are skipped; a file with any (but
    /// a torn last line) is copied aside as `.bad` and the run says so.
    fn read_run(&self, path: &Path) -> Option<Run> {
        let text = fs::read_to_string(path).ok()?;
        let lines: Vec<&str> = text.lines().collect();
        let mut run: Option<Run> = None;
        let mut bad = false;
        for (i, l) in lines.iter().enumerate() {
            if l.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Rec>(l) {
                Ok(Rec::Run { meta }) => match run.as_mut() {
                    Some(r) => r.meta = meta,
                    None => {
                        run = Some(Run {
                            meta,
                            entries: vec![],
                        })
                    }
                },
                Ok(rec) => {
                    if let Some(r) = run.as_mut() {
                        r.apply(rec);
                    }
                }
                // A write cut short by a crash is only ever the last line.
                Err(_) if i + 1 == lines.len() && !text.ends_with('\n') => {}
                Err(_) => bad = true,
            }
        }
        if bad {
            let mut aside = path.as_os_str().to_owned();
            aside.push(".bad");
            let _ = fs::copy(path, PathBuf::from(aside));
            self.open_notes
                .lock()
                .unwrap()
                .push("I couldn't read some of what I did. I kept the part I could read.".into());
        }
        let mut run = run?;
        if bad {
            run.meta.damaged = true;
        }
        Some(run)
    }

    fn write_index(&self) {
        let metas: Vec<RunMeta> = self.lock().runs.values().map(|r| r.meta.clone()).collect();
        if let Ok(bytes) = serde_json::to_vec_pretty(&metas) {
            let _ = write_atomic(&self.dir.join("index.json"), &bytes);
        }
    }

    // ----------------------------------------------------------- recovery

    /// Finishes or rolls back every entry a crash left `planned`: after this
    /// each file is fully changed or not changed at all.
    fn recover(&self) {
        let mut guard = self.lock();
        let ids: Vec<(Uuid, Uuid)> = guard
            .runs
            .values()
            .flat_map(|r| {
                r.entries
                    .iter()
                    .filter(|e| e.state == EntryState::Planned)
                    .map(|e| (r.meta.run, e.id))
            })
            .collect();
        for (run, id) in ids {
            let Some(entry) = guard
                .runs
                .get(&run)
                .and_then(|r| r.entries.iter().find(|e| e.id == id))
                .cloned()
            else {
                continue;
            };
            let (state, after, size) = self.reconcile(&entry);
            let rec = Rec::State {
                id,
                state,
                after,
                size,
            };
            let _ = append_line(&self.run_path(run), &rec);
            if let Some(r) = guard.runs.get_mut(&run) {
                r.apply(rec);
            }
        }
    }

    /// Looks at the disk and decides how a half-done entry ended.
    fn reconcile(&self, e: &Entry) -> (EntryState, Option<Fingerprint>, u64) {
        match &e.op {
            Op::Created { path, is_dir, tmp } => {
                if let Some(t) = tmp {
                    // The final name is linked in only after the data is safe.
                    if exists(path) && exists(t) {
                        let _ = fs::remove_file(t);
                    } else if exists(t) {
                        let _ = fs::remove_file(t);
                        return (EntryState::RolledBack, None, 0);
                    }
                }
                if exists(path) {
                    (EntryState::Done, fingerprint(path, !*is_dir).ok(), 0)
                } else {
                    (EntryState::RolledBack, None, 0)
                }
            }
            Op::Moved { from, to } => {
                if exists(to) && !exists(from) {
                    (EntryState::Done, fingerprint(to, false).ok(), 0)
                } else {
                    (EntryState::RolledBack, None, 0)
                }
            }
            Op::Trashed { path, trash } => {
                if exists(trash) && !exists(path) {
                    (EntryState::Done, None, tree_size(trash))
                } else {
                    // A copy that was not followed by the removal: drop the copy.
                    if exists(trash) && exists(path) {
                        let _ = fs::remove_dir_all(trash).or_else(|_| fs::remove_file(trash));
                    }
                    (EntryState::RolledBack, None, 0)
                }
            }
            Op::Edited { path, tmp, before } => {
                let _ = fs::remove_file(tmp);
                let current = hash_file(path).ok();
                if current.as_deref() == Some(before.as_str()) {
                    (EntryState::RolledBack, None, 0)
                } else if self.blob_path(before).exists() {
                    (
                        EntryState::Done,
                        fingerprint(path, true).ok(),
                        fs::metadata(self.blob_path(before))
                            .map(|m| m.len())
                            .unwrap_or(0),
                    )
                } else {
                    // Changed, and no copy to go back to: say so rather than guess.
                    (EntryState::Failed, None, 0)
                }
            }
        }
    }

    // ------------------------------------------------------------ writing

    fn append(&self, inner: &mut Inner, run: Uuid, rec: Rec) -> Result<(), JournalError> {
        append_line(&self.run_path(run), &rec)?;
        if let Some(r) = inner.runs.get_mut(&run) {
            r.apply(rec);
        }
        Ok(())
    }

    /// Starts a run's record (or finds it). A run the person already
    /// answered cannot be added to.
    fn ensure_run(&self, inner: &mut Inner, ctx: &RunCtx) -> Result<(), JournalError> {
        if inner.runs.contains_key(&ctx.run) {
            return Ok(());
        }
        let meta = RunMeta {
            run: ctx.run,
            job: ctx.job,
            label: ctx.label.clone(),
            started: self.now(),
            ended: None,
            review: ReviewStatus::Open,
            accepted_at: None,
            nudged: false,
            damaged: false,
        };
        private_dir(&self.trash_dir(ctx.run)).ok();
        let rec = Rec::Run { meta: meta.clone() };
        append_line(&self.run_path(ctx.run), &rec)?;
        inner.runs.insert(
            ctx.run,
            Run {
                meta,
                entries: vec![],
            },
        );
        Ok(())
    }

    /// Bytes held by one entry (a blob once per hash, a trashed file, a file
    /// an undo moved aside).
    fn held(e: &Entry) -> u64 {
        match e.line {
            LineState::Undone => {
                if e.retained.is_some() {
                    tree_size_opt(&e.retained)
                } else {
                    0
                }
            }
            _ if e.state == EntryState::Done => e.size,
            _ => 0,
        }
    }

    fn run_bytes(r: &Run) -> u64 {
        r.entries.iter().map(Self::held).sum()
    }

    fn total_bytes(inner: &Inner) -> u64 {
        inner.runs.values().map(Self::run_bytes).sum()
    }

    /// Room for `need` more bytes in this run and in the journal.
    fn room(&self, inner: &Inner, run: Uuid, need: u64) -> Result<(), JournalError> {
        let used_run = inner.runs.get(&run).map(Self::run_bytes).unwrap_or(0);
        if used_run + need > self.limits.per_run {
            return Err(JournalError::Full);
        }
        let mut cap = self.limits.total;
        if self.limits.free_tenth
            && let Some(free) = free_bytes(&self.dir)
        {
            cap = cap.min((free + Self::total_bytes(inner)) / 10);
        }
        if Self::total_bytes(inner) + need > cap {
            return Err(JournalError::Full);
        }
        Ok(())
    }

    fn check_count(&self, inner: &Inner, run: Uuid, trashing: bool) -> Result<(), JournalError> {
        let Some(r) = inner.runs.get(&run) else {
            return Ok(());
        };
        if r.entries.len() >= self.limits.per_run_entries {
            return Err(JournalError::TooMany);
        }
        if trashing
            && r.entries
                .iter()
                .filter(|e| matches!(e.op, Op::Trashed { .. }))
                .count()
                >= self.limits.per_run_trashed
        {
            return Err(JournalError::TooMany);
        }
        Ok(())
    }

    fn plan_entry(
        &self,
        inner: &mut Inner,
        ctx: &RunCtx,
        op: Op,
        label: &str,
    ) -> Result<Uuid, JournalError> {
        let seq = inner
            .runs
            .get(&ctx.run)
            .map(|r| r.entries.len() as u32)
            .unwrap_or(0);
        let id = Uuid::new_v4();
        let entry = Entry {
            id,
            seq,
            at: self.now(),
            op,
            label: label.to_string(),
            app: "Files".into(),
            state: EntryState::Planned,
            line: LineState::Kept,
            reason: String::new(),
            after: None,
            size: 0,
            undone_at: None,
            retained: None,
        };
        self.append(inner, ctx.run, Rec::Entry { entry })?;
        Ok(id)
    }

    fn finish_entry(
        &self,
        inner: &mut Inner,
        run: Uuid,
        id: Uuid,
        state: EntryState,
        after: Option<Fingerprint>,
        size: u64,
    ) -> Result<(), JournalError> {
        self.append(
            inner,
            run,
            Rec::State {
                id,
                state,
                after,
                size,
            },
        )
    }

    fn guard_path(&self, p: &Path) -> Result<(), JournalError> {
        let plain = p.is_absolute()
            && !p
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
        if !plain {
            return Err(JournalError::Refused(
                "I won't touch a path that looks unsafe.".into(),
            ));
        }
        if p.starts_with(&self.dir) {
            return Err(JournalError::Refused(
                "That is where I keep your originals, so I won't touch it.".into(),
            ));
        }
        Ok(())
    }

    /// Makes a new file or folder `name` in `folder`. It never overwrites: a
    /// taken name gets a number.
    pub fn create(
        &self,
        ctx: &RunCtx,
        folder: &Path,
        name: &str,
        content: Content<'_>,
    ) -> Result<Made, JournalError> {
        self.guard_path(folder)?;
        let made = {
            let mut g = self.lock();
            self.ensure_run(&mut g, ctx)?;
            self.check_count(&g, ctx.run, false)?;
            if !fs::symlink_metadata(folder)?.is_dir() {
                return Err(JournalError::Refused("That folder isn't there.".into()));
            }
            let is_dir = matches!(content, Content::Folder);
            let path = unique_in(folder, name);
            let tmp =
                (!is_dir).then(|| folder.join(format!(".pikko-{}.tmp", Uuid::new_v4().simple())));
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let id = self.plan_entry(
                &mut g,
                ctx,
                Op::Created {
                    path: path.clone(),
                    is_dir,
                    tmp: tmp.clone(),
                },
                &label,
            )?;
            let result = (|| -> Result<Fingerprint, JournalError> {
                self.fp(&mut g, "after_plan")?;
                match (&content, &tmp) {
                    (Content::Folder, _) => fs::create_dir(&path)?,
                    (Content::Text(bytes), Some(t)) => {
                        let mut f = fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(t)?;
                        f.write_all(bytes)?;
                        f.sync_all()?;
                    }
                    (Content::CopyOf(src), Some(t)) => {
                        let meta = fs::symlink_metadata(src)?;
                        if !meta.is_file() {
                            return Err(JournalError::Refused(
                                "I can only copy a plain file.".into(),
                            ));
                        }
                        if meta.len() > self.limits.per_file {
                            return Err(JournalError::TooBig);
                        }
                        fs::copy(src, t)?;
                        fs::File::open(t)?.sync_all()?;
                    }
                    _ => {}
                }
                self.fp(&mut g, "before_link")?;
                if let Some(t) = &tmp {
                    // A hard link never replaces what is there.
                    match fs::hard_link(t, &path) {
                        Ok(()) => {
                            fs::remove_file(t)?;
                        }
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                            let _ = fs::remove_file(t);
                            return Err(JournalError::Refused("That name was just taken.".into()));
                        }
                        Err(_) => {
                            if exists(&path) {
                                let _ = fs::remove_file(t);
                                return Err(JournalError::Refused(
                                    "That name was just taken.".into(),
                                ));
                            }
                            fs::rename(t, &path)?;
                        }
                    }
                }
                self.fp(&mut g, "after_apply")?;
                Ok(fingerprint(&path, !is_dir)?)
            })();
            match result {
                Ok(fp) => {
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Done, Some(fp), 0)?;
                    Made {
                        entry: id,
                        run: ctx.run,
                        path,
                    }
                }
                Err(JournalError::Injected(s)) => return Err(JournalError::Injected(s)),
                Err(e) => {
                    if let Some(t) = &tmp {
                        let _ = fs::remove_file(t);
                    }
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Failed, None, 0)?;
                    return Err(e);
                }
            }
        };
        self.fire(ctx.run);
        Ok(made)
    }

    /// Moves `from` into `to_folder`, or, with `new_name`, renames it there.
    pub fn relocate(
        &self,
        ctx: &RunCtx,
        from: &Path,
        to_folder: &Path,
        new_name: Option<&str>,
    ) -> Result<Made, JournalError> {
        self.guard_path(from)?;
        self.guard_path(to_folder)?;
        let made = {
            let mut g = self.lock();
            self.ensure_run(&mut g, ctx)?;
            self.check_count(&g, ctx.run, false)?;
            let meta = fs::symlink_metadata(from)
                .map_err(|_| JournalError::Refused("I couldn't find that file.".into()))?;
            if meta.file_type().is_symlink() {
                return Err(JournalError::Refused("I won't move a link.".into()));
            }
            if !fs::symlink_metadata(to_folder)?.is_dir() {
                return Err(JournalError::Refused("That folder isn't there.".into()));
            }
            let name = match new_name {
                Some(n) => n.to_string(),
                None => from
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            };
            if from.parent() == Some(to_folder)
                && from.file_name().map(|n| n.to_string_lossy()) == Some(name.as_str().into())
            {
                return Err(JournalError::Refused("It's already there.".into()));
            }
            if meta.is_dir() && to_folder.starts_with(from) {
                return Err(JournalError::Refused(
                    "A folder can't go inside itself.".into(),
                ));
            }
            let to = unique_in(to_folder, &name);
            let label = to
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let id = self.plan_entry(
                &mut g,
                ctx,
                Op::Moved {
                    from: from.to_path_buf(),
                    to: to.clone(),
                },
                &label,
            )?;
            let result = (|| -> Result<Fingerprint, JournalError> {
                self.fp(&mut g, "after_plan")?;
                match fs::rename(from, &to) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                        return Err(JournalError::Refused(
                            "I can only move things within one disk for now.".into(),
                        ));
                    }
                    Err(e) => return Err(e.into()),
                }
                self.fp(&mut g, "after_apply")?;
                Ok(fingerprint(&to, false)?)
            })();
            match result {
                Ok(fp) => {
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Done, Some(fp), 0)?;
                    Made {
                        entry: id,
                        run: ctx.run,
                        path: to,
                    }
                }
                Err(JournalError::Injected(s)) => return Err(JournalError::Injected(s)),
                Err(e) => {
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Failed, None, 0)?;
                    return Err(e);
                }
            }
        };
        self.fire(ctx.run);
        Ok(made)
    }

    /// Moves `path` into this run's trash. Never deletes.
    pub fn trash(&self, ctx: &RunCtx, path: &Path) -> Result<Made, JournalError> {
        self.guard_path(path)?;
        let made = {
            let mut g = self.lock();
            self.ensure_run(&mut g, ctx)?;
            self.check_count(&g, ctx.run, true)?;
            let meta = fs::symlink_metadata(path)
                .map_err(|_| JournalError::Refused("I couldn't find that file.".into()))?;
            if meta.file_type().is_symlink() {
                return Err(JournalError::Refused("I won't move a link.".into()));
            }
            let size = tree_size(path);
            self.room(&g, ctx.run, size)?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let seq = g.runs.get(&ctx.run).map(|r| r.entries.len()).unwrap_or(0);
            let trash = self.trash_dir(ctx.run).join(seq.to_string()).join(&name);
            let id = self.plan_entry(
                &mut g,
                ctx,
                Op::Trashed {
                    path: path.to_path_buf(),
                    trash: trash.clone(),
                },
                &name,
            )?;
            let result = (|| -> Result<(), JournalError> {
                self.fp(&mut g, "after_plan")?;
                if let Some(p) = trash.parent() {
                    private_dir(p)?;
                }
                crate::undo::move_path(path, &trash)
                    .map_err(|e| JournalError::Io(e.to_string()))?;
                self.fp(&mut g, "after_apply")?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Done, None, size)?;
                    Made {
                        entry: id,
                        run: ctx.run,
                        path: path.to_path_buf(),
                    }
                }
                Err(JournalError::Injected(s)) => return Err(JournalError::Injected(s)),
                Err(e) => {
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Failed, None, 0)?;
                    return Err(e);
                }
            }
        };
        self.fire(ctx.run);
        Ok(made)
    }

    /// Replaces the contents of a file, keeping the old bytes as a blob.
    /// (Used by the Office tools in a later step; here for the journal's own
    /// tests and so the kind is complete.)
    pub fn edit(&self, ctx: &RunCtx, path: &Path, new_bytes: &[u8]) -> Result<Made, JournalError> {
        self.guard_path(path)?;
        let made = {
            let mut g = self.lock();
            self.ensure_run(&mut g, ctx)?;
            self.check_count(&g, ctx.run, false)?;
            let meta = fs::symlink_metadata(path)
                .map_err(|_| JournalError::Refused("I couldn't find that file.".into()))?;
            if !meta.is_file() {
                return Err(JournalError::Refused(
                    "I can only change a plain file.".into(),
                ));
            }
            if meta.len() > self.limits.per_file {
                return Err(JournalError::TooBig);
            }
            let before = hash_file(path)?;
            // The same bytes are stored once, however many runs change them.
            let blob = self.blob_path(&before);
            let new_blob = !blob.exists();
            if new_blob {
                self.room(&g, ctx.run, meta.len())?;
            }
            let tmp = path.with_file_name(format!(".pikko-{}.tmp", Uuid::new_v4().simple()));
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let id = self.plan_entry(
                &mut g,
                ctx,
                Op::Edited {
                    path: path.to_path_buf(),
                    tmp: tmp.clone(),
                    before: before.clone(),
                },
                &label,
            )?;
            let result = (|| -> Result<Fingerprint, JournalError> {
                self.fp(&mut g, "after_plan")?;
                if new_blob {
                    let part = blob.with_extension("part");
                    fs::copy(path, &part)?;
                    private_file(&part);
                    fs::File::open(&part)?.sync_all()?;
                    fs::rename(&part, &blob)?;
                }
                self.fp(&mut g, "after_blob")?;
                {
                    let mut f = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&tmp)?;
                    f.write_all(new_bytes)?;
                    f.sync_all()?;
                }
                let _ = fs::set_permissions(&tmp, meta.permissions());
                self.fp(&mut g, "before_rename")?;
                fs::rename(&tmp, path)?;
                self.fp(&mut g, "after_apply")?;
                Ok(fingerprint(path, true)?)
            })();
            match result {
                Ok(fp) => {
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Done, Some(fp), meta.len())?;
                    Made {
                        entry: id,
                        run: ctx.run,
                        path: path.to_path_buf(),
                    }
                }
                Err(JournalError::Injected(s)) => return Err(JournalError::Injected(s)),
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    self.finish_entry(&mut g, ctx.run, id, EntryState::Failed, None, 0)?;
                    return Err(e);
                }
            }
        };
        self.fire(ctx.run);
        Ok(made)
    }

    // -------------------------------------------------------------- undo

    /// The later, still-kept changes that touch what this one left, newest
    /// first. Putting this one back first would break them.
    fn dependents(r: &Run, idx: usize) -> Vec<usize> {
        let place = r.entries[idx].op.place().to_path_buf();
        let mut out = Vec::new();
        let mut places = vec![place];
        for (i, e) in r.entries.iter().enumerate().skip(idx + 1) {
            if e.state != EntryState::Done || e.line != LineState::Kept {
                continue;
            }
            let touches =
                e.op.touched()
                    .iter()
                    .any(|p| places.iter().any(|q| p.starts_with(q)));
            if touches {
                places.push(e.op.place().to_path_buf());
                if let Op::Moved { from, .. } = &e.op {
                    places.push(from.clone());
                }
                out.push(i);
            }
        }
        out.reverse();
        out
    }

    fn undo_dir(&self, run: Uuid, seq: u32, tag: &str) -> PathBuf {
        self.trash_dir(run).join(format!("{seq}-{tag}"))
    }

    /// Puts one entry back. `choice` settles a conflict.
    fn undo_entry(
        &self,
        inner: &mut Inner,
        run: Uuid,
        idx: usize,
        choice: Option<ConflictChoice>,
    ) -> Result<UndoResult, JournalError> {
        let e = inner
            .runs
            .get(&run)
            .and_then(|r| r.entries.get(idx))
            .cloned()
            .ok_or(JournalError::Unknown)?;
        if e.line == LineState::Undone {
            return Err(JournalError::AlreadyUndone);
        }
        if e.state != EntryState::Done {
            return Ok(UndoResult {
                line: LineState::FailedToUndo,
                reason: "That change never finished, so there is nothing to put back.".into(),
            });
        }
        let outcome = self.undo_op(&e, run, choice);
        let (line, reason, retained) = match outcome {
            Ok((line, reason, retained)) => (line, reason, retained),
            Err(JournalError::Injected(s)) => return Err(JournalError::Injected(s)),
            Err(err) => (LineState::FailedToUndo, err.to_string(), None),
        };
        let undone_at = (line == LineState::Undone).then(|| self.now());
        self.append(
            inner,
            run,
            Rec::Line {
                id: e.id,
                line,
                reason: reason.clone(),
                undone_at,
                retained,
            },
        )?;
        Ok(UndoResult { line, reason })
    }

    #[allow(clippy::type_complexity)]
    fn undo_op(
        &self,
        e: &Entry,
        run: Uuid,
        choice: Option<ConflictChoice>,
    ) -> Result<(LineState, String, Option<PathBuf>), JournalError> {
        let gone = || {
            Ok((
                LineState::FailedToUndo,
                "It's not there any more.".to_string(),
                None,
            ))
        };
        let conflict = || {
            Ok((
                LineState::Conflict,
                "You changed this after I did.".to_string(),
                None,
            ))
        };
        let kept = || Ok((LineState::Kept, "You kept your version.".to_string(), None));
        let changed = |p: &Path, is_dir: bool| -> bool {
            if is_dir {
                return !dir_is_empty(p);
            }
            match (&e.after, fingerprint(p, true)) {
                (Some(a), Ok(now)) => a.hash != now.hash || a.size != now.size,
                _ => true,
            }
        };
        match &e.op {
            Op::Created { path, is_dir, .. } => {
                if !exists(path) {
                    return gone();
                }
                if changed(path, *is_dir) {
                    match choice {
                        None => return conflict(),
                        Some(ConflictChoice::KeepMine) => return kept(),
                        Some(ConflictChoice::PutOriginalBack) => {}
                    }
                }
                let name = path.file_name().unwrap_or_default();
                let dest = self.undo_dir(run, e.seq, "undo").join(name);
                crate::undo::move_path(path, &dest).map_err(|e| JournalError::Io(e.to_string()))?;
                Ok((LineState::Undone, "Put back.".into(), Some(dest)))
            }
            Op::Moved { from, to } => {
                if !exists(to) {
                    return gone();
                }
                let name = from
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let dir = from.parent().unwrap_or(Path::new("/"));
                fs::create_dir_all(dir)?;
                let dest = unique_in(dir, &name);
                let note = if dest == *from {
                    "Put back.".to_string()
                } else {
                    "Something is already at the old place, so I put it beside that.".to_string()
                };
                fs::rename(to, &dest)?;
                Ok((LineState::Undone, note, None))
            }
            Op::Trashed { path, trash } => {
                if !exists(trash) {
                    return gone();
                }
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let dir = path.parent().unwrap_or(Path::new("/"));
                fs::create_dir_all(dir)?;
                let dest = unique_in(dir, &name);
                let note = if dest == *path {
                    "Put back.".to_string()
                } else {
                    "Something is already at the old place, so I put it beside that.".to_string()
                };
                crate::undo::move_path(trash, &dest)
                    .map_err(|e| JournalError::Io(e.to_string()))?;
                Ok((LineState::Undone, note, None))
            }
            Op::Edited { path, before, .. } => {
                let blob = self.blob_path(before);
                if !blob.exists() {
                    return Ok((
                        LineState::FailedToUndo,
                        "The original isn't kept any more.".into(),
                        None,
                    ));
                }
                let mut retained = None;
                if exists(path) {
                    if changed(path, false) {
                        match choice {
                            None => return conflict(),
                            Some(ConflictChoice::KeepMine) => return kept(),
                            Some(ConflictChoice::PutOriginalBack) => {
                                let name = path.file_name().unwrap_or_default();
                                let mine = self.undo_dir(run, e.seq, "mine").join(name);
                                if let Some(p) = mine.parent() {
                                    private_dir(p)?;
                                }
                                fs::copy(path, &mine)?;
                                retained = Some(mine);
                            }
                        }
                    }
                } else {
                    // Gone: the original returns beside where it was.
                }
                let tmp = path.with_file_name(format!(".pikko-{}.tmp", Uuid::new_v4().simple()));
                fs::copy(&blob, &tmp)?;
                fs::File::open(&tmp)?.sync_all()?;
                fs::rename(&tmp, path)?;
                Ok((LineState::Undone, "Put back.".into(), retained))
            }
        }
    }

    fn entry_index(inner: &Inner, run: Uuid, line: Uuid) -> Result<usize, JournalError> {
        inner
            .runs
            .get(&run)
            .and_then(|r| r.entries.iter().position(|e| e.id == line))
            .ok_or(JournalError::Unknown)
    }

    /// How many later changes putting this line back would also put back.
    pub fn undo_also(&self, run: Uuid, line: Uuid) -> Result<u32, JournalError> {
        let g = self.lock();
        let idx = Self::entry_index(&g, run, line)?;
        let r = g.runs.get(&run).ok_or(JournalError::Unknown)?;
        Ok(Self::dependents(r, idx).len() as u32)
    }

    /// Puts one line back. Later changes to the same place are put back first
    /// (newest first) when `with_dependents` is true; otherwise a line that
    /// has some is refused so the caller can ask.
    pub fn undo_line(
        &self,
        run: Uuid,
        line: Uuid,
        with_dependents: bool,
        choice: Option<ConflictChoice>,
    ) -> Result<UndoResult, JournalError> {
        let result = {
            let mut g = self.lock();
            let idx = Self::entry_index(&g, run, line)?;
            let deps = Self::dependents(g.runs.get(&run).ok_or(JournalError::Unknown)?, idx);
            if !deps.is_empty() && !with_dependents {
                return Err(JournalError::Refused(format!(
                    "This also puts back {} later change{} to the same place.",
                    deps.len(),
                    if deps.len() == 1 { "" } else { "s" }
                )));
            }
            for d in deps {
                let r = self.undo_entry(&mut g, run, d, None)?;
                if r.line != LineState::Undone {
                    return Ok(UndoResult {
                        line: LineState::FailedToUndo,
                        reason: "A later change to the same place couldn't be put back first."
                            .into(),
                    });
                }
            }
            let r = self.undo_entry(&mut g, run, idx, choice);
            self.fp(&mut g, "after_undo")?;
            r?
        };
        self.fire(run);
        Ok(result)
    }

    /// Puts back every line that can be, newest first, then closes the card
    /// as all or partly undone (it stays open when nothing could be put back).
    pub fn undo_all(&self, run: Uuid) -> Result<Vec<(Uuid, UndoResult)>, JournalError> {
        let out = {
            let mut g = self.lock();
            let n = g.runs.get(&run).ok_or(JournalError::Unknown)?.entries.len();
            let mut out = Vec::new();
            for idx in (0..n).rev() {
                let (id, eligible) = {
                    let e = &g.runs[&run].entries[idx];
                    (
                        e.id,
                        e.state == EntryState::Done
                            && matches!(
                                e.line,
                                LineState::Kept | LineState::Conflict | LineState::FailedToUndo
                            ),
                    )
                };
                if !eligible {
                    continue;
                }
                let r = self.undo_entry(&mut g, run, idx, None)?;
                self.fp(&mut g, "after_undo")?;
                out.push((id, r));
            }
            let r = &g.runs[&run];
            let done: Vec<&Entry> = r
                .entries
                .iter()
                .filter(|e| e.state == EntryState::Done)
                .collect();
            let undone = done.iter().filter(|e| e.line == LineState::Undone).count();
            // A card the person already answered keeps how they answered it.
            if undone > 0 && r.meta.review == ReviewStatus::Open {
                let status = if undone == done.len() {
                    ReviewStatus::AllUndone
                } else {
                    ReviewStatus::PartlyUndone
                };
                let at = self.now();
                self.append(
                    &mut g,
                    run,
                    Rec::Review {
                        status,
                        accepted_at: Some(at),
                    },
                )?;
            }
            out
        };
        self.fire(run);
        Ok(out)
    }

    /// Accepts the run: the card closes and the 30-day clock starts.
    pub fn accept(&self, run: Uuid) -> Result<(), JournalError> {
        {
            let mut g = self.lock();
            let r = g.runs.get(&run).ok_or(JournalError::Unknown)?;
            if r.meta.review != ReviewStatus::Open {
                return Ok(());
            }
            let at = self.now();
            self.append(
                &mut g,
                run,
                Rec::Review {
                    status: ReviewStatus::Accepted,
                    accepted_at: Some(at),
                },
            )?;
        }
        self.fire(run);
        Ok(())
    }

    /// Marks the run as finished (its card is complete).
    pub fn end_run(&self, run: Uuid) {
        {
            let mut g = self.lock();
            if g.runs.get(&run).is_none_or(|r| r.meta.ended.is_some()) {
                return;
            }
            let at = self.now();
            let _ = self.append(&mut g, run, Rec::Ended { at });
        }
        self.fire(run);
    }

    // ------------------------------------------------------------- sweep

    /// The daily sweep: lets go of originals 30 days after accept (or after a
    /// line was put back), closes reviews unanswered for 60 days as kept, and
    /// lists the ones due their one nudge at 14 days. Never touches a blob an
    /// open review needs.
    pub fn sweep(&self) -> SweepReport {
        let now = self.now();
        let mut report = SweepReport::default();
        let mut changed_runs: Vec<Uuid> = Vec::new();
        {
            let mut g = self.lock();
            let ids: Vec<Uuid> = g.runs.keys().copied().collect();
            for run in ids {
                let (review, accepted_at, started, nudged, job, n) = {
                    let r = &g.runs[&run];
                    (
                        r.meta.review,
                        r.meta.accepted_at,
                        r.meta.started,
                        r.meta.nudged,
                        r.meta.job,
                        r.entries.len(),
                    )
                };
                if review == ReviewStatus::Open {
                    let age = now - started;
                    if age >= UNREVIEWED_DAYS * DAY {
                        let _ = self.append(
                            &mut g,
                            run,
                            Rec::Review {
                                status: ReviewStatus::ClosedKept,
                                accepted_at: Some(now),
                            },
                        );
                        report.closed_kept.push(run);
                        changed_runs.push(run);
                    } else if age >= NUDGE_DAYS * DAY && !nudged && n > 0 {
                        let _ = self.append(&mut g, run, Rec::Nudged);
                        report.nudges.push((run, job, n));
                    }
                    continue;
                }
                if let Some(at) = accepted_at
                    && now - at >= KEEP_DAYS * DAY
                {
                    report.freed_bytes += self.purge_run(&mut g, run);
                    report.purged.push(run);
                    continue;
                }
                // A line put back 30 days ago no longer needs what the undo set aside.
                let mut releases: Vec<(Uuid, PathBuf)> = Vec::new();
                for e in &g.runs[&run].entries {
                    if e.line == LineState::Undone
                        && let (Some(at), Some(p)) = (e.undone_at, &e.retained)
                        && now - at >= KEEP_DAYS * DAY
                    {
                        releases.push((e.id, p.clone()));
                    }
                }
                for (id, p) in releases {
                    report.freed_bytes += tree_size(&p);
                    let _ = fs::remove_dir_all(&p).or_else(|_| fs::remove_file(&p));
                    let rec = Rec::Line {
                        id,
                        line: LineState::Undone,
                        reason: "Put back.".into(),
                        undone_at: None,
                        retained: None,
                    };
                    // Forget the path so it is not released twice.
                    if let Some(r) = g.runs.get_mut(&run)
                        && let Some(e) = r.entries.iter_mut().find(|e| e.id == id)
                    {
                        e.retained = None;
                    }
                    let _ = append_line(&self.run_path(run), &rec);
                }
            }
            // Blobs no run needs any more.
            let needed: HashSet<String> = g
                .runs
                .values()
                .flat_map(|r| {
                    r.entries.iter().filter_map(|e| match &e.op {
                        Op::Edited { before, .. } => Some(before.clone()),
                        _ => None,
                    })
                })
                .collect();
            if let Ok(rd) = fs::read_dir(self.dir.join("blobs")) {
                for b in rd.flatten() {
                    let name = b.file_name().to_string_lossy().into_owned();
                    if !needed.contains(&name) {
                        report.freed_bytes += b.metadata().map(|m| m.len()).unwrap_or(0);
                        let _ = fs::remove_file(b.path());
                    }
                }
            }
        }
        self.write_index();
        for run in changed_runs {
            self.fire(run);
        }
        report
    }

    fn purge_run(&self, inner: &mut Inner, run: Uuid) -> u64 {
        let mut freed = tree_size(&self.trash_dir(run));
        let _ = fs::remove_dir_all(self.trash_dir(run));
        let _ = fs::remove_file(self.run_path(run));
        if let Some(r) = inner.runs.remove(&run) {
            freed += r
                .entries
                .iter()
                .filter(|e| matches!(e.op, Op::Edited { .. }))
                .map(|e| e.size)
                .sum::<u64>();
        }
        freed
    }

    /// Everything the person can clear: removes every answered run's originals
    /// now (Settings, "Clear undo history"). Open reviews are kept.
    pub fn clear_answered(&self) -> u64 {
        let mut freed = 0;
        let mut g = self.lock();
        let ids: Vec<Uuid> = g
            .runs
            .values()
            .filter(|r| r.meta.review != ReviewStatus::Open)
            .map(|r| r.meta.run)
            .collect();
        for run in ids {
            freed += self.purge_run(&mut g, run);
        }
        drop(g);
        self.write_index();
        freed
    }

    /// Bytes the journal holds now.
    pub fn used_bytes(&self) -> u64 {
        Self::total_bytes(&self.lock())
    }

    // -------------------------------------------------------------- views

    pub fn run_ids(&self) -> Vec<Uuid> {
        self.lock().runs.keys().copied().collect()
    }

    pub fn meta(&self, run: Uuid) -> Option<RunMeta> {
        self.lock().runs.get(&run).map(|r| r.meta.clone())
    }

    pub fn entries(&self, run: Uuid) -> Vec<Entry> {
        self.lock()
            .runs
            .get(&run)
            .map(|r| r.entries.clone())
            .unwrap_or_default()
    }

    /// How many finished changes a run has.
    pub fn change_count(&self, run: Uuid) -> usize {
        self.lock()
            .runs
            .get(&run)
            .map(|r| {
                r.entries
                    .iter()
                    .filter(|e| e.state == EntryState::Done)
                    .count()
            })
            .unwrap_or(0)
    }

    fn rel_dir(&self, p: &Path) -> String {
        let dir = p.parent().unwrap_or(p);
        match self.home.as_ref().and_then(|h| dir.strip_prefix(h).ok()) {
            Some(rel) if rel.as_os_str().is_empty() => "Home".into(),
            Some(rel) => rel.to_string_lossy().into_owned(),
            None => dir.to_string_lossy().into_owned(),
        }
    }

    /// The review of a run, for the card and the diff panels.
    pub fn review(&self, run: Uuid) -> Option<ReviewView> {
        let g = self.lock();
        let r = g.runs.get(&run)?;
        let lines = r
            .entries
            .iter()
            .filter(|e| e.state == EntryState::Done)
            .map(|e| self.line_of(e))
            .collect();
        Some(ReviewView {
            run,
            job: r.meta.job,
            label: r.meta.label.clone(),
            state: r.meta.review,
            lines,
            damaged: r.meta.damaged,
            keep_until_unix: r
                .meta
                .accepted_at
                .map(|a| (a + KEEP_DAYS * DAY).max(0) as u64),
            ask: None,
            notice: String::new(),
        })
    }

    fn line_of(&self, e: &Entry) -> ReviewLine {
        let (from_dir, to_dir, preview_src) = match &e.op {
            Op::Created { path, .. } => (None, Some(self.rel_dir(path)), Some(path.clone())),
            Op::Moved { from, to } => (
                Some(self.rel_dir(from)),
                Some(self.rel_dir(to)),
                Some(to.clone()),
            ),
            Op::Trashed { path, trash } => (Some(self.rel_dir(path)), None, Some(trash.clone())),
            Op::Edited { path, .. } => (None, Some(self.rel_dir(path)), Some(path.clone())),
        };
        let size = preview_src
            .as_ref()
            .and_then(|p| fs::symlink_metadata(p).ok())
            .filter(|m| m.is_file())
            .map(|m| m.len());
        let summary = match e.line {
            LineState::Kept if !e.reason.is_empty() => e.reason.clone(),
            LineState::Kept => match &e.op {
                Op::Created { is_dir: true, .. } => "New folder".to_string(),
                Op::Created { .. } => "New file".to_string(),
                Op::Moved { from, to } if from.parent() == to.parent() => {
                    format!(
                        "Renamed from {}",
                        from.file_name().unwrap_or_default().to_string_lossy()
                    )
                }
                Op::Moved { .. } => "Moved".to_string(),
                Op::Trashed { .. } => "Moved to the undo area".to_string(),
                Op::Edited { .. } => "Changed".to_string(),
            },
            LineState::Undone => "Put back".to_string(),
            LineState::Conflict | LineState::FailedToUndo => e.reason.clone(),
        };
        ReviewLine {
            id: e.id,
            what: e.op.what(),
            label: e.label.clone(),
            app: e.app.clone(),
            via: Via::Direct,
            state: e.line,
            summary_line: summary,
            from_dir,
            to_dir,
            size,
            preview: preview_src.and_then(|p| text_preview(&p)),
            change_id: None,
        }
    }

    /// `ask` for a line that has later changes depending on it.
    pub fn review_with_ask(&self, run: Uuid, line: Uuid, also: u32) -> Option<ReviewView> {
        let mut v = self.review(run)?;
        v.ask = Some(UndoAsk { line, also });
        Some(v)
    }
}

fn tree_size_opt(p: &Option<PathBuf>) -> u64 {
    p.as_deref().map(tree_size).unwrap_or(0)
}

/// The first lines of a small text file, or nothing.
fn text_preview(p: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(p).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 256 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; 600];
    let n = fs::File::open(p).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.contains(&0) {
        return None;
    }
    // A cut in the middle of a character is fine; cut back to a whole one.
    let text = match String::from_utf8(buf.clone()) {
        Ok(t) => t,
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            if valid + 4 < buf.len() {
                return None;
            }
            String::from_utf8(buf[..valid].to_vec()).ok()?
        }
    };
    let text: String = text.lines().take(8).collect::<Vec<_>>().join("\n");
    (!text.trim().is_empty()).then_some(text)
}
