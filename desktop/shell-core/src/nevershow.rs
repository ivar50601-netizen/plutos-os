//! The never-show list as the shell's PAP trees need it (Task 15): a
//! never-show app's dock item and its name in the menu bar are left out of
//! what the assistant reads, so the shell never says by name that one is
//! installed or running (the helper already hides its windows whole).
//!
//! The list is the helper's: the built-in apps (`NeverShow::default` in
//! pikko-agent, also Settings' `DEFAULT_IDS` and `DEFAULT_NAMES`) plus
//! `~/.config/pikko/never-show.toml` (`bundle_ids`, `app_names`). An app
//! matches as the helper matches it: by id (a `.desktop` id or a Wayland
//! app id, any capitals), or by name ("1Password", "1Password 7").
//!
//! A list that can't be read or isn't written correctly hides every app:
//! guessing could name a hidden one. A missing file is the built-in list.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pikko_bridge::{DockApp, WindowView};
use pikko_ipc::{WindowBrief, WindowGroup};
use serde::Deserialize;

use crate::menubar::plain_text;
use crate::toplevel::Toplevel;

/// The built-in never-show apps, by id.
pub const BUILT_IN_IDS: [&str; 30] = [
    "com.1password.1password",
    "com.bitwarden.desktop",
    "org.keepassxc.KeePassXC",
    "com.apple.keychainaccess",
    "com.apple.Passwords",
    "org.gnome.seahorse.Application",
    "org.gnome.World.Secrets",
    "org.pikkoos.shell.bar",
    // Plutos Browser's private windows and fill choice (Task 45e).
    "org.pikkoos.Browser.Private",
    "org.pikkoos.Browser.Fill",
    // The ids these apps' Linux packages use, beside the names.
    "com.onepassword.OnePassword",
    "org.gnome.Seahorse",
    "org.kde.kwalletmanager",
    "org.kde.kwalletmanager5",
    "keepass",
    "KeePass2",
    // Other password managers and code apps, as Flathub names them.
    "me.proton.Pass",
    "io.enpass.Enpass",
    "com.nordpass.NordPass",
    "com.artemchep.keyguard",
    "com.onekeepass.OneKeePass",
    "com.rabbit_company.passky",
    "org.pwsafe.pwsafe",
    "app.drey.KeyRack",
    "me.proton.Authenticator",
    "com.belmoussaoui.Authenticator",
    "io.ente.auth",
    "com.yubico.yubioath",
    "com.github.paolostivanin.OTPClient",
    "org.kde.keysmith",
];
/// The built-in never-show apps, by name.
pub const BUILT_IN_NAMES: [&str; 27] = [
    "1Password",
    "Bitwarden",
    "KeePassXC",
    "Keychain Access",
    "Passwords",
    "Passwords and Keys",
    "Secrets",
    "KeePass Password Safe",
    "KWalletManager",
    "Proton Pass",
    "Enpass",
    "NordPass",
    "Keeper Password Manager",
    "Dashlane",
    "LastPass",
    "Keyguard",
    "OneKeePass",
    "Passky",
    "Password Safe",
    "Key Rack",
    "Authenticator",
    "Proton Authenticator",
    "Ente Auth",
    "Yubico Authenticator",
    "Authy",
    "OTPClient",
    "Keysmith",
];
/// The file is small; a bigger one isn't read (and hides every app).
pub const MAX_FILE: u64 = 64 * 1024;

/// Which apps are never named to the assistant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeverShow {
    ids: Vec<String>,
    names: Vec<String>,
    /// Sites never read (Task 44a), as `pap_tree::Site` writes them: the
    /// built-in password managers' pages and the file's `sites`.
    sites: Vec<String>,
    /// The list couldn't be read: every app is hidden.
    all: bool,
}

impl Default for NeverShow {
    fn default() -> Self {
        NeverShow {
            ids: BUILT_IN_IDS.map(String::from).to_vec(),
            names: BUILT_IN_NAMES.map(String::from).to_vec(),
            // The person's own; the built-in ones are `pap_tree`'s.
            sites: Vec::new(),
            all: false,
        }
    }
}

