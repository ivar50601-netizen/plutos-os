//! `pikko-snapup`: snapshot updates and the boot-report verbs used by the systemd units.
//!   pikko-snapup rollback-pikko <version>  root only; Pikko packages only, held 7 days
//!   pikko-snapup prepare | confirm | discard | rollback <id>   root only (polkit action org.pikkoos.snapup)
//!   pikko-snapup run | restart-tonight  timer units: prepare in the window; restart tonight when idle and on power
//!   pikko-snapup tonight [--can]        record "restart tonight" (polkit org.pikkoos.snapup.tonight); --can: exit 0 if offered
//!   pikko-snapup firmware-apply         root only; refuses on battery
//!   pikko-snapup drop-stale            shutdown hook: forget a prepared update the root has outgrown,
//!                                      or carry what was saved into it and make it the next start
//!   pikko-snapup emergency             emergency.service/rescue.service drop-in: fail a pending try, restart
//!   pikko-snapup guard                 timer: restart a pending root that never confirmed
//!   pikko-snapup list [--json] | status [--json]
//!   pikko-snapup mark-clean-shutdown   system unit ExecStop: write the clean-shutdown marker
//!   pikko-snapup boot-report           system unit ExecStart: read and remove the marker, write the report
//!   pikko-snapup boot-note             user unit: send at most one notification from the report,
//!                                      and (hourly timer) once a day that an update waits 3+ days
//! Test overrides: PIKKO_VAR (default /var/lib/pikko) and PIKKO_BOOT_REPORT (default /run/pikko/boot-report.json).
use pikko_os_core::SystemRunner;
use pikko_snapup::backend::{self, Ctx, Prepared};
use pikko_snapup::bootreport::{self, Paths};
use pikko_snapup::{modes, schedule};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let var = std::env::var_os("PIKKO_VAR").map(PathBuf::from);
    let paths = var
        .as_deref()
        .map(Paths::under)
        .unwrap_or_else(Paths::system);
    let report_path = std::env::var_os("PIKKO_BOOT_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(bootreport::REPORT_PATH));
    let args: Vec<String> = std::env::args().collect();
    let verb = args.get(1).cloned().unwrap_or_default();
    let rest: Vec<&str> = args.iter().skip(2).map(String::as_str).collect();
    if matches!(
        verb.as_str(),
        "prepare"
            | "confirm"
            | "discard"
            | "rollback"
            | "rollback-pikko"
            | "guard"
            | "drop-stale"
            | "emergency"
            | "__inner"
    ) {
        return snap_verb(&verb, &rest);
    }
    if matches!(
        verb.as_str(),
        "run" | "restart-tonight" | "tonight" | "firmware-apply"
    ) {
        return sched_verb(&verb, &rest);
    }
    if matches!(verb.as_str(), "list" | "status") {
        return read_verb(&verb, &rest);
    }
    let result = match verb.as_str() {
        "mark-clean-shutdown" => bootreport::mark_clean_shutdown(&paths.clean_marker),
        "boot-report" => bootreport::collect(&paths).and_then(|mut r| {
            let ctx = Ctx::from_env();
            r.left_behind =
                bootreport::take_left_behind(&ctx.left_behind_file(), &backend::running_root(&ctx));
            bootreport::save_report(&r, &report_path)
        }),
        "boot-note" => boot_note(&report_path),
        _ => {
            eprintln!(
                "usage: pikko-snapup prepare | run | tonight [--can] | firmware-apply | list [--json] | status [--json] | confirm | discard | rollback <id>"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pikko-snapup {verb}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Once per boot: the "sent" marker lives in the user's runtime dir, which is cleared at boot.
/// Also, at most once a day, that an update has waited more than 3 days for a restart
/// (`bootreport::waiting_note_due`); the session's timer runs this every hour for that.
fn boot_note(report_path: &std::path::Path) -> std::io::Result<()> {
    let sent =
        std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("pikko-boot-note-sent"));
    let boot = if sent.as_ref().is_some_and(|s| s.exists()) {
        None
    } else {
        bootreport::load_report(report_path).and_then(|r| bootreport::note_for(&r))
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let waiting_sent = waiting_note_file();
    let last_sent = waiting_sent
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| t.trim().parse::<u64>().ok());
    let waiting = bootreport::waiting_note_due(
        backend::waiting_since(&Ctx::from_env(), &SystemRunner),
        last_sent,
        now,
    );
    let told_boot = boot.is_some();
    let Some(note) = bootreport::note_with_waiting(boot, waiting) else {
        return Ok(());
    };
    let status = Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
        ])
        .args([
            "org.freedesktop.Notifications",
            "Notify",
            "susssasa{sv}i",
            "Plutos OS",
            "0",
            "",
            &note.summary,
            &note.body,
            "0",
            "0",
            "10000",
        ])
        .stdout(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(
            "the notification service did not take the note",
        ));
    }
    if let (true, Some(s)) = (told_boot, sent) {
        std::fs::write(s, b"1\n")?;
    }
    if let (true, Some(f)) = (waiting, waiting_sent) {
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(f, format!("{now}\n"))?;
    }
    Ok(())
}

