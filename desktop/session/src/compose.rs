//! The session's labwc configuration folder: the package's files with the
//! user's stored choices laid over them, written under
//! `$XDG_RUNTIME_DIR/pikko/labwc`. `pikko-session` composes it before labwc
//! starts (labwc reads its `-C` folder at startup, so `pikko-session-start`
//! would be too late); Settings calls [`compose_user_config`] again after
//! each change and then runs `labwc --reconfigure`. The package folder is
//! never written.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pikko_syscore::labwc_cfg::{AccelProfile, DevicePrefs, LibinputPrefs, compose_dir};
use pikko_syscore::shortcuts::Bindings;

use crate::env::{ensure_private_dir, pikko_dir};

const GSETTINGS: &str = "/usr/bin/gsettings";
/// All the `gsettings` reads together must finish within this, so a hung
/// settings daemon cannot hold up the session.
const READ_BUDGET: Duration = Duration::from_secs(3);

const IFACE: &str = "org.gnome.desktop.interface";
const A11Y_IFACE: &str = "org.gnome.desktop.a11y.interface";
const A11Y_KBD: &str = "org.gnome.desktop.a11y.keyboard";
const MOUSE: &str = "org.gnome.desktop.peripherals.mouse";
const TOUCHPAD: &str = "org.gnome.desktop.peripherals.touchpad";
const ACCESS: &str = "org.pikkoos.accessibility";

/// The composed folder inside the runtime folder.
pub fn composed_dir(runtime: &Path) -> PathBuf {
    pikko_dir(runtime).join("labwc")
}

/// The file that says which of the person's layouts the compositor starts in
/// (its number in their list), while the menu bar's layout picker has moved
/// it off the first. A runtime file: a new sign-in starts from the first.
pub fn layout_first_path(runtime: &Path) -> PathBuf {
    pikko_dir(runtime).join("layout-first")
}

/// The layout the compositor starts in, as the picker last set it (0 when
/// there is no file or it holds anything but a small number).
pub fn layout_first(runtime: &Path) -> usize {
    std::fs::read_to_string(layout_first_path(runtime))
        .ok()
        .and_then(|t| t.trim().parse::<usize>().ok())
        .filter(|n| *n < 64)
        .unwrap_or(0)
}

