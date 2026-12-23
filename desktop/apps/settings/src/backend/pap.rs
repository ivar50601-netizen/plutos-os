//! Settings' "Apps Plutos can see and use" (the Plutos Agent Protocol's
//! rights per app, Task 25): each app's five switches, read from
//! `~/.config/pikko/pap-rights.toml` and changed only through the shell
//! (`Shell1.SetRights`), the file's one writer (F39). Settings opens the
//! file to read it, never to write it.
//!
//! - The rows: the installed apps, and any app the file names that isn't
//!   installed (by the last part of its id). Plutos's own apps show their
//!   defaults (see, read text, use, teach) unless the file says otherwise;
//!   Contacts, Voice recorder and any other app with nothing saved show teach
//!   alone and are asked about the first time Plutos meets them (F20).
//! - Never-show apps are listed with every switch off; a change to one is
//!   refused here, and by the shell.
//! - A damaged file counts for nothing, as the shell and agentd read it
//!   (fail closed): the rows show the defaults, the page says so, and
//!   nothing can be changed until it is mended or deleted.
//! - Sites (Task 44a): each site saved under `[sites]`, with the browser it
//!   was allowed in, so the page lists it under that browser. A site is
//!   changed like an app, the site for the id; a never-show site can't be.

use std::path::PathBuf;
use std::rc::Rc;

use pikko_app_bridge::{AiPapApp, AiPapReply, AiPapSite, AiPapSwitches};
use pikko_shell_core::nevershow::NeverShowFile;
use pikko_shell_core::pap_rights::{
    self as rights, DAMAGED, NEVER_SHOWN, NEVER_SHOWN_SITE, Rights, Site, asks_first, defaults_for,
    is_builtin, valid_app_id,
};
use pikko_syscore::text::clean_label;
use serde_json::Value;

use super::ai::{InstalledApps, installed_apps, never_show_file};
use crate::ports::ShellPort;

/// An app id that is neither installed nor in the file.
pub const NOT_AN_APP: &str = "That isn't an app on this computer.";
const BAD_REPLY: &str = "I couldn't show the apps Plutos can use.";
/// The most rows listed.
const MAX_ROWS: usize = 1000;
const NAME_MAX: usize = 40;

/// `~/.config/pikko/pap-rights.toml` (the shell's own path for it).
pub fn rights_file() -> PathBuf {
    gio::glib::user_config_dir()
        .join("pikko")
        .join(rights::FILE_NAME)
}

/// An app's rights as the five switches.
pub fn switches(r: Rights) -> AiPapSwitches {
    AiPapSwitches {
        see: r.contains(Rights::SEE),
        see_text: r.contains(Rights::SEE_TEXT),
        act: r.contains(Rights::ACT),
        pixels: r.contains(Rights::PIXELS),
        teach: r.contains(Rights::TEACH),
    }
}

/// The five switches as rights.
pub fn rights_of(s: AiPapSwitches) -> Rights {
    let bit = |on: bool, r: Rights| if on { r } else { Rights::NONE };
    bit(s.see, Rights::SEE)
        | bit(s.see_text, Rights::SEE_TEXT)
        | bit(s.act, Rights::ACT)
        | bit(s.pixels, Rights::PIXELS)
        | bit(s.teach, Rights::TEACH)
}

/// The page's rows, and where they come from.
pub struct PapRights {
    file: PathBuf,
    never_show: NeverShowFile,
    installed: InstalledApps,
}

impl PapRights {
    pub fn new(file: PathBuf, never_show: PathBuf, installed: InstalledApps) -> PapRights {
        PapRights {
            file,
            never_show: NeverShowFile::at(&never_show),
            installed,
        }
    }

    pub fn production() -> PapRights {
        PapRights::new(rights_file(), never_show_file(), Rc::new(installed_apps))
    }

    /// `AiPapRights`: every app's row.
    pub fn list(&self) -> Result<Value, String> {
        serde_json::to_value(self.reply()).map_err(|_| BAD_REPLY.to_owned())
    }

