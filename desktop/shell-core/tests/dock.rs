//! The dock's pure logic: which apps it shows, the cards it shows for
//! agentd's answers, and the guards that keep one approve per click and one
//! undo per change.

use pikko_bridge::{AgentCard, DEFAULT_APPROVE_LABEL, DockApp};
use pikko_ipc::{Response, StatusInfo, Where};
use pikko_shell_core::agent::{AgentDown, AgentSignal, UNREADABLE_REPLY};
use pikko_shell_core::appmatch::AppEntry;
use pikko_shell_core::dock::{
    ALREADY_ANSWERED, ALREADY_UNDONE, ChatAnswer, DEFAULT_PINNED, DOCK_HEIGHT, DOCK_HOT_STRIP,
    DockAgent, MAX_CARD_PICTURE, MAX_UNANSWERED, NO_ALWAYS, NOT_OFFERED, app_scope_name,
    canonical_pin, card_for, card_picture_ok, card_text, dock_apps,
};
use pikko_shell_core::shellctl::{self, Shell1, Verb};
use pikko_shell_core::toplevel::Toplevel;
use uuid::Uuid;

fn app(id: &str, name: &str) -> AppEntry {
    AppEntry {
        id: id.into(),
        name: name.into(),
        wm_class: None,
    }
}

fn window(id: u32, app_id: &str, title: &str) -> Toplevel {
    Toplevel {
        id,
        app_id: app_id.into(),
        title: title.into(),
        ..Toplevel::default()
    }
}

fn ids(v: &[DockApp]) -> Vec<Option<&str>> {
    v.iter().map(|a| a.desktop_id.as_deref()).collect()
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn status(safe_mode: Option<&str>) -> StatusInfo {
    StatusInfo {
        protocol: 2,
        version: "0.4.0".into(),
        device_only: true,
        cloud_configured: false,
        safe_mode: safe_mode.map(str::to_owned),
        locked: false,
        cloud_in_use: false,
        features: vec![],
        cap_usd_per_month: None,
        screen_session: false,
    }
}

// ------------------------------------------------------------- apps

#[test]
fn default_pins_are_the_briefed_list() {
    assert_eq!(
        DEFAULT_PINNED,
        [
            "org.pikkoos.Files.desktop",
            "org.pikkoos.Terminal.desktop",
            "firefox_firefox.desktop",
            "firefox.desktop",
            "org.pikkoos.Notes.desktop",
            "org.pikkoos.Office.desktop",
            "org.pikkoos.Calculator.desktop"
        ]
    );
    assert_eq!(DOCK_HEIGHT, 96);
}

#[test]
fn uninstalled_pins_are_skipped() {
    let apps = vec![
        app("firefox_firefox.desktop", "Firefox"),
        app("org.pikkoos.Files.desktop", "Files"),
        app("org.pikkoos.Terminal.desktop", "Terminal"),
        app("org.pikkoos.Notes.desktop", "Notes"),
    ];
    let launchable: Vec<String> = apps.iter().map(|a| a.id.clone()).collect();
    let pinned: Vec<String> = DEFAULT_PINNED.iter().map(|s| (*s).to_owned()).collect();
    let (pins, running) = dock_apps(&pinned, &apps, &launchable, &[]);
    assert_eq!(
        ids(&pins),
        [
            Some("org.pikkoos.Files.desktop"),
            Some("org.pikkoos.Terminal.desktop"),
            Some("firefox_firefox.desktop"),
            Some("org.pikkoos.Notes.desktop")
        ]
    );
    assert_eq!(pins[0].name, "Files");
    assert!(
        pins.iter()
            .all(|p| p.windows.is_empty() && p.active_window.is_none())
    );
    assert!(running.is_empty());
}

#[test]
fn hidden_entries_and_repeats_are_not_pinned() {
    let apps = vec![app("a.desktop", "A"), app("hidden.desktop", "Hidden")];
    let launchable = vec!["a.desktop".to_owned()];
    let pinned = vec![
        "a.desktop".to_owned(),
        "hidden.desktop".to_owned(),
        "a.desktop".to_owned(),
        "../../etc/passwd".to_owned(),
    ];
    let (pins, _) = dock_apps(&pinned, &apps, &launchable, &[]);
    assert_eq!(ids(&pins), [Some("a.desktop")]);
}

#[test]
fn running_windows_join_their_pinned_app_or_are_listed_after() {
    let apps = vec![
        app("firefox_firefox.desktop", "Firefox"),
        app("org.gnome.Nautilus.desktop", "Files"),
        app("org.gnome.TextEditor.desktop", "Text Editor"),
    ];
    let launchable: Vec<String> = apps.iter().map(|a| a.id.clone()).collect();
    let pinned = vec![
        "firefox_firefox.desktop".to_owned(),
        "org.gnome.Nautilus.desktop".to_owned(),
    ];
    let mut editor = window(5, "org.gnome.TextEditor", "notes.txt");
    editor.activated = true;
    let windows = vec![
        window(2, "firefox", "Plutos OS"),
        editor,
        window(7, "org.example.TestApp", "A window"),
        window(9, "firefox", "Second"),
    ];
    let (pins, running) = dock_apps(&pinned, &apps, &launchable, &windows);
    assert_eq!(pins[0].windows, [2, 9]);
    assert_eq!(pins[0].active_window, None);
    assert!(pins[1].windows.is_empty());
    assert_eq!(ids(&running), [Some("org.gnome.TextEditor.desktop"), None]);
    assert_eq!(running[0].name, "Text Editor");
    assert_eq!(running[0].windows, [5]);
    assert_eq!(running[0].active_window, Some(5));
    // No installed app: the app id's last part, never the title.
    assert_eq!(running[1].name, "TestApp");
    assert_eq!(running[1].windows, [7]);
    // Hover shows the real app id and title of each window.
    assert_eq!(
        pins[0].detail.as_deref(),
        Some("firefox · Plutos OS\nfirefox · Second")
    );
    assert_eq!(
        running[1].detail.as_deref(),
        Some("org.example.TestApp · A window")
    );
    assert_eq!(pins[1].detail, None);
}

#[test]
fn a_borrowed_name_still_shows_the_real_app_id_on_hover() {
    // "x.firefox" matches Firefox by its last part (Task 11's order); the
    // hover keeps it honest.
    let apps = vec![app("firefox.desktop", "Firefox")];
    let launchable = vec!["firefox.desktop".to_owned()];
    let windows = vec![window(3, "x.firefox", "Totally Firefox")];
    let (_, running) = dock_apps(&[], &apps, &launchable, &windows);
    assert_eq!(running[0].name, "Firefox");
    assert_eq!(
        running[0].detail.as_deref(),
        Some("x.firefox · Totally Firefox")
    );
}

#[test]
fn hostile_window_text_is_plain_and_short() {
    let windows = vec![window(
        1,
        "evil\u{202e}gpj.exe",
        &format!("<b>bold</b>\u{200f}{}", "த".repeat(400)),
    )];
    let (_, running) = dock_apps(&[], &[], &[], &windows);
    let detail = running[0].detail.as_deref().unwrap();
    assert!(
        !detail.contains('\u{202e}') && !detail.contains('\u{200f}'),
        "{detail:?}"
    );
    assert!(detail.contains("<b>bold</b>"), "kept as text: {detail:?}");
    assert!(detail.chars().count() <= 130, "{}", detail.chars().count());
    assert!(!running[0].name.contains('\u{202e}'));
}

#[test]
fn windows_without_an_app_id_still_show() {
    let (_, running) = dock_apps(&[], &[], &[], &[window(4, "", "Untitled")]);
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].name, "Window");
    assert_eq!(running[0].desktop_id, None);
    assert_eq!(running[0].detail.as_deref(), Some("Untitled"));
}

