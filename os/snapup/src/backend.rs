//! The btrfs backend: prepare an update inside a snapshot of the running root, and the verbs that
//! manage it (`list`, `status`, `confirm`, `discard`, `rollback`). Everything that changes the
//! machine goes through a `Runner` (fixed argv, no shell), so the tests record or emulate it.
//!
//! Order of a `prepare`, chosen so a kill at any point leaves the running root and the grub
//! environment as they were: marker `<id>.incomplete`, snapshot, staging copy of this root's
//! kernel folder, update in the snapshot, kernel folder renamed into place, history and menu file
//! written, marker removed, and only then `ready_root` set (last, as in Spike C).
//!
//! `prepare` never names the next start. The boot loader starts whatever `next_root` names, so
//! `next_root` is set only as the last step of an orderly shutdown (`drop_if_stale`), after the
//! package and `/etc` checks and the carrying of saved files have all succeeded. A power cut, a
//! crash or a shutdown step that is cut off leaves it unset: the system the person was using
//! starts, and the update waits for the next orderly shutdown (plutos-os#743).
use crate::chroot;
use crate::entries::{self, BASE_ROOT, RootEntry};
use crate::kept;
use crate::retention::{self, HistoryRow};
use crate::state::{Snap, SnapKind};
use crate::status::{ENABLED_MARKER, Outcome, Safety, UpdateStatus};
use pikko_os_core::Runner;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

pub const APT_DROPIN: &str = "etc/apt/apt.conf.d/52pikko-auto-updates";
pub const WORDS_OFF: &str = "Automatic updates are off. Turn them on with: sudo pikko updates on";
/// On a computer that wasn't installed as Plutos OS, such as a standard Ubuntu with the
/// pikko-os package (see [`installed_as_plutos`]).
pub const WORDS_NOT_HERE: &str =
    "Snapshot updates aren't available on this computer, because it wasn't installed as Plutos OS.";

#[derive(Debug)]
pub struct SnapError(pub String);

impl fmt::Display for SnapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SnapError {}
impl From<io::Error> for SnapError {
    fn from(e: io::Error) -> Self {
        SnapError(e.to_string())
    }
}
type Result<T> = std::result::Result<T, SnapError>;

/// Where everything lives. `root` is `/` on a real machine; the tests and the rig point it at a
/// mounted copy through `PIKKO_ROOT`.
#[derive(Clone, Debug)]
pub struct Ctx {
    pub root: PathBuf,
    pub var: PathBuf,
    pub cmdline: PathBuf,
    /// The live `/run`; the tests point it at a temporary folder through `PIKKO_RUN`.
    pub run: PathBuf,
    pub self_exe: PathBuf,
    pub now: u64,
}

impl Ctx {
    pub fn from_env() -> Ctx {
        let root = std::env::var_os("PIKKO_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/".into());
        let var = std::env::var_os("PIKKO_VAR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("var/lib/pikko"));
        let cmdline = std::env::var_os("PIKKO_CMDLINE")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/proc/cmdline".into());
        let run = std::env::var_os("PIKKO_RUN")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/run".into());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ctx {
            root,
            var,
            cmdline,
            run,
            self_exe: std::env::current_exe().unwrap_or_else(|_| "pikko-snapup".into()),
            now,
        }
    }
    pub fn roots_dir(&self) -> PathBuf {
        self.root.join(".pikko-roots")
    }
    pub fn snapshot(&self, id: &str) -> PathBuf {
        self.roots_dir().join(id)
    }
    pub fn marker(&self, id: &str) -> PathBuf {
        self.roots_dir().join(format!("{id}.incomplete"))
    }
    pub fn boot(&self) -> PathBuf {
        self.root.join("boot")
    }
    pub fn kernel_dir(&self, name: &str) -> PathBuf {
        self.boot().join("roots").join(name)
    }
    pub fn stage(&self, id: &str) -> PathBuf {
        self.boot().join("roots").join(format!(".stage-{id}"))
    }
    pub fn grubenv(&self) -> PathBuf {
        self.boot().join("grub/grubenv")
    }
    pub fn entries_file(&self) -> PathBuf {
        self.boot().join("grub/pikko-entries.cfg")
    }
    pub fn snapup_dir(&self) -> PathBuf {
        self.var.join("snapup")
    }
    pub fn status_file(&self) -> PathBuf {
        self.snapup_dir().join("status.json")
    }
    /// The history of saved versions. It lives on the shared `/boot`, not under `/var/lib` of a
    /// root: a snapshot is taken before the history is written, so a copy inside a root would
    /// miss the snapshot that root itself is (and every other root would hold its own version).
    pub fn snaps_file(&self) -> PathBuf {
        self.boot().join("pikko-snapup/snaps.json")
    }
    /// Where the history used to be (per root); read once when the shared file does not exist.
    fn legacy_snaps_file(&self) -> PathBuf {
        self.snapup_dir().join("snaps.json")
    }
    /// What the folders outside `/etc` held when update `id` was prepared (`kept::list`). It
    /// lives with the running root, which is the one that compares against it at shutdown.
    pub fn kept_file(&self, id: &str) -> PathBuf {
        self.snapup_dir().join(format!("kept-{id}.json"))
    }
    /// The words for after a rollback's restart, on the shared `/boot` so the root started
    /// next can read them (`bootreport::take_left_behind`).
    pub fn left_behind_file(&self) -> PathBuf {
        self.boot().join("pikko-snapup/left-behind.json")
    }
    /// Since when an update has waited for an orderly shutdown (`WaitingSince`), on the shared
    /// `/boot` so every root reads the same clock and a person's session can read it.
    pub fn waiting_file(&self) -> PathBuf {
        self.boot().join("pikko-snapup/waiting.json")
    }
    pub fn dpkg_status(&self, root: &Path) -> PathBuf {
        root.join("var/lib/dpkg/status")
    }
}

