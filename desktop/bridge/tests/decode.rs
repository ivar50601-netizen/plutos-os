//! The bridge is a security boundary: these tests pin what web code may send.

use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use pikko_bridge::{
    AccessSetting, AccessView, AgentCard, AppGroup, BackgroundView, BatteryView, BinItem,
    BridgeError, Call, ClipKind, ClipView, DEFAULT_APPROVE_LABEL, DockApp, Envelope, Event,
    FirstPlugView, GreeterPowerAction, GreeterState, HomeReview, IndicatorKind, IndicatorView,
    LockAuthState, LockCard, MAX_MESSAGE_BYTES, MediaAction, MediaState, MediaView, MissedView,
    MovedItem, Namespace, NativeSlot, NetworkKind, NotificationAction, NotificationView,
    OpenWithApp, OsdKind, PapReadingView, PlugChoice, PowerAction, PowerView, Rect, Reply,
    ResultAction, ResultGroup, ResultItem, ResultKind, RingAnswer, RingKind, RingView, RingingView,
    SearchMode, ShellTarget, Side, SleptCardView, SleptKind, SnippetView, SoundOutput, Surface,
    TextScale, TierGroup, TierKind, ToastChoice, TrayMenuRow, UserTile, WallpaperScreen, WifiNet,
    WifiView, WindowAction, WindowView, allowed, decode, pap_surface_name,
};
use ts_rs::{Config, TS, TypeVisitor};
use uuid::Uuid;

const ALL_SURFACES: [Surface; 15] = [
    Surface::MenuBar,
    Surface::Dock,
    Surface::ControlCentre,
    Surface::NotificationHistory,
    Surface::Banners,
    Surface::Osd,
    Surface::CommandBar,
    Surface::Dialog,
    Surface::WallpaperPicker,
    Surface::ComputerControlBar,
    Surface::Ringing,
    Surface::Lock,
    Surface::Greeter,
    Surface::FirstRun,
    Surface::TestPage,
];

const ALL_NAMESPACES: [Namespace; 26] = [
    Namespace::Surface,
    Namespace::Shell,
    Namespace::Agent,
    Namespace::Apps,
    Namespace::Windows,
    Namespace::Net,
    Namespace::Bt,
    Namespace::Sound,
    Namespace::Display,
    Namespace::Focus,
    Namespace::Notify,
    Namespace::Search,
    Namespace::Clip,
    Namespace::Snippets,
    Namespace::Power,
    Namespace::Displays,
    Namespace::Wallpaper,
    Namespace::Cc,
    Namespace::Lock,
    Namespace::Greeter,
    Namespace::FirstRun,
    Namespace::Present,
    Namespace::Background,
    Namespace::Home,
    Namespace::Pap,
    Namespace::Ringer,
];

fn ask(text: &str) -> String {
    serde_json::json!({ "id": 7, "body": { "call": "agent_ask", "args": { "text": text } } })
        .to_string()
}

// ---------------------------------------------------------------- decoding