#[test]
fn matched_but_hidden_apps_cannot_be_launched_from_the_dock() {
    let apps = vec![app("helper.desktop", "Helper")];
    let windows = vec![window(1, "helper", "")];
    let (_, running) = dock_apps(&[], &apps, &[], &windows);
    assert_eq!(running[0].name, "Helper");
    assert_eq!(running[0].desktop_id, None);
}

#[test]
fn app_scopes_are_named_like_gnome_does() {
    // systemd's app-LAUNCHER-ID-N.scope: N is eight decimal digits, so the
    // compositor and the helper name the app (app-pikko-ID-RANDHEX would
    // name none).
    assert_eq!(
        app_scope_name("firefox_firefox.desktop", 0x1a2b),
        "app-pikko-firefox_firefox-00006699.scope"
    );
    assert_eq!(
        app_scope_name("org.gnome.Nautilus.desktop", 0xffff_ffff),
        "app-pikko-org.gnome.Nautilus-94967295.scope"
    );
    // "-" separates the parts, so it is escaped; so is anything odd.
    assert_eq!(
        app_scope_name("my-app@x.desktop", 1),
        "app-pikko-my\\x2dapp\\x40x-00000001.scope"
    );
    for rand in [0, 1, 99_999_999, 100_000_000, u32::MAX] {
        let name = app_scope_name("notes.desktop", rand);
        let n = name
            .strip_prefix("app-pikko-notes-")
            .and_then(|r| r.strip_suffix(".scope"))
            .unwrap();
        assert!(
            n.len() == 8 && n.bytes().all(|b| b.is_ascii_digit()),
            "{name}"
        );
    }
}

// ------------------------------------------------------------- cards

#[test]
fn answers_become_cards() {
    let done = Response::Done {
        message: "Made the text bigger.".into(),
        place: Some(Where::Device),
        change_id: Some(id(1)),
        result: None,
    };
    assert_eq!(
        card_for(Ok(done)),
        AgentCard::Done {
            message: "Made the text bigger.".into(),
            place: Some(Where::Device),
            change_id: Some(id(1)),
        }
    );
    let ask = Response::NeedsApproval {
        id: id(2),
        summary: "I'll free up 22 GB.".into(),
        details: vec![
            "Old installers (11.8 GB)".into(),
            "Browser cache (6.1 GB)".into(),
        ],
        not_run: vec!["Empty the bin".into()],
        approve_label: Some("Free up 22 GB".into()),
        place: Some(Where::Device),
    };
    assert_eq!(
        card_for(Ok(ask)),
        AgentCard::NeedsApproval {
            id: id(2),
            summary: "I'll free up 22 GB.".into(),
            details: vec![
                "Old installers (11.8 GB)".into(),
                "Browser cache (6.1 GB)".into()
            ],
            not_run: vec!["Empty the bin".into()],
            approve_label: "Free up 22 GB".into(),
            place: Some(Where::Device),
            always_label: None,
            decline_label: None,
            picture: None,
        }
    );
    assert_eq!(
        card_for(Ok(Response::Refused {
            message: "I can't do that.".into(),
            place: None
        })),
        AgentCard::Refused {
            message: "I can't do that.".into()
        }
    );
    assert_eq!(
        card_for(Ok(Response::Error {
            message: "That request ran out of time, so nothing was changed. Please ask again."
                .into()
        })),
        AgentCard::Error {
            message: "That request ran out of time, so nothing was changed. Please ask again."
                .into()
        }
    );
    // agentd went away (crashed, restarted mid-ask): Start it.
    assert_eq!(
        card_for(Err(AgentDown)),
        AgentCard::AssistantOff { safe_mode: None }
    );
    // Not an answer to an ask.
    for r in [
        Response::History(vec![]),
        Response::Working { place: None },
        Response::CloudUse { active: true },
    ] {
        assert_eq!(
            card_for(Ok(r)),
            AgentCard::Error {
                message: UNREADABLE_REPLY.into()
            }
        );
    }
}

