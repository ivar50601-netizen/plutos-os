//! `pikko updates`: Ubuntu toggles the apt drop-in, Mac a settings file.

use std::path::PathBuf;

use pikko_agent::platform::Platform;
use pikko_agent::text::strip_control;
use pikko_agent::updates::{self, AptState};

use crate::ago;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `on`: None shows the status. Returns the exit code.
pub fn run(on: Option<bool>) -> u8 {
    match Platform::current() {
        Platform::Linux => ubuntu(on),
        Platform::Mac => mac(on),
    }
}

fn apt_dir() -> PathBuf {
    // Tests point this elsewhere; release builds always use the real folder.
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("PIKKO_APT_CONF_DIR").filter(|d| !d.is_empty())
    {
        return PathBuf::from(d);
    }
    PathBuf::from(updates::APT_CONF_DIR)
}

fn sources_dir() -> PathBuf {
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("PIKKO_APT_SOURCES_DIR").filter(|d| !d.is_empty())
    {
        return PathBuf::from(d);
    }
    PathBuf::from(updates::APT_SOURCES_DIR)
}

/// Where the programs `now` runs live. Tests point this at fakes; release builds never do.
fn bin(name: &str) -> PathBuf {
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("PIKKO_UPDATE_BIN_DIR").filter(|d| !d.is_empty())
    {
        return PathBuf::from(d).join(name);
    }
    PathBuf::from("/usr/bin").join(name)
}

fn is_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    if cfg!(debug_assertions) && std::env::var_os("PIKKO_UPDATE_ASSUME_ROOT").is_some() {
        return true;
    }
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

/// `pikko updates channel [stable|testing]`: shows the channel, or (as root) changes it.
pub fn channel(to: Option<updates::Channel>) -> u8 {
    if Platform::current() != Platform::Linux {
        eprintln!("Update channels are for Ubuntu. On a Mac, Plutos comes from Homebrew.");
        return 1;
    }
    let (conf, sources) = (apt_dir(), sources_dir());
    let Some(to) = to else {
        println!("Channel: {}", updates::channel_state(&sources).word());
        return 0;
    };
    if let Err(e) = updates::channel_set(&conf, &sources, to) {
        eprintln!("{e}");
        return 1;
    }
    match to {
        updates::Channel::Testing => println!(
            "Okay, this computer follows the testing channel: test builds of the next Plutos arrive with the other updates. Get the first one now with: sudo pikko updates now"
        ),
        updates::Channel::Stable => println!(
            "Okay, this computer follows the stable channel. A test build that is already installed stays until the next release replaces it."
        ),
    }
    0
}

/// What `pikko-snapup prepare` prints when there is nothing to update.
const SNAPUP_NOTHING: &str = "Nothing to update.";

/// What to say after `pikko-snapup prepare` succeeded. It also succeeds when
/// it had nothing to prepare, and then no restart is needed.
fn snapup_words(out: &std::process::Output) -> String {
    let said = String::from_utf8_lossy(&out.stdout);
    if said.trim() == SNAPUP_NOTHING {
        return SNAPUP_NOTHING.to_string();
    }
    format!(
        "The update was prepared in a snapshot. Restart this computer to start it.\n{}",
        tail(out)
    )
}

/// The last few lines a program said, with control characters removed.
fn tail(out: &std::process::Output) -> String {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(6);
    strip_control(&lines[from..].join("\n"), true)
}

fn installed_pikko_version() -> Option<String> {
    let out = std::process::Command::new(bin("dpkg-query"))
        .args(["-W", "-f=${Version}", "pikko"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|v| !v.is_empty())
}

/// `pikko updates now`: refresh the package lists and install what is waiting, then say
/// what changed. On a snapshot install (the installer routes updates through pikko-snapup)
/// the update is prepared in a snapshot like the nightly one, never installed in place.
pub fn now() -> u8 {
    if Platform::current() != Platform::Linux {
        eprintln!("On a Mac, update with: brew update && brew upgrade pikko");
        return 1;
    }
    if !is_root() {
        eprintln!("Updating needs administrator rights. Run: sudo pikko updates now");
        return 1;
    }
    let before = installed_pikko_version();
    println!("Looking for updates...");
    match std::process::Command::new(bin("apt-get"))
        .args(["update", "-q"])
        .output()
    {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            eprintln!("I couldn't get the list of updates:\n{}", tail(&o));
            return 1;
        }
        Err(e) => {
            eprintln!("I couldn't run apt-get: {e}");
            return 1;
        }
    }
    let via_snapup =
        bin("pikko-snapup").exists() && apt_dir().join("53pikko-updates-via-snapup").exists();
    let run = if via_snapup {
        std::process::Command::new(bin("pikko-snapup"))
            .arg("prepare")
            .output()
    } else if bin("unattended-upgrade").exists() {
        std::process::Command::new(bin("unattended-upgrade")).output()
    } else {
        // No unattended-upgrades: upgrade the Pikko packages that are installed.
        let names = std::process::Command::new(bin("dpkg-query"))
            .args(["-W", "-f=${Package}\\n", "pikko*"])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut c = std::process::Command::new(bin("apt-get"));
        c.args(["-y", "install", "--only-upgrade"]).args(names);
        c.output()
    };
    let out = match run {
        Ok(o) => o,
        Err(e) => {
            eprintln!("I couldn't start the update: {e}");
            return 1;
        }
    };
    if !out.status.success() {
        eprintln!("The update did not finish:\n{}", tail(&out));
        return 1;
    }
    if via_snapup {
        println!("{}", snapup_words(&out));
        return 0;
    }
    match (before, installed_pikko_version()) {
        (Some(a), Some(b)) if a != b => println!("Plutos updated from {a} to {b}."),
        (_, Some(b)) => println!("Plutos is up to date ({b})."),
        _ => println!("The update finished."),
    }
    0
}

