//! The systemd user manager side of the session: environment import, the
//! session target, and autostart entries in their own transient scopes.

use std::fs;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use pikko_shell_core::autostart::{
    DesktopEntry, SYSTEM_ALLOW, ShowIn, entry_from_desktop_file, exec_argv,
};

/// What the session needs from systemd. Production talks to the user
/// manager over D-Bus ([`Systemd`]); the test rig records the calls
/// ([`Recorder`], `--features test-hooks` with `PIKKO_SESSION_NO_SYSTEMD=1`).
pub trait SessionManager {
    /// Sets VARS in the systemd user manager and in D-Bus activation.
    fn import_env(&self, vars: &[(String, String)]) -> io::Result<()>;
    /// Removes NAMES from both again (session end).
    fn unset_env(&self, names: &[String]) -> io::Result<()>;
    fn start_target(&self, name: &str) -> io::Result<()>;
    fn stop_target(&self, name: &str) -> io::Result<()>;
    /// Starts the autostart entry DESKTOP_ID in a transient scope of its own.
    fn launch_scope(&self, desktop_id: &str) -> io::Result<()>;
}

/// The folders autostart entries come from: the user's
/// (`$XDG_CONFIG_HOME/autostart`) and the system's (each of
/// `$XDG_CONFIG_DIRS`, default `/etc/xdg`, plus `/autostart`).
#[derive(Debug, Clone)]
pub struct AutostartDirs {
    pub user: PathBuf,
    pub system: Vec<PathBuf>,
}

impl AutostartDirs {
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Self {
        let config_home = get("XDG_CONFIG_HOME")
            .filter(|v| Path::new(v).is_absolute())
            .map(PathBuf::from)
            .or_else(|| get("HOME").map(|h| Path::new(&h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("/nonexistent"));
        let dirs = get("XDG_CONFIG_DIRS")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        AutostartDirs {
            user: config_home.join("autostart"),
            system: dirs
                .split(':')
                .filter(|d| Path::new(d).is_absolute())
                .map(|d| Path::new(d).join("autostart"))
                .collect(),
        }
    }

    /// The user's entries; DESKTOPS are the current desktop names.
    pub fn user_entries(&self, desktops: &[&str]) -> Vec<DesktopEntry> {
        read_entries(std::slice::from_ref(&self.user), |_| {
            ShowIn::Check(desktops)
        })
    }

    /// The system's entries. The allow-listed ones ignore `OnlyShowIn=`
    /// (Pikko runs them on purpose); `NotShowIn=` and the rest still count.
    pub fn system_entries(&self, desktops: &[&str]) -> Vec<DesktopEntry> {
        read_entries(&self.system, |id| {
            if SYSTEM_ALLOW.contains(&id) {
                ShowIn::IgnoreOnlyShowIn(desktops)
            } else {
                ShowIn::Check(desktops)
            }
        })
    }

    /// The file DESKTOP_ID comes from: the user's copy first.
    pub fn find(&self, desktop_id: &str) -> Option<PathBuf> {
        if !valid_desktop_id(desktop_id) {
            return None;
        }
        std::iter::once(&self.user)
            .chain(self.system.iter())
            .map(|d| d.join(format!("{desktop_id}.desktop")))
            .find(|p| p.is_file())
    }
}

/// Every `*.desktop` in DIRS, the first folder winning for an id.
fn read_entries<'a>(dirs: &[PathBuf], show_in: impl Fn(&str) -> ShowIn<'a>) -> Vec<DesktopEntry> {
    let mut out: Vec<DesktopEntry> = Vec::new();
    for dir in dirs {
        let Ok(rd) = fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            if !valid_desktop_id(id) || out.iter().any(|e| e.id == id) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            out.push(entry_from_desktop_file(id, &text, show_in(id)));
        }
    }
    out
}

fn valid_desktop_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@'))
}