#[test]
fn approval_label_is_plain_with_a_default() {
    let card = |label: Option<&str>| {
        card_for(Ok(Response::NeedsApproval {
            id: id(1),
            summary: "s".into(),
            details: vec![],
            not_run: vec![],
            approve_label: label.map(str::to_owned),
            place: None,
        }))
    };
    let label = |c: AgentCard| match c {
        AgentCard::NeedsApproval { approve_label, .. } => approve_label,
        other => panic!("{other:?}"),
    };
    assert_eq!(label(card(None)), DEFAULT_APPROVE_LABEL);
    assert_eq!(label(card(Some("  \u{202e} "))), DEFAULT_APPROVE_LABEL);
    assert_eq!(label(card(Some("Free\u{202e} up"))), "Free up");
    assert!(label(card(Some(&"x".repeat(500)))).chars().count() <= 60);
}

/// agentd's lists are shown exactly: every item, in order, as text.
#[test]
fn approval_lists_are_exact_and_plain() {
    let details: Vec<String> = (0..120).map(|i| format!("<img src=x> item {i}")).collect();
    let c = card_for(Ok(Response::NeedsApproval {
        id: id(1),
        summary: "Clean up".into(),
        details: details.clone(),
        not_run: vec!["a\u{2067}b".into()],
        approve_label: None,
        place: None,
    }));
    let AgentCard::NeedsApproval {
        details: shown,
        not_run,
        ..
    } = c
    else {
        panic!()
    };
    assert_eq!(shown, details);
    assert_eq!(not_run, ["ab"]);
}

#[test]
fn card_text_keeps_lines_and_cuts_by_grapheme() {
    assert_eq!(card_text("one\ntwo\u{0007}", 100), "one\ntwo");
    assert_eq!(card_text("\u{202e}a\r\nb ", 100), "a\nb");
    // Tamil: "கொ" is one grapheme (two code points); never split.
    let t = "கொ".repeat(10);
    let cut = card_text(&t, 4);
    assert_eq!(cut, "கொகொகொ…");
}

// ------------------------------------------------------------- guards

fn approval(n: u128) -> Response {
    Response::NeedsApproval {
        id: id(n),
        summary: "Clean up".into(),
        details: vec!["a".into()],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Device),
    }
}

fn done(change: Option<u128>) -> Result<Response, AgentDown> {
    Ok(Response::Done {
        message: "Done".into(),
        place: None,
        change_id: change.map(id),
        result: None,
    })
}

/// An agent whose ask came back with approval `n` on the dock.
fn offered(n: u128) -> DockAgent {
    let mut agent = DockAgent::new();
    let seq = agent.begin();
    assert!(agent.finish(seq, Ok(approval(n))).is_some());
    agent
}

/// Review focus 3: a double-click on Approve (or Enter twice) sends one
/// approve, and nothing after it answers the same card again.
#[test]
fn approve_double_click_sends_one_request() {
    let mut agent = offered(7);
    assert!(agent.approve(id(7)).is_ok());
    assert_eq!(agent.approve(id(7)), Err(ALREADY_ANSWERED));
    assert_eq!(agent.approve(id(7)), Err(ALREADY_ANSWERED));
    // Not now after Approve: still the same question.
    assert_eq!(agent.decline(id(7)), Err(ALREADY_ANSWERED));
}

/// Only approvals the host put on the dock may be answered from it.
#[test]
fn only_offered_approvals_can_be_answered() {
    let mut agent = DockAgent::new();
    assert_eq!(agent.approve(id(9)), Err(NOT_OFFERED));
    assert_eq!(agent.decline(id(9)), Err(NOT_OFFERED));
    let mut agent = offered(1);
    assert_eq!(agent.approve(id(2)), Err(NOT_OFFERED));
    assert!(agent.decline(id(1)).is_ok());
    // A pushed approval is offered too.
    agent.on_signal(&AgentSignal::Event(approval(3)));
    assert!(agent.approve(id(3)).is_ok());
    // An approval that came back from an approve is offered as well.
    agent.settle(Ok(approval(4)));
    assert!(agent.approve(id(4)).is_ok());
}

#[test]
fn undo_twice_sends_one_request() {
    let mut agent = DockAgent::new();
    assert!(agent.undo(id(1)).is_ok());
    assert_eq!(agent.undo(id(1)), Err(ALREADY_UNDONE));
}

/// P4: an old agentd can only undo its latest change, so the shell says
/// whether the card's change is still the latest one reported.
#[test]
fn card_is_latest_follows_reported_changes() {
    let mut agent = DockAgent::new();
    let seq = agent.begin();
    agent.finish(seq, done(Some(1)));
    assert!(agent.undo(id(1)).unwrap());

    let mut agent = DockAgent::new();
    let seq = agent.begin();
    agent.finish(seq, done(Some(1)));
    // Something else changed since (another client, or `pikko`).
    agent.on_signal(&AgentSignal::Event(Response::Changed {
        change_id: Some(id(2)),
        summary: "Moved a file".into(),
    }));
    assert!(!agent.undo(id(1)).unwrap());

    // An approve's answer counts too.
    let mut agent = offered(5);
    agent.approve(id(5)).unwrap();
    agent.settle(done(Some(3)));
    assert!(agent.undo(id(3)).unwrap());
}

#[test]
fn late_answers_never_replace_a_newer_ask() {
    let mut agent = DockAgent::new();
    let first = agent.begin();
    assert!(agent.show_working(first));
    let second = agent.begin();
    assert!(!agent.show_working(first));
    assert_eq!(agent.finish(first, done(None)), None);
    assert!(agent.finish(second, done(None)).is_some());
    // A Working line that arrives after the answer is not shown.
    assert!(!agent.show_working(second));
}

