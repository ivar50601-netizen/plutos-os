use pikko_agent::computer::*;
use serde_json::json;

fn el(role: &str, name: &str) -> Element {
    Element {
        id: ElementId("e1".into()),
        role: role.into(),
        name: name.into(),
        frame: Rect {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 20.0,
        },
        secure: false,
        enabled: true,
        app_bundle: "com.apple.mail".into(),
        window_title: "Inbox".into(),
        default_button: false,
        default_button_unknown: false,
    }
}

fn screens() -> Vec<Rect> {
    vec![Rect {
        x: 0.0,
        y: 0.0,
        width: 1440.0,
        height: 900.0,
    }]
}

fn click(id: &str) -> ComputerAction {
    ComputerAction::Click {
        target: Target::Element(ElementId(id.into())),
        button: Button::Left,
        count: 1,
    }
}

fn judge_click(e: &Element) -> Verdict {
    judge(
        &click("e1"),
        Some(e),
        None,
        &screens(),
        &NeverShow::default(),
    )
}

#[test]
fn click_send_button_asks_first() {
    assert!(matches!(
        judge_click(&el("AXButton", "Send")),
        Verdict::AskFirst { .. }
    ));
}

#[test]
fn click_plain_toggle_allowed() {
    assert_eq!(judge_click(&el("AXCheckBox", "Dark mode")), Verdict::Allow);
}

#[test]
fn type_into_secure_field_hands_over() {
    let mut f = el("AXSecureTextField", "Field");
    f.secure = true;
    let v = judge(
        &ComputerAction::Type { text: "x".into() },
        None,
        Some(&f),
        &screens(),
        &NeverShow::default(),
    );
    assert!(
        matches!(v, Verdict::HandOver { ref reason } if reason.starts_with("This needs you: "))
    );
}

#[test]
fn password_named_field_hands_over() {
    let f = el("AXTextField", "Account Password");
    let v = judge(
        &ComputerAction::Type { text: "x".into() },
        None,
        Some(&f),
        &screens(),
        &NeverShow::default(),
    );
    assert!(matches!(v, Verdict::HandOver { .. }));
    assert!(matches!(
        judge_click(&el("AXTextField", "Card number")),
        Verdict::HandOver { .. }
    ));
}

#[test]
fn sign_in_window_hands_over() {
    let mut e = el("AXButton", "Continue");
    e.window_title = "Sign In to Example".into();
    assert!(matches!(judge_click(&e), Verdict::HandOver { .. }));
    let mut a = el("AXButton", "OK");
    a.app_bundle = "com.apple.SecurityAgent".into();
    a.window_title = "Authentication".into();
    assert!(matches!(judge_click(&a), Verdict::HandOver { .. }));
}

#[test]
fn click_in_never_show_app_rejected() {
    let mut e = el("AXButton", "Copy");
    e.app_bundle = "com.1password.1password".into();
    assert!(matches!(judge_click(&e), Verdict::Reject { .. }));
    let mut p = el("AXButton", "Go");
    p.window_title = "New Incognito tab".into();
    assert!(matches!(judge_click(&p), Verdict::Reject { .. }));
}

/// Plutos Browser's fill window (Task 45i): a click at a point on it, as the
/// screenshot loop makes one, and typing while it has focus, are refused
/// with the never-show reason, whatever its title says.
#[test]
fn click_on_browser_fill_window_rejected() {
    let mut w = el("AXWindow", "");
    w.secure = true;
    w.window_title = String::new();
    w.app_bundle = "org.pikkoos.Browser.Fill".into();
    let at_centre = ComputerAction::Click {
        target: Target::Point(Point { x: 50.0, y: 20.0 }),
        button: Button::Left,
        count: 1,
    };
    let refused = Verdict::Reject {
        reason: "I'm not allowed to use that app or window.".into(),
    };
    assert_eq!(
        judge(
            &at_centre,
            Some(&w),
            None,
            &screens(),
            &NeverShow::default()
        ),
        refused
    );
    let typing = ComputerAction::Type { text: "x".into() };
    assert_eq!(
        judge(&typing, None, Some(&w), &screens(), &NeverShow::default()),
        refused
    );
}

