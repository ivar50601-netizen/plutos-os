//! The command line, fixed (5.3.2):
//! `pikko-app <calculator|notes|files|viewer|convert|hwcheck> [--place <home|recent|bin>] [FILE_OR_URI…]`.
//! `pikko-app <calculator|notes|files|viewer> [--place <home|recent|bin>] [FILE_OR_URI…]`,
//! `pikko-app settings [--page <id>]`,
//! `pikko-app calendar [FILE_OR_URI…]`,
//! and for sub-project 7: `pikko-app store [--detail <source>:<id>]`,
//! `pikko-app <office|photos|music|video> [FILE_OR_URI…]` (`docs`, `sheets` and
//! `slides` are aliases that run Office: see [`app_of`]) and
//! `pikko-app made <id>`. (`AppId::Camera` and `AppId::Browser` have no word
//! here: they are the separate `pikko-camera` and `pikko-browser` binaries'.)
//! Each app in its own folder (`desktop/apps/<name>`) runs as `pikko-app
//! <command>` (or an alias), from the generated registry, with its files and
//! addresses if its manifest has `targets`, the flags its manifest names
//! (`pikko-app clock --alarm <id>`), each once and read by its backend, and
//! nothing else.
//! Anything else is refused, and the process exits 2 before any toolkit starts.
//! The file and URI arguments are the user's own act (the OS or Files hands
//! them over); the host turns each into a token before any page sees it.

use pikko_app_bridge::{AppId, LEGACY_COMMANDS, SETTINGS_PAGES};
use pikko_appsrc::{AppRef, Source};
use plutos_app::registry::Entry;
use serde_json::Value;

use crate::apps::office::{Kind, alias_kind};
use crate::host_app::HostApp;

/// The place Files opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Home,
    Recent,
    Bin,
}

impl Place {
    pub fn name(self) -> &'static str {
        match self {
            Place::Home => "home",
            Place::Recent => "recent",
            Place::Bin => "bin",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub app: HostApp,
    pub place: Option<Place>,
    /// Settings: the page to open, one of [`SETTINGS_PAGES`].
    pub page: Option<&'static str>,
    /// Files or URIs, as given.
    pub targets: Vec<String>,
    /// `store --detail <source>:<id>`: the app whose page the store opens on.
    pub detail: Option<AppRef>,
    /// `made <id>`: which made app this window runs (`^[a-z0-9-]{3,40}$`).
    pub made: Option<String>,
    /// `docs`, `sheets` or `slides` (the old apps' words, now aliases for
    /// Office) without a file: the kind of blank file to start.
    pub new_kind: Option<Kind>,
    /// A framework app's flags (its manifest's `flags`), as its backend's
    /// `parse_launch` read them; `None` for an app that takes none.
    pub launch: Option<Value>,
    /// Whether any of those flags was given.
    pub flagged: bool,
}

const USAGE: &str = "usage: pikko-app <calculator|notes|files|viewer|convert|hwcheck> [--place <home|recent|bin>] [FILE_OR_URI…]\n       pikko-app store [--detail <apt|snap|flatpak>:<id>]\n       pikko-app <editor|office|docs|sheets|slides|photos|music|contacts|video> [FILE_OR_URI…]\n       pikko-app made <id>\n       pikko-app settings [--page <id>]\n       pikko-app calendar [FILE_OR_URI…]";

/// What `pikko-app` takes: the old apps' words, then one line for each app
/// in the registry.
pub fn usage() -> String {
    let mut s = USAGE.to_owned();
    for e in pikko_apps_registry::APPS {
        let files = if e.targets { " [FILE_OR_URI…]" } else { "" };
        let flags: String = e.flags.iter().map(|f| format!(" [{f}]")).collect();
        s.push_str(&format!("\n       pikko-app {}{flags}{files}", e.command));
    }
    s
}

/// The page folder and command-line word of an app.
pub fn app_name(app: AppId) -> &'static str {
    match app {
        AppId::Calculator => "calculator",
        AppId::Contacts => "contacts",
        AppId::Notes => "notes",
        AppId::Files => "files",
        AppId::Viewer => "viewer",
        AppId::Editor => "editor",
        AppId::Convert => "convert",
        AppId::HwCheck => "hwcheck",
        AppId::Store => "store",
        AppId::Docs => "docs",
        AppId::Sheets => "sheets",
        AppId::Slides => "slides",
        AppId::Photos => "photos",
        AppId::Music => "music",
        AppId::MadeApp => "made",
        AppId::Camera => "camera",
        AppId::Settings => "settings",
        AppId::Video => "video",
        AppId::Office => "office",
        AppId::Browser => "browser",
        AppId::Calendar => "calendar",
    }
}