    fn reply(&self) -> AiPapReply {
        let saved = rights::load(&self.file);
        let never = self.never_show.current();
        let mut rows: Vec<(String, String)> = (self.installed)();
        for id in saved.apps.keys() {
            if !rows.iter().any(|(i, _)| i == id) {
                let short = clean_label(id.rsplit('.').next().unwrap_or(id), NAME_MAX);
                let name = if short.trim().is_empty() {
                    clean_label(id, NAME_MAX)
                } else {
                    short
                };
                rows.push((id.clone(), name));
            }
        }
        rows.sort_by_key(|(id, name)| (name.to_lowercase(), id.clone()));
        rows.truncate(MAX_ROWS);
        let apps = rows
            .into_iter()
            .map(|(id, name)| {
                let never_shown = never.hides_app(Some(id.as_str()), &name);
                let chosen = saved.apps.get(&id).copied();
                let now = if never_shown {
                    Rights::NONE
                } else {
                    chosen.unwrap_or_else(|| defaults_for(&id, is_builtin(&id)))
                };
                AiPapApp {
                    rights: switches(now),
                    never_shown,
                    asks_first: !never_shown && asks_first(&id) && chosen.is_none(),
                    id,
                    name,
                }
            })
            .collect();
        let mut sites: Vec<AiPapSite> = saved
            .sites
            .iter()
            .filter_map(|(site, s)| {
                let name = Site::parse(site)?.shown_host();
                let never_shown = never.hides_site(site);
                Some(AiPapSite {
                    site: site.clone(),
                    name,
                    browser: s.browser.clone(),
                    rights: switches(if never_shown { Rights::NONE } else { s.rights }),
                    never_shown,
                })
            })
            .collect();
        sites.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.site.cmp(&b.site)));
        sites.truncate(MAX_ROWS);
        AiPapReply {
            apps,
            sites,
            damaged: saved.damaged.then(|| DAMAGED.to_owned()),
        }
    }

    /// `AiPapSet`: one app's switches, sent to the shell, which saves them
    /// (Settings never writes the file). Refused for an app that isn't
    /// listed, a never-shown app and while the file is damaged. Replies
    /// with every row, read again.
    pub fn set(
        &self,
        shell: &dyn ShellPort,
        app_id: &str,
        to: AiPapSwitches,
    ) -> Result<Value, String> {
        let now = self.reply();
        // A site (Task 44a): changed the same way, the site for the id.
        if let Some(row) = now.sites.iter().find(|s| s.site == app_id) {
            if row.never_shown {
                return Err(NEVER_SHOWN_SITE.into());
            }
            if now.damaged.is_some() {
                return Err(DAMAGED.into());
            }
            shell.set_rights(app_id, rights_of(to).bits())?;
            return self.list();
        }
        let Some(row) = now.apps.iter().find(|a| a.id == app_id) else {
            return Err(NOT_AN_APP.into());
        };
        if !valid_app_id(app_id) {
            return Err(NOT_AN_APP.into());
        }
        if row.never_shown {
            return Err(NEVER_SHOWN.into());
        }
        if now.damaged.is_some() {
            return Err(DAMAGED.into());
        }
        shell.set_rights(app_id, rights_of(to).bits())?;
        self.list()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::Path;

    use pikko_shell_core::outputs::Head;
    use pikko_syscore::canned::CannedAsk;

    const MAIL: &str = "org.example.Mail";
    const NOTES: &str = "org.pikkoos.Notes";
    const KEEPASS: &str = "org.keepassxc.KeePassXC";
    const CONTACTS: &str = "org.pikkoos.Contacts";
    const RECORDER: &str = "org.pikkoos.Recorder";

    /// The shell as Settings sees it: records each `SetRights`.
    #[derive(Default)]
    struct Shell {
        set: RefCell<Vec<(String, u8)>>,
    }

    impl ShellPort for Shell {
        fn canned_ask(&self, _: CannedAsk) -> Result<(), String> {
            Ok(())
        }
        fn heads(&self) -> Result<Vec<Head>, String> {
            Ok(Vec::new())
        }
        fn reapply_displays(&self) -> Result<(), String> {
            Ok(())
        }
        fn set_rights(&self, app_id: &str, rights: u8) -> Result<(), String> {
            self.set.borrow_mut().push((app_id.to_owned(), rights));
            Ok(())
        }
    }

    /// A fresh folder of this test's own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pikko-settings-pap-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The page over `dir`, with Notes, Contacts, Voice recorder, Mail and KeePassXC installed.
    fn page(dir: &Path) -> PapRights {
        let installed: InstalledApps = Rc::new(|| {
            vec![
                (NOTES.to_owned(), "Notes".to_owned()),
                (CONTACTS.to_owned(), "Contacts".to_owned()),
                (RECORDER.to_owned(), "Voice recorder".to_owned()),
                (MAIL.to_owned(), "Mail".to_owned()),
                (KEEPASS.to_owned(), "KeePassXC".to_owned()),
            ]
        });
        PapRights::new(
            dir.join("pap-rights.toml"),
            dir.join("never-show.toml"),
            installed,
        )
    }

    fn rows(p: &PapRights) -> Vec<AiPapApp> {
        serde_json::from_value::<AiPapReply>(p.list().unwrap())
            .unwrap()
            .apps
    }

    fn row(p: &PapRights, id: &str) -> AiPapApp {
        rows(p).into_iter().find(|a| a.id == id).expect("a row")
    }

    fn on(see: bool, see_text: bool, act: bool, pixels: bool, teach: bool) -> AiPapSwitches {
        AiPapSwitches {
            see,
            see_text,
            act,
            pixels,
            teach,
        }
    }

    #[test]
    fn five_switches_per_app_with_spec_defaults() {
        let dir = folder("defaults");
        let p = page(&dir);
        // Plutos's own app: see, read text, use and teach; never pixels.
        let notes = row(&p, NOTES);
        assert_eq!(notes.rights, on(true, true, true, false, true));
        assert!(!notes.asks_first && !notes.never_shown);
        // Any other app: teach alone, and asked about the first time.
        let mail = row(&p, MAIL);
        assert_eq!(mail.rights, on(false, false, false, false, true));
        assert!(mail.asks_first);
        // So are Contacts and Voice recorder, though they're Plutos's own.
        for id in [CONTACTS, RECORDER] {
            let app = row(&p, id);
            assert_eq!(app.rights, mail.rights, "{id}");
            assert!(app.asks_first, "{id}");
        }
        // A never-show app: nothing, ever.
        let keepass = row(&p, KEEPASS);
        assert!(keepass.never_shown);
        assert_eq!(keepass.rights, AiPapSwitches::default());
        assert!(!keepass.asks_first);
        // In name order.
        let names: Vec<String> = rows(&p).into_iter().map(|a| a.name).collect();
        let sorted = ["Contacts", "KeePassXC", "Mail", "Notes", "Voice recorder"];
        assert_eq!(names, sorted);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saved_choices_show_and_apps_only_in_the_file_are_listed() {
        let dir = folder("saved");
        std::fs::write(
            dir.join("pap-rights.toml"),
            "[apps.\"org.example.Mail\"]\nsee = true\nteach = true\n\n\
             [apps.\"org.pikkoos.Notes\"]\nsee = true\n\n\
             [apps.\"org.example.Gone\"]\nsee = true\nsee_text = true\n",
        )
        .unwrap();
        let p = page(&dir);
        let mail = row(&p, MAIL);
        assert_eq!(mail.rights, on(true, false, false, false, true));
        assert!(!mail.asks_first, "answered");
        assert_eq!(row(&p, NOTES).rights, on(true, false, false, false, false));
        let gone = row(&p, "org.example.Gone");
        assert_eq!(gone.name, "Gone");
        assert_eq!(gone.rights, on(true, true, false, false, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_change_goes_to_the_shell_never_the_file() {
        let dir = folder("set");
        let file = dir.join("pap-rights.toml");
        let text = "[apps.\"org.example.Mail\"]\nsee = true\nteach = true\n";
        std::fs::write(&file, text).unwrap();
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        let p = page(&dir);
        let shell = Shell::default();
        p.set(&shell, MAIL, on(true, true, true, false, true))
            .expect("sent");
        assert_eq!(*shell.set.borrow(), vec![(MAIL.to_owned(), 23)]);
        // The file is the shell's: Settings left it as it was, and wrote
        // nothing beside it.
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        assert_eq!(names, vec!["pap-rights.toml".to_string()]);
        // Plutos's own apps and apps never asked about can be set too.
        p.set(&shell, NOTES, on(false, false, false, false, true))
            .expect("sent");
        assert_eq!(shell.set.borrow().last(), Some(&(NOTES.to_owned(), 16)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn never_show_rows_cannot_be_switched_on() {
        let dir = folder("never");
        std::fs::write(
            dir.join("never-show.toml"),
            "bundle_ids = [\"org.example.Mail\"]\n",
        )
        .unwrap();
        let p = page(&dir);
        let shell = Shell::default();
        for id in [KEEPASS, MAIL] {
            assert!(row(&p, id).never_shown, "{id}");
            assert_eq!(
                p.set(&shell, id, on(true, true, true, true, true)),
                Err(NEVER_SHOWN.to_owned()),
                "{id}"
            );
        }
        // Nor an app that isn't on this computer.
        assert_eq!(
            p.set(
                &shell,
                "org.example.Nowhere",
                on(true, false, false, false, true)
            ),
            Err(NOT_AN_APP.to_owned())
        );
        assert!(shell.set.borrow().is_empty(), "the shell was never asked");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_file_shows_the_defaults_and_changes_nothing() {
        let dir = folder("damaged");
        std::fs::write(
            dir.join("pap-rights.toml"),
            "[apps.\"org.example.Mail\"]\nsee = \"yes\"\n",
        )
        .unwrap();
        let p = page(&dir);
        let reply: AiPapReply = serde_json::from_value(p.list().unwrap()).unwrap();
        assert_eq!(reply.damaged.as_deref(), Some(DAMAGED));
        let mail = row(&p, MAIL);
        assert_eq!(mail.rights, on(false, false, false, false, true));
        let shell = Shell::default();
        assert_eq!(
            p.set(&shell, MAIL, on(true, true, true, false, true)),
            Err(DAMAGED.to_owned())
        );
        assert!(shell.set.borrow().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sites_are_listed_with_their_browser_and_set_through_the_shell() {
        let dir = folder("sites");
        let file = dir.join("pap-rights.toml");
        let text = "[sites.\"https://mail.example.com\"]\nsee = true\nsee_text = true\nbrowser = \"firefox\"\n\n\
                    [sites.\"https://vault.bitwarden.com\"]\nsee = true\n";
        std::fs::write(&file, text).unwrap();
        let p = page(&dir);
        let reply: AiPapReply = serde_json::from_value(p.list().unwrap()).unwrap();
        let names: Vec<&str> = reply.sites.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["mail.example.com", "vault.bitwarden.com"]);
        let mail = &reply.sites[0];
        assert_eq!(mail.site, "https://mail.example.com");
        assert_eq!(mail.browser.as_deref(), Some("firefox"));
        assert_eq!(mail.rights, on(true, true, false, false, false));
        // A never-show site: nothing, and it can't be changed.
        let vault = &reply.sites[1];
        assert!(vault.never_shown);
        assert_eq!(vault.rights, on(false, false, false, false, false));
        let shell = Shell::default();
        assert_eq!(
            p.set(
                &shell,
                "https://vault.bitwarden.com",
                on(true, true, true, false, true)
            ),
            Err(NEVER_SHOWN_SITE.to_owned())
        );
        // A site's change goes to the shell, the site for the id.
        p.set(
            &shell,
            "https://mail.example.com",
            on(true, true, true, false, true),
        )
        .expect("sent");
        assert_eq!(
            *shell.set.borrow(),
            vec![("https://mail.example.com".to_owned(), 23)]
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_switches_are_the_rights_bits() {
        for bits in 0..32u8 {
            let r = Rights::from_bits(bits);
            assert_eq!(rights_of(switches(r)), r);
        }
    }
}
