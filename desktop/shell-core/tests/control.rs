//! The control centre's pure logic: Night light ramps, the backlight from
//! sysfs, wpctl and pw-dump output, and the read-only tier summary.

use std::fs;
use std::path::PathBuf;

use pikko_bridge::{SoundOutput, TierKind};
use pikko_ipc::{Tier, TierItem};
use pikko_shell_core::control::{
    self, Backlight, ControlState, DEFAULT_NIGHT_LIGHT_TEMPERATURE, WPCTL_GET_VOLUME,
    WPCTL_TOGGLE_MUTE, gamma_ramp, parse_muted, parse_sinks, parse_volume, read_backlight,
    set_default_args, set_volume_args, tier_summary, whitepoint,
};

// ---------------------------------------------------------- Night light

#[test]
fn whitepoint_is_white_at_daylight_and_warmer_below() {
    let day = whitepoint(6500);
    for c in day {
        assert!((0.97..=1.0).contains(&c), "{day:?}");
    }
    let warm = whitepoint(DEFAULT_NIGHT_LIGHT_TEMPERATURE);
    assert_eq!(DEFAULT_NIGHT_LIGHT_TEMPERATURE, 4500);
    assert!((warm[0] - 1.0).abs() < 1e-9, "{warm:?}");
    assert!(warm[1] < day[1] && warm[2] < warm[1], "{warm:?}");
    let candle = whitepoint(1900);
    assert!(candle[2] < warm[2] && candle[1] < warm[1], "{candle:?}");
    // Out of range temperatures are clamped, never NaN.
    for k in [0, 1, 999, 100_000, u32::MAX] {
        assert!(
            whitepoint(k)
                .iter()
                .all(|c| c.is_finite() && (0.0..=1.0).contains(c)),
            "{k}"
        );
    }
}

#[test]
fn gamma_ramp_is_three_monotonic_channels_scaled_by_the_whitepoint() {
    let size = 256;
    let ramp = gamma_ramp(size, 4500);
    assert_eq!(ramp.len(), 3 * size);
    let (r, rest) = ramp.split_at(size);
    let (g, b) = rest.split_at(size);
    for ch in [r, g, b] {
        assert_eq!(ch[0], 0);
        assert!(ch.windows(2).all(|w| w[0] <= w[1]));
    }
    assert_eq!(r[size - 1], u16::MAX);
    let wp = whitepoint(4500);
    let top = |c: f64| (c * f64::from(u16::MAX)).round() as u16;
    assert_eq!(g[size - 1], top(wp[1]));
    assert_eq!(b[size - 1], top(wp[2]));
    assert!(b[size - 1] < g[size - 1]);
    // Degenerate sizes give a ramp of that size, never a panic.
    assert!(gamma_ramp(0, 4500).is_empty());
    assert_eq!(gamma_ramp(1, 4500).len(), 3);
}

// ------------------------------------------------------------ backlight

