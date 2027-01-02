//! The menu bar's pure parts: which app is in front and what to call it,
//! the clock's text, and Wi-Fi and battery as the bar shows them.
//!
//! Window titles, app ids, app names and Wi-Fi names are outside text: they
//! pass through [`plain_text`] (no control characters, no bidi overrides,
//! bounded length) before they reach a surface, and the surface still shows
//! them as text nodes only. None of them is ever sent to agentd.

use pikko_bridge::{BatteryView, NetworkKind, WifiView};
use unicode_segmentation::UnicodeSegmentation;

use crate::appmatch::{AppEntry, match_app};
use crate::toplevel::{Toplevel, ToplevelId};

/// What About says this is (the version comes with it).
pub const ABOUT_NAME: &str = "Plutos OS preview on Ubuntu 26.04 LTS";
/// The longest front-app name shown, in characters (grapheme clusters).
pub const MAX_APP_NAME: usize = 40;
/// The longest hover detail (app id and title), in characters.
pub const MAX_DETAIL: usize = 120;
/// The longest Wi-Fi name shown (an SSID is at most 32 bytes anyway).
pub const MAX_SSID: usize = 32;

/// `s` as plain text of at most `max_chars` characters: control characters,
/// the bidi embedding, override and isolate controls (so a title can't make
/// "gpj.exe" read as "exe.jpg"), and invisible marks and line separators
/// ([`is_invisible`]) removed, surrounding white space
/// trimmed, and cut with "…" when too long. Characters are what a reader
/// sees as one (extended grapheme clusters): a cut never splits a Tamil
/// syllable from its vowel sign, nor an emoji sequence joined by ZWJ.
pub fn plain_text(s: &str, max_chars: usize) -> String {
    let clean: String = s
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c) && !is_invisible(*c))
        .collect();
    cut_graphemes(clean.trim(), max_chars)
}

/// `s` itself when it has at most `max` graphemes; else its first `max - 1`
/// graphemes (trailing white space dropped) and "…".
pub(crate) fn cut_graphemes(s: &str, max: usize) -> String {
    if s.graphemes(true).count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.graphemes(true).take(max.saturating_sub(1)).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// Invisible or reflowing: the line and paragraph separators (U+2028,
/// U+2029), the directional marks LRM, RLM and ALM (U+200E, U+200F,
/// U+061C), the interlinear annotation marks (U+FFF9–U+FFFB), the zero
/// width space (U+200B), the word joiner (U+2060), the byte order mark
/// (U+FEFF) and the soft hyphen (U+00AD). The zero width joiner (U+200D)
/// stays: emoji sequences and some scripts need it.
pub(crate) fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{fff9}'
            ..='\u{fffb}' | '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{00ad}'
    )
}

/// U+202A–U+202E (embeddings, overrides, pop) and U+2066–U+2069 (isolates).
pub(crate) fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The app in front, as the menu bar shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontApp {
    /// The installed app's name, or the app id's last part when no
    /// `.desktop` entry matches.
    pub name: String,
    /// The window's real app id and title ("firefox · Page title"), for
    /// hover, so an app id that borrowed another app's name can be seen
    /// for what it is.
    pub detail: String,
}

/// The name and detail for `window`, or `None` when it has no app id (the
/// title is never used as an app's name).
pub fn front_app(window: &Toplevel, apps: &[AppEntry]) -> Option<FrontApp> {
    let app_id = window.app_id.trim();
    let last = app_id.rsplit('.').next().unwrap_or_default();
    let fallback = plain_text(last, MAX_APP_NAME);
    let matched = match_app(app_id, apps)
        .and_then(|id| apps.iter().find(|a| a.id == id))
        .map(|a| plain_text(&a.name, MAX_APP_NAME))
        .filter(|n| !n.is_empty());
    let name = matched.unwrap_or(fallback);
    if name.is_empty() {
        return None;
    }
    let id = plain_text(app_id, MAX_DETAIL);
    let title = plain_text(&window.title, MAX_DETAIL);
    let detail = if title.is_empty() {
        id
    } else {
        format!("{id} · {title}")
    };
    Some(FrontApp {
        name,
        detail: plain_text(&detail, MAX_DETAIL),
    })
}

/// Which window is in front: the activated one. While none is (the shell's
/// own menu has the keyboard, say), the last one stays in front as long as
/// it is open and not minimised.
#[derive(Debug, Clone, Default)]
pub struct FrontTracker {
    last: Option<ToplevelId>,
}

impl FrontTracker {
    pub fn front<'a>(&mut self, windows: &'a [Toplevel]) -> Option<&'a Toplevel> {
        if let Some(w) = windows.iter().find(|w| w.activated) {
            self.last = Some(w.id);
            return Some(w);
        }
        let w = self
            .last
            .and_then(|id| windows.iter().find(|w| w.id == id))
            .filter(|w| !w.minimised);
        if w.is_none() {
            self.last = None;
        }
        w
    }
}

/// The ask bar's placeholder after "Ask to change": the app's name stays in
/// the shell, shown to the user, and is never sent anywhere.
pub fn ask_placeholder(front_app: Option<&str>) -> String {
    match front_app {
        Some(app) => format!("Ask to change {app}"),
        None => "Ask your computer anything".to_owned(),
    }
}

/// The ask bar's placeholder after "Ask to change" when the app in front
/// may be on the never-show list: such an app is never named, not even on
/// screen in the ask bar (which the assistant's tree reads).
pub fn ask_placeholder_for(front_app: Option<&str>, never_show: bool) -> String {
    if never_show && front_app.is_some() {
        return "Ask to change this app".to_owned();
    }
    ask_placeholder(front_app)
}

