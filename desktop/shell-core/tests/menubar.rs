use pikko_bridge::NetworkKind;
use pikko_shell_core::appmatch::AppEntry;
use pikko_shell_core::menubar::{
    ABOUT_NAME, ClockFormat, FrontTracker, LocalTime, MAX_APP_NAME, MAX_DETAIL, MAX_SSID,
    ask_placeholder, ask_placeholder_for, battery_view, clock_text, front_app, network_kind,
    offline_or_connecting, plain_text, time_text, wifi_view, with_connectivity,
};
use pikko_shell_core::toplevel::Toplevel;
use unicode_segmentation::UnicodeSegmentation;

fn win(id: u32, app_id: &str, title: &str, activated: bool) -> Toplevel {
    Toplevel {
        id,
        app_id: app_id.into(),
        title: title.into(),
        activated,
        ..Toplevel::default()
    }
}

fn firefox() -> Vec<AppEntry> {
    vec![AppEntry {
        id: "firefox_firefox.desktop".into(),
        name: "Firefox".into(),
        wm_class: Some("firefox".into()),
    }]
}

// ------------------------------------------------------------ outside text

#[test]
fn plain_text_drops_controls_and_bidi_overrides() {
    assert_eq!(plain_text("Home\u{0}\u{7}\n\tNet", 32), "HomeNet");
    // A right-to-left override would make "Tax \u{202e}gpj.exe" read as
    // "Tax exe.jpg"; the override and its kin are dropped.
    assert_eq!(plain_text("Tax \u{202e}gpj.exe", 64), "Tax gpj.exe");
    assert_eq!(
        plain_text(
            "\u{2066}a\u{2067}b\u{2068}c\u{2069}\u{202a}d\u{202b}e\u{202c}",
            64
        ),
        "abcde"
    );
    // Other scripts are kept as they are.
    assert_eq!(plain_text("வீடு Wi-Fi", 32), "வீடு Wi-Fi");
    // Markup is just text.
    assert_eq!(
        plain_text("<b>x</b><img src=http://a/b>", 64),
        "<b>x</b><img src=http://a/b>"
    );
}

#[test]
fn plain_text_drops_line_separators_and_invisible_marks() {
    // Line and paragraph separators, LRM/RLM/ALM and the interlinear
    // annotation marks are invisible or reflow text: dropped.
    let s = "a\u{2028}b\u{2029}c\u{200e}d\u{200f}e\u{061c}f\u{fff9}g\u{fffa}h\u{fffb}i";
    assert_eq!(plain_text(s, 64), "abcdefghi");
}

#[test]
fn plain_text_drops_zero_width_and_soft_hyphen_characters() {
    // Zero width space, word joiner, the byte order mark (zero width
    // no-break space) and the soft hyphen hide or split text: dropped.
    let s = "a\u{200b}b\u{2060}c\u{feff}d\u{00ad}e";
    assert_eq!(plain_text(s, 64), "abcde");
    // The zero width joiner stays: emoji sequences need it.
    assert_eq!(plain_text("👩\u{200d}💻", 8), "👩\u{200d}💻");
}

#[test]
fn plain_text_truncates_with_an_ellipsis() {
    assert_eq!(plain_text("abcdef", 6), "abcdef");
    assert_eq!(plain_text("abcdefg", 6), "abcde…");
    assert_eq!(plain_text(&"x".repeat(100_000), 40).chars().count(), 40);
    assert_eq!(plain_text("  padded  ", 32), "padded");
    assert_eq!(plain_text("", 8), "");
    // Counted in characters, never cut inside one.
    // Counted in whole characters (grapheme clusters): வீ is one.
    assert_eq!(plain_text("வீடுவீடுவீடு", 5), "வீடுவீடு…");
}

/// `out` is `input` itself, or a prefix of it cut between two whole
/// characters, then "…"; and it is at most `max` characters.
fn whole(out: &str, input: &str, max: usize) {
    assert!(out.graphemes(true).count() <= max, "{out:?} is over {max}");
    if out == input {
        return;
    }
    let kept = out
        .strip_suffix('…')
        .unwrap_or_else(|| panic!("{out:?} has no …"));
    assert!(
        input.starts_with(kept),
        "{kept:?} is not a prefix of {input:?}"
    );
    assert!(
        input.grapheme_indices(true).any(|(i, _)| i == kept.len()),
        "{kept:?} cuts a character of {input:?} in two"
    );
}

