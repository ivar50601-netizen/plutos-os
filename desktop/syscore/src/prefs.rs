//! The closed list of settings Settings may write. Web code names a
//! [`PrefKey`]; it never supplies a schema, a key or a path.
use serde::{Deserialize, Serialize};
use std::fmt;
use ts_rs::TS;

pub const BUNDLED_WALLPAPERS: [&str; 4] = ["sunrise", "dawn", "night", "monsoon"];

#[derive(Debug, Clone, PartialEq)]
pub enum PrefValue {
    Bool(bool),
    Int(i64),
    Double(f64),
    Str(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PrefType {
    Bool,
    Int {
        min: i64,
        max: i64,
    },
    Double {
        min: f64,
        max: f64,
    },
    Enum(&'static [&'static str]),
    /// 1..=80 chars, no '/', no control characters.
    Name,
    /// "HH:MM", 24-hour.
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrefSpec {
    pub schema: &'static str,
    pub key: &'static str,
    pub ty: PrefType,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PrefError {
    WrongType,
    NotAChoice,
    OutOfRange,
    BadName,
    BadTime,
    /// The key's schema is not installed on this system (a part of Pikko
    /// that owns it has not shipped yet).
    NotInstalled,
    /// The setting could not be written (locked down, or the store refused).
    NotWritable,
}

impl fmt::Display for PrefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PrefError::WrongType => "That isn't the right kind of value.",
            PrefError::NotAChoice => "That isn't one of the choices.",
            PrefError::OutOfRange => "That value is out of range.",
            PrefError::BadName => "That name isn't allowed.",
            PrefError::BadTime => "That isn't a time like 21:30.",
            PrefError::NotInstalled => "That setting isn't available on this system yet.",
            PrefError::NotWritable => "I couldn't change that setting.",
        })
    }
}

impl std::error::Error for PrefError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PrefKey {
    AccentColor,
    TextScale,
    CursorSize,
    CursorTheme,
    FontName,
    MonospaceFont,
    ClockFormat,
    EnableAnimations,
    HighContrast,
    ReduceMotion,
    ScreenReader,
    ScreenKeyboard,
    StickyKeys,
    EventSounds,
    MouseSpeed,
    TouchpadSpeed,
    MouseNaturalScroll,
    MouseLeftHanded,
    TouchpadNaturalScroll,
    TouchpadTapToClick,
    TouchpadTwoFinger,
    TouchpadDisableTyping,
    MouseAccel,
    Region,
    SchemeMode,
    WallpaperMode,
    WallpaperPhoto,
    SlideshowMinutes,
    DesktopIcons,
    DockAutohide,
    BundledWallpaper,
    DockPosition,
    LockClockStyle,
    ScreenOffBattery,
    ScreenOffPower,
    LockAfterOff,
    SleepAcMinutes,
    SleepBatteryMinutes,
    LidCloseAction,
    BatterySaverAuto,
    NightLight,
    NightLightTemperature,
    NightLightSchedule,
    NightLightFrom,
    NightLightTo,
    QuietHours,
    QuietFrom,
    QuietTo,
    AlertSound,
    Fcitx5,
    MagnifierScale,
    ScreenAccess,
}

/// Keys whose schema another sub-project creates (SP1, SP2, SP3). The store
/// reads them as `None` and refuses writes while their schema is missing.
pub const KEYS_OWNED_ELSEWHERE: &[PrefKey] = &[
    PrefKey::BundledWallpaper,
    PrefKey::NightLight,
    PrefKey::NightLightTemperature,
    PrefKey::ScreenOffBattery,
    PrefKey::ScreenOffPower,
    PrefKey::LockAfterOff,
    PrefKey::ScreenAccess,
];

const ACCENTS: &[&str] = &[
    "blue", "teal", "green", "yellow", "orange", "red", "pink", "purple", "slate", "brown",
];
const CLOCK: &[&str] = &["12h", "24h"];
const ACCEL: &[&str] = &["default", "flat", "adaptive"];
const SCHEME: &[&str] = &["follow", "light", "dark", "auto"];
const WALLPAPER_MODE: &[&str] = &["bundled", "photo", "slideshow", "time-of-day"];
const DOCK_POS: &[&str] = &["bottom", "left", "right"];
const LOCK_CLOCK: &[&str] = &["large", "small"];
const LID: &[&str] = &["sleep", "nothing"];
const NL_SCHEDULE: &[&str] = &["manual", "sunset", "custom"];
const ALERT: &[&str] = &["message", "bell", "complete", "off"];