impl NeverShow {
    /// The list from reading the file: missing is the built-in list; an
    /// error or a file not written correctly hides every app.
    pub fn from_read(read: std::io::Result<String>) -> NeverShow {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            bundle_ids: Vec<String>,
            app_names: Vec<String>,
            sites: Vec<String>,
        }
        let text = match read {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return NeverShow::default(),
            Err(_) => return NeverShow::everything(),
        };
        let Ok(raw) = toml::from_str::<Raw>(&text) else {
            return NeverShow::everything();
        };
        let mut me = NeverShow::default();
        me.ids
            .extend(raw.bundle_ids.into_iter().filter(|s| !s.trim().is_empty()));
        me.names
            .extend(raw.app_names.into_iter().filter(|s| !s.trim().is_empty()));
        // A site as the person wrote it (an address will do).
        me.sites.extend(
            raw.sites
                .iter()
                .filter_map(|s| pap_tree::Site::from_url(s.trim()))
                .map(|s| s.as_str().to_string()),
        );
        me
    }

    /// Whether `site` (as `pap_tree::Site` writes it) is never read. A
    /// list that couldn't be read hides every site.
    pub fn hides_site(&self, site: &str) -> bool {
        self.all || pap_tree::never_shown_builtin(site) || self.sites.iter().any(|s| s == site)
    }

    /// Hides every app (the list couldn't be read).
    pub fn everything() -> NeverShow {
        NeverShow {
            all: true,
            ..NeverShow::default()
        }
    }

    /// The ids on the list (the built-in ones first).
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// The list couldn't be read: every app counts as on it.
    pub fn hides_everything(&self) -> bool {
        self.all
    }

    /// Whether the app with id `id` (a `.desktop` id or an app id) is on
    /// the list: by id, or by name ("bitwarden", "1Password"), as the
    /// helper matches a window's app id.
    pub fn hides_id(&self, id: &str) -> bool {
        let lower = id.trim().to_lowercase();
        let id = lower.strip_suffix(".desktop").unwrap_or(&lower);
        self.all
            || (!id.is_empty()
                && (self.ids.iter().any(|b| b.eq_ignore_ascii_case(id)) || self.hides_name(id)))
    }

    /// Whether the app named `name` is on the list: the name, or the name
    /// then a space and more ("1Password 7").
    pub fn hides_name(&self, name: &str) -> bool {
        let lower = name.trim().trim_end_matches(".app").trim().to_lowercase();
        self.all
            || (!lower.is_empty()
                && self.names.iter().any(|a| {
                    let a = a.trim().to_lowercase();
                    !a.is_empty()
                        && (lower == a
                            || lower
                                .strip_prefix(&a)
                                .is_some_and(|rest| rest.starts_with(' ')))
                }))
    }

    /// Whether an app (its id when known, and its name) is on the list.
    pub fn hides_app(&self, id: Option<&str>, name: &str) -> bool {
        id.is_some_and(|id| self.hides_id(id)) || self.hides_name(name)
    }
}

/// Marks the dock's apps that are on the list (`never_show`): by their
/// `.desktop` id, their name, or any of their windows' app ids.
pub fn mark_dock(apps: &mut [DockApp], windows: &[Toplevel], list: &NeverShow) {
    for app in apps {
        let by_window = app.windows.iter().any(|id| {
            windows
                .iter()
                .any(|w| w.id == *id && list.hides_id(&w.app_id))
        });
        let hidden = by_window || list.hides_app(app.desktop_id.as_deref(), &app.name);
        app.never_show = hidden.then_some(true);
    }
}

/// A file's modification time and size, when it exists.
type Stamp = Option<(SystemTime, u64)>;

/// The names among `names` (apps using the camera or the microphone) that
/// are on the list, each once, in order.
pub fn never_show_names<'a>(
    names: impl IntoIterator<Item = &'a String>,
    list: &NeverShow,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if list.hides_app(Some(n), n) && !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// What the overview may ask agentd to sort: a brief for each window in
/// `views` (the overview's list) whose app is not on `list`, and the ids of
/// those kept back. A brief's title is the window's whole title, cleaned,
/// with its middle cut when long ([`sort_title`]): agentd judges it again
/// with its own never-show rules (private windows by their titles), and
/// browsers say a window is private at the end of its title.
pub fn sort_briefs(
    windows: &[Toplevel],
    views: &[WindowView],
    list: &NeverShow,
) -> (Vec<WindowBrief>, Vec<u64>) {
    let mut sent = Vec::new();
    let mut kept = Vec::new();
    for v in views {
        let id = u64::from(v.id);
        // A window whose record is gone sends nothing: its whole title
        // isn't known.
        let Some(window) = windows.iter().find(|w| w.id == v.id) else {
            kept.push(id);
            continue;
        };
        if list.hides_app(Some(&window.app_id), &v.app) {
            kept.push(id);
            continue;
        }
        sent.push(WindowBrief {
            id,
            app: v.app.clone(),
            title: sort_title(&window.title),
        });
    }
    (sent, kept)
}