#[test]
fn unknown_field_rejected() {
    let cases = [
        // An extra key next to the envelope's id and body.
        r#"{"id":1,"body":{"call":"surface_ready"},"x":1}"#,
        // An extra key next to call and args.
        r#"{"id":1,"body":{"call":"agent_ask","args":{"text":"hi"},"x":1}}"#,
        // An extra key inside a variant's args.
        r#"{"id":1,"body":{"call":"agent_ask","args":{"text":"hi","stream":true}}}"#,
        r#"{"id":1,"body":{"call":"surface_set_input_rects","args":{"rects":[{"x":0,"y":0,"width":1,"height":1,"z":0}]}}}"#,
        r#"{"id":1,"body":{"call":"surface_set_protected_rects","args":{"rects":[{"x":0,"y":0,"width":-1,"height":1}]}}}"#,
        // A call nobody defined.
        r#"{"id":1,"body":{"call":"shell_run","args":{"command":"rm -rf ~"}}}"#,
        // Args given to a call that takes none.
        r#"{"id":1,"body":{"call":"surface_ready","args":{"path":"/etc"}}}"#,
        // The namespace form, which is not the wire format.
        r#"{"id":1,"body":{"call":"agent.ask","args":{"text":"hi"}}}"#,
        // Wrong types and missing parts.
        r#"{"id":"1","body":{"call":"surface_ready"}}"#,
        r#"{"id":1}"#,
        r#"{"id":1,"body":{"call":"agent_ask"}}"#,
        r#"{"id":1,"body":{"call":"agent_approve","args":{"id":"not-a-uuid"}}}"#,
        // Not JSON, or JSON with trailing junk.
        r#"surface_ready"#,
        r#"{"id":1,"body":{"call":"surface_ready"}} {"#,
        "",
    ];
    for raw in cases {
        assert_eq!(
            decode(Surface::Dock, raw),
            Err(BridgeError::Malformed),
            "{raw}"
        );
    }
    // The same messages without the extras are fine.
    assert!(decode(Surface::Dock, r#"{"id":1,"body":{"call":"surface_ready"}}"#).is_ok());
    assert!(decode(Surface::Dock, &ask("hi")).is_ok());
}

/// serde would also accept structs written as arrays, `null` args and
/// duplicate keys; the bridge accepts only the shape the TypeScript types
/// describe.
#[test]
fn array_forms_rejected() {
    let id = Uuid::nil();
    let cases = [
        r#"[7,{"call":"surface_ready"}]"#.to_owned(),
        r#"{"id":7,"body":["agent_ask",{"text":"hi"}]}"#.to_owned(),
        r#"{"id":7,"body":["surface_ready"]}"#.to_owned(),
        r#"{"id":7,"body":{"call":"agent_ask","args":["hi"]}}"#.to_owned(),
        // Args before call makes serde buffer them; still no arrays.
        r#"{"id":7,"body":{"args":["hi"],"call":"agent_ask"}}"#.to_owned(),
        r#"{"id":7,"body":{"call":"surface_set_input_rects","args":{"rects":[[0,0,1,1]]}}}"#
            .to_owned(),
        // `null` args on a call that takes none.
        r#"{"id":7,"body":{"call":"surface_ready","args":null}}"#.to_owned(),
        r#"{"id":7,"body":{"call":"agent_tiers","args":null}}"#.to_owned(),
        // Duplicate keys, at each level.
        r#"{"id":7,"id":8,"body":{"call":"surface_ready"}}"#.to_owned(),
        r#"{"id":7,"body":{"call":"agent_ask","args":{"text":"a","text":"b"}}}"#.to_owned(),
        // Ids exactly as the host wrote them (lowercase, hyphenated).
        format!(
            r#"{{"id":7,"body":{{"call":"agent_approve","args":{{"id":"{}"}}}}}}"#,
            id.simple()
        ),
        r#"{"id":7,"body":{"call":"agent_approve","args":{"id":"6F9619FF-8B86-D011-B42D-00C04FC964FF"}}}"#.to_owned(),
    ];
    for raw in &cases {
        assert_eq!(
            decode(Surface::CommandBar, raw),
            Err(BridgeError::Malformed),
            "{raw}"
        );
    }
    // Key order is free, and whitespace and escapes are fine.
    let ok = [
        r#"{"body":{"args":{"text":"hi"},"call":"agent_ask"},"id":7}"#,
        "{ \"id\" : 7 ,\n \"body\" : { \"call\" : \"agent_ask\", \"args\": {\"text\":\"\\u0068i\"} } }",
        r#"{"id":7,"body":{"call":"agent_approve","args":{"id":"6f9619ff-8b86-d011-b42d-00c04fc964ff"}}}"#,
    ];
    for raw in ok {
        assert!(decode(Surface::CommandBar, raw).is_ok(), "{raw}");
    }
}

#[test]
fn message_over_64k_rejected_before_parsing() {
    assert_eq!(MAX_MESSAGE_BYTES, 65_536);

    // Not even JSON: the size check comes first, so it is TooBig, not Malformed.
    let junk = "{".repeat(MAX_MESSAGE_BYTES + 1);
    assert_eq!(decode(Surface::Dock, &junk), Err(BridgeError::TooBig));

    // A well-formed, allowed call that is one byte over.
    let overhead = ask("").len();
    let over = ask(&"a".repeat(MAX_MESSAGE_BYTES + 1 - overhead));
    assert_eq!(over.len(), MAX_MESSAGE_BYTES + 1);
    assert_eq!(decode(Surface::Dock, &over), Err(BridgeError::TooBig));

    // Exactly at the cap is accepted.
    let at = ask(&"a".repeat(MAX_MESSAGE_BYTES - overhead));
    assert_eq!(at.len(), MAX_MESSAGE_BYTES);
    assert!(decode(Surface::Dock, &at).is_ok());

    // The cap counts bytes, not characters.
    let tamil = "த"; // 3 bytes in UTF-8
    let text = tamil.repeat((MAX_MESSAGE_BYTES - overhead) / 3 + 1);
    assert!(text.chars().count() + overhead <= MAX_MESSAGE_BYTES);
    assert_eq!(decode(Surface::Dock, &ask(&text)), Err(BridgeError::TooBig));

    // Size is checked before permissions too: a surface never learns more.
    assert_eq!(decode(Surface::MenuBar, &over), Err(BridgeError::TooBig));
}

#[test]
fn dock_may_ask_menubar_may_not() {
    let env = decode(Surface::Dock, &ask("make the text bigger")).unwrap();
    assert_eq!(
        env,
        Envelope {
            id: 7,
            body: Call::AgentAsk {
                text: "make the text bigger".into()
            }
        }
    );
    assert_eq!(
        decode(Surface::MenuBar, &ask("make the text bigger")),
        Err(BridgeError::NotAllowed(Namespace::Agent))
    );
    // Everyone may manage their own surface.
    for s in ALL_SURFACES {
        assert!(
            decode(s, r#"{"id":2,"body":{"call":"surface_close"}}"#).is_ok(),
            "{s:?}"
        );
    }
}

fn body(call: serde_json::Value) -> String {
    serde_json::json!({ "id": 9, "body": call }).to_string()
}

/// Agent mode: the menu bar's "Stop all jobs" is one call with no arguments
/// (it names no job and no path). The host answers only the menu bar.
#[test]
fn the_menu_bar_can_ask_to_stop_all_jobs_with_no_arguments() {
    let stop = body(serde_json::json!({"call":"shell_stop_jobs"}));
    assert_eq!(
        decode(Surface::MenuBar, &stop).unwrap().body,
        Call::ShellStopJobs
    );
    assert_eq!(Call::ShellStopJobs.namespace(), Namespace::Shell);
    // Arguments are refused, not ignored.
    let with_args = body(serde_json::json!({"call":"shell_stop_jobs","args":{"id":"x"}}));
    assert!(decode(Surface::MenuBar, &with_args).is_err());
}

/// The looking dot's "Stop reading <App>": one app id, in the shell's
/// namespace (the host answers only the menu bar), nothing else.
#[test]
fn the_menu_bar_can_ask_to_stop_reading_one_app() {
    let stop =
        body(serde_json::json!({"call":"shell_stop_reading","args":{"app_id":"org.example.Mail"}}));
    let call = Call::ShellStopReading {
        app_id: "org.example.Mail".into(),
    };
    assert_eq!(decode(Surface::MenuBar, &stop).unwrap().body, call);
    assert_eq!(call.namespace(), Namespace::Shell);
    // No other field, and the id is needed.
    let extra =
        body(serde_json::json!({"call":"shell_stop_reading","args":{"app_id":"a","all":true}}));
    assert!(decode(Surface::MenuBar, &extra).is_err());
    let none = body(serde_json::json!({"call":"shell_stop_reading"}));
    assert!(decode(Surface::MenuBar, &none).is_err());
    // The event it follows: the apps read, each by id and plain name.
    assert_eq!(
        serde_json::to_value(Event::PapReading {
            apps: vec![PapReadingView {
                app_id: "org.example.Mail".into(),
                name: "Mail".into(),
                site: None,
            }],
            more: None,
            job: None,
        })
        .unwrap(),
        serde_json::json!({"event":"pap_reading","data":{"apps":[{"app_id":"org.example.Mail","name":"Mail"}]}})
    );
    // More apps read than named, during a job.
    assert_eq!(
        serde_json::to_value(Event::PapReading {
            apps: vec![],
            more: Some(true),
            job: Some(true),
        })
        .unwrap(),
        serde_json::json!({"event":"pap_reading","data":{"apps":[],"more":true,"job":true}})
    );
    // A browser's entry names the page's site (Task 44a).
    assert_eq!(
        serde_json::to_value(Event::PapReading {
            apps: vec![PapReadingView {
                app_id: "firefox".into(),
                name: "Firefox".into(),
                site: Some("mail.example.com".into()),
            }],
            more: None,
            job: None,
        })
        .unwrap(),
        serde_json::json!({"event":"pap_reading","data":{"apps":[{"app_id":"firefox","name":"Firefox","site":"mail.example.com"}]}})
    );
}

/// The menu bar opens shell things and asks to log out; it never reaches
/// the assistant. The dock may open things but has no power over the session.
#[test]
fn menubar_may_open_and_log_out() {
    let open = body(serde_json::json!({"call":"shell_open","args":{"target":"ask_bar"}}));
    let log_out = body(serde_json::json!({"call":"power_request","args":{"action":"log_out"}}));
    assert_eq!(
        decode(Surface::MenuBar, &open).unwrap().body,
        Call::ShellOpen {
            target: ShellTarget::AskBar
        }
    );
    assert_eq!(
        decode(Surface::MenuBar, &log_out).unwrap().body,
        Call::PowerRequest {
            action: PowerAction::LogOut
        }
    );
    assert!(decode(Surface::Dock, &open).is_ok());
    assert_eq!(
        decode(Surface::Dock, &log_out),
        Err(BridgeError::NotAllowed(Namespace::Power))
    );
    assert_eq!(
        decode(Surface::Banners, &open),
        Err(BridgeError::NotAllowed(Namespace::Shell))
    );
    // Only the named targets and actions; nothing free-form.
    for bad in [
        serde_json::json!({"call":"shell_open","args":{"target":"terminal"}}),
        serde_json::json!({"call":"shell_open","args":{"target":"AskBar"}}),
        serde_json::json!({"call":"shell_open","args":{"target":"ask_bar","app":"Firefox"}}),
        serde_json::json!({"call":"shell_open","args":{}}),
        serde_json::json!({"call":"power_request","args":{"action":"reboot_now"}}),
        serde_json::json!({"call":"power_request","args":{"action":"log_out","force":true}}),
    ] {
        assert_eq!(
            decode(Surface::MenuBar, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

/// The dock opens apps by the desktop ids the host listed and acts on the
/// windows the host reported, by their u32 ids; nothing else may.
#[test]
fn dock_opens_apps_and_acts_on_windows() {
    let launch = body(
        serde_json::json!({"call":"apps_launch","args":{"desktop_id":"org.gnome.Nautilus.desktop"}}),
    );
    let act = body(serde_json::json!({"call":"windows_act","args":{"id":7,"action":"activate"}}));
    let list = body(serde_json::json!({"call":"apps_list"}));
    assert_eq!(
        decode(Surface::Dock, &launch).unwrap().body,
        Call::AppsLaunch {
            desktop_id: "org.gnome.Nautilus.desktop".into()
        }
    );
    assert_eq!(
        decode(Surface::Dock, &act).unwrap().body,
        Call::WindowsAct {
            id: 7,
            action: WindowAction::Activate
        }
    );
    assert_eq!(decode(Surface::Dock, &list).unwrap().body, Call::AppsList);
    assert_eq!(
        decode(Surface::MenuBar, &launch),
        Err(BridgeError::NotAllowed(Namespace::Apps))
    );
    assert_eq!(
        decode(Surface::MenuBar, &act),
        Err(BridgeError::NotAllowed(Namespace::Windows))
    );
    for bad in [
        serde_json::json!({"call":"apps_launch","args":{"desktop_id":"x.desktop","exec":"sh"}}),
        serde_json::json!({"call":"apps_launch","args":{}}),
        serde_json::json!({"call":"apps_launch","args":{"desktop_id":7}}),
        serde_json::json!({"call":"windows_act","args":{"id":7,"action":"kill"}}),
        serde_json::json!({"call":"windows_act","args":{"id":-1,"action":"close"}}),
        serde_json::json!({"call":"windows_act","args":{"id":4294967296u64,"action":"close"}}),
        serde_json::json!({"call":"windows_act","args":{"id":1.5,"action":"close"}}),
        serde_json::json!({"call":"windows_act","args":{"id":"7","action":"close"}}),
    ] {
        assert_eq!(
            decode(Surface::Dock, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        wire(WindowAction::inline(&Config::new())),
        [
            "activate",
            "centre",
            "close",
            "maximise",
            "minimise",
            "next_screen",
            "snap_left_half",
            "snap_right_half",
            "third_left",
            "third_middle",
            "third_right"
        ]
    );
}

/// The dock's apps and the ask bar's focus. App names, window details and
/// the placeholder are outside text, made plain by the host.
#[test]
fn dock_events_have_the_documented_shape() {
    let firefox = DockApp {
        desktop_id: Some("firefox.desktop".into()),
        name: "Firefox".into(),
        detail: Some("firefox · Plutos OS".into()),
        windows: vec![3, 9],
        active_window: Some(9),
        never_show: None,
    };
    let stray = DockApp {
        desktop_id: None,
        name: "TestApp".into(),
        detail: Some("org.example.TestApp".into()),
        windows: vec![4],
        active_window: None,
        never_show: None,
    };
    let files = DockApp {
        desktop_id: Some("org.gnome.Nautilus.desktop".into()),
        name: "Files".into(),
        detail: None,
        windows: vec![],
        active_window: None,
        never_show: None,
    };
    let ev = Event::Dock {
        pinned: vec![firefox, files],
        running: vec![stray],
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event":"dock","data":{
            "pinned":[
                {"desktop_id":"firefox.desktop","name":"Firefox","detail":"firefox · Plutos OS",
                 "windows":[3,9],"active_window":9},
                {"desktop_id":"org.gnome.Nautilus.desktop","name":"Files","detail":null,
                 "windows":[],"active_window":null}],
            "running":[
                {"desktop_id":null,"name":"TestApp","detail":"org.example.TestApp",
                 "windows":[4],"active_window":null}]}})
    );
    // agentd's own cards (pushed approvals, safe mode) go in the dock's
    // queue, apart from the answers to the user's asks.
    assert_eq!(
        serde_json::to_value(Event::AgentCardPushed(AgentCard::AssistantTooOld)).unwrap(),
        serde_json::json!({"event":"agent_card_pushed","data":{"kind":"assistant_too_old"}})
    );
    // The host took back the keyboard it gave (Esc, a second Super tap).
    assert_eq!(
        serde_json::to_value(Event::KeyboardReleased).unwrap(),
        serde_json::json!({"event":"keyboard_released"})
    );
    // The dock hides itself, or doesn't (Settings).
    assert_eq!(
        serde_json::to_value(Event::DockAutohide { on: true }).unwrap(),
        serde_json::json!({"event":"dock_autohide","data":{"on":true}})
    );
    // Whether there is a dock to pin apps to (the command bar's Pin to dock
    // and the apps grid's switch show only then): none beside the home.
    assert_eq!(
        serde_json::to_value(Event::DockShown { on: false }).unwrap(),
        serde_json::json!({"event":"dock_shown","data":{"on":false}})
    );
    // Super+M (menu bar) and Super+D (dock): the host gave the surface the
    // keyboard, and the page puts it on its first control.
    assert_eq!(
        serde_json::to_value(Event::KeyboardFocus).unwrap(),
        serde_json::json!({"event":"keyboard_focus"})
    );
    // Ctrl+Alt+Esc: the menu bar opens its Force quit dialog.
    assert_eq!(
        serde_json::to_value(Event::ForceQuitOpen { id: None }).unwrap(),
        serde_json::json!({"event":"force_quit_open","data":{"id":null}})
    );
    // The privacy dots: app names only, both lists empty for no dot.
    assert_eq!(
        serde_json::to_value(Event::Privacy {
            camera: vec!["Camera".into()],
            microphone: vec![],
            never_show: None,
        })
        .unwrap(),
        serde_json::json!({"event":"privacy","data":{"camera":["Camera"],"microphone":[]}})
    );
    // A never-show app among them is named (for the dot), and marked.
    assert_eq!(
        serde_json::to_value(Event::Privacy {
            camera: vec![],
            microphone: vec!["Notes".into(), "KeePassXC".into()],
            never_show: Some(vec!["KeePassXC".into()]),
        })
        .unwrap(),
        serde_json::json!({"event":"privacy","data":{"camera":[],
            "microphone":["Notes","KeePassXC"],"never_show":["KeePassXC"]}})
    );
    // The phone dot: the names of the phones connected now, none for no dot.
    assert_eq!(
        serde_json::to_value(Event::Phone {
            names: vec!["Pixel 8".into()]
        })
        .unwrap(),
        serde_json::json!({"event":"phone","data":{"names":["Pixel 8"]}})
    );
    assert_eq!(
        serde_json::to_value(Event::AskBarFocus {
            placeholder: "Ask to change Firefox".into()
        })
        .unwrap(),
        serde_json::json!({"event":"ask_bar_focus","data":{"placeholder":"Ask to change Firefox"}})
    );
    // Settings' canned ask, relayed by the shell to the dock only.
    assert_eq!(
        serde_json::to_value(Event::DockCannedAsk {
            kind: pikko_syscore::canned::CannedAsk::FreeUpSpace
        })
        .unwrap(),
        serde_json::json!({"event":"dock_canned_ask","data":{"kind":"free-up-space"}})
    );
    // An unknown kind never decodes into an event.
    assert!(
        serde_json::from_value::<Event>(
            serde_json::json!({"event":"dock_canned_ask","data":{"kind":"rm -rf /"}})
        )
        .is_err()
    );
}

/// Wi-Fi is the control centre's: it lists networks, turns Wi-Fi on and
/// off, and joins a network by the token the host issued for it in its
/// latest list. A call never names a network, nor carries its password
/// (that is typed into the shell's native prompt).
#[test]
fn only_the_control_centre_joins_wifi() {
    let connect = body(serde_json::json!({"call":"net_wifi_connect","args":{"ap_token":"t"}}));
    let list = body(serde_json::json!({"call":"net_wifi_list"}));
    let off = body(serde_json::json!({"call":"net_wifi_set_enabled","args":{"on":false}}));
    for raw in [&connect, &list, &off] {
        assert!(decode(Surface::ControlCentre, raw).is_ok(), "{raw}");
        for s in ALL_SURFACES
            .into_iter()
            .filter(|s| *s != Surface::ControlCentre)
        {
            assert_eq!(
                decode(s, raw),
                Err(BridgeError::NotAllowed(Namespace::Net)),
                "{s:?}: {raw}"
            );
        }
    }
    for bad in [
        serde_json::json!({"call":"net_wifi_connect","args":{"ap_token":"t","psk":"hunter22"}}),
        serde_json::json!({"call":"net_wifi_connect","args":{"ap_token":"t","password":"x"}}),
        serde_json::json!({"call":"net_wifi_connect","args":{"ssid":"Home"}}),
        serde_json::json!({"call":"net_wifi_connect","args":{"ap_token":7}}),
        serde_json::json!({"call":"net_wifi_connect","args":{}}),
        serde_json::json!({"call":"net_wifi_list","args":{}}),
        serde_json::json!({"call":"net_wifi_list","args":{"device":"wlan0"}}),
        serde_json::json!({"call":"net_wifi_set_enabled","args":{"on":1}}),
        serde_json::json!({"call":"net_wifi_set_enabled","args":{}}),
    ] {
        assert_eq!(
            decode(Surface::ControlCentre, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

/// The Wi-Fi list: each network by a host-issued token, its name already
/// made plain and short by the host (outside text, shown as a text node).
#[test]
fn wifi_event_has_the_documented_shape() {
    let ev = Event::Wifi {
        available: true,
        switched_off: false,
        enabled: true,
        networks: vec![
            WifiNet {
                token: "w3-0".into(),
                ssid: "Home-5G".into(),
                strength: 74,
                secure: true,
                active: false,
            },
            WifiNet {
                token: "w3-1".into(),
                ssid: "Library".into(),
                strength: 40,
                secure: false,
                active: true,
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event":"wifi","data":{"enabled":true,"available":true,"switched_off":false,"networks":[
            {"token":"w3-0","ssid":"Home-5G","strength":74,"secure":true,"active":false},
            {"token":"w3-1","ssid":"Library","strength":40,"secure":false,"active":true}]}})
    );
    assert_eq!(
        serde_json::to_value(Event::Wifi {
            enabled: false,
            networks: vec![],
            available: true,
            switched_off: true,
        })
        .unwrap(),
        serde_json::json!({"event":"wifi","data":{"enabled":false,"networks":[],"available":true,"switched_off":true}})
    );
}

/// Bluetooth, sound, brightness, Night light and Focus are the control
/// centre's: the user acting directly on their own computer. Percentages are
/// whole numbers 0 to 255 on the wire (the host clamps to 100); a sound
/// output is named by the id the host listed, never by a name or a path.
#[test]
fn only_the_control_centre_sets_sound_display_bluetooth_and_focus() {
    let cases = [
        (
            serde_json::json!({"call":"bt_set_powered","args":{"on":false}}),
            Call::BtSetPowered { on: false },
            Namespace::Bt,
        ),
        (
            serde_json::json!({"call":"sound_set_volume","args":{"percent":40}}),
            Call::SoundSetVolume { percent: 40 },
            Namespace::Sound,
        ),
        (
            serde_json::json!({"call":"sound_set_output","args":{"node":57}}),
            Call::SoundSetOutput { node: 57 },
            Namespace::Sound,
        ),
        (
            serde_json::json!({"call":"display_set_brightness","args":{"percent":70}}),
            Call::DisplaySetBrightness { percent: 70 },
            Namespace::Display,
        ),
        (
            serde_json::json!({"call":"display_night_light","args":{"on":true}}),
            Call::DisplayNightLight { on: true },
            Namespace::Display,
        ),
        (
            serde_json::json!({"call":"focus_set","args":{"on":true}}),
            Call::FocusSet { on: true },
            Namespace::Focus,
        ),
    ];
    for (b, call, ns) in cases {
        let raw = body(b.clone());
        let env = decode(Surface::ControlCentre, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body, call);
        assert_eq!(env.body.namespace(), ns);
        for s in ALL_SURFACES
            .into_iter()
            .filter(|s| *s != Surface::ControlCentre)
        {
            assert_eq!(
                decode(s, &raw),
                Err(BridgeError::NotAllowed(ns)),
                "{s:?}: {raw}"
            );
        }
    }
    for bad in [
        serde_json::json!({"call":"sound_set_volume","args":{"percent":40.5}}),
        serde_json::json!({"call":"sound_set_volume","args":{"percent":256}}),
        serde_json::json!({"call":"sound_set_volume","args":{"percent":-1}}),
        serde_json::json!({"call":"sound_set_volume","args":{"percent":"40"}}),
        serde_json::json!({"call":"sound_set_volume","args":{"percent":40,"sink":"@DEFAULT_AUDIO_SINK@"}}),
        serde_json::json!({"call":"sound_set_output","args":{"node":-3}}),
        serde_json::json!({"call":"sound_set_output","args":{"node":"57"}}),
        serde_json::json!({"call":"sound_set_output","args":{"name":"alsa_output.pci"}}),
        serde_json::json!({"call":"display_set_brightness","args":{"percent":70,"device":"intel_backlight"}}),
        serde_json::json!({"call":"display_set_brightness","args":{}}),
        serde_json::json!({"call":"display_night_light","args":{"on":true,"temperature":3000}}),
        serde_json::json!({"call":"bt_set_powered","args":{"on":"yes"}}),
        serde_json::json!({"call":"bt_set_powered","args":{"on":true,"adapter":"hci0"}}),
        serde_json::json!({"call":"focus_set"}),
    ] {
        assert_eq!(
            decode(Surface::ControlCentre, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

/// What the control centre shows besides Wi-Fi: `None` where the computer
/// has no such thing (no Bluetooth adapter, no backlight, no sound output
/// known, agentd not running). `opened` is set when the panel was just
/// opened, so the page fetches its pull-only lists again.
#[test]
fn control_event_has_the_documented_shape() {
    let ev = Event::Control {
        opened: true,
        bluetooth: Some(true),
        focus: false,
        night_light: true,
        brightness: Some(70),
        volume: Some(40),
        outputs: vec![
            SoundOutput {
                node: 57,
                name: "Speakers".into(),
                default: true,
            },
            SoundOutput {
                node: 61,
                name: "HDMI".into(),
                default: false,
            },
        ],
        device_only: Some(false),
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event":"control","data":{
            "opened":true,"bluetooth":true,"focus":false,"night_light":true,
            "brightness":70,"volume":40,
            "outputs":[{"node":57,"name":"Speakers","default":true},
                       {"node":61,"name":"HDMI","default":false}],
            "device_only":false}})
    );
    let bare = Event::Control {
        opened: false,
        bluetooth: None,
        focus: true,
        night_light: false,
        brightness: None,
        volume: None,
        outputs: vec![],
        device_only: None,
    };
    assert_eq!(
        serde_json::to_value(&bare).unwrap(),
        serde_json::json!({"event":"control","data":{
            "opened":false,"bluetooth":null,"focus":true,"night_light":false,
            "brightness":null,"volume":null,"outputs":[],"device_only":null}})
    );
}

/// The read-only summary of what the AI does without asking (the reply to
/// `agent_tiers`): three groups as on the Control board, in plain words.
#[test]
fn tier_groups_have_the_documented_shape() {
    let g = TierGroup {
        kind: TierKind::JustDoesIt,
        label: "Just does it".into(),
        actions: vec!["Volume and sound".into()],
    };
    assert_eq!(
        serde_json::to_value(&g).unwrap(),
        serde_json::json!({"kind":"just_does_it","label":"Just does it","actions":["Volume and sound"]})
    );
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        wire(TierKind::inline(&Config::new())),
        ["asks_first", "just_does_it", "only_you"]
    );
}

/// Banners and the history panel act on notifications by the id the host
/// gave them: dismiss one, pick one of its actions (by the action name the
/// host listed for it, `default` for a click on the notification itself;
/// ruling P8 names the field `action`), or clear them all. Nothing else may.
#[test]
fn only_banners_and_history_act_on_notifications() {
    let cases = [
        (
            serde_json::json!({"call":"notify_dismiss","args":{"id":7}}),
            Call::NotifyDismiss { id: 7 },
        ),
        (
            serde_json::json!({"call":"notify_action","args":{"id":7,"action":"archive"}}),
            Call::NotifyAction {
                id: 7,
                action: "archive".into(),
            },
        ),
        (
            serde_json::json!({"call":"notify_clear_all"}),
            Call::NotifyClearAll,
        ),
    ];
    for (b, call) in cases {
        let raw = body(b.clone());
        for s in [Surface::Banners, Surface::NotificationHistory] {
            let env = decode(s, &raw).unwrap_or_else(|e| panic!("{s:?} {raw}: {e:?}"));
            assert_eq!(env.body, call);
            assert_eq!(env.body.namespace(), Namespace::Notify);
        }
        for s in ALL_SURFACES
            .into_iter()
            .filter(|s| !matches!(s, Surface::Banners | Surface::NotificationHistory))
        {
            assert_eq!(
                decode(s, &raw),
                Err(BridgeError::NotAllowed(Namespace::Notify)),
                "{s:?}: {raw}"
            );
        }
    }
    for bad in [
        serde_json::json!({"call":"notify_dismiss","args":{"id":"7"}}),
        serde_json::json!({"call":"notify_dismiss","args":{"id":-1}}),
        serde_json::json!({"call":"notify_dismiss","args":{"id":7.5}}),
        serde_json::json!({"call":"notify_dismiss","args":{"id":7,"reason":2}}),
        serde_json::json!({"call":"notify_action","args":{"id":7,"key":"archive"}}),
        serde_json::json!({"call":"notify_action","args":{"id":7}}),
        serde_json::json!({"call":"notify_action","args":{"id":7,"action":3}}),
        serde_json::json!({"call":"notify_clear_all","args":{"app":"Mail"}}),
    ] {
        assert_eq!(
            decode(Surface::Banners, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

/// Banners and history carry outside text (app names, summaries, bodies,
/// action labels) already made plain and short by the host; the UI shows it
/// as text nodes only. `clickable`: the notification has a `default`
/// action (a click on it). The OSD names what changed and its level.
#[test]
fn notification_and_osd_events_have_the_documented_shape() {
    let n = NotificationView {
        id: 4,
        app: "Mail".into(),
        summary: "New mail".into(),
        body: "<b>x</b>\nline 2".into(),
        actions: vec![NotificationAction {
            action: "archive".into(),
            label: "Archive".into(),
        }],
        clickable: true,
    };
    let wire = serde_json::json!({"id":4,"app":"Mail","summary":"New mail","body":"<b>x</b>\nline 2",
        "actions":[{"action":"archive","label":"Archive"}],"clickable":true});
    assert_eq!(
        serde_json::to_value(Event::Banners(vec![n.clone()])).unwrap(),
        serde_json::json!({"event":"banners","data":[wire.clone()]})
    );
    assert_eq!(
        serde_json::to_value(Event::Banners(vec![])).unwrap(),
        serde_json::json!({"event":"banners","data":[]})
    );
    let h = Event::History(vec![AppGroup {
        app: "Mail".into(),
        notifications: vec![n],
    }]);
    assert_eq!(
        serde_json::to_value(&h).unwrap(),
        serde_json::json!({"event":"history","data":[{"app":"Mail","notifications":[wire]}]})
    );
    let osd = Event::Osd {
        kind: OsdKind::Volume,
        percent: 45,
    };
    assert_eq!(
        serde_json::to_value(&osd).unwrap(),
        serde_json::json!({"event":"osd","data":{"kind":"volume","percent":45}})
    );
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        wire(OsdKind::inline(&Config::new())),
        ["brightness", "muted", "volume"]
    );
}

/// Only the command bar searches. A query names the text and the mode; a
/// result is opened or acted on only by the token the host issued for it
/// in its latest results, and "Open with" names a desktop id from the list
/// the host gave with that result. Nothing names a path or a command.
#[test]
fn only_the_command_bar_searches() {
    let cases = [
        (
            serde_json::json!({"call":"search_query","args":{"text":"Test","mode":"all"}}),
            Call::SearchQuery {
                text: "Test".into(),
                mode: SearchMode::All,
            },
        ),
        (
            serde_json::json!({"call":"search_open","args":{"token":"r1"}}),
            Call::SearchOpen { token: "r1".into() },
        ),
        (
            serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"kind":"open"}}}),
            Call::SearchAction {
                token: "r1".into(),
                action: ResultAction::Open,
            },
        ),
        (
            serde_json::json!({"call":"search_action","args":{"token":"r1",
                "action":{"kind":"open_with","desktop_id":"org.gnome.TextEditor.desktop"}}}),
            Call::SearchAction {
                token: "r1".into(),
                action: ResultAction::OpenWith {
                    desktop_id: "org.gnome.TextEditor.desktop".into(),
                },
            },
        ),
        (
            serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"kind":"copy_path"}}}),
            Call::SearchAction {
                token: "r1".into(),
                action: ResultAction::CopyPath,
            },
        ),
        (
            serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"kind":"pin_to_dock"}}}),
            Call::SearchAction {
                token: "r1".into(),
                action: ResultAction::PinToDock,
            },
        ),
    ];
    for (b, call) in cases {
        let raw = body(b.clone());
        let env = decode(Surface::CommandBar, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body, call);
        assert_eq!(env.body.namespace(), Namespace::Search);
        for s in ALL_SURFACES
            .into_iter()
            .filter(|s| *s != Surface::CommandBar)
        {
            assert_eq!(
                decode(s, &raw),
                Err(BridgeError::NotAllowed(Namespace::Search)),
                "{s:?}: {raw}"
            );
        }
    }
    for bad in [
        serde_json::json!({"call":"search_query","args":{"text":"x"}}),
        serde_json::json!({"call":"search_query","args":{"text":"x","mode":"files"}}),
        serde_json::json!({"call":"search_query","args":{"text":"x","mode":"all","path":"/etc"}}),
        serde_json::json!({"call":"search_query","args":{"text":7,"mode":"all"}}),
        serde_json::json!({"call":"search_open","args":{"token":3}}),
        serde_json::json!({"call":"search_open","args":{"path":"/etc/passwd"}}),
        serde_json::json!({"call":"search_open","args":{"token":"r1","desktop_id":"x.desktop"}}),
        serde_json::json!({"call":"search_action","args":{"token":"r1","action":"open"}}),
        serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"kind":"open_with"}}}),
        serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"kind":"open","desktop_id":"x.desktop"}}}),
        serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"kind":"run","command":"rm"}}}),
        serde_json::json!({"call":"search_action","args":{"token":"r1","action":{"open_with":{"desktop_id":"x.desktop"}}}}),
        serde_json::json!({"call":"search_action","args":{"action":{"kind":"open"}}}),
    ] {
        assert_eq!(
            decode(Surface::CommandBar, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        wire(SearchMode::inline(&Config::new())),
        ["all", "clipboard", "snippets", "windows"]
    );
    assert_eq!(
        wire(ResultKind::inline(&Config::new())),
        ["apps", "calculator", "commands", "files", "settings"]
    );
}

/// The command bar's results: groups of at most eight, each result with
/// the token that opens it (valid for these results only), its words
/// (outside text, made plain by the host), the apps it may be opened with
/// and whether its path may be copied or it may be pinned to the dock.
#[test]
fn results_event_has_the_documented_shape() {
    let ev = Event::Results {
        query_id: 7,
        groups: vec![
            ResultGroup {
                kind: ResultKind::Apps,
                items: vec![ResultItem {
                    token: "t1".into(),
                    title: "TestApp".into(),
                    detail: "Application".into(),
                    open_with: vec![],
                    copyable: false,
                    pinnable: true,
                }],
            },
            ResultGroup {
                kind: ResultKind::Files,
                items: vec![ResultItem {
                    token: "t2".into(),
                    title: "<b>notes</b>.txt".into(),
                    detail: "~/Documents".into(),
                    open_with: vec![OpenWithApp {
                        desktop_id: "org.gnome.TextEditor.desktop".into(),
                        name: "Text Editor".into(),
                    }],
                    copyable: true,
                    pinnable: false,
                }],
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event":"results","data":{"query_id":7,"groups":[
            {"kind":"apps","items":[{"token":"t1","title":"TestApp","detail":"Application",
                "open_with":[],"copyable":false,"pinnable":true}]},
            {"kind":"files","items":[{"token":"t2","title":"<b>notes</b>.txt","detail":"~/Documents",
                "open_with":[{"desktop_id":"org.gnome.TextEditor.desktop","name":"Text Editor"}],
                "copyable":true,"pinnable":false}]}]}})
    );
}