/// Runs a program, failing with its own words when it exits non-zero. Returns stdout.
pub fn run_ok(r: &dyn Runner, argv: &[&str]) -> Result<String> {
    let out = r
        .run(argv)
        .map_err(|e| SnapError(format!("{}: {e}", argv[0])))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = err.lines().rev().take(5).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(SnapError(format!(
        "{} failed: {}",
        argv.join(" "),
        tail.join(" | ")
    )))
}

/// A name that may become a path or a menu word: no slash, no leading dot, no spaces.
pub fn valid_id(id: &str) -> bool {
    entries::safe_word(id)
}

// ---- the grub environment -------------------------------------------------------------------

/// The grub environment key for a prepared update that waits for an orderly shutdown. The boot
/// loader never reads it; only `next_root` decides what starts.
pub const READY_ROOT: &str = "ready_root";

fn non_empty<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a String> {
    env.get(key).filter(|v| !v.is_empty())
}

fn env_list(ctx: &Ctx, r: &dyn Runner) -> Result<BTreeMap<String, String>> {
    let f = ctx.grubenv();
    if !f.exists() {
        return Err(SnapError(
            "The boot settings file is missing, so no update was prepared.".into(),
        ));
    }
    let out = run_ok(r, &["grub-editenv", &f.to_string_lossy(), "list"])?;
    Ok(out
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect())
}

fn env_set(ctx: &Ctx, r: &dyn Runner, pairs: &[(&str, &str)]) -> Result<()> {
    let f = ctx.grubenv().to_string_lossy().into_owned();
    let kv: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mut argv = vec!["grub-editenv", f.as_str(), "set"];
    argv.extend(kv.iter().map(String::as_str));
    run_ok(r, &argv).map(|_| ())
}

fn env_unset(ctx: &Ctx, r: &dyn Runner, keys: &[&str]) -> Result<()> {
    let f = ctx.grubenv().to_string_lossy().into_owned();
    let mut argv = vec!["grub-editenv", f.as_str(), "unset"];
    argv.extend(keys.iter().copied());
    run_ok(r, &argv).map(|_| ())
}

// ---- small stores ---------------------------------------------------------------------------

