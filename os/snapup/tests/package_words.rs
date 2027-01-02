//! The package descriptions say what installing them changes (#506). Before anyone switches to
//! Plutos, the packages pikko-os brings in already change the computer for every person on it:
//! pikko-system's watchdog (snapup/data/pikko-watchdog.conf), pikko-desktop's text smoothing,
//! journal settings, GNOME font defaults and login-screen session, pikko's assistant (enabled for
//! every login by core/packaging/debian/postinst) and its automatic-updates file
//! (core/packaging/apt/52pikko-auto-updates, which also arms pikko-snapup.timer), pikko-apps'
//! launchers, and pikko-labwc, which replaces Ubuntu's labwc. Neither package may claim that
//! installing it "changes nothing", or count the changes.

use std::path::{Path, PathBuf};

fn packaging() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../packaging")
}

fn read(rel: &str) -> String {
    let p = packaging().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The words people read: the control file's Description and the README.
fn words(pkg: &str) -> Vec<(String, String)> {
    ["control.in", "README"]
        .iter()
        .map(|f| (format!("{pkg}/{f}"), read(&format!("{pkg}/{f}"))))
        .collect()
}

#[test]
fn no_package_that_changes_settings_claims_to_change_nothing() {
    for pkg in ["pikko-os", "pikko-system"] {
        for (name, text) in words(pkg) {
            let flat = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            assert!(
                !flat.contains("changes nothing"),
                "{name} still says installing it changes nothing"
            );
            // The second sign-in screen is described only by what its polkit rule allows.
            assert!(
                !flat.contains("password for every account"),
                "{name} still has the old sign-in screen wording"
            );
            for count in ["three settings", "two things", "three things"] {
                assert!(
                    !flat.contains(count),
                    "{name} counts the changes: {count:?}"
                );
            }
        }
    }
}

#[test]
fn pikko_system_says_it_turns_on_the_watchdog() {
    assert!(read("pikko-system/install.list").contains("pikko-watchdog.conf"));
    for (name, text) in words("pikko-system") {
        let flat = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        for needed in ["watchdog", "unbounded", "every hour"] {
            assert!(flat.contains(needed), "{name} does not mention {needed:?}");
        }
    }
}

#[test]
fn pikko_os_says_what_its_packages_change_before_the_switch() {
    for (name, text) in words("pikko-os") {
        let flat = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        for needed in [
            "pikko-convert",
            "watchdog",
            "text is drawn",
            "system log",
            "assistant",
            "automatic updates",
            "every hour",
            "app grid",
            "login screen",
            "fonts",
            "labwc",
            // 50-pikko-greeter-switch.rules: any signed-in person may open a second sign-in screen
            "second sign-in screen",
            "without a password",
        ] {
            assert!(flat.contains(needed), "{name} does not mention {needed:?}");
        }
    }
}

#[test]
fn the_descriptions_keep_the_control_file_format() {
    for pkg in ["pikko-os", "pikko-system"] {
        let control = read(&format!("{pkg}/control.in"));
        let mut lines = control
            .lines()
            .skip_while(|l| !l.starts_with("Description:"));
        assert!(lines.next().is_some(), "{pkg}: no Description");
        for l in lines {
            assert!(
                l.starts_with(' ') && l.trim() != "",
                "{pkg}: description line {l:?} must start with a space (a blank line is \" .\")"
            );
            assert!(l.len() <= 80, "{pkg}: description line too long: {l:?}");
        }
    }
}