/// Records the layout to start in (0 removes the file). The next
/// [`compose_user_config`] puts it first in `XKB_DEFAULT_LAYOUT`.
pub fn set_layout_first(runtime: &Path, first: usize) -> std::io::Result<()> {
    let path = layout_first_path(runtime);
    if first == 0 {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    ensure_private_dir(&pikko_dir(runtime))?;
    std::fs::write(&path, format!("{first}\n"))
}

/// Runs `labwc --reconfigure` (blocking): the running compositor reads the
/// composed folder again, layouts included.
pub fn reconfigure_labwc() -> bool {
    Command::new(crate::env::LABWC_BIN)
        .arg("--reconfigure")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// `gsettings get SCHEMA KEY` (fixed argv, no shell), trimmed. `None` when
/// the schema or key is missing, the command fails, or the budget is spent.
fn gsettings_get(schema: &str, key: &str, deadline: Instant) -> Option<String> {
    let mut child = Command::new(GSETTINGS)
        .args(["get", schema, key])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let status = loop {
        if let Some(st) = child.try_wait().ok()? {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !status.success() {
        return None;
    }
    let mut out = String::new();
    child
        .stdout
        .take()?
        .take(4096)
        .read_to_string(&mut out)
        .ok()?;
    Some(out.trim().to_string())
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_f64(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// An integer as GVariant prints it, with or without a `uint32 ` prefix.
fn parse_i64(s: &str) -> Option<i64> {
    s.strip_prefix("uint32 ").unwrap_or(s).trim().parse().ok()
}

/// A GVariant string: `'Yaru'`. Quotes inside are refused.
fn parse_str(s: &str) -> Option<String> {
    let inner = s.strip_prefix('\'')?.strip_suffix('\'')?;
    (!inner.contains('\'') && !inner.contains('\\')).then(|| inner.to_string())
}

/// `reduced-motion` as `gsettings get` prints it: GNOME 50 keeps a word
/// there ('reduce' or 'no-preference'), quoted.
fn parse_reduced_motion(s: &str) -> Option<bool> {
    parse_str(s).map(|w| pikko_shell_core::a11y::reduces_motion(&w))
}

fn parse_accel(s: &str) -> Option<AccelProfile> {
    match parse_str(s)?.as_str() {
        "flat" => Some(AccelProfile::Flat),
        "adaptive" => Some(AccelProfile::Adaptive),
        _ => None, // "default": the base file's own setting stays
    }
}

/// The stored pointer, touchpad, magnifier, cursor, sticky and reduce-motion values.
/// Anything that cannot be read stays unset, and the package's value stands.
struct Stored {
    libinput: LibinputPrefs,
    /// NaN when unread (the composer then leaves the package value alone).
    magnifier: f64,
    cursor_size: i64,
    cursor_theme: String,
    sticky: bool,
    /// Reduce motion: pikko-labwc then plays no window animations.
    reduce_motion: bool,
}

fn read_stored(deadline: Instant) -> Stored {
    let get = |schema: &str, key: &str| gsettings_get(schema, key, deadline);
    let touchpad = DevicePrefs {
        natural_scroll: get(TOUCHPAD, "natural-scroll").and_then(|v| parse_bool(&v)),
        pointer_speed: get(TOUCHPAD, "speed").and_then(|v| parse_f64(&v)),
        tap: get(TOUCHPAD, "tap-to-click").and_then(|v| parse_bool(&v)),
        disable_while_typing: get(TOUCHPAD, "disable-while-typing").and_then(|v| parse_bool(&v)),
        ..DevicePrefs::default()
    };
    let mouse = DevicePrefs {
        natural_scroll: get(MOUSE, "natural-scroll").and_then(|v| parse_bool(&v)),
        left_handed: get(MOUSE, "left-handed").and_then(|v| parse_bool(&v)),
        pointer_speed: get(MOUSE, "speed").and_then(|v| parse_f64(&v)),
        accel_profile: get(MOUSE, "accel-profile").and_then(|v| parse_accel(&v)),
        ..DevicePrefs::default()
    };
    Stored {
        libinput: LibinputPrefs { touchpad, mouse },
        magnifier: get(ACCESS, "magnifier-scale")
            .and_then(|v| parse_f64(&v))
            .unwrap_or(f64::NAN),
        cursor_size: get(IFACE, "cursor-size")
            .and_then(|v| parse_i64(&v))
            .unwrap_or(24),
        cursor_theme: get(IFACE, "cursor-theme")
            .and_then(|v| parse_str(&v))
            .unwrap_or_else(|| "Yaru".to_string()),
        sticky: get(A11Y_KBD, "stickykeys-enable")
            .and_then(|v| parse_bool(&v))
            .unwrap_or(false),
        reduce_motion: get(A11Y_IFACE, "reduced-motion")
            .and_then(|v| parse_reduced_motion(&v))
            .unwrap_or(false),
    }
}

/// Composes `pkg_dir` plus the user's choices (`user_dir/shortcuts.json`,
/// `user_dir/rc.override.xml` and the stored GSettings values) into
/// `$XDG_RUNTIME_DIR/pikko/labwc` and returns that folder. The single place
/// that calls [`compose_dir`] for the session; the output is replaced
/// atomically and `pkg_dir` is never written.
pub fn compose_user_config(
    pkg_dir: &Path,
    user_dir: &Path,
    runtime: &Path,
) -> std::io::Result<PathBuf> {
    ensure_private_dir(&pikko_dir(runtime))?;
    let out = composed_dir(runtime);
    let stored = read_stored(Instant::now() + READ_BUDGET);
    compose_dir(
        pkg_dir,
        user_dir,
        &out,
        &Bindings::default(),
        &stored.libinput,
        stored.magnifier,
        (stored.cursor_size, &stored.cursor_theme),
        stored.sticky,
        !stored.reduce_motion,
    )?;
    add_keyboard_layout(&out, layout_first(runtime));
    Ok(out)
}

/// Adds the person's keyboard layouts (GNOME's input sources) and the key that
/// switches between them to the composed
/// `environment`, so `labwc --reconfigure` applies a change at once and the
/// next sign-in starts with the same layouts. Best effort: with no layout
/// setting, or on any error, the file stays as composed (one log line).
fn add_keyboard_layout(out: &Path, first: usize) {
    let Some(xkb) = crate::env::gnome_xkb_layout() else {
        return;
    };
    let xkb = crate::env::rotated(&xkb, first);
    let file = out.join("environment");
    let result = std::fs::read_to_string(&file).and_then(|mut text| {
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "XKB_DEFAULT_LAYOUT={}\nXKB_DEFAULT_VARIANT={}\n",
            xkb.layouts, xkb.variants
        ));
        // Alt+Shift (or the person's own group key) switches between them.
        let options = crate::env::gnome_xkb_options_text();
        if let Some(options) = crate::env::xkb_options(&xkb, options.as_deref()) {
            text.push_str(&format!("XKB_DEFAULT_OPTIONS={options}\n"));
        }
        std::fs::write(&file, text)
    });
    if let Err(e) = result {
        eprintln!("pikko-session: can't add the keyboard layout to the labwc environment: {e}");
    }
}

/// The user's pikko folder, `~/.config/pikko`.
pub fn user_config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())?;
    Some(home.join(".config").join("pikko"))
}

/// The folder labwc starts with: the composed one, or when composing fails
/// for any reason (one log line), the package folder, so the session always
/// starts.
pub fn labwc_config_for_session(pkg_dir: &Path, runtime: &Path) -> PathBuf {
    let Some(user) = user_config_dir() else {
        eprintln!("pikko-session: no home folder; labwc uses the package config");
        return pkg_dir.to_path_buf();
    };
    match compose_user_config(pkg_dir, &user, runtime) {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!(
                "pikko-session: can't compose the labwc config ({e}); using the package config"
            );
            pkg_dir.to_path_buf()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GNOME 50's `reduced-motion` is a choice of words, which `gsettings get`
    /// prints quoted.
    #[test]
    fn reduced_motion_is_read_as_gnome_prints_it() {
        assert_eq!(parse_reduced_motion("'reduce'"), Some(true));
        assert_eq!(parse_reduced_motion("'no-preference'"), Some(false));
        assert_eq!(parse_reduced_motion("'something-new'"), Some(false));
        assert_eq!(parse_reduced_motion("reduce"), None);
        assert_eq!(parse_reduced_motion(""), None);
    }

    #[test]
    fn parse_bool_takes_only_true_and_false() {
        assert_eq!(parse_bool("true"), Some(true));
        assert_eq!(parse_bool("false"), Some(false));
        for bad in ["", "True", "1", "'true'", " true"] {
            assert_eq!(parse_bool(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn parse_f64_refuses_what_is_not_a_finite_number() {
        assert_eq!(parse_f64("1.5"), Some(1.5));
        assert_eq!(parse_f64("-0.25"), Some(-0.25));
        assert_eq!(parse_f64("3"), Some(3.0));
        for bad in ["NaN", "nan", "inf", "-inf", "infinity", "", "abc", "1.2.3"] {
            assert_eq!(parse_f64(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn parse_i64_reads_a_uint32_prefix_or_a_bare_number() {
        assert_eq!(parse_i64("uint32 24"), Some(24));
        assert_eq!(parse_i64("24"), Some(24));
        assert_eq!(parse_i64("-3"), Some(-3));
        assert_eq!(parse_i64("uint32  7"), Some(7));
        for bad in ["", "uint32 ", "uint32", "int32 24", "2.5", "'24'", "abc"] {
            assert_eq!(parse_i64(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn parse_str_unquotes_and_refuses_quotes_and_backslashes_inside() {
        assert_eq!(parse_str("'Yaru'"), Some("Yaru".to_string()));
        assert_eq!(parse_str("''"), Some(String::new()));
        assert_eq!(parse_str("'Yaru-dark'"), Some("Yaru-dark".to_string()));
        // A quote inside, a backslash inside, a missing quote at either end.
        assert_eq!(parse_str("'it's'"), None);
        assert_eq!(parse_str("'a\\'b'"), None);
        assert_eq!(parse_str("'a\\nb'"), None);
        assert_eq!(parse_str("Yaru"), None);
        assert_eq!(parse_str("'Yaru"), None);
        assert_eq!(parse_str("Yaru'"), None);
        assert_eq!(parse_str("'"), None);
        assert_eq!(parse_str(""), None);
    }

    #[test]
    fn parse_accel_maps_flat_and_adaptive_and_leaves_default_alone() {
        assert_eq!(parse_accel("'flat'"), Some(AccelProfile::Flat));
        assert_eq!(parse_accel("'adaptive'"), Some(AccelProfile::Adaptive));
        // "default": the base file's own setting stays.
        assert_eq!(parse_accel("'default'"), None);
        assert_eq!(parse_accel("'other'"), None);
        assert_eq!(parse_accel("flat"), None);
        assert_eq!(parse_accel(""), None);
    }

    #[test]
    fn layout_first_is_zero_without_a_file_or_with_junk() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(layout_first(dir.path()), 0, "no file");
        std::fs::create_dir_all(pikko_dir(dir.path())).unwrap();
        let file = layout_first_path(dir.path());
        for junk in ["", "abc", "-1", "1.5", "2 3", "99999999999999999999999"] {
            std::fs::write(&file, junk).unwrap();
            assert_eq!(layout_first(dir.path()), 0, "{junk:?}");
        }
    }

    #[test]
    fn layout_first_reads_a_small_number_and_refuses_64_or_more() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pikko_dir(dir.path())).unwrap();
        let file = layout_first_path(dir.path());
        for (text, want) in [
            ("1\n", 1),
            ("  2  ", 2),
            ("63\n", 63),
            ("64\n", 0),
            ("100", 0),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(layout_first(dir.path()), want, "{text:?}");
        }
    }

    #[test]
    fn set_layout_first_writes_the_number_and_zero_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = layout_first_path(dir.path());
        // Zero with no file is fine and leaves none.
        set_layout_first(dir.path(), 0).unwrap();
        assert!(!file.exists());
        set_layout_first(dir.path(), 2).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "2\n");
        assert_eq!(layout_first(dir.path()), 2);
        set_layout_first(dir.path(), 0).unwrap();
        assert!(!file.exists(), "0 removes the file");
        assert_eq!(layout_first(dir.path()), 0);
    }
}
