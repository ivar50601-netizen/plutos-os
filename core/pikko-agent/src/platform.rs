//! Everything that differs between operating systems: the exact command lines,
//! how their output is read, and plain-words hints for missing helpers.

use std::path::{Path, PathBuf};

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Mac,
}

/// The three folders the cleanup tool may touch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupDirs {
    pub downloads: PathBuf,
    pub cache: PathBuf,
    pub trash: PathBuf,
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Linux
        }
    }

    // ------------------------------------------------------- brightness

    pub fn brightness_get(&self) -> Vec<String> {
        match self {
            Platform::Linux => argv(&["brightnessctl", "-m"]),
            Platform::Mac => argv(&["brightness", "-l"]),
        }
    }

    /// The current brightness as a percent.
    pub fn parse_brightness(&self, out: &str) -> Option<u32> {
        match self {
            // `brightnessctl -m`: device,class,current,percent%,max
            Platform::Linux => {
                let field = out.lines().next()?.split(',').nth(3)?;
                field.trim().trim_end_matches('%').parse::<u32>().ok()
            }
            // `brightness -l`: display 0: brightness 0.750000
            Platform::Mac => out.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                words.find(|w| *w == "brightness")?;
                let level: f64 = words.next()?.parse().ok()?;
                Some((level * 100.0).round().clamp(0.0, 100.0) as u32)
            }),
        }
    }

    pub fn brightness_set(&self, percent: u32) -> Vec<String> {
        match self {
            Platform::Linux => vec!["brightnessctl".into(), "set".into(), format!("{percent}%")],
            Platform::Mac => vec![
                "brightness".into(),
                format!("{:.2}", f64::from(percent) / 100.0),
            ],
        }
    }

    // -------------------------------------------------------- text size

    pub fn text_scale_get(&self) -> Vec<String> {
        argv(&[
            "gsettings",
            "get",
            "org.gnome.desktop.interface",
            "text-scaling-factor",
        ])
    }

    /// The current text scale from `gsettings get` output such as `1.25`
    /// (some versions print `uint32 1` style prefixes for other types; this
    /// key is a double).
    pub fn parse_text_scale(&self, out: &str) -> Option<f64> {
        let v: f64 = out.split_whitespace().last()?.parse().ok()?;
        (v.is_finite() && v > 0.0).then_some(v)
    }

    pub fn text_scale_set(&self, factor: f64) -> Vec<String> {
        vec![
            "gsettings".into(),
            "set".into(),
            "org.gnome.desktop.interface".into(),
            "text-scaling-factor".into(),
            format!("{factor:.1}"),
        ]
    }

    // ----------------------------------------------------------- volume

    pub fn volume_get(&self) -> Vec<String> {
        match self {
            Platform::Linux => argv(&["wpctl", "get-volume", SINK]),
            Platform::Mac => argv(&["osascript", "-e", "get volume settings"]),
        }
    }

    /// The current volume as (percent, muted).
    pub fn parse_volume(&self, out: &str) -> Option<(u32, bool)> {
        match self {
            // `wpctl get-volume`: Volume: 0.35 [MUTED]
            Platform::Linux => {
                let v: f64 = out.split_whitespace().nth(1)?.parse().ok()?;
                Some(((v * 100.0).round() as u32, out.contains("[MUTED]")))
            }
            // `get volume settings`: output volume:40, input volume:75, ..., output muted:false
            Platform::Mac => {
                let field = |name: &str| -> Option<&str> {
                    out.split(',')
                        .find_map(|part| part.trim().strip_prefix(name))
                        .map(str::trim)
                };
                let percent: u32 = field("output volume:")?.parse().ok()?;
                let muted = field("output muted:") == Some("true");
                Some((percent.min(100), muted))
            }
        }
    }

    pub fn volume_set(&self, percent: u32) -> Vec<String> {
        match self {
            Platform::Linux => vec![
                "wpctl".into(),
                "set-volume".into(),
                SINK.into(),
                format!("{:.2}", f64::from(percent) / 100.0),
            ],
            Platform::Mac => vec![
                "osascript".into(),
                "-e".into(),
                format!("set volume output volume {}", percent.min(100)),
            ],
        }
    }

    pub fn mute_set(&self, on: bool) -> Vec<String> {
        match self {
            Platform::Linux => vec![
                "wpctl".into(),
                "set-mute".into(),
                SINK.into(),
                if on { "1" } else { "0" }.into(),
            ],
            Platform::Mac => vec![
                "osascript".into(),
                "-e".into(),
                format!("set volume output muted {on}"),
            ],
        }
    }

    // ---------------------------------------------------------- cleanup

    pub fn cleanup_dirs(&self, home: &Path) -> CleanupDirs {
        match self {
            Platform::Linux => CleanupDirs {
                downloads: home.join("Downloads"),
                cache: home.join(".cache"),
                trash: home.join(".local/share/Trash/files"),
            },
            Platform::Mac => CleanupDirs {
                downloads: home.join("Downloads"),
                cache: home.join("Library/Caches"),
                trash: home.join(".Trash"),
            },
        }
    }

    // --------------------------------------------------------- messages

    /// A plain-words explanation for when a helper program isn't installed.
    /// On Linux it names the Ubuntu package to install: the .deb only
    /// recommends these, so they can be missing.
    pub fn missing_tool_hint(&self, tool: &str) -> Option<&'static str> {
        match (self, tool) {
            (Platform::Mac, "brightness") => Some(
                "I can't change brightness on this Mac yet. Install the helper with: brew install brightness",
            ),
            (Platform::Linux, "brightnessctl") => Some(
                "I can't change brightness on this computer yet. Install the helper with: sudo apt install brightnessctl",
            ),
            (Platform::Linux, "wpctl") => Some(
                "I can't change the volume on this computer yet. Install the helper with: sudo apt install wireplumber",
            ),
            (Platform::Linux, "gsettings") => Some(
                "I can't change the text size on this computer yet. Install the helper with: sudo apt install libglib2.0-bin",
            ),
            (Platform::Mac, "gsettings") => Some("I can't change the text size on this computer."),
            _ => None,
        }
    }
}