fn load_snaps(ctx: &Ctx) -> Vec<Snap> {
    std::fs::read(ctx.snaps_file())
        .or_else(|_| std::fs::read(ctx.legacy_snaps_file()))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_snaps(ctx: &Ctx, snaps: &[Snap]) -> Result<()> {
    write_atomic(
        &ctx.snaps_file(),
        &serde_json::to_vec_pretty(snaps).map_err(io::Error::other)?,
    )
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn sha256_file(p: &Path) -> Result<String> {
    let bytes = std::fs::read(p)?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Whether this computer was installed as Plutos OS: its roots' kernels are kept in
/// `/boot/roots`. Without it there is nothing a snapshot update could start.
pub fn installed_as_plutos(ctx: &Ctx) -> bool {
    ctx.boot().join("roots").is_dir()
}

/// The name of the root this system started from: `pikko.root=` on the kernel command line, or
/// the install's own root.
pub fn running_root(ctx: &Ctx) -> String {
    std::fs::read_to_string(&ctx.cmdline)
        .ok()
        .and_then(|c| {
            c.split_whitespace()
                .find_map(|w| w.strip_prefix("pikko.root=").map(str::to_string))
        })
        .filter(|n| valid_id(n))
        .unwrap_or_else(|| BASE_ROOT.to_string())
}

fn last_outcome(ctx: &Ctx) -> Outcome {
    UpdateStatus::load(&ctx.status_file())
        .map(|s| s.last_outcome)
        .unwrap_or(Outcome::None)
}

fn last_security(ctx: &Ctx) -> Option<u64> {
    UpdateStatus::load(&ctx.status_file()).and_then(|s| s.last_security_update_unix)
}

fn save_status(ctx: &Ctx, prepared: Option<Snap>, outcome: Outcome) -> Result<UpdateStatus> {
    let sha = sha256_file(&ctx.dpkg_status(&ctx.root)).unwrap_or_default();
    let st = UpdateStatus::new(
        Safety::detect(&ctx.root.join(ENABLED_MARKER.trim_start_matches('/'))),
        prepared,
        &sha,
        outcome,
        last_security(ctx),
        ctx.now,
    );
    st.save(&ctx.status_file())?;
    Ok(st)
}

fn package_versions(r: &dyn Runner, root: &Path) -> Result<BTreeSet<String>> {
    let admin = root.join("var/lib/dpkg").to_string_lossy().into_owned();
    let out = run_ok(
        r,
        &[
            "dpkg-query",
            "--admindir",
            &admin,
            "-W",
            "-f",
            "${Package} ${Version}\\n",
        ],
    )?;
    Ok(out.lines().map(str::to_string).collect())
}

fn delete_snapshot_files(ctx: &Ctx, r: &dyn Runner, id: &str) -> Result<()> {
    if !valid_id(id) || id == BASE_ROOT {
        return Err(SnapError(format!("{id:?} is not a snapshot name")));
    }
    let snap = ctx.snapshot(id);
    if snap.exists() {
        run_ok(
            r,
            &["btrfs", "subvolume", "delete", &snap.to_string_lossy()],
        )?;
    }
    for d in [ctx.stage(id), ctx.kernel_dir(id)] {
        if d.exists() {
            std::fs::remove_dir_all(d)?;
        }
    }
    let _ = std::fs::remove_file(ctx.kept_file(id));
    Ok(())
}

/// One prepare at a time. The lock is an `flock`, so a killed run releases it by dying.
struct Lock(#[allow(dead_code)] std::fs::File);
fn lock(ctx: &Ctx) -> Result<Lock> {
    std::fs::create_dir_all(ctx.snapup_dir())?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(ctx.snapup_dir().join("lock"))?;
    // A child process started a moment ago by another thread can hold this descriptor until its
    // exec, so a busy lock is retried for a second before it is believed.
    for i in 0..20 {
        if f.try_lock().is_ok() {
            return Ok(Lock(f));
        }
        if i < 19 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Err(SnapError(
        "Another update step is running. Try again in a few minutes.".into(),
    ))
}

// ---- menu file ------------------------------------------------------------------------------

fn write_entries(ctx: &Ctx, r: &dyn Runner, snaps: &[Snap]) -> Result<()> {
    let uuid = run_ok(
        r,
        &["findmnt", "-no", "UUID", "-T", &ctx.root.to_string_lossy()],
    )?;
    let uuid = uuid.trim();
    if uuid.is_empty() || !uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(SnapError("could not read the system disk's id".into()));
    }
    let mut names = vec![BASE_ROOT.to_string()];
    names.extend(retention::history(snaps).into_iter().rev().map(|h| h.id));
    let mut roots = Vec::new();
    for name in names {
        let dir = ctx.kernel_dir(&name);
        if let Ok(versions) = entries::kernel_versions(&dir)
            && !versions.is_empty()
        {
            roots.push(RootEntry { name, versions });
        }
    }
    write_atomic(
        &ctx.entries_file(),
        entries::render(&roots, uuid).as_bytes(),
    )
}

// ---- staleness ------------------------------------------------------------------------------

/// Files under `/etc` that change on their own all day and say nothing about a person's changes.
const ETC_NOISE: [&str; 6] = [
    "adjtime",
    "mtab",
    "resolv.conf",
    ".pwd.lock",
    "ld.so.cache",
    "alternatives", // only packages change it, and the dpkg status check covers packages
];

/// True when a regular file under `dir` (not following links) changed after `since`.
fn changed_since(dir: &Path, since: u64, top: bool) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for e in rd.flatten() {
        if top && ETC_NOISE.contains(&e.file_name().to_string_lossy().as_ref()) {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        if md.file_type().is_symlink() {
            continue;
        }
        if md.is_dir() {
            if changed_since(&e.path(), since, false) {
                return true;
            }
            continue;
        }
        let m = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        if m > since {
            return true;
        }
    }
    false
}

/// Every name under `etc` (not following links), with its kind and, for a link, where it
/// points, as one sha256. The top-level noise is left out. Renaming, deleting or adding a file
/// or folder, and adding, removing or re-pointing a link, all change it; writing into a file
/// does not (`changed_since` sees that).
pub fn etc_names_sha(etc: &Path) -> String {
    let mut names = Vec::new();
    list_names(etc, Path::new(""), true, &mut names);
    names.sort();
    Sha256::digest(names.join("\0").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn list_names(dir: &Path, rel: &Path, top: bool, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        out.push(format!("? {}", rel.display()));
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        if top && ETC_NOISE.contains(&name.to_string_lossy().as_ref()) {
            continue;
        }
        let rel = rel.join(&name);
        let Ok(ft) = e.file_type() else {
            out.push(format!("? {}", rel.display()));
            continue;
        };
        if ft.is_symlink() {
            let to = std::fs::read_link(e.path()).unwrap_or_default();
            out.push(format!("l {} -> {}", rel.display(), to.display()));
        } else if ft.is_dir() {
            out.push(format!("d {}", rel.display()));
            list_names(&e.path(), &rel, false, out);
        } else if ft.is_file() {
            out.push(format!("f {}", rel.display()));
        } else {
            out.push(format!("o {}", rel.display()));
        }
    }
}

/// A prepared root is stale when the running root changed after the snapshot was taken: the
/// installed packages differ (dpkg status), something under `/etc` was written (new Wi-Fi
/// passwords, accounts, settings), or something there was renamed, deleted or re-linked
/// (automatic updates turned off, a Wi-Fi network forgotten, the time zone changed, a service
/// turned off). Booting it would silently lose those changes. An update recorded without the
/// names of `/etc` cannot be compared, so it counts as stale too: dropped, never booted.
pub fn is_stale_now(ctx: &Ctx, snap: &Snap, current_sha: &str) -> bool {
    let etc = ctx.root.join("etc");
    retention::is_stale(snap, current_sha)
        || snap.etc_names_sha.is_empty()
        || etc_names_sha(&etc) != snap.etc_names_sha
        || changed_since(&etc, snap.created_unix, true)
}

/// What `drop_if_stale` found.
#[derive(Debug, PartialEq, Eq)]
pub enum Waiting {
    /// No prepared update is waiting (or it is one the person chose with `rollback`).
    Nothing,
    /// A prepared update is waiting and the root has not changed since (at shutdown: it is now
    /// the next start).
    Fresh,
    /// A prepared update was out of date; it is dropped (snapshot deleted, nothing to start).
    Dropped(String),
    /// What the person saved outside `/etc` since the update was prepared (`count` paths
    /// added, changed or deleted) was carried into it, and it is now the next start.
    Carried { id: String, count: usize },
}

/// What the grub environment says about the next start.
enum Next {
    /// Nothing waits.
    Nothing,
    /// `next_root` names a root that is being tried (`tries` set).
    Trying,
    /// `next_root` names a root the person chose (`rollback`): never touched here.
    Chosen(String),
    /// A prepared update waits for an orderly shutdown (`ready_root`).
    Ready(String),
}

/// Reads what waits. A prepared update that an older `prepare` (or an earlier shutdown check
/// that did not lead to a restart) named in `next_root` is taken back to `ready_root` first, so
/// it is checked again before it can start. A `ready_root` that names nothing prepared any more
/// is cleared.
fn read_next(ctx: &Ctx, r: &dyn Runner, snaps: &[Snap]) -> Result<Next> {
    let env = env_list(ctx, r)?;
    if let Some(next) = non_empty(&env, "next_root").cloned() {
        if non_empty(&env, "tries").is_some() {
            return Ok(Next::Trying);
        }
        if !is_prepared_update(ctx, snaps, &next) {
            return Ok(Next::Chosen(next));
        }
        // `ready_root` first: a kill between the two leaves the update named twice, which the
        // next run takes back the same way.
        env_set(ctx, r, &[(READY_ROOT, &next)])?;
        env_unset(ctx, r, &["next_root", "tries"])?;
        return Ok(Next::Ready(next));
    }
    let Some(ready) = non_empty(&env, READY_ROOT).cloned() else {
        return Ok(Next::Nothing);
    };
    if !is_prepared_update(ctx, snaps, &ready) {
        env_unset(ctx, r, &[READY_ROOT])?;
        return Ok(Next::Nothing);
    }
    Ok(Next::Ready(ready))
}

/// Since when the update named in `ready_root` has waited for an orderly shutdown. `prepare`
/// writes it; when it replaces an out-of-date waiting update the clock goes on, because the
/// person has still not restarted. It is only believed for the update it names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WaitingSince {
    id: String,
    since: u64,
}

fn load_waiting(ctx: &Ctx) -> Option<WaitingSince> {
    serde_json::from_slice(&std::fs::read(ctx.waiting_file()).ok()?).ok()
}

/// Since when an update has waited for an orderly shutdown to be installed, or `None` when
/// none waits: nothing prepared, already named for the next start, or used. Only reads, so a
/// person's session can call it (`pikko-snapup boot-note`).
pub fn waiting_since(ctx: &Ctx, r: &dyn Runner) -> Option<u64> {
    let env = env_list(ctx, r).ok()?;
    if non_empty(&env, "next_root").is_some() {
        return None; // it, or a version the person chose, starts next
    }
    let ready = non_empty(&env, READY_ROOT)?;
    let snaps = load_snaps(ctx);
    let snap = snaps
        .iter()
        .find(|s| &s.id == ready && s.kind == SnapKind::Update)?;
    if *ready == running_root(ctx) {
        return None; // it is the running root: used
    }
    Some(match load_waiting(ctx) {
        Some(w) if &w.id == ready => w.since,
        _ => snap.created_unix,
    })
}

/// The shutdown step (`ExecStop` of pikko-clean-shutdown.service). Drops a prepared update that
/// the running root has outgrown, or brings it up to date, and only then makes it the next
/// start. Only an update that has not started and is the kind `prepare` makes is touched; a
/// rollback target is never dropped. The caller re-prepares when it wants a new one.
///
/// Packages or `/etc` changed: dropped. Otherwise what the person saved in the folders `kept`
/// covers (`/var/lib`, `/var/mail`, `/var/spool`, `/var/www`, `/opt`, `/usr/local`, `/root`,
/// `/srv`) is carried into the update, so the next start has it. When the update changed one of
/// those same paths too, neither copy can be kept whole, so the update is dropped instead and
/// made again later; nothing is lost.
///
/// `next_root` is set as the very last step, in one write that also clears `ready_root`. If
/// anything fails or the step is cut off before then, the running root starts next and the
/// update waits for the next orderly shutdown (plutos-os#743).
pub fn drop_if_stale(ctx: &Ctx, r: &dyn Runner) -> Result<Waiting> {
    check_waiting(ctx, r, true)
}

/// The same checks as `drop_if_stale` without carrying files or naming the next start: for
/// "restart tonight", which drops an out-of-date update and prepares it again before it asks
/// for the restart. The restart's own shutdown step then does the rest.
pub fn drop_if_outdated(ctx: &Ctx, r: &dyn Runner) -> Result<Waiting> {
    check_waiting(ctx, r, false)
}

fn check_waiting(ctx: &Ctx, r: &dyn Runner, at_shutdown: bool) -> Result<Waiting> {
    let _lock = lock(ctx)?;
    let snaps = load_snaps(ctx);
    let next = match read_next(ctx, r, &snaps)? {
        Next::Nothing | Next::Chosen(_) => return Ok(Waiting::Nothing),
        Next::Trying => return Ok(Waiting::Fresh), // it is already being tried
        Next::Ready(id) => id,
    };
    // A shutdown step cut off while it carried files left a half-done copy: never start it.
    if ctx.marker(&next).exists() {
        return drop_prepared(ctx, r, snaps, next);
    }
    let sha = sha256_file(&ctx.dpkg_status(&ctx.root))?;
    let Some(snap) = snaps.iter().find(|s| s.id == next) else {
        return Ok(Waiting::Nothing);
    };
    if is_stale_now(ctx, snap, &sha) {
        return drop_prepared(ctx, r, snaps, next);
    }
    // Recorded before this check existed: it cannot be compared, so it is dropped.
    let Some(then) = kept::load(&ctx.kept_file(&next)) else {
        return drop_prepared(ctx, r, snaps, next);
    };
    let now = kept::list(&ctx.root);
    let mine = kept::diff(&then, &now);
    let copy = ctx.snapshot(&next);
    if !mine.is_empty() {
        let theirs = kept::diff(&then, &kept::list(&copy));
        if kept::has_unreadable_names(&now) || !kept::conflicts(&mine, &theirs).is_empty() {
            return drop_prepared(ctx, r, snaps, next);
        }
    }
    if !at_shutdown {
        return Ok(Waiting::Fresh);
    }
    let mut count = 0;
    if !mine.is_empty() {
        // While the copy is being brought up to date it is marked unfinished: a cut here leaves
        // it unstarted, and the next check or prepare drops it.
        std::fs::write(ctx.marker(&next), format!("{}\n", ctx.now))?;
        count = match kept::carry(r, &ctx.root, &copy, &now, &mine) {
            Ok(n) => n,
            Err(_) => {
                let _ = std::fs::remove_file(ctx.marker(&next));
                return drop_prepared(ctx, r, snaps, next);
            }
        };
        run_ok(r, &["sync"])?;
        // From now on the copy holds what the running root holds at these paths: compare from here.
        kept::save(&ctx.kept_file(&next), &now)?;
        std::fs::remove_file(ctx.marker(&next))?;
        std::fs::File::open(ctx.roots_dir()).and_then(|d| d.sync_all())?;
    }
    // The last step: one write names the next start and clears the waiting record.
    env_set(ctx, r, &[("next_root", &next), (READY_ROOT, "")])?;
    Ok(if count == 0 {
        Waiting::Fresh
    } else {
        Waiting::Carried { id: next, count }
    })
}

/// Forgets a prepared update that never started: `ready_root` unset, its files deleted.
fn drop_prepared(ctx: &Ctx, r: &dyn Runner, mut snaps: Vec<Snap>, next: String) -> Result<Waiting> {
    env_unset(ctx, r, &[READY_ROOT])?;
    let _ = std::fs::remove_file(ctx.marker(&next));
    delete_snapshot_files(ctx, r, &next)?;
    snaps.retain(|s| s.id != next);
    save_snaps(ctx, &snaps)?;
    write_entries(ctx, r, &snaps)?;
    save_status(ctx, None, last_outcome(ctx))?;
    Ok(Waiting::Dropped(next))
}

// ---- room ----------------------------------------------------------------------------------

/// Room an update needs on the btrfs pool (downloads, unpacked files, the copy-on-write snapshot).
const POOL_NEEDED: u64 = 2 << 30;
/// Room on /boot beyond the staging copy of the running root's kernel folder (new kernel and initramfs).
const BOOT_SPARE: u64 = 150 << 20;
/// Kernel versions kept in a root's folder on /boot (/boot is 1 GiB and shared by every root).
const KERNELS_KEPT: usize = 2;

/// Free bytes where `path` is, from `df`; `None` when it cannot be read (the gate then lets go).
fn free_bytes(path: &Path) -> Option<u64> {
    let out = std::process::Command::new("df")
        .args(["-Pk"])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let kb: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    Some(kb * 1024)
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |rd| {
        rd.flatten()
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum()
    })
}

/// Frees /boot before a prepare: folders under `roots/` that no saved version, running, last-good
/// or pending root owns, then kernel versions beyond the newest `KERNELS_KEPT` in each folder
/// (the versions the folder's `vmlinuz` and `initrd.img` links name are always kept).
fn prune_boot(ctx: &Ctx, env: &BTreeMap<String, String>, snaps: &[Snap], running: &str) {
    let mut owned: BTreeSet<String> = snaps.iter().map(|s| s.id.clone()).collect();
    owned.insert(BASE_ROOT.to_string());
    owned.insert(running.to_string());
    for k in ["good_root", "prev_good_root", "next_root", READY_ROOT] {
        if let Some(v) = env.get(k) {
            owned.insert(v.clone());
        }
    }
    let Ok(rd) = std::fs::read_dir(ctx.boot().join("roots")) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !e.path().is_dir() {
            continue; // staging folders are cleanup_incomplete's
        }
        if !owned.contains(&name) {
            let _ = std::fs::remove_dir_all(e.path());
            continue;
        }
        let dir = e.path();
        let linked: BTreeSet<String> = ["vmlinuz", "initrd.img"]
            .iter()
            .filter_map(|l| std::fs::read_link(dir.join(l)).ok())
            .map(|t| t.to_string_lossy().into_owned())
            .collect();
        if let Ok(versions) = entries::kernel_versions(&dir) {
            for v in versions.iter().skip(KERNELS_KEPT) {
                if linked.contains(&format!("vmlinuz-{v}"))
                    || linked.contains(&format!("initrd.img-{v}"))
                {
                    continue;
                }
                for f in ["vmlinuz", "initrd.img", "config", "System.map"] {
                    let _ = std::fs::remove_file(dir.join(format!("{f}-{v}")));
                }
            }
        }
    }
}

/// Refuses, in plain words, when /boot or the btrfs pool is too full for an update. Old kernel
/// folders are pruned first.
fn check_room(
    ctx: &Ctx,
    env: &BTreeMap<String, String>,
    snaps: &[Snap],
    running: &str,
) -> Result<()> {
    prune_boot(ctx, env, snaps, running);
    let need_boot = dir_size(&ctx.kernel_dir(running)) + BOOT_SPARE;
    if let Some(free) = free_bytes(&ctx.boot())
        && free < need_boot
    {
        return Err(SnapError(format!(
            "There is not enough room in the start-up area to prepare an update ({} MB free, {} MB needed).",
            free >> 20,
            need_boot >> 20
        )));
    }
    if let Some(free) = free_bytes(&ctx.root)
        && free < POOL_NEEDED
    {
        return Err(SnapError(format!(
            "There is not enough free space on the disk to prepare an update ({} MB free, {} MB needed).",
            free >> 20,
            POOL_NEEDED >> 20
        )));
    }
    Ok(())
}

// ---- cleanup --------------------------------------------------------------------------------

/// Removes everything a run that never finished left behind. Returns how many were found.
pub fn cleanup_incomplete(ctx: &Ctx, r: &dyn Runner) -> Result<usize> {
    let mut ids = Vec::new();
    if let Ok(rd) = std::fs::read_dir(ctx.roots_dir()) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = n.strip_suffix(".incomplete")
                && valid_id(id)
            {
                ids.push(id.to_string());
            }
        }
    }
    let mut snaps = load_snaps(ctx);
    for id in &ids {
        delete_snapshot_files(ctx, r, id)?;
        snaps.retain(|s| &s.id != id);
        let _ = std::fs::remove_file(ctx.marker(id));
    }
    if let Ok(rd) = std::fs::read_dir(ctx.boot().join("roots")) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(".stage-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    if !ids.is_empty() {
        save_snaps(ctx, &snaps)?;
    }
    Ok(ids.len())
}