/// I2: a pushed approval is not an ask: the user's own answer still shows,
/// whichever comes first.
#[test]
fn a_pushed_approval_never_drops_the_users_answer() {
    // Pushed while the ask is out.
    let mut agent = DockAgent::new();
    let seq = agent.begin();
    let pushed = agent.on_signal(&AgentSignal::Event(approval(3)));
    assert!(matches!(pushed, Some(AgentCard::NeedsApproval { .. })));
    assert!(agent.show_working(seq));
    assert!(matches!(
        agent.finish(seq, done(Some(1))),
        Some(AgentCard::Done {
            change_id: Some(_),
            ..
        })
    ));
    // Pushed after the answer: both stand.
    let mut agent = DockAgent::new();
    let seq = agent.begin();
    assert!(agent.finish(seq, Ok(approval(1))).is_some());
    assert!(agent.on_signal(&AgentSignal::Event(approval(2))).is_some());
    assert!(agent.approve(id(1)).is_ok());
    assert!(agent.approve(id(2)).is_ok());
}

/// I2: declining (Not now, or Esc) another card never drops the answer to
/// the user's ask, before or after it.
#[test]
fn a_decline_never_drops_the_users_answer() {
    let mut agent = DockAgent::new();
    agent.on_signal(&AgentSignal::Event(approval(3)));
    let seq = agent.begin();
    assert!(agent.decline(id(3)).is_ok());
    assert!(agent.show_working(seq));
    assert!(agent.finish(seq, done(Some(1))).is_some());

    let mut agent = DockAgent::new();
    agent.on_signal(&AgentSignal::Event(approval(3)));
    assert!(agent.decline(id(3)).is_ok());
    let seq = agent.begin();
    assert!(agent.finish(seq, done(Some(1))).is_some());
}

/// An approve's or an undo's answer is the answer to the card clicked; it
/// never stops the user's ask from showing.
#[test]
fn approve_and_undo_answers_never_drop_an_ask() {
    let mut agent = offered(4);
    let seq = agent.begin();
    agent.approve(id(4)).unwrap();
    assert!(matches!(
        agent.settle(done(Some(2))),
        AgentCard::Done { .. }
    ));
    agent.undo(id(2)).unwrap();
    assert!(matches!(
        agent.settle(Err(AgentDown)),
        AgentCard::AssistantOff { .. }
    ));
    assert!(agent.finish(seq, done(None)).is_some());
}

/// A stale ask's answer is never shown, so its question is never on the
/// dock either.
#[test]
fn a_stale_asks_approval_is_not_offered() {
    let mut agent = DockAgent::new();
    let old = agent.begin();
    let new = agent.begin();
    assert_eq!(agent.finish(old, Ok(approval(8))), None);
    assert_eq!(agent.approve(id(8)), Err(NOT_OFFERED));
    // Its change still counts as the latest, though.
    assert_eq!(agent.finish(old, done(Some(5))), None);
    assert!(agent.finish(new, done(None)).is_some());
    assert!(agent.undo(id(5)).unwrap());
}

#[test]
fn pushed_approvals_show_as_cards() {
    let mut agent = DockAgent::new();
    let card = agent.on_signal(&AgentSignal::Event(Response::NeedsApproval {
        id: id(3),
        summary: "Open Settings and turn on Bluetooth".into(),
        details: vec!["Click Bluetooth".into()],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Device),
    }));
    assert!(matches!(
        card,
        Some(AgentCard::NeedsApproval { id: i, .. }) if i == id(3)
    ));
    // Answered once, like any other approval card.
    assert!(agent.approve(id(3)).is_ok());
    assert_eq!(agent.approve(id(3)), Err(ALREADY_ANSWERED));
}

#[test]
fn safe_mode_and_old_assistant_are_said_once() {
    let mut agent = DockAgent::new();
    assert_eq!(agent.on_signal(&AgentSignal::Up(status(None))), None);
    let msg = "I found a problem with your settings, so I'm asking before everything until you check them.";
    assert_eq!(
        agent.on_signal(&AgentSignal::Up(status(Some(msg)))),
        Some(AgentCard::AssistantOff {
            safe_mode: Some(msg.into())
        })
    );
    assert_eq!(agent.on_signal(&AgentSignal::Up(status(Some(msg)))), None);
    assert_eq!(agent.on_signal(&AgentSignal::Down), None);
    assert_eq!(
        agent.on_signal(&AgentSignal::TooOld),
        Some(AgentCard::AssistantTooOld)
    );
    assert_eq!(agent.on_signal(&AgentSignal::TooOld), None);
    // None of these is an ask: an ask out now still shows its answer.
    let seq = agent.begin();
    agent.on_signal(&AgentSignal::Up(status(None)));
    agent.on_signal(&AgentSignal::Up(status(Some(msg))));
    assert!(agent.finish(seq, done(None)).is_some());
}

// ------------------------------------------------------------- Shell1