/// The command bar's Clipboard and Snippets modes: only the command bar
/// may list, pin, copy, save or delete, and only by the ids the host gave
/// in its latest list (u32 counters, ruling P19). No call carries the
/// clipboard's contents; a snippet's own text is the user's, typed here.
/// Windows lists (Windows namespace) go to the command bar and the dock.
#[test]
fn clipboard_and_snippets_only_from_the_command_bar() {
    let cases = [
        (
            serde_json::json!({"call":"clip_list"}),
            Call::ClipList,
            Namespace::Clip,
        ),
        (
            serde_json::json!({"call":"clip_pin","args":{"id":3,"on":true}}),
            Call::ClipPin { id: 3, on: true },
            Namespace::Clip,
        ),
        (
            serde_json::json!({"call":"clip_copy","args":{"id":4294967295u32}}),
            Call::ClipCopy { id: u32::MAX },
            Namespace::Clip,
        ),
        (
            serde_json::json!({"call":"snippet_list"}),
            Call::SnippetList,
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_save","args":{"id":null,"short":"addr","text":"12 Main St"}}),
            Call::SnippetSave {
                id: None,
                short: "addr".into(),
                text: "12 Main St".into(),
            },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_save","args":{"short":"addr","text":"12 Main St"}}),
            Call::SnippetSave {
                id: None,
                short: "addr".into(),
                text: "12 Main St".into(),
            },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_save","args":{"id":2,"short":"sig","text":"Thanks,\nAsha"}}),
            Call::SnippetSave {
                id: Some(2),
                short: "sig".into(),
                text: "Thanks,\nAsha".into(),
            },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_delete","args":{"id":2}}),
            Call::SnippetDelete { id: 2 },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_copy","args":{"id":2}}),
            Call::SnippetCopy { id: 2 },
            Namespace::Snippets,
        ),
    ];
    for (b, call, ns) in cases {
        let raw = body(b.clone());
        let env = decode(Surface::CommandBar, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body, call);
        assert_eq!(env.body.namespace(), ns);
        for s in ALL_SURFACES
            .into_iter()
            .filter(|s| *s != Surface::CommandBar)
        {
            assert_eq!(
                decode(s, &raw),
                Err(BridgeError::NotAllowed(ns)),
                "{s:?}: {raw}"
            );
        }
    }
    let list = body(serde_json::json!({"call":"windows_list"}));
    for s in [Surface::CommandBar, Surface::Dock] {
        let env = decode(s, &list).unwrap();
        assert_eq!(env.body, Call::WindowsList);
        assert_eq!(env.body.namespace(), Namespace::Windows);
    }
    assert_eq!(
        decode(Surface::MenuBar, &list),
        Err(BridgeError::NotAllowed(Namespace::Windows))
    );
    for bad in [
        serde_json::json!({"call":"clip_list","args":{"text":"x"}}),
        serde_json::json!({"call":"clip_pin","args":{"id":3}}),
        serde_json::json!({"call":"clip_pin","args":{"id":"3","on":true}}),
        serde_json::json!({"call":"clip_pin","args":{"id":-1,"on":true}}),
        serde_json::json!({"call":"clip_pin","args":{"id":4294967296u64,"on":true}}),
        serde_json::json!({"call":"clip_pin","args":{"id":1.5,"on":true}}),
        serde_json::json!({"call":"clip_copy","args":{"id":3,"mime":"text/plain"}}),
        serde_json::json!({"call":"clip_copy","args":{"id":3,"text":"hello"}}),
        serde_json::json!({"call":"clip_copy","args":{}}),
        serde_json::json!({"call":"snippet_save","args":{"text":"x"}}),
        serde_json::json!({"call":"snippet_save","args":{"short":"x"}}),
        serde_json::json!({"call":"snippet_save","args":{"id":"2","short":"x","text":"y"}}),
        serde_json::json!({"call":"snippet_save","args":{"short":"x","text":"y","path":"/etc/passwd"}}),
        serde_json::json!({"call":"snippet_delete","args":{}}),
        serde_json::json!({"call":"snippet_copy","args":{"id":2,"into":"firefox"}}),
        serde_json::json!({"call":"windows_list","args":{"all":true}}),
    ] {
        assert_eq!(
            decode(Surface::CommandBar, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(wire(ClipKind::inline(&Config::new())), ["image", "text"]);
}

/// What Clipboard, Snippets and Windows modes show. Clipboard text,
/// snippets, window titles and app names are shown as text nodes only;
/// the host made them plain. An image is described in words (its size),
/// never sent as a file or a link to one.
#[test]
fn clip_snippet_and_windows_events_have_the_documented_shape() {
    let clip = Event::Clip {
        items: vec![
            ClipView {
                id: 2,
                kind: ClipKind::Text,
                title: "hello <b>world</b>".into(),
                body: "hello <b>world</b>\nsecond line".into(),
                detail: "2 lines".into(),
                pinned: true,
            },
            ClipView {
                id: 1,
                kind: ClipKind::Image,
                title: "Image".into(),
                body: String::new(),
                detail: "640 × 480".into(),
                pinned: false,
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(&clip).unwrap(),
        serde_json::json!({"event":"clip","data":{"items":[
            {"id":2,"kind":"text","title":"hello <b>world</b>","body":"hello <b>world</b>\nsecond line",
                "detail":"2 lines","pinned":true},
            {"id":1,"kind":"image","title":"Image","body":"","detail":"640 × 480","pinned":false}]}})
    );
    let snippets = Event::Snippets {
        items: vec![SnippetView {
            id: 1,
            short: "addr".into(),
            text: "12 Main St".into(),
        }],
    };
    assert_eq!(
        serde_json::to_value(&snippets).unwrap(),
        serde_json::json!({"event":"snippets","data":{"items":[
            {"id":1,"short":"addr","text":"12 Main St"}]}})
    );
    let windows = Event::Windows {
        windows: vec![WindowView {
            id: 7,
            title: "notes.txt — Text Editor".into(),
            app: "Text Editor".into(),
            active: true,
            minimised: false,
            maximised: true,
        }],
        place: true,
    };
    assert_eq!(
        serde_json::to_value(&windows).unwrap(),
        serde_json::json!({"event":"windows","data":{"windows":[
            {"id":7,"title":"notes.txt — Text Editor","app":"Text Editor","active":true,
                "minimised":false,"maximised":true}],"place":true}})
    );
}

/// A page says when it has a menu open (the command bar's Actions menu):
/// the host then lets Esc reach the page to close the menu, and closes the
/// surface itself if the page doesn't answer. The message decodes from
/// every surface; the host follows only the command bar's (others get an
/// error reply, checked in the rig's t_cmdbar).
#[test]
fn any_surface_may_say_its_menu_is_open() {
    for open in [true, false] {
        let raw = body(serde_json::json!({"call":"surface_menu","args":{"open":open}}));
        for s in ALL_SURFACES {
            let env = decode(s, &raw).unwrap_or_else(|e| panic!("{s:?} {raw}: {e:?}"));
            assert_eq!(env.body, Call::SurfaceMenu { open });
        }
    }
    for bad in [
        serde_json::json!({"call":"surface_menu"}),
        serde_json::json!({"call":"surface_menu","args":{}}),
        serde_json::json!({"call":"surface_menu","args":{"open":1}}),
        serde_json::json!({"call":"surface_menu","args":{"open":true,"label":"Actions"}}),
    ] {
        assert_eq!(
            decode(Surface::CommandBar, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

#[test]
fn shell_targets_and_power_actions_are_closed_sets() {
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        wire(ShellTarget::inline(&Config::new())),
        [
            "about",
            "app_store",
            "apps_grid",
            "apps_side",
            "ask_bar",
            "bin_window",
            "command_bar",
            "control_centre",
            "notifications",
            "overview",
            "question",
            "settings",
            "wallpaper_picker"
        ]
    );
    assert_eq!(
        wire(NetworkKind::inline(&Config::new())),
        [
            "cable",
            "connecting",
            "limited",
            "offline",
            "other",
            "portal",
            "wifi"
        ]
    );
    assert_eq!(
        wire(PowerAction::inline(&Config::new())),
        [
            "lock",
            "log_out",
            "restart",
            "shut_down",
            "sleep",
            "switch_user"
        ]
    );
    // The restart toast: Now or Remind me. "Tonight" waits for scheduling
    // (sub-project 6).
    assert_eq!(
        wire(ToastChoice::inline(&Config::new())),
        ["now", "remind_me"]
    );
}

/// The shut-down dialog's answers (Shut down anyway, Cancel, Update and
/// shut down) and the restart toast's: the Power namespace, which the menu
/// bar, the command bar and the dialog surface have. The host takes each
/// only from the window it belongs to (the dialog or the toast it opened).
#[test]
fn power_answers_are_power_calls_with_nothing_else_in_them() {
    let cases = [
        (
            serde_json::json!({"call": "power_confirm"}),
            Call::PowerConfirm,
        ),
        (
            serde_json::json!({"call": "power_cancel"}),
            Call::PowerCancel,
        ),
        (
            serde_json::json!({"call": "power_update_and", "args": {"action": "restart"}}),
            Call::PowerUpdateAnd {
                action: PowerAction::Restart,
            },
        ),
        (
            serde_json::json!({"call": "power_restart_toast", "args": {"choice": "remind_me"}}),
            Call::PowerRestartToast {
                choice: ToastChoice::RemindMe,
            },
        ),
    ];
    for (b, call) in cases {
        let raw = serde_json::json!({"id": 1, "body": b}).to_string();
        for s in ALL_SURFACES {
            let got = decode(s, &raw).map(|e| e.body);
            if matches!(s, Surface::MenuBar | Surface::CommandBar | Surface::Dialog) {
                assert_eq!(got, Ok(call.clone()), "{s:?} {raw}");
            } else {
                assert_eq!(got, Err(BridgeError::NotAllowed(Namespace::Power)), "{s:?}");
            }
        }
    }
    for bad in [
        serde_json::json!({"call": "power_confirm", "args": {"force": true}}),
        serde_json::json!({"call": "power_cancel", "args": {"id": 1}}),
        serde_json::json!({"call": "power_update_and"}),
        serde_json::json!({"call": "power_update_and", "args": {"action": "power-off"}}),
        serde_json::json!({"call": "power_update_and", "args": {"action": "restart", "when": 1}}),
        serde_json::json!({"call": "power_restart_toast", "args": {"choice": "tonight"}}),
        serde_json::json!({"call": "power_restart_toast", "args": {}}),
        serde_json::json!({"call": "power_off", "args": {"interactive": true}}),
    ] {
        let raw = serde_json::json!({"id": 1, "body": bad}).to_string();
        assert_eq!(
            decode(Surface::Dialog, &raw),
            Err(BridgeError::Malformed),
            "{raw}"
        );
    }
}

/// What the shut-down dialog shows: the action, the apps still open and
/// what is busy (outside text, made plain by the host), and whether an
/// update is ready to install first.
#[test]
fn power_event_has_the_documented_shape() {
    let ev = Event::Power(PowerView {
        action: PowerAction::ShutDown,
        ask: false,
        apps: vec!["TestApp".into()],
        more: 2,
        busy: vec!["Firefox is downloading".into()],
        update: false,
    });
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event": "power", "data": {"action": "shut_down", "ask": false,
            "apps": ["TestApp"], "more": 2, "busy": ["Firefox is downloading"], "update": false}})
    );
    // The question first ("Shut down now?"): nothing listed yet.
    let ask = Event::Power(PowerView {
        action: PowerAction::Restart,
        ask: true,
        apps: vec![],
        more: 0,
        busy: vec![],
        update: false,
    });
    assert_eq!(
        serde_json::to_value(&ask).unwrap()["data"]["ask"],
        serde_json::json!(true)
    );
}

/// The first-plug card (a dialog) arranges the screens; nothing else may.
/// A head is named by its connector, which the host checks against the
/// screens plugged in now.
#[test]
fn only_the_dialog_arranges_displays() {
    let choose = serde_json::json!({"id": 1, "body": {"call": "displays_choose",
        "args": {"head": "HEADLESS-2", "choice": "extend"}}})
    .to_string();
    for s in ALL_SURFACES {
        let got = decode(s, &choose);
        if s == Surface::Dialog {
            assert_eq!(
                got.map(|e| e.body),
                Ok(Call::DisplaysChoose {
                    head: "HEADLESS-2".into(),
                    choice: PlugChoice::Extend,
                })
            );
        } else {
            assert_eq!(
                got,
                Err(BridgeError::NotAllowed(Namespace::Displays)),
                "{s:?}"
            );
        }
    }
    let wire = |ts: String| {
        let mut v: Vec<String> = ts
            .split(" | ")
            .map(|s| s.trim_matches('"').to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        wire(PlugChoice::inline(&Config::new())),
        ["extend", "mirror", "only_monitor"]
    );
    assert_eq!(wire(Side::inline(&Config::new())), ["left", "right"]);
    for bad in [
        serde_json::json!({"call": "displays_choose", "args": {"head": "DP-1", "choice": "clone"}}),
        serde_json::json!({"call": "displays_side", "args": {"head": "DP-1", "side": "up"}}),
        serde_json::json!({"call": "displays_side", "args": {"head": "DP-1"}}),
        serde_json::json!({"call": "displays_make_main", "args": {"head": "DP-1", "x": 0}}),
        serde_json::json!({"call": "displays_make_main", "args": {"head": 2}}),
    ] {
        let raw = serde_json::json!({"id": 1, "body": bad}).to_string();
        assert_eq!(
            decode(Surface::Dialog, &raw),
            Err(BridgeError::Malformed),
            "{raw}"
        );
    }
}

/// The first-plug card's monitor: its connector (what the calls name), a
/// label (the model: outside text, made plain and short by the host), which
/// side of the main display it is on and whether it is main.
#[test]
fn first_plug_event_has_the_documented_shape() {
    let ev = Event::FirstPlug(FirstPlugView {
        head: "DP-1".into(),
        label: "DELL U2720Q".into(),
        side: Side::Right,
        main: false,
    });
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event": "first_plug", "data": {
            "head": "DP-1", "label": "DELL U2720Q", "side": "right", "main": false}})
    );
}

/// Presenting (Task 26) is the menu bar's item: on and off, nothing else.
/// The command bar's "Present on {monitor}" goes through its own result
/// tokens, and only the first-plug card arranges the screens.
#[test]
fn only_the_menu_bar_turns_presenting_on_and_off() {
    let on = serde_json::json!({"id": 1, "body": {"call": "present_set", "args": {"on": true}}})
        .to_string();
    for s in ALL_SURFACES {
        let got = decode(s, &on);
        if s == Surface::MenuBar {
            assert_eq!(got.map(|e| e.body), Ok(Call::PresentSet { on: true }));
        } else {
            assert_eq!(
                got,
                Err(BridgeError::NotAllowed(Namespace::Present)),
                "{s:?}"
            );
        }
    }
    let choose = serde_json::json!({"id": 1, "body": {"call": "displays_choose",
        "args": {"head": "HEADLESS-2", "choice": "extend"}}})
    .to_string();
    assert_eq!(
        decode(Surface::MenuBar, &choose),
        Err(BridgeError::NotAllowed(Namespace::Displays))
    );
    for bad in [
        serde_json::json!({"call": "present_set"}),
        serde_json::json!({"call": "present_set", "args": {}}),
        serde_json::json!({"call": "present_set", "args": {"on": 1}}),
        serde_json::json!({"call": "present_set", "args": {"on": true, "head": "DP-1"}}),
    ] {
        let raw = serde_json::json!({"id": 1, "body": bad}).to_string();
        assert_eq!(
            decode(Surface::MenuBar, &raw),
            Err(BridgeError::Malformed),
            "{raw}"
        );
    }
}

/// The menu bar's Present item: shown while two screens extend the
/// desktop (`available`), saying whether presenting is on; and the unplug
/// toast's words, which the host makes (outside text made plain).
#[test]
fn present_and_toast_events_have_the_documented_shape() {
    assert_eq!(
        serde_json::to_value(Event::Present {
            available: true,
            on: false
        })
        .unwrap(),
        serde_json::json!({"event": "present", "data": {"available": true, "on": false}})
    );
    assert_eq!(
        serde_json::to_value(Event::Toast {
            text: "2 windows moved to the laptop screen".into()
        })
        .unwrap(),
        serde_json::json!({"event": "toast", "data": {"text": "2 windows moved to the laptop screen"}})
    );
}

/// The wallpaper picker (Task 27) is the only surface that sets the
/// wallpaper: a bundled name, for one screen (its connector) or, with no
/// screen named, the default for every screen. The host checks the name
/// against the four bundled wallpapers and the screen against those
/// plugged in now.
#[test]
fn only_the_wallpaper_picker_sets_the_wallpaper() {
    let set = serde_json::json!({"id": 1, "body": {"call": "wallpaper_set",
        "args": {"name": "night", "output": "HEADLESS-2"}}})
    .to_string();
    for s in ALL_SURFACES {
        let got = decode(s, &set);
        if s == Surface::WallpaperPicker {
            assert_eq!(
                got.map(|e| e.body),
                Ok(Call::WallpaperSet {
                    name: "night".into(),
                    output: Some("HEADLESS-2".into()),
                })
            );
        } else {
            assert_eq!(
                got,
                Err(BridgeError::NotAllowed(Namespace::Wallpaper)),
                "{s:?}"
            );
        }
    }
    // `output` may be left out (every screen).
    let all = serde_json::json!({"id": 2, "body": {"call": "wallpaper_set",
        "args": {"name": "dawn"}}})
    .to_string();
    assert_eq!(
        decode(Surface::WallpaperPicker, &all).map(|e| e.body),
        Ok(Call::WallpaperSet {
            name: "dawn".into(),
            output: None,
        })
    );
    for bad in [
        serde_json::json!({"call": "wallpaper_set"}),
        serde_json::json!({"call": "wallpaper_set", "args": {}}),
        serde_json::json!({"call": "wallpaper_set", "args": {"name": 2}}),
        serde_json::json!({"call": "wallpaper_set", "args": {"name": "night", "output": 1}}),
        serde_json::json!({"call": "wallpaper_set", "args": {"name": "night", "file": "/tmp/x.png"}}),
    ] {
        let raw = serde_json::json!({"id": 1, "body": bad}).to_string();
        assert_eq!(
            decode(Surface::WallpaperPicker, &raw),
            Err(BridgeError::Malformed),
            "{raw}"
        );
    }
    // The picker may close itself, and nothing else.
    let open = serde_json::json!({"id": 3, "body": {"call": "shell_open",
        "args": {"target": "control_centre"}}})
    .to_string();
    assert_eq!(
        decode(Surface::WallpaperPicker, &open),
        Err(BridgeError::NotAllowed(Namespace::Shell))
    );
}

/// What the picker shows: the bundled wallpapers by name, and each screen
/// plugged in now (its connector, a label that is outside text made plain
/// by the host, and the wallpaper it shows).
#[test]
fn wallpaper_event_has_the_documented_shape() {
    let ev = Event::Wallpaper {
        opened: true,
        choices: vec![
            "sunrise".into(),
            "dawn".into(),
            "night".into(),
            "monsoon".into(),
        ],
        screens: vec![WallpaperScreen {
            output: "HDMI-A-1".into(),
            label: "DELL U2720Q".into(),
            current: "night".into(),
        }],
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event": "wallpaper", "data": {
            "opened": true,
            "choices": ["sunrise", "dawn", "night", "monsoon"],
            "screens": [{"output": "HDMI-A-1", "label": "DELL U2720Q", "current": "night"}]}})
    );
}