fn ubuntu(on: Option<bool>) -> u8 {
    let dir = apt_dir();
    if let Some(on) = on {
        if let Err(e) = updates::apt_set(&dir, on) {
            eprintln!("{e}");
            return 1;
        }
        println!(
            "{}",
            if on {
                "Okay, automatic updates are on."
            } else {
                "Okay, automatic updates are off. Get updates with: sudo apt update && sudo apt upgrade"
            }
        );
        return 0;
    }
    let state = match updates::apt_state(&dir) {
        AptState::On => "on (installed by unattended-upgrades)",
        AptState::Off => "off (turn on with: sudo pikko updates on)",
        AptState::Missing => "not set up (Plutos wasn't installed from the Plutos apt package)",
    };
    println!("Automatic updates: {state}");
    println!("Channel: {}", updates::channel_state(&sources_dir()).word());
    println!("Version: {VERSION}");
    let snapup = if cfg!(debug_assertions)
        && let Some(p) = std::env::var_os("PIKKO_SNAPUP_STATUS").filter(|p| !p.is_empty())
    {
        PathBuf::from(p)
    } else {
        PathBuf::from(updates::SNAPUP_STATUS_PATH)
    };
    match updates::snapup_status(&snapup) {
        Some(s) => {
            println!("{}", s.safety_line());
            if s.warn_security_pause {
                println!("No security update has been installed for over 14 days.");
            }
        }
        None => println!("Safety: Plutos packages only"),
    }
    let stamp = std::fs::metadata("/var/lib/apt/periodic/unattended-upgrades-stamp")
        .and_then(|m| m.modified());
    match stamp
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    {
        Some(t) => println!("Last automatic update run: {}", ago(t.as_secs())),
        None => println!("Last automatic update run: not yet"),
    }
    if !std::path::Path::new("/usr/bin/unattended-upgrade").exists() {
        println!(
            "unattended-upgrades isn't installed, so nothing updates on its own. Install it with: sudo apt install unattended-upgrades"
        );
    } else if let Some(period) = periodic_setting()
        && period != "1"
    {
        println!(
            "Ubuntu's daily automatic upgrades are not on (APT::Periodic::Unattended-Upgrade is \"{}\"). Turn them on with: sudo dpkg-reconfigure -plow unattended-upgrades",
            strip_control(&period, false)
        );
    }
    0
}

/// APT::Periodic::Unattended-Upgrade from `apt-config dump` ("0" when unset),
/// or None if apt-config can't be run.
fn periodic_setting() -> Option<String> {
    let out = std::process::Command::new("/usr/bin/apt-config")
        .arg("dump")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(
        updates::unattended_upgrade_period(&String::from_utf8_lossy(&out.stdout))
            .unwrap_or_else(|| "0".into()),
    )
}

fn mac(on: Option<bool>) -> u8 {
    let Some(settings) = updates::settings_path() else {
        eprintln!("I couldn't find your home folder.");
        return 1;
    };
    if let Some(on) = on {
        if let Err(e) = updates::save_auto_updates(&settings, on) {
            eprintln!("I couldn't save that: {e}");
            return 1;
        }
        println!(
            "{}",
            if on {
                "Okay, automatic updates are on."
            } else {
                "Okay, automatic updates are off. Get updates with: brew upgrade pikko"
            }
        );
        return 0;
    }
    let state = if updates::load_auto_updates(&settings) {
        "on"
    } else {
        "off"
    };
    println!("Automatic updates: {state}");
    println!("Version: {VERSION}");
    match updates::status_path().and_then(|p| updates::load_status(&p)) {
        Some(s) => println!(
            "Last check: {}: {}",
            ago(s.checked_at_unix),
            strip_control(&s.outcome.words(), false)
        ),
        None => println!("Last check: not yet"),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::snapup_words;
    use std::os::unix::process::ExitStatusExt;

    fn said(stdout: &str) -> std::process::Output {
        std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn nothing_to_update_asks_for_no_restart() {
        assert_eq!(
            snapup_words(&said("Nothing to update.\n")),
            "Nothing to update."
        );
    }

    #[test]
    fn a_prepared_update_asks_for_a_restart() {
        for line in [
            "Ready for the next restart: 7 (4 packages).",
            "An update is already ready for the next restart: 7.",
        ] {
            let words = snapup_words(&said(&format!("{line}\n")));
            assert!(
                words.starts_with("The update was prepared in a snapshot."),
                "{words}"
            );
            assert!(words.contains("Restart this computer"), "{words}");
            assert!(words.ends_with(line), "{words}");
        }
    }
}