/// `pikko-shellctl <verb>`: each verb is one `Shell1` call with fixed
/// arguments (the volume and brightness keys a fixed step of 5%); nothing
/// free-form reaches the shell.
#[test]
fn shellctl_verbs_are_fixed_shell1_calls() {
    assert_eq!(shellctl::INTERFACE, "org.pikkoos.Shell1");
    assert_eq!(shellctl::PATH, "/org/pikkoos/Shell1");
    assert_eq!(shellctl::BUS_NAME, "org.pikkoos.Shell");
    let methods: Vec<&str> = shellctl::XML
        .split("<method name=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "FocusAskBar",
            "ToggleControlCentre",
            "ToggleNotifications",
            "VolumeStep",
            "BrightnessStep",
            "MuteToggle",
            "ToggleCommandBar",
            "FocusMenuBar",
            "FocusDock",
            "OpenHome",
            "Screenshot",
            "Lock",
            "CloseTopSurface",
            "LogOut",
            "FocusDesktop",
            "FocusCard",
            "OpenSettings",
            "ForceQuit",
            "ForceQuitApp",
            "LaunchApp",
            "ShowApproval",
            "SetPresenting",
            "ToggleOverview",
            "ScreenshotBar",
            "CannedAsk",
            "Heads",
            "ReapplyDisplays",
            "SetRights",
            "SharePickerOpen"
        ]
    );
    // The two step methods take one i32 each; ShowApproval a strict, size-capped JSON
    // payload, SetPresenting a bool, CannedAsk a kind from a closed set, Heads returns
    // one string, SetRights (pikko-app only) an app id and a byte, SharePickerOpen
    // a bool (the screen-share card opened or closed), and ForceQuitApp and
    // LaunchApp an app id.
    // The rest take nothing.
    assert_eq!(shellctl::XML.matches("<arg ").count(), 11);
    assert_eq!(shellctl::FORCE_QUIT_APP, "ForceQuitApp");
    assert_eq!(shellctl::LAUNCH_APP, "LaunchApp");
    assert_eq!(shellctl::SHARE_PICKER_OPEN, "SharePickerOpen");
    assert_eq!(
        shellctl::XML
            .matches(r#"<arg name="step" type="i" direction="in"/>"#)
            .count(),
        2
    );
    let table = [
        (Verb::FocusAskBar, "focus-ask-bar", Shell1::FocusAskBar),
        (
            Verb::ToggleControlCentre,
            "toggle-control-centre",
            Shell1::ToggleControlCentre,
        ),
        (
            Verb::ToggleNotifications,
            "toggle-notifications",
            Shell1::ToggleNotifications,
        ),
        (Verb::VolumeUp, "volume-up", Shell1::VolumeStep(5)),
        (Verb::VolumeDown, "volume-down", Shell1::VolumeStep(-5)),
        (Verb::MuteToggle, "mute-toggle", Shell1::MuteToggle),
        (
            Verb::BrightnessUp,
            "brightness-up",
            Shell1::BrightnessStep(5),
        ),
        (
            Verb::BrightnessDown,
            "brightness-down",
            Shell1::BrightnessStep(-5),
        ),
        (
            Verb::ToggleCommandBar,
            "toggle-command-bar",
            Shell1::ToggleCommandBar,
        ),
        // Task 23: Super+M, Super+D, Super+E, Print, Super+L, and Esc's
        // method (no global key: each surface handles Esc itself).
        (Verb::FocusMenuBar, "focus-menu-bar", Shell1::FocusMenuBar),
        (Verb::FocusDock, "focus-dock", Shell1::FocusDock),
        (Verb::OpenHome, "open-home", Shell1::OpenHome),
        (Verb::Screenshot, "screenshot", Shell1::Screenshot),
        (Verb::Lock, "lock", Shell1::Lock),
        (
            Verb::CloseTopSurface,
            "close-top-surface",
            Shell1::CloseTopSurface,
        ),
        // Task 29: labwc's root menu's Log out goes through the shell's
        // Log out (apps asked to close, the still-open dialog).
        (Verb::LogOut, "log-out", Shell1::LogOut),
        // Task 31: Super+Shift+D, the keyboard's way into the desktop icons.
        (Verb::FocusDesktop, "focus-desktop", Shell1::FocusDesktop),
        // Fix round 1: Super+P, the keyboard's way into the first-plug card.
        (Verb::FocusCard, "focus-card", Shell1::FocusCard),
        // Task 30: Super+Tab, the overview.
        (
            Verb::ToggleOverview,
            "toggle-overview",
            Shell1::ToggleOverview,
        ),
        // Task 32: Shift+Print, the screenshot bar.
        (Verb::ScreenshotBar, "screenshot-bar", Shell1::ScreenshotBar),
        // Ctrl+Comma, Ctrl+Alt+Esc: Settings, and the Force quit dialog.
        (Verb::OpenSettings, "open-settings", Shell1::OpenSettings),
        (Verb::ForceQuit, "force-quit", Shell1::ForceQuit),
    ];
    assert_eq!(Verb::ALL.len(), table.len());
    for (verb, name, call) in table {
        assert_eq!(verb.name(), name);
        assert_eq!(verb.call(), call);
        assert_eq!(Verb::from_name(name), Some(verb));
        assert!(methods.contains(&call.method()), "{call:?}");
        // What the shell receives decodes back to the same call.
        assert_eq!(Shell1::from_call(call.method(), call.step()), Some(call));
    }
    // Called by other Pikko programs (agentd's approvals, presenting mode, canned asks, the
    // display tools, Settings' rights for apps, the screen-share card), never by a
    // `pikko-shellctl` verb.
    let not_verbs = [
        "ForceQuitApp",
        "LaunchApp",
        "ShowApproval",
        "SetPresenting",
        "CannedAsk",
        "Heads",
        "ReapplyDisplays",
        "SetRights",
        "SharePickerOpen",
    ];
    for m in methods.iter().filter(|m| !not_verbs.contains(m)) {
        assert!(
            Verb::ALL.iter().any(|v| v.call().method() == *m),
            "no verb calls {m}"
        );
    }
    assert_eq!(Verb::from_name("rm -rf"), None);
    assert_eq!(Verb::from_name("FocusAskBar"), None);
    assert_eq!(Verb::from_name("volume-step"), None);
    // Ctrl+Alt+T's `open-terminal` is pikko-shellctl's own (ruling P13: it
    // works with the shell down), never a Shell1 call.
    assert_eq!(Verb::from_name(shellctl::OPEN_TERMINAL), None);
    assert!(!methods.contains(&"OpenTerminal"));
    assert_eq!(Verb::from_name("unlock"), None);
    // The shell side: a step is bounded, and must be there for the step
    // methods and absent for the others.
    assert_eq!(
        Shell1::from_call("VolumeStep", Some(1000)),
        Some(Shell1::VolumeStep(100))
    );
    assert_eq!(
        Shell1::from_call("BrightnessStep", Some(i32::MIN)),
        Some(Shell1::BrightnessStep(-100))
    );
    assert_eq!(Shell1::from_call("VolumeStep", None), None);
    assert_eq!(Shell1::from_call("MuteToggle", Some(5)), None);
    assert_eq!(Shell1::from_call("Lock", Some(1)), None);
    assert_eq!(Shell1::from_call("Screenshot", Some(1)), None);
    assert_eq!(Shell1::from_call("Exec", None), None);
}