/// The app a command-line word runs: one in the registry, by its command or
/// an alias, else one of the old apps (see [`legacy_app_of`]).
pub fn app_of(name: &str) -> Option<HostApp> {
    match pikko_apps_registry::find(name) {
        Some(entry) => Some(HostApp::Framework(entry)),
        None => legacy_app_of(name).map(HostApp::Legacy),
    }
}

/// The old app a command-line word runs. `docs`, `sheets` and `slides` are the
/// old apps' words: they run Office (existing shortcuts, pinned dock items and
/// MIME defaults call them), and the page folders of the same names are only
/// the editors Office's tabs host. Only the words in [`LEGACY_COMMANDS`] run
/// one, so apps-gen can keep the apps in their own folders off them.
pub fn legacy_app_of(name: &str) -> Option<AppId> {
    if !LEGACY_COMMANDS.contains(&name) {
        return None;
    }
    if alias_kind(name).is_some() {
        return Some(AppId::Office);
    }
    [
        AppId::Calculator,
        AppId::Contacts,
        AppId::Notes,
        AppId::Files,
        AppId::Viewer,
        AppId::Editor,
        AppId::Convert,
        AppId::HwCheck,
        AppId::Store,
        AppId::Office,
        AppId::Photos,
        AppId::Music,
        AppId::MadeApp,
        AppId::Settings,
        AppId::Calendar,
        AppId::Video,
    ]
    .into_iter()
    .find(|a| app_name(*a) == name)
}

/// `<source>:<id>`, the id checked by `AppRef::parse`.
fn detail_of(value: &str) -> Result<AppRef, String> {
    let (source, id) = value
        .split_once(':')
        .ok_or("--detail needs <source>:<id>")?;
    let source = match source {
        "apt" => Source::Apt,
        "snap" => Source::Snap,
        "flatpak" => Source::Flatpak,
        _ => return Err(format!("no source '{source}'")),
    };
    AppRef::parse(source, id).map_err(|e| e.to_string())
}

