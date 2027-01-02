//! The rights an app gives Plutos's assistant over its windows (the Plutos
//! Agent Protocol's "Permissions per app"), as the shell, agentd and the
//! compositor share them.
//!
//! | Right | Built-in apps | Other apps |
//! |---|---|---|
//! | see | on | ask on first use |
//! | see text | on | ask on first use |
//! | act | asks first, by tier | ask on first use |
//! | pixels | off | off |
//! | teach | on | on |
//!
//! Contacts and the Text editor ([`ASKED_FIRST`]) are built in and start like
//! the other apps.
//!
//! - The bits are `plutos_agent_v1`'s rights enum.
//! - The person's saved choices live in `~/.config/pikko/pap-rights.toml`,
//!   `[apps."<id>"] see = true …` ([`RightsDoc`]). The shell is the file's
//!   only writer; agentd reads it.
//! - An app is named by its identity: the desktop id of the unit it runs in
//!   (`app-pikko-<id>@<n>.service`), a Flatpak or Snap id.
//! - A web page in a browser has the rights of its site too (Task 44a):
//!   `[sites."https://mail.example.com"] see = true …`, with the browser it
//!   was allowed in (for Settings' list). A site's rights hold in every
//!   browser and never give more than the browser itself has. Sites are
//!   written in the one form `pap_tree::Site` gives; the readers check it.

use std::collections::BTreeMap;
use std::ops::BitOr;

use serde::{Deserialize, Serialize};

/// A set of rights (a bitmask of `plutos_agent_v1`'s rights enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Rights(pub u8);

impl Rights {
    pub const NONE: Rights = Rights(0);
    /// The tree may be read: roles, labels, states, bounds.
    pub const SEE: Rights = Rights(1);
    /// Values (the text of fields and documents) may be read.
    pub const SEE_TEXT: Rights = Rights(2);
    /// Actions may be run and input sent.
    pub const ACT: Rights = Rights(4);
    /// The window may be captured (the pixel fallback).
    pub const PIXELS: Rights = Rights(8);
    /// Teaching marks may be drawn over it.
    pub const TEACH: Rights = Rights(16);
    /// Every bit the protocol has.
    pub const ALL: Rights = Rights(31);

    /// `bits` with the bits the protocol doesn't have dropped.
    pub const fn from_bits(bits: u8) -> Rights {
        Rights(bits & Rights::ALL.0)
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    /// True when every bit of `other` is set.
    pub const fn contains(self, other: Rights) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Rights) -> Rights {
        Rights(self.0 | other.0)
    }

    pub const fn without(self, other: Rights) -> Rights {
        Rights(self.0 & !other.0)
    }
}

impl BitOr for Rights {
    type Output = Rights;
    fn bitor(self, other: Rights) -> Rights {
        self.union(other)
    }
}

/// What a yes to an app's first-use question gives it: see, see text and
/// act (each risky step still asks first, by tier), with teach, which
/// every app has anyway. Pixels stays off.
pub const FIRST_USE_YES: Rights = Rights(1 | 2 | 4 | 16);

/// What a no to the first-use question leaves an app: teach only, as before.
pub const FIRST_USE_NO: Rights = Rights::TEACH;

/// How long a grant lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantUntil {
    /// Until the screen session ends.
    Session,
    /// Saved in `pap-rights.toml`.
    Always,
}

/// Plutos's built-in apps, by desktop id: the `.desktop` entries with
/// `X-Pikko-Builtin=true` (desktop/apps/data; a test in the shell's logic
/// crate keeps the two the same).
pub const BUILTIN_APPS: &[&str] = &[
    "org.pikkoos.AppStore",
    // Plutos Browser's ordinary windows. Its private and fill windows have app
    // ids of their own, which are never shown.
    "org.pikkoos.Browser",
    "org.pikkoos.Calculator",
    "org.pikkoos.Calendar",
    "org.pikkoos.Camera",
    "org.pikkoos.Clock",
    "org.pikkoos.Contacts",
    "org.pikkoos.Docs",
    "org.pikkoos.Editor",
    "org.pikkoos.Files",
    "org.pikkoos.Mail",
    "org.pikkoos.Messages",
    "org.pikkoos.Monitor",
    "org.pikkoos.Music",
    "org.pikkoos.Notes",
    "org.pikkoos.Office",
    "org.pikkoos.Photos",
    "org.pikkoos.Podcasts",
    "org.pikkoos.Recorder",
    "org.pikkoos.Settings",
    "org.pikkoos.Sheets",
    "org.pikkoos.Slides",
    "org.pikkoos.Terminal",
    "org.pikkoos.Video",
    "org.pikkoos.Viewer",
    "org.pikkoos.Weather",
];

/// True for one of [`BUILTIN_APPS`] (exactly, as the unit names it).
pub fn is_builtin(app_id: &str) -> bool {
    BUILTIN_APPS.contains(&app_id)
}