fn needs(n: u128) -> Response {
    Response::NeedsApproval {
        id: id(n),
        summary: format!("approval {n}"),
        details: vec![],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Device),
    }
}

/// Task 22 review I1: an approval asked for in the command bar's AI chat
/// goes to the dock's queue (never in front of, nor in place of, the
/// dock's own card), and never touches the dock's own asks: an ask in
/// flight on the dock still shows its answer, and an answer older than it
/// still never does.
#[test]
fn a_chat_approval_is_queued_and_never_touches_the_dock_asks() {
    let mut d = DockAgent::new();
    // The dock's ask is in flight when the chat's approval comes.
    let seq = d.begin();
    let ChatAnswer { reply, queue } = d.chat(Ok(needs(1)));
    assert!(matches!(reply, AgentCard::NeedsApproval { id: i, .. } if i == id(1)));
    assert!(
        matches!(queue, Some(AgentCard::NeedsApproval { id: i, .. }) if i == id(1)),
        "queued on the dock"
    );
    assert!(d.show_working(seq), "the dock's ask is still the newest");
    // Its answer still shows, in front, and the chat's approval stays
    // answerable from the dock (it was offered there).
    assert!(d.finish(seq, done(Some(7))).is_some());
    assert_eq!(d.approve(id(1)), Ok(()));

    // The other way round: the dock shows its own approval and a change
    // that can be undone; the chat's answers never replace them.
    let mut d = DockAgent::new();
    let seq = d.begin();
    assert!(d.finish(seq, Ok(needs(2))).is_some());
    let ChatAnswer { queue, .. } = d.chat(Ok(needs(3)));
    assert!(queue.is_some(), "queued behind the dock's approval");
    // A plain answer stays in the chat: nothing goes to the dock.
    let ChatAnswer { reply, queue } = d.chat(done(Some(8)));
    assert!(matches!(reply, AgentCard::Done { .. }));
    assert_eq!(queue, None);
    // Both approvals answerable, once each.
    assert_eq!(d.approve(id(2)), Ok(()));
    assert_eq!(d.approve(id(3)), Ok(()));
    assert_eq!(d.approve(id(3)), Err(ALREADY_ANSWERED));
    // The chat's change is the latest one reported (P4 undo).
    assert_eq!(d.undo(id(8)), Ok(true));
    // An older dock ask's answer still never shows after a chat answer.
    let old = d.begin();
    let newer = d.begin();
    let _ = d.chat(done(None));
    assert!(d.finish(old, done(None)).is_none());
    assert!(d.finish(newer, done(None)).is_some());
    // agentd down: the chat says so; nothing goes to the dock.
    let ChatAnswer { reply, queue } = d.chat(Err(AgentDown));
    assert!(matches!(reply, AgentCard::AssistantOff { .. }));
    assert_eq!(queue, None);
}

/// What [`DockAgent::replay`] gives a new dock page: where each card goes
/// (`own` in front, `pushed` or `queued` behind it) and its approval id.
fn replayed(d: &DockAgent) -> Vec<(&'static str, u128)> {
    d.replay()
        .into_iter()
        .map(|ev| {
            let (place, card) = match ev {
                pikko_bridge::Event::AgentCard(c) => ("own", c),
                pikko_bridge::Event::AgentCardPushed(c) => ("pushed", c),
                pikko_bridge::Event::AgentCardQueued(c) => ("queued", c),
                other => panic!("not a card: {other:?}"),
            };
            match card {
                AgentCard::NeedsApproval { id, .. } => (place, id.as_u128()),
                other => panic!("not an approval: {other:?}"),
            }
        })
        .collect()
}

/// Final review I2: a dock page made again (the main display changed, a
/// screen was plugged in, the web process died), or not ready yet when a
/// card came, is given every approval still waiting for an answer, in the
/// order they came and each in its place; answered ones never come back.
#[test]
fn unanswered_approvals_are_replayed_to_a_new_dock_page() {
    let mut d = DockAgent::new();
    assert!(d.replay().is_empty());
    let seq = d.begin();
    assert!(d.finish(seq, Ok(approval(1))).is_some());
    assert!(d.on_signal(&AgentSignal::Event(approval(2))).is_some());
    assert!(d.chat(Ok(approval(3))).queue.is_some());
    assert!(d.chat(Ok(approval(4))).queue.is_some());
    let all = [("own", 1), ("pushed", 2), ("queued", 3), ("queued", 4)];
    assert_eq!(replayed(&d), all);
    assert_eq!(replayed(&d), all, "replaying gives nothing away");
    // Answered (either way): gone for good.
    d.decline(id(3)).unwrap();
    d.approve(id(1)).unwrap();
    assert_eq!(replayed(&d), [("pushed", 2), ("queued", 4)]);
    // An approve's answer that asks again is shown where that card was.
    d.approve(id(2)).unwrap();
    d.settle_answer(id(2), Ok(approval(5)));
    assert_eq!(replayed(&d), [("queued", 4), ("pushed", 5)]);
    // agentd pushing the same question again shows it once.
    d.on_signal(&AgentSignal::Event(approval(5)));
    assert_eq!(replayed(&d), [("queued", 4), ("pushed", 5)]);
    // A new ask on the dock replaces the card in front ("Thinking…"), so
    // the approval that was there is no longer shown; its answer's is.
    let seq = d.begin();
    assert!(d.finish(seq, Ok(approval(6))).is_some());
    let seq = d.begin();
    assert_eq!(replayed(&d), [("queued", 4), ("pushed", 5)]);
    assert!(d.finish(seq, Ok(approval(7))).is_some());
    assert_eq!(replayed(&d), [("own", 7), ("queued", 4), ("pushed", 5)]);
    // Cards that ask nothing are never given again.
    assert!(d.on_signal(&AgentSignal::TooOld).is_some());
    let _ = d.chat(done(Some(9)));
    assert_eq!(replayed(&d), [("own", 7), ("queued", 4), ("pushed", 5)]);
    // At most MAX_UNANSWERED, the oldest going first.
    for n in 100..(100 + MAX_UNANSWERED as u128 + 3) {
        d.on_signal(&AgentSignal::Event(approval(n)));
    }
    let r = replayed(&d);
    assert_eq!(r.len(), MAX_UNANSWERED);
    assert_eq!(
        r.last(),
        Some(&("pushed", 100 + MAX_UNANSWERED as u128 + 2))
    );
    assert!(!r.contains(&("queued", 4)), "the oldest went first");
}

