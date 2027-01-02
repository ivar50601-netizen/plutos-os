//! The Rust half of the office apps (GTK-free; `pikko-app docs` wraps it in an
//! `AppBackend`).
//!
//! - Documents live in Pikko's own format (`pikko-doc`). The page holds the
//!   editor and nothing else: the module opens, validates and writes files,
//!   keeps the autosave draft, runs `pikko-export` with a fixed command line,
//!   and is the only thing that asks agentd for `docs.create` or
//!   `docs.rewrite` (through the locked-down `Invoker`).
//! - A page never names a path. Files arrive as host tokens that the host
//!   turns into paths (checked against the window's roots) before calling in.
#![allow(
    clippy::collapsible_if,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

pub mod docs;
pub mod onlyoffice;
pub mod preview;
pub mod sheets;
pub mod slides;
pub mod watch;

pub use docs::{DocsModule, MakeStart, Waiter};
use pikko_app_bridge::OfficeTemplate;
use std::path::PathBuf;

/// Where the package keeps the templates Office's Home offers.
pub const TEMPLATES_DIR: &str = "/usr/share/pikko/templates";

/// The file of a template: in [`TEMPLATES_DIR`], or in the folder named by
/// `PIKKO_TEMPLATES_DIR` when the process was started with one (the test rig,
/// which runs the build tree without installing it). A page never names a
/// path: it names one of [`OfficeTemplate`]'s values.
pub fn template_path(t: OfficeTemplate) -> PathBuf {
    let dir = std::env::var_os("PIKKO_TEMPLATES_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(TEMPLATES_DIR));
    dir.join(t.file_name())
}

pub use sheets::SheetsModule;
pub use slides::{PresentingHold, SlidesModule};
