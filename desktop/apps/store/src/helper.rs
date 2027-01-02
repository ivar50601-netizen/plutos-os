//! `pikko-appsrc-helper`: one short-lived process per command, a fixed command
//! line, JSON lines back. The store never links the backends (no libflatpak
//! here) and never runs apt or snap itself; installs go through agentd.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use pikko_appsrc::model::clean;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

pub const HELPER_PATH: &str = "/usr/libexec/pikko/pikko-appsrc-helper";
/// Most the helper may print in total; anything beyond is dropped.
const OUTPUT_LIMIT: u64 = 16 * 1024 * 1024;

pub const REFRESH_TIMEOUT: Duration = Duration::from_secs(180);
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(45);
pub const PLAN_TIMEOUT: Duration = Duration::from_secs(60);
/// Longer than the helper's own limit on asking the web (25 s and one request).
pub const SHELF_TIMEOUT: Duration = Duration::from_secs(45);
pub const LIST_TIMEOUT: Duration = Duration::from_secs(45);

const GENERIC: &str = "Something went wrong with the app list. Please try again.";

/// What one helper run printed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Output {
    /// The `ok` value of the last `ok` line.
    pub ok: Option<Value>,
    /// `(kind, message)` of an `error` line: every source failed.
    pub error: Option<(String, String)>,
    /// `(source word, kind)` of each `source_error` line: one source failed.
    pub source_errors: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct Helper {
    program: PathBuf,
}

impl Default for Helper {
    fn default() -> Self {
        Helper::new()
    }
}

impl Helper {
    pub fn new() -> Helper {
        #[cfg(feature = "test-hooks")]
        if let Some(p) = std::env::var_os("PIKKO_APPSRC_HELPER").filter(|p| !p.is_empty()) {
            return Helper {
                program: PathBuf::from(p),
            };
        }
        Helper {
            program: PathBuf::from(HELPER_PATH),
        }
    }

    pub fn with_program(program: PathBuf) -> Helper {
        Helper { program }
    }

    /// Runs the helper with a fixed argument list built by the caller from
    /// checked values only. Dropping the future kills the process.
    pub async fn run(&self, args: &[&str], within: Duration) -> Result<Output, String> {
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "The app list isn't available right now.".to_owned())?;
        let stdout = child.stdout.take().ok_or_else(|| GENERIC.to_owned())?;
        let read = async {
            let mut out = Output::default();
            let mut lines = BufReader::new(stdout.take(OUTPUT_LIMIT)).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(e) = v.get("error") {
                    let kind = e.get("kind").and_then(Value::as_str).unwrap_or("other");
                    let msg = e.get("message").and_then(Value::as_str).unwrap_or("");
                    out.error = Some((clean(kind, 40), clean(msg, 300)));
                } else if let Some(e) = v.get("source_error") {
                    let s = e.get("source").and_then(Value::as_str).unwrap_or("");
                    let k = e.get("kind").and_then(Value::as_str).unwrap_or("other");
                    out.source_errors.push((clean(s, 20), clean(k, 40)));
                } else if let Some(o) = v.get("ok") {
                    out.ok = Some(o.clone());
                }
            }
            out
        };
        let out = tokio::time::timeout(within, read)
            .await
            .map_err(|_| "That took too long. Please try again.".to_owned())?;
        let _ = child.wait().await;
        Ok(out)
    }
}