/// `app-pikko-<id>-<pid>.scope`, with every character systemd does not
/// allow in a unit name (and `-`) written as `\xNN`.
pub fn scope_name(desktop_id: &str, pid: u32) -> String {
    let mut escaped = String::new();
    for b in desktop_id.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b':' {
            escaped.push(b as char);
        } else {
            escaped.push_str(&format!("\\x{b:02x}"));
        }
    }
    format!("app-pikko-{escaped}-{pid}.scope")
}

const SYSTEMD: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const SYSTEMD_MANAGER: &str = "org.freedesktop.systemd1.Manager";

/// The systemd user manager over the session bus.
pub struct Systemd {
    conn: zbus::Connection,
    /// The environment autostart apps get (the apps' socket, not the real one).
    app_env: Vec<(String, String)>,
    dirs: AutostartDirs,
}

impl Systemd {
    pub fn connect(app_env: Vec<(String, String)>, dirs: AutostartDirs) -> io::Result<Self> {
        let conn = zbus::block_on(zbus::Connection::session())
            .map_err(|e| io::Error::other(format!("can't reach the session bus: {e}")))?;
        Ok(Systemd {
            conn,
            app_env,
            dirs,
        })
    }

    fn call<B>(&self, dest: &str, path: &str, iface: &str, method: &str, body: &B) -> io::Result<()>
    where
        B: serde::Serialize + zbus::wire::DynamicType,
    {
        zbus::block_on(
            self.conn
                .call_method(Some(dest), path, Some(iface), method, body),
        )
        .map(|_| ())
        .map_err(|e| io::Error::other(format!("{iface}.{method}: {e}")))
    }

    fn activation_env(&self, vars: &[(&str, &str)]) -> io::Result<()> {
        let map: std::collections::HashMap<&str, &str> = vars.iter().copied().collect();
        self.call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "UpdateActivationEnvironment",
            &(map,),
        )
    }
}

impl SessionManager for Systemd {
    fn import_env(&self, vars: &[(String, String)]) -> io::Result<()> {
        let assignments: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.call(
            SYSTEMD,
            SYSTEMD_PATH,
            SYSTEMD_MANAGER,
            "SetEnvironment",
            &(assignments,),
        )?;
        let pairs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        self.activation_env(&pairs)
    }

    fn unset_env(&self, names: &[String]) -> io::Result<()> {
        self.call(
            SYSTEMD,
            SYSTEMD_PATH,
            SYSTEMD_MANAGER,
            "UnsetEnvironment",
            &(names,),
        )?;
        // D-Bus activation has no "unset": an empty value is the closest.
        let pairs: Vec<(&str, &str)> = names.iter().map(|k| (k.as_str(), "")).collect();
        self.activation_env(&pairs)
    }

    fn start_target(&self, name: &str) -> io::Result<()> {
        self.call(
            SYSTEMD,
            SYSTEMD_PATH,
            SYSTEMD_MANAGER,
            "StartUnit",
            &(name, "replace"),
        )
    }

    fn stop_target(&self, name: &str) -> io::Result<()> {
        self.call(
            SYSTEMD,
            SYSTEMD_PATH,
            SYSTEMD_MANAGER,
            "StopUnit",
            &(name, "replace"),
        )
    }

    fn launch_scope(&self, desktop_id: &str) -> io::Result<()> {
        let path = self
            .dirs
            .find(desktop_id)
            .ok_or_else(|| io::Error::other(format!("no autostart entry {desktop_id}")))?;
        let text = fs::read_to_string(&path)?;
        let argv = exec_argv(&text)
            .ok_or_else(|| io::Error::other(format!("{} has no usable Exec=", path.display())))?;

        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .envs(self.app_env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        // The scope is made right after the start, as GNOME does: a helper
        // that forks before that keeps its child in this service's cgroup.
        // (std's spawn waits for exec, so the child can't be held back.)
        let mut child = cmd.spawn()?;
        let pid = child.id();
        let unit = scope_name(desktop_id, pid);
        let props: Vec<(&str, zbus::wire::Variant)> = vec![
            ("PIDs", zbus::wire::Variant::from(vec![pid])),
            (
                "CollectMode",
                zbus::wire::Variant::from("inactive-or-failed"),
            ),
            (
                "Description",
                zbus::wire::Variant::from(format!("Pikko autostart: {desktop_id}")),
            ),
        ];
        let aux: Vec<(&str, Vec<(&str, zbus::wire::Variant)>)> = Vec::new();
        let scoped = self.call(
            SYSTEMD,
            SYSTEMD_PATH,
            SYSTEMD_MANAGER,
            "StartTransientUnit",
            &(unit.as_str(), "fail", props, aux),
        );
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        scoped
    }
}

/// Records each call as one line in a file (test rig only).
#[cfg(feature = "test-hooks")]
pub struct Recorder {
    path: PathBuf,
    fail_import: bool,
}

#[cfg(feature = "test-hooks")]
impl Recorder {
    /// `fail_import` makes every `import_env` fail after it is recorded.
    pub fn new(path: PathBuf, fail_import: bool) -> Self {
        Recorder { path, fail_import }
    }

