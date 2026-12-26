//! What every source (Ubuntu, Snap Store, Flathub) must do, in one trait.
//! No glib and no network here: the backends live in `pikko-appsrc-helper`.

use crate::details::Details;
use crate::model::{AppEntry, AppRef, Source};
use crate::perms::{Answer, PermissionLine};
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct InstallPlan {
    pub app: AppRef,
    pub name: String,
    pub download_size: u64,
    pub installed_size: u64,
    pub permissions: Vec<PermissionLine>,
    /// The same questions for every app, answered (board: PvAppStore). Empty
    /// when the source doesn't say enough; `permissions` is shown then.
    pub answers: Vec<Answer>,
    pub needs_snapd: bool,
    pub steps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstalledApp {
    pub app: AppRef,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub step: String,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceError {
    Unavailable(Source),
    Offline,
    DiskFull,
    Interrupted,
    NotFound,
    Denied,
    Busy,
    SnapdReadyAppFailed,
    Other(String),
}

impl SourceError {
    /// The word used in the helper's JSON (`{"error":{"kind":…}}`).
    pub fn kind(&self) -> &'static str {
        match self {
            SourceError::Unavailable(_) => "unavailable",
            SourceError::Offline => "offline",
            SourceError::DiskFull => "disk_full",
            SourceError::Interrupted => "interrupted",
            SourceError::NotFound => "not_found",
            SourceError::Denied => "denied",
            SourceError::Busy => "busy",
            SourceError::SnapdReadyAppFailed => "snapd_ready_app_failed",
            SourceError::Other(_) => "other",
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::Unavailable(s) => write!(f, "{} isn't available right now.", s.label()),
            SourceError::Offline => write!(f, "You're offline."),
            SourceError::DiskFull => write!(f, "There isn't enough space."),
            SourceError::Interrupted => {
                write!(f, "The download stopped, so nothing was installed.")
            }
            SourceError::NotFound => write!(f, "That app couldn't be found."),
            SourceError::Denied => write!(f, "That wasn't allowed."),
            SourceError::Busy => write!(f, "Another install is running. Try again in a moment."),
            SourceError::SnapdReadyAppFailed => write!(
                f,
                "The Snap service is installed. The app isn't yet. Please try again."
            ),
            SourceError::Other(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for SourceError {}

pub trait SourceBackend: Send + Sync {
    fn source(&self) -> Source;
    fn refresh(&self) -> Result<(), SourceError>;
    fn search(&self, query: &str, limit: usize) -> Result<Vec<AppEntry>, SourceError>;
    fn plan(&self, app: &AppRef) -> Result<InstallPlan, SourceError>;
    fn install(&self, app: &AppRef, progress: &mut dyn FnMut(Progress)) -> Result<(), SourceError>;
    fn uninstall(&self, app: &AppRef) -> Result<(), SourceError>;
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError>;
    /// What this source's catalogue says about these apps, in the order asked
    /// for. An app it doesn't have is left out.
    fn details(&self, _ids: &[String]) -> Result<Vec<Details>, SourceError> {
        Err(SourceError::Unavailable(self.source()))
    }
}