const IFACE: &str = "org.gnome.desktop.interface";
const A11Y_IFACE: &str = "org.gnome.desktop.a11y.interface";
const A11Y_APPS: &str = "org.gnome.desktop.a11y.applications";
const A11Y_KBD: &str = "org.gnome.desktop.a11y.keyboard";
const SOUND: &str = "org.gnome.desktop.sound";
const MOUSE: &str = "org.gnome.desktop.peripherals.mouse";
const TOUCHPAD: &str = "org.gnome.desktop.peripherals.touchpad";
const LOCALE: &str = "org.gnome.system.locale";
const APPEARANCE: &str = "org.pikkoos.appearance";
const POWER: &str = "org.pikkoos.power";
const DISPLAYS: &str = "org.pikkoos.displays";
const NOTIFS: &str = "org.pikkoos.notifications";
const INPUT: &str = "org.pikkoos.input";
const ACCESS: &str = "org.pikkoos.accessibility";
const PRIVACY: &str = "org.pikkoos.privacy";
const SHELL: &str = "org.pikkoos.shell";

impl PrefKey {
    pub const ALL: [PrefKey; 52] = [
        PrefKey::AccentColor,
        PrefKey::TextScale,
        PrefKey::CursorSize,
        PrefKey::CursorTheme,
        PrefKey::FontName,
        PrefKey::MonospaceFont,
        PrefKey::ClockFormat,
        PrefKey::EnableAnimations,
        PrefKey::HighContrast,
        PrefKey::ReduceMotion,
        PrefKey::ScreenReader,
        PrefKey::ScreenKeyboard,
        PrefKey::StickyKeys,
        PrefKey::EventSounds,
        PrefKey::MouseSpeed,
        PrefKey::TouchpadSpeed,
        PrefKey::MouseNaturalScroll,
        PrefKey::MouseLeftHanded,
        PrefKey::TouchpadNaturalScroll,
        PrefKey::TouchpadTapToClick,
        PrefKey::TouchpadTwoFinger,
        PrefKey::TouchpadDisableTyping,
        PrefKey::MouseAccel,
        PrefKey::Region,
        PrefKey::SchemeMode,
        PrefKey::WallpaperMode,
        PrefKey::WallpaperPhoto,
        PrefKey::SlideshowMinutes,
        PrefKey::DesktopIcons,
        PrefKey::DockAutohide,
        PrefKey::BundledWallpaper,
        PrefKey::DockPosition,
        PrefKey::LockClockStyle,
        PrefKey::ScreenOffBattery,
        PrefKey::ScreenOffPower,
        PrefKey::LockAfterOff,
        PrefKey::SleepAcMinutes,
        PrefKey::SleepBatteryMinutes,
        PrefKey::LidCloseAction,
        PrefKey::BatterySaverAuto,
        PrefKey::NightLight,
        PrefKey::NightLightTemperature,
        PrefKey::NightLightSchedule,
        PrefKey::NightLightFrom,
        PrefKey::NightLightTo,
        PrefKey::QuietHours,
        PrefKey::QuietFrom,
        PrefKey::QuietTo,
        PrefKey::AlertSound,
        PrefKey::Fcitx5,
        PrefKey::MagnifierScale,
        PrefKey::ScreenAccess,
    ];

    /// The words a yes-or-no setting is kept as, where GNOME keeps it as a
    /// choice of two words (`(on, off)`): GNOME 50's `reduced-motion` is
    /// `'reduce'` or `'no-preference'`. The page still says yes or no.
    pub fn stored_words(self) -> Option<(&'static str, &'static str)> {
        match self {
            PrefKey::ReduceMotion => Some(("reduce", "no-preference")),
            _ => None,
        }
    }