// ---- prepare --------------------------------------------------------------------------------

#[derive(Debug)]
pub enum Prepared {
    /// A new root is ready for the next start.
    Ready(Snap),
    /// The update changed nothing; nothing was kept.
    NothingToDo,
    /// An earlier prepared root is still good.
    AlreadyPrepared(String),
}

pub fn prepare(ctx: &Ctx, r: &dyn Runner) -> Result<Prepared> {
    if !ctx.root.join(APT_DROPIN).exists() {
        return Err(SnapError(WORDS_OFF.into()));
    }
    if !installed_as_plutos(ctx) {
        return Err(SnapError(WORDS_NOT_HERE.into()));
    }
    let _lock = lock(ctx)?;
    env_list(ctx, r)?; // refuses before any change when the boot settings are missing

    let cleaned = cleanup_incomplete(ctx, r)?;
    if cleaned > 0 {
        save_status(ctx, None, Outcome::DidNotFinish)?;
    }

    let current_sha = sha256_file(&ctx.dpkg_status(&ctx.root))?;
    let mut snaps = load_snaps(ctx);
    let mut waited_since = None;
    match read_next(ctx, r, &snaps)? {
        Next::Nothing => {}
        Next::Trying => {
            return Err(SnapError(
                "An update is waiting for the next restart.".into(),
            ));
        }
        // A root the user chose with `rollback` is theirs to keep: leave it alone.
        Next::Chosen(next) => return Ok(Prepared::AlreadyPrepared(next)),
        Next::Ready(next) => {
            let fresh = snaps
                .iter()
                .find(|s| s.id == next)
                .is_some_and(|s| !is_stale_now(ctx, s, &current_sha));
            if fresh {
                return Ok(Prepared::AlreadyPrepared(next));
            }
            // stale: it would drop packages installed since; replace it. The person has still
            // not restarted, so the new one has waited as long as this one.
            waited_since = Some(
                load_waiting(ctx)
                    .filter(|w| w.id == next)
                    .map(|w| w.since)
                    .or_else(|| snaps.iter().find(|s| s.id == next).map(|s| s.created_unix))
                    .unwrap_or(ctx.now),
            );
            env_unset(ctx, r, &[READY_ROOT])?;
            delete_snapshot_files(ctx, r, &next)?;
            snaps.retain(|s| s.id != next);
            save_snaps(ctx, &snaps)?;
        }
    }
    let env = env_list(ctx, r)?;

    let running = running_root(ctx);
    if !ctx.kernel_dir(&running).is_dir() {
        return Err(SnapError(
            "This system has no kernel folder for the running root.".into(),
        ));
    }
    check_room(ctx, &env, &snaps, &running)?;
    let id = format!("u{}", ctx.now);
    if ctx.snapshot(&id).exists() {
        return Err(SnapError(format!("{id} already exists")));
    }

    std::fs::create_dir_all(ctx.roots_dir())?;
    std::fs::write(ctx.marker(&id), format!("{}\n", ctx.now))?;
    match build(ctx, r, &id, &running, &current_sha) {
        Ok(Some(snap)) => {
            snaps.push(snap.clone());
            // The history file and the menu come before the marker goes and `ready_root` is
            // set. It is not the next start yet: only an orderly shutdown makes it that
            // (`drop_if_stale`), so a power cut before then starts the running root.
            let keep = retain_after(ctx, r, &mut snaps, &running, &id)?;
            save_snaps(ctx, &snaps)?;
            write_entries(ctx, r, &keep)?;
            std::fs::remove_file(ctx.marker(&id))?;
            env_set(ctx, r, &[(READY_ROOT, &id)])?;
            // Only for the notice after 3 days of waiting: a failure here changes nothing else.
            let clock = WaitingSince {
                id: id.clone(),
                since: waited_since.unwrap_or(ctx.now),
            };
            if let Ok(b) = serde_json::to_vec(&clock) {
                let _ = write_atomic(&ctx.waiting_file(), &b);
            }
            save_status(ctx, Some(snap.clone()), last_outcome(ctx))?;
            Ok(Prepared::Ready(snap))
        }
        Ok(None) => {
            discard_attempt(ctx, r, &id);
            Ok(Prepared::NothingToDo)
        }
        Err(e) => {
            discard_attempt(ctx, r, &id);
            let _ = save_status(ctx, None, Outcome::DidNotFinish);
            Err(e)
        }
    }
}

