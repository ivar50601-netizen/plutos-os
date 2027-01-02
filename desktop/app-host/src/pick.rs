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
    /// A video, or any file: some have no name a video is known by.
    Video,
    /// Any file (a theme to import).
    Any,
    /// A `.vcf` file (people to add to Contacts).
    People,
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
    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    let offer = |name: &str, types: &[&str], suffixes: &[&str]| {
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some(name));
        for t in types {
            filter.add_mime_type(t);
        }
        for s in suffixes {
            filter.add_suffix(s);
        }
        if types.is_empty() && suffixes.is_empty() {
            filter.add_pattern("*");
        }
        filters.append(&filter);
    };
    match kind {
        PickKind::Image => offer("Pictures", &["image/*"], &[]),
        PickKind::Calendar => offer("Calendars", &["text/calendar"], &[]),
        PickKind::Video => {
            offer("Videos", &["video/*", "application/vnd.ms-asf"], &[]);
            offer("All files", &[], &[]);
        }
        PickKind::People => offer("Contacts (.vcf)", &[], &["vcf"]),
        PickKind::Any => {}
    }
    if let Some(first) = filters.item(0).and_downcast::<gtk4::FileFilter>() {
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&first));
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
