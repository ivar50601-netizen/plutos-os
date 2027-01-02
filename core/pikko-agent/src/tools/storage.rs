//! Free up disk space. Nothing is ever deleted: items are moved into a
//! staging area where they can be put back.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::platform::Platform;
use crate::tool::{ActionPlan, Outcome, Tool, ToolError};
use crate::undo::{held_originals, move_path};

const INSTALLER_EXTENSIONS: &[&str] = &["deb", "appimage", "exe", "msi", "dmg", "pkg", "iso"];
/// How long moved-aside items are kept before they are removed for good.
pub const STAGING_KEEP_DAYS: u64 = 7;
const MIN_AGE: Duration = Duration::from_secs(30 * 86_400);

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    // Compare the value as it will be printed (one decimal), so 999.95 KB
    // becomes "1.0 MB" and not "1000.0 KB".
    while (value * 10.0).round() >= 10_000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        fs::read_dir(path)
            .map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// The only folders cleanup may touch on this system, with links resolved.
pub fn cleanup_roots(home: &Path) -> Vec<PathBuf> {
    cleanup_roots_for(Platform::current(), home)
}

pub fn cleanup_roots_for(platform: Platform, home: &Path) -> Vec<PathBuf> {
    let d = platform.cleanup_dirs(home);
    [d.downloads, d.cache, d.trash]
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect()
}

#[derive(Clone)]
pub struct StorageCleanup {
    home: PathBuf,
    staging: PathBuf,
    platform: Platform,
}

impl StorageCleanup {
    pub fn new(home: PathBuf, staging: PathBuf) -> Self {
        StorageCleanup {
            home,
            staging,
            platform: Platform::current(),
        }
    }

    pub fn with_platform(mut self, platform: Platform) -> Self {
        self.platform = platform;
        self
    }

    /// The only places this tool may touch, with symlinks resolved.
    fn roots(&self) -> Vec<PathBuf> {
        cleanup_roots_for(self.platform, &self.home)
    }

    fn staging_canonical(&self) -> Option<PathBuf> {
        self.staging.canonicalize().ok()
    }

    /// What cleanup would move, and how many items were left out because
    /// their names aren't valid text (the plan lists paths as text).
    fn candidates(&self) -> (Vec<PathBuf>, usize) {
        let dirs = self.platform.cleanup_dirs(&self.home);
        let downloads = dirs.downloads.canonicalize().ok();
        let cache = dirs.cache.canonicalize().ok();
        let trash = dirs.trash.canonicalize().ok();
        let staging = self.staging_canonical();
        let mut out = Vec::new();

        let entries = |root: &Option<PathBuf>| -> Vec<(PathBuf, fs::Metadata)> {
            let Some(root) = root else { return vec![] };
            fs::read_dir(root)
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| {
                            let path = root.join(e.file_name());
                            let meta = fs::symlink_metadata(&path).ok()?;
                            // Links are never followed or moved.
                            (!meta.file_type().is_symlink() && (meta.is_file() || meta.is_dir()))
                                .then_some((path, meta))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };

        for (path, meta) in entries(&downloads) {
            let is_installer = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| INSTALLER_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
                .unwrap_or(false);
            let old_enough = meta
                .modified()
                .ok()
                .and_then(|m| SystemTime::now().duration_since(m).ok())
                .map(|age| age >= MIN_AGE)
                .unwrap_or(false);
            if meta.is_file() && is_installer && old_enough {
                out.push(path);
            }
        }
        for (path, meta) in entries(&cache) {
            if meta.is_dir() {
                out.push(path);
            }
        }
        for (path, _) in entries(&trash) {
            out.push(path);
        }
        out.retain(|p| match &staging {
            Some(s) => !p.starts_with(s) && !s.starts_with(p),
            None => true,
        });
        let before = out.len();
        out.retain(|p| p.to_str().is_some());
        let skipped = before - out.len();
        out.sort();
        (out, skipped)
    }

    /// Checks a path from a plan. `Ok(None)` means it is already gone.
    fn check(&self, raw: &str) -> Result<Option<PathBuf>, ()> {
        let path = PathBuf::from(raw);
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(());
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return Ok(None);
        };
        if meta.file_type().is_symlink() {
            return Err(());
        }
        if !(meta.is_file() || meta.is_dir()) {
            return Ok(None); // pipes, sockets and devices are left alone
        }
        let canonical = path.canonicalize().map_err(|_| ())?;
        let inside = self
            .roots()
            .iter()
            .any(|r| canonical.starts_with(r) && canonical != *r);
        if inside { Ok(Some(canonical)) } else { Err(()) }
    }
}

