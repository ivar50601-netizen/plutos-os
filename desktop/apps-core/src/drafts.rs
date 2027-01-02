//! Draft journal: unsaved text written to `<state>/<app>/<doc>.json` while the user types,
//! so a kill or power cut between typing and the commit loses nothing.
//! A draft names its owner by `(pid, pid_start)`; an owner that is gone makes it an orphan.

use serde::{Deserialize, Serialize};
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Largest draft text kept (bytes), unless [`DraftStore::up_to`] says otherwise.
/// Longer text is cut at a character boundary.
pub const MAX_DRAFT_BYTES: usize = 1_000_000;
/// Most draft files kept per app.
pub const MAX_DRAFTS_PER_APP: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub app: String,
    pub doc: String,
    pub saved_at: i64,
    pub text: String,
    pub pid: u32,
    pub pid_start: u64,
}

/// A name safe to use as one path component.
pub(crate) fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Atomic file write: temp file in the same folder, fsync, rename, fsync the folder.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_as(path, bytes, 0o666)
}

fn write_atomic_as(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    write_unsynced_as(path, bytes, mode)?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))
}

/// [`write_atomic`] for many files in one folder, which the caller syncs after the last.
pub(crate) fn write_unsynced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_unsynced_as(path, bytes, 0o666)
}

fn write_unsynced_as(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no parent folder"))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("f");
    let tmp = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let res = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

pub struct DraftStore {
    dir: PathBuf,
    app: String,
    pid: u32,
    pid_start: u64,
    max_text: usize,
}

impl DraftStore {
    pub fn new(state_dir: &Path, app: &str, pid: u32, pid_start: u64) -> DraftStore {
        DraftStore {
            dir: state_dir.join(app),
            app: app.to_string(),
            pid,
            pid_start,
            max_text: MAX_DRAFT_BYTES,
        }
    }

    /// The same store, keeping up to `max_text` bytes of each text.
    pub fn up_to(self, max_text: usize) -> DraftStore {
        DraftStore { max_text, ..self }
    }

    fn path(&self, doc: &str) -> io::Result<PathBuf> {
        if !valid_name(doc) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bad draft name",
            ));
        }
        Ok(self.dir.join(format!("{doc}.json")))
    }

    pub fn write(&self, doc: &str, text: &str, now: i64) -> io::Result<()> {
        if !valid_name(&self.app) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad app name"));
        }
        let path = self.path(doc)?;
        let private = Permissions::from_mode(0o700);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        fs::set_permissions(&self.dir, private)?;
        let d = Draft {
            app: self.app.clone(),
            doc: doc.to_string(),
            saved_at: now,
            text: cut(text, self.max_text).to_string(),
            pid: self.pid,
            pid_start: self.pid_start,
        };
        let bytes = serde_json::to_vec(&d).map_err(io::Error::other)?;
        let is_new = !path.exists();
        write_atomic_as(&path, &bytes, 0o600)?;
        if is_new {
            self.evict_over_cap(&path);
        }
        Ok(())
    }

    /// Keeps at most `MAX_DRAFTS_PER_APP` files: the oldest (by `saved_at`, then name) go first.
    fn evict_over_cap(&self, keep: &Path) {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(i64, PathBuf)> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .map(|p| {
                let at = fs::read(&p)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Draft>(&b).ok())
                    .map_or(i64::MIN, |d| d.saved_at);
                (at, p)
            })
            .collect();
        if files.len() <= MAX_DRAFTS_PER_APP {
            return;
        }
        files.sort();
        let extra = files.len() - MAX_DRAFTS_PER_APP;
        for (_, p) in files.into_iter().filter(|(_, p)| p != keep).take(extra) {
            let _ = fs::remove_file(p);
        }
    }

    /// The draft kept under `doc` by this process, if it is there and readable.
    pub fn read(&self, doc: &str) -> Option<Draft> {
        let bytes = fs::read(self.path(doc).ok()?).ok()?;
        let d: Draft = serde_json::from_slice(&bytes).ok()?;
        (d.pid == self.pid && d.pid_start == self.pid_start).then_some(d)
    }

    pub fn clear(&self, doc: &str) -> io::Result<()> {
        match fs::remove_file(self.path(doc)?) {
            Ok(()) => sync_dir(&self.dir),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

/// Drafts under `<state_dir>/<app>/` whose owner `(pid, pid_start)` is not alive.
/// Unreadable or malformed files are skipped. Sorted by app, then doc.
pub fn scan_orphans(state_dir: &Path, alive: &dyn Fn(u32, u64) -> bool) -> Vec<Draft> {
    let mut out = Vec::new();
    let Ok(apps) = fs::read_dir(state_dir) else {
        return out;
    };
    for app in apps.flatten() {
        let Ok(files) = fs::read_dir(app.path()) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(bytes) = fs::read(&p) else { continue };
            let Ok(d) = serde_json::from_slice::<Draft>(&bytes) else {
                continue;
            };
            if !alive(d.pid, d.pid_start) {
                out.push(d);
            }
        }
    }
    out.sort_by(|a, b| (&a.app, &a.doc).cmp(&(&b.app, &b.doc)));
    out
}

/// Start time of `pid` (field 22 of `/proc/<pid>/stat`, clock ticks since boot).
#[cfg(target_os = "linux")]
pub fn pid_start_of(pid: u32) -> Option<u64> {
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (field 2) may hold spaces and parentheses: split after the last ')'.
    let rest = &s[s.rfind(')')? + 1..];
    // `rest` starts at field 3, so field 22 is index 19.
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Developer-laptop stand-in (there is no `/proc`): the process exists, start time unknown.
#[cfg(not(target_os = "linux"))]
pub fn pid_start_of(pid: u32) -> Option<u64> {
    let out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "pid="])
        .output()
        .ok()?;
    (out.status.success() && !out.stdout.iter().all(|b| b.is_ascii_whitespace())).then_some(0)
}

/// Start time of this process, as stored in drafts it writes.
pub fn current_pid_start() -> u64 {
    pid_start_of(std::process::id()).unwrap_or(0)
}

/// True when `pid` runs now and started at `start`: a reused pid has a different start time.
pub fn pid_alive(pid: u32, start: u64) -> bool {
    pid_start_of(pid) == Some(start)
}