#[test]
fn plain_text_never_cuts_a_character_in_two() {
    // Each வீ is two code points; a cut by code points would split one.
    let tamil = "வீவீவீவீவீ";
    assert_eq!(plain_text(tamil, 4), "வீவீவீ…");
    whole(&plain_text(tamil, 4), tamil, 4);
    // A family emoji is seven code points joined by ZWJ: one character.
    let family = "👩‍👩‍👧‍👦";
    let title = family.repeat(10);
    assert_eq!(plain_text(&title, 4), family.repeat(3) + "…");
    for max in 1..12 {
        whole(&plain_text(&title, max), &title, max);
    }
}

#[test]
fn a_long_tamil_wifi_name_is_cut_between_letters() {
    let name = "வீட்டு வைஃபை ".repeat(6);
    let w = wifi_view(name.as_bytes(), 60);
    whole(&w.ssid, name.trim(), MAX_SSID);
    assert!(w.ssid.ends_with('…'), "{}", w.ssid);
}

#[test]
fn a_zwj_emoji_title_is_cut_between_characters() {
    // Every offset of the emoji against the cut.
    for pad in 0..7 {
        let title = format!("Family{} {}", "!".repeat(pad), "👩‍👩‍👧‍👦".repeat(60));
        let f = front_app(&win(1, "org.example.Photos", &title, true), &[]).unwrap();
        let detail = format!("org.example.Photos · {title}");
        whole(&f.detail, &detail, MAX_DETAIL);
    }
}

#[test]
fn every_connection_type_has_an_honest_kind() {
    assert_eq!(network_kind(None), NetworkKind::Offline);
    assert_eq!(network_kind(Some("802-11-wireless")), NetworkKind::Wifi);
    assert_eq!(network_kind(Some("802-3-ethernet")), NetworkKind::Cable);
    // Anything else in use is still a connection, never "not connected".
    for other in [
        "gsm",
        "cdma",
        "bluetooth",
        "bridge",
        "bond",
        "vlan",
        "vpn",
        "wireguard",
        "pppoe",
        "x",
    ] {
        assert_eq!(network_kind(Some(other)), NetworkKind::Other, "{other}");
    }
}

// --------------------------------------------------------------- front app

#[test]
fn front_app_names_the_matched_entry_and_details_the_window() {
    let w = win(3, "firefox", "Plutos OS \u{202e}txt.exe", true);
    let f = front_app(&w, &firefox()).unwrap();
    assert_eq!(f.name, "Firefox");
    // The real app id and title, for hover: an app id that borrowed a name
    // can still be seen for what it is.
    assert_eq!(f.detail, "firefox · Plutos OS txt.exe");
}

#[test]
fn an_unmatched_app_shows_its_app_ids_last_part() {
    let w = win(1, "org.pikkoos.TestApp", "TestApp", true);
    let f = front_app(&w, &firefox()).unwrap();
    assert_eq!(f.name, "TestApp");
    assert_eq!(f.detail, "org.pikkoos.TestApp · TestApp");
}

#[test]
fn a_window_without_an_app_id_has_no_name() {
    // The title is never used as the app's name.
    assert_eq!(
        front_app(&win(1, "", "Totally Firefox", true), &firefox()),
        None
    );
    assert_eq!(front_app(&win(1, " . ", "x", true), &firefox()), None);
}

#[test]
fn front_names_and_details_are_bounded() {
    let long = "a".repeat(500);
    let w = win(1, &format!("org.{long}"), &long, true);
    let f = front_app(&w, &[]).unwrap();
    assert_eq!(f.name.chars().count(), MAX_APP_NAME);
    assert!(f.detail.chars().count() <= MAX_DETAIL, "{}", f.detail);
    let apps = vec![AppEntry {
        id: "x.desktop".into(),
        name: format!("Big\u{7}{long}"),
        wm_class: None,
    }];
    let f = front_app(&win(1, "x", "t", true), &apps).unwrap();
    assert!(f.name.starts_with("Bigaaa"), "{}", f.name);
    assert_eq!(f.name.chars().count(), MAX_APP_NAME);
}