#[test]
fn banners_cannot_touch_net() {
    assert!(!allowed(Surface::Banners, Namespace::Net));
    assert!(!allowed(Surface::NotificationHistory, Namespace::Net));
    assert!(!allowed(Surface::Banners, Namespace::Agent));
    assert_eq!(
        decode(Surface::Banners, &ask("what does this say?")),
        Err(BridgeError::NotAllowed(Namespace::Agent))
    );
    assert!(allowed(Surface::ControlCentre, Namespace::Net));
}

#[test]
fn permission_table_matches_spec_7_4() {
    use Namespace as N;
    let table: [(Surface, &[Namespace]); 17] = [
        (
            Surface::MenuBar,
            &[
                N::Surface,
                N::Shell,
                N::Power,
                N::Present,
                N::Background,
                N::Pap,
            ],
        ),
        (
            Surface::Dock,
            &[
                N::Surface,
                N::Shell,
                N::Agent,
                N::Apps,
                N::Windows,
                N::FirstRun,
                N::Pap,
            ],
        ),
        (
            Surface::ControlCentre,
            &[
                N::Surface,
                N::Shell,
                N::Agent,
                N::Net,
                N::Bt,
                N::Sound,
                N::Display,
                N::Focus,
            ],
        ),
        (Surface::NotificationHistory, &[N::Surface, N::Notify]),
        (Surface::Banners, &[N::Surface, N::Notify]),
        (Surface::Osd, &[N::Surface]),
        (
            Surface::CommandBar,
            &[
                N::Surface,
                N::Shell,
                N::Agent,
                N::Apps,
                N::Windows,
                N::Search,
                N::Clip,
                N::Snippets,
                N::Power,
            ],
        ),
        (Surface::Dialog, &[N::Surface, N::Power, N::Displays]),
        (Surface::WallpaperPicker, &[N::Surface, N::Wallpaper]),
        (Surface::ComputerControlBar, &[N::Surface, N::Cc]),
        (Surface::Ringing, &[N::Surface, N::Ringer]),
        (Surface::Lock, &[N::Surface, N::Lock, N::Ringer]),
        (Surface::Greeter, &[N::Surface, N::Greeter]),
        (Surface::FirstRun, &[N::Surface, N::FirstRun]),
        (
            Surface::Home,
            &[
                N::Surface,
                N::Shell,
                N::Agent,
                N::Apps,
                N::Windows,
                N::Home,
                N::Pap,
            ],
        ),
        (Surface::Teach, &[N::Surface]),
        (Surface::TestPage, &[N::Surface]),
    ];
    for (s, list) in table {
        for ns in ALL_NAMESPACES {
            assert_eq!(allowed(s, ns), list.contains(&ns), "{s:?} / {ns:?}");
        }
    }
}

