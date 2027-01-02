//! What agentd takes from the app helper about an update: the pin and every new
//! permission, or nothing at all.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use pikko_agent::appsrc_runner::{AppSourceRunner, HelperRunner};
use pikko_appsrc::{AppRef, Pin, Source, SourceError};
use serde_json::{Value, json};

fn answer(permissions: Value, pin: &str) -> String {
    json!({"ok": {
        "app": {"source": "flatpak", "id": "org.example.One"},
        "name": "One", "download_size": 1, "installed_size": 2,
        "permissions": permissions, "answers": [], "needs_snapd": false,
        "steps": [], "pin": pin,
    }})
    .to_string()
}

#[test]
fn an_update_answer_is_taken_whole_or_not_at_all() {
    let tmp = tempfile::tempdir().unwrap();
    let helper = tmp.path().join("helper");
    // It answers a plan from a file, and an update by keeping what it was given.
    let script = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\n\
        if [ \"$1\" = plan-update ]; then cat answer; exit 0; fi\n\
        echo \"$@\" > asked\n\
        echo '{\"error\":{\"kind\":\"changed\",\"message\":\"x\"}}'\nexit 1\n";
    std::fs::write(&helper, script).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let wait = Duration::from_secs(20);
    let runner = HelperRunner::new()
        .with_program(helper)
        .with_timeouts(wait, wait);
    let app = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
    let pin = ["a", "b", "c"].map(|c| c.repeat(64)).join("-");
    let plan = |answer: String| {
        std::fs::write(tmp.path().join("answer"), answer + "\n").unwrap();
        runner.plan_update(&app)
    };

    let good = json!([{"words": "Can use the internet", "level": "info"}]);
    let got = plan(answer(good.clone(), &pin)).unwrap();
    assert_eq!(got.pin.to_string(), pin);
    assert_eq!(got.plan.permissions.len(), 1);

    // A permission that can't be read, or no exact version: no question at all.
    let half = json!([{"words": "Can use the internet", "level": "info"}, {"level": "strong"}]);
    for bad in [
        answer(half, &pin),
        answer(json!("none"), &pin),
        answer(good, "latest"),
    ] {
        assert!(matches!(plan(bad), Err(SourceError::Other(_))));
    }

    let r = runner.update(&app, &Pin::parse(&pin).unwrap(), &mut |_| {});
    assert_eq!(r, Err(SourceError::Changed));
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("asked")).unwrap(),
        format!("update flatpak org.example.One {pin}\n")
    );
}
