//! How agentd reaches the Ubuntu, Snap Store and Flathub backends: one short-lived
//! helper process per call, with a fixed command line and JSON lines back.
//!
//! agentd never links the backends (no libflatpak here); it only starts
//! `/usr/libexec/pikko/pikko-appsrc-helper` and reads what it prints.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pikko_appsrc::model::clean;
use pikko_appsrc::{
    Answer, AppRef, InstallPlan, InstalledApp, Level, PermissionLine, Pin, Progress, Source,
    SourceError, UpdatePlan,
};
use serde_json::Value;

pub const HELPER_PATH: &str = "/usr/libexec/pikko/pikko-appsrc-helper";
pub const PLAN_TIMEOUT: Duration = Duration::from_secs(60);
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Most the helper may print in total; anything beyond is dropped.
const OUTPUT_LIMIT: u64 = 16 * 1024 * 1024;
/// The generic sentence for a helper that failed without saying why. It never
/// holds a command line, a path or anything the helper wrote to its error output.
const GENERIC_FAILURE: &str = "Something went wrong, so nothing was changed.";

pub trait AppSourceRunner: Send + Sync {
    fn plan(&self, a: &AppRef) -> Result<InstallPlan, SourceError>;
    fn install(&self, a: &AppRef, progress: &mut dyn FnMut(Progress)) -> Result<(), SourceError>;
    fn uninstall(&self, a: &AppRef) -> Result<(), SourceError>;
    /// What an update would download, what the new version may do that the one
    /// here may not (`permissions`), and the pin that gets exactly that.
    fn plan_update(&self, a: &AppRef) -> Result<UpdatePlan, SourceError>;
    fn update(
        &self,
        a: &AppRef,
        pin: &Pin,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), SourceError>;
    /// What is installed from the three sources. Used to say "already installed"
    /// before a card is shown. A runner that can't tell says nothing is installed.
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        Ok(Vec::new())
    }
}

pub struct HelperRunner {
    program: PathBuf,
    plan_timeout: Duration,
    install_timeout: Duration,
}

impl Default for HelperRunner {
    fn default() -> Self {
        HelperRunner::new()
    }
}

fn source_word(s: Source) -> &'static str {
    match s {
        Source::Apt => "apt",
        Source::Snap => "snap",
        Source::Flatpak => "flatpak",
    }
}

impl HelperRunner {
    pub fn new() -> Self {
        HelperRunner {
            program: PathBuf::from(HELPER_PATH),
            plan_timeout: PLAN_TIMEOUT,
            install_timeout: INSTALL_TIMEOUT,
        }
    }

    /// A different helper program (for tests with a fake helper).
    pub fn with_program(mut self, program: PathBuf) -> Self {
        self.program = program;
        self
    }

    pub fn with_timeouts(mut self, plan: Duration, install: Duration) -> Self {
        self.plan_timeout = plan;
        self.install_timeout = install;
        self
    }

    /// Runs the helper with a fixed argument list. Returns the `ok` value of the
    /// last `ok` line; `progress` sees every progress line as it arrives.
    fn run(
        &self,
        args: &[&str],
        source: Option<Source>,
        timeout: Duration,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Value, SourceError> {
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                SourceError::Other("The app installer isn't available right now.".into())
            })?;
        let stdout = child.stdout.take().expect("piped");
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout.take(OUTPUT_LIMIT)).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + timeout;
        let mut ok = None;
        let mut error = None;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(line) => {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if let Some(p) = v.get("progress") {
                        progress(Progress {
                            step: clean(p.get("step").and_then(Value::as_str).unwrap_or(""), 200),
                            percent: p
                                .get("percent")
                                .and_then(Value::as_u64)
                                .map(|n| n.min(100) as u8),
                        });
                    } else if let Some(e) = v.get("error") {
                        error = Some(error_of(e, source));
                    } else if let Some(o) = v.get("ok") {
                        ok = Some(o.clone());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(stop(&mut child)),
            }
        }
        // Output has ended; the process should be about to exit.
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if Instant::now() >= deadline => return Err(stop(&mut child)),
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => return Err(SourceError::Other(GENERIC_FAILURE.into())),
            }
        };
        if let Some(e) = error {
            return Err(e);
        }
        match ok {
            Some(v) if status.success() => Ok(v),
            _ => Err(SourceError::Other(GENERIC_FAILURE.into())),
        }
    }
}

/// Kills a helper that ran out of time. Whatever it was doing did not finish.
fn stop(child: &mut std::process::Child) -> SourceError {
    let _ = child.kill();
    let _ = child.wait();
    SourceError::Interrupted
}