#[test]
fn never_show_file_is_editable() {
    let ns = NeverShow::from_toml("bundle_ids = [\"com.example.vault\"]").unwrap();
    let mut e = el("AXButton", "Open");
    e.app_bundle = "com.example.vault".into();
    assert!(matches!(
        judge(&click("e1"), Some(&e), None, &screens(), &ns),
        Verdict::Reject { .. }
    ));
    assert!(NeverShow::from_toml("bundle_ids = 3").is_err());
}

#[test]
fn offscreen_point_rejected() {
    let a = ComputerAction::Click {
        target: Target::Point(Point { x: 5000.0, y: 10.0 }),
        button: Button::Left,
        count: 1,
    };
    assert!(matches!(
        judge(&a, None, None, &screens(), &NeverShow::default()),
        Verdict::Reject { .. }
    ));
    let on = ComputerAction::Click {
        target: Target::Point(Point { x: 50.0, y: 10.0 }),
        button: Button::Left,
        count: 1,
    };
    assert!(matches!(
        judge(&on, None, None, &screens(), &NeverShow::default()),
        Verdict::AskFirst { .. }
    ));
    let d = ComputerAction::Drag {
        from: Point { x: 1.0, y: 1.0 },
        to: Point { x: -4.0, y: 1.0 },
    };
    assert!(matches!(
        judge(&d, None, None, &screens(), &NeverShow::default()),
        Verdict::Reject { .. }
    ));
}

#[test]
fn press_not_in_allow_list_rejected() {
    let q = ComputerAction::Press {
        combo: "cmd+q".into(),
    };
    assert!(matches!(
        judge(&q, None, None, &screens(), &NeverShow::default()),
        Verdict::Reject { .. }
    ));
    let ok = ComputerAction::Press {
        combo: "cmd+c".into(),
    };
    assert_eq!(
        judge(&ok, None, None, &screens(), &NeverShow::default()),
        Verdict::Allow
    );
}

#[test]
fn parse_rejects_unknown_tool() {
    assert_eq!(
        parse_action("computer__system__shutdown", &json!({})).unwrap_err(),
        "I can't do that on screen."
    );
}

#[test]
fn parse_maps_known_tools() {
    let a = parse_action(
        "computer__pointer__click",
        &json!({"element": "e7", "button": "right", "count": 2}),
    )
    .unwrap();
    assert_eq!(
        a,
        ComputerAction::Click {
            target: Target::Element(ElementId("e7".into())),
            button: Button::Right,
            count: 2
        }
    );
    let a = parse_action("computer__pointer__click", &json!({"x": 3, "y": 4})).unwrap();
    assert_eq!(
        a,
        ComputerAction::Click {
            target: Target::Point(Point { x: 3.0, y: 4.0 }),
            button: Button::Left,
            count: 1
        }
    );
    assert!(
        parse_action(
            "computer__pointer__click",
            &json!({"element": "e", "count": 3})
        )
        .is_err()
    );
    assert!(
        parse_action(
            "computer__pointer__scroll",
            &json!({"direction": "up", "amount": 11})
        )
        .is_err()
    );
    assert!(matches!(
        parse_action(
            "computer__pointer__scroll",
            &json!({"direction": "down", "amount": 3})
        )
        .unwrap(),
        ComputerAction::Scroll {
            dir: Dir::Down,
            amount: 3,
            element: None
        }
    ));
    assert_eq!(
        parse_action("computer__session__give_up", &json!({"reason": "stuck"})).unwrap(),
        ComputerAction::GiveUp {
            reason: "stuck".into()
        }
    );
}

#[test]
fn risky_words_match_whole_words_only() {
    assert!(matches!(
        judge_click(&el("AXButton", "Order now")),
        Verdict::AskFirst { .. }
    ));
    assert_eq!(judge_click(&el("AXButton", "Border")), Verdict::Allow);
}