#[test]
fn every_call_decodes_and_names_its_namespace() {
    let id = Uuid::nil();
    let cases: Vec<(serde_json::Value, Call, Namespace)> = vec![
        (
            serde_json::json!({"call":"surface_ready"}),
            Call::SurfaceReady,
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"surface_set_input_rects","args":{"rects":[{"x":-4,"y":0,"width":40,"height":32}]}}),
            Call::SurfaceSetInputRects {
                rects: vec![Rect {
                    x: -4,
                    y: 0,
                    width: 40,
                    height: 32,
                }],
            },
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"surface_set_protected_rects","args":{"rects":[{"x":-4,"y":0,"width":40,"height":32}]}}),
            Call::SurfaceSetProtectedRects {
                rects: vec![Rect {
                    x: -4,
                    y: 0,
                    width: 40,
                    height: 32,
                }],
            },
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"surface_request_height","args":{"px":120}}),
            Call::SurfaceRequestHeight { px: 120 },
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"surface_close"}),
            Call::SurfaceClose,
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"surface_release_keyboard"}),
            Call::SurfaceReleaseKeyboard,
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"surface_set_native_slot","args":{"slot":"password","rect":{"x":10,"y":20,"width":300,"height":40}}}),
            Call::SurfaceSetNativeSlot {
                slot: NativeSlot::Password,
                rect: Rect {
                    x: 10,
                    y: 20,
                    width: 300,
                    height: 40,
                },
            },
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"lock_focus_password"}),
            Call::LockFocusPassword,
            Namespace::Lock,
        ),
        (
            serde_json::json!({"call":"greeter_select","args":{"uid":1001}}),
            Call::GreeterSelect { uid: 1001 },
            Namespace::Greeter,
        ),
        (
            serde_json::json!({"call":"greeter_back"}),
            Call::GreeterBack,
            Namespace::Greeter,
        ),
        (
            serde_json::json!({"call":"greeter_power","args":{"action":"shut_down"}}),
            Call::GreeterPower {
                action: GreeterPowerAction::ShutDown,
            },
            Namespace::Greeter,
        ),
        (
            serde_json::json!({"call":"greeter_access","args":{"setting":"screen_reader","on":true}}),
            Call::GreeterAccess {
                setting: AccessSetting::ScreenReader,
                on: true,
            },
            Namespace::Greeter,
        ),
        (
            serde_json::json!({"call":"greeter_forgot","args":{"open":true}}),
            Call::GreeterForgot { open: true },
            Namespace::Greeter,
        ),
        (
            serde_json::json!({"call":"greeter_focus_password"}),
            Call::GreeterFocusPassword,
            Namespace::Greeter,
        ),
        (
            serde_json::json!({"call":"surface_menu","args":{"open":true}}),
            Call::SurfaceMenu { open: true },
            Namespace::Surface,
        ),
        (
            serde_json::json!({"call":"agent_ask","args":{"text":"hi"}}),
            Call::AgentAsk { text: "hi".into() },
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_approve","args":{"id":id}}),
            Call::AgentApprove { id },
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_approve_always","args":{"id":id}}),
            Call::AgentApproveAlways { id },
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_decline","args":{"id":id}}),
            Call::AgentDecline { id },
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_undo","args":{"change_id":id}}),
            Call::AgentUndo { change_id: id },
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_start_assistant"}),
            Call::AgentStartAssistant,
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_set_device_only","args":{"on":true}}),
            Call::AgentSetDeviceOnly { on: true },
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_tiers"}),
            Call::AgentTiers,
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"agent_history"}),
            Call::AgentHistory,
            Namespace::Agent,
        ),
        (
            serde_json::json!({"call":"shell_open","args":{"target":"ask_bar"}}),
            Call::ShellOpen {
                target: ShellTarget::AskBar,
            },
            Namespace::Shell,
        ),
        (
            serde_json::json!({"call":"power_request","args":{"action":"log_out"}}),
            Call::PowerRequest {
                action: PowerAction::LogOut,
            },
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"shell_open","args":{"target":"settings"}}),
            Call::ShellOpen {
                target: ShellTarget::Settings,
            },
            Namespace::Shell,
        ),
        (
            serde_json::json!({"call":"shell_open","args":{"target":"apps_side"}}),
            Call::ShellOpen {
                target: ShellTarget::AppsSide,
            },
            Namespace::Shell,
        ),
        (
            serde_json::json!({"call":"shell_open","args":{"target":"app_store"}}),
            Call::ShellOpen {
                target: ShellTarget::AppStore,
            },
            Namespace::Shell,
        ),
        (
            serde_json::json!({"call":"power_user_name"}),
            Call::PowerUserName,
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"power_force_quit_list"}),
            Call::PowerForceQuitList,
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"power_force_quit","args":{"id":"org.pikkoos.Notes.desktop"}}),
            Call::PowerForceQuit {
                id: "org.pikkoos.Notes.desktop".into(),
            },
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"apps_list"}),
            Call::AppsList,
            Namespace::Apps,
        ),
        (
            serde_json::json!({"call":"apps_launch","args":{"desktop_id":"firefox.desktop"}}),
            Call::AppsLaunch {
                desktop_id: "firefox.desktop".into(),
            },
            Namespace::Apps,
        ),
        (
            serde_json::json!({"call":"windows_act","args":{"id":4,"action":"minimise"}}),
            Call::WindowsAct {
                id: 4,
                action: WindowAction::Minimise,
            },
            Namespace::Windows,
        ),
        (
            serde_json::json!({"call":"net_wifi_list"}),
            Call::NetWifiList,
            Namespace::Net,
        ),
        (
            serde_json::json!({"call":"net_wifi_set_enabled","args":{"on":false}}),
            Call::NetWifiSetEnabled { on: false },
            Namespace::Net,
        ),
        (
            serde_json::json!({"call":"net_wifi_connect","args":{"ap_token":"w1-0"}}),
            Call::NetWifiConnect {
                ap_token: "w1-0".into(),
            },
            Namespace::Net,
        ),
        (
            serde_json::json!({"call":"bt_set_powered","args":{"on":true}}),
            Call::BtSetPowered { on: true },
            Namespace::Bt,
        ),
        (
            serde_json::json!({"call":"sound_set_volume","args":{"percent":0}}),
            Call::SoundSetVolume { percent: 0 },
            Namespace::Sound,
        ),
        (
            serde_json::json!({"call":"sound_set_output","args":{"node":99999}}),
            Call::SoundSetOutput { node: 99999 },
            Namespace::Sound,
        ),
        (
            serde_json::json!({"call":"display_set_brightness","args":{"percent":100}}),
            Call::DisplaySetBrightness { percent: 100 },
            Namespace::Display,
        ),
        (
            serde_json::json!({"call":"display_night_light","args":{"on":false}}),
            Call::DisplayNightLight { on: false },
            Namespace::Display,
        ),
        (
            serde_json::json!({"call":"focus_set","args":{"on":false}}),
            Call::FocusSet { on: false },
            Namespace::Focus,
        ),
        (
            serde_json::json!({"call":"notify_dismiss","args":{"id":1}}),
            Call::NotifyDismiss { id: 1 },
            Namespace::Notify,
        ),
        (
            serde_json::json!({"call":"notify_action","args":{"id":1,"action":"default"}}),
            Call::NotifyAction {
                id: 1,
                action: "default".into(),
            },
            Namespace::Notify,
        ),
        (
            serde_json::json!({"call":"notify_clear_all"}),
            Call::NotifyClearAll,
            Namespace::Notify,
        ),
        (
            serde_json::json!({"call":"search_query","args":{"text":"15% of 2400","mode":"all"}}),
            Call::SearchQuery {
                text: "15% of 2400".into(),
                mode: SearchMode::All,
            },
            Namespace::Search,
        ),
        (
            serde_json::json!({"call":"search_open","args":{"token":"abc"}}),
            Call::SearchOpen {
                token: "abc".into(),
            },
            Namespace::Search,
        ),
        (
            serde_json::json!({"call":"search_action","args":{"token":"abc","action":{"kind":"copy_path"}}}),
            Call::SearchAction {
                token: "abc".into(),
                action: ResultAction::CopyPath,
            },
            Namespace::Search,
        ),
        (
            serde_json::json!({"call":"clip_list"}),
            Call::ClipList,
            Namespace::Clip,
        ),
        (
            serde_json::json!({"call":"clip_pin","args":{"id":1,"on":false}}),
            Call::ClipPin { id: 1, on: false },
            Namespace::Clip,
        ),
        (
            serde_json::json!({"call":"clip_copy","args":{"id":1}}),
            Call::ClipCopy { id: 1 },
            Namespace::Clip,
        ),
        (
            serde_json::json!({"call":"snippet_list"}),
            Call::SnippetList,
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_save","args":{"id":5,"short":"a","text":"b"}}),
            Call::SnippetSave {
                id: Some(5),
                short: "a".into(),
                text: "b".into(),
            },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_delete","args":{"id":5}}),
            Call::SnippetDelete { id: 5 },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"snippet_copy","args":{"id":5}}),
            Call::SnippetCopy { id: 5 },
            Namespace::Snippets,
        ),
        (
            serde_json::json!({"call":"cc_pause"}),
            Call::CcPause,
            Namespace::Cc,
        ),
        (
            serde_json::json!({"call":"cc_resume"}),
            Call::CcResume,
            Namespace::Cc,
        ),
        (
            serde_json::json!({"call":"cc_stop"}),
            Call::CcStop,
            Namespace::Cc,
        ),
        (
            serde_json::json!({"call":"windows_list"}),
            Call::WindowsList,
            Namespace::Windows,
        ),
        (
            serde_json::json!({"call":"displays_choose","args":{"head":"HEADLESS-2","choice":"only_monitor"}}),
            Call::DisplaysChoose {
                head: "HEADLESS-2".into(),
                choice: PlugChoice::OnlyMonitor,
            },
            Namespace::Displays,
        ),
        (
            serde_json::json!({"call":"displays_make_main","args":{"head":"HEADLESS-2"}}),
            Call::DisplaysMakeMain {
                head: "HEADLESS-2".into(),
            },
            Namespace::Displays,
        ),
        (
            serde_json::json!({"call":"displays_side","args":{"head":"DP-1","side":"left"}}),
            Call::DisplaysSide {
                head: "DP-1".into(),
                side: Side::Left,
            },
            Namespace::Displays,
        ),
        (
            serde_json::json!({"call":"present_set","args":{"on":true}}),
            Call::PresentSet { on: true },
            Namespace::Present,
        ),
        (
            serde_json::json!({"call":"background_media","args":{"action":"play_pause"}}),
            Call::BackgroundMedia {
                action: MediaAction::PlayPause,
            },
            Namespace::Background,
        ),
        (
            serde_json::json!({"call":"background_tray_activate","args":{"id":"t1"}}),
            Call::BackgroundTrayActivate { id: "t1".into() },
            Namespace::Background,
        ),
        (
            serde_json::json!({"call":"background_tray_menu","args":{"id":"t1"}}),
            Call::BackgroundTrayMenu { id: "t1".into() },
            Namespace::Background,
        ),
        (
            serde_json::json!({"call":"background_tray_choose","args":{"id":"t1","row":3}}),
            Call::BackgroundTrayChoose {
                id: "t1".into(),
                row: 3,
            },
            Namespace::Background,
        ),
        (
            serde_json::json!({"call":"wallpaper_set","args":{"name":"night","output":"HEADLESS-2"}}),
            Call::WallpaperSet {
                name: "night".into(),
                output: Some("HEADLESS-2".into()),
            },
            Namespace::Wallpaper,
        ),
        (
            serde_json::json!({"call":"wallpaper_set","args":{"name":"dawn","output":null}}),
            Call::WallpaperSet {
                name: "dawn".into(),
                output: None,
            },
            Namespace::Wallpaper,
        ),
        (
            serde_json::json!({"call":"power_confirm"}),
            Call::PowerConfirm,
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"power_cancel"}),
            Call::PowerCancel,
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"power_update_and","args":{"action":"shut_down"}}),
            Call::PowerUpdateAnd {
                action: PowerAction::ShutDown,
            },
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"power_restart_toast","args":{"choice":"now"}}),
            Call::PowerRestartToast {
                choice: ToastChoice::Now,
            },
            Namespace::Power,
        ),
        (
            serde_json::json!({"call":"pap_open"}),
            Call::PapOpen,
            Namespace::Pap,
        ),
        (
            serde_json::json!({"call":"pap_frame","args":{"frame":{"kind":"settle","seq":2,"busy":false}}}),
            Call::PapFrame {
                frame: serde_json::json!({"kind":"settle","seq":2,"busy":false}),
            },
            Namespace::Pap,
        ),
    ];
    for (body, call, ns) in cases {
        let raw = serde_json::json!({ "id": 3, "body": body }).to_string();
        // The command bar may make every call but the control centre's own
        // and the notification surfaces'.
        let s = if ns == Namespace::Lock {
            Surface::Lock
        } else if ns == Namespace::Greeter {
            Surface::Greeter
        } else if matches!(
            ns,
            Namespace::Net
                | Namespace::Bt
                | Namespace::Sound
                | Namespace::Display
                | Namespace::Focus
        ) {
            Surface::ControlCentre
        } else if ns == Namespace::Notify {
            Surface::NotificationHistory
        } else if ns == Namespace::Cc {
            Surface::ComputerControlBar
        } else if ns == Namespace::Displays {
            Surface::Dialog
        } else if matches!(ns, Namespace::Present | Namespace::Background) {
            Surface::MenuBar
        } else if ns == Namespace::Wallpaper {
            Surface::WallpaperPicker
        } else if ns == Namespace::Pap {
            Surface::Dock
        } else {
            Surface::CommandBar
        };
        let env = decode(s, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body, call);
        assert_eq!(env.body.namespace(), ns);
        // What the host would send back to a mock bridge round-trips exactly.
        assert_eq!(serde_json::to_value(&env).unwrap()["body"], body);
    }
}

// ---------------------------------------------------- the shape of calls

/// Field names found in a TypeScript type: an identifier (quoted or not),
/// an optional `?`, then a `:`.
fn field_names(ts: &str) -> Vec<String> {
    let bytes = ts.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < bytes.len()
                && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
            {
                i += 1;
            }
            let word = &ts[start..i];
            let mut j = i;
            if j < bytes.len() && bytes[j] == b'"' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'?' {
                j += 1;
            }
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                out.push(word.to_owned());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Every TypeScript type a `Call` reaches: its own variants and every
/// exported type they use (rects and so on), each by `TS::inline()`.
fn call_and_dependencies_inline() -> Vec<(String, String)> {
    inline_types_from::<Call>()
}

/// Every exported type `T` reaches (itself first), each by `TS::inline()`.
fn inline_types_from<T: TS + 'static>() -> Vec<(String, String)> {
    struct Collect<'a> {
        cfg: &'a Config,
        seen: HashSet<TypeId>,
        out: Vec<(String, String)>,
    }
    impl TypeVisitor for Collect<'_> {
        fn visit<T: TS + 'static + ?Sized>(&mut self) {
            if T::output_path().is_none() || !self.seen.insert(TypeId::of::<T>()) {
                return;
            }
            self.out.push((T::name(self.cfg), T::inline(self.cfg)));
            T::visit_dependencies(self);
        }
    }
    let cfg = Config::new();
    let mut c = Collect {
        cfg: &cfg,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    c.visit::<T>();
    c.out
}

/// The Rust type of every field reachable from `T`, at any depth (inside
/// `Option`, `Vec`, nested structs), by name. A field the bridge overrides
/// with `#[ts(type = "...")]` is not seen, so Call and Event use none.
fn field_rust_types_from<T: TS + 'static>() -> Vec<&'static str> {
    struct Collect {
        seen: HashSet<TypeId>,
        out: Vec<&'static str>,
    }
    impl TypeVisitor for Collect {
        fn visit<T: TS + 'static + ?Sized>(&mut self) {
            self.out.push(std::any::type_name::<T>());
            if self.seen.insert(TypeId::of::<T>()) {
                T::visit_dependencies(self);
                T::visit_generics(self);
            }
        }
    }
    let mut c = Collect {
        seen: HashSet::new(),
        out: Vec::new(),
    };
    T::visit_dependencies(&mut c);
    c.out
}

/// The float types (f32, f64) reachable from `T`'s fields, each named once.
fn floats_from<T: TS + 'static>() -> BTreeSet<&'static str> {
    field_rust_types_from::<T>()
        .into_iter()
        .filter(|t| matches!(*t, "f32" | "f64"))
        .collect()
}

/// Whether TypeScript text uses `bigint` (as a word), which ts-rs writes
/// for u64/i64/u128/i128 and which JSON.stringify cannot send.
fn mentions_bigint(ts: &str) -> bool {
    ts.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| w == "bigint")
}

fn forbidden(name: &str) -> bool {
    const NAMES: [&str; 9] = [
        "path", "cmd", "command", "url", "argv", "uri", "exec", "program", "script",
    ];
    const SUFFIXES: [&str; 5] = ["_path", "_cmd", "_command", "_url", "_uri"];
    let n = name.to_ascii_lowercase();
    NAMES.contains(&n.as_str()) || SUFFIXES.iter().any(|s| n.ends_with(s))
}

#[test]
fn no_call_takes_a_path_or_command() {
    let types = call_and_dependencies_inline();
    let names: Vec<&str> = types.iter().map(|(n, _)| n.as_str()).collect();
    assert!(
        names.contains(&"Call") && names.contains(&"Rect"),
        "{names:?}"
    );

    // Each variant is one arm of Call's union, each arm starting with its
    // tag (a field may be a union too: `id: number | null`).
    let call_inline = &types[0].1;
    let variants = call_inline.matches("{ \"call\": ").count();
    assert_eq!(variants, 120, "{call_inline}");

    let mut seen_fields = Vec::new();
    for (ty, inline) in &types {
        for f in field_names(inline) {
            assert!(!forbidden(&f), "{ty} has a field named `{f}`: {inline}");
            seen_fields.push(f);
        }
    }
    // The scanner really sees fields (so a silent pass means something).
    for expected in [
        "call",
        "args",
        "text",
        "change_id",
        "rects",
        "width",
        "ap_token",
        "percent",
        "node",
        "mode",
        "token",
        "desktop_id",
        "short",
        "on",
        "head",
        "choice",
        "side",
    ] {
        assert!(
            seen_fields.iter().any(|f| f == expected),
            "{expected}: {seen_fields:?}"
        );
    }
}

/// Secrets are typed into native fields, never into web code, so no call
/// may have a field that looks like it carries one. (`token` is fine: it
/// names something the host issued, not a credential.)
fn secret_named(name: &str) -> bool {
    const NAMES: [&str; 5] = ["password", "passphrase", "psk", "secret", "key"];
    const SUFFIXES: [&str; 3] = ["_key", "_secret", "_password"];
    let n = name.to_ascii_lowercase();
    NAMES.contains(&n.as_str()) || SUFFIXES.iter().any(|s| n.ends_with(s))
}

#[test]
fn no_call_carries_a_secret() {
    let types = call_and_dependencies_inline();
    let mut seen = 0;
    for (ty, inline) in &types {
        for f in field_names(inline) {
            assert!(
                !secret_named(&f),
                "{ty} has a secret-named field `{f}`: {inline}"
            );
            seen += 1;
        }
    }
    assert!(seen > 0);
}

/// Nor may anything the host sends: events carry no secret either (the
/// Wi-Fi password goes from the native prompt straight to NetworkManager).
#[test]
fn no_event_carries_a_secret() {
    let types = inline_types_from::<Event>();
    let mut seen = Vec::new();
    for (ty, inline) in &types {
        for f in field_names(inline) {
            assert!(
                !secret_named(&f),
                "{ty} has a secret-named field `{f}`: {inline}"
            );
            seen.push(f);
        }
    }
    // The scanner really reaches nested event types.
    for expected in [
        "token",
        "ssid",
        "change_id",
        "outputs",
        "device_only",
        "summary",
        "action",
        "notifications",
        "percent",
        "query_id",
        "open_with",
        "desktop_id",
        "pinned",
        "short",
        "minimised",
    ] {
        assert!(seen.iter().any(|f| f == expected), "{expected}: {seen:?}");
    }
    // And the replies the control centre reads (the tier summary).
    for (ty, inline) in &inline_types_from::<TierGroup>() {
        for f in field_names(inline) {
            assert!(!secret_named(&f), "{ty} has a secret-named field `{f}`");
        }
    }
}

#[test]
fn the_secret_scanner_catches_a_key() {
    #[derive(TS)]
    #[allow(dead_code)]
    struct Bad {
        cloud_key: String,
        psk: String,
        ap_token: String,
    }
    let names = field_names(&Bad::inline(&Config::new()));
    let flagged: Vec<&String> = names.iter().filter(|n| secret_named(n)).collect();
    assert_eq!(flagged, ["cloud_key", "psk"], "{names:?}");
    for bad in [
        "password",
        "Passphrase",
        "secret",
        "key",
        "wifi_password",
        "api_secret",
    ] {
        assert!(secret_named(bad), "{bad}");
    }
    for fine in ["token", "ap_token", "keyboard", "monkey_business", "text"] {
        assert!(!secret_named(fine), "{fine}");
    }
}

#[test]
fn the_field_scanner_catches_a_path() {
    #[derive(TS)]
    #[allow(dead_code)]
    struct Bad {
        path: String,
        r#type: u8,
        open_url: Option<String>,
    }
    let names = field_names(&Bad::inline(&Config::new()));
    assert!(names.contains(&"path".to_owned()), "{names:?}");
    assert!(names.iter().any(|n| forbidden(n)));
    assert!(forbidden("open_url") && forbidden("Command") && !forbidden("text"));
}