/// True only for a root that an earlier `prepare` produced and that has not started yet: an
/// update snapshot, the newest one, and newer than the running root. Anything else named by
/// `next_root` (the base `@`, an older saved version) is a rollback target and is never deleted.
fn is_prepared_update(ctx: &Ctx, snaps: &[Snap], id: &str) -> bool {
    let Some(snap) = snaps.iter().find(|s| s.id == id) else {
        return false;
    };
    if snap.kind != SnapKind::Update {
        return false;
    }
    if snaps.iter().any(|s| s.created_unix > snap.created_unix) {
        return false;
    }
    let running = running_root(ctx);
    snaps
        .iter()
        .find(|s| s.id == running)
        .is_none_or(|r| r.created_unix < snap.created_unix)
}

fn discard_attempt(ctx: &Ctx, r: &dyn Runner, id: &str) {
    let _ = delete_snapshot_files(ctx, r, id);
    let _ = std::fs::remove_file(ctx.marker(id));
}

/// Snapshot, stage, update, and name the new root. `None` when the update changed nothing.
fn build(
    ctx: &Ctx,
    r: &dyn Runner,
    id: &str,
    running: &str,
    before_sha: &str,
) -> Result<Option<Snap>> {
    let snap = ctx.snapshot(id);
    // Just before the snapshot: a change made between the two then counts as one made after,
    // which drops the update (never the other way round, which would lose the change).
    let etc_names = etc_names_sha(&ctx.root.join("etc"));
    // The same for what the person may save elsewhere (`kept`): compared at shutdown.
    let kept_then = kept::list(&ctx.root);
    run_ok(
        r,
        &[
            "btrfs",
            "subvolume",
            "snapshot",
            &ctx.root.to_string_lossy(),
            &snap.to_string_lossy(),
        ],
    )?;
    if !snap.join(APT_DROPIN).exists() {
        return Err(SnapError(WORDS_OFF.into()));
    }
    kept::save(&ctx.kept_file(id), &kept_then)?;
    let stage = ctx.stage(id);
    run_ok(
        r,
        &[
            "cp",
            "-a",
            &ctx.kernel_dir(running).to_string_lossy(),
            &stage.to_string_lossy(),
        ],
    )?;
    let before = package_versions(r, &snap)?;

    chroot::update(ctx, r, id)?;

    let after_sha = sha256_file(&ctx.dpkg_status(&snap))?;
    if after_sha == before_sha {
        return Ok(None);
    }
    let after = package_versions(r, &snap)?;
    let changed = after.difference(&before).count();

    let versions = entries::kernel_versions(&stage)?;
    let newest = versions
        .first()
        .ok_or_else(|| SnapError("The update left no kernel with its start-up files.".into()))?
        .clone();
    for (link, target) in [
        ("vmlinuz", format!("vmlinuz-{newest}")),
        ("initrd.img", format!("initrd.img-{newest}")),
    ] {
        let l = stage.join(link);
        if std::fs::symlink_metadata(&l).is_err() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, l)?;
        }
    }
    run_ok(r, &["sync"])?;
    let dest = ctx.kernel_dir(id);
    std::fs::rename(&stage, &dest)?;
    std::fs::File::open(ctx.boot().join("roots")).and_then(|d| d.sync_all())?;

    Ok(Some(Snap {
        id: id.to_string(),
        kind: SnapKind::Update,
        created_unix: ctx.now,
        kernel: newest,
        dpkg_status_sha: before_sha.to_string(),
        etc_names_sha: etc_names,
        summary: match changed {
            0 => "Updated".to_string(),
            1 => "1 package updated".to_string(),
            n => format!("{n} packages updated"),
        },
    }))
}