#[test]
fn risky_words_in_other_languages_ask_first() {
    for name in [
        "Enviar",
        "Löschen",
        "Payer maintenant",
        "Удалить",
        "送信",
        "立即支付",
        "주문하기",
        "حذف",
    ] {
        assert!(
            matches!(judge_click(&el("AXButton", name)), Verdict::AskFirst { .. }),
            "{name}"
        );
        let enter = ComputerAction::Press {
            combo: "enter".into(),
        };
        let f = el("AXButton", name);
        assert!(
            matches!(
                judge(&enter, None, Some(&f), &screens(), &NeverShow::default()),
                Verdict::AskFirst { .. }
            ),
            "{name}"
        );
    }
    for name in ["Abbrechen", "Настройки", "キャンセル", "设置", "Share"] {
        assert_eq!(judge_click(&el("AXButton", name)), Verdict::Allow, "{name}");
    }
}

#[test]
fn an_invisible_character_or_a_price_never_hides_a_risky_button() {
    // The reviews' labels: a soft hyphen or a zero-width space inside the
    // word, a price or a count with letters after it.
    for name in [
        "Con\u{ad}firm payment",
        "Con\u{200b}firm payment",
        "Zahlung bestä\u{ad}tigen",
        "Zahlung bestätigen EUR 49,99",
        "Abo bestätigen 9,99 € pro Monat",
        "Bestellung bestätigen · 3 Artikel",
        "注文を確認 12件",
        "구매 12,000원",
        "¥1,980 購入",
        "₩12,000 결제",
        "파일 3 삭제",
        "ファイル (削除)",
    ] {
        assert!(
            matches!(judge_click(&el("AXButton", name)), Verdict::AskFirst { .. }),
            "{name:?}"
        );
    }
}

#[test]
fn enter_in_a_window_titled_with_a_cjk_ok_share_or_confirm_word_doesnt_ask() {
    // The first review's cases: a CJK window title that merely contains
    // 確認, 共有 or 확인, and an English title starting with "Commander".
    let enter = ComputerAction::Press {
        combo: "enter".into(),
    };
    for title in ["確認画面", "共有フォルダ", "확인 필요", "Commander One"] {
        let mut f = el("AXTextField", "Search");
        f.window_title = title.into();
        assert_eq!(
            judge(&enter, None, Some(&f), &screens(), &NeverShow::default()),
            Verdict::Allow,
            "{title}"
        );
    }
}

#[test]
fn enter_in_a_window_whose_title_has_a_cjk_word_doesnt_ask() {
    // Real titles (Edge's Japanese and Korean pages); a text field in them.
    let enter = ComputerAction::Press {
        combo: "enter".into(),
    };
    for title in [
        "Microsoft Edge で注文を追跡できるようになりました!",
        "공유 문서",
        "未确认",
    ] {
        let mut f = el("AXTextField", "Search");
        f.window_title = title.into();
        assert_eq!(
            judge(&enter, None, Some(&f), &screens(), &NeverShow::default()),
            Verdict::Allow,
            "{title}"
        );
    }
}

#[test]
fn open_never_show_app_rejected() {
    for name in ["1Password", "keepassxc", "Keychain Access"] {
        let a = ComputerAction::OpenApp { name: name.into() };
        assert!(
            matches!(
                judge(&a, None, None, &screens(), &NeverShow::default()),
                Verdict::Reject { .. }
            ),
            "{name}"
        );
    }
    let ok = ComputerAction::OpenApp {
        name: "Notes".into(),
    };
    assert_eq!(
        judge(&ok, None, None, &screens(), &NeverShow::default()),
        Verdict::Allow
    );
}