/// Browsers send 10.0 as 10, so a float in a call would decode one way
/// and re-serialize another; calls take integers only.
#[test]
fn no_call_takes_a_float() {
    let types = field_rust_types_from::<Call>();
    assert!(
        types.contains(&"u32") && types.contains(&"i32"),
        "{types:?}"
    );
    let floats = floats_from::<Call>();
    assert!(floats.is_empty(), "Call reaches float fields: {floats:?}");
}

/// Host-to-UI floats are fine (JSON.parse keeps 1.25), but each one is
/// deliberate: `A11y.text_scale`, which the brief defines as f32, and the
/// teach layer's rectangles (PAP Task 31), in points that may be fractional,
/// as the helper's are (f64).
#[test]
fn events_have_only_the_briefed_float() {
    assert!(floats_from::<AgentCard>().is_empty());
    assert!(floats_from::<IndicatorView>().is_empty());
    assert_eq!(
        floats_from::<Event>(),
        BTreeSet::from(["f32", "f64"]),
        "update this test when adding a float to Event"
    );
    assert_eq!(
        floats_from::<pikko_bridge::TeachMark>(),
        BTreeSet::from(["f64"])
    );
}

#[test]
fn the_float_scanner_catches_a_nested_float() {
    #[derive(TS)]
    #[allow(dead_code)]
    struct Inner {
        ratio: Option<f64>,
    }
    #[derive(TS)]
    #[allow(dead_code)]
    struct Bad {
        n: u32,
        inner: Vec<Inner>,
        scale: Option<f32>,
    }
    #[derive(TS)]
    #[allow(dead_code)]
    struct Good {
        n: u32,
        list: Vec<Option<i32>>,
    }
    assert_eq!(floats_from::<Bad>(), BTreeSet::from(["f32", "f64"]));
    assert!(floats_from::<Good>().is_empty());
}

/// JSON.stringify throws on a bigint, and the host can't send one to
/// JSON.parse either: no type crossing the bridge may use it.
#[test]
fn no_bridge_type_uses_bigint() {
    let mut all = inline_types_from::<Envelope>();
    all.extend(inline_types_from::<Event>());
    all.extend(inline_types_from::<Reply>());
    all.extend(inline_types_from::<BridgeError>());
    let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    for expected in ["Call", "Rect", "AgentCard", "IndicatorView", "Reply"] {
        assert!(names.contains(&expected), "{names:?}");
    }
    for (ty, inline) in &all {
        assert!(!mentions_bigint(inline), "{ty} uses bigint: {inline}");
    }
    // And the committed files, which are what the UI actually imports.
    for (name, text) in read_dir_files(&committed_gen_dir()) {
        assert!(
            !mentions_bigint(&text),
            "desktop/ui/src/gen/{name} uses bigint"
        );
    }
}

#[test]
fn the_bigint_scanner_catches_a_u64() {
    #[derive(TS)]
    #[allow(dead_code)]
    struct Bad {
        id: u64,
        ok: u32,
    }
    let inline = Bad::inline(&Config::new());
    assert!(mentions_bigint(&inline), "{inline}");
    assert!(!mentions_bigint(
        "{ id: number, bigints: string, my_bigint: number }"
    ));
    assert!(mentions_bigint("Array<bigint> | null"));
}

// ------------------------------------------------------- events, replies

#[test]
fn events_have_the_documented_shape() {
    let card = Event::AgentCard(AgentCard::Done {
        message: "Made the text bigger.".into(),
        place: Some(pikko_ipc::Where::Device),
        change_id: Some(Uuid::nil()),
    });
    assert_eq!(
        serde_json::to_value(&card).unwrap(),
        serde_json::json!({"event":"agent_card","data":{
            "kind":"done","message":"Made the text bigger.","place":"device",
            "change_id":"00000000-0000-0000-0000-000000000000"}})
    );
    let ind = Event::Indicator {
        state: IndicatorView::of(IndicatorKind::Device),
    };
    assert_eq!(
        serde_json::to_value(&ind).unwrap(),
        serde_json::json!({"event":"indicator","data":{"state":{"kind":"device","label":"AI on device"}}})
    );
    let a11y = Event::A11y {
        high_contrast: true,
        reduce_motion: false,
        text_scale: TextScale::new(1.25),
    };
    assert_eq!(
        serde_json::to_value(&a11y).unwrap(),
        serde_json::json!({"event":"a11y","data":{"high_contrast":true,"reduce_motion":false,"text_scale":1.25}})
    );
    let off = Event::AgentCard(AgentCard::AssistantTooOld);
    assert_eq!(
        serde_json::to_value(&off).unwrap(),
        serde_json::json!({"event":"agent_card","data":{"kind":"assistant_too_old"}})
    );
}

/// The menu bar's state. Wi-Fi names and window titles are outside text:
/// the UI shows them as text nodes only.
#[test]
fn menu_bar_event_has_the_documented_shape() {
    let ev = Event::MenuBar {
        front_app: Some("Firefox".into()),
        front_detail: Some("org.mozilla.firefox · Plutos OS".into()),
        front_never_show: None,
        clock: "Fri 27 Nov  10:42".into(),
        wifi: Some(WifiView {
            ssid: "Home".into(),
            strength: 74,
        }),
        network: NetworkKind::Wifi,
        battery: Some(BatteryView {
            percent: 82,
            charging: false,
        }),
        looking: true,
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event":"menu_bar","data":{
            "front_app":"Firefox","front_detail":"org.mozilla.firefox · Plutos OS",
            "clock":"Fri 27 Nov  10:42",
            "wifi":{"ssid":"Home","strength":74},"network":"wifi",
            "battery":{"percent":82,"charging":false},"looking":true}})
    );
    let bare = Event::MenuBar {
        front_app: None,
        front_detail: None,
        front_never_show: None,
        clock: "Fri 27 Nov  10:42".into(),
        wifi: None,
        network: NetworkKind::Cable,
        battery: None,
        looking: false,
    };
    assert_eq!(
        serde_json::to_value(&bare).unwrap(),
        serde_json::json!({"event":"menu_bar","data":{
            "front_app":null,"front_detail":null,"clock":"Fri 27 Nov  10:42",
            "wifi":null,"network":"cable","battery":null,"looking":false}})
    );
    // The wallpaper changed: glass slices are new (the number only grows).
    assert_eq!(
        serde_json::to_value(Event::Glass { version: 3 }).unwrap(),
        serde_json::json!({"event":"glass","data":{"version":3}})
    );
}

/// The UI switches on the indicator's kind exhaustively, so it is a closed
/// set of strings, each with its exact label.
#[test]
fn indicator_kind_is_a_closed_set_with_exact_labels() {
    use IndicatorKind::*;
    let all = [
        (Device, "device", "AI on device"),
        (DeviceAndCloud, "device_and_cloud", "AI: device + cloud"),
        (WorkingDevice, "working_device", "Working on this device"),
        (UsingCloud, "using_cloud", "Using the cloud"),
        (Thinking, "thinking", "Thinking…"),
        (Off, "off", "Assistant off"),
    ];
    let ts = IndicatorKind::inline(&Config::new());
    let mut ts_names: Vec<&str> = ts.split(" | ").map(|s| s.trim_matches('"')).collect();
    ts_names.sort_unstable();
    let mut wire: Vec<&str> = all.iter().map(|(_, w, _)| *w).collect();
    wire.sort_unstable();
    assert_eq!(ts_names, wire, "TypeScript sees exactly the six kinds");
    for (kind, wire, label) in all {
        assert_eq!(kind.label(), label);
        let view = IndicatorView::of(kind);
        assert_eq!((view.kind(), view.label()), (kind, label));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({"kind": wire, "label": label})
        );
    }
    assert!(
        IndicatorView::inline(&Config::new()).contains("kind: IndicatorKind"),
        "{}",
        IndicatorView::inline(&Config::new())
    );
}

/// JSON has no NaN (serde_json writes null), and a huge scale would break
/// every surface: the host clamps before sending.
#[test]
fn text_scale_is_clamped_and_never_nan() {
    assert_eq!(TextScale::new(1.25).get(), 1.25);
    assert_eq!(TextScale::new(f64::NAN).get(), 1.0);
    assert_eq!(TextScale::new(f64::INFINITY).get(), 3.0);
    assert_eq!(TextScale::new(f64::NEG_INFINITY).get(), 0.5);
    assert_eq!(TextScale::new(40.0).get(), 3.0);
    assert_eq!(TextScale::new(0.0).get(), 0.5);
    assert_eq!(TextScale::new(-2.0).get(), 0.5);
    let read: TextScale = serde_json::from_str("9.5").unwrap();
    assert_eq!(read.get(), 3.0);
    assert_eq!(
        serde_json::to_string(&TextScale::new(f64::NAN)).unwrap(),
        "1.0"
    );
    assert!(
        Event::inline(&Config::new()).contains("text_scale: number"),
        "{}",
        Event::inline(&Config::new())
    );
}

