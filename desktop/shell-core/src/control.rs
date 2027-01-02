//! The control centre's pure logic (Task 18): Night light's gamma ramp,
//! the backlight read from sysfs, `wpctl` and `pw-dump` output, and the
//! read-only summary of what the AI does without asking.
//!
//! Everything the panel changes is the user acting directly on their own
//! computer: none of it goes to agentd.

use std::fs;
use std::path::Path;

use pikko_bridge::{Event, SoundOutput, TierGroup, TierKind};
use pikko_ipc::{Tier, TierItem};
use serde_json::Value;

use crate::menubar::plain_text;

/// Night light's colour temperature when the setting can't be read (the
/// schema's `night-light-temperature` default), in kelvin.
pub const DEFAULT_NIGHT_LIGHT_TEMPERATURE: u32 = 4500;

/// `wpctl`'s arguments for the volume of the output in use.
pub const WPCTL_GET_VOLUME: [&str; 2] = ["get-volume", "@DEFAULT_AUDIO_SINK@"];

/// `pw-dump`'s arguments: none (the whole graph as JSON).
pub const PW_DUMP_ARGS: [&str; 0] = [];

/// The longest sound output name shown.
pub const MAX_OUTPUT_NAME: usize = 48;

/// The colour of a black body at `kelvin`, as red, green and blue factors
/// from 0 to 1 (Tanner Helland's approximation, clamped to 1000–40000 K).
/// Daylight (6500 K) is close to white; lower is warmer.
pub fn whitepoint(kelvin: u32) -> [f64; 3] {
    let t = f64::from(kelvin.clamp(1000, 40_000)) / 100.0;
    let red = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let green = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    [red, green, blue].map(|c| {
        let c = c / 255.0;
        if c.is_finite() {
            c.clamp(0.0, 1.0)
        } else {
            1.0
        }
    })
}

/// The gamma table `zwlr_gamma_control_v1.set_gamma` takes for `size`
/// entries per channel: red, then green, then blue, each a straight ramp
/// scaled by [`whitepoint`]`(kelvin)`.
pub fn gamma_ramp(size: usize, kelvin: u32) -> Vec<u16> {
    let wp = whitepoint(kelvin);
    let mut out = Vec::with_capacity(size * 3);
    for factor in wp {
        for i in 0..size {
            let v = if size > 1 {
                i as f64 / (size - 1) as f64
            } else {
                1.0
            };
            out.push((v * factor * f64::from(u16::MAX)).round() as u16);
        }
    }
    out
}

/// A backlight under `/sys/class/backlight`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlight {
    /// The device's name (logind's `SetBrightness` takes it).
    pub name: String,
    pub value: u32,
    pub max: u32,
}

impl Backlight {
    /// Its brightness now, 0 to 100.
    pub fn percent(&self) -> u8 {
        if self.max == 0 {
            return 0;
        }
        let v = u64::from(self.value.min(self.max));
        let max = u64::from(self.max);
        u8::try_from((v * 100 + max / 2) / max).unwrap_or(100)
    }

    /// The device value for `percent` (more than 100 is 100). Never 0: on
    /// many panels that turns the backlight off, leaving no screen to move
    /// the slider back with.
    pub fn value_for(&self, percent: u8) -> u32 {
        let p = u64::from(percent.min(100));
        let v = (p * u64::from(self.max) + 50) / 100;
        u32::try_from(v).unwrap_or(self.max).max(1)
    }
    /// The device value after one brightness key press of `step` points:
    /// about `step`% away, but on a coarse backlight (a firmware or
    /// acpi_video one with a handful of levels), where that rounds back to
    /// the same value, one level in the step's direction, so every press
    /// moves it until the end of the range. Never 0 (see
    /// [`value_for`](Self::value_for)).
    pub fn stepped_value(&self, step: i32) -> u32 {
        let now = self.value.clamp(1, self.max.max(1));
        let target = self.value_for(crate::osd::stepped(self.percent(), step));
        match step.signum() {
            1 if target <= now => (now + 1).min(self.max.max(1)),
            -1 if target >= now => now.saturating_sub(1).max(1),
            _ => target,
        }
    }
}

