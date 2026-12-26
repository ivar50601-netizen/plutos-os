use std::sync::Arc;

use pikko_agent::platform::Platform;
use pikko_agent::tools::default_registry_for;
use pikko_agent::undo::{CommandRunner, FakeRunner, FallbackUndo, SnapshotKind};
use pikko_agent::{ActionPlan, Outcome, Snapshot, UndoStore};
use serde_json::json;

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const HINT: &str =
    "I can't change brightness on this Mac yet. Install the helper with: brew install brightness";

fn v(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

#[test]
fn linux_argv() {
    let p = Platform::Linux;
    assert_eq!(p.brightness_get(), v(&["brightnessctl", "-m"]));
    assert_eq!(p.brightness_set(60), v(&["brightnessctl", "set", "60%"]));
    assert_eq!(p.volume_get(), v(&["wpctl", "get-volume", SINK]));
    assert_eq!(p.volume_set(35), v(&["wpctl", "set-volume", SINK, "0.35"]));
    assert_eq!(p.mute_set(true), v(&["wpctl", "set-mute", SINK, "1"]));
    assert_eq!(p.mute_set(false), v(&["wpctl", "set-mute", SINK, "0"]));
}

#[test]
fn mac_argv() {
    let p = Platform::Mac;
    assert_eq!(p.brightness_get(), v(&["brightness", "-l"]));
    assert_eq!(p.brightness_set(60), v(&["brightness", "0.60"]));
    assert_eq!(
        p.volume_get(),
        v(&["osascript", "-e", "get volume settings"])
    );
    assert_eq!(
        p.volume_set(40),
        v(&["osascript", "-e", "set volume output volume 40"])
    );
    assert_eq!(
        p.mute_set(true),
        v(&["osascript", "-e", "set volume output muted true"])
    );
    assert_eq!(
        p.mute_set(false),
        v(&["osascript", "-e", "set volume output muted false"])
    );
}

#[test]
fn linux_parsers_keep_their_behaviour() {
    let p = Platform::Linux;
    assert_eq!(
        p.parse_brightness("intel_backlight,backlight,500,50%,1000"),
        Some(50)
    );
    assert_eq!(p.parse_brightness("garbage"), None);
    assert_eq!(p.parse_volume("Volume: 0.35"), Some((35, false)));
    assert_eq!(p.parse_volume("Volume: 0.20 [MUTED]"), Some((20, true)));
    assert_eq!(p.parse_volume(""), None);
}

#[test]
fn mac_parsers() {
    let p = Platform::Mac;
    assert_eq!(
        p.parse_brightness("display 0: brightness 0.750000"),
        Some(75)
    );
    assert_eq!(
        p.parse_brightness("display 0: active: yes\ndisplay 0: brightness 0.050000\n"),
        Some(5)
    );
    assert_eq!(p.parse_brightness("nothing useful"), None);
    let out = "output volume:40, input volume:75, alert volume:100, output muted:false";
    assert_eq!(p.parse_volume(out), Some((40, false)));
    let out = "output volume:0, input volume:75, alert volume:100, output muted:true";
    assert_eq!(p.parse_volume(out), Some((0, true)));
    assert_eq!(
        p.parse_volume("output volume:missing value, input volume:3"),
        None
    );
}

#[test]
fn missing_tool_hints() {
    assert_eq!(Platform::Mac.missing_tool_hint("brightness"), Some(HINT));
    assert_eq!(Platform::Mac.missing_tool_hint("osascript"), None);
}

const LINUX_BRIGHTNESS_HINT: &str = "I can't change brightness on this computer yet. Install the helper with: sudo apt install brightnessctl";
const LINUX_VOLUME_HINT: &str = "I can't change the volume on this computer yet. Install the helper with: sudo apt install wireplumber";
const LINUX_TEXT_HINT: &str = "I can't change the text size on this computer yet. Install the helper with: sudo apt install libglib2.0-bin";

#[test]
fn linux_missing_tool_hints_name_the_ubuntu_package() {
    let p = Platform::Linux;
    assert_eq!(
        p.missing_tool_hint("brightnessctl"),
        Some(LINUX_BRIGHTNESS_HINT)
    );
    assert_eq!(p.missing_tool_hint("wpctl"), Some(LINUX_VOLUME_HINT));
    assert_eq!(p.missing_tool_hint("gsettings"), Some(LINUX_TEXT_HINT));
    assert_eq!(p.missing_tool_hint("brightness"), None);
    assert_eq!(p.missing_tool_hint("osascript"), None);
}

/// Every program the Linux platform runs has a hint, so no raw "couldn't
/// start" error ever reaches the user.
#[test]
fn every_linux_helper_has_a_hint() {
    let p = Platform::Linux;
    let argvs = [
        p.brightness_get(),
        p.brightness_set(50),
        p.text_scale_get(),
        p.text_scale_set(1.0),
        p.volume_get(),
        p.volume_set(50),
        p.mute_set(true),
    ];
    for argv in argvs {
        let prog = &argv[0];
        let hint = p.missing_tool_hint(prog);
        assert!(hint.is_some(), "no hint for {prog}");
        assert!(hint.unwrap().contains("sudo apt install "), "{prog}");
    }
}

#[tokio::test]
async fn linux_tools_without_their_helper_give_the_plain_hint() {
    for (missing, tool, args, hint) in [
        (
            "brightnessctl",
            "display.set_brightness",
            json!({"percent": 40}),
            LINUX_BRIGHTNESS_HINT,
        ),
        (
            "brightnessctl",
            "display.adjust_brightness",
            json!({"delta": 10}),
            LINUX_BRIGHTNESS_HINT,
        ),
        (
            "wpctl",
            "audio.set_volume",
            json!({"percent": 40}),
            LINUX_VOLUME_HINT,
        ),
        (
            "wpctl",
            "audio.adjust_volume",
            json!({"delta": 10}),
            LINUX_VOLUME_HINT,
        ),
        (
            "wpctl",
            "audio.mute",
            json!({"on": true}),
            LINUX_VOLUME_HINT,
        ),
    ] {
        let runner = FakeRunner::new("").with_missing(missing);
        let reg = default_registry_for(Platform::Linux, Arc::new(runner), "/tmp/pikko-x".into());
        let t = reg.get(tool).unwrap();
        let result = match t.plan(&args).await {
            Ok(plan) => t.apply(&plan, &args).await,
            Err(e) => Err(e),
        };
        let msg = result
            .map(|o: Outcome| format!("{o:?}"))
            .unwrap_err()
            .to_string();
        assert_eq!(msg, hint, "{tool}");
    }
}

#[tokio::test]
async fn linux_audio_undo_without_wpctl_gives_the_plain_hint() {
    let runner: Arc<dyn CommandRunner> = Arc::new(FakeRunner::new("").with_missing("wpctl"));
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(Platform::Linux)
        .with_runner(runner);
    let err = store.before(&plan("audio.volume")).await.unwrap_err();
    assert_eq!(err.to_string(), LINUX_VOLUME_HINT);
    let snap = Snapshot {
        id: "1".into(),
        label: "Before: x".into(),
        created: std::time::SystemTime::now(),
        kind: SnapshotKind::Setting {
            key: "audio.volume".into(),
            previous: "40 muted".into(),
        },
    };
    let err = store.restore(&snap).await.unwrap_err();
    assert_eq!(err.to_string(), LINUX_VOLUME_HINT);
}

#[tokio::test]
async fn mac_brightness_without_the_helper_gives_the_plain_hint() {
    let runner = FakeRunner::new("").with_missing("brightness");
    let reg = default_registry_for(
        Platform::Mac,
        Arc::new(runner.clone()),
        "/tmp/pikko-x".into(),
    );
    for (tool, args) in [
        ("display.set_brightness", json!({"percent": 40})),
        ("display.adjust_brightness", json!({"delta": 10})),
    ] {
        let t = reg.get(tool).unwrap();
        let result = match t.plan(&args).await {
            Ok(plan) => t.apply(&plan, &args).await,
            Err(e) => Err(e),
        };
        let msg = result
            .map(|o: Outcome| format!("{o:?}"))
            .unwrap_err()
            .to_string();
        assert_eq!(msg, HINT, "{tool}");
    }
}

#[tokio::test]
async fn mac_volume_tools_use_osascript() {
    let runner =
        FakeRunner::new("output volume:40, input volume:75, alert volume:100, output muted:false");
    let reg = default_registry_for(
        Platform::Mac,
        Arc::new(runner.clone()),
        "/tmp/pikko-x".into(),
    );
    let t = reg.get("audio.adjust_volume").unwrap();
    let args = json!({"delta": 10});
    let plan = t.plan(&args).await.unwrap();
    assert_eq!(plan.summary, "Set volume to 50%");
    t.apply(&plan, &args).await.unwrap();
    assert_eq!(
        runner.calls().last().unwrap(),
        &v(&["osascript", "-e", "set volume output volume 50"])
    );
    let m = reg.get("audio.mute").unwrap();
    let args = json!({"on": true});
    let plan = m.plan(&args).await.unwrap();
    m.apply(&plan, &args).await.unwrap();
    assert_eq!(
        runner.calls().last().unwrap(),
        &v(&["osascript", "-e", "set volume output muted true"])
    );
}

fn plan(action: &str) -> ActionPlan {
    ActionPlan {
        action: action.into(),
        summary: "x".into(),
        details: vec![],
        needs_undo: true,
        approve_label: None,
    }
}

#[tokio::test]
async fn mac_undo_restores_both_volume_and_mute() {
    let runner =
        FakeRunner::new("output volume:40, input volume:75, alert volume:100, output muted:true");
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(Platform::Mac)
        .with_runner(Arc::new(runner.clone()));
    let snap = store.before(&plan("audio.volume")).await.unwrap();
    match &snap.kind {
        SnapshotKind::Setting { previous, .. } => assert_eq!(previous, "40 muted"),
        other => panic!("{other:?}"),
    }
    store.restore(&snap).await.unwrap();
    let calls = runner.calls();
    assert_eq!(
        calls[calls.len() - 2],
        v(&["osascript", "-e", "set volume output volume 40"])
    );
    assert_eq!(
        calls.last().unwrap(),
        &v(&["osascript", "-e", "set volume output muted true"])
    );
}

#[tokio::test]
async fn mac_brightness_undo_without_the_helper_fails_safely() {
    let runner: Arc<dyn CommandRunner> = Arc::new(FakeRunner::new("").with_missing("brightness"));
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(Platform::Mac)
        .with_runner(runner);
    let err = store.before(&plan("display.brightness")).await.unwrap_err();
    assert_eq!(err.to_string(), HINT);
}

#[tokio::test]
async fn mac_brightness_undo_round_trip() {
    let runner = FakeRunner::new("display 0: brightness 0.750000");
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(Platform::Mac)
        .with_runner(Arc::new(runner.clone()));
    let snap = store.before(&plan("display.brightness")).await.unwrap();
    store.restore(&snap).await.unwrap();
    assert_eq!(runner.calls().last().unwrap(), &v(&["brightness", "0.75"]));
}
