//! The apps' rights as the shell keeps and pushes them (Task 24).

use std::path::PathBuf;

use pikko_shell_core::nevershow::NeverShow;
use pikko_shell_core::pap_rights::{
    AdminOp, BUILTIN_APPS, DAMAGED, FIRST_USE_YES, GrantUntil, MAX_SITES_BYTES, NEVER_READABLE,
    NEVER_SHOWN, Rights, RightsFile, RightsTable, SITE_READERS, SITES_CHUNK_BYTES, SavedSite,
    chunks, defaults_for, load, parse, save, to_toml,
};

const MAIL: &str = "org.example.Mail";
const CONTACTS: &str = "org.pikkoos.Contacts";
const EDITOR: &str = "org.pikkoos.Editor";
const KEEPASS: &str = "org.keepassxc.KeePassXC";

/// A fresh folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pikko-pap-rights-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn table(saved: RightsFile) -> RightsTable {
    RightsTable::new(saved, NeverShow::default())
}

fn set(app: &str, rights: u8, flags: u32) -> AdminOp {
    AdminOp::Set {
        app_id: app.into(),
        rights,
        flags,
    }
}

#[test]
fn builtin_defaults_match_spec_table() {
    // see on, see text on, act on (asks first by tier), pixels off, teach on.
    // Contacts and the Text editor wait for the person's answer, as an app
    // from outside does.
    let want = |id: &str| match id {
        CONTACTS | EDITOR => Rights::TEACH,
        _ => Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH,
    };
    for id in BUILTIN_APPS {
        assert_eq!(defaults_for(id, true), want(id), "{id}");
    }
    let mut t = table(RightsFile::default());
    let ops = t.sync();
    for id in BUILTIN_APPS {
        assert!(ops.contains(&set(id, want(id).bits(), 0)), "{id}: {ops:?}");
    }
    // A yes gives it the rest, for this session.
    t.grant(CONTACTS, FIRST_USE_YES, GrantUntil::Session);
    assert_eq!(t.sync(), vec![set(CONTACTS, FIRST_USE_YES.bits(), 0)]);
    t.end_session();
    assert_eq!(t.sync(), vec![set(CONTACTS, Rights::TEACH.bits(), 0)]);
}

#[test]
fn builtin_list_matches_the_desktop_entries() {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/../apps/data");
    let mut found: Vec<String> = std::fs::read_dir(data)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let id = name.strip_suffix(".desktop")?.to_string();
            let text = std::fs::read_to_string(e.path()).ok()?;
            text.lines()
                .any(|l| l.trim() == "X-Pikko-Builtin=true")
                .then_some(id)
        })
        .collect();
    found.sort();
    let mut list: Vec<String> = BUILTIN_APPS.iter().map(|s| s.to_string()).collect();
    list.sort();
    assert_eq!(list, found);
}

#[test]
fn other_app_defaults_are_teach_only_until_asked() {
    assert_eq!(defaults_for(MAIL, false), Rights::TEACH);
    let mut t = table(RightsFile::default());
    let ops = t.sync();
    assert!(
        !ops.iter()
            .any(|op| matches!(op, AdminOp::Set { app_id, .. } if app_id == MAIL)),
        "nothing for it until the person answers: {ops:?}"
    );
}