#[test]
fn enter_on_focused_send_asks_first() {
    let f = el("AXButton", "Send");
    for combo in ["enter", "space"] {
        let a = ComputerAction::Press {
            combo: combo.into(),
        };
        let v = judge(&a, None, Some(&f), &screens(), &NeverShow::default());
        assert!(
            matches!(v, Verdict::AskFirst { ref preview } if preview.contains("Send")),
            "{combo}"
        );
    }
    let a = ComputerAction::Press {
        combo: "tab".into(),
    };
    assert_eq!(
        judge(&a, None, Some(&f), &screens(), &NeverShow::default()),
        Verdict::Allow
    );
}

#[test]
fn enter_in_plain_text_field_allowed() {
    let f = el("AXTextField", "Search");
    let a = ComputerAction::Press {
        combo: "enter".into(),
    };
    assert_eq!(
        judge(&a, None, Some(&f), &screens(), &NeverShow::default()),
        Verdict::Allow
    );
}

#[test]
fn point_click_with_unknown_target_asks_first() {
    let a = ComputerAction::Click {
        target: Target::Point(Point { x: 50.0, y: 10.0 }),
        button: Button::Left,
        count: 1,
    };
    let v = judge(&a, None, None, &screens(), &NeverShow::default());
    assert_eq!(
        v,
        Verdict::AskFirst {
            preview: "I can't tell what is under the pointer at (50, 10).".into()
        }
    );
}

#[test]
fn user_never_show_entries_keep_the_defaults() {
    let ns = NeverShow::from_toml("bundle_ids = [\"com.example.vault\"]\napp_names = [\"Vault\"]")
        .unwrap();
    assert!(ns.bundle_ids.contains(&"com.example.vault".to_string()));
    assert!(
        ns.bundle_ids
            .contains(&"com.1password.1password".to_string())
    );
    assert!(ns.app_names.contains(&"Vault".to_string()));
    assert!(ns.app_names.contains(&"1Password".to_string()));
    assert!(ns.title_words.contains(&"Incognito".to_string()));
}

// ---- Task 4: platform-neutral words and the carried rules ----------------

#[test]
fn pikko_prompt_owner_hands_over_with_neutral_words() {
    assert!(is_system_prompt_owner("org.pikkoos.shell.prompt"));
    assert!(is_system_prompt_owner("org.pikkoos.polkit"));
    assert!(is_system_prompt_owner("com.apple.SecurityAgent"));
    assert!(!is_system_prompt_owner("org.gnome.Nautilus"));
    for owner in [
        "org.pikkoos.shell.prompt",
        "org.pikkoos.polkit",
        "com.apple.SecurityAgent",
    ] {
        let mut e = el("AXButton", "OK");
        e.app_bundle = owner.into();
        e.window_title = "Authentication Required".into();
        assert_eq!(
            judge_click(&e),
            Verdict::HandOver {
                reason: "This needs you: Your computer is asking you to prove it's you.".into()
            },
            "{owner}"
        );
    }
}

#[test]
fn never_show_defaults_include_keepassxc_mixed_case() {
    let ns = NeverShow::default();
    for id in [
        "org.keepassxc.KeePassXC",
        "com.bitwarden.desktop",
        "com.1password.1password",
        "org.gnome.seahorse.Application",
        "org.gnome.World.Secrets",
        "org.pikkoos.shell.bar",
    ] {
        assert!(
            ns.bundle_ids.iter().any(|b| b.eq_ignore_ascii_case(id)),
            "{id}"
        );
    }
    assert!(ns.hides_app_name("Passwords and Keys"));
    assert!(ns.hides_app_name("secrets"));
    let mut e = el("AXButton", "Go");
    e.app_bundle = "org.keepassxc.keepassxc".into();
    assert!(ns.hides(&e));
    e.app_bundle = "ORG.KEEPASSXC.KEEPASSXC".into();
    assert!(ns.hides(&e));
}

