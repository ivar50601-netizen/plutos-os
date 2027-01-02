//! One JSON line per connector call (SPEC-0033: every call is on record).
//!
//! The file is private (0600). Past [`MAX_BYTES`] it is renamed `.1` (the
//! one before is dropped) and a new one started. A line holds the time,
//! the connector, the tool, its kind, the outcome, who asked (a phone's
//! name) and the sizes sent and received: never the arguments, the result
//! or a token.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::ipc::ConnectorKind;

/// When the file is renamed aside.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// How a call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The server answered.
    Done,
    /// The server said the tool failed, or the call didn't get through.
    Failed,
    /// Plutos didn't send it (read-only, "This device only", removed).
    Refused,
    /// The tool changed what it says it does, so it wasn't called.
    Changed,
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub at_unix: u64,
    pub connector: String,
    pub tool: String,
    pub kind: ConnectorKind,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    pub sent_bytes: usize,
    pub got_bytes: usize,
}

pub struct Audit {
    path: PathBuf,
    lock: Mutex<()>,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Audit {
    pub fn at(path: PathBuf) -> Audit {
        Audit {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Writes one line, stamped now. A failure to write is said on stderr
    /// and never stops the call (the call is also in History).
    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &self,
        connector: &str,
        tool: &str,
        kind: ConnectorKind,
        outcome: Outcome,
        sent_bytes: usize,
        got_bytes: usize,
    ) {
        let line = Line {
            at_unix: now_unix(),
            connector: connector.to_owned(),
            tool: crate::text::clean_plain(tool, 128),
            kind,
            outcome,
            asked_by: crate::asker::current(),
            sent_bytes,
            got_bytes,
        };
        if let Err(e) = self.append(&line) {
            eprintln!("agentd: couldn't write the connectors' audit log: {e}");
        }
    }

    fn append(&self, line: &Line) -> std::io::Result<()> {
        let _held = self.lock.lock().unwrap();
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > MAX_BYTES) {
            let mut aside = self.path.clone().into_os_string();
            aside.push(".1");
            std::fs::rename(&self.path, aside)?;
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&self.path)?;
        let mut text = serde_json::to_string(line).map_err(std::io::Error::other)?;
        text.push('\n');
        f.write_all(text.as_bytes())
    }

    /// Every line, oldest first (the current file only).
    pub fn lines(&self) -> Vec<Line> {
        std::fs::read_to_string(&self.path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}