    fn record(&self, line: &str) -> io::Result<()> {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        writeln!(f, "{line}")
    }
}

#[cfg(feature = "test-hooks")]
impl SessionManager for Recorder {
    fn import_env(&self, vars: &[(String, String)]) -> io::Result<()> {
        let v: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.record(&format!("import_env {}", v.join(" ")))?;
        if self.fail_import {
            return Err(io::Error::other("test hook: import refused"));
        }
        Ok(())
    }

    fn unset_env(&self, names: &[String]) -> io::Result<()> {
        self.record(&format!("unset_env {}", names.join(" ")))
    }

    fn start_target(&self, name: &str) -> io::Result<()> {
        self.record(&format!("start_target {name}"))
    }

    fn stop_target(&self, name: &str) -> io::Result<()> {
        self.record(&format!("stop_target {name}"))
    }

    fn launch_scope(&self, desktop_id: &str) -> io::Result<()> {
        self.record(&format!("launch_scope {desktop_id}"))
    }
}

/// The session's systemd side: the user manager over D-Bus, or, in a
/// test-hooks build with `PIKKO_SESSION_NO_SYSTEMD=1`, a [`Recorder`]
/// writing to `PIKKO_SESSION_RECORD` (default
/// `$XDG_RUNTIME_DIR/pikko/systemd.calls`); there
/// `PIKKO_SESSION_FAIL_IMPORT=1` makes the import fail.
pub fn session_manager(
    app_env: Vec<(String, String)>,
    dirs: AutostartDirs,
    runtime_dir: &Path,
) -> io::Result<Box<dyn SessionManager>> {
    #[cfg(feature = "test-hooks")]
    {
        let var = |k: &str| std::env::var(k).ok();
        if var("PIKKO_SESSION_NO_SYSTEMD").as_deref() == Some("1") {
            let path = var("PIKKO_SESSION_RECORD")
                .map(PathBuf::from)
                .unwrap_or_else(|| crate::env::pikko_dir(runtime_dir).join("systemd.calls"));
            let fail = var("PIKKO_SESSION_FAIL_IMPORT").as_deref() == Some("1");
            return Ok(Box::new(Recorder::new(path, fail)));
        }
    }
    let _ = runtime_dir;
    Ok(Box::new(Systemd::connect(app_env, dirs)?))
}

/// A close-on-exec pipe: (read end, write end).
pub(crate) fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: fds is a valid array of two ints for pipe2 to fill.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 succeeded, so both fds are open and owned only here.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn from_env_uses_an_absolute_config_home() {
        let d = AutostartDirs::from_env(env(&[
            ("XDG_CONFIG_HOME", "/cfg"),
            ("HOME", "/home/a"),
            ("XDG_CONFIG_DIRS", "/etc/one:/etc/two"),
        ]));
        assert_eq!(d.user, PathBuf::from("/cfg/autostart"));
        assert_eq!(
            d.system,
            vec![
                PathBuf::from("/etc/one/autostart"),
                PathBuf::from("/etc/two/autostart")
            ]
        );
    }