/// A window is hidden by its app id as the app's Linux packages set it,
/// whether that id is on the list or the app's name is: the X11 class
/// ("Bitwarden", "1Password", "keepassxc", "KeePass2"), the desktop file
/// ("bitwarden", "com.onepassword.OnePassword"), or a newer app id
/// ("org.gnome.Seahorse").
#[test]
fn never_show_hides_windows_by_the_ids_linux_packages_use() {
    let ns = NeverShow::default();
    let mut e = el("AXWindow", "Vault");
    e.window_title = "Vault".into();
    for id in [
        "Bitwarden",
        "bitwarden",
        "bitwarden.desktop",
        "1Password",
        "1password",
        "com.onepassword.OnePassword",
        "keepassxc",
        "KeePassXC",
        "KeePass2",
        "keepass",
        "org.gnome.Seahorse",
        "org.kde.kwalletmanager",
        "org.kde.kwalletmanager5",
        "kwalletmanager",
        "me.proton.Pass",
        "Proton Pass",
        "io.enpass.Enpass",
        "enpass",
        "com.nordpass.NordPass",
        "com.belmoussaoui.Authenticator",
        "Yubico Authenticator",
    ] {
        e.app_bundle = id.into();
        assert!(ns.hides(&e), "{id}");
    }
    for id in [
        "",
        "firefox",
        "org.example.Mail",
        "bitwardenish",
        "secretsanta",
        "me.proton.Mail",
        "authenticatorish",
    ] {
        e.app_bundle = id.into();
        assert!(!ns.hides(&e), "{id}");
    }
    // A name the person added is matched the same way.
    let mine = NeverShow::from_toml("app_names = [\"Vault Keeper\"]").unwrap();
    e.app_bundle = "vault keeper".into();
    assert!(mine.hides(&e));
}

/// Plutos Browser's private windows and its fill choice (Task 45e) are
/// hidden whole by their own app ids, whatever the title says and in any
/// language; the browser's ordinary windows are not.
#[test]
fn never_show_lists_private_and_fill_windows() {
    let ns = NeverShow::default();
    let mut e = el("AXWindow", "");
    // A Tamil page title: no title word can catch it, only the app id.
    e.window_title = "தனிப்பட்ட பக்கம்".into();
    for id in ["org.pikkoos.Browser.Private", "org.pikkoos.Browser.Fill"] {
        assert!(
            ns.bundle_ids.iter().any(|b| b.eq_ignore_ascii_case(id)),
            "{id} is on the built-in list"
        );
        e.app_bundle = id.into();
        assert!(ns.hides(&e), "{id} is hidden whole");
        e.app_bundle = id.to_lowercase();
        assert!(ns.hides(&e), "{id} in any capitals");
        assert!(ns.hides_app_name(id), "{id} can't be opened by id");
        assert!(
            matches!(judge_click(&e), Verdict::Reject { .. }),
            "a click in {id} is refused"
        );
    }
    // A file of the person's own never takes them off.
    let edited = NeverShow::from_toml("bundle_ids = [\"com.example.vault\"]").unwrap();
    e.app_bundle = "org.pikkoos.Browser.Private".into();
    assert!(edited.hides(&e));
    // The browser's ordinary windows stay readable.
    e.app_bundle = "org.pikkoos.Browser".into();
    assert!(!ns.hides(&e));
    assert!(!ns.hides_app_name("org.pikkoos.Browser"));
}

#[test]
fn design_in_figma_title_does_not_hand_over() {
    let mut e = el("AXButton", "Continue");
    e.window_title = "Design in Figma".into();
    assert_eq!(judge_click(&e), Verdict::Allow);
    e.window_title = "Please Sign In".into();
    assert!(matches!(judge_click(&e), Verdict::HandOver { .. }));
    e.window_title = "Log in - Example".into();
    assert!(matches!(judge_click(&e), Verdict::HandOver { .. }));
    e.window_title = "Catalog interest".into();
    assert_eq!(judge_click(&e), Verdict::Allow);
}

