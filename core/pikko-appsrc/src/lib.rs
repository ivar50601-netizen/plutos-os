//! Pure catalogue logic for the App store: one model for three sources.
//! No GTK, no glib, no network.

pub mod appstream;
pub mod backend;
pub mod details;
pub mod model;
pub mod perms;
pub mod picture;
pub mod rank;
pub mod search;

pub use appstream::parse_appstream;
pub use backend::{InstallPlan, InstalledApp, Progress, SourceBackend, SourceError};
pub use details::{Block, BlockKind, Details, Picture, PictureFile, Release};
pub use model::{AppEntry, AppRef, RefError, Source};
pub use perms::{Answer, Level, Metadata, PermissionLine, answers_in_words, permissions_in_words};
pub use rank::{AppRow, merge};
pub use search::search;