    pub fn spec(self) -> PrefSpec {
        use PrefKey::*;
        use PrefType as T;
        let (schema, key, ty) = match self {
            AccentColor => (IFACE, "accent-color", T::Enum(ACCENTS)),
            TextScale => (
                IFACE,
                "text-scaling-factor",
                T::Double { min: 0.8, max: 2.0 },
            ),
            CursorSize => (IFACE, "cursor-size", T::Int { min: 16, max: 64 }),
            CursorTheme => (IFACE, "cursor-theme", T::Name),
            FontName => (IFACE, "font-name", T::Name),
            MonospaceFont => (IFACE, "monospace-font-name", T::Name),
            ClockFormat => (IFACE, "clock-format", T::Enum(CLOCK)),
            EnableAnimations => (IFACE, "enable-animations", T::Bool),
            HighContrast => (A11Y_IFACE, "high-contrast", T::Bool),
            ReduceMotion => (A11Y_IFACE, "reduced-motion", T::Bool),
            ScreenReader => (A11Y_APPS, "screen-reader-enabled", T::Bool),
            ScreenKeyboard => (A11Y_APPS, "screen-keyboard-enabled", T::Bool),
            StickyKeys => (A11Y_KBD, "stickykeys-enable", T::Bool),
            EventSounds => (SOUND, "event-sounds", T::Bool),
            MouseSpeed => (
                MOUSE,
                "speed",
                T::Double {
                    min: -1.0,
                    max: 1.0,
                },
            ),
            TouchpadSpeed => (
                TOUCHPAD,
                "speed",
                T::Double {
                    min: -1.0,
                    max: 1.0,
                },
            ),
            MouseNaturalScroll => (MOUSE, "natural-scroll", T::Bool),
            MouseLeftHanded => (MOUSE, "left-handed", T::Bool),
            TouchpadNaturalScroll => (TOUCHPAD, "natural-scroll", T::Bool),
            TouchpadTapToClick => (TOUCHPAD, "tap-to-click", T::Bool),
            TouchpadTwoFinger => (TOUCHPAD, "two-finger-scrolling-enabled", T::Bool),
            TouchpadDisableTyping => (TOUCHPAD, "disable-while-typing", T::Bool),
            MouseAccel => (MOUSE, "accel-profile", T::Enum(ACCEL)),
            Region => (LOCALE, "region", T::Name),
            SchemeMode => (APPEARANCE, "scheme-mode", T::Enum(SCHEME)),
            WallpaperMode => (APPEARANCE, "wallpaper-mode", T::Enum(WALLPAPER_MODE)),
            WallpaperPhoto => (APPEARANCE, "wallpaper-photo", T::Name),
            SlideshowMinutes => (
                APPEARANCE,
                "slideshow-minutes",
                T::Int { min: 5, max: 1440 },
            ),
            DesktopIcons => (APPEARANCE, "desktop-icons", T::Bool),
            DockAutohide => (APPEARANCE, "dock-autohide", T::Bool),
            BundledWallpaper => (SHELL, "wallpaper", T::Enum(&BUNDLED_WALLPAPERS)),
            DockPosition => (APPEARANCE, "dock-position", T::Enum(DOCK_POS)),
            LockClockStyle => (APPEARANCE, "lock-clock-style", T::Enum(LOCK_CLOCK)),
            ScreenOffBattery => (
                SHELL,
                "idle-screen-off-battery",
                T::Int { min: 0, max: 7200 },
            ),
            ScreenOffPower => (SHELL, "idle-screen-off-power", T::Int { min: 0, max: 7200 }),
            LockAfterOff => (SHELL, "idle-lock-after-off", T::Int { min: 0, max: 7200 }),
            SleepAcMinutes => (POWER, "sleep-ac-minutes", T::Int { min: 0, max: 120 }),
            SleepBatteryMinutes => (POWER, "sleep-battery-minutes", T::Int { min: 0, max: 120 }),
            LidCloseAction => (POWER, "lid-close-action", T::Enum(LID)),
            BatterySaverAuto => (POWER, "battery-saver-auto", T::Bool),
            NightLight => (SHELL, "night-light", T::Bool),
            NightLightTemperature => (
                SHELL,
                "night-light-temperature",
                T::Int {
                    min: 2700,
                    max: 6500,
                },
            ),
            NightLightSchedule => (DISPLAYS, "night-light-schedule", T::Enum(NL_SCHEDULE)),
            NightLightFrom => (DISPLAYS, "night-light-from", T::Time),
            NightLightTo => (DISPLAYS, "night-light-to", T::Time),
            QuietHours => (NOTIFS, "quiet-hours", T::Bool),
            QuietFrom => (NOTIFS, "quiet-from", T::Time),
            QuietTo => (NOTIFS, "quiet-to", T::Time),
            AlertSound => (NOTIFS, "alert-sound", T::Enum(ALERT)),
            Fcitx5 => (INPUT, "fcitx5", T::Bool),
            MagnifierScale => (ACCESS, "magnifier-scale", T::Double { min: 1.5, max: 8.0 }),
            ScreenAccess => (PRIVACY, "screen-access", T::Bool),
        };
        PrefSpec { schema, key, ty }
    }