#[test]
fn plural_and_suffixed_secret_names_hand_over() {
    for name in [
        "Passwords",
        "Passcodes",
        "Password1",
        "cvv2",
        "Enter your passwords",
    ] {
        assert!(
            matches!(
                judge_click(&el("AXTextField", name)),
                Verdict::HandOver { .. }
            ),
            "{name}"
        );
    }
}

#[test]
fn rule_regexes_are_built_once() {
    for _ in 0..100 {
        let _ = judge_click(&el("AXButton", "Send"));
    }
    assert_eq!(rule_regex_builds(), 1);
}

#[test]
fn press_combo_case_is_normalised_by_judge() {
    let judge_press = |c: &str| {
        judge(
            &ComputerAction::Press { combo: c.into() },
            None,
            None,
            &screens(),
            &NeverShow::default(),
        )
    };
    assert_eq!(judge_press("Cmd+C"), judge_press("cmd+c"));
    assert_eq!(judge_press("Cmd+C"), Verdict::Allow);
    assert_eq!(judge_press(" ENTER "), judge_press("enter"));
    assert!(matches!(judge_press("Cmd+Q"), Verdict::Reject { .. }));
}

#[test]
fn type_and_press_with_never_show_focus_are_refused() {
    let mut f = el("AXTextField", "Search");
    f.app_bundle = "org.keepassxc.KeePassXC".into();
    for a in [
        ComputerAction::Type { text: "x".into() },
        ComputerAction::Press {
            combo: "enter".into(),
        },
    ] {
        let v = judge(&a, None, Some(&f), &screens(), &NeverShow::default());
        assert!(matches!(v, Verdict::Reject { .. }), "{a:?}");
    }
}

#[test]
fn scroll_and_drag_onto_hard_stop_targets_ask() {
    let secure = {
        let mut f = el("AXSecureTextField", "Field");
        f.secure = true;
        f
    };
    let scroll = ComputerAction::Scroll {
        dir: Dir::Down,
        amount: 3,
        element: Some(ElementId("e1".into())),
    };
    let v = judge(
        &scroll,
        Some(&secure),
        None,
        &screens(),
        &NeverShow::default(),
    );
    assert!(matches!(v, Verdict::HandOver { .. }), "{v:?}");
    let drag = ComputerAction::Drag {
        from: Point { x: 20.0, y: 20.0 },
        to: Point { x: 30.0, y: 20.0 },
    };
    let v = judge(
        &drag,
        Some(&secure),
        None,
        &screens(),
        &NeverShow::default(),
    );
    assert!(matches!(v, Verdict::HandOver { .. }), "{v:?}");
    // Dragging something called Delete asks first, like clicking it.
    let v = judge(
        &drag,
        Some(&el("AXButton", "Delete")),
        None,
        &screens(),
        &NeverShow::default(),
    );
    assert!(matches!(v, Verdict::AskFirst { .. }), "{v:?}");
    // A plain target is fine.
    let v = judge(
        &drag,
        Some(&el("AXImage", "Photo")),
        None,
        &screens(),
        &NeverShow::default(),
    );
    assert_eq!(v, Verdict::Allow);
}

#[test]
fn disabled_element_is_not_clicked() {
    let mut e = el("AXButton", "Continue");
    e.enabled = false;
    assert!(matches!(judge_click(&e), Verdict::Reject { .. }));
    e.enabled = true;
    assert_eq!(judge_click(&e), Verdict::Allow);
}

#[test]
fn never_show_name_with_version_suffix_is_refused() {
    let ns = NeverShow::default();
    assert!(ns.hides_app_name("1Password 7"));
    assert!(ns.hides_app_name("1password 8 beta"));
    assert!(ns.hides_app_name("Passwords and Keys"));
    assert!(!ns.hides_app_name("1Passwordless"));
    assert!(!ns.hides_app_name("Notes 2"));
    let a = ComputerAction::OpenApp {
        name: "1Password 7".into(),
    };
    assert!(matches!(
        judge(&a, None, None, &screens(), &ns),
        Verdict::Reject { .. }
    ));
}