/// Applies the retention rule: the snapshots it drops are deleted, with their kernel folders.
/// The running root, the last good root and the new one are never dropped.
fn retain_after(
    ctx: &Ctx,
    r: &dyn Runner,
    snaps: &mut Vec<Snap>,
    running: &str,
    new_id: &str,
) -> Result<Vec<Snap>> {
    let env = env_list(ctx, r)?;
    let mut pinned: BTreeSet<String> = [running.to_string(), new_id.to_string()].into();
    for k in ["good_root", "prev_good_root", "next_root", READY_ROOT] {
        if let Some(v) = env.get(k) {
            pinned.insert(v.clone());
        }
    }
    let plan = retention::retain_with(snaps, ctx.now, &BTreeSet::new(), &pinned);
    for id in &plan.delete {
        delete_snapshot_files(ctx, r, id)?;
    }
    snaps.retain(|s| !plan.delete.contains(&s.id));
    Ok(snaps.clone())
}

// ---- the other verbs ------------------------------------------------------------------------

pub fn list(ctx: &Ctx) -> Vec<HistoryRow> {
    retention::history(&load_snaps(ctx))
}

/// What the machine knows now, computed fresh (staleness, a fall-back GRUB recorded).
pub fn status(ctx: &Ctx, r: &dyn Runner) -> Result<UpdateStatus> {
    let snaps = load_snaps(ctx);
    let env = env_list(ctx, r).unwrap_or_default();
    // What starts next, or else the update that waits for an orderly shutdown.
    let prepared = non_empty(&env, "next_root")
        .or_else(|| non_empty(&env, READY_ROOT))
        .and_then(|n| snaps.iter().find(|s| &s.id == n))
        .cloned();
    let outcome = match env.get("fell_back").filter(|v| !v.is_empty()) {
        Some(id) => Outcome::FellBack { id: id.clone() },
        None => last_outcome(ctx),
    };
    let sha = sha256_file(&ctx.dpkg_status(&ctx.root)).unwrap_or_default();
    Ok(UpdateStatus::new(
        Safety::detect(&ctx.root.join(ENABLED_MARKER.trim_start_matches('/'))),
        prepared,
        &sha,
        outcome,
        last_security(ctx),
        ctx.now,
    ))
}

