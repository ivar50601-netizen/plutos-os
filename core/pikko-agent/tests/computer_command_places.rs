//! Places that run commands: terminals by their app ids, a terminal part
//! of another app, Run boxes, and what is pressed or set there, by a raw
//! step or by name.

use pap_tree::{Action, Mirror, Node, RectI, Refs, Risk, Role, States, UndoKind};
use pikko_agent::computer::rules::judge_pap_in;
use pikko_agent::computer::*;
use pikko_agent::tier::{Policy, Tier};
use serde_json::json;

fn el(role: &str, name: &str, app: &str, title: &str) -> Element {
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
        app_bundle: app.into(),
        window_title: title.into(),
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

fn click() -> ComputerAction {
    ComputerAction::Click {
        target: Target::Element(ElementId("e1".into())),
        button: Button::Left,
        count: 1,
    }
}

fn typing() -> ComputerAction {
    ComputerAction::Type {
        text: "ls\n".into(),
    }
}

fn key(combo: &str) -> ComputerAction {
    ComputerAction::Press {
        combo: combo.into(),
    }
}

fn into_focus(action: &ComputerAction, f: &Element) -> Verdict {
    judge(action, None, Some(f), &screens(), &NeverShow::default())
}

fn on_target(action: &ComputerAction, t: &Element) -> Verdict {
    judge(action, Some(t), None, &screens(), &NeverShow::default())
}

fn asks(v: &Verdict) -> bool {
    matches!(v, Verdict::AskFirst { .. })
}

/// App ids (and desktop ids) of terminals, as their desktop entries name
/// them.
const TERMINALS: &[&str] = &[
    "com.mitchellh.ghostty",
    "qterminal",
    "lxterminal",
    "guake",
    "org.kde.yakuake",
    "dev.warp.Warp",
    "dev.warp.Warp.desktop",
    "kgx",
    "com.system76.CosmicTerm",
    "sakura",
    "terminology",
    "tilda",
    "com.raggesilver.BlackBox",
    "org.contourterminal.Contour",
    "cool-retro-term",
    "mlterm",
];

#[test]
fn typing_and_keys_ask_first_in_every_terminal() {
    for app in TERMINALS {
        let f = el("AXTextArea", "", app, "~");
        let v = into_focus(&typing(), &f);
        let Verdict::AskFirst { preview } = &v else {
            panic!("{app}: typing gives {v:?}");
        };
        assert!(
            preview.contains("Anything typed there can run"),
            "{app}: {preview}"
        );
        assert!(asks(&into_focus(&key("enter"), &f)), "{app}: enter");
    }
}

#[test]
fn the_terminals_already_known_still_ask() {
    for app in [
        "org.pikkoos.Terminal",
        "org.gnome.Console",
        "org.gnome.Ptyxis",
        "kitty",
        "foot",
        "Alacritty",
        "org.kde.konsole",
        "xfce4-terminal",
        "org.wezfurlong.wezterm",
    ] {
        let f = el("AXTextArea", "", app, "~");
        assert!(asks(&into_focus(&typing(), &f)), "{app}");
    }
}

#[test]
fn a_terminal_part_of_another_app_asks_first() {
    let f = el(
        "terminal",
        "Terminal 1",
        "org.example.CodeEditor",
        "main.rs",
    );
    assert!(asks(&into_focus(&typing(), &f)));
    // The editor's text itself is an ordinary field.
    let text = el("AXTextArea", "Editor", "org.example.CodeEditor", "main.rs");
    assert_eq!(into_focus(&typing(), &text), Verdict::Allow);
}

#[test]
fn apps_that_only_share_a_word_with_a_terminal_are_free() {
    for app in [
        "com.cloudflare.warp",
        "org.gnome.TextEditor",
        "org.mozilla.firefox",
        "org.example.hyperlinks",
        "org.example.Rio2",
    ] {
        let f = el("AXTextField", "Note", app, "Notes");
        assert_eq!(into_focus(&typing(), &f), Verdict::Allow, "{app}");
    }
}

#[test]
fn a_click_on_a_terminals_button_asks_first() {
    for name in ["Run again", "Run backup", "Copy output", "Save"] {
        let b = el("AXButton", name, "org.pikkoos.Terminal", "~");
        let v = on_target(&click(), &b);
        let Verdict::AskFirst { preview } = &v else {
            panic!("{name}: {v:?}");
        };
        assert!(preview.contains(name), "{preview}");
    }
    let b = el("AXButton", "Open", "org.kde.yakuake", "Shell");
    assert!(asks(&on_target(&click(), &b)));
    // A launcher's entry, or a Run box's button, runs what it names.
    let r = el("AXButton", "Run", "org.example.panel", "Run a command");
    assert!(asks(&on_target(&click(), &r)));
}

#[test]
fn scrolling_a_terminal_is_free() {
    let t = el("AXTextArea", "", "org.pikkoos.Terminal", "~");
    let scroll = ComputerAction::Scroll {
        dir: Dir::Down,
        amount: 3,
        element: Some(ElementId("e1".into())),
    };
    assert_eq!(on_target(&scroll, &t), Verdict::Allow);
}

#[test]
fn going_ahead_past_a_warning_is_the_persons() {
    for name in ["Run anyway", "Paste anyway"] {
        let b = el("AXButton", name, "org.pikkoos.Terminal", "~");
        assert!(
            matches!(on_target(&click(), &b), Verdict::HandOver { .. }),
            "{name}: click"
        );
        for combo in ["enter", "space"] {
            assert!(
                matches!(into_focus(&key(combo), &b), Verdict::HandOver { .. }),
                "{name}: {combo}"
            );
        }
    }
    // Elsewhere such a button is judged as any other.
    let b = el("AXButton", "Save anyway", "org.gnome.TextEditor", "Notes");
    assert_eq!(on_target(&click(), &b), Verdict::Allow);
}

// ---- by name ---------------------------------------------------------------

fn rect(x: i32, y: i32, w: i32, h: i32) -> Option<RectI> {
    Some(RectI { x, y, w, h })
}

/// Two windows on the desktop (1):
/// - 2, Plutos Terminal: 3 "Run again", 4 "Run anyway", 5 "Copy output"
///   (press, focus, scroll to), 6 the terminal (set_value); app verb
///   `term.rerun` ("Again", read);
/// - 20, an editor: 21 "Outline" (press), 22 its terminal part, holding 23,
///   a "Clear" button.
fn tree() -> Mirror {
    let node = |id, role, name: &str| Node {
        name: name.into(),
        states: States::ENABLED,
        ..Node::new(id, role)
    };
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 20],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some("window.org.pikkoos.Terminal".into()),
            name: "~".into(),
            bounds: rect(0, 0, 700, 600),
            children: vec![3, 4, 5, 6],
            actions: vec![100],
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(10, 10, 100, 30),
            actions: vec![1, 2, 7],
            ..node(3, Role::Button, "Run again")
        },
        Node {
            bounds: rect(120, 10, 100, 30),
            actions: vec![1, 2, 7],
            ..node(4, Role::Button, "Run anyway")
        },
        Node {
            bounds: rect(230, 10, 100, 30),
            actions: vec![1, 2, 7],
            ..node(5, Role::Button, "Copy output")
        },
        Node {
            bounds: rect(10, 50, 680, 500),
            actions: vec![2, 3],
            ..node(6, Role::Terminal, "Terminal")
        },
        Node {
            key: Some("window.org.example.CodeEditor".into()),
            name: "main.rs".into(),
            bounds: rect(700, 0, 700, 600),
            children: vec![21, 22],
            ..Node::new(20, Role::Window)
        },
        Node {
            bounds: rect(710, 10, 100, 30),
            actions: vec![1],
            ..node(21, Role::Button, "Outline")
        },
        Node {
            bounds: rect(710, 300, 680, 280),
            children: vec![23],
            actions: vec![2, 3],
            ..node(22, Role::Terminal, "Terminal")
        },
        Node {
            bounds: rect(720, 310, 80, 30),
            actions: vec![1],
            ..node(23, Role::Button, "Clear")
        },
    ];
    let mut m = Mirror::from_tree(1, 1, nodes, Some(6));
    m.set_actions(vec![Action {
        index: 100,
        id: "term.rerun".into(),
        label: "Again".into(),
        params: vec![],
        risk: Risk::Read,
        undo: UndoKind::None,
        shortcut: None,
    }]);
    m
}