/// Built-in apps that ask first all the same: what they show is about other
/// people (Contacts), or is whatever file was opened (Text editor).
pub const ASKED_FIRST: &[&str] = &["org.pikkoos.Contacts", "org.pikkoos.Editor"];

/// True when the person is asked before the assistant may see or use this app.
pub fn asks_first(app_id: &str) -> bool {
    !is_builtin(app_id) || ASKED_FIRST.contains(&app_id)
}

/// An app's rights before the person has said anything about it. A
/// built-in app may be seen, read and used (each risky step asks first, by
/// tier), never captured; any other app, and one of [`ASKED_FIRST`], only
/// gets teaching marks until the person answers its first-use question (F20).
pub fn defaults_for(app_id: &str, builtin: bool) -> Rights {
    if builtin && !ASKED_FIRST.contains(&app_id) {
        Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH
    } else {
        Rights::TEACH
    }
}

/// The longest app id the compositor keeps.
pub const MAX_APP_ID: usize = 255;
/// The most apps the compositor's table holds.
pub const MAX_APPS: usize = 1024;

/// An app id the compositor would take: not empty, at most
/// [`MAX_APP_ID`] bytes, no control characters or spaces.
pub fn valid_app_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_APP_ID && !id.chars().any(|c| c.is_control() || c == ' ')
}

/// One app's line in `pap-rights.toml`. A right left out is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppEntry {
    pub see: bool,
    pub see_text: bool,
    pub act: bool,
    pub pixels: bool,
    pub teach: bool,
}

impl AppEntry {
    pub fn rights(&self) -> Rights {
        let bit = |on: bool, r: Rights| if on { r } else { Rights::NONE };
        bit(self.see, Rights::SEE)
            | bit(self.see_text, Rights::SEE_TEXT)
            | bit(self.act, Rights::ACT)
            | bit(self.pixels, Rights::PIXELS)
            | bit(self.teach, Rights::TEACH)
    }

    pub fn of(r: Rights) -> AppEntry {
        AppEntry {
            see: r.contains(Rights::SEE),
            see_text: r.contains(Rights::SEE_TEXT),
            act: r.contains(Rights::ACT),
            pixels: r.contains(Rights::PIXELS),
            teach: r.contains(Rights::TEACH),
        }
    }
}

/// One site's line in `pap-rights.toml` (Task 44a): its rights, and the
/// browser it was allowed in. A right left out is off.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SiteEntry {
    pub see: bool,
    pub see_text: bool,
    pub act: bool,
    pub pixels: bool,
    pub teach: bool,
    /// The browser's app id, for Settings' list only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
}

impl SiteEntry {
    pub fn rights(&self) -> Rights {
        AppEntry {
            see: self.see,
            see_text: self.see_text,
            act: self.act,
            pixels: self.pixels,
            teach: self.teach,
        }
        .rights()
    }

    pub fn of(r: Rights, browser: Option<String>) -> SiteEntry {
        let a = AppEntry::of(r);
        SiteEntry {
            see: a.see,
            see_text: a.see_text,
            act: a.act,
            pixels: a.pixels,
            teach: a.teach,
            browser,
        }
    }
}

/// A site's saved rights and the browser it was allowed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSite {
    pub rights: Rights,
    pub browser: Option<String>,
}

/// The most sites the file holds.
pub const MAX_SITES: usize = 4096;
/// The longest site written, in bytes (`pap_tree::MAX_SITE_BYTES`): a
/// longer address has no site.
pub const MAX_SITE: usize = 255;

/// A site as a file or message may carry it: `https://` or `http://`
/// then a host (which may be in its own alphabet), no spaces or control
/// characters, at most [`MAX_SITE`] bytes. Only its shape:
/// `pap_tree::Site::parse` is the full check.
pub fn valid_site_text(s: &str) -> bool {
    s.len() <= MAX_SITE
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && (s.strip_prefix("https://").is_some_and(|h| !h.is_empty())
            || s.strip_prefix("http://").is_some_and(|h| !h.is_empty()))
}

/// `pap-rights.toml` as written: `[apps."<id>"] see = true …` and
/// `[sites."<site>"] see = true …`. Anything else in the file (a misspelt
/// right, a table it doesn't know) makes it damaged.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RightsDoc {
    pub apps: BTreeMap<String, AppEntry>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sites: BTreeMap<String, SiteEntry>,
}

impl RightsDoc {
    /// The saved rights by app, or None when the file is damaged: an app id
    /// the compositor wouldn't take, or more apps than it holds. A damaged
    /// file counts for nothing (fail closed): built-in apps keep their
    /// defaults and every other app has no rights.
    pub fn saved(&self) -> Option<BTreeMap<String, Rights>> {
        if self.apps.len() > MAX_APPS || self.apps.keys().any(|id| !valid_app_id(id)) {
            return None;
        }
        Some(
            self.apps
                .iter()
                .map(|(id, e)| (id.clone(), e.rights()))
                .collect(),
        )
    }