#[test]
fn approve_label_defaults_to_go_ahead() {
    assert_eq!(DEFAULT_APPROVE_LABEL, "Go ahead");
    let id = Uuid::nil();
    let card: AgentCard = serde_json::from_value(serde_json::json!({
        "kind": "needs_approval", "id": id, "summary": "Empty the Bin",
        "details": ["3 files"], "not_run": [], "place": null
    }))
    .unwrap();
    match card {
        AgentCard::NeedsApproval {
            approve_label,
            details,
            ..
        } => {
            assert_eq!(approve_label, "Go ahead");
            assert_eq!(details, vec!["3 files".to_owned()]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn replies_carry_ok_or_err() {
    let ok = Reply::ok(4, serde_json::json!({"done": true}));
    assert_eq!(
        serde_json::to_value(&ok).unwrap(),
        serde_json::json!({"id":4,"ok":{"done":true},"err":null})
    );
    let err = Reply::err(5, BridgeError::NotAllowed(Namespace::Agent).to_string());
    assert_eq!(err.ok, None);
    assert_eq!(err.err.as_deref(), Some("not allowed: agent"));
    assert_eq!(BridgeError::TooBig.to_string(), "message too big");
    assert_eq!(BridgeError::Malformed.to_string(), "malformed message");
}

#[test]
fn where_in_typescript_matches_pikko_ipc() {
    // pikko-ipc stays free of ts-rs, so the bridge declares `Where` for
    // TypeScript itself; it must list exactly the strings serde writes.
    use pikko_ipc::Where;
    let ts = pikko_bridge::WhereTs::inline(&Config::new());
    let mut ts_names: Vec<&str> = ts.split(" | ").map(|s| s.trim_matches('"')).collect();
    ts_names.sort();
    let mut wire: Vec<String> = [Where::Device, Where::Cloud]
        .iter()
        .map(|w| {
            serde_json::to_value(w)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    wire.sort();
    assert_eq!(ts_names, wire);
    assert_eq!(pikko_bridge::WhereTs::name(&Config::new()), "Where");
}

// ------------------------------------------------------ generated types

fn committed_gen_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/gen")
}

fn read_dir_files(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries {
        let p = e.unwrap().path();
        if p.is_file() {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            out.insert(name, std::fs::read_to_string(&p).unwrap());
        }
    }
    out
}

/// The committed TypeScript in `desktop/ui/src/gen` is exactly what the Rust
/// types generate now: no stale file, no missing file, no drifted content.
/// `bridge/run-tests.sh` additionally runs `git diff --exit-code` on it.
#[test]
fn bindings_are_current() {
    // `export_to` is "../../ui/src/gen/" relative to the export base, so a
    // base two levels below `<tmp>` puts the files at `<tmp>/ui/src/gen`.
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bindings_are_current");
    let _ = std::fs::remove_dir_all(&tmp);
    let cfg = Config::new().with_out_dir(tmp.join("a/bindings"));
    Envelope::export_all(&cfg).unwrap();
    Reply::export_all(&cfg).unwrap();
    Event::export_all(&cfg).unwrap();
    Surface::export_all(&cfg).unwrap();
    Namespace::export_all(&cfg).unwrap();
    BridgeError::export_all(&cfg).unwrap();
    // Replies the UI reads by type (the tier summary, Empty Bin's count).
    TierGroup::export_all(&cfg).unwrap();
    // The Bin's rows (the shell-core Bin rules still build them).
    BinItem::export_all(&cfg).unwrap();
    MovedItem::export_all(&cfg).unwrap();
    // The tray menu's rows (a reply to `background_tray_menu`).
    TrayMenuRow::export_all(&cfg).unwrap();
    // A run's review (the reply to the three `review_*` calls).
    HomeReview::export_all(&cfg).unwrap();

    let fresh = read_dir_files(&tmp.join("ui/src/gen"));
    let committed = read_dir_files(&committed_gen_dir());
    assert!(!fresh.is_empty());
    assert_eq!(
        fresh.keys().collect::<Vec<_>>(),
        committed.keys().collect::<Vec<_>>(),
        "desktop/ui/src/gen is out of date: run `cargo test -p pikko-bridge` and commit it"
    );
    for (name, text) in &fresh {
        assert_eq!(
            text, &committed[name],
            "desktop/ui/src/gen/{name} is out of date: run `cargo test -p pikko-bridge` and commit it"
        );
    }
}

/// A page may place only the two named native fields, with a plain rectangle;
/// the sign-in surfaces reach their own namespace and nothing else.
#[test]
fn native_slots_are_a_closed_list_and_signin_surfaces_are_fenced() {
    let slot = |name: &str| {
        body(serde_json::json!({"call":"surface_set_native_slot","args":{
            "slot": name, "rect": {"x":0,"y":0,"width":10,"height":10}}}))
    };
    for s in ALL_SURFACES {
        for name in ["password", "key"] {
            assert!(decode(s, &slot(name)).is_ok(), "{s:?} {name}");
        }
        for bad in ["Password", "pin", "", "password "] {
            assert_eq!(
                decode(s, &slot(bad)),
                Err(BridgeError::Malformed),
                "{bad:?}"
            );
        }
    }
    // No field names what to type or where it goes.
    for bad in [
        serde_json::json!({"call":"surface_set_native_slot","args":{"slot":"password"}}),
        serde_json::json!({"call":"surface_set_native_slot","args":{"slot":"password","rect":{"x":0,"y":0,"width":1,"height":1},"text":"x"}}),
        serde_json::json!({"call":"surface_set_native_slot","args":{"slot":"password","rect":{"x":0,"y":0,"width":-1,"height":1}}}),
    ] {
        assert_eq!(
            decode(Surface::Lock, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
    // A sign-in surface asking for anything outside its own namespace is refused.
    for s in [Surface::Lock, Surface::Greeter, Surface::FirstRun] {
        assert_eq!(
            decode(s, &ask("hi")),
            Err(BridgeError::NotAllowed(Namespace::Agent)),
            "{s:?}"
        );
        for ns in ALL_NAMESPACES {
            let own = matches!(
                (s, ns),
                (_, Namespace::Surface)
                    | (Surface::Lock, Namespace::Lock | Namespace::Ringer)
                    | (Surface::Greeter, Namespace::Greeter)
                    | (Surface::FirstRun, Namespace::FirstRun)
            );
            assert_eq!(allowed(s, ns), own, "{s:?} / {ns:?}");
        }
        assert!(
            !allowed(s, Namespace::Net),
            "{s:?} may not reach the network list"
        );
    }
    // Nobody else reaches the sign-in namespaces.
    for s in ALL_SURFACES {
        for (own, ns) in [
            (Surface::Lock, Namespace::Lock),
            (Surface::Greeter, Namespace::Greeter),
            (Surface::FirstRun, Namespace::FirstRun),
        ] {
            // The dock ends the tour (the host takes only that from it).
            let dock_tour = s == Surface::Dock && ns == Namespace::FirstRun;
            assert_eq!(allowed(s, ns), s == own || dock_tour, "{s:?} / {ns:?}");
        }
    }
}

/// The lock screen's events: what the password check came to (never why a
/// password was wrong, never the text) and Caps Lock. Only the lock page's
/// own call asks the host to focus the field.
#[test]
fn lock_events_and_call_have_the_documented_shape() {
    for (state, want) in [
        (LockAuthState::Idle, serde_json::json!({"kind":"idle"})),
        (
            LockAuthState::Checking,
            serde_json::json!({"kind":"checking"}),
        ),
        (
            LockAuthState::Wrong { attempts: 2 },
            serde_json::json!({"kind":"wrong","attempts":2}),
        ),
        (
            LockAuthState::TooManyTries,
            serde_json::json!({"kind":"too_many_tries"}),
        ),
        (
            LockAuthState::NeedsNewPassword,
            serde_json::json!({"kind":"needs_new_password"}),
        ),
        (
            LockAuthState::Unavailable,
            serde_json::json!({"kind":"unavailable"}),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(Event::LockAuth { state }).unwrap(),
            serde_json::json!({"event":"lock_auth","data":{"state":want}})
        );
    }
    assert_eq!(
        serde_json::to_value(Event::LockCaps { on: true }).unwrap(),
        serde_json::json!({"event":"lock_caps","data":{"on":true}})
    );
    let focus = serde_json::json!({"id":1,"body":{"call":"lock_focus_password"}}).to_string();
    assert_eq!(
        decode(Surface::Lock, &focus).unwrap().body,
        Call::LockFocusPassword
    );
    for s in ALL_SURFACES {
        if s != Surface::Lock {
            assert_eq!(
                decode(s, &focus),
                Err(BridgeError::NotAllowed(Namespace::Lock)),
                "{s:?}"
            );
        }
    }
    // It takes no arguments.
    let extra =
        serde_json::json!({"id":1,"body":{"call":"lock_focus_password","args":{"text":"x"}}})
            .to_string();
    assert_eq!(decode(Surface::Lock, &extra), Err(BridgeError::Malformed));
}

/// The lock screen's view and its ask without unlocking (SP3 Task 11): the
/// view carries a count sentence, never notification text; the ask is the
/// lock page's own call and carries only the typed words.
#[test]
fn lock_view_reply_and_ask_have_the_documented_shape() {
    let view = Event::LockView {
        time: "10:42".into(),
        date: "Friday 27 November".into(),
        cards: vec![SleptCardView {
            kind: SleptKind::Updates,
            text: "3 updates installed. Nothing needs a restart.".into(),
        }],
        held: Some("2 notifications are waiting.".into()),
    };
    assert_eq!(
        serde_json::to_value(view).unwrap(),
        serde_json::json!({"event":"lock_view","data":{
            "time":"10:42","date":"Friday 27 November",
            "cards":[{"kind":"updates","text":"3 updates installed. Nothing needs a restart."}],
            "held":"2 notifications are waiting."}})
    );
    for (card, want) in [
        (LockCard::Working, serde_json::json!({"kind":"working"})),
        (
            LockCard::Done {
                message: "Playing.".into(),
            },
            serde_json::json!({"kind":"done","message":"Playing."}),
        ),
        (
            LockCard::Refused {
                message: "No.".into(),
            },
            serde_json::json!({"kind":"refused","message":"No."}),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(Event::LockReply(card)).unwrap(),
            serde_json::json!({"event":"lock_reply","data":want})
        );
    }
    let ask =
        serde_json::json!({"id":1,"body":{"call":"lock_ask","args":{"text":"pause the music"}}})
            .to_string();
    assert_eq!(
        decode(Surface::Lock, &ask).unwrap().body,
        Call::LockAsk {
            text: "pause the music".into()
        }
    );
    assert_eq!(
        Call::LockAsk {
            text: String::new()
        }
        .namespace(),
        Namespace::Lock
    );
    for s in ALL_SURFACES {
        if s != Surface::Lock {
            assert_eq!(
                decode(s, &ask),
                Err(BridgeError::NotAllowed(Namespace::Lock)),
                "{s:?}"
            );
        }
    }
}

/// The greeter's calls and event (SP3 Task 14): closed lists, no text, no
/// secret; only the greeter page may make them; the state carries no password.
#[test]
fn greeter_calls_and_state_have_the_documented_shape() {
    let body = |b: serde_json::Value| serde_json::json!({"id":1,"body":b}).to_string();
    // Only the greeter reaches the greeter namespace.
    for s in ALL_SURFACES {
        let r = decode(s, &body(serde_json::json!({"call":"greeter_back"})));
        if s == Surface::Greeter {
            assert_eq!(r.unwrap().body, Call::GreeterBack);
        } else {
            assert_eq!(r, Err(BridgeError::NotAllowed(Namespace::Greeter)), "{s:?}");
        }
    }
    // Bad shapes are refused: an unknown action or setting, a missing field,
    // an extra field (a page cannot smuggle a name or text in).
    for bad in [
        serde_json::json!({"call":"greeter_power","args":{"action":"log_out"}}),
        serde_json::json!({"call":"greeter_access","args":{"setting":"cmd","on":true}}),
        serde_json::json!({"call":"greeter_access","args":{"setting":"bigger_text"}}),
        serde_json::json!({"call":"greeter_select","args":{"uid":-1}}),
        serde_json::json!({"call":"greeter_select","args":{"uid":1000,"name":"x"}}),
        serde_json::json!({"call":"greeter_focus_password","args":{"text":"x"}}),
        serde_json::json!({"call":"greeter_forgot"}),
    ] {
        assert_eq!(
            decode(Surface::Greeter, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
    let state = GreeterState {
        users: vec![UserTile {
            uid: 1000,
            display: "Asha".into(),
            avatar: None,
            signed_in: true,
        }],
        selected: Some(1000),
        auth: LockAuthState::Wrong { attempts: 1 },
        notice: None,
        wifi: None,
        battery: Some(BatteryView {
            percent: 80,
            charging: false,
        }),
        access: AccessView {
            screen_reader: false,
            bigger_text: true,
            high_contrast: false,
        },
        forgot_steps: None,
        layout: Some("us".into()),
        layout_count: 2,
    };
    assert_eq!(
        serde_json::to_value(Event::Greeter(state)).unwrap(),
        serde_json::json!({"event":"greeter","data":{
            "users":[{"uid":1000,"display":"Asha","avatar":null,"signed_in":true}],
            "selected":1000,
            "auth":{"kind":"wrong","attempts":1},
            "notice":null,"wifi":null,
            "battery":{"percent":80,"charging":false},
            "access":{"screen_reader":false,"bigger_text":true,"high_contrast":false},
            "forgot_steps":null,"layout":"us","layout_count":2}})
    );
}

/// Task 22 review I1: an approval asked for in the command bar's AI chat
/// reaches the dock as its own event, which the dock queues (never in front
/// of, nor in place of, the card it shows).
#[test]
fn a_queued_chat_card_has_its_own_event() {
    let card = AgentCard::NeedsApproval {
        id: Uuid::nil(),
        summary: "Move 3 files to the Bin".into(),
        details: vec!["a.txt".into()],
        not_run: vec![],
        approve_label: "Move them".into(),
        place: Some(pikko_ipc::Where::Device),
        always_label: None,
        decline_label: None,
        picture: None,
    };
    let v = serde_json::to_value(Event::AgentCardQueued(card.clone())).unwrap();
    assert_eq!(v["event"], "agent_card_queued");
    assert_eq!(v["data"], serde_json::to_value(&card).unwrap());
}

/// Task 21: the computer-control bar is the only surface that may pause,
/// resume or stop a session, its page folder and test-hook name are
/// `ccbar`, and the calls take no arguments (a page can't name what to do
/// beyond the three).
#[test]
fn only_the_computer_control_bar_may_call_cc() {
    for s in ALL_SURFACES {
        assert_eq!(
            allowed(s, Namespace::Cc),
            s == Surface::ComputerControlBar,
            "{s:?}"
        );
        for call in [
            serde_json::json!({"call":"cc_pause"}),
            serde_json::json!({"call":"cc_resume"}),
            serde_json::json!({"call":"cc_stop"}),
        ] {
            let ok = decode(s, &body(call)).is_ok();
            assert_eq!(ok, s == Surface::ComputerControlBar, "{s:?}");
        }
    }
    assert_eq!(
        serde_json::to_value(Surface::ComputerControlBar).unwrap(),
        "ccbar"
    );
    // No arguments are accepted.
    assert!(
        decode(
            Surface::ComputerControlBar,
            &body(serde_json::json!({"call":"cc_stop","args":{"why":"x"}}))
        )
        .is_err()
    );
}

#[test]
fn the_bar_event_carries_kind_text_and_step() {
    let v = serde_json::to_value(Event::CcBar {
        kind: "working".into(),
        text: "Plutos is using your computer".into(),
        step: "Opening Files".into(),
    })
    .unwrap();
    assert_eq!(v["event"], "cc_bar");
    assert_eq!(v["data"]["kind"], "working");
    assert_eq!(v["data"]["step"], "Opening Files");
}

/// The background items are the menu bar's alone: no other surface may
/// press the player's buttons or click a tray icon, and a call that names
/// a bus name, a path or an unknown action is refused.
#[test]
fn only_the_menu_bar_reaches_the_background_items() {
    let call = |v: serde_json::Value| serde_json::json!({"id": 1, "body": v}).to_string();
    let ok = call(serde_json::json!({"call":"background_tray_activate","args":{"id":"t1"}}));
    assert!(decode(Surface::MenuBar, &ok).is_ok());
    for s in ALL_SURFACES {
        if s == Surface::MenuBar {
            continue;
        }
        assert_eq!(
            decode(s, &ok).map(|e| e.body),
            Err(BridgeError::NotAllowed(Namespace::Background)),
            "{s:?}"
        );
    }
    for bad in [
        serde_json::json!({"call":"background_media","args":{"action":"quit"}}),
        serde_json::json!({"call":"background_media","args":{"action":"play_pause","player":"org.mpris.MediaPlayer2.x"}}),
        serde_json::json!({"call":"background_tray_choose","args":{"id":"t1","row":"3"}}),
        serde_json::json!({"call":"background_tray_choose","args":{"id":"t1","row":3,"path":"/x"}}),
        serde_json::json!({"call":"background_tray_menu"}),
    ] {
        assert!(
            decode(Surface::MenuBar, &call(bad.clone())).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn the_background_event_has_the_documented_shape() {
    let v = BackgroundView {
        media: Some(MediaView {
            title: "Song".into(),
            artist: "Band".into(),
            app: "Plutos Music".into(),
            icon: None,
            state: MediaState::Paused,
            can_play: true,
            can_pause: true,
            can_next: false,
            can_previous: false,
            can_open: true,
        }),
        tray: vec![],
    };
    let got = serde_json::to_value(Event::Background(v)).unwrap();
    assert_eq!(got["event"], "background");
    assert_eq!(got["data"]["media"]["state"], "paused");
    assert_eq!(got["data"]["tray"], serde_json::json!([]));
}

// ------------------------------------------------------------ the home

mod home {
    use super::*;
    use pikko_bridge::{
        HomeClockAct, HomeClockRow, HomeDay, HomeJob, HomeJobAct, HomeJobEventKind, HomeJobSpec,
        HomeJobState, HomeOpenWith, HomeSchedule, HomeScope,
    };

    fn msg(call: serde_json::Value) -> String {
        serde_json::json!({ "id": 3, "body": call }).to_string()
    }

    #[test]
    fn only_the_home_reaches_its_namespace() {
        let calls = [
            serde_json::json!({"call":"home_thread_load"}),
            serde_json::json!({"call":"home_thread_save","args":{"json":"{}"}}),
            serde_json::json!({"call":"home_thread_clear"}),
            serde_json::json!({"call":"home_ask","args":{"text":"hi"}}),
            serde_json::json!({"call":"home_open_file","args":{"token":"f1","with":"default"}}),
            serde_json::json!({"call":"home_clock_act","args":{"id":3,"kind":"alarm","title":"7:00","act":"turn_off"}}),
            serde_json::json!({"call":"home_jobs"}),
            serde_json::json!({"call":"home_job_act","args":{"id":Uuid::nil(),"act":"run_now"}}),
            serde_json::json!({"call":"home_offer_answer","args":{"id":Uuid::nil(),"answer":"not_now"}}),
            serde_json::json!({"call":"home_side_panel","args":{"on":true}}),
            serde_json::json!({"call":"review_open","args":{"run":Uuid::nil()}}),
            serde_json::json!({"call":"review_undo","args":{"run":Uuid::nil(),"line":null,"confirm":false}}),
            serde_json::json!({"call":"review_undo","args":{"run":Uuid::nil(),"line":Uuid::nil(),"confirm":true,"choice":"keep_mine"}}),
            serde_json::json!({"call":"review_accept","args":{"run":Uuid::nil()}}),
        ];
        for c in calls {
            let raw = msg(c);
            let env = decode(Surface::Home, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
            assert_eq!(env.body.namespace(), Namespace::Home);
            for s in ALL_SURFACES {
                if s != Surface::Home {
                    assert_eq!(
                        decode(s, &raw),
                        Err(BridgeError::NotAllowed(Namespace::Home)),
                        "{s:?} {raw}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_job_card_decodes_and_unknown_fields_are_refused() {
        let ok = msg(serde_json::json!({"call":"home_job_create","args":{"job":{
            "name":"Assignment watch","what":"Check the portal.",
            "schedule":{"kind":"weekly","day":"sun","at":"18:00"},
            "looks_at":["files"],"does":"","asks_first":[],"never":[]}}}));
        let env = decode(Surface::Home, &ok).unwrap();
        match env.body {
            Call::HomeJobCreate { job } => {
                assert_eq!(
                    job.schedule,
                    HomeSchedule::Weekly {
                        day: HomeDay::Sun,
                        at: "18:00".into()
                    }
                );
                assert_eq!(job.looks_at, vec![HomeScope::Files]);
            }
            other => panic!("{other:?}"),
        }
        // A job names no command or path: an unknown field is refused.
        let bad = msg(serde_json::json!({"call":"home_job_create","args":{"job":{
            "name":"n","what":"w","schedule":{"kind":"manual"},"looks_at":[],"does":"",
            "asks_first":[],"never":[],"command":"rm -rf ~"}}}));
        assert_eq!(decode(Surface::Home, &bad), Err(BridgeError::Malformed));
        let _ = (HomeJobAct::Pause, HomeOpenWith::Files);
    }

    #[test]
    fn an_alarm_is_changed_or_turned_off_and_nothing_else() {
        let act = |args: serde_json::Value| {
            let raw = msg(serde_json::json!({ "call": "home_clock_act", "args": args }));
            decode(Surface::Home, &raw).map(|e| e.body)
        };
        for (word, means) in [
            ("change", HomeClockAct::Change),
            ("turn_off", HomeClockAct::TurnOff),
        ] {
            let args =
                serde_json::json!({"id":3,"kind":"timer","title":"10 minute timer","act":word});
            let call = Call::HomeClockAct {
                id: 3,
                kind: RingKind::Timer,
                title: "10 minute timer".into(),
                act: means,
            };
            assert_eq!(act(args), Ok(call));
        }
        for bad in [
            serde_json::json!({"id":3,"kind":"alarm","title":"7:00","act":"delete"}),
            serde_json::json!({"id":3,"kind":"file","title":"7:00","act":"change"}),
            serde_json::json!({"id":"3","kind":"alarm","title":"7:00","act":"change"}),
            serde_json::json!({"id":-1,"kind":"alarm","title":"7:00","act":"change"}),
            serde_json::json!({"id":3,"kind":"alarm","act":"turn_off"}),
            serde_json::json!({"id":3,"kind":"alarm","title":"7:00","act":"change","args":["--x"]}),
        ] {
            assert_eq!(act(bad.clone()), Err(BridgeError::Malformed), "{bad}");
        }
    }

    #[test]
    fn the_alarms_in_an_answer_have_the_documented_shape() {
        let ev = Event::HomeClock {
            message: "Next alarm in 9 hours 12 minutes.".into(),
            rows: vec![HomeClockRow {
                id: 3,
                kind: RingKind::Alarm,
                title: "7:00".into(),
                when: "Weekdays".into(),
                on: true,
                name: None,
            }],
            place: Some(pikko_ipc::Where::Device),
        };
        assert_eq!(
            serde_json::to_value(ev).unwrap(),
            serde_json::json!({"event":"home_clock","data":{
                "message":"Next alarm in 9 hours 12 minutes.",
                "rows":[{"id":3,"kind":"alarm","title":"7:00","when":"Weekdays","on":true,"name":null}],
                "place":"device"}})
        );
    }

    #[test]
    fn the_review_calls_name_a_run_and_nothing_else() {
        let ok = msg(
            serde_json::json!({"call":"review_undo","args":{"run":Uuid::nil(),"line":null,"confirm":false}}),
        );
        match decode(Surface::Home, &ok).unwrap().body {
            Call::ReviewUndo {
                line,
                confirm,
                choice,
                ..
            } => assert!(line.is_none() && !confirm && choice.is_none()),
            other => panic!("{other:?}"),
        }
        // A path is not a thing the page can name; neither is a made-up choice.
        for bad in [
            serde_json::json!({"call":"review_open","args":{"run":"/etc/passwd"}}),
            serde_json::json!({"call":"review_undo","args":{"run":Uuid::nil(),"line":null,"confirm":false,"choice":"delete_it"}}),
            serde_json::json!({"call":"review_accept","args":{}}),
        ] {
            assert_eq!(
                decode(Surface::Home, &msg(bad)),
                Err(BridgeError::Malformed)
            );
        }
    }

    /// The review's enums are agentd's, by name, both ways.
    #[test]
    fn the_review_enums_match_agentds() {
        use pikko_bridge::{HomeChange, HomeConflict, HomeLineState, HomeReviewState};
        use pikko_ipc as ipc;
        fn same<A: serde::Serialize, B: serde::de::DeserializeOwned + serde::Serialize>(a: A) {
            let j = serde_json::to_value(a).unwrap();
            let b: B = serde_json::from_value(j.clone()).unwrap();
            assert_eq!(serde_json::to_value(b).unwrap(), j);
        }
        for s in [
            ipc::ReviewStatus::Open,
            ipc::ReviewStatus::Accepted,
            ipc::ReviewStatus::PartlyUndone,
            ipc::ReviewStatus::AllUndone,
            ipc::ReviewStatus::ClosedKept,
        ] {
            same::<_, HomeReviewState>(s);
        }
        for w in [
            ipc::ChangeWhat::Created,
            ipc::ChangeWhat::Edited,
            ipc::ChangeWhat::Moved,
            ipc::ChangeWhat::Ran,
            ipc::ChangeWhat::Screen,
            ipc::ChangeWhat::Drafted,
            ipc::ChangeWhat::Scheduled,
            ipc::ChangeWhat::Trashed,
        ] {
            same::<_, HomeChange>(w);
        }
        for s in [
            ipc::LineState::Kept,
            ipc::LineState::Undone,
            ipc::LineState::FailedToUndo,
            ipc::LineState::Conflict,
        ] {
            same::<_, HomeLineState>(s);
        }
        for c in [
            ipc::ConflictChoice::KeepMine,
            ipc::ConflictChoice::PutOriginalBack,
        ] {
            same::<_, HomeConflict>(c);
        }
        same::<_, HomeJobEventKind>(ipc::JobEventKind::Review);
    }

    /// The page's job types and agentd's are the same JSON, both ways, so
    /// the host can convert with serde_json alone.
    #[test]
    fn the_job_types_match_agentds() {
        let spec = HomeJobSpec {
            name: "n".into(),
            what: "w".into(),
            schedule: HomeSchedule::Daily { at: "08:00".into() },
            looks_at: vec![HomeScope::Documents, HomeScope::Storage],
            does: "d".into(),
            asks_first: vec!["a".into()],
            never: vec!["b".into()],
        };
        let json = serde_json::to_value(&spec).unwrap();
        let ipc: pikko_ipc::JobSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&ipc).unwrap(), json);
        for s in [
            HomeSchedule::Manual,
            HomeSchedule::Weekly {
                day: HomeDay::Mon,
                at: "09:30".into(),
            },
        ] {
            let v = serde_json::to_value(&s).unwrap();
            let back: pikko_ipc::JobSchedule = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), v);
        }
        // A job as agentd lists it reads as the rail's job, extra fields and all.
        let view = pikko_ipc::JobView {
            id: Uuid::nil(),
            spec: ipc,
            builtin: Some("brief".into()),
            state: pikko_ipc::JobState::Waiting,
            step: Some(1),
            of: Some(3),
            status: "Waiting for your OK".into(),
            last_run_unix: Some(5),
            next_run_unix: None,
            runs_today: 2,
        };
        let mut v = serde_json::to_value(&view).unwrap();
        v.as_object_mut().unwrap().remove("runs_today");
        let home: HomeJob = serde_json::from_value(
            v.as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .chain([("next_run_unix".to_string(), serde_json::Value::Null)])
                .collect::<serde_json::Map<_, _>>()
                .into(),
        )
        .unwrap();
        assert_eq!(home.state, HomeJobState::Waiting);
        assert_eq!(home.builtin.as_deref(), Some("brief"));
        for (k, h) in [
            (pikko_ipc::JobEventKind::Started, HomeJobEventKind::Started),
            (
                pikko_ipc::JobEventKind::Progress,
                HomeJobEventKind::Progress,
            ),
            (pikko_ipc::JobEventKind::Result, HomeJobEventKind::Result),
            (
                pikko_ipc::JobEventKind::Question,
                HomeJobEventKind::Question,
            ),
            (pikko_ipc::JobEventKind::Failed, HomeJobEventKind::Failed),
            (pikko_ipc::JobEventKind::Brief, HomeJobEventKind::Brief),
        ] {
            assert_eq!(
                serde_json::to_value(k).unwrap(),
                serde_json::to_value(h).unwrap()
            );
        }
    }
}

// ------------------------------------------------- PAP: see-only shell trees

/// Every surface the shell hosts.
const EVERY_SURFACE: [Surface; 19] = [
    Surface::MenuBar,
    Surface::Dock,
    Surface::ControlCentre,
    Surface::NotificationHistory,
    Surface::Banners,
    Surface::Osd,
    Surface::CommandBar,
    Surface::Dialog,
    Surface::WallpaperPicker,
    Surface::Overview,
    Surface::AppsGrid,
    Surface::ScreenshotBar,
    Surface::ComputerControlBar,
    Surface::Lock,
    Surface::Greeter,
    Surface::FirstRun,
    Surface::Home,
    Surface::Teach,
    Surface::TestPage,
];

fn pap_frame_call() -> String {
    body(serde_json::json!({"call":"pap_frame","args":{"frame":{
        "kind":"snapshot","seq":1,"root":1,"more":false,
        "nodes":[{"id":1,"role":"Pane","name":"Dock","children":[2]},
                 {"id":2,"role":"Button","name":"Files","actions":[1,2]}]}}}))
}

/// Only the dock, the menu bar, the app grid and the home publish a tree
/// (Question 4's default), each under its own name: an allowlist, so a
/// surface added later publishes nothing until it is listed.
#[test]
fn only_the_dock_menu_bar_app_grid_and_home_publish_a_tree() {
    for s in EVERY_SURFACE {
        let name = match s {
            Surface::Dock => Some("dock"),
            Surface::MenuBar => Some("menubar"),
            Surface::AppsGrid => Some("appgrid"),
            Surface::Home => Some("home"),
            _ => None,
        };
        assert_eq!(pap_surface_name(s), name, "{s:?}");
        assert_eq!(allowed(s, Namespace::Pap), name.is_some(), "{s:?}");
        for raw in [
            body(serde_json::json!({"call":"pap_open"})),
            pap_frame_call(),
        ] {
            match name {
                Some(_) => assert!(decode(s, &raw).is_ok(), "{s:?}: {raw}"),
                None => assert_eq!(
                    decode(s, &raw),
                    Err(BridgeError::NotAllowed(Namespace::Pap)),
                    "{s:?}: {raw}"
                ),
            }
        }
    }
}

/// The cc bar, banners, dialogs (cards and prompts among them), the lock
/// screen, the greeter and first-run never start a provider: the bridge
/// refuses their PAP calls, whatever the page says.
#[test]
fn ccbar_banners_dialogs_and_the_lock_screen_never_start_a_provider() {
    for s in [
        Surface::ComputerControlBar,
        Surface::Banners,
        Surface::NotificationHistory,
        Surface::Dialog,
        Surface::Lock,
        Surface::Greeter,
        Surface::FirstRun,
        Surface::ControlCentre,
        Surface::CommandBar,
        Surface::Osd,
        Surface::Teach,
    ] {
        assert_eq!(pap_surface_name(s), None, "{s:?}");
        assert!(!allowed(s, Namespace::Pap), "{s:?}");
        assert_eq!(
            decode(s, &body(serde_json::json!({"call":"pap_open"}))),
            Err(BridgeError::NotAllowed(Namespace::Pap)),
            "{s:?}"
        );
        assert_eq!(
            decode(s, &pap_frame_call()),
            Err(BridgeError::NotAllowed(Namespace::Pap)),
            "{s:?}"
        );
    }
}

/// Each name becomes the key `shell.<name>` under the helper's desktop root,
/// so it must be one the helper takes (1 to 32 of `a-z`, `0-9`, `_`, `-`)
/// and different for each surface.
#[test]
fn shell_pap_names_are_keys_the_helper_takes() {
    let names: Vec<&str> = EVERY_SURFACE
        .into_iter()
        .filter_map(pap_surface_name)
        .collect();
    assert_eq!(names, ["menubar", "dock", "appgrid", "home"]);
    for n in &names {
        assert!((1..=32).contains(&n.len()), "{n}");
        assert!(
            n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'),
            "{n}"
        );
    }
    let unique: HashSet<&&str> = names.iter().collect();
    assert_eq!(unique.len(), names.len());
}

/// `pap_frame` carries the page's frame as it was sent: the host checks it
/// with the app bridge's PAP rules (its own shape, floats and limits). The
/// call itself takes exactly `frame`.
#[test]
fn pap_frame_carries_the_frame_as_sent() {
    let raw = pap_frame_call();
    let env = decode(Surface::Dock, &raw).unwrap();
    let sent: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        env.body,
        Call::PapFrame {
            frame: sent["body"]["args"]["frame"].clone()
        }
    );
    for bad in [
        serde_json::json!({"call":"pap_frame","args":{}}),
        serde_json::json!({"call":"pap_frame","args":{"frame":{"kind":"settle","seq":1,"busy":false},"tab":1}}),
        serde_json::json!({"call":"pap_open","args":{"surface":"ccbar"}}),
    ] {
        assert_eq!(
            decode(Surface::Dock, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

/// A shell page never answers an invoke: there is no call for it, from any
/// surface (the host refuses every invoke for a shell tree itself).
#[test]
fn the_shell_has_no_call_to_answer_an_invoke() {
    let raw = body(serde_json::json!({"call":"pap_result","args":{"result":{
        "requestId":7,"status":"done","resultSeq":0}}}));
    for s in EVERY_SURFACE {
        assert_eq!(decode(s, &raw), Err(BridgeError::Malformed), "{s:?}");
    }
}

/// What the host tells a shell page: the same JSON an app page gets
/// (`pikko_app_bridge::PapHostEvent`), never an invoke.
#[test]
fn pap_events_have_the_documented_shape() {
    assert_eq!(
        serde_json::to_value(Event::PapObserved { on: true }).unwrap(),
        serde_json::json!({"event":"pap_observed","data":{"on":true}})
    );
    assert_eq!(
        serde_json::to_value(Event::PapResync).unwrap(),
        serde_json::json!({"event":"pap_resync"})
    );
}

/// A never-show app's dock item and the menu bar's front app say so only
/// when they are on the list (the page leaves them out of its PAP tree); the
/// events are otherwise exactly what they were.
#[test]
fn never_show_marks_are_sent_only_when_set() {
    let vault = DockApp {
        desktop_id: Some("org.keepassxc.KeePassXC.desktop".into()),
        name: "KeePassXC".into(),
        detail: None,
        windows: vec![],
        active_window: None,
        never_show: Some(true),
    };
    let v = serde_json::to_value(&vault).unwrap();
    assert_eq!(v["never_show"], serde_json::json!(true));
    let plain = DockApp {
        never_show: None,
        ..vault
    };
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("never_show")
            .is_none()
    );
    let bar = Event::MenuBar {
        front_app: Some("KeePassXC".into()),
        front_detail: None,
        front_never_show: Some(true),
        clock: "10:42".into(),
        wifi: None,
        network: NetworkKind::Cable,
        battery: None,
        looking: false,
    };
    assert_eq!(
        serde_json::to_value(&bar).unwrap()["data"]["front_never_show"],
        serde_json::json!(true)
    );
}

/// PAP Task 31: the teach layer's marks, as the page reads them, and the
/// surface asks for nothing but the surface namespace (no tree, no clicks
/// of its own).
#[test]
fn teach_marks_have_the_documented_shape() {
    use pikko_bridge::{TeachKind, TeachMark, TeachRect};
    let ev = Event::TeachMarks {
        marks: vec![TeachMark {
            kind: TeachKind::Steps,
            rect: TeachRect {
                x: 10.0,
                y: 20.5,
                w: 30.0,
                h: 40.0,
            },
            text: String::new(),
            n: 2,
        }],
        keep_clear: vec![TeachRect {
            x: 0.0,
            y: 0.0,
            w: 720.0,
            h: 40.0,
        }],
    };
    assert_eq!(
        serde_json::to_value(&ev).unwrap(),
        serde_json::json!({"event":"teach_marks","data":{"marks":[
            {"kind":"steps","rect":{"x":10.0,"y":20.5,"w":30.0,"h":40.0},"text":"","n":2}
        ],"keep_clear":[{"x":0.0,"y":0.0,"w":720.0,"h":40.0}]}})
    );
    assert_eq!(serde_json::to_value(Surface::Teach).unwrap(), "teach");
    for ns in ALL_NAMESPACES {
        assert_eq!(
            allowed(Surface::Teach, ns),
            ns == Namespace::Surface,
            "{ns:?}"
        );
    }
    assert_eq!(pap_surface_name(Surface::Teach), None);
}

/// An alarm is stopped on its card or on the lock screen, and nowhere else:
/// not by the assistant's surfaces, and not by a page that shows outside text.
#[test]
fn only_the_ringing_card_and_the_lock_screen_answer_a_ring() {
    let answer =
        |how: &str| body(serde_json::json!({"call":"ringer_answer","args":{"id":7,"answer":how}}));
    let dismiss = body(serde_json::json!({"call":"ringer_dismiss","args":{"ids":[3,4]}}));
    for s in ALL_SURFACES {
        for (raw, call) in [
            (
                answer("stop"),
                Call::RingerAnswer {
                    id: 7,
                    answer: RingAnswer::Stop,
                },
            ),
            (
                answer("snooze"),
                Call::RingerAnswer {
                    id: 7,
                    answer: RingAnswer::Snooze,
                },
            ),
            (
                answer("add_minute"),
                Call::RingerAnswer {
                    id: 7,
                    answer: RingAnswer::AddMinute,
                },
            ),
            (dismiss.clone(), Call::RingerDismiss { ids: vec![3, 4] }),
        ] {
            let got = decode(s, &raw).map(|e| e.body);
            if matches!(s, Surface::Ringing | Surface::Lock) {
                assert_eq!(got, Ok(call), "{s:?}");
            } else {
                assert_eq!(
                    got,
                    Err(BridgeError::NotAllowed(Namespace::Ringer)),
                    "{s:?}"
                );
            }
        }
        for how in ["", "Stop", "snooze_30", "delete"] {
            assert_eq!(
                decode(s, &answer(how)),
                Err(BridgeError::Malformed),
                "{how:?}"
            );
        }
    }
    for bad in [
        serde_json::json!({"call":"ringer_answer","args":{"id":7}}),
        serde_json::json!({"call":"ringer_answer","args":{"id":-1,"answer":"stop"}}),
        serde_json::json!({"call":"ringer_answer","args":{"id":7,"answer":"stop","name":"x"}}),
        serde_json::json!({"call":"ringer_dismiss"}),
        serde_json::json!({"call":"ringer_dismiss","args":{"ids":["3"]}}),
    ] {
        assert_eq!(
            decode(Surface::Ringing, &body(bad.clone())),
            Err(BridgeError::Malformed),
            "{bad}"
        );
    }
}

#[test]
fn one_ok_carries_no_more_than_there_can_be() {
    let ok = |n: u32| {
        let ids: Vec<u32> = (0..n).collect();
        let raw = body(serde_json::json!({"call":"ringer_dismiss","args":{"ids":ids}}));
        decode(Surface::Ringing, &raw).map(|e| e.body)
    };
    let all = (0..120).collect();
    assert_eq!(ok(120), Ok(Call::RingerDismiss { ids: all }));
    assert_eq!(ok(121), Err(BridgeError::Malformed));
}

#[test]
fn the_ringing_event_has_the_documented_shape() {
    let view = RingingView {
        rings: vec![
            RingView {
                id: 1,
                kind: RingKind::Alarm,
                time: "7:00".into(),
                label: "Alarm".into(),
                name: Some("Wake up".into()),
                alarm: Some(4),
            },
            RingView {
                id: 2,
                kind: RingKind::Timer,
                time: "7:00".into(),
                label: "10 minute timer".into(),
                name: None,
                alarm: None,
            },
        ],
        missed: vec![MissedView {
            id: 3,
            text: "You missed the 6:30 alarm.".into(),
        }],
    };
    assert_eq!(
        serde_json::to_value(Event::Ringing(view)).unwrap(),
        serde_json::json!({"event":"ringing","data":{
            "rings":[
                {"id":1,"kind":"alarm","time":"7:00","label":"Alarm","name":"Wake up","alarm":4},
                {"id":2,"kind":"timer","time":"7:00","label":"10 minute timer","name":null,"alarm":null}],
            "missed":[{"id":3,"text":"You missed the 6:30 alarm."}]}})
    );
}