/// A made app's id: what the Pikko made-apps store allows, so it can never be a path.
fn valid_made_id(id: &str) -> bool {
    (3..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The Settings page `name` is the id of, if it is one.
pub fn page_of(name: &str) -> Option<&'static str> {
    SETTINGS_PAGES.into_iter().find(|p| *p == name)
}

fn place_of(name: &str) -> Option<Place> {
    [Place::Home, Place::Recent, Place::Bin]
        .into_iter()
        .find(|p| p.name() == name)
}

/// The apps with no `--place`: all but the first four.
fn is_sp7(app: HostApp) -> bool {
    !matches!(
        app.legacy(),
        Some(AppId::Calculator | AppId::Notes | AppId::Files | AppId::Viewer)
    )
}

impl Args {
    /// `args` without the program name.
    pub fn parse(args: &[String]) -> Result<Args, String> {
        let mut it = args.iter();
        let name = it.next().ok_or("no app named")?;
        let app = app_of(name).ok_or_else(|| format!("no app '{name}'"))?;
        let mut out = Args {
            app,
            place: None,
            page: None,
            targets: Vec::new(),
            detail: None,
            made: None,
            new_kind: None,
            launch: None,
            flagged: false,
        };
        // A framework app's flags, each once, for its backend to read.
        let mut flags: Vec<(String, String)> = Vec::new();
        while let Some(a) = it.next() {
            let (opt, inline) = match a.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (a.as_str(), None),
            };
            if opt == "--place" && !is_sp7(app) {
                let value = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .cloned()
                        .ok_or("--place needs home, recent or bin")?,
                };
                if out.place.is_some() {
                    return Err("--place given twice".into());
                }
                out.place = Some(place_of(&value).ok_or_else(|| format!("no place '{value}'"))?);
            } else if opt == "--detail" && app == AppId::Store {
                let value = match inline {
                    Some(v) => v,
                    None => it.next().cloned().ok_or("--detail needs <source>:<id>")?,
                };
                if out.detail.is_some() {
                    return Err("--detail given twice".into());
                }
                out.detail = Some(detail_of(&value)?);
            } else if let HostApp::Framework(entry) = app
                && entry.flag_words().any(|w| w == opt)
            {
                // A missing value is the backend's to refuse, as an empty one.
                let value = inline.or_else(|| it.next().cloned()).unwrap_or_default();
                if flags.iter().any(|(f, _)| f == opt) {
                    return Err(format!("{opt} given twice"));
                }
                flags.push((opt.to_owned(), value));
            } else if opt == "--page" {
                if app != AppId::Settings {
                    return Err("--page is only for settings".into());
                }
                let value = match inline {
                    Some(v) => v,
                    None => it.next().cloned().ok_or("--page needs a page id")?,
                };
                if out.page.is_some() {
                    return Err("--page given twice".into());
                }
                out.page = Some(page_of(&value).ok_or_else(|| format!("no page '{value}'"))?);
            } else if a.starts_with('-') {
                return Err(format!("unknown argument '{a}'"));
            } else if a.is_empty() || a.contains('\0') {
                return Err("empty file or address".into());
            } else if app == AppId::Store {
                return Err("the store takes only --detail".into());
            } else if app == AppId::MadeApp {
                if out.made.is_some() || !valid_made_id(a) {
                    return Err("made needs exactly one app id".into());
                }
                out.made = Some(a.clone());
            } else {
                out.targets.push(a.clone());
            }
        }
        if app == AppId::MadeApp && out.made.is_none() {
            return Err("made needs an app id".into());
        }
        if app == AppId::Office && out.targets.is_empty() {
            out.new_kind = alias_kind(name);
        }
        if app == AppId::Settings && !out.targets.is_empty() {
            return Err(format!("{name} takes no files"));
        }
        if let HostApp::Framework(entry) = app
            && !entry.targets
            && !out.targets.is_empty()
        {
            return Err(format!("{} takes no files", entry.command));
        }
        if let HostApp::Framework(Entry {
            launch: Some(parse),
            ..
        }) = app
        {
            out.flagged = !flags.is_empty();
            out.launch = Some(parse(&flags)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Args, String> {
        Args::parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_four_apps() {
        for (word, app) in [
            ("calculator", AppId::Calculator),
            ("notes", AppId::Notes),
            ("files", AppId::Files),
            ("viewer", AppId::Viewer),
        ] {
            let a = p(&[word]).unwrap();
            assert_eq!(a.app, app);
            assert_eq!(a.place, None);
            assert!(a.targets.is_empty());
        }
    }

    #[test]
    fn office_and_the_old_words_that_run_it() {
        let a = p(&["office"]).unwrap();
        assert_eq!((a.app, a.new_kind), (AppId::Office.into(), None));
        for (word, kind) in [
            ("docs", Kind::Doc),
            ("sheets", Kind::Sheet),
            ("slides", Kind::Slides),
        ] {
            // The alias runs Office, and with no file starts a blank one of its kind.
            let a = p(&[word]).unwrap();
            assert_eq!(
                (a.app, a.new_kind),
                (AppId::Office.into(), Some(kind)),
                "{word}"
            );
            // With a file, the file decides.
            let a = p(&[word, "/home/u/x.pikkosheet"]).unwrap();
            assert_eq!((a.app, a.new_kind), (AppId::Office.into(), None), "{word}");
            assert_eq!(a.targets, ["/home/u/x.pikkosheet"]);
        }
        // The editors are not apps of their own any more, and Office takes no --place or --page.
        assert_eq!(app_of("docs"), Some(AppId::Office.into()));
        assert!(p(&["office", "--place", "home"]).is_err());
        assert!(p(&["docs", "--page", "wifi"]).is_err());
        assert_eq!(app_name(AppId::Office), "office");
        assert_eq!(AppId::Office.app_id(), "org.pikkoos.Office");
    }

    #[test]
    fn clock_takes_an_alarms_number_and_nothing_else() {
        // Clock is in its own folder: its backend reads the flag its manifest names.
        let a = p(&["clock"]).unwrap();
        assert_eq!(a.app.app_id(), "org.pikkoos.Clock");
        assert_eq!(
            (a.launch, a.flagged),
            (Some(serde_json::json!({ "alarm": null })), false)
        );
        for words in [&["clock", "--alarm", "12"][..], &["clock", "--alarm=12"]] {
            let a = p(words).unwrap();
            assert_eq!(
                (a.launch, a.flagged),
                (Some(serde_json::json!({ "alarm": 12 })), true),
                "{words:?}"
            );
        }
        assert_eq!(
            p(&["clock", "--alarm", "Yoga"]).unwrap_err(),
            "--alarm needs a number"
        );
        assert_eq!(
            p(&["clock", "--alarm", "1", "--alarm", "2"]).unwrap_err(),
            "--alarm given twice"
        );
        assert_eq!(
            p(&["clock", "/tmp/a.txt"]).unwrap_err(),
            "clock takes no files"
        );
        assert!(
            usage().contains("\n       pikko-app clock [--alarm <id>]"),
            "{}",
            usage()
        );
        for bad in [
            &["clock", "--alarm"][..],
            &["clock", "--alarm", ""],
            &["clock", "--alarm="],
            &["clock", "--alarm", "+7"],
            &["clock", "--alarm", "-7"],
            &["clock", "--alarm", " 7"],
            &["clock", "--alarm", "7:00"],
            &["clock", "--alarm", "Yoga"],
            &["clock", "--alarm", "٧"],
            &["clock", "--alarm", "4294967296"],
            &["clock", "--alarm", "1", "--alarm", "2"],
            &["clock", "--alarm", "1", "/tmp/a.txt"],
            &["clock", "/tmp/a.txt"],
            &["clock", "--place", "home"],
            &["clock", "--page", "wifi"],
            &["notes", "--alarm", "1"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn calendar_takes_files() {
        assert_eq!(p(&["calendar"]).unwrap().app, AppId::Calendar);
        let a = p(&["calendar", "file:///home/u/a.ics", "b.ics"]).unwrap();
        assert_eq!(a.targets, ["file:///home/u/a.ics", "b.ics"]);
        assert!(p(&["calendar", "--place", "home"]).is_err());
        assert!(p(&["calendar", "--alarm", "1"]).is_err());
    }

    #[test]
    fn contacts_takes_files_and_no_options() {
        assert_eq!(p(&["contacts"]).unwrap().app, AppId::Contacts);
        let a = p(&["contacts", "file:///home/u/people.vcf"]).unwrap();
        assert_eq!(a.targets, ["file:///home/u/people.vcf"]);
        for bad in [
            &["contacts", "--place", "home"][..],
            &["contacts", "--page", "wifi"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn nothing_else_is_an_app() {
        for bad in [
            &[][..],
            &["evil"][..],
            &["Calculator"][..],
            &["calculator "][..],
            &[""][..],
            &["--place", "home"][..],
            &["-e", "ls"][..],
            &["terminal"][..],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn place_and_files() {
        let a = p(&["files", "--place", "recent"]).unwrap();
        assert_eq!(a.place, Some(Place::Recent));
        let a = p(&[
            "files",
            "--place=bin",
            "/tmp/a.txt",
            "file:///tmp/b",
            "https://x/y",
        ])
        .unwrap();
        assert_eq!(a.place, Some(Place::Bin));
        assert_eq!(a.targets, ["/tmp/a.txt", "file:///tmp/b", "https://x/y"]);
        assert_eq!(p(&["viewer", "x.pdf"]).unwrap().targets, ["x.pdf"]);
        let a = p(&["editor", "a.txt", "b.txt"]).unwrap();
        assert_eq!((a.app, a.targets.len()), (AppId::Editor.into(), 2));
        let a = p(&["video", "/home/ann/film.webm"]).unwrap();
        assert_eq!(a.app, AppId::Video);
        assert_eq!(a.targets, ["/home/ann/film.webm"]);
    }

    #[test]
    fn bad_places_and_options_are_refused() {
        for bad in [
            &["files", "--place"][..],
            &["files", "--place", "desktop"][..],
            &["files", "--place="][..],
            &["files", "--place", "home", "--place", "bin"][..],
            &["files", "--command=ls"][..],
            &["files", "-e", "ls"][..],
            &["files", "--"][..],
            &["files", ""][..],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_old_word_runs_an_old_app() {
        for word in LEGACY_COMMANDS {
            assert!(legacy_app_of(word).is_some(), "{word}");
        }
    }

    #[test]
    fn framework_commands_are_new_words() {
        assert!(!pikko_apps_registry::APPS.is_empty());
        for e in pikko_apps_registry::APPS {
            for word in std::iter::once(e.command).chain(e.aliases.iter().copied()) {
                assert_eq!(legacy_app_of(word), None, "{word} is an old app's word");
                let a = p(&[word]).unwrap();
                assert_eq!(a.app.app_id(), e.id, "{word}");
                assert!(
                    usage().contains(&format!("pikko-app {}", e.command)),
                    "{}",
                    usage()
                );
            }
            // An app that opens nothing takes no files.
            if !e.targets {
                assert_eq!(
                    p(&[e.command, "/tmp/a.txt"]).unwrap_err(),
                    format!("{} takes no files", e.command)
                );
            }
            for bad in ["--place", "--page", "--detail", "--alarm"] {
                assert!(p(&[e.command, bad, "x"]).is_err(), "{} {bad}", e.command);
            }
            // Only an app with flags has them read, and then always.
            assert_eq!(e.flags.is_empty(), e.launch.is_none(), "{}", e.command);
            assert_eq!(
                p(&[e.command]).unwrap().launch.is_some(),
                e.launch.is_some(),
                "{}",
                e.command
            );
        }
    }
}
