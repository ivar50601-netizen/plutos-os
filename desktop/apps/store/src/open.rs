//! Which launcher opens an installed app. It must say itself that it belongs to
//! the app (Flatpak and the Snap service write the app's id into the launchers
//! they make; Ubuntu's package database lists a package's files), so an app
//! can't be opened under another's name. Only the launcher's id leaves here.

use std::fs;
use std::path::{Path, PathBuf};

use pikko_appsrc::{AppRef, Source};

const MAX_BYTES: u64 = 256 * 1024;
/// A package's file list can be long (fonts, icons).
const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;

pub struct AppDirs {
    /// The `applications` folders, the person's own first.
    pub launchers: Vec<PathBuf>,
    /// Ubuntu's `/var/lib/dpkg/info`.
    pub packages: PathBuf,
}

fn read(path: &Path, max: u64) -> Option<String> {
    let m = fs::metadata(path).ok()?;
    (m.is_file() && m.len() <= max)
        .then(|| fs::read(path).ok())
        .flatten()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The launcher's own group as `key=value` lines, if the app list shows it.
fn shown(text: &str) -> Option<Vec<(&str, &str)>> {
    let keys: Vec<(&str, &str)> = text
        .lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();
    let is = |key: &str, value: &str| keys.contains(&(key, value));
    // One shown only on other desktops would be refused by the shell.
    let hidden = is("NoDisplay", "true")
        || is("Hidden", "true")
        || keys.iter().any(|(k, _)| *k == "OnlyShowIn");
    (is("Type", "Application") && !hidden).then_some(keys)
}

impl AppDirs {
    /// The launcher `id` (`….desktop`), when it is shown and `mine` says it is
    /// the app's. Only the first folder that has it counts, as for the shell.
    fn check(&self, id: &str, mine: Option<(&str, &str)>) -> bool {
        self.launchers
            .iter()
            .find_map(|d| read(&d.join(id), MAX_BYTES))
            .is_some_and(|t| shown(&t).is_some_and(|keys| mine.is_none_or(|m| keys.contains(&m))))
    }

    /// The desktop id that opens `app`; `None` when it has no window to open.
    pub fn desktop_id(&self, app: &AppRef) -> Option<String> {
        match app.source {
            Source::Flatpak => {
                let id = format!("{}.desktop", app.id);
                self.check(&id, Some(("X-Flatpak", &app.id))).then_some(id)
            }
            Source::Snap => {
                let start = format!("{}_", app.id);
                self.first(
                    &format!("{start}{}.desktop", app.id),
                    self.named(&start),
                    |id| self.check(id, Some(("X-SnapInstanceName", &app.id))),
                )
            }
            Source::Apt => self.first(&format!("{}.desktop", app.id), self.of_package(app), |id| {
                self.check(id, None)
            }),
        }
    }

    /// The best of `ids`: `main` when it is one of them, else the first by name.
    fn first(&self, main: &str, mut ids: Vec<String>, ok: impl Fn(&str) -> bool) -> Option<String> {
        ids.sort();
        ids.dedup();
        if let Some(i) = ids.iter().position(|i| i == main) {
            ids[..=i].rotate_right(1);
        }
        ids.into_iter().find(|i| ok(i))
    }

    fn named(&self, start: &str) -> Vec<String> {
        self.launchers
            .iter()
            .filter_map(|d| fs::read_dir(d).ok())
            .flatten()
            .filter_map(|f| f.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(start) && n.ends_with(".desktop"))
            .collect()
    }

    /// The launchers Ubuntu's package installed: `<name>.list`, or
    /// `<name>:<architecture>.list` for one that can be there twice.
    fn of_package(&self, app: &AppRef) -> Vec<String> {
        let list = |name: String| read(&self.packages.join(name), MAX_LIST_BYTES);
        let text = list(format!("{}.list", app.id)).or_else(|| {
            ["amd64", "arm64"]
                .iter()
                .find_map(|a| list(format!("{}:{a}.list", app.id)))
        });
        text.unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("/usr/share/applications/"))
            .filter(|n| n.ends_with(".desktop") && !n.contains('/'))
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=One\nExec=one\n";

    struct Rig(PathBuf, AppDirs);

    impl Rig {
        fn new() -> Rig {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let dir = std::env::temp_dir().join(format!("store-open-{id}"));
            fs::create_dir_all(dir.join("own")).unwrap();
            fs::create_dir_all(dir.join("all")).unwrap();
            fs::create_dir_all(dir.join("info")).unwrap();
            let dirs = AppDirs {
                launchers: vec![dir.join("own"), dir.join("all")],
                packages: dir.join("info"),
            };
            Rig(dir, dirs)
        }

        fn put(&self, file: &str, text: &str) {
            fs::write(self.0.join(file), text).unwrap();
        }

        fn opens(&self, source: Source, id: &str) -> Option<String> {
            self.1.desktop_id(&AppRef::parse(source, id).unwrap())
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_flathub_apps_launcher_must_name_it() {
        let r = Rig::new();
        let id = "org.example.One";
        assert_eq!(r.opens(Source::Flatpak, id), None);
        // The same file name, made by something else.
        r.put("all/org.example.One.desktop", ENTRY);
        assert_eq!(r.opens(Source::Flatpak, id), None);
        let own = format!("{ENTRY}X-Flatpak=org.example.One\n");
        r.put("all/org.example.One.desktop", &own);
        let want = Some("org.example.One.desktop".to_owned());
        assert_eq!(r.opens(Source::Flatpak, id), want);
        // One in the person's own folder wins, as it does for the shell.
        r.put("own/org.example.One.desktop", ENTRY);
        assert_eq!(r.opens(Source::Flatpak, id), None);
        // A key in another group doesn't count.
        r.put(
            "own/org.example.One.desktop",
            &format!("{ENTRY}[Desktop Action New]\nX-Flatpak=org.example.One\n"),
        );
        assert_eq!(r.opens(Source::Flatpak, id), None);
    }

    #[test]
    fn a_snaps_main_launcher_comes_first() {
        let r = Rig::new();
        let own = format!("{ENTRY}X-SnapInstanceName=draw\n");
        r.put("all/draw_about.desktop", &own);
        assert_eq!(
            r.opens(Source::Snap, "draw"),
            Some("draw_about.desktop".into())
        );
        r.put("all/draw_draw.desktop", &own);
        assert_eq!(
            r.opens(Source::Snap, "draw"),
            Some("draw_draw.desktop".into())
        );
        assert_eq!(r.opens(Source::Snap, "dra"), None);
    }

    #[test]
    fn an_ubuntu_apps_launcher_is_one_its_package_brought() {
        let r = Rig::new();
        r.put("all/org.gnome.Paint.desktop", ENTRY);
        assert_eq!(r.opens(Source::Apt, "gnome-paint"), None);
        r.put(
            "info/gnome-paint:amd64.list",
            "/.\n/usr\n/usr/share/applications\n/usr/share/applications/org.gnome.Paint.desktop\n",
        );
        assert_eq!(
            r.opens(Source::Apt, "gnome-paint"),
            Some("org.gnome.Paint.desktop".into())
        );
        // Hidden ones open nothing.
        for key in ["NoDisplay=true", "Hidden=true", "OnlyShowIn=KDE;"] {
            r.put("all/org.gnome.Paint.desktop", &format!("{ENTRY}{key}\n"));
            assert_eq!(r.opens(Source::Apt, "gnome-paint"), None, "{key}");
        }
    }
}