/// A fake sysfs root (as `PIKKO_SYSFS_ROOT` gives one in the rig).
fn sysfs(name: &str, devices: &[(&str, &str, u32, u32)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("pikko-sysfs-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let class = root.join("class/backlight");
    fs::create_dir_all(&class).unwrap();
    for (dev, kind, value, max) in devices {
        let d = class.join(dev);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("type"), format!("{kind}\n")).unwrap();
        fs::write(d.join("brightness"), format!("{value}\n")).unwrap();
        fs::write(d.join("max_brightness"), format!("{max}\n")).unwrap();
    }
    root
}

#[test]
fn backlight_prefers_firmware_then_platform_then_raw() {
    let root = sysfs(
        "prefer",
        &[
            ("acpi_video0", "firmware", 30, 100),
            ("intel_backlight", "raw", 96000, 120000),
            ("dell_backlight", "platform", 5, 15),
        ],
    );
    let b = read_backlight(&root).unwrap();
    assert_eq!(b.name, "acpi_video0");
    assert_eq!(b.percent(), 30);
    let root = sysfs("raw", &[("intel_backlight", "raw", 96000, 120000)]);
    let b = read_backlight(&root).unwrap();
    assert_eq!(
        b,
        Backlight {
            name: "intel_backlight".into(),
            value: 96000,
            max: 120000
        }
    );
    assert_eq!(b.percent(), 80);
}

#[test]
fn no_backlight_means_no_slider() {
    let root = sysfs("none", &[]);
    assert_eq!(read_backlight(&root), None);
    assert_eq!(read_backlight(&root.join("missing")), None);
    // A device with max 0, or a name that isn't a plain device name, is skipped.
    let root = sysfs("bad", &[("zero", "raw", 0, 0), ("we ird", "raw", 1, 10)]);
    assert_eq!(read_backlight(&root), None);
}

#[test]
fn brightness_percent_maps_to_a_device_value_and_never_turns_the_screen_off() {
    let b = Backlight {
        name: "intel_backlight".into(),
        value: 0,
        max: 120000,
    };
    assert_eq!(b.value_for(70), 84000);
    assert_eq!(b.value_for(100), 120000);
    assert_eq!(b.value_for(255), 120000);
    assert_eq!(b.value_for(0), 1);
    let small = Backlight {
        name: "x".into(),
        value: 7,
        max: 15,
    };
    assert_eq!(small.value_for(50), 8);
    assert_eq!(small.percent(), 47);
}

// ---------------------------------------------------------------- sound

#[test]
fn wpctl_volume_is_read_as_a_percentage() {
    assert_eq!(parse_volume("Volume: 0.40\n"), Some(40));
    assert_eq!(parse_volume("Volume: 0.40 [MUTED]\n"), Some(40));
    assert_eq!(parse_volume("Volume: 1.00"), Some(100));
    assert_eq!(parse_volume("Volume: 1.53"), Some(100));
    assert_eq!(parse_volume("Volume: 0.055"), Some(6));
    assert_eq!(parse_volume(""), None);
    assert_eq!(parse_volume("Volume: NaN"), None);
    assert_eq!(parse_volume("Volume: -0.2"), None);
    assert_eq!(parse_volume("nonsense"), None);
}

#[test]
fn wpctl_mute_is_read_and_toggled_with_fixed_arguments() {
    assert!(parse_muted("Volume: 0.40 [MUTED]\n"));
    assert!(!parse_muted("Volume: 0.40\n"));
    assert!(!parse_muted("[MUTED]"), "only wpctl's volume line counts");
    assert!(!parse_muted(""));
    assert_eq!(
        WPCTL_TOGGLE_MUTE,
        ["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]
    );
}

#[test]
fn wpctl_arguments_are_fixed() {
    assert_eq!(WPCTL_GET_VOLUME, ["get-volume", "@DEFAULT_AUDIO_SINK@"]);
    assert_eq!(
        set_volume_args(40),
        ["set-volume", "@DEFAULT_AUDIO_SINK@", "40%", "-l", "1.0"]
    );
    assert_eq!(set_volume_args(200)[2], "100%");
}

const PW_DUMP: &str = r#"[
  {"id": 0, "type": "PipeWire:Interface:Core", "info": {"props": {}}},
  {"id": 30, "type": "PipeWire:Interface:Metadata",
   "props": {"metadata.name": "default"},
   "metadata": [
     {"subject": 0, "key": "default.audio.sink", "type": "Spa:String:JSON",
      "value": {"name": "alsa_output.hdmi"}},
     {"subject": 0, "key": "default.audio.source", "type": "Spa:String:JSON",
      "value": {"name": "alsa_input.mic"}}
   ]},
  {"id": 57, "type": "PipeWire:Interface:Node",
   "info": {"props": {"media.class": "Audio/Sink", "node.name": "alsa_output.analog",
                      "node.description": "Speakers\u0007 <b>x</b>"}}},
  {"id": 61, "type": "PipeWire:Interface:Node",
   "info": {"props": {"media.class": "Audio/Sink", "node.name": "alsa_output.hdmi",
                      "node.nick": "HDMI"}}},
  {"id": 70, "type": "PipeWire:Interface:Node",
   "info": {"props": {"media.class": "Audio/Source", "node.name": "alsa_input.mic",
                      "node.description": "Microphone"}}},
  {"id": 80, "type": "PipeWire:Interface:Node",
   "info": {"props": {"media.class": "Stream/Output/Audio", "node.name": "firefox"}}}
]"#;

#[test]
fn pw_dump_lists_sinks_only_with_the_default_marked() {
    let sinks = parse_sinks(PW_DUMP);
    assert_eq!(
        sinks,
        vec![
            SoundOutput {
                node: 57,
                name: "Speakers <b>x</b>".into(),
                default: false
            },
            SoundOutput {
                node: 61,
                name: "HDMI".into(),
                default: true
            },
        ]
    );
    assert!(parse_sinks("").is_empty());
    assert!(parse_sinks("{}").is_empty());
    assert!(parse_sinks("[{\"id\": -1, \"type\": \"PipeWire:Interface:Node\"}]").is_empty());
    // No metadata: the only sink is the one in use.
    let one = r#"[{"id": 9, "type": "PipeWire:Interface:Node",
        "info": {"props": {"media.class": "Audio/Sink", "node.name": "a"}}}]"#;
    assert_eq!(
        parse_sinks(one),
        vec![SoundOutput {
            node: 9,
            name: "a".into(),
            default: true
        }]
    );
}

#[test]
fn set_default_accepts_only_listed_ids() {
    let sinks = parse_sinks(PW_DUMP);
    assert_eq!(
        set_default_args(61, &sinks),
        Some(["set-default".to_owned(), "61".to_owned()])
    );
    for node in [99999, 70, 80, 0] {
        assert_eq!(set_default_args(node, &sinks), None, "{node}");
    }
    assert_eq!(set_default_args(57, &[]), None);
}

// ---------------------------------------------------------------- tiers