fn act(node: &str, verb: &str) -> ComputerAction {
    ComputerAction::Act {
        node: node.into(),
        action: verb.into(),
        params: if verb == "set_value" {
            json!({ "value": "rm -rf build" })
        } else {
            json!({})
        },
        wait_for: None,
    }
}

fn by_name(action: &ComputerAction) -> Verdict {
    let m = tree();
    let refs = Refs::new(&m);
    judge_pap(action, &m, &refs, &NeverShow::default())
}

#[test]
fn a_press_or_value_by_name_in_a_terminal_asks_first() {
    for (node, verb) in [("#3", "press"), ("#5", "press"), ("#6", "set_value")] {
        let v = by_name(&act(node, verb));
        let Verdict::AskFirst { preview } = &v else {
            panic!("{node} {verb}: {v:?}");
        };
        assert!(preview.contains("runs commands"), "{preview}");
    }
    let rerun = ComputerAction::Verb {
        window: None,
        verb: "term.rerun".into(),
        params: json!({}),
        wait_for: None,
    };
    assert!(asks(&by_name(&rerun)));
}

#[test]
fn focus_and_scrolling_by_name_in_a_terminal_are_free() {
    assert_eq!(by_name(&act("#3", "focus")), Verdict::Allow);
    assert_eq!(by_name(&act("#5", "scroll_into_view")), Verdict::Allow);
}

#[test]
fn going_ahead_past_a_warning_by_name_is_the_persons() {
    assert!(matches!(
        by_name(&act("#4", "press")),
        Verdict::HandOver { .. }
    ));
}

#[test]
fn a_terminal_part_of_another_app_by_name_asks_first() {
    assert!(asks(&by_name(&act("#22", "set_value"))));
    assert!(asks(&by_name(&act("#23", "press"))));
    // The rest of the editor is judged as before.
    assert_eq!(by_name(&act("#21", "press")), Verdict::Allow);
}

#[test]
fn a_switched_off_tier_still_refuses_in_a_terminal() {
    let m = tree();
    let refs = Refs::new(&m);
    let mut p = Policy::defaults();
    p.set("screen.read", Tier::Off).unwrap();
    assert!(matches!(
        judge_pap_in(&act("#3", "press"), &m, &refs, &NeverShow::default(), &p),
        Verdict::Reject { .. }
    ));
}