#[test]
fn front_tracker_follows_focus_and_keeps_the_last_while_nothing_has_it() {
    let mut t = FrontTracker::default();
    let a = win(1, "a", "A", true);
    let b = win(2, "b", "B", false);
    assert_eq!(t.front(&[a.clone(), b.clone()]).map(|w| w.id), Some(1));
    // Focus moves to b.
    let a2 = Toplevel {
        activated: false,
        ..a.clone()
    };
    let b2 = Toplevel {
        activated: true,
        ..b.clone()
    };
    assert_eq!(t.front(&[a2.clone(), b2.clone()]).map(|w| w.id), Some(2));
    // The shell's own menu takes keyboard focus: no window is activated, b
    // is still the front app.
    let b3 = Toplevel {
        activated: false,
        ..b.clone()
    };
    assert_eq!(t.front(&[a2.clone(), b3.clone()]).map(|w| w.id), Some(2));
    // b is minimised: nothing is in front.
    let b4 = Toplevel {
        minimised: true,
        ..b3.clone()
    };
    assert_eq!(t.front(&[a2.clone(), b4]).map(|w| w.id), None);
    // b closes: nothing in front, and a later window with focus wins.
    assert_eq!(t.front(std::slice::from_ref(&a2)).map(|w| w.id), None);
    assert_eq!(t.front(&[]).map(|w| w.id), None);
    assert_eq!(t.front(&[win(5, "c", "C", true)]).map(|w| w.id), Some(5));
}

#[test]
fn ask_placeholder_names_the_app_only_on_screen() {
    assert_eq!(ask_placeholder(Some("Firefox")), "Ask to change Firefox");
    assert_eq!(ask_placeholder(None), "Ask your computer anything");
}

/// A never-show app in front is never named in the ask bar either.
#[test]
fn ask_placeholder_never_names_a_never_show_app() {
    assert_eq!(
        ask_placeholder_for(Some("KeePassXC"), true),
        "Ask to change this app"
    );
    assert_eq!(
        ask_placeholder_for(Some("Firefox"), false),
        "Ask to change Firefox"
    );
    assert_eq!(
        ask_placeholder_for(None, true),
        "Ask your computer anything"
    );
}

// -------------------------------------------------------------------- clock

fn t(weekday: u8, day: u8, month: u8, hour: u8, minute: u8) -> LocalTime {
    LocalTime {
        weekday,
        day,
        month,
        hour,
        minute,
    }
}

#[test]
fn clock_follows_gnome_clock_format() {
    assert_eq!(ClockFormat::from_setting("24h"), ClockFormat::H24);
    assert_eq!(ClockFormat::from_setting("12h"), ClockFormat::H12);
    assert_eq!(ClockFormat::from_setting("anything"), ClockFormat::H24);
    // The board's own example: Fri 27 Nov  10:42.
    assert_eq!(
        clock_text(&t(5, 27, 11, 10, 42), ClockFormat::H24),
        "Fri 27 Nov  10:42"
    );
    assert_eq!(
        clock_text(&t(1, 1, 1, 0, 5), ClockFormat::H24),
        "Mon 1 Jan  00:05"
    );
    assert_eq!(
        clock_text(&t(7, 31, 12, 0, 5), ClockFormat::H12),
        "Sun 31 Dec  12:05 AM"
    );
    assert_eq!(
        clock_text(&t(3, 4, 6, 12, 0), ClockFormat::H12),
        "Wed 4 Jun  12:00 PM"
    );
    assert_eq!(
        clock_text(&t(6, 9, 9, 23, 59), ClockFormat::H12),
        "Sat 9 Sep  11:59 PM"
    );
}