/// The longest title the overview sends agentd (`services/overview.rs`).
pub const SORT_TITLE_MAX: usize = 200;

/// Characters (code points, as [`SORT_TITLE_MAX`] counts them) of a long
/// title's start and end that [`sort_title`] keeps: with the "…" between
/// them, under [`SORT_TITLE_MAX`], so nothing cuts the end afterwards.
const SORT_TITLE_HEAD: usize = 60;
const SORT_TITLE_TAIL: usize = 120;

/// The first graphemes of `graphemes` that fit in `room` characters.
fn fitting<'a>(graphemes: impl Iterator<Item = &'a str>, room: usize) -> Vec<&'a str> {
    let mut used = 0;
    let mut kept = Vec::new();
    for g in graphemes {
        used += g.chars().count();
        if used > room {
            break;
        }
        kept.push(g);
    }
    kept
}

/// A title made plain, its start and end kept and its middle cut ("…") when
/// it is long. Whole graphemes are kept, counted in characters, so a title
/// in Hindi, Thai, with accents written apart or with emoji keeps its end.
pub fn sort_title(title: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let plain = plain_text(title, usize::MAX);
    if plain.chars().count() <= SORT_TITLE_HEAD + SORT_TITLE_TAIL + 1 {
        return plain;
    }
    let head = fitting(plain.graphemes(true), SORT_TITLE_HEAD).concat();
    let mut tail = fitting(plain.graphemes(true).rev(), SORT_TITLE_TAIL);
    tail.reverse();
    format!("{}…{}", head.trim_end(), tail.concat())
}

/// `groups` with the kept-back windows `kept` at the end of "Other" (made
/// if needed).
pub fn kept_back_in_other(mut groups: Vec<WindowGroup>, kept: &[u64]) -> Vec<WindowGroup> {
    if kept.is_empty() {
        return groups;
    }
    match groups.iter_mut().find(|g| g.name == "Other") {
        Some(other) => {
            for id in kept {
                if !other.ids.contains(id) {
                    other.ids.push(*id);
                }
            }
        }
        None => groups.push(WindowGroup {
            name: "Other".into(),
            ids: kept.to_vec(),
        }),
    }
    groups
}

/// `~/.config/pikko/never-show.toml`, read again whenever it changes.
#[derive(Debug)]
pub struct NeverShowFile {
    path: Option<PathBuf>,
    cache: RefCell<Option<(Stamp, NeverShow)>>,
}

impl Default for NeverShowFile {
    /// The user's file (`$HOME`); with no `$HOME`, every app is hidden.
    fn default() -> Self {
        let path = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".config/pikko/never-show.toml"));
        NeverShowFile {
            path,
            cache: RefCell::new(None),
        }
    }
}

impl NeverShowFile {
    pub fn at(path: &Path) -> NeverShowFile {
        NeverShowFile {
            path: Some(path.to_owned()),
            cache: RefCell::new(None),
        }
    }

