//! Hidden apps (ruling 5, spec 5.1): a built-in app whose windows have all
//! been minimised for [`HIDE_AFTER`] is told to release its web process
//! (the shell calls its exported GAction `hidden` with `true`), and is told
//! `false` at once when a window comes back.
//!
//! Apps run on the restricted socket and cannot bind foreign-toplevel, so
//! the shell, which knows `minimised` from [`crate::toplevel`], decides.
//! Only the fixed list [`APPS`] is ever tracked or named: no other D-Bus
//! name is ever called, whatever an app id says.

use std::cell::Cell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::toplevel::Toplevel;

/// How long an app stays minimised before it is told to hide (ruling 5).
pub const HIDE_AFTER: Duration = Duration::from_secs(120);

/// The apps tracked, by Wayland app id, which is also their D-Bus name.
pub const APPS: [&str; 8] = [
    "org.pikkoos.Calculator",
    "org.pikkoos.Clock",
    "org.pikkoos.Notes",
    "org.pikkoos.Files",
    "org.pikkoos.Viewer",
    "org.pikkoos.Editor",
    "org.pikkoos.Settings",
    "org.pikkoos.Video",
];

/// Whether every window of `app_id` is minimised: `None` when it has no
/// window. The shell calls this on its list of windows, then
/// [`HiddenTracker::on_toplevel`] with the answer.
pub fn all_minimised(windows: &[Toplevel], app_id: &str) -> Option<bool> {
    let mut mine = windows.iter().filter(|w| w.app_id == app_id).peekable();
    mine.peek()?;
    Some(mine.all(|w| w.minimised))
}

struct Entry {
    /// When the app's windows were all minimised, while they are.
    since: Option<Instant>,
    /// `hidden true` was handed out for this stretch.
    told: Cell<bool>,
}

/// What the shell has seen of each tracked app.
pub struct HiddenTracker {
    hide_after: Duration,
    apps: HashMap<&'static str, Entry>,
}

impl Default for HiddenTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl HiddenTracker {
    pub fn new() -> Self {
        Self::with_hide_after(HIDE_AFTER)
    }

    /// A different wait (the rig's `PIKKO_HIDE_AFTER_S`, test builds only).
    pub fn with_hide_after(hide_after: Duration) -> Self {
        HiddenTracker {
            hide_after,
            apps: APPS
                .iter()
                .map(|id| {
                    (
                        *id,
                        Entry {
                            since: None,
                            told: Cell::new(false),
                        },
                    )
                })
                .collect(),
        }
    }

    /// `app_id`'s windows are now all minimised (`minimised`) or not (see
    /// [`all_minimised`]; an app with no window is not minimised). Returns
    /// `(app_id, false)` when the app was minimised until now: tell it to
    /// come back at once. Unknown app ids are ignored.
    pub fn on_toplevel(
        &mut self,
        app_id: &str,
        minimised: bool,
        now: Instant,
    ) -> Option<(String, bool)> {
        let entry = self.apps.get_mut(app_id)?;
        if minimised {
            entry.since.get_or_insert(now);
            return None;
        }
        entry.told.set(false);
        entry.since.take().map(|_| (app_id.to_owned(), false))
    }

    /// The apps to tell `hidden true` now: all windows minimised for the
    /// wait. Each is handed out once per minimise.
    pub fn due(&self, now: Instant) -> Vec<(String, bool)> {
        APPS.iter()
            .filter_map(|id| {
                let e = self.apps.get(id)?;
                let since = e.since?;
                if e.told.get() || now.saturating_duration_since(since) < self.hide_after {
                    return None;
                }
                e.told.set(true);
                Some(((*id).to_owned(), true))
            })
            .collect()
    }

    /// How long until the next app is due, `Some(ZERO)` when one is
    /// overdue, `None` when none is waiting: the shell sets one timer from
    /// this instead of polling.
    pub fn next_due(&self, now: Instant) -> Option<Duration> {
        self.apps
            .values()
            .filter(|e| !e.told.get())
            .filter_map(|e| e.since)
            .map(|since| {
                self.hide_after
                    .saturating_sub(now.saturating_duration_since(since))
            })
            .min()
    }
}