    pub fn of(saved: &BTreeMap<String, Rights>) -> RightsDoc {
        RightsDoc {
            apps: saved
                .iter()
                .map(|(id, r)| (id.clone(), AppEntry::of(*r)))
                .collect(),
            sites: BTreeMap::new(),
        }
    }

    /// The saved rights by site, or None when the file is damaged: a site
    /// not written as one (`valid` is the reader's full check), a browser
    /// id the compositor wouldn't take, or more sites than it holds.
    pub fn saved_sites(&self, valid: impl Fn(&str) -> bool) -> Option<BTreeMap<String, SavedSite>> {
        let bad = |(site, e): (&String, &SiteEntry)| {
            !valid_site_text(site)
                || !valid(site)
                || e.browser.as_deref().is_some_and(|b| !valid_app_id(b))
        };
        if self.sites.len() > MAX_SITES || self.sites.iter().any(bad) {
            return None;
        }
        Some(
            self.sites
                .iter()
                .map(|(site, e)| {
                    (
                        site.clone(),
                        SavedSite {
                            rights: e.rights(),
                            browser: e.browser.clone(),
                        },
                    )
                })
                .collect(),
        )
    }

    /// The file for these apps and sites.
    pub fn with_sites(
        saved: &BTreeMap<String, Rights>,
        sites: &BTreeMap<String, SavedSite>,
    ) -> RightsDoc {
        RightsDoc {
            sites: sites
                .iter()
                .map(|(s, e)| (s.clone(), SiteEntry::of(e.rights, e.browser.clone())))
                .collect(),
            ..RightsDoc::of(saved)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_are_the_protocols() {
        assert_eq!(Rights::SEE.bits(), 1);
        assert_eq!(Rights::SEE_TEXT.bits(), 2);
        assert_eq!(Rights::ACT.bits(), 4);
        assert_eq!(Rights::PIXELS.bits(), 8);
        assert_eq!(Rights::TEACH.bits(), 16);
        assert_eq!(Rights::from_bits(0xff), Rights::ALL);
        assert_eq!(FIRST_USE_YES.bits(), 23);
    }

    #[test]
    fn contacts_and_the_editor_are_built_in_and_asked_about_first() {
        const FIRST: [&str; 2] = ["org.pikkoos.Contacts", "org.pikkoos.Editor"];
        assert_eq!(ASKED_FIRST, FIRST);
        for id in FIRST {
            assert!(is_builtin(id) && asks_first(id), "{id}");
            assert_eq!(defaults_for(id, true), Rights::TEACH, "{id}");
        }
        for id in BUILTIN_APPS.iter().filter(|id| !FIRST.contains(id)) {
            assert!(!asks_first(id), "{id}");
        }
        assert!(asks_first("org.example.Mail"));
    }

    #[test]
    fn an_entry_round_trips() {
        for bits in 0..32u8 {
            let r = Rights(bits);
            assert_eq!(AppEntry::of(r).rights(), r);
        }
    }

    #[test]
    fn sites_read_and_write_under_their_own_table() {
        let text = r#"{"apps":{"firefox":{"see":true}},"sites":{"https://mail.example.com":{"see":true,"see_text":true,"browser":"firefox"}}}"#;
        let doc: RightsDoc = serde_json::from_str(text).unwrap();
        let sites = doc.saved_sites(|_| true).unwrap();
        let mail = &sites["https://mail.example.com"];
        assert_eq!(mail.rights, Rights::SEE | Rights::SEE_TEXT);
        assert_eq!(mail.browser.as_deref(), Some("firefox"));
        let again = RightsDoc::with_sites(&doc.saved().unwrap(), &sites);
        assert_eq!(again, doc);
        // A file without sites is written as before.
        let apps = RightsDoc::of(&doc.saved().unwrap());
        assert!(!serde_json::to_string(&apps).unwrap().contains("sites"));
        // Anything else under a site, or a site not written as one, is damage.
        assert!(
            serde_json::from_str::<RightsDoc>(r#"{"sites":{"https://a.example":{"seen":true}}}"#)
                .is_err()
        );
        for bad in ["mail.example.com", "ftp://x", "https://", "https://a b"] {
            let mut d = doc.clone();
            d.sites.insert(bad.into(), SiteEntry::default());
            assert_eq!(d.saved_sites(|_| true), None, "{bad}");
        }
        assert_eq!(doc.saved_sites(|_| false), None);
    }

    #[test]
    fn bad_ids_make_the_file_damaged() {
        let mut doc = RightsDoc::default();
        doc.apps
            .insert("org.example.Mail".into(), AppEntry::default());
        assert!(doc.saved().is_some());
        for bad in ["", "two words", "tab\there", &"x".repeat(256)] {
            let mut d = doc.clone();
            d.apps.insert(bad.to_string(), AppEntry::default());
            assert_eq!(d.saved(), None, "{bad:?}");
        }
    }
}