#[test]
fn the_time_alone_follows_the_clock_format() {
    // The lock screen's big clock: the menu bar's time, without the date.
    assert_eq!(time_text(17, 5, ClockFormat::H24), "17:05");
    assert_eq!(time_text(5, 5, ClockFormat::H24), "05:05");
    assert_eq!(time_text(17, 5, ClockFormat::H12), "5:05 PM");
    assert_eq!(time_text(0, 30, ClockFormat::H12), "12:30 AM");
    assert_eq!(time_text(12, 0, ClockFormat::H12), "12:00 PM");
    assert_eq!(time_text(23, 59, ClockFormat::H12), "11:59 PM");
}

#[test]
fn clock_never_panics_on_odd_input() {
    for (wd, mo) in [(0, 0), (8, 13), (255, 255)] {
        let s = clock_text(&t(wd, 40, mo, 99, 99), ClockFormat::H12);
        assert!(!s.is_empty());
    }
}

// --------------------------------------------------------- Wi-Fi, battery

#[test]
fn wifi_view_is_plain_bounded_text() {
    let w = wifi_view(b"Home", 74);
    assert_eq!((w.ssid.as_str(), w.strength), ("Home", 74));
    assert_eq!(wifi_view(b"Home", 250).strength, 100);
    // An SSID is bytes, not always UTF-8, and may hold control characters.
    assert_eq!(wifi_view(b"Caf\xe9\x1b[31m", 50).ssid, "Caf\u{fffd}[31m");
    assert_eq!(wifi_view("வீட்டு வைஃபை".as_bytes(), 50).ssid, "வீட்டு வைஃபை");
    assert!(wifi_view(&[b'a'; 300], 50).ssid.chars().count() <= MAX_SSID);
    assert_eq!(wifi_view(b"", 10).ssid, "");
}

#[test]
fn battery_view_only_for_a_present_battery() {
    // UPower's DisplayDevice: Type 2 is a battery; State 1 charging,
    // 2 discharging, 4 fully charged.
    let b = battery_view(2, true, 82.0, 2).unwrap();
    assert_eq!((b.percent, b.charging), (82, false));
    assert!(battery_view(2, true, 40.4, 1).unwrap().charging);
    assert_eq!(battery_view(2, true, 99.6, 4).unwrap().percent, 100);
    assert_eq!(battery_view(2, true, 140.0, 2).unwrap().percent, 100);
    assert_eq!(battery_view(2, true, -3.0, 2).unwrap().percent, 0);
    // No battery (a desktop), or nothing UPower trusts.
    assert_eq!(battery_view(0, false, 0.0, 0), None);
    assert_eq!(battery_view(2, false, 82.0, 2), None);
    assert_eq!(battery_view(1, true, 82.0, 2), None);
    assert_eq!(battery_view(2, true, f64::NAN, 2), None);
}

#[test]
fn about_names_the_preview() {
    assert_eq!(ABOUT_NAME, "Plutos OS preview on Ubuntu 26.04 LTS");
}

#[test]
fn connectivity_marks_a_sign_in_or_no_internet() {
    // NMConnectivityState: 0 unknown, 1 none, 2 portal, 3 limited, 4 full.
    assert_eq!(with_connectivity(NetworkKind::Wifi, 2), NetworkKind::Portal);
    assert_eq!(
        with_connectivity(NetworkKind::Cable, 2),
        NetworkKind::Portal
    );
    assert_eq!(
        with_connectivity(NetworkKind::Wifi, 3),
        NetworkKind::Limited
    );
    for other in [0, 1, 4, 99] {
        assert_eq!(
            with_connectivity(NetworkKind::Wifi, other),
            NetworkKind::Wifi,
            "{other}"
        );
    }
    // No connection stays offline whatever NetworkManager says.
    assert_eq!(
        with_connectivity(NetworkKind::Offline, 2),
        NetworkKind::Offline
    );
    assert_eq!(
        with_connectivity(NetworkKind::Offline, 3),
        NetworkKind::Offline
    );
}

#[test]
fn joining_a_network_shows_connecting_until_it_is_in_use() {
    assert_eq!(offline_or_connecting(true), NetworkKind::Connecting);
    assert_eq!(offline_or_connecting(false), NetworkKind::Offline);
    // No connectivity verdict applies to a network not joined yet.
    for c in 0..=4 {
        assert_eq!(
            with_connectivity(NetworkKind::Connecting, c),
            NetworkKind::Connecting
        );
    }
}