#[test]
fn tier_summary_groups_as_on_the_control_board() {
    let item = |a: &str, tier| TierItem {
        action: a.into(),
        tier,
    };
    let groups = tier_summary(&[
        item("audio.*", Tier::JustDoesIt),
        item("display.*", Tier::JustDoesIt),
        item("network.wifi.*", Tier::JustDoesIt),
        item("storage.delete", Tier::AsksFirst),
        item("apps.install", Tier::AsksFirst),
        item("auth.*", Tier::UserOnly),
        item("payment.*", Tier::UserOnly),
        item("online.send", Tier::Off),
        item("weird\u{7}.thing<b>", Tier::AsksFirst),
    ]);
    let shape: Vec<(TierKind, &str, Vec<&str>)> = groups
        .iter()
        .map(|g| {
            (
                g.kind,
                g.label.as_str(),
                g.actions.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            (
                TierKind::JustDoesIt,
                "Just does it",
                vec!["Volume and sound", "Brightness and display", "Wi-Fi"]
            ),
            (
                TierKind::AsksFirst,
                "Asks first",
                vec!["Deleting files", "Installing apps", "weird.thing<b>"]
            ),
            (TierKind::OnlyYou, "Only you", vec!["Passwords", "Payments"]),
        ]
    );
    // Empty groups are still shown, in order (the summary's shape is fixed).
    let empty = tier_summary(&[]);
    assert_eq!(
        empty.iter().map(|g| g.kind).collect::<Vec<_>>(),
        [TierKind::JustDoesIt, TierKind::AsksFirst, TierKind::OnlyYou]
    );
    assert!(empty.iter().all(|g| g.actions.is_empty()));
}

#[test]
fn every_default_agentd_action_has_plain_words() {
    for a in [
        "auth.*",
        "payment.*",
        "account.signin",
        "disk.encryption",
        "audio.*",
        "display.*",
        "network.wifi.*",
        "bluetooth.*",
        "text.size",
        "printers.*",
        "media.*",
        "clock.*",
        "storage.delete",
        "storage.purge",
        "apps.install",
        "apps.update",
        "apps.remove",
        "network.disconnect",
        "online.send",
    ] {
        let words = control::action_words(a);
        assert!(!words.contains('.') && !words.contains('*'), "{a}: {words}");
        assert!(words.chars().next().unwrap().is_uppercase(), "{a}: {words}");
    }
}

// ---------------------------------------------------------------- state

#[test]
fn control_state_makes_the_event() {
    let s = ControlState {
        bluetooth: Some(true),
        brightness: Some(70),
        volume: Some(40),
        device_only: Some(false),
        ..ControlState::default()
    };
    let ev = serde_json::to_value(s.event(true)).unwrap();
    assert_eq!(
        ev,
        serde_json::json!({"event":"control","data":{
            "opened":true,"bluetooth":true,"focus":false,"night_light":false,
            "brightness":70,"volume":40,"outputs":[],"device_only":false}})
    );
    assert_eq!(
        serde_json::to_value(s.event(false)).unwrap()["data"]["opened"],
        false
    );
}

/// A brightness key always moves a coarse backlight (firmware and
/// acpi_video ones often have 7 to 10 steps), where a 5% step rounds back
/// to the same raw value: every press changes it until the end of the
/// range, and it never reaches 0.
#[test]
fn a_brightness_key_always_moves_a_coarse_backlight() {
    for max in [7u32, 8, 9, 10, 15, 1000] {
        let starts: Vec<u32> = if max <= 15 {
            (1..=max).collect()
        } else {
            vec![1, 2, 7, 333, 500, 994, 999, 1000]
        };
        for start in starts {
            for step in [5, -5] {
                let mut b = Backlight {
                    name: "acpi_video0".into(),
                    value: start,
                    max,
                };
                let mut presses = 0;
                loop {
                    let next = b.stepped_value(step);
                    assert!((1..=max).contains(&next), "max {max}: {next}");
                    let at_end = if step > 0 {
                        b.value == max
                    } else {
                        b.value == 1
                    };
                    if at_end {
                        assert_eq!(next, b.value, "max {max}: stays at the end");
                        break;
                    }
                    if step > 0 {
                        assert!(next > b.value, "max {max}, {} up: stuck at {next}", b.value);
                    } else {
                        assert!(
                            next < b.value,
                            "max {max}, {} down: stuck at {next}",
                            b.value
                        );
                    }
                    b.value = next;
                    presses += 1;
                    assert!(presses <= 1000, "max {max}: never reaches the end");
                }
            }
        }
    }
    // A fine backlight still moves by about 5%.
    let b = Backlight {
        name: "intel_backlight".into(),
        value: 500,
        max: 1000,
    };
    assert_eq!(b.stepped_value(5), 550);
    assert_eq!(b.stepped_value(-5), 450);
    // 0 is never asked for, even from the bottom.
    let low = Backlight {
        name: "x".into(),
        value: 30,
        max: 1000,
    };
    assert_eq!(low.stepped_value(-5), 1);
}