impl StorageCleanup {
    fn plan_sync(&self) -> Result<ActionPlan, ToolError> {
        let (items, skipped) = self.candidates();
        if items.is_empty() {
            return Err(ToolError::Failed(if skipped == 0 {
                "There's nothing to clean up right now.".into()
            } else {
                "The only things left have names with characters I can't read, so I left them alone."
                    .into()
            }));
        }
        let total: u64 = items.iter().map(|p| tree_size(p)).sum();
        Ok(ActionPlan {
            action: "storage.delete".into(),
            summary: format!(
                "Moves {} to a recoverable area; the space is freed after {STAGING_KEEP_DAYS} days or when you empty it now.{}",
                human_size(total),
                match skipped {
                    0 => String::new(),
                    1 =>
                        " I left 1 item alone because its name has characters I can't read.".into(),
                    n => format!(
                        " I left {n} items alone because their names have characters I can't read."
                    ),
                }
            ),
            details: items.iter().map(|p| p.display().to_string()).collect(),
            needs_undo: true,
            approve_label: Some(format!("Free up {}", human_size(total))),
        })
    }

    fn apply_sync(&self, plan: &ActionPlan) -> Result<Outcome, ToolError> {
        // Check everything before moving anything.
        let mut paths = Vec::new();
        let mut gone = Vec::new();
        for raw in &plan.details {
            match self.check(raw) {
                Ok(Some(p)) => paths.push(p),
                // Already moved aside by the undo store, or gone on its own.
                Ok(None) => gone.push(PathBuf::from(raw)),
                Err(()) => {
                    return Ok(Outcome::Refused {
                        message:
                            "I won't touch files outside Downloads, the app cache and the Bin."
                                .into(),
                    });
                }
            }
        }
        let batch = self
            .staging
            .join("cleanup")
            .join(Uuid::new_v4().simple().to_string());
        for (n, p) in paths.iter().enumerate() {
            move_path(p, &batch.join(n.to_string()))
                .map_err(|e| ToolError::Failed(e.to_string()))?;
        }
        // Count what was really moved: by us just now, or by the undo store
        // just before. Items that were already gone don't count.
        let held = if gone.is_empty() {
            Default::default()
        } else {
            held_originals(&self.staging)
        };
        let cleared = paths.len() + gone.iter().filter(|g| held.contains(*g)).count();
        let (they, noun) = if cleared == 1 {
            ("It's", "1 item".to_string())
        } else {
            ("They're", format!("{cleared} items"))
        };
        Ok(Outcome::Done {
            message: format!("Cleared {noun}. {they} kept safe, and Undo puts them back."),
            result: None,
        })
    }
}

#[async_trait]
impl Tool for StorageCleanup {
    fn name(&self) -> &'static str {
        "storage.cleanup"
    }
    fn action(&self) -> &'static str {
        "storage.delete"
    }
    fn description(&self) -> &'static str {
        "Free up disk space by moving old installers, app caches and Bin contents to a safe folder."
    }
    fn schema(&self) -> Value {
        json!({"type":"object","properties":{}})
    }

    async fn plan(&self, _args: &Value) -> Result<ActionPlan, ToolError> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.plan_sync())
            .await
            .map_err(|_| ToolError::Failed("The scan was interrupted.".into()))?
    }

    async fn apply(&self, plan: &ActionPlan, _args: &Value) -> Result<Outcome, ToolError> {
        let me = self.clone();
        let plan = plan.clone();
        tokio::task::spawn_blocking(move || me.apply_sync(&plan))
            .await
            .map_err(|_| ToolError::Failed("The cleanup was interrupted.".into()))?
    }
}

fn old_enough(path: &Path, max_age: Duration) -> bool {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .map(|age| age > max_age)
        .unwrap_or(false)
}

/// Permanently removes staged batches older than `max_age`. This is the only
/// place anything is really deleted. Returns how many batches were removed.
/// A batch that can't be removed doesn't stop the others: every old batch is
/// tried, and the first failure is returned at the end.
pub fn purge_staging(staging: &Path, max_age: Duration) -> std::io::Result<usize> {
    let mut removed = 0;
    let mut first_error = None;
    let batches = |dir: &Path| -> Vec<PathBuf> {
        fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default()
    };
    let cleanup = staging.join("cleanup");
    let mut candidates = batches(&cleanup);
    candidates.extend(batches(staging).into_iter().filter(|p| *p != cleanup));
    for batch in candidates {
        if old_enough(&batch, max_age) {
            match fs::remove_dir_all(&batch) {
                Ok(()) => removed += 1,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(removed),
    }
}

/// Removes one batch the person asked to empty. Folders cleaned up from caches
/// can be read-only (Go's module cache is one); they are the person's own
/// files, so they are made writable first. Links are never followed.
fn remove_batch(batch: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(batch) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            make_writable(batch);
            fs::remove_dir_all(batch)
        }
        other => other,
    }
}