/// A plain device name: what logind accepts, and nothing that could be read
/// as a path.
fn plain_device_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The backlight to drive, from `<sysfs>/class/backlight`: the firmware
/// one first, then platform, then raw (as GNOME and systemd choose). `None`
/// without one (no brightness slider).
pub fn read_backlight(sysfs: &Path) -> Option<Backlight> {
    let dir = sysfs.join("class/backlight");
    let mut found: Vec<(u8, Backlight)> = Vec::new();
    for entry in fs::read_dir(&dir).ok()?.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !plain_device_name(&name) {
            continue;
        }
        let d = dir.join(&name);
        let (Some(value), Some(max)) = (
            read_u32(&d.join("brightness")),
            read_u32(&d.join("max_brightness")),
        ) else {
            continue;
        };
        if max == 0 {
            continue;
        }
        let rank = match fs::read_to_string(d.join("type")).as_deref().map(str::trim) {
            Ok("firmware") => 0,
            Ok("platform") => 1,
            Ok("raw") => 2,
            _ => 3,
        };
        found.push((
            rank,
            Backlight {
                name,
                value: value.min(max),
                max,
            },
        ));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    found.into_iter().next().map(|(_, b)| b)
}

/// The volume in `wpctl get-volume`'s output ("Volume: 0.40 [MUTED]"), 0
/// to 100 (more than 100% shows as 100).
pub fn parse_volume(out: &str) -> Option<u8> {
    let rest = out.trim().strip_prefix("Volume:")?;
    let v: f64 = rest.split_whitespace().next()?.parse().ok()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some((v * 100.0).round().min(100.0) as u8)
}

/// `wpctl`'s arguments to mute the output in use, or unmute it.
pub const WPCTL_TOGGLE_MUTE: [&str; 3] = ["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"];

/// Whether `wpctl get-volume`'s output says the output is muted.
pub fn parse_muted(out: &str) -> bool {
    out.trim()
        .strip_prefix("Volume:")
        .is_some_and(|rest| rest.split_whitespace().any(|w| w == "[MUTED]"))
}

/// `wpctl`'s arguments to set the volume of the output in use to `percent`
/// (at most 100, and never above 100% with `-l 1.0`).
pub fn set_volume_args(percent: u8) -> [String; 5] {
    [
        "set-volume".to_owned(),
        "@DEFAULT_AUDIO_SINK@".to_owned(),
        format!("{}%", percent.min(100)),
        "-l".to_owned(),
        "1.0".to_owned(),
    ]
}

/// The name of the default sink in `pw-dump`'s `default` metadata.
fn default_sink_name(objects: &[Value]) -> Option<String> {
    objects
        .iter()
        .filter(|o| o["type"] == "PipeWire:Interface:Metadata")
        .filter(|o| o["props"]["metadata.name"] == "default")
        .filter_map(|o| o["metadata"].as_array())
        .flatten()
        .find(|m| m["key"] == "default.audio.sink")
        .and_then(|m| match &m["value"] {
            Value::Object(v) => v.get("name").and_then(Value::as_str).map(str::to_owned),
            // Some versions print the value as JSON text.
            Value::String(s) => serde_json::from_str::<Value>(s)
                .ok()
                .and_then(|v| v["name"].as_str().map(str::to_owned)),
            _ => None,
        })
}

/// The sound outputs (`media.class == "Audio/Sink"` nodes) in `pw-dump`'s
/// JSON, in its order, named by their description (made plain and short),
/// the one in use marked. Anything unreadable gives an empty list.
pub fn parse_sinks(json: &str) -> Vec<SoundOutput> {
    let Ok(Value::Array(objects)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let default = default_sink_name(&objects);
    let mut out: Vec<(SoundOutput, Option<String>)> = Vec::new();
    for o in &objects {
        if o["type"] != "PipeWire:Interface:Node" {
            continue;
        }
        let props = &o["info"]["props"];
        if props["media.class"] != "Audio/Sink" {
            continue;
        }
        let Some(node) = o["id"].as_u64().and_then(|id| u32::try_from(id).ok()) else {
            continue;
        };
        let node_name = props["node.name"].as_str().map(str::to_owned);
        let shown = ["node.description", "node.nick", "node.name"]
            .iter()
            .filter_map(|k| props[*k].as_str())
            .map(|s| plain_text(s, MAX_OUTPUT_NAME))
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| "Sound output".to_owned());
        out.push((
            SoundOutput {
                node,
                name: shown,
                default: false,
            },
            node_name,
        ));
    }
    let only_one = out.len() == 1;
    out.into_iter()
        .map(|(mut s, node_name)| {
            s.default = match &default {
                Some(d) => node_name.as_deref() == Some(d.as_str()),
                None => only_one,
            };
            s
        })
        .collect()
}

