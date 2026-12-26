//! What every source (Ubuntu, Snap Store, Flathub) must do, in one trait.
//! No glib and no network here: the backends live in `pikko-appsrc-helper`.

use crate::details::Details;
use crate::model::{AppEntry, AppRef, Source};
use crate::perms::{Answer, PermissionLine};
use std::fmt;
use std::path::PathBuf;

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

/// An installed app its source has a newer version of.
#[derive(Debug, Clone, PartialEq)]
pub struct AppUpdate {
    pub app: AppRef,
    pub name: String,
    /// The version here now; empty when the app doesn't say.
    pub version: String,
}

/// One exact update: the version here when the question was asked, the version
/// to get, and a digest of everything the new one may do. All are 64 hex digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub from: String,
    pub to: String,
    pub grants: String,
}

impl Pin {
    /// Reads `<from>-<to>-<grants>`; anything else is no pin.
    pub fn parse(s: &str) -> Option<Pin> {
        let mut parts = s.split('-').map(|p| {
            let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
            (p.len() == 64 && p.bytes().all(hex)).then(|| p.to_owned())
        });
        let pin = Pin {
            from: parts.next()??,
            to: parts.next()??,
            grants: parts.next()??,
        };
        parts.next().is_none().then_some(pin)
    }
}

impl fmt::Display for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}-{}", self.from, self.to, self.grants)
    }
}

/// What an update would do, and the pin that gets exactly that.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdatePlan {
    /// `permissions` holds only what the new version may do and the one here
    /// may not.
    pub plan: InstallPlan,
    pub pin: Pin,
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
    UpToDate,
    /// What would be installed is no longer what the person said yes to.
    Changed,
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
            SourceError::UpToDate => "up_to_date",
            SourceError::Changed => "changed",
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
            SourceError::UpToDate => write!(f, "That app is already up to date."),
            SourceError::Changed => write!(
                f,
                "This update has changed since you were asked, so nothing was changed. Choose Update to be asked again."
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
    /// The installed apps with a newer version. A source that updates its apps
    /// by itself (Ubuntu, the Snap service) has none to show.
    fn updates(&self) -> Result<Vec<AppUpdate>, SourceError> {
        Ok(Vec::new())
    }
    fn plan_update(&self, _app: &AppRef) -> Result<UpdatePlan, SourceError> {
        Err(SourceError::UpToDate)
    }
    /// Installs exactly what `pin` names, or nothing (`Changed`).
    fn update(
        &self,
        _app: &AppRef,
        _pin: &Pin,
        _: &mut dyn FnMut(Progress),
    ) -> Result<(), SourceError> {
        Err(SourceError::UpToDate)
    }
    /// The icon of an installed app, if it is a file on this computer.
    fn icon(&self, _app: &AppRef) -> Option<PathBuf> {
        None
    }
    /// What this source's catalogue says about these apps, in the order asked
    /// for. An app it doesn't have is left out.
    fn details(&self, _ids: &[String]) -> Result<Vec<Details>, SourceError> {
        Err(SourceError::Unavailable(self.source()))
    }
}