    /// The list now (the file is read again when its time or size changed).
    pub fn current(&self) -> NeverShow {
        let Some(path) = &self.path else {
            return NeverShow::everything();
        };
        let stamp = std::fs::metadata(path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        if let Some((s, list)) = &*self.cache.borrow()
            && *s == stamp
            && stamp.is_some()
        {
            return list.clone();
        }
        let list = match stamp {
            Some((_, len)) if len > MAX_FILE => NeverShow::everything(),
            _ => NeverShow::from_read(std::fs::read_to_string(path)),
        };
        *self.cache.borrow_mut() = Some((stamp, list.clone()));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    fn win(id: u32, app_id: &str) -> Toplevel {
        Toplevel {
            id,
            app_id: app_id.into(),
            title: "Vault - Private".into(),
            activated: false,
            minimised: false,
            maximised: false,
            fullscreen: false,
            outputs: Vec::new(),
        }
    }

    fn app(desktop_id: Option<&str>, name: &str, windows: Vec<u32>) -> DockApp {
        DockApp {
            desktop_id: desktop_id.map(String::from),
            name: name.into(),
            detail: None,
            windows,
            active_window: None,
            never_show: None,
        }
    }

    #[test]
    fn built_in_apps_are_hidden_by_id_and_name() {
        let l = NeverShow::default();
        assert!(l.hides_id("org.keepassxc.KeePassXC.desktop"));
        assert!(l.hides_id("ORG.KEEPASSXC.KEEPASSXC"));
        assert!(l.hides_name("1Password 7"));
        assert!(l.hides_name("Bitwarden"));
        assert!(!l.hides_name("1Passwordish"));
        assert!(!l.hides_id("org.gnome.Nautilus.desktop"));
        assert!(!l.hides_app(Some("firefox_firefox.desktop"), "Firefox"));
        assert!(!l.hides_id(""));
        assert!(!l.hides_name(""));
        // A window's app id that is the app's name, as the helper matches it.
        for id in [
            "bitwarden",
            "Bitwarden",
            "1Password",
            "keepassxc",
            "kwalletmanager.desktop",
        ] {
            assert!(l.hides_id(id), "{id}");
        }
        assert!(l.hides_id("org.gnome.Seahorse"));
        assert!(l.hides_id("com.onepassword.OnePassword.desktop"));
        assert!(l.hides_id("me.proton.Pass.desktop"));
        assert!(l.hides_app(Some("io.ente.auth.desktop"), "Ente Auth"));
        assert!(l.hides_name("Enpass"));
        assert!(!l.hides_id("bitwardenish"));
    }

    #[test]
    fn the_file_adds_to_the_list_and_a_bad_one_hides_everything() {
        let l = NeverShow::from_read(Ok(
            "bundle_ids = [\"org.pikkoos.CcPractice\"]\napp_names = [\"Vault\"]\ntitle_words = [\"x\"]".into(),
        ));
        assert!(l.hides_id("org.pikkoos.CcPractice"));
        assert!(l.hides_name("Vault"));
        assert!(l.hides_name("Secrets"), "the built-in list stays");
        assert_eq!(
            NeverShow::from_read(Err(Error::from(ErrorKind::NotFound))),
            NeverShow::default()
        );
        for bad in [
            NeverShow::from_read(Err(Error::from(ErrorKind::PermissionDenied))),
            NeverShow::from_read(Ok("bundle_ids = 3".into())),
        ] {
            assert!(bad.hides_app(Some("org.gnome.Nautilus.desktop"), "Files"));
        }
    }

    #[test]
    fn dock_items_are_marked_by_id_name_or_window() {
        let l = NeverShow::from_read(Ok("bundle_ids = [\"org.pikkoos.CcPractice\"]".into()));
        let windows = [
            win(3, "org.pikkoos.CcPractice"),
            win(5, "org.gnome.TextEditor"),
        ];
        let mut apps = [
            app(Some("org.gnome.Nautilus.desktop"), "Files", vec![]),
            app(Some("org.keepassxc.KeePassXC.desktop"), "KeePassXC", vec![]),
            app(None, "CcPractice", vec![3]),
            app(Some("org.gnome.TextEditor.desktop"), "Text Editor", vec![5]),
            app(None, "Secrets", vec![]),
        ];
        mark_dock(&mut apps, &windows, &l);
        let marked: Vec<Option<bool>> = apps.iter().map(|a| a.never_show).collect();
        assert_eq!(marked, [None, Some(true), Some(true), None, Some(true)]);
    }

    #[test]
    fn capture_apps_on_the_list_are_named_once() {
        let l = NeverShow::default();
        let camera = ["Firefox".to_owned(), "KeePassXC".to_owned()];
        let mic = [
            "KeePassXC".to_owned(),
            "Bitwarden".to_owned(),
            "Notes".to_owned(),
        ];
        assert_eq!(
            never_show_names(camera.iter().chain(&mic), &l),
            ["KeePassXC", "Bitwarden"]
        );
        assert!(never_show_names(&["Notes".to_owned()], &l).is_empty());
    }

    #[test]
    fn the_file_is_read_again_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("pikko-nevershow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("never-show.toml");
        let _ = std::fs::remove_file(&path);
        let f = NeverShowFile::at(&path);
        assert!(!f.current().hides_name("Vault"));
        std::fs::write(&path, "app_names = [\"Vault\"]").unwrap();
        assert!(f.current().hides_name("Vault"));
        std::fs::write(&path, "app_names = [\"Vault\", \"Safe box\"]").unwrap();
        assert!(f.current().hides_name("Safe box"));
        std::fs::write(&path, "nonsense = [").unwrap();
        assert!(f.current().hides_name("Files"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
