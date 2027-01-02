//! The changes to settings (volume, brightness, text size) that can still be
//! put back, kept on disk so Undo and History still work after agentd
//! restarts. File cleanups already survive a restart through their own
//! restore lists; a setting change only ever lived in memory.
//!
//! Only what Undo needs is saved: the setting's name, the value it had
//! before, and a short sentence. Each value is checked against what that
//! setting can hold; anything else is replaced by a placeholder and is not
//! brought back, so nothing odd (or secret) is ever written here.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::text::{clean_plain, write_atomic};
use crate::undo::{Snapshot, SnapshotKind};

/// The newest this many changes are kept. Each is about 150 bytes, so the
/// file stays near 30 KB, and nobody puts back more than a few recent steps.
pub const MAX_SAVED: usize = 200;
/// A bigger file than this is not ours (or is damaged): it is set aside.
const MAX_FILE_BYTES: u64 = 256 * 1024;
const VERSION: u32 = 1;
/// Stored instead of a value that isn't a plain setting value.
const PLACEHOLDER: &str = "[hidden]";

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    entries: Vec<Saved>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    id: String,
    summary: String,
    at_unix: u64,
    key: String,
    previous: String,
}

/// Where the list lives, and how it is read and written.
pub struct SettingsLog {
    path: PathBuf,
}

/// True when `previous` is a value this setting can really hold.
fn plausible(key: &str, previous: &str) -> bool {
    match key {
        "display.text_scale" => previous
            .parse::<f64>()
            .is_ok_and(|f| f.is_finite() && (0.5..=3.0).contains(&f)),
        "display.brightness" => previous.parse::<u32>().is_ok_and(|p| p <= 100),
        "audio.volume" => previous
            .strip_suffix(" muted")
            .unwrap_or(previous)
            .parse::<u32>()
            .is_ok_and(|p| p <= 150),
        _ => false,
    }
}

/// A restore point id is a short run of letters, digits and dashes.
fn plausible_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Turns a saved entry into what the history needs. `None` means the entry
/// itself is damaged (a bad id or time), which makes the whole file damaged;
/// an entry whose value is only not plain is left out by the caller.
fn restore(s: Saved) -> Option<(String, SystemTime, Snapshot)> {
    if !plausible_id(&s.id) {
        return None;
    }
    // No overflow on a time from a damaged file, and never later than now.
    let at = UNIX_EPOCH.checked_add(Duration::from_secs(s.at_unix))?;
    let at = at.min(SystemTime::now());
    let summary = clean_plain(&s.summary, 120);
    let snap = Snapshot {
        label: format!("Before: {summary}"),
        id: s.id,
        created: at,
        kind: SnapshotKind::Setting {
            key: s.key,
            previous: s.previous,
        },
    };
    Some((summary, at, snap))
}

impl SettingsLog {
    pub fn new(path: PathBuf) -> Self {
        SettingsLog { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Saves the newest [`MAX_SAVED`] of `entries` (oldest first): summary,
    /// time and the snapshot. Entries that aren't setting changes are left out.
    pub fn save(&self, entries: &[(String, SystemTime, Snapshot)]) -> std::io::Result<()> {
        let mut saved: Vec<Saved> = entries
            .iter()
            .filter_map(|(summary, at, snap)| {
                let SnapshotKind::Setting { key, previous } = &snap.kind else {
                    return None;
                };
                let known = plausible(key, previous);
                Some(Saved {
                    id: snap.id.clone(),
                    summary: clean_plain(summary, 120),
                    at_unix: at
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                    key: clean_plain(key, 40),
                    previous: if known {
                        previous.clone()
                    } else {
                        PLACEHOLDER.into()
                    },
                })
            })
            .collect();
        if saved.len() > MAX_SAVED {
            saved.drain(..saved.len() - MAX_SAVED);
        }
        let json = serde_json::to_vec(&File {
            version: VERSION,
            entries: saved,
        })
        .map_err(std::io::Error::other)?;
        write_atomic(&self.path, &json)
    }

    /// Reads the saved changes (oldest first). Nothing there is normal and
    /// says nothing. A file that can't be read is kept aside as `.bad`, an
    /// empty list is used, and the second value says so in plain words.
    pub fn load(&self) -> (Vec<(String, SystemTime, Snapshot)>, Option<String>) {
        let bytes = match std::fs::metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
            Ok(m) if m.len() <= MAX_FILE_BYTES => {
                std::fs::read(&self.path).map_err(|e| e.to_string())
            }
            Ok(_) => Err("it is far too big".to_string()),
            Err(e) => Err(e.to_string()),
        };
        let parsed = bytes.and_then(|b| {
            serde_json::from_slice::<File>(&b)
                .map_err(|e| e.to_string())
                .and_then(|f| {
                    if f.version == VERSION {
                        Ok(f)
                    } else {
                        Err("it was written by a different version".to_string())
                    }
                })
        });
        match parsed {
            Ok(file) => {
                // A value that isn't plain (the placeholder, or anything else)
                // is never put back; a damaged id or time damages the file.
                let kept: Vec<Saved> = file
                    .entries
                    .into_iter()
                    .filter(|s| plausible(&s.key, &s.previous))
                    .collect();
                let restored: Option<Vec<_>> = kept.into_iter().map(restore).collect();
                match restored {
                    Some(mut out) => {
                        if out.len() > MAX_SAVED {
                            out.drain(..out.len() - MAX_SAVED);
                        }
                        (out, None)
                    }
                    None => (Vec::new(), Some(self.set_aside())),
                }
            }
            Err(_) => (Vec::new(), Some(self.set_aside())),
        }
    }

    /// Keeps the unreadable file as `<name>.bad` and returns what to tell the person.
    fn set_aside(&self) -> String {
        let mut bad = self.path.clone().into_os_string();
        bad.push(".bad");
        let bad = PathBuf::from(bad);
        let kept = std::fs::rename(&self.path, &bad).is_ok();
        let name = bad.display();
        if kept {
            format!(
                "I couldn't read the saved list of changes to volume, brightness and text size, so Undo can't put those earlier changes back. I kept the damaged file as {name} and started a new list."
            )
        } else {
            "I couldn't read the saved list of changes to volume, brightness and text size, so Undo can't put those earlier changes back. I started a new list.".into()
        }
    }
}
