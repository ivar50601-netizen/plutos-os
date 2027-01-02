//! `pikko updates status|on|off` works without the daemon.

use std::path::Path;
use std::process::Command;

fn pikko(env: &[(&str, &Path)], args: &[&str]) -> (i32, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pikko"));
    // No socket anywhere: these commands must not need the daemon.
    cmd.env_remove("PIKKO_SOCKET")
        .env_remove("XDG_RUNTIME_DIR")
        .env_remove("XDG_CONFIG_HOME");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.args(args).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;

    #[test]
    fn status_shows_on_version_and_no_check_yet() {
        let home = tempfile::tempdir().unwrap();
        let (code, out) = pikko(&[("HOME", home.path())], &["updates", "status"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("Automatic updates: on"), "{out}");
        assert!(out.contains(env!("CARGO_PKG_VERSION")), "{out}");
        assert!(out.contains("Last check: not yet"), "{out}");
        // Plain `pikko updates` is the same as status.
        assert_eq!(pikko(&[("HOME", home.path())], &["updates"]).1, out);
    }

    #[test]
    fn off_and_on_write_the_settings_file() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".config/pikko/updates.toml");
        let (code, out) = pikko(&[("HOME", home.path())], &["updates", "off"]);
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "auto_updates = false\n"
        );
        assert!(
            pikko(&[("HOME", home.path())], &["updates", "status"])
                .1
                .contains("Automatic updates: off")
        );
        pikko(&[("HOME", home.path())], &["updates", "on"]);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "auto_updates = true\n"
        );
    }

    #[test]
    fn status_reports_the_last_check() {
        let home = tempfile::tempdir().unwrap();
        let status = pikko_agent::updates::UpdateStatus {
            checked_at_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            current: "0.2.0".into(),
            latest: Some("0.2.0".into()),
            outcome: pikko_agent::updates::CheckOutcome::CheckFailed {
                message: "no answer\u{1b}[31m".into(),
            },
        };
        pikko_agent::updates::save_status(
            &home.path().join("Library/Caches/pikko/update-status.json"),
            &status,
        )
        .unwrap();
        let (_, out) = pikko(&[("HOME", home.path())], &["updates", "status"]);
        assert!(
            out.contains("Last check: just now: couldn't check for updates: no answer"),
            "{out}"
        );
        assert!(
            !out.contains('\u{1b}'),
            "control characters are stripped: {out:?}"
        );
    }
}

