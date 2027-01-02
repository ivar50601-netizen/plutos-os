//! Plutos recovery: a plain numbered menu on the first console (R7). It must work when the
//! desktop it repairs does not, so there is no desktop, no WebKit and no root shell here.
//! Every choice asks for `y` first; anything else leaves the machine as it was.
pub mod menu;

pub use menu::{Action, Choice, MachineFacts, menu};

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A person who can sign in on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub home: PathBuf,
}

/// Runs a program with a fixed argv and says whether it succeeded. Tests record argv instead.
pub trait Runner {
    fn run(&self, argv: &[String]) -> io::Result<bool>;
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, argv: &[String]) -> io::Result<bool> {
        let Some((prog, rest)) = argv.split_first() else {
            return Err(io::Error::other("empty command"));
        };
        Ok(std::process::Command::new(prog)
            .args(rest)
            .status()?
            .success())
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Choice 2. Fixed argv, no input from the person.
pub fn repair_packages(r: &dyn Runner) -> io::Result<bool> {
    // `dpkg --configure -a` first; if it fails, or cannot even start, the second step still
    // gets its chance.
    let first = r.run(&s(&["dpkg", "--configure", "-a"])).unwrap_or(false);
    let second = r.run(&s(&["apt-get", "-f", "install"]))?;
    Ok(first && second)
}

/// Choice 5. `login <user>` and nothing else: the console asks for the password, and there is
/// no root shell. Refuses anyone who is not a listed person.
pub fn terminal_argv(users: &[User], chosen: &str) -> Option<Vec<String>> {
    users
        .iter()
        .find(|u| u.name == chosen)
        .map(|u| vec!["login".to_string(), u.name.clone()])
}

/// Choice 4: Task 9's undo. We are root on the recovery console, so the helper path is the
/// same program `sudo pikko-convert --undo` runs.
pub fn undo_argv() -> Vec<String> {
    s(&["pikko-convert", "--undo"])
}

/// Choice 1. Only an id that `pikko-snapup list` gave us.
pub fn rollback_argv(id: &str) -> Vec<String> {
    s(&["pikko-snapup", "rollback", id])
}

pub fn reboot_argv() -> Vec<String> {
    s(&["systemctl", "reboot"])
}

/// People who can sign in: the `/etc/passwd` lines with a home directory that exists and a
/// user number of 1000 or more (root and system accounts are not offered).
pub fn users_from_passwd(passwd: &str) -> Vec<User> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            let uid: u32 = f[2].parse().ok()?;
            let shell = f[6];
            if !(1000..60000).contains(&uid)
                || shell.ends_with("nologin")
                || shell.ends_with("/false")
                || !Path::new(f[5]).is_dir()
            {
                return None;
            }
            Some(User {
                name: f[0].to_string(),
                home: PathBuf::from(f[5]),
            })
        })
        .collect()
}

/// The date for names and for the list: `2026-12-04`.
pub fn plain_date(unix: u64) -> String {
    chrono::DateTime::from_timestamp(unix as i64, 0)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown date".into())
}

/// A longer plain date for the list of saved versions, e.g. `4 December 2026, 03:12 (UTC)`.
pub fn friendly_date(unix: u64) -> String {
    chrono::DateTime::from_timestamp(unix as i64, 0)
        .map(|d| d.format("%-d %B %Y, %H:%M (UTC)").to_string())
        .unwrap_or_else(|| "unknown date".into())
}

/// Choice 3, files part: move `~/.config/pikko` to `~/.config/pikko.reset-<date>`. A rename in
/// the same directory: nothing is copied or deleted, and nothing else in the home is touched.
/// If that name is taken, `-2`, `-3`... is added. Returns the new path, or None when there was
/// nothing to move.
pub fn move_settings_aside(home: &Path, date: &str) -> io::Result<Option<PathBuf>> {
    let config = home.join(".config");
    let from = config.join("pikko");
    if fs::symlink_metadata(&from).is_err() {
        return Ok(None);
    }
    let mut to = config.join(format!("pikko.reset-{date}"));
    let mut n = 2;
    while fs::symlink_metadata(&to).is_ok() {
        to = config.join(format!("pikko.reset-{date}-{n}"));
        n += 1;
    }
    fs::rename(&from, &to)?;
    Ok(Some(to))
}

/// Choice 3, dconf part: reset the `org.pikkoos.*` keys for one person, as that person, in a
/// short-lived session bus. Failure is reported but never undoes the file move.
pub fn dconf_reset_argv(user: &User) -> Vec<String> {
    vec![
        "runuser".into(),
        "-u".into(),
        user.name.clone(),
        "--".into(),
        "env".into(),
        format!("HOME={}", user.home.display()),
        "dbus-run-session".into(),
        "--".into(),
        "dconf".into(),
        "reset".into(),
        "-f".into(),
        "/org/pikkoos/".into(),
    ]
}

/// What happened for one person, in plain words.
pub fn reset_user(user: &User, date: &str, r: &dyn Runner) -> String {
    let moved = match move_settings_aside(&user.home, date) {
        Ok(Some(p)) => format!("kept the old settings as {}", p.display()),
        Ok(None) => "had no saved settings to move".to_string(),
        Err(e) => {
            return format!(
                "{}: could not move the settings ({e}); nothing was changed.",
                user.name
            );
        }
    };
    let keys = match r.run(&dconf_reset_argv(user)) {
        Ok(true) => "reset the desktop options",
        _ => "could not reset the desktop options (the files are safe)",
    };
    format!("{}: {moved}; {keys}.", user.name)
}

/// Facts for the menu, read from this machine.
pub fn gather_facts(list_json: Option<&str>) -> MachineFacts {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    MachineFacts {
        root_is_btrfs: root_is_btrfs(&mountinfo),
        saved_versions: saved_versions(list_json).len(),
        converted: Path::new(pikko_converted_journal()).exists(),
    }
}

fn pikko_converted_journal() -> &'static str {
    "/var/lib/pikko/conversion.json"
}

pub fn root_is_btrfs(mountinfo: &str) -> bool {
    mountinfo.lines().any(|l| {
        let f: Vec<&str> = l.split(' ').collect();
        // id parent maj:min root mountpoint opts [optional...] - fstype source superopts
        f.get(4) == Some(&"/")
            && f.iter().position(|x| *x == "-").and_then(|i| f.get(i + 1)) == Some(&"btrfs")
    })
}

/// Saved versions from `pikko-snapup list --json`, newest first as the tool gives them.
pub fn saved_versions(list_json: Option<&str>) -> Vec<pikko_snapup::HistoryRow> {
    list_json
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default()
}