/// When the waiting notice was last shown, in the person's own state folder (it outlives a
/// restart, so a power cut does not show it twice in a day).
fn waiting_note_file() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("pikko/update-waiting-note"))
}

fn is_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self")
        .map(|m| m.uid() == 0)
        .unwrap_or(false)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("pikko-snapup: {msg}");
    ExitCode::FAILURE
}

/// The verbs that change the machine: root only (the polkit action runs this binary as root).
fn snap_verb(verb: &str, rest: &[&str]) -> ExitCode {
    if !is_root() {
        return fail("this needs administrator rights (use the Plutos settings, or pkexec)");
    }
    let ctx = Ctx::from_env();
    let r = SystemRunner;
    match (verb, rest) {
        ("prepare", []) => match backend::prepare(&ctx, &r) {
            Ok(Prepared::Ready(s)) => {
                println!("Ready for the next restart: {} ({}).", s.id, s.summary);
                ExitCode::SUCCESS
            }
            Ok(Prepared::NothingToDo) => {
                println!("Nothing to update.");
                ExitCode::SUCCESS
            }
            Ok(Prepared::AlreadyPrepared(id)) => {
                println!("An update is already ready for the next restart: {id}.");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ("guard", []) => match backend::pending_unconfirmed(&ctx, &r) {
            Ok(true) => Command::new("systemctl")
                .arg("reboot")
                .status()
                .map_or_else(fail, |_| ExitCode::SUCCESS),
            Ok(false) => ExitCode::SUCCESS,
            Err(e) => fail(e),
        },
        ("emergency", []) => {
            // The boot area may be missing or read-only here; try to get it writable first.
            let _ = Command::new("mount").arg("/boot").status();
            let _ = Command::new("mount")
                .args(["-o", "remount,rw", "/boot"])
                .status();
            match backend::fail_pending_try(&ctx, &r) {
                Ok(true) => {
                    println!(
                        "This start of the update did not work; going back to the last good version."
                    );
                    Command::new("systemctl")
                        .arg("reboot")
                        .status()
                        .map_or_else(fail, |_| ExitCode::SUCCESS)
                }
                Ok(false) => ExitCode::SUCCESS,
                Err(e) => fail(e),
            }
        }
        ("drop-stale", []) => {
            // Only where full snapshots are on; elsewhere there is nothing prepared.
            if !ctx.var.join("snapup/enabled").exists() {
                return ExitCode::SUCCESS;
            }
            match backend::drop_if_stale(&ctx, &r) {
                Ok(backend::Waiting::Dropped(id)) => {
                    println!("The prepared update {id} was out of date and is dropped.");
                    ExitCode::SUCCESS
                }
                Ok(backend::Waiting::Carried { id, count }) => {
                    println!(
                        "The prepared update {id} now has what was saved since it was made ({count} changes)."
                    );
                    ExitCode::SUCCESS
                }
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => fail(e),
            }
        }
        ("confirm", []) => backend::confirm(&ctx, &r).map_or_else(fail, |_| ExitCode::SUCCESS),
        ("discard", []) => match backend::discard(&ctx, &r) {
            Ok(Some(id)) => {
                println!("Discarded {id}.");
                ExitCode::SUCCESS
            }
            Ok(None) => {
                println!("No update was waiting.");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ("rollback", [id]) => backend::rollback(&ctx, &r, id).map_or_else(fail, |names| {
            println!("The next start uses {id}.");
            if let Some(words) = pikko_snapup::status::left_behind_words(names.as_deref(), false) {
                println!("{words}");
            }
            ExitCode::SUCCESS
        }),
        ("rollback-pikko", [version]) => {
            match pikko_snapup::pikko_only::rollback_pikko(&ctx, &r, version) {
                Ok(names) => {
                    println!(
                        "Plutos's own parts ({}) are back at {version} and held for 7 days.",
                        names.len()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        ("__inner", [id]) => {
            if std::env::var_os("PIKKO_SNAPUP_INNER").is_none() || !backend::valid_id(id) {
                return fail("internal step: not for direct use");
            }
            pikko_snapup::chroot::inner(&ctx, &r, id).map_or_else(fail, |_| ExitCode::SUCCESS)
        }
        _ => {
            eprintln!(
                "usage: pikko-snapup prepare | confirm | discard | rollback <id> | rollback-pikko <version>"
            );
            ExitCode::from(2)
        }
    }
}

fn read_verb(verb: &str, rest: &[&str]) -> ExitCode {
    let json = match rest {
        [] => false,
        ["--json"] => true,
        _ => {
            eprintln!("usage: pikko-snapup {verb} [--json]");
            return ExitCode::from(2);
        }
    };
    let ctx = Ctx::from_env();
    if verb == "list" {
        let rows = backend::list(&ctx);
        if json {
            println!("{}", serde_json::to_string(&rows).unwrap_or_default());
        } else if rows.is_empty() {
            println!("No saved versions yet.");
        } else {
            for h in rows {
                println!("{}  {}  kernel {}", h.id, h.summary, h.kernel);
            }
        }
        return ExitCode::SUCCESS;
    }
    match backend::status(&ctx, &SystemRunner) {
        Ok(st) => {
            if json {
                println!("{}", serde_json::to_string(&st).unwrap_or_default());
            } else {
                match &st.prepared {
                    Some(p) if st.stale => println!(
                        "An update was prepared ({}), but it is out of date; it will be redone.",
                        p.id
                    ),
                    Some(p) => println!("An update is ready for the next restart: {}.", p.summary),
                    None => println!("No update is waiting."),
                }
                if !st.words.is_empty() {
                    println!("{}", st.words);
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

fn busctl_get(dest: &str, path: &str, iface: &str, prop: &str) -> Option<String> {
    let out = Command::new("busctl")
        .args(["get-property", dest, path, iface, prop])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// logind IdleHint: true only when it says so. Unknown counts as not idle (never forced).
fn idle_hint() -> bool {
    busctl_get(
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "IdleHint",
    )
    .is_some_and(|v| v == "b true")
}

/// NetworkManager `Metered`. Unknown counts as not metered only when NetworkManager is absent.
fn metered() -> bool {
    busctl_get(
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
        "Metered",
    )
    .and_then(|v| {
        v.strip_prefix("u ")
            .and_then(|n| n.trim().parse::<u32>().ok())
    })
    .is_some_and(schedule::metered_from_nm)
}

fn apt_busy() -> bool {
    Command::new("pgrep")
        .args(["-x", "apt|apt-get|dpkg|unattended-upgr"])
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn power() -> pikko_os_core::PowerFacts {
    pikko_os_core::power_facts_from(std::path::Path::new("/"))
}

fn var_dir() -> PathBuf {
    std::env::var_os("PIKKO_VAR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/lib/pikko".into())
}

fn sched_verb(verb: &str, rest: &[&str]) -> ExitCode {
    let cfg = modes::Config::load(std::path::Path::new(modes::CONFIG_PATH));
    let on = modes::updates_on(std::path::Path::new(modes::APT_DROPIN));
    match (verb, rest) {
        ("tonight", ["--can"]) => {
            if modes::tonight_can(on, cfg.mode) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        ("tonight", []) => {
            if !modes::tonight_can(on, cfg.mode) {
                return fail("updates are off or set to manual, so nothing will restart tonight");
            }
            let st = if is_root() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                modes::record_tonight(&var_dir(), now).map(|_| true)
            } else {
                Command::new("pkexec")
                    .arg("/usr/libexec/pikko-snapup-tonight")
                    .status()
                    .map(|s| s.success())
            };
            match st {
                Ok(true) => {
                    println!("Okay, I'll restart tonight if the computer is idle and plugged in.");
                    ExitCode::SUCCESS
                }
                Ok(false) => fail("I couldn't save that choice"),
                Err(e) => fail(e),
            }
        }
        ("run", []) => {
            // The timer is on wherever the package is (a standard Ubuntu too): there it has
            // nothing to do, which is no failure. A Plutos install's faults still are.
            if !backend::installed_as_plutos(&Ctx::from_env()) {
                println!("{}", backend::WORDS_NOT_HERE);
                return ExitCode::SUCCESS;
            }
            if !is_root() {
                return fail("this needs administrator rights");
            }
            // A finished 7-day rollback hold ends here.
            let _ = pikko_snapup::pikko_only::release_if_expired(
                &Ctx::from_env(),
                &pikko_os_core::SystemRunner,
            );
            let now = chrono::Local::now().time();
            let facts = schedule::RunFacts {
                on_power: pikko_os_core::on_power(&power()),
                metered: metered(),
                idle: idle_hint(),
                apt_busy: apt_busy(),
            };
            match schedule::due(now, cfg.mode, cfg.window(), &facts) {
                schedule::Decision::Skip(why) => {
                    println!("Not now: {why:?}.");
                    ExitCode::SUCCESS
                }
                schedule::Decision::Run => snap_verb("prepare", &[]),
            }
        }
        ("restart-tonight", []) => {
            if !is_root() {
                return fail("this needs administrator rights");
            }
            let var = var_dir();
            if !on || cfg.mode == modes::Mode::Manual || !modes::tonight_recorded(&var) {
                return ExitCode::SUCCESS;
            }
            if !schedule::restart_tonight_ok(idle_hint(), pikko_os_core::on_power(&power())) {
                println!(
                    "Not tonight: the computer is in use or on battery. I'll try the next night."
                );
                return ExitCode::SUCCESS;
            }
            // The restart must not boot an update the root has outgrown: drop it and prepare
            // again, and restart only into a root that is current. This check names no next
            // start: the restart's own shutdown step (drop-stale) carries what was saved and
            // makes the update the next start, last, so a power cut before then starts this
            // root (plutos-os#743).
            if var.join("snapup/enabled").exists() {
                let ctx = Ctx::from_env();
                let r = SystemRunner;
                match backend::drop_if_outdated(&ctx, &r) {
                    Ok(backend::Waiting::Dropped(id)) => {
                        println!("The prepared update {id} was out of date; preparing it again.");
                        match backend::prepare(&ctx, &r) {
                            Ok(Prepared::Ready(_) | Prepared::AlreadyPrepared(_)) => {}
                            Ok(Prepared::NothingToDo) => {
                                // nothing to install any more: no restart is needed
                                modes::clear_tonight(&var);
                                return ExitCode::SUCCESS;
                            }
                            Err(e) => return fail(e), // keep the request; the next night tries again
                        }
                    }
                    Ok(_) => {}
                    Err(e) => return fail(e),
                }
            }
            // The request is cleared only once the restart has been accepted: a failed
            // `systemctl reboot` leaves it for the next night.
            match Command::new("systemctl").arg("reboot").status() {
                Ok(s) if s.success() => {
                    modes::clear_tonight(&var);
                    ExitCode::SUCCESS
                }
                Ok(s) => fail(format!(
                    "systemctl reboot failed ({s}); I'll try the next night"
                )),
                Err(e) => fail(e),
            }
        }
        ("firmware-apply", []) => {
            if !is_root() {
                return fail("this needs administrator rights");
            }
            if let Err(words) = schedule::firmware_ok(&power()) {
                return fail(words);
            }
            match Command::new("fwupdmgr")
                .args(["update", "--no-reboot-check", "-y"])
                .status()
            {
                Ok(s) if s.success() => ExitCode::SUCCESS,
                Ok(_) => fail("the firmware update didn't finish"),
                Err(e) => fail(e),
            }
        }
        _ => {
            eprintln!(
                "usage: pikko-snapup run | restart-tonight | tonight [--can] | firmware-apply"
            );
            ExitCode::from(2)
        }
    }
}