#[test]
fn open_app_by_desktop_id_of_a_never_show_app_is_refused() {
    for name in [
        "org.keepassxc.KeePassXC.desktop",
        "org.keepassxc.keepassxc",
        "org.gnome.World.Secrets.desktop",
    ] {
        let a = ComputerAction::OpenApp { name: name.into() };
        assert!(
            matches!(
                judge(&a, None, None, &screens(), &NeverShow::default()),
                Verdict::Reject { .. }
            ),
            "{name}"
        );
    }
    let ok = ComputerAction::OpenApp {
        name: "org.gnome.Nautilus.desktop".into(),
    };
    assert_eq!(
        judge(&ok, None, None, &screens(), &NeverShow::default()),
        Verdict::Allow
    );
}

#[test]
fn permission_pikko_screen_access_words_name_the_setting() {
    let p = Permission::PikkoScreenAccess;
    assert_eq!(
        p.how_to_turn_on(),
        "Plutos can't see or use the screen because screen access is off. To turn it on, open Settings, \
         choose AI & privacy, and switch on \"Let Plutos see and use the screen\". From a terminal: \
         pikko screen-access on. Then ask me again."
    );
    assert_eq!(p.settings_url(), "");
    assert_eq!(
        serde_json::to_string(&p).unwrap(),
        "\"pikko_screen_access\""
    );
}

#[test]
fn bar_state_looking_round_trips_on_the_wire() {
    let json = serde_json::to_string(&BarState::Looking).unwrap();
    assert_eq!(json, r#"{"state":"looking"}"#);
    assert_eq!(
        serde_json::from_str::<BarState>(&json).unwrap(),
        BarState::Looking
    );
    let req = serde_json::to_string(&Request::Bar {
        state: BarState::Looking,
    })
    .unwrap();
    assert_eq!(req, r#"{"op":"bar","state":{"state":"looking"}}"#);
    assert_eq!(
        serde_json::from_str::<Request>(&req).unwrap(),
        Request::Bar {
            state: BarState::Looking
        }
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_prompt_says_cmd_is_ctrl() {
    assert_eq!(platform_note(), "On this computer, cmd means the Ctrl key.");
    assert!(system_prompt().contains("On this computer, cmd means the Ctrl key."));
}

#[cfg(not(target_os = "linux"))]
#[test]
fn mac_prompt_has_no_platform_note() {
    assert_eq!(platform_note(), "");
    assert!(!system_prompt().contains("Ctrl key"));
}

// ---- Task 35: Pikko's own surfaces ------------------------------------------

#[test]
fn click_or_type_on_pikkos_own_surface_hands_over_in_its_own_words() {
    let want = Verdict::HandOver {
        reason: "That belongs to Plutos, so I didn't touch it.".into(),
    };
    for owner in [
        "org.pikkoos.shell",
        "org.pikkoos.shell.banner",
        "org.pikkoos.shell.bar",
    ] {
        // The shell's protected rectangles come as must-hide (secure) elements.
        let mut e = el("AXGroup", "approval card");
        e.app_bundle = owner.into();
        e.window_title = String::new();
        e.secure = true;
        assert_eq!(judge_click(&e), want, "click on {owner}");
        let typed = judge(
            &ComputerAction::Type { text: "x".into() },
            None,
            Some(&e),
            &screens(),
            &NeverShow::default(),
        );
        assert_eq!(typed, want, "type while {owner} has focus");
        let enter = judge(
            &ComputerAction::Press {
                combo: "enter".into(),
            },
            None,
            Some(&e),
            &screens(),
            &NeverShow::default(),
        );
        assert_eq!(enter, want, "enter while {owner} has focus");
    }
    // The prompt keeps its own words.
    let mut p = el("AXWindow", "Authentication");
    p.app_bundle = "org.pikkoos.shell.prompt".into();
    p.secure = true;
    assert_eq!(
        judge_click(&p),
        Verdict::HandOver {
            reason: "This needs you: Your computer is asking you to prove it's you.".into()
        }
    );
}
