//! The one place that opens a native file or folder chooser (a
//! `gtk::FileDialog`, which goes through the desktop's file chooser portal).
//! The person's own pick is the only way a path reaches a backend: the page
//! never names one.
//!
//! Test builds (`test-hooks`) answer with the path in `PIKKO_TEST_PICK`
//! instead (nothing set, or empty, is a cancel), because the portal's chooser
//! cannot be driven headless. The real dialogs are checked at the founder
//! runs.

use std::path::PathBuf;

#[cfg(not(feature = "test-hooks"))]
use gtk4::gio;
#[cfg(not(feature = "test-hooks"))]
use gtk4::prelude::*;

/// What kind of file the person is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    /// A picture (a wallpaper photo, an account picture).
    Image,
    /// A calendar (`.ics`).
    Calendar,
    /// Any file (a theme to import).
    Any,
}

#[cfg(feature = "test-hooks")]
fn test_pick() -> Option<PathBuf> {
    std::env::var_os("PIKKO_TEST_PICK")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// Asks for one file. `None`: the person cancelled.
#[cfg(feature = "test-hooks")]
pub async fn pick_file(_kind: PickKind) -> Option<PathBuf> {
    test_pick()
}

/// Asks where to save a file, suggesting `name`. `None`: the person
/// cancelled.
#[cfg(feature = "test-hooks")]
pub async fn save_file(_name: &str) -> Option<PathBuf> {
    test_pick()
}

/// Asks where to save a file, suggesting `name`. `None`: the person
/// cancelled.
#[cfg(not(feature = "test-hooks"))]
pub async fn save_file(name: &str) -> Option<PathBuf> {
    let dialog = gtk4::FileDialog::new();
    dialog.set_title("Save as");
    dialog.set_initial_name(Some(name));
    dialog
        .save_future(None::<&gtk4::Window>)
        .await
        .ok()
        .and_then(|f| f.path())
}

/// Asks for one folder. `None`: the person cancelled.
#[cfg(feature = "test-hooks")]
pub async fn pick_folder() -> Option<PathBuf> {
    test_pick()
}

/// Asks for one file. `None`: the person cancelled.
#[cfg(not(feature = "test-hooks"))]
pub async fn pick_file(kind: PickKind) -> Option<PathBuf> {
    let dialog = gtk4::FileDialog::new();
    dialog.set_title("Choose a file");
    let wanted = match kind {
        PickKind::Image => Some(("Pictures", "image/*")),
        PickKind::Calendar => Some(("Calendars", "text/calendar")),
        PickKind::Any => None,
    };
    if let Some((name, mime)) = wanted {
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some(name));
        filter.add_mime_type(mime);
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));
    }
    dialog
        .open_future(None::<&gtk4::Window>)
        .await
        .ok()
        .and_then(|f| f.path())
}

/// Asks for one folder. `None`: the person cancelled.
#[cfg(not(feature = "test-hooks"))]
pub async fn pick_folder() -> Option<PathBuf> {
    let dialog = gtk4::FileDialog::new();
    dialog.set_title("Choose a folder");
    dialog
        .select_folder_future(None::<&gtk4::Window>)
        .await
        .ok()
        .and_then(|f| f.path())
}