#[cfg(unix)]
fn make_writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode();
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700));
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            make_writable(&entry.path());
        }
    }
}

#[cfg(not(unix))]
fn make_writable(_dir: &Path) {}

/// Empties the recoverable area now. Unlike everything else, this can't be undone.
#[derive(Clone)]
pub struct StorageEmptyStaging {
    staging: PathBuf,
}

impl StorageEmptyStaging {
    pub fn new(staging: PathBuf) -> Self {
        StorageEmptyStaging { staging }
    }

    fn batches(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let cleanup = self.staging.join("cleanup");
        for dir in [&cleanup, &self.staging] {
            if let Ok(rd) = fs::read_dir(dir) {
                for e in rd.flatten() {
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    if is_dir && e.path() != cleanup {
                        out.push(e.path());
                    }
                }
            }
        }
        out
    }
}

#[async_trait]
impl Tool for StorageEmptyStaging {
    fn name(&self) -> &'static str {
        "storage.empty_staging"
    }
    fn action(&self) -> &'static str {
        "storage.purge"
    }
    fn irreversible(&self) -> bool {
        true
    }
    fn description(&self) -> &'static str {
        "Permanently delete everything in the recoverable area. This can't be undone."
    }
    fn schema(&self) -> Value {
        json!({"type":"object","properties":{}})
    }

    async fn plan(&self, _args: &Value) -> Result<ActionPlan, ToolError> {
        let me = self.clone();
        let listing: Vec<(PathBuf, u64)> = tokio::task::spawn_blocking(move || {
            me.batches()
                .into_iter()
                .map(|p| {
                    let n = tree_size(&p);
                    (p, n)
                })
                .collect()
        })
        .await
        .map_err(|_| ToolError::Failed("The scan was interrupted.".into()))?;
        if listing.is_empty() {
            return Err(ToolError::Failed(
                "There's nothing in the recoverable area.".into(),
            ));
        }
        let total: u64 = listing.iter().map(|(_, n)| n).sum();
        Ok(ActionPlan {
            action: "storage.purge".into(),
            summary: format!(
                "Permanently delete everything in the recoverable area ({}). This can't be undone.",
                human_size(total)
            ),
            // Exactly these batches, and only these, are deleted on approval.
            details: listing
                .iter()
                .map(|(p, n)| format!("{} ({})", p.display(), human_size(*n)))
                .collect(),
            needs_undo: false,
            approve_label: None,
        })
    }

    async fn apply(&self, plan: &ActionPlan, _args: &Value) -> Result<Outcome, ToolError> {
        if !self.staging.is_absolute() || self.staging.components().count() < 3 {
            return Ok(Outcome::Refused {
                message: "I won't empty that folder.".into(),
            });
        }
        let cleanup = self.staging.join("cleanup");
        let mut chosen = Vec::new();
        for line in &plan.details {
            let path = PathBuf::from(line.rsplit_once(" (").map(|(p, _)| p).unwrap_or(line));
            let parent = path.parent();
            let is_batch = (parent == Some(self.staging.as_path())
                || parent == Some(cleanup.as_path()))
                && path != cleanup
                && fs::symlink_metadata(&path)
                    .map(|m| m.is_dir())
                    .unwrap_or(false);
            if !is_batch && path.symlink_metadata().is_ok() {
                return Ok(Outcome::Refused {
                    message:
                        "That isn't something I put in the recoverable area, so I won't delete it."
                            .into(),
                });
            }
            chosen.push(path);
        }
        tokio::task::spawn_blocking(move || {
            let mut stuck = 0;
            for b in &chosen {
                if b.exists() && remove_batch(b).is_err() {
                    stuck += 1;
                }
            }
            if stuck > 0 {
                return Err(ToolError::Failed(format!(
                    "I couldn't remove everything. {} still in the recoverable area; the rest is gone.",
                    if stuck == 1 {
                        "1 folder is".to_string()
                    } else {
                        format!("{stuck} folders are")
                    }
                )));
            }
            Ok(Outcome::Done {
                message: "Emptied. That space is free now.".into(),
                result: None,
            })
        })
        .await
        .map_err(|_| ToolError::Failed("The cleanup was interrupted.".into()))?
    }
}
