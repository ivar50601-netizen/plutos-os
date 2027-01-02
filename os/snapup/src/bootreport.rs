//! Boot report: did the computer lose power, and did last night's update finish?
//!
//! A system unit writes `CLEAN_SHUTDOWN_PATH` when the machine shuts down properly. At the next
//! boot `collect` reads and removes it into a `BootReport`, and the user unit
//! `pikko-boot-note.service` turns the report into at most one notification. Nothing is sent on a
//! clean boot with no update news.
use crate::status::{Outcome, UpdateStatus, left_behind_words, words_for};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const CLEAN_SHUTDOWN_PATH: &str = "/var/lib/pikko/clean-shutdown";
/// Exists once one boot has been tracked, so the very first boot after an install is not
/// mistaken for a power cut (no shutdown has written a marker yet).
pub const TRACKED_PATH: &str = "/var/lib/pikko/boot-tracked";
/// The update outcome last announced, so one outcome is told once.
pub const NOTE_SENT_PATH: &str = "/var/lib/pikko/snapup/note-sent";
/// Written at boot by `collect` (tmpfs, world-readable) for the user unit.
pub const REPORT_PATH: &str = "/run/pikko/boot-report.json";

pub const WORDS_POWER_LOST: &str = "Your computer lost power. Everything is fine.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootReport {
    pub clean: bool,
    /// The update outcome to announce now; `Outcome::None` when there is nothing new to say.
    pub update: Outcome,
    /// After going back to an older version: what was saved since stays in the one left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_behind: Option<String>,
}

pub const WORDS_LEFT_BEHIND: &str = "You are on an older version now.";

/// Written by `backend::rollback` on the shared `/boot`: the root going back to, and what the
/// person saved that it does not hold (`None`: it could not be compared).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftBehind {
    pub to: String,
    pub names: Option<Vec<String>>,
}

/// Boot side: read and remove the rollback's words. They are for the first start after the
/// rollback, and only when that start is the root gone back to (not a fall-back).
pub fn take_left_behind(path: &Path, running: &str) -> Option<String> {
    let note: Option<LeftBehind> = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let _ = std::fs::remove_file(path);
    let note = note.filter(|n| n.to == running)?;
    left_behind_words(note.names.as_deref(), true)
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub clean_marker: PathBuf,
    pub tracked: PathBuf,
    pub status: PathBuf,
    pub note_sent: PathBuf,
}

impl Paths {
    pub fn under(var_pikko: &Path) -> Paths {
        Paths {
            clean_marker: var_pikko.join("clean-shutdown"),
            tracked: var_pikko.join("boot-tracked"),
            status: var_pikko.join("snapup/status.json"),
            note_sent: var_pikko.join("snapup/note-sent"),
        }
    }
    pub fn system() -> Paths {
        Paths::under(Path::new("/var/lib/pikko"))
    }
}

/// Shutdown side: record that this shutdown was orderly.
pub fn mark_clean_shutdown(marker: &Path) -> io::Result<()> {
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(marker, b"clean\n")
}

/// Boot side: read and remove the marker, and decide which update outcome (if any) is new.
pub fn collect(p: &Paths) -> io::Result<BootReport> {
    let had_marker = p.clean_marker.exists();
    match std::fs::remove_file(&p.clean_marker) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let first_boot = !p.tracked.exists();
    if first_boot {
        if let Some(dir) = p.tracked.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&p.tracked, b"1\n")?;
    }
    let clean = had_marker || first_boot;
    let outcome = UpdateStatus::load(&p.status)
        .map(|s| s.last_outcome)
        .unwrap_or(Outcome::None);
    let update = new_outcome(&p.note_sent, outcome)?;
    Ok(BootReport {
        clean,
        update,
        left_behind: None,
    })
}

fn new_outcome(note_sent: &Path, outcome: Outcome) -> io::Result<Outcome> {
    if outcome == Outcome::None {
        let _ = std::fs::remove_file(note_sent);
        return Ok(Outcome::None);
    }
    let key = serde_json::to_string(&outcome).map_err(io::Error::other)?;
    if std::fs::read_to_string(note_sent).is_ok_and(|s| s == key) {
        return Ok(Outcome::None);
    }
    if let Some(dir) = note_sent.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(note_sent, key)?;
    Ok(outcome)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub summary: String,
    pub body: String,
}

/// The one notification for a report, or None when there is nothing to say.
pub fn note_for(r: &BootReport) -> Option<Note> {
    let mut lines: Vec<&str> = Vec::new();
    if !r.clean {
        lines.push(WORDS_POWER_LOST);
    }
    let update = words_for(&r.update);
    if !update.is_empty() {
        lines.push(update);
    }
    if let Some(words) = &r.left_behind {
        lines.push(WORDS_LEFT_BEHIND);
        lines.push(words);
    }
    let (first, rest) = lines.split_first()?;
    Some(Note {
        summary: (*first).to_string(),
        body: rest.join("\n"),
    })
}

pub fn save_report(r: &BootReport, path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(r).map_err(io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

pub fn load_report(path: &Path) -> Option<BootReport> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// After an update has waited this long for an orderly shutdown, the person is told to restart.
pub const WAITING_NOTE_AFTER_SECS: u64 = 3 * 86_400;
/// The notice comes at most this often.
pub const WAITING_NOTE_EVERY_SECS: u64 = 86_400;

pub const WORDS_UPDATE_WAITING: &str = "An update is waiting. Restart your computer to install it.";

/// Whether to tell the person now that an update waits: it has waited more than 3 days
/// (`waiting_since`, from `backend::waiting_since`), and the notice was not shown in the last
/// day (`last_sent`). Nothing waits: never.
pub fn waiting_note_due(waiting_since: Option<u64>, last_sent: Option<u64>, now: u64) -> bool {
    let Some(since) = waiting_since else {
        return false;
    };
    now.saturating_sub(since) > WAITING_NOTE_AFTER_SECS
        && last_sent.is_none_or(|t| now.saturating_sub(t) >= WAITING_NOTE_EVERY_SECS)
}

/// The boot note with the waiting notice added as its last line, so one notification says both.
pub fn note_with_waiting(note: Option<Note>, waiting: bool) -> Option<Note> {
    if !waiting {
        return note;
    }
    Some(match note {
        None => Note {
            summary: WORDS_UPDATE_WAITING.to_string(),
            body: String::new(),
        },
        Some(n) if n.body.is_empty() => Note {
            summary: n.summary,
            body: WORDS_UPDATE_WAITING.to_string(),
        },
        Some(n) => Note {
            summary: n.summary,
            body: format!("{}\n{WORDS_UPDATE_WAITING}", n.body),
        },
    })
}