fn error_of(e: &Value, source: Option<Source>) -> SourceError {
    match e.get("kind").and_then(Value::as_str).unwrap_or("") {
        "unavailable" => source.map_or_else(
            || SourceError::Other(GENERIC_FAILURE.into()),
            SourceError::Unavailable,
        ),
        "offline" => SourceError::Offline,
        "disk_full" => SourceError::DiskFull,
        "interrupted" => SourceError::Interrupted,
        "not_found" => SourceError::NotFound,
        "denied" => SourceError::Denied,
        "busy" => SourceError::Busy,
        "snapd_ready_app_failed" => SourceError::SnapdReadyAppFailed,
        "up_to_date" => SourceError::UpToDate,
        "changed" => SourceError::Changed,
        _ => {
            let m = clean(e.get("message").and_then(Value::as_str).unwrap_or(""), 200);
            SourceError::Other(if m.trim().is_empty() {
                GENERIC_FAILURE.into()
            } else {
                m
            })
        }
    }
}

fn app_of(v: &Value) -> Option<AppRef> {
    let source: Source = serde_json::from_value(v.get("source")?.clone()).ok()?;
    AppRef::parse(source, v.get("id")?.as_str()?).ok()
}

fn level_of(w: &str) -> Level {
    match w {
        "strong" => Level::Strong,
        "notice" => Level::Notice,
        _ => Level::Info,
    }
}

fn plan_of(v: &Value, asked: &AppRef) -> Option<InstallPlan> {
    // The answer must be about the app that was asked for.
    if app_of(v.get("app")?)? != *asked {
        return None;
    }
    let permissions = v
        .get("permissions")?
        .as_array()?
        .iter()
        .filter_map(|p| {
            let level = level_of(p.get("level")?.as_str()?);
            Some(PermissionLine {
                words: clean(p.get("words")?.as_str()?, 200),
                level,
            })
        })
        .collect();
    // Older helpers send no answers: the lines are shown then.
    let answers = v
        .get("answers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some(Answer {
                        what: clean(x.get("what")?.as_str()?, 200),
                        answer: clean(x.get("answer")?.as_str()?, 200),
                        level: level_of(x.get("level")?.as_str()?),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(InstallPlan {
        app: asked.clone(),
        name: clean(v.get("name")?.as_str()?, 100),
        download_size: v.get("download_size")?.as_u64()?,
        installed_size: v.get("installed_size")?.as_u64()?,
        permissions,
        answers,
        needs_snapd: v.get("needs_snapd")?.as_bool()?,
        steps: v
            .get("steps")?
            .as_array()?
            .iter()
            .filter_map(|s| s.as_str().map(|s| clean(s, 200)))
            .collect(),
    })
}

impl AppSourceRunner for HelperRunner {
    fn plan(&self, a: &AppRef) -> Result<InstallPlan, SourceError> {
        let v = self.run(
            &["plan", source_word(a.source), &a.id],
            Some(a.source),
            self.plan_timeout,
            &mut |_| {},
        )?;
        plan_of(&v, a).ok_or_else(|| SourceError::Other(GENERIC_FAILURE.into()))
    }

    fn install(&self, a: &AppRef, progress: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        self.run(
            &["install", source_word(a.source), &a.id],
            Some(a.source),
            self.install_timeout,
            progress,
        )
        .map(|_| ())
    }

    fn uninstall(&self, a: &AppRef) -> Result<(), SourceError> {
        self.run(
            &["uninstall", source_word(a.source), &a.id],
            Some(a.source),
            self.install_timeout,
            &mut |_| {},
        )
        .map(|_| ())
    }

    fn plan_update(&self, a: &AppRef) -> Result<UpdatePlan, SourceError> {
        let v = self.run(
            &["plan-update", source_word(a.source), &a.id],
            Some(a.source),
            self.plan_timeout,
            &mut |_| {},
        )?;
        let plan = plan_of(&v, a);
        let pin = v.get("pin").and_then(Value::as_str).and_then(Pin::parse);
        // A line that couldn't be read would be a permission nobody saw.
        let lines = v.get("permissions").and_then(Value::as_array);
        match (plan, pin, lines.map(Vec::len)) {
            (Some(plan), Some(pin), Some(n)) if plan.permissions.len() == n => {
                Ok(UpdatePlan { plan, pin })
            }
            _ => Err(SourceError::Other(GENERIC_FAILURE.into())),
        }
    }

    fn update(
        &self,
        a: &AppRef,
        pin: &Pin,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), SourceError> {
        self.run(
            &["update", source_word(a.source), &a.id, &pin.to_string()],
            Some(a.source),
            self.install_timeout,
            progress,
        )
        .map(|_| ())
    }

    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        let v = self.run(&["installed"], None, self.plan_timeout, &mut |_| {})?;
        Ok(v.as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| {
                        Some(InstalledApp {
                            app: app_of(i.get("app")?)?,
                            name: clean(i.get("name")?.as_str()?, 100),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}