#[cfg(target_os = "linux")]
mod ubuntu {
    use super::*;
    use pikko_agent::updates::{APT_DROPIN, APT_DROPIN_CONTENT, APT_DROPIN_DISABLED};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn status_off_and_on_use_the_apt_drop_in() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join(APT_DROPIN), APT_DROPIN_CONTENT).unwrap();
        let env = [("PIKKO_APT_CONF_DIR", d)];
        let (code, out) = pikko(&env, &["updates", "status"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("Automatic updates: on"), "{out}");
        assert!(out.contains(env!("CARGO_PKG_VERSION")), "{out}");

        let (code, out) = pikko(&env, &["updates", "off"]);
        assert_eq!(code, 0, "{out}");
        assert!(d.join(APT_DROPIN_DISABLED).exists() && !d.join(APT_DROPIN).exists());
        assert!(
            pikko(&env, &["updates"])
                .1
                .contains("Automatic updates: off")
        );

        pikko(&env, &["updates", "on"]);
        assert!(d.join(APT_DROPIN).exists() && !d.join(APT_DROPIN_DISABLED).exists());
    }

    #[test]
    fn without_root_it_says_to_use_sudo() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join(APT_DROPIN), APT_DROPIN_CONTENT).unwrap();
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let root = std::fs::write(d.join("probe"), b"").is_ok();
        let (code, out) = pikko(&[("PIKKO_APT_CONF_DIR", d)], &["updates", "off"]);
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !root {
            assert_eq!(code, 1, "{out}");
            assert!(out.contains("sudo pikko updates off"), "{out}");
        }
    }

    #[test]
    fn without_the_package_it_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let (code, out) = pikko(
            &[("PIKKO_APT_CONF_DIR", dir.path())],
            &["updates", "status"],
        );
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("not set up"), "{out}");
    }

    /// A directory of fake programs for `pikko updates now`: each one appends its argv to
    /// `calls.log`. dpkg-query reports the version in `version` (changed by the fake upgrader).
    fn fake_bin(upgrader: &str, new_version: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::write(p.join("version"), "0.4.0~test202612131200").unwrap();
        let script = |name: &str, body: &str| {
            let f = p.join(name);
            std::fs::write(
                &f,
                format!(
                    "#!/bin/sh\necho \"{name} $*\" >> \"{}/calls.log\"\n{body}\n",
                    p.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script("apt-get", "exit 0");
        script("dpkg-query", &format!("cat \"{}/version\"", p.display()));
        script(
            upgrader,
            &format!(
                "printf '%s' '{new_version}' > \"{}/version\"; echo done",
                p.display()
            ),
        );
        d
    }

    fn now_env<'a>(bin: &'a Path, conf: &'a Path) -> Vec<(&'a str, &'a Path)> {
        vec![("PIKKO_UPDATE_BIN_DIR", bin), ("PIKKO_APT_CONF_DIR", conf)]
    }

    #[test]
    fn channel_shows_and_switches_and_status_names_it() {
        let conf = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        std::fs::write(conf.path().join(APT_DROPIN), APT_DROPIN_CONTENT).unwrap();
        let env = [
            ("PIKKO_APT_CONF_DIR", conf.path()),
            ("PIKKO_APT_SOURCES_DIR", src.path()),
        ];
        assert_eq!(
            pikko(&env, &["updates", "channel"]).1.trim(),
            "Channel: stable"
        );
        assert!(
            pikko(&env, &["updates", "status"])
                .1
                .contains("Channel: stable")
        );

        let (code, out) = pikko(&env, &["updates", "channel", "testing"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("testing channel"), "{out}");
        assert_eq!(
            pikko(&env, &["updates", "channel"]).1.trim(),
            "Channel: testing"
        );
        assert!(
            pikko(&env, &["updates", "status"])
                .1
                .contains("Channel: testing")
        );
        let list = std::fs::read_to_string(src.path().join("pikko-testing.sources")).unwrap();
        assert!(list.contains("Suites: testing"), "{list}");

        let (code, out) = pikko(&env, &["updates", "channel", "stable"]);
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            pikko(&env, &["updates", "channel"]).1.trim(),
            "Channel: stable"
        );
        assert!(!src.path().join("pikko-testing.sources").exists());

        let (code, out) = pikko(&env, &["updates", "channel", "nightly"]);
        assert_ne!(code, 0, "{out}");
    }

    #[test]
    fn channel_without_root_says_to_use_sudo() {
        let conf = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        std::fs::set_permissions(src.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let root = std::fs::write(src.path().join("probe"), b"").is_ok();
        let (code, out) = pikko(
            &[
                ("PIKKO_APT_CONF_DIR", conf.path()),
                ("PIKKO_APT_SOURCES_DIR", src.path()),
            ],
            &["updates", "channel", "testing"],
        );
        std::fs::set_permissions(src.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        if !root {
            assert_eq!(code, 1, "{out}");
            assert!(out.contains("sudo pikko updates"), "{out}");
        }
    }

    #[test]
    fn now_refreshes_then_upgrades_and_reports_the_new_version() {
        let conf = tempfile::tempdir().unwrap();
        let bin = fake_bin("unattended-upgrade", "0.4.0~test202612131300");
        let mut env = now_env(bin.path(), conf.path());
        env.push(("PIKKO_UPDATE_ASSUME_ROOT", conf.path()));
        let (code, out) = pikko(&env, &["updates", "now"]);
        assert_eq!(code, 0, "{out}");
        assert!(
            out.contains("Plutos updated from 0.4.0~test202612131200 to 0.4.0~test202612131300."),
            "{out}"
        );
        let calls = std::fs::read_to_string(bin.path().join("calls.log")).unwrap();
        assert!(calls.starts_with("dpkg-query"), "{calls}");
        assert!(calls.contains("apt-get update -q"), "{calls}");
        assert!(calls.contains("unattended-upgrade"), "{calls}");
        // Nothing waiting: it says so.
        let (code, out) = pikko(&env, &["updates", "now"]);
        assert_eq!(code, 0, "{out}");
        assert!(
            out.contains("Plutos is up to date (0.4.0~test202612131300)."),
            "{out}"
        );
    }

    #[test]
    fn now_without_unattended_upgrades_upgrades_the_pikko_packages_with_apt() {
        let conf = tempfile::tempdir().unwrap();
        let bin = fake_bin("apt-get-never", "x");
        // apt-get both refreshes and upgrades here.
        let p = bin.path();
        let f = p.join("apt-get");
        std::fs::write(&f, format!("#!/bin/sh\necho \"apt-get $*\" >> \"{0}/calls.log\"\ncase \"$1\" in -y) printf '%s' 0.4.0~test2 > \"{0}/version\";; esac\nexit 0\n", p.display())).unwrap();
        let mut env = now_env(p, conf.path());
        env.push(("PIKKO_UPDATE_ASSUME_ROOT", conf.path()));
        let (code, out) = pikko(&env, &["updates", "now"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("Plutos updated from"), "{out}");
        let calls = std::fs::read_to_string(p.join("calls.log")).unwrap();
        assert!(
            calls.contains("apt-get -y install --only-upgrade"),
            "{calls}"
        );
    }

    #[test]
    fn now_goes_through_the_snapshot_updater_when_the_installer_routed_updates_there() {
        let conf = tempfile::tempdir().unwrap();
        std::fs::write(conf.path().join("53pikko-updates-via-snapup"), "").unwrap();
        let bin = fake_bin("pikko-snapup", "0.4.0~test202612131200");
        let mut env = now_env(bin.path(), conf.path());
        env.push(("PIKKO_UPDATE_ASSUME_ROOT", conf.path()));
        let (code, out) = pikko(&env, &["updates", "now"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("prepared in a snapshot"), "{out}");
        let calls = std::fs::read_to_string(bin.path().join("calls.log")).unwrap();
        assert!(calls.contains("pikko-snapup prepare"), "{calls}");
        assert!(!calls.contains("unattended-upgrade"), "{calls}");
    }

    #[test]
    fn now_through_the_snapshot_updater_with_nothing_to_update_asks_for_no_restart() {
        let conf = tempfile::tempdir().unwrap();
        std::fs::write(conf.path().join("53pikko-updates-via-snapup"), "").unwrap();
        let bin = fake_bin("pikko-snapup", "0.4.0~test202612131200");
        // What the real pikko-snapup prints when it has nothing to prepare.
        let f = bin.path().join("pikko-snapup");
        std::fs::write(&f, "#!/bin/sh\necho 'Nothing to update.'\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut env = now_env(bin.path(), conf.path());
        env.push(("PIKKO_UPDATE_ASSUME_ROOT", conf.path()));
        let (code, out) = pikko(&env, &["updates", "now"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("Nothing to update."), "{out}");
        assert!(!out.contains("Restart"), "{out}");
        assert!(!out.contains("prepared"), "{out}");
    }

    #[test]
    fn now_says_what_failed_and_exits_1() {
        let conf = tempfile::tempdir().unwrap();
        let bin = fake_bin("unattended-upgrade", "x");
        let f = bin.path().join("apt-get");
        std::fs::write(
            &f,
            "#!/bin/sh\necho 'Temporary failure resolving' >&2\nexit 100\n",
        )
        .unwrap();
        let mut env = now_env(bin.path(), conf.path());
        env.push(("PIKKO_UPDATE_ASSUME_ROOT", conf.path()));
        let (code, out) = pikko(&env, &["updates", "now"]);
        assert_eq!(code, 1, "{out}");
        assert!(
            out.contains("couldn't get the list of updates") && out.contains("Temporary failure"),
            "{out}"
        );
    }

    #[test]
    fn now_without_root_says_to_use_sudo() {
        let conf = tempfile::tempdir().unwrap();
        let bin = fake_bin("unattended-upgrade", "x");
        let (code, out) = pikko(&now_env(bin.path(), conf.path()), &["updates", "now"]);
        let root = std::fs::metadata("/proc/self")
            .map(|m| std::os::unix::fs::MetadataExt::uid(&m) == 0)
            .unwrap_or(false);
        if !root {
            assert_eq!(code, 1, "{out}");
            assert!(out.contains("sudo pikko updates now"), "{out}");
            assert!(!bin.path().join("calls.log").exists(), "nothing ran");
        }
    }
}