    #[test]
    fn from_env_falls_back_to_home_for_a_relative_or_missing_config_home() {
        for home in [Some("relative/cfg"), Some(""), None] {
            let mut pairs = vec![("HOME", "/home/a")];
            if let Some(h) = home {
                pairs.push(("XDG_CONFIG_HOME", h));
            }
            let d = AutostartDirs::from_env(env(&pairs));
            assert_eq!(
                d.user,
                PathBuf::from("/home/a/.config/autostart"),
                "{home:?}"
            );
        }
        // Neither: a folder that does not exist, never the current directory.
        let d = AutostartDirs::from_env(env(&[]));
        assert_eq!(d.user, PathBuf::from("/nonexistent/autostart"));
    }

    #[test]
    fn from_env_defaults_the_system_folder_and_drops_relative_entries() {
        for dirs in [None, Some("")] {
            let mut pairs = vec![("HOME", "/h")];
            if let Some(v) = dirs {
                pairs.push(("XDG_CONFIG_DIRS", v));
            }
            let d = AutostartDirs::from_env(env(&pairs));
            assert_eq!(
                d.system,
                vec![PathBuf::from("/etc/xdg/autostart")],
                "{dirs:?}"
            );
        }
        let d = AutostartDirs::from_env(env(&[
            ("HOME", "/h"),
            ("XDG_CONFIG_DIRS", "rel:/etc/abs::./x:/etc/two"),
        ]));
        assert_eq!(
            d.system,
            vec![
                PathBuf::from("/etc/abs/autostart"),
                PathBuf::from("/etc/two/autostart")
            ]
        );
    }

    fn dirs_in(root: &Path) -> AutostartDirs {
        let user = root.join("user");
        let system = root.join("system");
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&system).unwrap();
        AutostartDirs {
            user,
            system: vec![system],
        }
    }

    #[test]
    fn find_prefers_the_users_copy_over_the_systems() {
        let t = tempfile::tempdir().unwrap();
        let d = dirs_in(t.path());
        fs::write(d.system[0].join("both.desktop"), "[Desktop Entry]\n").unwrap();
        fs::write(d.user.join("both.desktop"), "[Desktop Entry]\n").unwrap();
        fs::write(d.system[0].join("sys-only.desktop"), "[Desktop Entry]\n").unwrap();
        assert_eq!(d.find("both"), Some(d.user.join("both.desktop")));
        assert_eq!(
            d.find("sys-only"),
            Some(d.system[0].join("sys-only.desktop"))
        );
        assert_eq!(d.find("missing"), None);
    }

    #[test]
    fn find_refuses_ids_that_start_with_a_dot_or_hold_a_slash() {
        let t = tempfile::tempdir().unwrap();
        let d = dirs_in(t.path());
        fs::write(d.user.join(".hidden.desktop"), "[Desktop Entry]\n").unwrap();
        fs::create_dir(d.user.join("sub")).unwrap();
        fs::write(d.user.join("sub/x.desktop"), "[Desktop Entry]\n").unwrap();
        fs::write(t.path().join("outside.desktop"), "[Desktop Entry]\n").unwrap();
        for id in [".hidden", "sub/x", "../outside", "/abs", "", "a b", "x\0y"] {
            assert_eq!(d.find(id), None, "{id:?}");
        }
    }

    #[test]
    fn valid_desktop_ids() {
        for ok in ["my-app", "org.a.B", "a_b+c", "my-app@x", "9"] {
            assert!(valid_desktop_id(ok), "{ok}");
        }
        for bad in ["", ".x", "a/b", "a b", "a;b", "é"] {
            assert!(!valid_desktop_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn scope_name_escapes_dash_and_at_as_systemd_does() {
        assert_eq!(
            scope_name("my-app@x", 7),
            "app-pikko-my\\x2dapp\\x40x-7.scope"
        );
        assert_eq!(scope_name("org.a_b:c", 42), "app-pikko-org.a_b:c-42.scope");
        assert_eq!(scope_name("a+b", 1), "app-pikko-a\\x2bb-1.scope");
    }
}