/// GNOME's `org.gnome.desktop.interface clock-format`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClockFormat {
    #[default]
    H24,
    H12,
}

impl ClockFormat {
    /// `"12h"` is 12-hour; anything else (`"24h"`, unknown) is 24-hour.
    pub fn from_setting(s: &str) -> ClockFormat {
        if s == "12h" {
            ClockFormat::H12
        } else {
            ClockFormat::H24
        }
    }
}

/// A local wall-clock time, as the host reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    /// 1 (Monday) to 7 (Sunday).
    pub weekday: u8,
    /// 1 to 31.
    pub day: u8,
    /// 1 (January) to 12.
    pub month: u8,
    /// 0 to 23.
    pub hour: u8,
    /// 0 to 59.
    pub minute: u8,
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The board's clock: "Fri 27 Nov  10:42" (two spaces before the time), or
/// "Fri 27 Nov  10:42 AM" in 12-hour format.
pub fn clock_text(t: &LocalTime, f: ClockFormat) -> String {
    let pick = |names: &[&'static str], n: u8| {
        usize::from(n)
            .checked_sub(1)
            .and_then(|i| names.get(i))
            .copied()
            .unwrap_or("?")
    };
    let weekday = pick(&WEEKDAYS, t.weekday);
    let month = pick(&MONTHS, t.month);
    format!(
        "{weekday} {} {month}  {}",
        t.day,
        time_text(t.hour, t.minute, f)
    )
}

/// The time alone, as the menu bar shows it: "17:05", or "5:05 PM" in
/// 12-hour format. The lock screen's clock is this.
pub fn time_text(hour: u8, minute: u8, f: ClockFormat) -> String {
    let (hour, minute) = (hour % 24, minute % 60);
    match f {
        ClockFormat::H24 => format!("{hour:02}:{minute:02}"),
        ClockFormat::H12 => {
            let half = if hour < 12 { "AM" } else { "PM" };
            let h = match hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{h}:{minute:02} {half}")
        }
    }
}

/// The access point in use: its SSID (bytes, not always UTF-8) as plain
/// text, and its strength capped at 100.
pub fn wifi_view(ssid: &[u8], strength: u8) -> WifiView {
    WifiView {
        ssid: plain_text(&String::from_utf8_lossy(ssid), MAX_SSID),
        strength: strength.min(100),
    }
}

/// UPower's `DisplayDevice.Type` for a battery.
const UPOWER_BATTERY: u32 = 2;
/// UPower's `DisplayDevice.State` while charging.
const UPOWER_CHARGING: u32 = 1;

/// The battery from UPower's DisplayDevice (`Type`, `IsPresent`,
/// `Percentage`, `State`), or `None` when there is no battery to show.
pub fn battery_view(kind: u32, present: bool, percentage: f64, state: u32) -> Option<BatteryView> {
    if kind != UPOWER_BATTERY || !present || percentage.is_nan() {
        return None;
    }
    // Clamped to 0..=100 first, so the cast cannot truncate.
    let percent = percentage.round().clamp(0.0, 100.0) as u8;
    Some(BatteryView {
        percent,
        charging: state == UPOWER_CHARGING,
    })
}

/// NetworkManager's connection types (`Connection.Active.Type`) for Wi-Fi
/// and a cable.
const NM_WIFI: &str = "802-11-wireless";
const NM_ETHERNET: &str = "802-3-ethernet";

/// What the menu bar calls the primary connection, from its type (`None`:
/// there is none). Every other type in use is still a connection.
pub fn network_kind(conn_type: Option<&str>) -> NetworkKind {
    match conn_type {
        None => NetworkKind::Offline,
        Some(NM_WIFI) => NetworkKind::Wifi,
        Some(NM_ETHERNET) => NetworkKind::Cable,
        Some(_) => NetworkKind::Other,
    }
}

/// What the menu bar shows with no connection in use: Connecting while
/// NetworkManager is joining one (`activating`), else Offline.
pub fn offline_or_connecting(activating: bool) -> NetworkKind {
    if activating {
        NetworkKind::Connecting
    } else {
        NetworkKind::Offline
    }
}

/// NetworkManager's `Connectivity` for a network that wants a sign-in, and
/// for one with no way out to the internet.
const CONNECTIVITY_PORTAL: u32 = 2;
const CONNECTIVITY_LIMITED: u32 = 3;

/// What the menu bar calls a connection in use once NetworkManager's
/// `Connectivity` is known: a sign-in page, or no internet. Without a
/// connection, or with any other state (unknown, none, full), `kind` stays.
pub fn with_connectivity(kind: NetworkKind, connectivity: u32) -> NetworkKind {
    if matches!(kind, NetworkKind::Offline | NetworkKind::Connecting) {
        return kind;
    }
    match connectivity {
        CONNECTIVITY_PORTAL => NetworkKind::Portal,
        CONNECTIVITY_LIMITED => NetworkKind::Limited,
        _ => kind,
    }
}

/// The page that signs in to a network with a captive portal: the one
/// NetworkManager checks, which such networks send to their sign-in.
pub const PORTAL_URL: &str = "http://nmcheck.gnome.org/";
/// The notification for a network that wants a sign-in.
pub const PORTAL_TITLE: &str = "This network wants you to sign in";
pub const PORTAL_BODY: &str = "Sign in to get online.";
pub const PORTAL_ACTION: &str = "sign-in";
pub const PORTAL_LABEL: &str = "Sign in";