    /// The schema default, for keys whose default is a valid value.
    /// `None` for `WallpaperPhoto` (empty means no photo chosen).
    pub fn default_value(self) -> Option<PrefValue> {
        use PrefKey::*;
        let s = |v: &str| Some(PrefValue::Str(v.to_string()));
        let b = |v: bool| Some(PrefValue::Bool(v));
        let i = |v: i64| Some(PrefValue::Int(v));
        let d = |v: f64| Some(PrefValue::Double(v));
        match self {
            AccentColor => s("blue"),
            TextScale => d(1.0),
            CursorSize => i(24),
            CursorTheme => s("Adwaita"),
            FontName => s("Inter 11"),
            MonospaceFont => s("IBM Plex Mono 10"),
            ClockFormat => s("12h"),
            EnableAnimations => b(true),
            HighContrast | ReduceMotion | ScreenReader | ScreenKeyboard | StickyKeys => b(false),
            EventSounds => b(true),
            MouseSpeed | TouchpadSpeed => d(0.0),
            MouseNaturalScroll | MouseLeftHanded => b(false),
            TouchpadNaturalScroll
            | TouchpadTapToClick
            | TouchpadTwoFinger
            | TouchpadDisableTyping => b(true),
            MouseAccel => s("default"),
            Region => s("en_IN"),
            SchemeMode => s("follow"),
            WallpaperMode => s("bundled"),
            WallpaperPhoto => None,
            SlideshowMinutes => i(30),
            DesktopIcons => b(true),
            DockAutohide => b(true),
            BundledWallpaper => s("sunrise"),
            DockPosition => s("bottom"),
            LockClockStyle => s("large"),
            ScreenOffBattery => i(300),
            ScreenOffPower => i(600),
            LockAfterOff => i(60),
            SleepAcMinutes => i(30),
            SleepBatteryMinutes => i(10),
            LidCloseAction => s("sleep"),
            BatterySaverAuto => b(true),
            NightLight => b(false),
            NightLightTemperature => i(4500),
            NightLightSchedule => s("manual"),
            NightLightFrom => s("21:00"),
            NightLightTo => s("07:00"),
            QuietHours => b(false),
            QuietFrom => s("22:00"),
            QuietTo => s("07:00"),
            AlertSound => s("message"),
            Fcitx5 => b(false),
            MagnifierScale => d(2.0),
            ScreenAccess => b(false),
        }
    }
}

fn valid_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && (s[0..2].parse::<u8>().unwrap_or(99) < 24)
        && (s[3..5].parse::<u8>().unwrap_or(99) < 60)
}

pub fn validate(key: PrefKey, v: &PrefValue) -> Result<(), PrefError> {
    match (key.spec().ty, v) {
        (PrefType::Bool, PrefValue::Bool(_)) => Ok(()),
        (PrefType::Int { min, max }, PrefValue::Int(n)) => {
            if (min..=max).contains(n) {
                Ok(())
            } else {
                Err(PrefError::OutOfRange)
            }
        }
        (PrefType::Double { min, max }, PrefValue::Double(x)) => {
            if x.is_finite() && *x >= min && *x <= max {
                Ok(())
            } else {
                Err(PrefError::OutOfRange)
            }
        }
        (PrefType::Enum(choices), PrefValue::Str(s)) => {
            if choices.contains(&s.as_str()) {
                Ok(())
            } else {
                Err(PrefError::NotAChoice)
            }
        }
        (PrefType::Name, PrefValue::Str(s)) => {
            let n = s.chars().count();
            if (1..=80).contains(&n) && !s.contains('/') && !s.chars().any(char::is_control) {
                Ok(())
            } else {
                Err(PrefError::BadName)
            }
        }
        (PrefType::Time, PrefValue::Str(s)) => {
            if valid_time(s) {
                Ok(())
            } else {
                Err(PrefError::BadTime)
            }
        }
        _ => Err(PrefError::WrongType),
    }
}
