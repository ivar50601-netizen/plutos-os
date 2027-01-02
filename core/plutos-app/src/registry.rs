//! One framework app as the host knows it. The generated registry
//! (`pikko-apps-registry`, written by apps-gen from each `app.toml`) holds
//! one `Entry` per app; nobody writes these by hand.

use serde_json::Value;

use crate::call::DynApp;

/// What a backend's `parse_launch` makes of the flags it was launched with,
/// each `(flag, value)` as given (`("--alarm", "7")`; a flag with no value
/// has ""). An error is said on the command line, which then fails.
pub type ParseLaunch = fn(&[(String, String)]) -> Result<Value, String>;

#[derive(Debug, Clone, Copy)]
pub struct Entry {
    /// Reverse-DNS; also the bus name.
    pub id: &'static str,
    /// The window title and the launcher's name.
    pub name: &'static str,
    /// `pikko-app <command>`.
    pub command: &'static str,
    /// Other command names it runs under.
    pub aliases: &'static [&'static str],
    /// The window's first size.
    pub width: i32,
    pub height: i32,
    /// Whether it opens the files and addresses given on its command line.
    pub targets: bool,
    /// The namespaces its backend answers, as the rights table gave them.
    pub owns: &'static [&'static str],
    /// Whether its page publishes its tree over PAP (and may make `pap_*` calls).
    pub pap: bool,
    /// Makes its backend; `None` for an app with only a page.
    pub make: Option<fn() -> Box<dyn DynApp>>,
    /// The launch flags it takes, as its manifest writes them
    /// (`"--alarm <id>"`); each takes one value.
    pub flags: &'static [&'static str],
    /// Its backend's `parse_launch`, for an app with flags. It is also asked
    /// with none, for what a page that wasn't launched with any hears.
    pub launch: Option<ParseLaunch>,
    /// The icon its window's own top shows, for an app with `top_tabs`;
    /// `None` for one whose top is the compositor's.
    pub top_icon: Option<&'static [u8]>,
}

impl Entry {
    /// The flag words it takes (`--alarm`), without their values.
    pub fn flag_words(&self) -> impl Iterator<Item = &'static str> {
        self.flags
            .iter()
            .map(|f| f.split_once(' ').map_or(*f, |(word, _)| word))
    }
}
