//! The boot guard's timer gives a prepared update five minutes to reach the sign-in screen.
//! Those minutes must start when the system itself starts, after the disk password, never at
//! power-on: an encrypted computer can wait at the password for any length of time, most of all
//! after the 1 AM restart, and the guard would then restart it before the sign-in screen had
//! its chance.

use std::path::Path;

fn timer() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("data/pikko-boot-guard.timer"),
    )
    .unwrap()
}

/// The `[Timer]` lines, as `key=value`, without comments.
fn timer_settings() -> Vec<(String, String)> {
    let text = timer();
    let mut in_timer = false;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_timer = line == "[Timer]";
        } else if in_timer && !line.is_empty() && !line.starts_with('#') {
            let (k, v) = line.split_once('=').unwrap();
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

#[test]
fn the_guard_counts_from_when_the_system_starts_not_from_power_on() {
    let s = timer_settings();
    // OnBootSec counts from the kernel's start and OnStartupSec from the first service
    // manager's (the one that asks for the disk password): both include the wait.
    for counted_from_power_on in ["OnBootSec", "OnStartupSec"] {
        assert!(
            !s.iter().any(|(k, _)| k == counted_from_power_on),
            "{counted_from_power_on} counts the disk password's wait: {s:?}"
        );
    }
    assert!(
        s.contains(&("OnActiveSec".to_string(), "5min".to_string())),
        "{s:?}"
    );
}

#[test]
fn the_guard_still_runs_on_every_start() {
    let text = timer();
    assert!(
        text.contains("\n[Install]\nWantedBy=timers.target\n"),
        "{text}"
    );
    assert!(
        text.contains("ConditionPathExists=/var/lib/pikko/snapup/enabled"),
        "{text}"
    );
}