#[test]
fn a_dock_that_hides_reserves_nothing() {
    use pikko_shell_core::dock::{page_query, reserved_height, resting_input_height};
    assert_eq!(reserved_height(false), DOCK_HEIGHT);
    assert_eq!(reserved_height(true), 0);
    // The hot strip is thin but never so thin it can't be hit.
    assert!((2..=4).contains(&DOCK_HOT_STRIP));
    assert_eq!(resting_input_height(false), DOCK_HEIGHT);
    assert_eq!(resting_input_height(true), DOCK_HOT_STRIP);
    assert_eq!(page_query("?output=DP-1", false), "?output=DP-1");
    assert_eq!(page_query("?output=DP-1", true), "?output=DP-1&autohide=1");
    assert_eq!(page_query("", true), "?autohide=1");
    assert_eq!(page_query("", false), "");
}

#[test]
fn a_pinned_docs_sheets_or_slides_is_the_one_office_pin() {
    let apps = vec![
        app("org.pikkoos.Files.desktop", "Files"),
        app("org.pikkoos.Office.desktop", "Office"),
        app("org.pikkoos.Docs.desktop", "Docs"),
        app("org.pikkoos.Sheets.desktop", "Sheets"),
    ];
    let launchable: Vec<String> = apps.iter().map(|a| a.id.clone()).collect();
    // Pins from before Office: the three old apps, in a person's own order.
    let pinned: Vec<String> = [
        "org.pikkoos.Docs.desktop",
        "org.pikkoos.Files.desktop",
        "org.pikkoos.Sheets.desktop",
        "org.pikkoos.Slides.desktop",
        "org.pikkoos.Office.desktop",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let (pins, _) = dock_apps(&pinned, &apps, &launchable, &[]);
    assert_eq!(
        ids(&pins),
        [
            Some("org.pikkoos.Office.desktop"),
            Some("org.pikkoos.Files.desktop")
        ]
    );
    assert_eq!(pins[0].name, "Office");
    assert_eq!(
        canonical_pin("org.pikkoos.Slides.desktop"),
        "org.pikkoos.Office.desktop"
    );
    assert_eq!(
        canonical_pin("org.pikkoos.Notes.desktop"),
        "org.pikkoos.Notes.desktop"
    );
}

#[test]
fn the_default_pins_agree_everywhere_and_name_the_one_office_app() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // The schema's default is the code's default.
    let schema =
        std::fs::read_to_string(root.join("session/data/schemas/org.pikkoos.shell.gschema.xml"))
            .unwrap();
    let list = DEFAULT_PINNED
        .iter()
        .map(|id| format!("'{id}'"))
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        schema.contains(&format!("<default>[{list}]</default>")),
        "the schema's pinned-apps default is not DEFAULT_PINNED"
    );
    // The live image's own list is the same, with the installer first.
    let live = std::fs::read_to_string(root.join("../os/live/dconf/pikko.d/00-live")).unwrap();
    assert!(
        live.contains(&format!("pinned-apps=['pikko-install.desktop', {list}]")),
        "the live pins are not DEFAULT_PINNED after the installer"
    );
    // Office is pinned, the three old apps are not, and every Pikko pin is a
    // desktop entry the apps package ships and the Apps grid can show.
    assert!(DEFAULT_PINNED.contains(&"org.pikkoos.Office.desktop"));
    for id in DEFAULT_PINNED {
        assert!(!pikko_shell_core::dock::OFFICE_ALIASES.contains(&id));
        if id.starts_with("org.pikkoos.") {
            let entry = std::fs::read_to_string(root.join("apps/data").join(id))
                .unwrap_or_else(|_| panic!("{id} is not shipped by pikko-apps"));
            assert!(
                !entry.contains("NoDisplay=true"),
                "{id} is hidden from the grid"
            );
        }
    }
    // Pinning, in either name, is one pin.
    assert_eq!(
        canonical_pin("org.pikkoos.Docs.desktop"),
        "org.pikkoos.Office.desktop"
    );
}