#[test]
fn damaged_file_fails_closed() {
    for text in [
        "[apps.\"org.example.Mail\"]\nsee = \"yes\"\n",
        "[apps.\"org.example.Mail\"]\nsea = true\n",
        "[other]\nx = 1\n",
        "not toml [",
        "[apps.\"two words\"]\nsee = true\n",
    ] {
        let f = parse(text);
        assert!(f.damaged, "{text}");
        assert!(f.apps.is_empty(), "{text}");
    }
    let dir = folder("damaged");
    let path = dir.join("pap-rights.toml");
    std::fs::write(&path, "[apps.\"org.example.Mail\"]\nsee = maybe\n").unwrap();
    let f = load(&path);
    assert!(f.damaged);
    let mut t = table(f.clone());
    let wanted = t.wanted();
    // Only the built-in apps' defaults, and the never-show apps.
    assert!(!wanted.contains_key(MAIL));
    assert_eq!(wanted.get(KEEPASS), Some(&(0, NEVER_READABLE)));
    // Always counts for this session only: the file isn't written over.
    assert_eq!(
        t.grant(MAIL, Rights::SEE | Rights::SEE_TEXT, GrantUntil::Always),
        None
    );
    assert_eq!(t.set_rights(MAIL, Rights::SEE), Err(DAMAGED));
    assert!(save(&path, &f).is_err());
    assert!(
        std::fs::read_to_string(&path).unwrap().contains("maybe"),
        "untouched"
    );
    // A missing file is no choices, not damaged; a folder in its place is.
    assert_eq!(load(&dir.join("none.toml")), RightsFile::default());
    assert!(load(&dir).damaged);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn never_show_app_cannot_be_granted() {
    let mut saved = RightsFile::default();
    saved.apps.insert(KEEPASS.into(), Rights::ALL);
    let mut t = table(saved);
    assert_eq!(t.wanted().get(KEEPASS), Some(&(0, NEVER_READABLE)));
    assert_eq!(t.grant(KEEPASS, Rights::ALL, GrantUntil::Always), None);
    assert_eq!(t.set_rights(KEEPASS, Rights::ALL), Err(NEVER_SHOWN));
    let ops = t.sync();
    assert!(ops.contains(&set(KEEPASS, 0, NEVER_READABLE)), "{ops:?}");
    assert!(
        !ops.iter()
            .any(|op| matches!(op, AdminOp::Set { app_id, rights, .. } if app_id == KEEPASS && *rights != 0)),
        "{ops:?}"
    );
    // One the person added to never-show.toml, any capitals.
    let list = NeverShow::from_read(Ok("bundle_ids = [\"org.example.mail\"]\n".into()));
    let mut t = RightsTable::new(RightsFile::default(), list);
    assert_eq!(t.grant(MAIL, Rights::ALL, GrantUntil::Session), None);
    // Sent as the list writes it; the app itself never gets an entry.
    assert_eq!(
        t.wanted().get("org.example.mail"),
        Some(&(0, NEVER_READABLE))
    );
    assert!(!t.wanted().contains_key(MAIL));
    // A never-show list that can't be read: no app but a built-in one.
    let mut t = RightsTable::new(RightsFile::default(), NeverShow::everything());
    t.grant(MAIL, Rights::ALL, GrantUntil::Session);
    assert!(!t.wanted().contains_key(MAIL));
}

#[test]
fn never_show_reaches_an_app_that_asks_first() {
    // Contacts and the Text editor are built in but ask first: a never-show
    // choice about one must reach the compositor, and a saved yes must not
    // outlive it.
    for app in [CONTACTS, EDITOR] {
        let mut saved = RightsFile::default();
        saved.apps.insert(app.into(), FIRST_USE_YES);
        let list = NeverShow::from_read(Ok(format!("bundle_ids = [\"{app}\"]\n")));
        let mut t = RightsTable::new(saved.clone(), list);
        assert_eq!(t.wanted().get(app), Some(&(0, NEVER_READABLE)), "{app}");
        assert_eq!(t.grant(app, FIRST_USE_YES, GrantUntil::Session), None);
        assert_eq!(t.set_rights(app, FIRST_USE_YES), Err(NEVER_SHOWN));
        let ops = t.sync();
        assert!(ops.contains(&set(app, 0, NEVER_READABLE)), "{ops:?}");
        // A never-show list that can't be read: its saved yes goes too.
        let t = RightsTable::new(saved, NeverShow::everything());
        assert_eq!(t.wanted().get(app), Some(&(0, NEVER_READABLE)), "{app}");
        // The built-in apps that don't ask first keep their defaults.
        let notes = "org.pikkoos.Notes";
        assert!(BUILTIN_APPS.contains(&notes));
        assert_eq!(
            t.wanted().get(notes),
            Some(&(defaults_for(notes, true).bits(), 0))
        );
    }
}

#[test]
fn session_grant_ends_with_session() {
    let mut t = table(RightsFile::default());
    t.sync();
    let yes = Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH;
    assert_eq!(
        t.grant(MAIL, yes, GrantUntil::Session),
        None,
        "nothing saved"
    );
    assert_eq!(t.sync(), vec![set(MAIL, yes.bits(), 0)]);
    assert_eq!(t.sync(), vec![], "told once");
    t.end_session();
    assert_eq!(
        t.sync(),
        vec![AdminOp::Clear {
            app_id: MAIL.into()
        }]
    );
    // A built-in app goes back to its defaults, not to nothing.
    t.grant("org.pikkoos.Notes", Rights::TEACH, GrantUntil::Session);
    assert_eq!(t.sync(), vec![set("org.pikkoos.Notes", 16, 0)]);
    t.end_session();
    assert_eq!(t.sync(), vec![set("org.pikkoos.Notes", yes.bits(), 0)]);
}

#[test]
fn always_grant_is_saved() {
    let dir = folder("always");
    let path = dir.join("pikko").join("pap-rights.toml");
    let mut kept = RightsFile::default();
    kept.apps
        .insert("org.example.Other".into(), Rights::SEE | Rights::TEACH);
    save(&path, &kept).unwrap();
    let mut t = table(load(&path));
    let yes = Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH;
    let file = t
        .grant(MAIL, yes, GrantUntil::Always)
        .expect("a file to save");
    save(&path, &file).unwrap();
    t.set_saved(load(&path));
    // It holds this app and keeps the other.
    let back = load(&path);
    assert!(!back.damaged);
    assert_eq!(back.apps.get(MAIL), Some(&yes));
    assert_eq!(
        back.apps.get("org.example.Other"),
        Some(&(Rights::SEE | Rights::TEACH))
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[apps.\"org.example.Mail\"]"), "{text}");
    assert!(text.contains("see_text = true"), "{text}");
    assert_eq!(text, to_toml(&back));
    // It outlives the session.
    t.sync();
    t.end_session();
    assert_eq!(t.sync(), vec![], "still granted");
    assert_eq!(t.wanted().get(MAIL), Some(&(yes.bits(), 0)));
    // Written whole: nothing else is left in the folder.
    let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    assert_eq!(names, vec!["pap-rights.toml".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_changes_go_to_the_file() {
    let mut t = table(RightsFile::default());
    t.grant(MAIL, Rights::ALL, GrantUntil::Session);
    let file = t.set_rights(MAIL, Rights::SEE).expect("a file");
    assert_eq!(file.apps.get(MAIL), Some(&Rights::SEE));
    t.set_saved(file);
    // The setting wins over the session's grant.
    assert_eq!(t.wanted().get(MAIL), Some(&(Rights::SEE.bits(), 0)));
    assert!(t.set_rights("", Rights::SEE).is_err());
}

#[test]
fn only_settings_own_unit_may_set_rights() {
    use pikko_shell_core::pap_rights::settings_scope;
    let at =
        |unit: &str| format!("0::/user.slice/user-1000.slice/user@1000.service/app.slice/{unit}\n");
    assert!(settings_scope(&at(
        "app-pikko-org.pikkoos.Settings@1a2b3c4d.service"
    )));
    assert!(settings_scope(&at("app-org.pikkoos.Settings@9f.service")));
    for other in [
        "app-pikko-org.pikkoos.Notes@1a2b3c4d.service",
        "app-pikko-org.pikkoos.Settings.service",
        "app-pikko-org.pikkoos.SettingsX@1a.service",
        "app-pikko-evil.org.pikkoos.Settings@1a.service",
        "app-pikko-org.pikkoos.Settings@1a.scope",
        "session-3.scope",
    ] {
        assert!(!settings_scope(&at(other)), "{other}");
    }
}

#[test]
fn only_the_app_stores_own_unit_may_open_apps() {
    use pikko_shell_core::pap_rights::{STORE_APP, app_scope};
    let at = |path: &str| format!("0::/user.slice/user@1000.service/app.slice/{path}\n");
    assert!(app_scope(
        &at("app-pikko-org.pikkoos.AppStore@1a2b3c4d.service"),
        STORE_APP
    ));
    for other in [
        // Other apps of pikko-app: a built-in one, a made one, an outside one.
        "app-pikko-org.pikkoos.Notes@1a.service",
        "app-pikko-org.pikkoos.Settings@1a.service",
        "app-pikko-org.pikkoos.Made.tip@1a.service",
        "app-pikko-org.example.AppStore@1a.service",
        // A Flatpak, its bus proxy and a snap, whatever they call themselves.
        "app-flatpak-org.pikkoos.AppStore-1234.scope",
        "snap.store.org.pikkoos.AppStore-1a.scope",
        "session-3.scope",
    ] {
        assert!(!app_scope(&at(other), STORE_APP), "{other}");
    }
}

// ---- Task 25: the looking dot ----------------------------------------------

#[test]
fn stop_reading_takes_see_away_for_the_session_only() {
    let mut saved = RightsFile::default();
    let yes = Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH;
    saved.apps.insert(MAIL.into(), yes);
    let mut t = table(saved.clone());
    t.sync();
    assert!(t.stop_reading(MAIL));
    // See goes, and with it see text, act and pixels: teach stays. The
    // compositor is told at once (it takes the app's scenes away).
    assert_eq!(t.sync(), vec![set(MAIL, Rights::TEACH.bits(), 0)]);
    assert_eq!(t.saved(), &saved, "nothing is saved");
    assert!(!t.stop_reading(MAIL), "nothing more to take");
    // A built-in app too.
    assert!(t.stop_reading("org.pikkoos.Notes"));
    assert_eq!(t.sync(), vec![set("org.pikkoos.Notes", 16, 0)]);
    // The session's end gives back what was saved and the defaults.
    t.end_session();
    let ops = t.sync();
    assert!(ops.contains(&set(MAIL, yes.bits(), 0)), "{ops:?}");
    assert!(
        ops.contains(&set("org.pikkoos.Notes", yes.bits(), 0)),
        "{ops:?}"
    );
    // Never-show apps and bad ids: nothing to take.
    assert!(!t.stop_reading(KEEPASS));
    assert!(!t.stop_reading(""));
    assert!(!t.stop_reading("an app"));
    assert_eq!(t.sync(), vec![]);
}

#[test]
fn the_looking_dot_lists_apps_once_by_plain_names() {
    use pikko_shell_core::pap_rights::{MAX_READING, ReadingApp, reading_list};
    let list = reading_list(
        [
            (MAIL, "Mail\u{202e}"),
            (MAIL, "Mail again"),
            ("org.example.Blank", "  "),
            (KEEPASS, "KeePassXC"),
            ("org.example.Locked", "1Password"),
            ("", "Nothing"),
            ("an app", "Spaces"),
        ],
        &NeverShow::default(),
    );
    assert_eq!(
        list,
        vec![
            ReadingApp {
                app_id: MAIL.into(),
                name: "Mail".into(),
                site: None,
            },
            ReadingApp {
                app_id: "org.example.Blank".into(),
                name: "Blank".into(),
                site: None,
            },
        ]
    );
    let many: Vec<(String, String)> = (0..40)
        .map(|i| (format!("org.example.App{i}"), format!("App {i}")))
        .collect();
    let list = reading_list(
        many.iter().map(|(a, b)| (a.as_str(), b.as_str())),
        &NeverShow::default(),
    );
    assert_eq!(list.len(), MAX_READING);
    // A never-show list that can't be read shows none.
    assert!(reading_list([(MAIL, "Mail")], &NeverShow::everything()).is_empty());
}

// ---- Task 25, fix round 1 ---------------------------------------------------

#[test]
fn settings_waits_while_a_screen_session_runs() {
    use pikko_shell_core::pap_rights::STOP_FIRST;
    let mut t = table(RightsFile::default());
    t.set_running(true);
    assert!(t.running());
    assert_eq!(t.set_rights(MAIL, Rights::ALL), Err(STOP_FIRST));
    // The session's end lets Settings change them again.
    t.end_session();
    assert!(!t.running());
    assert!(t.set_rights(MAIL, Rights::SEE).is_ok());
}

#[test]
fn stop_reading_an_app_with_no_answer_leaves_its_default_teach() {
    let mut t = table(RightsFile::default());
    t.sync();
    assert!(t.stop_reading("org.example.New"));
    // As agentd has it: teach, the default of an app with no answer.
    assert_eq!(
        t.sync(),
        vec![set("org.example.New", Rights::TEACH.bits(), 0)]
    );
    assert!(!t.stop_reading("org.example.New"), "nothing more to take");
}

#[test]
fn a_shell_that_meets_agentd_mid_session_keeps_settings_locked() {
    use pikko_shell_core::pap_rights::STOP_FIRST;
    // The shell started (again) while a screen session runs: agentd's status
    // says so, and Settings waits until agentd says it ended.
    let mut t = table(RightsFile::default());
    t.agent_up(true);
    assert!(t.running());
    assert_eq!(t.set_rights(MAIL, Rights::ALL), Err(STOP_FIRST));
    t.end_session();
    assert!(t.set_rights(MAIL, Rights::SEE).is_ok());
    // No session: nothing waits.
    let mut t = table(RightsFile::default());
    t.agent_up(false);
    assert!(!t.running());
}

// ---- Task 44a: rights per site ----------------------------------------------

const FIREFOX: &str = "firefox";
const MAIL_SITE: &str = "https://mail.example.com";

#[test]
fn a_site_always_is_saved_under_sites_with_its_browser() {
    let dir = folder("site-always");
    let path = dir.join("pap-rights.toml");
    let mut t = table(RightsFile::default());
    let yes = Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH;
    // This time: for the session only, never to the compositor.
    assert_eq!(
        t.grant_site(MAIL_SITE, FIREFOX, yes, GrantUntil::Session),
        None
    );
    assert_eq!(t.site_rights(MAIL_SITE), Some(yes));
    // No app's rights change: only the list Plutos Browser is told of
    // (Task 45h) names the site.
    assert!(t.sync().iter().all(|op| match op {
        AdminOp::Sites { app_id, .. } => app_id == BROWSER,
        op => !format!("{op:?}").contains("mail.example.com"),
    }));
    t.end_session();
    assert_eq!(t.site_rights(MAIL_SITE), None, "asked again next session");
    // Always: saved, with the browser it was allowed in.
    let file = t
        .grant_site(MAIL_SITE, FIREFOX, yes, GrantUntil::Always)
        .expect("a file to save");
    save(&path, &file).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("[sites.\"https://mail.example.com\"]"),
        "{text}"
    );
    assert!(text.contains("browser = \"firefox\""), "{text}");
    let back = load(&path);
    assert!(!back.damaged);
    assert_eq!(back.sites[MAIL_SITE].rights, yes);
    assert_eq!(back.sites[MAIL_SITE].browser.as_deref(), Some(FIREFOX));
    // A file with apps only is written as before.
    assert!(!to_toml(&RightsFile::default()).contains("sites"));
}

#[test]
fn a_site_grant_covers_that_site_alone() {
    let mut t = table(RightsFile::default());
    t.grant_site(MAIL_SITE, FIREFOX, Rights::SEE, GrantUntil::Session);
    for other in [
        "https://example.com",
        "https://www.mail.example.com",
        "https://mail.example.com:8443",
    ] {
        assert_eq!(t.site_rights(other), None, "{other}");
    }
    // Something that isn't a site in its one form is never taken.
    for bad in [
        "mail.example.com",
        "https://Mail.example.com",
        "http://example.com",
    ] {
        assert_eq!(
            t.grant_site(bad, FIREFOX, Rights::SEE, GrantUntil::Always),
            None
        );
        assert_eq!(t.site_rights(bad), None, "{bad}");
    }
    // A site not written as one in the file: damaged, nothing counts.
    let f = parse("[sites.\"https://Example.com/\"]\nsee = true\n");
    assert!(f.damaged);
}

#[test]
fn a_never_show_site_cannot_be_granted() {
    let vault = "https://vault.bitwarden.com";
    let mut t = table(RightsFile::default());
    assert_eq!(
        t.grant_site(vault, FIREFOX, Rights::ALL, GrantUntil::Always),
        None
    );
    assert_eq!(t.site_rights(vault), Some(Rights::NONE));
    assert_eq!(
        t.set_site_rights(vault, Rights::ALL),
        Err(pikko_shell_core::pap_rights::NEVER_SHOWN_SITE)
    );
    // The person's own, from never-show.toml, written as an address.
    let ns = NeverShow::from_read(Ok(
        "sites = [\"https://intranet.example.com/login\"]\n".into()
    ));
    assert!(ns.hides_site("https://intranet.example.com"));
    assert!(ns.hides_site(vault));
    // A list that can't be read hides every site.
    assert!(NeverShow::everything().hides_site(MAIL_SITE));
}

#[test]
fn settings_changes_a_site_through_the_shell_alone() {
    let mut saved = RightsFile::default();
    saved.sites.insert(
        MAIL_SITE.into(),
        pikko_shell_core::pap_rights::SavedSite {
            rights: Rights::SEE,
            browser: Some(FIREFOX.into()),
        },
    );
    let mut t = table(saved);
    let file = t
        .set_site_rights(MAIL_SITE, Rights::SEE | Rights::SEE_TEXT)
        .unwrap();
    assert_eq!(file.sites[MAIL_SITE].rights, Rights::SEE | Rights::SEE_TEXT);
    assert_eq!(
        file.sites[MAIL_SITE].browser.as_deref(),
        Some(FIREFOX),
        "kept"
    );
    // Not while a screen session runs, and never on a damaged file.
    t.set_running(true);
    assert_eq!(
        t.set_site_rights(MAIL_SITE, Rights::ALL),
        Err(pikko_shell_core::pap_rights::STOP_FIRST)
    );
    let mut d = table(parse("not toml ["));
    assert_eq!(d.set_site_rights(MAIL_SITE, Rights::SEE), Err(DAMAGED));
}

#[test]
fn the_looking_dot_names_any_site_a_site_can_be() {
    use pikko_shell_core::pap_rights::reading_list_with_sites;
    let list = reading_list_with_sites(
        [
            ("firefox", "Firefox", Some("bücher.de")),
            ("chromium", "Chromium", Some("localhost:8080")),
            ("org.gnome.Epiphany", "Web", Some("xn--pple-43d.com")),
            ("brave-browser", "Brave", Some("mail.example.com/inbox?x")),
            ("vivaldi-stable", "Vivaldi", Some("a b")),
        ],
        &NeverShow::default(),
    );
    let sites: Vec<Option<&str>> = list.iter().map(|a| a.site.as_deref()).collect();
    assert_eq!(
        sites,
        vec![
            Some("bücher.de"),
            Some("localhost:8080"),
            Some("xn--pple-43d.com"),
            None,
            None
        ]
    );
}

#[test]
fn the_looking_dot_takes_a_site_shown_as_xn() {
    // agentd names a site in another script as `xn--` to a person who
    // doesn't read it (KB ADR-0042): the dot takes that form too, and shows
    // a site as the session's scripts would, whichever form came.
    use pikko_shell_core::pap_rights::reading_list_with_sites;
    let look_alike = pap_tree::Site::from_url("https://аррӏе.com/").unwrap();
    let ascii = look_alike.ascii_host().to_string();
    let list = reading_list_with_sites(
        [
            ("firefox", "Firefox", Some(ascii.as_str())),
            ("chromium", "Chromium", Some("аррӏе.com")),
        ],
        &NeverShow::default(),
    );
    let sites: Vec<Option<String>> = list.iter().map(|a| a.site.clone()).collect();
    let shown = Some(look_alike.shown_host());
    assert_eq!(sites, vec![shown.clone(), shown]);
}

// ---- Task 45h: the sites Plutos Browser may read ----------------------------

const BROWSER: &str = "org.pikkoos.Browser";

/// The list a `Sites` op for `app` in `ops` makes, from its chunks.
fn told(ops: &[AdminOp], app: &str) -> Option<Vec<String>> {
    ops.iter().find_map(|op| match op {
        AdminOp::Sites { app_id, chunks } if app_id == app => Some(rebuild(chunks)),
        _ => None,
    })
}

/// The list `chunks` make (what the browser's `SiteList` does), checking
/// their flags on the way.
fn rebuild(chunks: &[(Vec<u8>, u32)]) -> Vec<String> {
    assert!(!chunks.is_empty(), "a list is at least one chunk");
    let n = chunks.len();
    let mut out = Vec::new();
    for (i, (bytes, flags)) in chunks.iter().enumerate() {
        assert_eq!(flags & 1 != 0, i == 0, "first only on the first chunk");
        assert_eq!(flags & 2 != 0, i + 1 == n, "last only on the last chunk");
        assert!(bytes.len() <= SITES_CHUNK_BYTES, "{} bytes", bytes.len());
        out.extend(
            bytes
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8(s.to_vec()).unwrap()),
        );
    }
    out
}

fn site_list(t: &RightsTable, app: &str) -> Vec<String> {
    t.sites_for(app)
        .iter()
        .map(|s| s.as_str().to_string())
        .collect()
}

fn saved_site(rights: Rights) -> SavedSite {
    SavedSite {
        rights,
        browser: Some(FIREFOX.into()),
    }
}

#[test]
fn only_plutos_browser_reads_sites() {
    assert_eq!(SITE_READERS, &[BROWSER]);
}

#[test]
fn sites_for_lists_sites_with_see_saved_and_this_sessions() {
    let mut saved = RightsFile::default();
    saved
        .sites
        .insert("https://a.example".into(), saved_site(Rights::SEE));
    // Text without see is no see.
    saved
        .sites
        .insert("https://b.example".into(), saved_site(Rights::SEE_TEXT));
    saved.sites.insert(
        "https://c.example".into(),
        saved_site(Rights::SEE | Rights::ACT),
    );
    let mut t = table(saved);
    assert_eq!(
        site_list(&t, BROWSER),
        ["https://a.example", "https://c.example"]
    );
    // This session's answers: a new site, and a no to a saved one.
    t.grant_site(
        "https://d.example",
        BROWSER,
        Rights::SEE,
        GrantUntil::Session,
    );
    t.grant_site(
        "https://c.example",
        BROWSER,
        Rights::NONE,
        GrantUntil::Session,
    );
    assert_eq!(
        site_list(&t, BROWSER),
        ["https://a.example", "https://d.example"]
    );
    // Wherever it was allowed: a site's rights are its own (agentd's too).
    t.grant_site(
        "http://localhost:8080",
        FIREFOX,
        Rights::SEE,
        GrantUntil::Session,
    );
    assert!(site_list(&t, BROWSER).contains(&"http://localhost:8080".to_string()));
    // Only a site reader is told any.
    for app in [
        FIREFOX,
        MAIL,
        "org.pikkoos.Notes",
        "org.pikkoos.Browser.Private",
    ] {
        assert!(t.sites_for(app).is_empty(), "{app}");
    }
    t.end_session();
    assert_eq!(
        site_list(&t, BROWSER),
        ["https://a.example", "https://c.example"],
        "this session's answers end with it"
    );
}

#[test]
fn sites_for_leaves_out_never_show_and_damaged() {
    let mut saved = RightsFile::default();
    saved
        .sites
        .insert("https://a.example".into(), saved_site(Rights::ALL));
    saved
        .sites
        .insert("https://intranet.example".into(), saved_site(Rights::ALL));
    let ns = NeverShow::from_read(Ok("sites = [\"https://intranet.example\"]\n".into()));
    let t = RightsTable::new(saved.clone(), ns);
    assert_eq!(site_list(&t, BROWSER), ["https://a.example"]);
    // A never-show list that can't be read: no site at all.
    let t = RightsTable::new(saved.clone(), NeverShow::everything());
    assert!(t.sites_for(BROWSER).is_empty());
    // A damaged file counts for nothing; this session's answers still do.
    let mut damaged = saved;
    damaged.damaged = true;
    let mut t = table(damaged);
    assert!(t.sites_for(BROWSER).is_empty());
    t.grant_site(
        "https://e.example",
        BROWSER,
        Rights::SEE,
        GrantUntil::Session,
    );
    assert_eq!(site_list(&t, BROWSER), ["https://e.example"]);
}

#[test]
fn sites_for_is_empty_while_the_browser_may_not_be_read() {
    let mut saved = RightsFile::default();
    saved
        .sites
        .insert("https://a.example".into(), saved_site(Rights::ALL));
    let mut t = table(saved);
    assert_eq!(site_list(&t, BROWSER), ["https://a.example"]);
    // The looking dot's "Stop reading Plutos Browser": both locks, the
    // browser's first.
    assert!(t.stop_reading(BROWSER));
    assert!(t.sites_for(BROWSER).is_empty());
}

#[test]
fn chunks_fit_a_wayland_message() {
    assert_eq!(
        chunks(&[]),
        vec![(Vec::new(), 3)],
        "no site: one empty chunk, first and last"
    );
    let one = vec![pap_tree::Site::parse("https://a.example").unwrap()];
    assert_eq!(chunks(&one), vec![(b"https://a.example".to_vec(), 3)]);
    // Long sites (near the 255-byte cap), many of them.
    let long: Vec<pap_tree::Site> = (0..400)
        .map(|i| {
            let host = format!("{i:03}{}", "a".repeat(60));
            pap_tree::Site::parse(&format!("https://{host}.{host}.{host}.example")).unwrap()
        })
        .collect();
    let c = chunks(&long);
    assert!(c.len() > 10, "{} chunks", c.len());
    for (bytes, _) in &c {
        assert!(bytes.len() <= SITES_CHUNK_BYTES);
        // A site is never cut between two chunks.
        assert!(!bytes.starts_with(&[0]) && !bytes.ends_with(&[0]));
    }
    let back = rebuild(&c);
    let want: Vec<String> = long.iter().map(|s| s.as_str().to_string()).collect();
    assert_eq!(back, want, "the chunks make the same list");
}

#[test]
fn sites_are_capped_in_bytes() {
    let mut saved = RightsFile::default();
    for i in 0..4000 {
        let host = format!("{i:04}{}", "b".repeat(56));
        saved.sites.insert(
            format!("https://{host}.{host}.{host}.example"),
            saved_site(Rights::SEE),
        );
    }
    let t = table(saved);
    let list = t.sites_for(BROWSER);
    let bytes: usize = list.iter().map(|s| s.as_str().len() + 1).sum();
    assert!(bytes <= MAX_SITES_BYTES, "{bytes}");
    assert!(list.len() > 100, "as many as fit: {}", list.len());
}

#[test]
fn the_browser_hears_of_every_grant_and_revoke() {
    let dir = folder("browser-sites");
    let path = dir.join("pap-rights.toml");
    let mut t = table(RightsFile::default());
    // At start: the whole list, empty, so a list a shell before this one
    // set is gone.
    assert_eq!(told(&t.sync(), BROWSER), Some(vec![]));
    assert_eq!(told(&t.sync(), BROWSER), None, "told once");
    // A yes this time: told at once, and taken back with the session.
    t.grant_site(MAIL_SITE, BROWSER, Rights::SEE, GrantUntil::Session);
    assert_eq!(told(&t.sync(), BROWSER), Some(vec![MAIL_SITE.to_string()]));
    t.end_session();
    assert_eq!(told(&t.sync(), BROWSER), Some(vec![]));
    // Always: saved, and still told after the session.
    let file = t
        .grant_site(MAIL_SITE, BROWSER, Rights::SEE, GrantUntil::Always)
        .unwrap();
    save(&path, &file).unwrap();
    t.set_saved(load(&path));
    assert_eq!(told(&t.sync(), BROWSER), Some(vec![MAIL_SITE.to_string()]));
    t.end_session();
    assert_eq!(told(&t.sync(), BROWSER), None, "a saved site stays");
    // Settings takes it away: the file changes, and the browser is told.
    let file = t.set_site_rights(MAIL_SITE, Rights::NONE).unwrap();
    t.set_saved(file);
    assert_eq!(told(&t.sync(), BROWSER), Some(vec![]));
    // The compositor was started again: everything is told again.
    t.forget_pushed();
    assert_eq!(told(&t.sync(), BROWSER), Some(vec![]));
}

// ---- The looking dot from the compositor (admin version 3) ------------------

fn app(id: &str, name: &str, site: Option<&str>) -> pikko_shell_core::pap_rights::ReadingApp {
    pikko_shell_core::pap_rights::ReadingApp {
        app_id: id.into(),
        name: name.into(),
        site: site.map(Into::into),
    }
}

#[test]
fn the_compositors_reading_is_its_ids_once() {
    use pikko_shell_core::pap_rights::{CompositorReading, compositor_reading};
    assert_eq!(compositor_reading(b"", 0), CompositorReading::default());
    let got = compositor_reading(
        b"org.example.Mail\0papsnap\0org.example.Mail\0\0an app\0\xff\xfe\0org.pikkoos.Notes\0",
        0,
    );
    assert_eq!(
        got,
        CompositorReading {
            apps: vec![
                "org.example.Mail".into(),
                "papsnap".into(),
                "org.pikkoos.Notes".into()
            ],
            more: false,
        }
    );
    // The last id with no NUL after it still counts; flags' more.
    let got = compositor_reading(b"org.example.Mail\0papsnap", 1 | 4);
    assert_eq!(got.apps, vec!["org.example.Mail", "papsnap"]);
    assert!(got.more);
}

#[test]
fn the_looking_dot_lists_what_the_compositor_says_is_read() {
    use pikko_shell_core::pap_rights::{CompositorReading, ReadingList, reading_list_from};
    let names = |id: &str| (id == "org.example.Notes").then(|| "Field\u{202e} Notes".to_string());
    let compositor = CompositorReading {
        apps: vec![
            "org.example.Notes".into(),
            "firefox".into(),
            KEEPASS.into(),
            "org.example.Offscreen".into(),
        ],
        more: false,
    };
    // agentd's session reads Firefox (with its site) and an app read only
    // by pictures, which the compositor can't see.
    let agentd = vec![
        app("firefox", "Firefox", Some("mail.example.com")),
        app("org.example.Pictured", "Pictured", None),
    ];
    let got = reading_list_from(Some(&compositor), &agentd, names, &NeverShow::default());
    assert_eq!(
        got,
        ReadingList {
            apps: vec![
                // Its desktop entry's name, made plain.
                app("org.example.Notes", "Field Notes", None),
                // agentd's name and site.
                app("firefox", "Firefox", Some("mail.example.com")),
                // A never-show app never; an app with no entry by its id.
                app("org.example.Offscreen", "Offscreen", None),
                app("org.example.Pictured", "Pictured", None),
            ],
            more: false,
        }
    );
    // Nothing read by anyone: nothing listed.
    let none = reading_list_from(
        Some(&CompositorReading::default()),
        &[],
        |_| None,
        &NeverShow::default(),
    );
    assert_eq!(none, ReadingList::default());
    // A dump outside a session: the compositor's word alone.
    let dump = CompositorReading {
        apps: vec![MAIL.into()],
        more: false,
    };
    let got = reading_list_from(Some(&dump), &[], |_| None, &NeverShow::default());
    assert_eq!(got.apps, vec![app(MAIL, "Mail", None)]);
    // A never-show list that can't be read shows none.
    let got = reading_list_from(Some(&dump), &[], |_| None, &NeverShow::everything());
    assert!(got.apps.is_empty());
}

#[test]
fn without_the_compositors_word_the_dot_is_agentds() {
    use pikko_shell_core::pap_rights::reading_list_from;
    let agentd = vec![app(MAIL, "Mail", None)];
    let got = reading_list_from(
        None,
        &agentd,
        |_| Some("Other".into()),
        &NeverShow::default(),
    );
    assert_eq!(got.apps, agentd);
    assert!(!got.more);
}

#[test]
fn the_looking_dot_says_when_more_apps_are_read_than_it_names() {
    use pikko_shell_core::pap_rights::{CompositorReading, MAX_READING, reading_list_from};
    // The compositor cut its list.
    let cut = CompositorReading {
        apps: vec![MAIL.into()],
        more: true,
    };
    assert!(reading_list_from(Some(&cut), &[], |_| None, &NeverShow::default()).more);
    // More than the dot names.
    let many = CompositorReading {
        apps: (0..MAX_READING + 2)
            .map(|i| format!("org.example.App{i}"))
            .collect(),
        more: false,
    };
    let got = reading_list_from(Some(&many), &[], |_| None, &NeverShow::default());
    assert_eq!(got.apps.len(), MAX_READING);
    assert!(got.more);
    // Exactly as many: nothing more.
    let full = CompositorReading {
        apps: (0..MAX_READING)
            .map(|i| format!("org.example.App{i}"))
            .collect(),
        more: false,
    };
    let got = reading_list_from(Some(&full), &[], |_| None, &NeverShow::default());
    assert!(!got.more);
    // agentd's apps past the cap are counted too, its repeats not.
    let agentd = vec![app("org.example.App0", "App 0", None)];
    let got = reading_list_from(Some(&full), &agentd, |_| None, &NeverShow::default());
    assert!(!got.more);
    let agentd = vec![app("org.example.Pictured", "Pictured", None)];
    let got = reading_list_from(Some(&full), &agentd, |_| None, &NeverShow::default());
    assert!(got.more);
}