/// `wpctl`'s arguments to make `node` the output in use, only when it is
/// one of `listed` (the outputs last sent to the control centre).
pub fn set_default_args(node: u32, listed: &[SoundOutput]) -> Option<[String; 2]> {
    listed
        .iter()
        .any(|s| s.node == node)
        .then(|| ["set-default".to_owned(), node.to_string()])
}

/// agentd's action names (exact, or `prefix.*`) in plain words.
const ACTION_WORDS: &[(&str, &str)] = &[
    ("audio.*", "Volume and sound"),
    ("display.*", "Brightness and display"),
    ("network.wifi.*", "Wi-Fi"),
    ("bluetooth.*", "Bluetooth"),
    ("text.size", "Text size"),
    ("printers.*", "Printers"),
    ("media.*", "Music and videos"),
    ("clock.*", "Alarms and timers"),
    ("storage.delete", "Deleting files"),
    ("storage.purge", "Emptying the bin"),
    ("apps.install", "Installing apps"),
    ("apps.update", "Updating apps"),
    ("apps.remove", "Removing apps"),
    ("network.disconnect", "Disconnecting from networks"),
    ("online.send", "Sending things online"),
    ("auth.*", "Passwords"),
    ("payment.*", "Payments"),
    ("account.signin", "Signing in to accounts"),
    ("disk.encryption", "Disk encryption"),
];

/// An action as the summary shows it: plain words for agentd's own names,
/// else the name itself made plain (it comes from the user's settings).
pub fn action_words(action: &str) -> String {
    ACTION_WORDS
        .iter()
        .find(|(name, _)| *name == action)
        .map(|(_, words)| (*words).to_owned())
        .unwrap_or_else(|| plain_text(action, 40))
}

/// agentd's tiers as the Control board groups them: "Just does it", "Asks
/// first", "Only you", always all three and in that order. Actions turned
/// off aren't listed (the AI doesn't do them at all).
pub fn tier_summary(items: &[TierItem]) -> Vec<TierGroup> {
    [
        (TierKind::JustDoesIt, "Just does it", Tier::JustDoesIt),
        (TierKind::AsksFirst, "Asks first", Tier::AsksFirst),
        (TierKind::OnlyYou, "Only you", Tier::UserOnly),
    ]
    .into_iter()
    .map(|(kind, label, tier)| {
        let mut actions: Vec<String> = Vec::new();
        for item in items.iter().filter(|i| i.tier == tier) {
            let words = action_words(&item.action);
            if !words.is_empty() && !actions.contains(&words) {
                actions.push(words);
            }
        }
        TierGroup {
            kind,
            label: label.to_owned(),
            actions,
        }
    })
    .collect()
}

/// What the control centre shows besides Wi-Fi (see [`Event::Control`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlState {
    pub bluetooth: Option<bool>,
    pub focus: bool,
    pub night_light: bool,
    pub brightness: Option<u8>,
    pub volume: Option<u8>,
    pub outputs: Vec<SoundOutput>,
    pub device_only: Option<bool>,
}

impl ControlState {
    /// The `control` event; `opened` when the panel has just been opened.
    pub fn event(&self, opened: bool) -> Event {
        Event::Control {
            opened,
            bluetooth: self.bluetooth,
            focus: self.focus,
            night_light: self.night_light,
            brightness: self.brightness,
            volume: self.volume,
            outputs: self.outputs.clone(),
            device_only: self.device_only,
        }
    }
}