/// The running root confirms its own start: it becomes the last good root.
pub fn confirm(ctx: &Ctx, r: &dyn Runner) -> Result<()> {
    let _lock = lock(ctx)?;
    let running = running_root(ctx);
    let env = env_list(ctx, r)?;
    let was_pending = env.get("next_root").is_some_and(|n| n == &running);
    let old_good = env
        .get("good_root")
        .cloned()
        .unwrap_or_else(|| BASE_ROOT.to_string());
    if old_good != running {
        env_set(
            ctx,
            r,
            &[("good_root", &running), ("prev_good_root", &old_good)],
        )?;
    }
    // A waiting update (`ready_root`) stays: this start may be the old root after a power cut,
    // and the update still waits for an orderly shutdown. Once it is the running root it is done.
    let mut done = vec!["next_root", "tries", "fell_back"];
    if non_empty(&env, READY_ROOT).is_some_and(|n| n == &running) {
        done.push(READY_ROOT);
    }
    env_unset(ctx, r, &done)?;
    let outcome = if let Some(failed) = env.get("fell_back").filter(|v| !v.is_empty()) {
        // GRUB gave up on `failed` and started this root: keep the words for the person
        // (cleared by the next confirm).
        Outcome::FellBack { id: failed.clone() }
    } else if was_pending {
        Outcome::Applied {
            id: running.clone(),
        }
    } else {
        last_outcome(ctx)
    };
    let fell_back_now = env.get("fell_back").is_some_and(|v| !v.is_empty());
    let outcome = match outcome {
        Outcome::FellBack { .. } if !fell_back_now => Outcome::None,
        o => o,
    };
    // The waiting update stays in the status file too, which `pikko updates status` reads
    // (plutos-os#751).
    let waiting = non_empty(&env, READY_ROOT)
        .filter(|n| **n != running)
        .and_then(|n| load_snaps(ctx).into_iter().find(|s| &s.id == n));
    save_status(ctx, waiting, outcome)?;
    Ok(())
}

