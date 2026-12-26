//! Plutos Browser's core: what needs no display. GTK-free, so it builds and
//! tests on every platform (a Mac port later is mostly a new view layer).
//!
//! - [`Origin`] (Task 45b): what keys a site's zoom, permissions and saved
//!   passwords; [`Profile`]: where the lasting session keeps its files.
//! - [`tabs`] (Task 45c): the tab list, the front tab, closing and reopening.
//! - [`history`] and [`bookmarks`]: SQLite files in the profile, on this
//!   computer only.
//! - [`omnibox`]: what was typed is an address or words, and suggestions
//!   from history and bookmarks only (nothing is sent while typing).
//! - [`search`]: the fixed list of search engines (D4).
//! - [`start`]: the new tab page's sites and pages, from history and
//!   bookmarks only.
//! - [`session`]: the session file that brings tabs back after a crash.
//! - [`update`]: seeing that WebKitGTK was replaced, and when a restart may
//!   happen by itself.
//! - [`downloads`], [`zoom`] and [`permissions`] (Task 45d): a free file
//!   name, written as `<name>.part` until done (only the name reaches the
//!   chrome); zoom and site permissions per exact origin, in `sites.sqlite`.
//! - [`filters`] (Task 45e): the tracker list's shape is checked whole
//!   before WebKit compiles it; [`easylist`] turns EasyPrivacy, the list
//!   that ships (ADR-0037), into that shape when the package is built.
//! - [`sleep`] (Task 45f): when a background tab is put to sleep, and how
//!   much memory the computer has left.
//! - [`handoff`] (Task 45j): Open in Firefox hands over the address alone;
//!   the known-sites list (shipped, never fetched) says which sites need
//!   features Plutos Browser doesn't have yet.

pub mod bookmarks;
pub mod downloads;
pub mod easylist;
pub mod filters;
pub mod handoff;
pub mod history;
pub mod omnibox;
pub mod origin;
pub mod permissions;
pub mod search;
pub mod session;
pub mod sleep;
pub mod start;
pub mod tabs;
mod text;
pub mod update;
pub mod zoom;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub use bookmarks::{Bookmark, BookmarkId, Bookmarks};
pub use filters::{FilterError, MAX_FILTER_BYTES, MAX_RULES, filter_id, validate_filter};
pub use history::{History, Visit};
pub use omnibox::{Input, Omnibox, Suggestion, classify};
pub use origin::{Origin, full_web_address};
pub use search::{DEFAULT_ENGINE, ENGINES, SearchEngine, search_url};
pub use session::{SavedSession, SavedTab, SavedWindow, SessionFile};
pub use sleep::{Memory, SleepPolicy, read_memory};
pub use tabs::{ClosedTab, TabId, TabPage, TabState, Tabs, WindowId};
pub use update::{UpdateWatch, may_restart};

/// Where the browser's lasting session keeps cookies, storage and its cache.
/// Private windows (Task 45e) keep nothing here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Cookies, page storage and (later) history and bookmarks:
    /// `~/.local/share/pikko/browser`.
    pub data: PathBuf,
    /// The page cache, safe to delete: `~/.cache/pikko/browser`.
    pub cache: PathBuf,
}

impl Profile {
    /// The person's own folders: `$XDG_DATA_HOME` and `$XDG_CACHE_HOME` when
    /// they are set to absolute paths, else `~/.local/share` and `~/.cache`.
    pub fn default_dirs() -> Profile {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        Profile::under(
            &home,
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("XDG_CACHE_HOME").as_deref(),
        )
    }

    /// A ready-made web app's own folders, beside the browser's:
    /// `~/.local/share/pikko/webapps/<id>` and `~/.cache/pikko/webapps/<id>`.
    /// Each web app is a program of its own, and two programs can't share one
    /// cookie store. `id` is a word from the shipped list, never typed.
    pub fn for_web_app(id: &str) -> Profile {
        let browser = Profile::default_dirs();
        let beside = |p: &Path| p.with_file_name("webapps").join(id);
        Profile {
            data: beside(&browser.data),
            cache: beside(&browser.cache),
        }
    }

    /// [`Profile::default_dirs`] for a given home folder and XDG values.
    pub fn under(home: &Path, xdg_data: Option<&OsStr>, xdg_cache: Option<&OsStr>) -> Profile {
        let base = |xdg: Option<&OsStr>, fallback: &[&str]| -> PathBuf {
            match xdg.map(Path::new).filter(|p| p.is_absolute()) {
                Some(p) => p.to_path_buf(),
                None => fallback.iter().fold(home.to_path_buf(), |p, s| p.join(s)),
            }
        };
        Profile {
            data: base(xdg_data, &[".local", "share"]).join("pikko/browser"),
            cache: base(xdg_cache, &[".cache"]).join("pikko/browser"),
        }
    }
}