/// Task 24: an app's first-use question takes a kept "Always" and says
/// "No"; agentd says which questions do with `PapAsk`, just before. No
/// other question can be answered Always from the dock.
#[test]
fn first_use_question_takes_always_only_when_offered() {
    let mut agent = DockAgent::default();
    let ask = |n: u128| Response::NeedsApproval {
        id: id(n),
        summary: "Let Plutos see and use Mail?".into(),
        details: vec![],
        not_run: vec![],
        approve_label: Some("This time".into()),
        place: None,
    };
    let offer = AgentSignal::Event(Response::PapAsk {
        id: id(7),
        always_label: "Always".into(),
        decline_label: "No".into(),
    });
    assert_eq!(agent.on_signal(&offer), None);
    match agent.on_signal(&AgentSignal::Event(ask(7))) {
        Some(AgentCard::NeedsApproval {
            approve_label,
            always_label,
            decline_label,
            ..
        }) => {
            assert_eq!(approve_label, "This time");
            assert_eq!(always_label.as_deref(), Some("Always"));
            assert_eq!(decline_label.as_deref(), Some("No"));
        }
        other => panic!("{other:?}"),
    }
    // A question agentd didn't offer it for.
    match agent.on_signal(&AgentSignal::Event(ask(8))) {
        Some(AgentCard::NeedsApproval {
            always_label: None,
            decline_label: None,
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(agent.approve_always(id(8)), Err(NO_ALWAYS));
    assert_eq!(agent.approve_always(id(7)), Ok(()));
    assert_eq!(agent.approve_always(id(7)), Err(ALREADY_ANSWERED));
    assert_eq!(agent.approve(id(7)), Err(ALREADY_ANSWERED));
}

/// Task 36: a risky screen step's question shows what it would press. The
/// picture comes from agentd just before its question (`QuestionPicture`),
/// rides on that question's card only, and survives a dock made again.
#[test]
fn a_card_picture_rides_on_its_own_question() {
    let mut agent = DockAgent::default();
    let ask = |n: u128| Response::NeedsApproval {
        id: id(n),
        summary: "Send now on \"Save\"".into(),
        details: vec![],
        not_run: vec![],
        approve_label: Some("Click".into()),
        place: Some(Where::Cloud),
    };
    let png = "iVBORw0KGgoAAAANSUhEUg+/=".to_owned();
    let pic = AgentSignal::Event(Response::QuestionPicture {
        id: id(7),
        png_base64: png.clone(),
    });
    assert_eq!(agent.on_signal(&pic), None, "no card of its own");
    match agent.on_signal(&AgentSignal::Event(ask(7))) {
        Some(AgentCard::NeedsApproval { picture, .. }) => {
            assert_eq!(picture.as_deref(), Some(png.as_str()));
        }
        other => panic!("{other:?}"),
    }
    // Another question has none.
    match agent.on_signal(&AgentSignal::Event(ask(8))) {
        Some(AgentCard::NeedsApproval { picture: None, .. }) => {}
        other => panic!("{other:?}"),
    }
    // A dock page made again gets it again.
    let again = agent.replay();
    assert!(
        again.iter().any(|e| matches!(e,
            pikko_bridge::Event::AgentCardPushed(AgentCard::NeedsApproval { id: i, picture: Some(p), .. })
                if *i == id(7) && *p == png)),
        "{again:?}"
    );
    // Anything but base64 text, or too long, is left out.
    for bad in [
        "<img src=x onerror=alert(1)>".to_owned(),
        "data:image/png;base64,AAAA".to_owned(),
        String::new(),
        "A".repeat(MAX_CARD_PICTURE + 1),
    ] {
        let mut agent = DockAgent::default();
        agent.on_signal(&AgentSignal::Event(Response::QuestionPicture {
            id: id(9),
            png_base64: bad.clone(),
        }));
        match agent.on_signal(&AgentSignal::Event(ask(9))) {
            Some(AgentCard::NeedsApproval { picture: None, .. }) => {}
            other => panic!("{bad:.40}: {other:?}"),
        }
    }
    assert!(card_picture_ok(&"A".repeat(MAX_CARD_PICTURE)));
}

/// Task 36: the picture is kept only until its question closes, answered
/// anywhere, expired or ended with its session. From then it is never
/// shown again, nor handed to a dock made again.
#[test]
fn a_closed_question_drops_its_picture() {
    let mut agent = DockAgent::default();
    let ask = |n: u128| Response::NeedsApproval {
        id: id(n),
        summary: "Send now on \"Save\"".into(),
        details: vec!["Check the screen on your computer before you approve.".into()],
        not_run: vec![],
        approve_label: Some("Click".into()),
        place: Some(Where::Cloud),
    };
    let pic = |n: u128| {
        AgentSignal::Event(Response::QuestionPicture {
            id: id(n),
            png_base64: "iVBORw0KGgo=".into(),
        })
    };
    let closed = |n: u128, how| AgentSignal::Event(Response::QuestionClosed { id: id(n), how });
    for how in [
        pikko_ipc::Settled::Approved,
        pikko_ipc::Settled::Declined,
        pikko_ipc::Settled::Expired,
    ] {
        agent.on_signal(&pic(7));
        let shown = agent.on_signal(&AgentSignal::Event(ask(7)));
        assert!(
            matches!(
                &shown,
                Some(AgentCard::NeedsApproval {
                    picture: Some(_),
                    ..
                })
            ),
            "{shown:?}"
        );
        assert_eq!(agent.on_signal(&closed(7, how)), None);
        assert!(
            !agent.replay().iter().any(|e| matches!(
                e,
                pikko_bridge::Event::AgentCardPushed(AgentCard::NeedsApproval {
                    picture: Some(_),
                    ..
                })
            )),
            "{how:?}: no picture handed again"
        );
        assert!(
            !agent.replay().iter().any(|e| matches!(e,
                pikko_bridge::Event::AgentCardPushed(AgentCard::NeedsApproval { id: i, .. }) if *i == id(7))),
            "{how:?}: nor its card"
        );
    }
    // A picture whose question closed before it reached the dock goes too.
    agent.on_signal(&pic(9));
    agent.on_signal(&closed(9, pikko_ipc::Settled::Expired));
    match agent.on_signal(&AgentSignal::Event(ask(9))) {
        Some(AgentCard::NeedsApproval {
            picture: None,
            details,
            ..
        }) => {
            // Without its picture the card still says to check the screen.
            assert_eq!(
                details,
                ["Check the screen on your computer before you approve."]
            );
        }
        other => panic!("{other:?}"),
    }
}