/// True when this start is a pending root that has not confirmed itself yet.
pub fn pending_unconfirmed(ctx: &Ctx, r: &dyn Runner) -> Result<bool> {
    let env = env_list(ctx, r)?;
    let running = running_root(ctx);
    Ok(env.get("next_root").is_some_and(|n| n == &running)
        && env.get("tries").is_some_and(|t| !t.is_empty()))
}

/// Emergency and rescue mode never reach the confirm or the boot guard timer. When this start is
/// a pending root that has not confirmed, mark the try failed (both tries used) so the boot loader
/// falls back to the last good root on the next start. Returns true when it did. No lock: the
/// rest of the system is not running.
pub fn fail_pending_try(ctx: &Ctx, r: &dyn Runner) -> Result<bool> {
    if !pending_unconfirmed(ctx, r)? {
        return Ok(false);
    }
    env_set(ctx, r, &[("tries", "2")])?;
    Ok(true)
}

/// Drops the prepared root (it never started). The running root is never deleted. A rollback
/// target is only unset: its saved files stay.
pub fn discard(ctx: &Ctx, r: &dyn Runner) -> Result<Option<String>> {
    let _lock = lock(ctx)?;
    let env = env_list(ctx, r)?;
    let Some(next) = non_empty(&env, "next_root")
        .or_else(|| non_empty(&env, READY_ROOT))
        .cloned()
    else {
        return Ok(None);
    };
    if next == running_root(ctx) {
        return Err(SnapError(
            "That version is the one running now; it cannot be discarded.".into(),
        ));
    }
    let mut snaps = load_snaps(ctx);
    let delete = is_prepared_update(ctx, &snaps, &next);
    env_unset(ctx, r, &["next_root", "tries", READY_ROOT])?;
    let _ = std::fs::remove_file(ctx.left_behind_file()); // a rollback taken back
    if delete {
        delete_snapshot_files(ctx, r, &next)?;
        snaps.retain(|s| s.id != next);
    }
    save_snaps(ctx, &snaps)?;
    write_entries(ctx, r, &snaps)?;
    save_status(ctx, None, last_outcome(ctx))?;
    Ok(Some(next))
}

/// Goes back: `id` is tried on the next start (once, with the same fall-back as an update).
///
/// Returns what the person saved outside `/etc` and `/home` that `id` does not hold
/// (`kept::saved_since`), so they can be told it stays in the version they leave; `None` for
/// the install's own root, which is not reachable from a saved version to compare. The same
/// is written for the notification after the restart (`left_behind_file`).
pub fn rollback(ctx: &Ctx, r: &dyn Runner, id: &str) -> Result<Option<Vec<String>>> {
    if !valid_id(id) {
        return Err(SnapError(format!("{id:?} is not a version name")));
    }
    let _lock = lock(ctx)?;
    let snaps = load_snaps(ctx);
    if id != BASE_ROOT && !snaps.iter().any(|s| s.id == id) {
        return Err(SnapError(format!("There is no saved version called {id}.")));
    }
    if entries::kernel_versions(&ctx.kernel_dir(id))
        .map(|v| v.is_empty())
        .unwrap_or(true)
    {
        return Err(SnapError(format!("{id} has no start-up files left.")));
    }
    if id == running_root(ctx) {
        return Err(SnapError("That version is the one running now.".into()));
    }
    let names = (id != BASE_ROOT).then(|| kept::saved_since(&ctx.root, &ctx.snapshot(id)));
    let note = crate::bootreport::LeftBehind {
        to: id.to_string(),
        names: names.clone(),
    };
    if names.as_ref().is_some_and(Vec::is_empty) {
        let _ = std::fs::remove_file(ctx.left_behind_file());
    } else {
        write_atomic(
            &ctx.left_behind_file(),
            &serde_json::to_vec(&note).map_err(io::Error::other)?,
        )?;
    }
    // The person's choice replaces a waiting update, as it did when that update was named in
    // `next_root`; the update's files stay in the history.
    env_unset(ctx, r, &["tries", READY_ROOT])?;
    env_set(ctx, r, &[("next_root", id)])?;
    let prepared = snaps.iter().find(|s| s.id == id).cloned();
    save_status(ctx, prepared, last_outcome(ctx))?;
    Ok(names)
}
