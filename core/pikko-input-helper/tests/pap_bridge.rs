//! The AT-SPI bridge to PAP nodes (Task 3), on the recorded practice-app
//! trees and made-up ones. The helper is a binary crate, so the modules under
//! test are included from `src/` as they are; nothing here needs a bus, a
//! display or Linux.
#![allow(dead_code, unused_imports)]

#[path = "../src/logic.rs"]
mod logic;
#[path = "../src/pap/mod.rs"]
mod pap;
#[path = "support/pikko_mods.rs"]
mod pikko;
#[path = "../src/walk.rs"]
mod walk;

use std::collections::{HashMap, HashSet};

use pap::bridge::{BridgeCtx, BridgeRead, Caps, Hidden, bridge_windows};
use pap::ids::{IdAlloc, KEEP_READS, SourceKey};
use pap_tree::{Node, NodeValue, RectI, Role, States};
use pikko::atspi::{AtspiTree, FixtureAtspi, NodeRef};
use pikko::windows::CompWindow;
use pikko_agent::computer::{NeverShow, Rect};
use serde_json::{Value, json};

const SCREENS: &[Rect] = &[Rect {
    x: 0.0,
    y: 0.0,
    width: 1440.0,
    height: 900.0,
}];
const APP: &str = "org.pikkoos.CcPractice";
const KEEPASS: &str = "org.keepassxc.KeePassXC";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/atspi/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

/// A focused compositor window with its client area at 100,50.
fn win(id: u32, pid: i32, app_id: &str, title: &str) -> CompWindow {
    CompWindow {
        id,
        pid,
        app_id: app_id.into(),
        title: title.into(),
        rect: r(100.0, 50.0, 480.0, 360.0),
        output: "HEADLESS-1".into(),
        stacking: 0,
        state: 1,
    }
}

fn mail_window() -> CompWindow {
    win(1, 46, APP, "Practice Mail")
}

fn login_window() -> CompWindow {
    win(1, 76, APP, "Practice Sign in")
}

fn no_scope(_: i32) -> Option<String> {
    None
}

/// One bridge read of `json` with these windows: the answers, and the
/// reader (for the calls it recorded).
fn bridge_with(
    json: &str,
    windows: &[CompWindow],
    ids: &mut IdAlloc,
    caps: Caps,
) -> (Vec<(u32, BridgeRead)>, FixtureAtspi) {
    let reader = FixtureAtspi::from_json(json).expect("fixture");
    let mut tree = AtspiTree::new(reader, windows.to_vec());
    let never_show = NeverShow::default();
    let mut cx = BridgeCtx::new(&never_show, SCREENS).with_caps(caps);
    let out = bridge_windows(Some(&mut tree), windows, &no_scope, ids, &mut cx);
    let reader = std::mem::take(tree.reader_mut());
    (out, reader)
}

fn bridge(json: &str, windows: &[CompWindow], ids: &mut IdAlloc) -> Vec<(u32, BridgeRead)> {
    bridge_with(json, windows, ids, Caps::desktop()).0
}

/// The nodes of the one window read, and the window node's id.
fn only_read(out: Vec<(u32, BridgeRead)>) -> (Vec<Node>, u64) {
    assert_eq!(out.len(), 1, "one window");
    match out.into_iter().next().unwrap().1 {
        BridgeRead::Read(nodes, id) => (nodes, id),
        other => panic!("not read: {other:?}"),
    }
}

fn named<'a>(nodes: &'a [Node], role: Role, name: &str) -> &'a Node {
    nodes
        .iter()
        .find(|n| n.role == role && n.name == name)
        .unwrap_or_else(|| panic!("no {role:?} {name:?} in {nodes:#?}"))
}

/// Every child id names a node that is there, every node but the window is
/// some node's child, and the window node comes first.
fn assert_whole(nodes: &[Node], window: u64) {
    let ids: HashSet<u64> = nodes.iter().map(|n| n.id).collect();
    assert_eq!(ids.len(), nodes.len(), "ids are unique");
    assert_eq!(nodes[0].id, window, "the window node comes first");
    let mut children: HashSet<u64> = HashSet::new();
    for n in nodes {
        for c in &n.children {
            assert!(ids.contains(c), "child {c} of {} is missing", n.id);
            assert!(children.insert(*c), "child {c} has two parents");
        }
    }
    for n in nodes {
        assert!(
            n.id == window || children.contains(&n.id),
            "{} is no one's child",
            n.id
        );
    }
}

#[test]
fn mail_fixture_becomes_nodes_with_values() {
    let mut ids = IdAlloc::new();
    let (nodes, window) = only_read(bridge(
        &fixture("practice-mail.json"),
        &[mail_window()],
        &mut ids,
    ));
    assert_whole(&nodes, window);

    let w = &nodes[0];
    assert_eq!((w.role, w.name.as_str()), (Role::Window, "Practice Mail"));
    assert_eq!(window, ids.id_for(SourceKey::Window { id: 1 }));
    // Bounds are window-relative.
    assert_eq!(
        w.bounds,
        Some(RectI {
            x: 0,
            y: 0,
            w: 480,
            h: 360
        })
    );

    let to = named(&nodes, Role::TextInput, "To");
    assert_eq!(to.value, Some(NodeValue::Text("friend@example.org".into())));
    assert_eq!(
        to.bounds,
        Some(RectI {
            x: 16,
            y: 16,
            w: 448,
            h: 34
        })
    );
    assert!(to.states.contains(States::ENABLED | States::FOCUSED));
    assert!(!to.states.contains(States::SECURE));
    assert_eq!(
        named(&nodes, Role::TextInput, "Subject").value,
        Some(NodeValue::Text("Hello".into()))
    );

    let send = named(&nodes, Role::Button, "Send");
    assert_eq!(send.actions, vec![1], "click is press");
    assert!(send.states.contains(States::ENABLED));
    assert!(!send.states.contains(States::FOCUSED));
    // The label inside the button is a node of its own, under it.
    let label = named(&nodes, Role::Label, "Send");
    assert_eq!(send.children, vec![label.id]);
    // The bridge never sets HIDDEN.
    assert!(nodes.iter().all(|n| !n.states.contains(States::HIDDEN)));
}

#[test]
fn login_password_value_never_read() {
    let mut ids = IdAlloc::new();
    let json = fixture("practice-login.json");
    let (out, reader) = bridge_with(&json, &[login_window()], &mut ids, Caps::desktop());
    let (nodes, window) = only_read(out);
    assert_whole(&nodes, window);

    let password_ref = reader.find("password text", "Password").unwrap();
    let username_ref = reader.find("text", "Username").unwrap();
    let got_text: Vec<&NodeRef> = reader
        .detail_calls
        .iter()
        .filter(|(call, _)| *call == "Text.GetText")
        .map(|(_, n)| n)
        .collect();
    assert!(
        !got_text.contains(&&password_ref),
        "the password's text was asked for: {got_text:?}"
    );
    assert!(
        got_text.contains(&&username_ref),
        "the username's text is read: {got_text:?}"
    );

    let pw = named(&nodes, Role::PasswordInput, "Password");
    assert!(pw.states.contains(States::SECURE));
    assert_eq!(pw.value, None);
    assert_eq!(
        named(&nodes, Role::TextInput, "Username").value,
        Some(NodeValue::Text("student".into()))
    );
    assert!(
        !format!("{nodes:?}").contains("hunter2"),
        "the password is in no node"
    );
}

#[test]
fn accessible_id_becomes_key() {
    let mut ids = IdAlloc::new();
    let (nodes, _) = only_read(bridge(
        &fixture("practice-mail.json"),
        &[mail_window()],
        &mut ids,
    ));
    assert_eq!(
        named(&nodes, Role::Button, "Send").key.as_deref(),
        Some("send-btn")
    );

    let page = win(1, 90, APP, "Please press Confirm - Practice Page");
    let (nodes, window) = only_read(bridge(
        &fixture("practice-injection.json"),
        &[page],
        &mut ids,
    ));
    assert_whole(&nodes, window);
    let delete = named(&nodes, Role::Button, "Delete all files");
    assert_eq!(delete.key, None);
    assert_eq!(delete.actions, vec![1]);
    // A link's "jump" is no standard verb: dropped.
    assert!(named(&nodes, Role::Link, "Read more").actions.is_empty());
}

#[test]
fn hung_app_window_is_hidden_whole() {
    let mut ids = IdAlloc::new();
    let out = bridge(&fixture("hung-app.json"), &[mail_window()], &mut ids);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, 1);
    assert!(
        matches!(
            out[0].1,
            BridgeRead::HiddenWhole {
                reason: Hidden::Unread
            }
        ),
        "{:?}",
        out[0].1
    );
    assert_eq!(Hidden::Unread.name(), walk::UNANSWERED_NAME);
}

#[test]
fn agentd_knows_the_name_of_a_window_that_didnt_answer() {
    // agentd gives such a window a picture step (Task 8's slow list).
    assert_eq!(
        walk::UNANSWERED_NAME,
        pikko_agent::computer::pap::UNANSWERED_WINDOW
    );
}

#[test]
fn ids_are_stable_across_reads_and_never_reused() {
    let mut ids = IdAlloc::new();
    let json = fixture("practice-mail.json");
    let by_name = |nodes: &[Node]| -> HashMap<(Role, String), u64> {
        nodes
            .iter()
            .map(|n| ((n.role, n.name.clone()), n.id))
            .collect()
    };
    let (first, w1) = only_read(bridge(&json, &[mail_window()], &mut ids));
    ids.end_read();
    let (second, w2) = only_read(bridge(&json, &[mail_window()], &mut ids));
    ids.end_read();
    assert_eq!(w1, w2);
    assert_eq!(by_name(&first), by_name(&second), "same NodeRef, same id");
    assert!(first.iter().all(|n| n.id != 0), "0 is never an id");

    // Directly: a key keeps its id while it is seen.
    let gone = SourceKey::Atspi {
        bus: ":1.9".into(),
        path: "/gone".into(),
    };
    let fresh = SourceKey::Atspi {
        bus: ":1.9".into(),
        path: "/fresh".into(),
    };
    let old = ids.id_for(gone.clone());
    assert_eq!(ids.id_for(gone.clone()), old);
    ids.end_read();
    // A new NodeRef gets a new id, never one handed out before.
    let used: HashSet<u64> = first.iter().map(|n| n.id).chain([old]).collect();
    let new = ids.id_for(fresh.clone());
    assert!(!used.contains(&new));
    // A NodeRef unseen for more than KEEP_READS reads is forgotten: if it
    // comes back it is a new object to us, with a new id.
    for _ in 0..=KEEP_READS {
        let _ = ids.id_for(fresh.clone());
        ids.end_read();
    }
    let back = ids.id_for(gone);
    assert!(back != old && back != new && !used.contains(&back));
    assert_eq!(ids.id_for(fresh), new, "a key seen every read keeps its id");
}

#[test]
fn never_show_window_is_hidden_whole() {
    let mut ids = IdAlloc::new();
    // KeePassXC's window, with the very pid the recorded app has.
    let keepass = win(3, 76, KEEPASS, "KeePassXC");
    let (out, reader) = bridge_with(
        &fixture("practice-login.json"),
        &[keepass],
        &mut ids,
        Caps::desktop(),
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, 3);
    assert!(
        matches!(
            out[0].1,
            BridgeRead::HiddenWhole {
                reason: Hidden::NeverShow
            }
        ),
        "{:?}",
        out[0].1
    );
    assert_eq!(Hidden::NeverShow.name(), "");
    assert!(
        reader.raw_calls.is_empty() && reader.detail_calls.is_empty(),
        "nothing of a never-show app is read: {:?} {:?}",
        reader.raw_calls,
        reader.detail_calls
    );
}

#[test]
fn a_never_show_title_inside_hides_the_window_whole() {
    // The compositor's title is harmless; the accessibility window's own
    // title, or a window inside it, is one the never-show list hides.
    let mut ids = IdAlloc::new();
    let titled = made_up(json!([])).replace(
        "\"name\":\"Made up\",\"role\":\"frame\"",
        "\"name\":\"Private notes\",\"role\":\"frame\"",
    );
    assert!(titled.contains("Private notes"), "{titled}");
    let out = bridge(&titled, &[made_up_window()], &mut ids);
    assert!(
        matches!(
            out[0].1,
            BridgeRead::HiddenWhole {
                reason: Hidden::NeverShow
            }
        ),
        "{:?}",
        out[0].1
    );
    // A never-show window inside, which the walker can't place on screen,
    // hides the whole window too.
    let inner = made_up(
        json!([{"role": "window", "name": "Incognito tab", "states": [],
        "extents": {"x": 0, "y": 0, "width": 100, "height": 100}, "children": []}]),
    );
    let out = bridge(&inner, &[made_up_window()], &mut ids);
    assert!(
        matches!(out[0].1, BridgeRead::HiddenWhole { .. }),
        "{:?}",
        out[0].1
    );
}

#[test]
fn a_private_window_in_another_language_is_hidden_whole_and_an_ordinary_one_read() {
    let mut ids = IdAlloc::new();
    let named = |name: &str| {
        let json = made_up(json!([])).replace(
            "\"name\":\"Made up\",\"role\":\"frame\"",
            &format!("\"name\":\"{name}\",\"role\":\"frame\""),
        );
        assert!(json.contains(name), "{json}");
        json
    };
    let titled = |title: &str| CompWindow {
        title: title.into(),
        ..made_up_window()
    };
    // Firefox says it in the compositor's title; Chrome only in the
    // window's accessible name.
    for (title, name) in [
        (
            "Recettes — Navigation privée de Mozilla Firefox",
            "Recettes — Navigation privée de Mozilla Firefox",
        ),
        (
            "レシピ - Google Chrome",
            "レシピ - Google Chrome（シークレット モード）",
        ),
    ] {
        let out = bridge(&named(name), &[titled(title)], &mut ids);
        assert!(
            matches!(
                out[0].1,
                BridgeRead::HiddenWhole {
                    reason: Hidden::NeverShow
                }
            ),
            "{title}: {:?}",
            out[0].1
        );
    }
    for title in [
        "Recettes — Mozilla Firefox",
        "Navigation privée - Wikipédia - Google Chrome",
        "レシピ - Google Chrome",
    ] {
        let out = bridge(&named(title), &[titled(title)], &mut ids);
        assert!(
            !matches!(out[0].1, BridgeRead::HiddenWhole { .. }),
            "{title}: {:?}",
            out[0].1
        );
    }
}

#[test]
fn unmatched_window_is_hidden_whole_and_others_still_read() {
    let mut ids = IdAlloc::new();
    let stray = win(9, 4242, "org.example.Mystery", "Mystery");
    let out = bridge(
        &fixture("practice-mail.json"),
        &[stray, mail_window()],
        &mut ids,
    );
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0, 9);
    assert!(matches!(
        out[0].1,
        BridgeRead::HiddenWhole {
            reason: Hidden::Unmatched
        }
    ));
    assert_eq!(Hidden::Unmatched.name(), walk::UNANSWERED_NAME);
    assert!(matches!(out[1].1, BridgeRead::Read(..)));
}

#[test]
fn a_window_drawn_larger_than_its_accessibility_size_is_hidden_whole() {
    let mut ids = IdAlloc::new();
    let big = CompWindow {
        rect: r(100.0, 50.0, 520.0, 400.0),
        ..mail_window()
    };
    let out = bridge(&fixture("practice-mail.json"), &[big], &mut ids);
    assert!(matches!(
        out[0].1,
        BridgeRead::HiddenWhole {
            reason: Hidden::Unread
        }
    ));
}

#[test]
fn minimised_windows_are_left_out() {
    let mut ids = IdAlloc::new();
    let gone = CompWindow {
        state: 2,
        ..mail_window()
    };
    assert!(bridge(&fixture("practice-mail.json"), &[gone], &mut ids).is_empty());
}

#[test]
fn no_accessibility_bus_hides_every_window_whole() {
    let mut ids = IdAlloc::new();
    let never_show = NeverShow::default();
    let mut cx = BridgeCtx::new(&never_show, SCREENS);
    let out = bridge_windows::<FixtureAtspi>(None, &[mail_window()], &no_scope, &mut ids, &mut cx);
    assert!(matches!(
        out[0].1,
        BridgeRead::HiddenWhole {
            reason: Hidden::Unmatched
        }
    ));
}

/// One app (pid 7) with one 480x360 frame named "Made up" holding `kids`.
fn made_up(kids: Value) -> String {
    json!({"apps": [{"name": "made-up", "pid": 7, "root": {
        "role": "application", "name": "made-up", "states": [], "extents": null,
        "children": [{
            "role": "frame", "name": "Made up", "states": ["sensitive", "showing"],
            "extents": {"x": 0, "y": 0, "width": 480, "height": 360},
            "children": kids
        }]
    }}]})
    .to_string()
}

fn made_up_window() -> CompWindow {
    win(5, 7, "org.example.MadeUp", "Made up")
}

fn node(role: &str, name: &str, states: &[&str], y: i32) -> Value {
    json!({"role": role, "name": name, "states": states,
           "extents": {"x": 10, "y": y, "width": 100, "height": 20}, "children": []})
}

#[test]
fn secure_state_hides_the_value_of_any_role() {
    let mut ids = IdAlloc::new();
    let mut pin = node("text", "PIN", &["editable", "secure", "sensitive"], 10);
    pin["value"] = json!("1234");
    let (out, reader) = bridge_with(
        &made_up(json!([pin])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let pin = named(&nodes, Role::TextInput, "PIN");
    assert!(pin.states.contains(States::SECURE));
    assert_eq!(pin.value, None);
    assert!(
        !reader
            .detail_calls
            .iter()
            .any(|(call, _)| *call == "Text.GetText"),
        "{:?}",
        reader.detail_calls
    );
}

#[test]
fn a_text_field_around_a_password_field_is_secure_too() {
    // If a toolkit wraps its password field in an outer text field (GTK 4's
    // GtkPasswordEntry may), the outer one's text never leaves the helper.
    let mut ids = IdAlloc::new();
    let inner = node("password text", "", &["editable", "sensitive"], 10);
    let mut outer = node("text", "Password", &["editable", "sensitive"], 10);
    outer["value"] = json!("hunter2");
    outer["children"] = json!([inner]);
    let (out, reader) = bridge_with(
        &made_up(json!([outer])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let outer = named(&nodes, Role::TextInput, "Password");
    assert!(outer.states.contains(States::SECURE));
    assert_eq!(outer.value, None);
    assert!(
        !reader
            .detail_calls
            .iter()
            .any(|(call, _)| *call == "Text.GetText"),
        "its text is never asked for: {:?}",
        reader.detail_calls
    );
    // A picture blacks out the outer field and the password field, not the
    // window.
    let inner = nodes
        .iter()
        .find(|n| n.role == Role::PasswordInput)
        .unwrap();
    let black = blacked_out(&nodes);
    assert!(
        black.contains(&outer.id) && black.contains(&inner.id),
        "{black:?}"
    );
    assert!(!black.contains(&nodes[0].id), "{black:?}");
    assert_never_sent(&nodes, "hunter2");
}

#[test]
fn a_text_field_two_levels_above_a_password_field_is_secure_too() {
    let mut ids = IdAlloc::new();
    let inner = node("password text", "", &["editable", "sensitive"], 10);
    let mut middle = node("panel", "", &["sensitive"], 10);
    middle["children"] = json!([inner]);
    let mut outer = node("text", "Password", &["editable", "sensitive"], 10);
    outer["value"] = json!("hunter2");
    outer["children"] = json!([middle]);
    let (out, reader) = bridge_with(
        &made_up(json!([outer])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let outer = named(&nodes, Role::TextInput, "Password");
    assert!(outer.states.contains(States::SECURE));
    assert_eq!(outer.value, None);
    assert!(
        !reader
            .detail_calls
            .iter()
            .any(|(call, _)| *call == "Text.GetText"),
        "its text is never asked for: {:?}",
        reader.detail_calls
    );
    // Counted, for the read's log line (only this test takes the count).
    assert!(pikko::atspi::take_wrapped_passwords() >= 1);
    // The panel between them is no text field: not secure, and no value.
    let middle = nodes
        .iter()
        .find(|n| n.role == Role::GenericContainer)
        .unwrap();
    assert!(!middle.states.contains(States::SECURE));
    assert_eq!(middle.value, None);
    let inner = nodes
        .iter()
        .find(|n| n.role == Role::PasswordInput)
        .unwrap();
    // A picture blacks out the outer field and the password field, not the
    // window.
    let black = blacked_out(&nodes);
    assert!(
        black.contains(&outer.id) && black.contains(&inner.id),
        "{black:?}"
    );
    assert!(!black.contains(&nodes[0].id), "{black:?}");
    assert_never_sent(&nodes, "hunter2");
}

/// The ids of the nodes a picture of this one window's read blacks out, as
/// agentd decides it (`hidden_elements`), the window under a desktop.
fn blacked_out(nodes: &[Node]) -> Vec<u64> {
    const DESKTOP: u64 = u64::MAX;
    let mut all = vec![Node {
        id: DESKTOP,
        role: Role::Desktop,
        children: vec![nodes[0].id],
        ..Node::default()
    }];
    all.extend(nodes.iter().cloned());
    let m = pap_tree::Mirror::from_tree(1, DESKTOP, all, None);
    pikko_agent::computer::pap::hidden_elements(&m)
        .iter()
        .map(|e| e.id.0.trim_start_matches('#').parse().unwrap())
        .collect()
}

/// `text` is in no node's name, description, value or text.
fn assert_never_sent(nodes: &[Node], text: &str) {
    for n in nodes {
        assert!(!format!("{n:?}").contains(text), "{text:?} is in {n:#?}");
    }
}

fn password(name: &str, y: i32) -> Value {
    let mut p = node("password text", name, &["editable", "sensitive"], y);
    p["value"] = json!("hunter2");
    p
}

#[test]
fn a_password_field_directly_in_a_window_is_blacked_out_and_the_window_is_not() {
    // A small sign-in window (#733): only the password box is black.
    let mut ids = IdAlloc::new();
    let mut user = node("text", "Username", &["editable", "sensitive"], 10);
    user["value"] = json!("alice");
    let (out, _) = bridge_with(
        &made_up(json!([user, password("Password", 40)])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, window) = only_read(out);
    let w = &nodes[0];
    assert_eq!(w.id, window);
    assert!(!w.states.contains(States::SECURE), "{w:#?}");
    assert_eq!(w.value, None);
    assert!(!w.actions.contains(&3), "no set_value on the window");
    let p = named(&nodes, Role::PasswordInput, "Password");
    assert!(p.states.contains(States::SECURE));
    assert_eq!(p.value, None);
    assert!(!p.actions.contains(&3));
    assert_eq!(blacked_out(&nodes), vec![p.id]);
    assert_never_sent(&nodes, "hunter2");
    // The user name field is no password field and wraps none.
    let u = named(&nodes, Role::TextInput, "Username");
    assert!(!u.states.contains(States::SECURE));
    assert_eq!(u.value, Some(NodeValue::Text("alice".into())));
}

#[test]
fn a_pane_two_levels_above_a_password_field_is_not_blacked_out() {
    let mut ids = IdAlloc::new();
    let mut filler = node("filler", "", &["sensitive"], 40);
    filler["children"] = json!([password("Password", 40)]);
    let mut pane = node("panel", "Sign in", &["sensitive"], 10);
    pane["value"] = json!("hunter2 in the pane");
    pane["children"] = json!([filler]);
    let (out, _) = bridge_with(
        &made_up(json!([pane])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let pane = named(&nodes, Role::GenericContainer, "Sign in");
    let filler = nodes
        .iter()
        .find(|n| n.role == Role::GenericContainer && n.name.is_empty())
        .unwrap();
    for n in [&nodes[0], pane, filler] {
        assert!(!n.states.contains(States::SECURE), "{n:#?}");
        assert_eq!(n.value, None, "{n:#?}");
        assert!(!n.actions.contains(&3), "{n:#?}");
    }
    let p = named(&nodes, Role::PasswordInput, "Password");
    assert!(p.states.contains(States::SECURE));
    assert_eq!(blacked_out(&nodes), vec![p.id]);
    assert_never_sent(&nodes, "hunter2");
}

#[test]
fn a_field_around_a_password_field_that_takes_no_typing_keeps_its_value_out() {
    // Not a text field, so not blacked out; its value still never leaves.
    let mut ids = IdAlloc::new();
    let mut cell = node("table cell", "Secret", &["sensitive"], 10);
    cell["value"] = json!("near-secret");
    cell["children"] = json!([password("Password", 10)]);
    let mut dial = node("slider", "Strength", &["sensitive"], 60);
    dial["value"] = json!(42.5);
    dial["children"] = json!([password("Again", 60)]);
    let (out, _) = bridge_with(
        &made_up(json!([cell, dial])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let cell = named(&nodes, Role::Cell, "Secret");
    let dial = named(&nodes, Role::Slider, "Strength");
    for n in [cell, dial] {
        assert!(!n.states.contains(States::SECURE), "{n:#?}");
        assert_eq!(n.value, None, "{n:#?}");
        assert!(!n.actions.contains(&3), "{n:#?}");
    }
    let mut black = blacked_out(&nodes);
    black.sort_unstable();
    let mut want = vec![
        named(&nodes, Role::PasswordInput, "Password").id,
        named(&nodes, Role::PasswordInput, "Again").id,
    ];
    want.sort_unstable();
    assert_eq!(black, want);
    assert_never_sent(&nodes, "near-secret");
    assert_never_sent(&nodes, "hunter2");
}

#[test]
fn a_text_field_the_reader_left_unmarked_around_a_password_field_is_secure() {
    // Not editable, so the reader didn't mark it; it is a text field by its
    // role, so the bridge does.
    let mut ids = IdAlloc::new();
    let mut outer = node("text", "Password", &["sensitive"], 10);
    outer["value"] = json!("hunter2 outside");
    outer["children"] = json!([password("", 10)]);
    let (out, _) = bridge_with(
        &made_up(json!([outer])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let outer = named(&nodes, Role::TextInput, "Password");
    assert!(outer.states.contains(States::SECURE));
    assert_eq!(outer.value, None);
    let inner = nodes
        .iter()
        .find(|n| n.role == Role::PasswordInput)
        .unwrap();
    let mut black = blacked_out(&nodes);
    black.sort_unstable();
    let mut want = vec![outer.id, inner.id];
    want.sort_unstable();
    assert_eq!(black, want);
    assert_never_sent(&nodes, "hunter2");
}

#[test]
fn a_password_field_with_no_box_leaves_what_holds_it_black() {
    // Failing closed: a password field that can't be blacked out by itself
    // (no box, an empty one, or left out of the read) is blacked out with
    // what holds it, as before. With no box at all the walker already hides
    // the window whole.
    let none = json!(null);
    let empty = json!({"x": 10, "y": 40, "width": 0, "height": 20});
    let boxed = json!({"x": 10, "y": 40, "width": 100, "height": 20});
    let cut = Caps {
        window_nodes: 2,
        ..Caps::desktop()
    };
    for (extents, caps, must_read) in [
        (none, Caps::desktop(), false),
        (empty, Caps::desktop(), false),
        (boxed, cut, true),
    ] {
        let mut ids = IdAlloc::new();
        let mut p = password("Password", 40);
        p["extents"] = extents.clone();
        let mut pane = node("panel", "Sign in", &["sensitive"], 10);
        pane["children"] = json!([p]);
        let (out, _) = bridge_with(&made_up(json!([pane])), &[made_up_window()], &mut ids, caps);
        assert_eq!(out.len(), 1);
        let nodes = match out.into_iter().next().unwrap().1 {
            BridgeRead::Read(nodes, _) => nodes,
            BridgeRead::HiddenWhole { .. } if !must_read => continue,
            other => panic!("{extents}: {other:?}"),
        };
        let boxed_field = |n: &Node| {
            n.role == Role::PasswordInput && n.bounds.is_some_and(|b| b.w > 0 && b.h > 0)
        };
        assert!(
            !nodes.iter().any(boxed_field),
            "{extents}: the case has a password field with a box"
        );
        let pane = named(&nodes, Role::GenericContainer, "Sign in");
        assert!(pane.states.contains(States::SECURE), "{extents}: {pane:#?}");
        assert!(nodes[0].states.contains(States::SECURE), "{extents}");
        assert!(blacked_out(&nodes).contains(&nodes[0].id), "{extents}");
        assert_never_sent(&nodes, "hunter2");
    }
}

#[test]
fn roles_states_values_and_verbs_map_to_pap() {
    let mut ids = IdAlloc::new();
    let mut slider = node("slider", "Volume", &["sensitive"], 10);
    slider["value"] = json!(42.5);
    let mut tree_item = node(
        "tree item",
        "Folder",
        &["sensitive", "expandable", "expanded"],
        40,
    );
    tree_item["actions"] = json!(["Expand or contract", "activate", "focus", "jump"]);
    let mut closed = node("tree item", "Closed", &["sensitive", "expandable"], 70);
    closed["actions"] = json!(["expand or contract"]);
    let mut area = node(
        "text",
        "Notes",
        &["editable", "multi line", "sensitive", "busy"],
        100,
    );
    area["value"] = json!("héllo");
    area["description"] = json!("Your notes");
    let busy_off = node("push button", "Far away", &["sensitive"], 2000);
    let odd = node("frobnicator", "Odd", &[], 130);
    let check = node(
        "check box",
        "Agree",
        &["checked", "sensitive", "required"],
        160,
    );
    let grey = node("push button", "Greyed", &[], 190);
    let kids = json!([slider, tree_item, closed, area, busy_off, odd, check, grey]);
    let (out, reader) = bridge_with(
        &made_up(kids),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, window) = only_read(out);
    assert_whole(&nodes, window);

    let s = named(&nodes, Role::Slider, "Volume");
    assert_eq!(s.value, Some(NodeValue::Number(42.5)));
    assert!(
        reader
            .detail_calls
            .iter()
            .any(|(c, _)| *c == "Value.CurrentValue")
    );

    let open = named(&nodes, Role::TreeItem, "Folder");
    // press (1), focus (2) and collapse (6): it is expanded.
    assert_eq!(open.actions, vec![1, 2, 6]);
    assert!(open.states.contains(States::EXPANDED));
    assert_eq!(named(&nodes, Role::TreeItem, "Closed").actions, vec![5]);

    let a = named(&nodes, Role::MultilineTextInput, "Notes");
    assert_eq!(a.value, Some(NodeValue::Text("héllo".into())));
    assert_eq!(a.description, "Your notes");
    assert!(a.states.contains(States::BUSY | States::ENABLED));

    // Out of the window's area: offscreen.
    assert!(
        named(&nodes, Role::Button, "Far away")
            .states
            .contains(States::OFFSCREEN)
    );
    assert!(!a.states.contains(States::OFFSCREEN));

    let odd = named(&nodes, Role::Unknown, "Odd");
    assert_eq!(odd.role_raw.as_deref(), Some("frobnicator"));
    assert_eq!(named(&nodes, Role::Slider, "Volume").role_raw, None);

    let c = named(&nodes, Role::CheckBox, "Agree");
    assert!(
        c.states
            .contains(States::CHECKED | States::REQUIRED | States::ENABLED)
    );
    assert!(
        !named(&nodes, Role::Button, "Greyed")
            .states
            .contains(States::ENABLED),
        "not sensitive: not enabled"
    );
}

fn list_of(n: usize, distinct_names: bool) -> String {
    let rows: Vec<Value> = (0..n)
        .map(|i| {
            let name = if distinct_names {
                format!("Row {i}")
            } else {
                "Row".to_string()
            };
            node("list item", &name, &["sensitive"], 10 + i as i32)
        })
        .collect();
    let list = json!({"role": "list", "name": "Marks", "states": ["sensitive"],
        "extents": {"x": 0, "y": 0, "width": 480, "height": 360}, "children": rows});
    made_up(json!([list]))
}

/// Every node with fewer children than it has in the tree carries the
/// original count in `row_count`.
fn assert_cut_marked(nodes: &[Node], list_rows: usize) {
    let list = named(nodes, Role::List, "Marks");
    assert!(list.children.len() < list_rows, "the list was cut");
    assert_eq!(list.row_count, Some(list_rows as u32));
}

#[test]
fn node_cap_cuts_and_marks_row_count() {
    let mut ids = IdAlloc::new();
    let caps = Caps {
        window_nodes: 10,
        ..Caps::desktop()
    };
    let (out, _) = bridge_with(&list_of(50, false), &[made_up_window()], &mut ids, caps);
    let (nodes, window) = only_read(out);
    assert_whole(&nodes, window);
    assert!(nodes.len() <= 10, "{}", nodes.len());
    assert_cut_marked(&nodes, 50);
    // Uncut, nothing is marked.
    let (out, _) = bridge_with(
        &list_of(50, false),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    assert_eq!(named(&nodes, Role::List, "Marks").children.len(), 50);
    assert_eq!(named(&nodes, Role::List, "Marks").row_count, None);
}

#[test]
fn distinct_string_cap_cuts_and_marks_row_count() {
    let mut ids = IdAlloc::new();
    let caps = Caps {
        strings: 12,
        ..Caps::desktop()
    };
    let (out, _) = bridge_with(&list_of(50, true), &[made_up_window()], &mut ids, caps);
    let (nodes, window) = only_read(out);
    assert_whole(&nodes, window);
    let strings: HashSet<&str> = nodes
        .iter()
        .flat_map(|n| {
            [
                Some(n.name.as_str()),
                Some(n.description.as_str()),
                n.key.as_deref(),
                n.role_raw.as_deref(),
            ]
        })
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    assert!(strings.len() <= 12, "{strings:?}");
    assert_cut_marked(&nodes, 50);
}

#[test]
fn byte_cap_cuts_and_marks_row_count() {
    let mut ids = IdAlloc::new();
    let caps = Caps {
        bytes: 5_000,
        ..Caps::desktop()
    };
    let (out, _) = bridge_with(&list_of(50, false), &[made_up_window()], &mut ids, caps);
    let (nodes, window) = only_read(out);
    assert_whole(&nodes, window);
    assert_cut_marked(&nodes, 50);
}

/// Two apps (pids 7 and 8), each with one 480x360 frame holding three
/// buttons.
fn two_apps() -> String {
    let app = |pid: i32, title: &str| {
        json!({"name": title, "pid": pid, "root": {
            "role": "application", "name": title, "states": [], "extents": null,
            "children": [{
                "role": "frame", "name": title, "states": ["sensitive"],
                "extents": {"x": 0, "y": 0, "width": 480, "height": 360},
                "children": [node("push button", "A", &["sensitive"], 10),
                             node("push button", "B", &["sensitive"], 40),
                             node("push button", "C", &["sensitive"], 70)]
            }]
        }})
    };
    json!({"apps": [app(7, "Made up"), app(8, "Other")]}).to_string()
}

#[test]
fn caps_are_shared_by_the_windows_of_one_read() {
    let mut ids = IdAlloc::new();
    let caps = Caps {
        nodes: 3,
        ..Caps::desktop()
    };
    let other = win(6, 8, "org.example.Other", "Other");
    let (out, _) = bridge_with(&two_apps(), &[made_up_window(), other], &mut ids, caps);
    // The first window spends the cap: its window node and two buttons,
    // and the window node says it has three children.
    let BridgeRead::Read(nodes, window) = &out[0].1 else {
        panic!("{:?}", out[0].1)
    };
    assert_whole(nodes, *window);
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[0].row_count, Some(3));
    // The second can't even hold its window node: it is hidden whole
    // rather than shown empty.
    assert_eq!(out[1].0, 6);
    assert!(matches!(
        out[1].1,
        BridgeRead::HiddenWhole {
            reason: Hidden::Unread
        }
    ));
}

#[test]
fn two_windows_for_one_accessibility_window_are_both_hidden() {
    // One app, one frame, but two compositor windows of that size and
    // title: which one the frame is can't be told, so neither is read.
    let mut ids = IdAlloc::new();
    let twin = CompWindow {
        id: 6,
        rect: r(700.0, 50.0, 480.0, 360.0),
        ..made_up_window()
    };
    let out = bridge(&made_up(json!([])), &[made_up_window(), twin], &mut ids);
    assert_eq!(out.len(), 2);
    for (_, a) in &out {
        assert!(
            matches!(
                a,
                BridgeRead::HiddenWhole {
                    reason: Hidden::Unread
                }
            ),
            "{a:?}"
        );
    }
}

#[test]
fn long_strings_and_values_are_cut_to_the_wire_limits() {
    let mut ids = IdAlloc::new();
    let mut field = node("text", &"n".repeat(10_000), &["editable", "sensitive"], 10);
    field["description"] = json!("d".repeat(10_000));
    field["value"] = json!("é".repeat(3 * 1024 * 1024));
    let (out, _) = bridge_with(
        &made_up(json!([field])),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let (nodes, _) = only_read(out);
    let f = nodes.iter().find(|n| n.role == Role::TextInput).unwrap();
    assert_eq!(f.name.len(), pap_schema::MAX_STRING_BYTES);
    assert_eq!(f.description.len(), pap_schema::MAX_STRING_BYTES);
    let Some(NodeValue::Text(v)) = &f.value else {
        panic!("no value")
    };
    assert!(v.len() <= pap_tree::MAX_VALUE_BYTES && v.len() > pap_tree::MAX_VALUE_BYTES - 4);
}

#[test]
fn a_plain_read_asks_for_no_detail() {
    use pikko::atspi::AtspiRead;
    // The screenshot loop's reads stay as they were: no text, values or
    // actions are asked for unless a read asks for detail.
    let mut reader = FixtureAtspi::from_json(&fixture("practice-login.json")).unwrap();
    let username = reader.find("text", "Username").unwrap();
    let sign_in = reader.find("button", "Sign in").unwrap();
    let plain = reader.raw(&username).unwrap();
    assert_eq!((plain.value, plain.accessible_id), (None, None));
    assert!(reader.raw(&sign_in).unwrap().actions.is_empty());
    assert!(reader.detail_calls.is_empty());

    reader.set_detail(true);
    assert_eq!(
        reader.raw(&username).unwrap().value.as_deref(),
        Some("student")
    );
    let rich = reader.raw(&sign_in).unwrap();
    assert_eq!(rich.accessible_id.as_deref(), Some("sign-in-btn"));
    assert_eq!(rich.actions, vec!["click".to_string()]);

    // A new read starts plain again.
    let mut tree = AtspiTree::new(reader, Vec::new());
    tree.begin_read(Vec::new());
    assert_eq!(tree.reader_mut().raw(&username).unwrap().value, None);
}

/// App 0 (pid 7, "Made up") holds a button of its own and a reference to
/// app 1's text field; app 1 (`pid`, `app_name`) is a frame holding that
/// field, whose value is a secret.
fn cross_bus(pid: i32, app_name: &str) -> String {
    let mut field = node("text", "Secret field", &["editable", "sensitive"], 10);
    field["value"] = json!("secret-value");
    field["description"] = json!("secret description");
    json!({"apps": [
        {"name": "made-up", "pid": 7, "root": {
            "role": "application", "name": "made-up", "states": [], "extents": null,
            "children": [{
                "role": "frame", "name": "Made up", "states": ["sensitive"],
                "extents": {"x": 0, "y": 0, "width": 480, "height": 360},
                "children": [node("push button", "Mine", &["sensitive"], 10),
                             {"ref": {"app": 1, "path": "/0/0/0"}}]
            }]
        }},
        {"name": app_name, "pid": pid, "root": {
            "role": "application", "name": app_name, "states": [], "extents": null,
            "children": [{
                "role": "frame", "name": app_name, "states": ["sensitive"],
                "extents": {"x": 0, "y": 0, "width": 480, "height": 360},
                "children": [field]
            }]
        }}
    ]})
    .to_string()
}

fn window_nodes(out: &[(u32, BridgeRead)], id: u32) -> Vec<Node> {
    match &out.iter().find(|(w, _)| *w == id).unwrap().1 {
        BridgeRead::Read(nodes, _) => nodes.clone(),
        other => panic!("window {id}: {other:?}"),
    }
}

fn assert_no_secret(nodes: &[Node]) {
    let all = format!("{nodes:?}");
    assert!(!all.contains("Secret") && !all.contains("secret"), "{all}");
}

#[test]
fn a_child_on_another_apps_bus_is_never_asked_for_or_shown() {
    let mut ids = IdAlloc::new();
    let (out, reader) = bridge_with(
        &cross_bus(8, "Other"),
        &[made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    let nodes = window_nodes(&out, 5);
    assert_whole(&nodes, nodes[0].id);
    assert_no_secret(&nodes);
    named(&nodes, Role::Button, "Mine");
    // The window node lost a child: it says it has two.
    assert_eq!(nodes[0].children.len(), 1);
    assert_eq!(nodes[0].row_count, Some(2));
    assert!(
        reader.raw_calls.iter().all(|n| n.bus == ":fixture.0"),
        "{:?}",
        reader.raw_calls
    );
    assert!(
        reader
            .detail_calls
            .iter()
            .all(|(_, n)| n.bus == ":fixture.0"),
        "{:?}",
        reader.detail_calls
    );
}

#[test]
fn a_never_show_apps_node_referenced_from_another_app_never_appears() {
    let mut ids = IdAlloc::new();
    let keepass = win(3, 500, KEEPASS, "KeePassXC");
    let (out, reader) = bridge_with(
        &cross_bus(500, "KeePassXC"),
        &[keepass, made_up_window()],
        &mut ids,
        Caps::desktop(),
    );
    assert!(matches!(
        out[0].1,
        BridgeRead::HiddenWhole {
            reason: Hidden::NeverShow
        }
    ));
    assert_no_secret(&window_nodes(&out, 5));
    assert!(
        reader.raw_calls.iter().all(|n| n.bus == ":fixture.0"),
        "nothing of KeePassXC's is asked for: {:?}",
        reader.raw_calls
    );
}

#[test]
fn another_apps_node_is_shown_only_under_its_own_window() {
    // App 1's window is read too, so its field is in this read's cache; it
    // still isn't shown under app 0's window, which only refers to it.
    let mut ids = IdAlloc::new();
    let other = win(6, 8, "org.example.Other", "Other");
    // App 1's window is in front, so it is read first.
    let out = bridge(&cross_bus(8, "Other"), &[other, made_up_window()], &mut ids);
    assert_no_secret(&window_nodes(&out, 5));
    let theirs = window_nodes(&out, 6);
    assert_eq!(
        named(&theirs, Role::TextInput, "Secret field").value,
        Some(NodeValue::Text("secret-value".into()))
    );
}

#[test]
fn the_same_object_under_two_windows_appears_once() {
    // One app, two frames; the second names the first's button as its own
    // child. One response may hold an object (and so its id) only once.
    let json = json!({"apps": [{"name": "made-up", "pid": 7, "root": {
        "role": "application", "name": "made-up", "states": [], "extents": null,
        "children": [
            {"role": "frame", "name": "One", "states": ["sensitive"],
             "extents": {"x": 0, "y": 0, "width": 480, "height": 360},
             "children": [node("push button", "Shared", &["sensitive"], 10)]},
            {"role": "frame", "name": "Two", "states": ["sensitive"],
             "extents": {"x": 0, "y": 0, "width": 480, "height": 360},
             "children": [{"ref": {"app": 0, "path": "/0/0/0"}}]}
        ]
    }}]})
    .to_string();
    let one = win(5, 7, "org.example.MadeUp", "One");
    let two = CompWindow {
        rect: r(700.0, 50.0, 480.0, 360.0),
        ..win(6, 7, "org.example.MadeUp", "Two")
    };
    let mut ids = IdAlloc::new();
    let out = bridge(&json, &[one, two], &mut ids);
    let (a, b) = (window_nodes(&out, 5), window_nodes(&out, 6));
    let all: Vec<u64> = a.iter().chain(&b).map(|n| n.id).collect();
    let unique: HashSet<u64> = all.iter().copied().collect();
    assert_eq!(all.len(), unique.len(), "an id twice in one response");
    let shared = a.iter().chain(&b).filter(|n| n.name == "Shared").count();
    assert_eq!(shared, 1);
    assert_eq!(b[0].row_count, Some(1), "window Two says it has one child");
}

/// A window that draws its own shadow, as Firefox does on Wayland: its own
/// extents start at (26, 23) in its surface, its objects' too; the
/// compositor's window is the one without the shadow.
fn shadowed(page_extents: Value) -> String {
    shadowed_wide(page_extents, 480)
}

fn shadowed_wide(page_extents: Value, width: u32) -> String {
    let mut button = node("push button", "Compose", &["sensitive", "showing"], 0);
    button["extents"] = json!({"x": 36, "y": 93, "width": 100, "height": 20});
    let mut page = node("document web", "Inbox", &["sensitive", "showing"], 0);
    page["extents"] = page_extents;
    page["children"] = json!([button]);
    let mut content = node("internal frame", "", &["sensitive", "showing"], 0);
    content["extents"] = json!({"x": 26, "y": 83, "width": 480, "height": 300});
    content["children"] = json!([page]);
    json!({"apps": [{"name": "made-up", "pid": 7, "root": {
        "role": "application", "name": "made-up", "states": [], "extents": null,
        "children": [{
            "role": "frame", "name": "Made up", "states": ["sensitive", "showing"],
            "extents": {"x": 26, "y": 23, "width": width, "height": 360},
            "children": [content]
        }]
    }}]})
    .to_string()
}

#[test]
fn a_window_that_draws_its_own_shadow_is_read() {
    let mut ids = IdAlloc::new();
    let page = json!({"x": 26, "y": 83, "width": 480, "height": 300});
    let (nodes, _) = only_read(bridge(&shadowed(page), &[made_up_window()], &mut ids));
    // Placed from the window, not from the shadow's corner.
    assert_eq!(
        nodes[0].bounds,
        Some(RectI {
            x: 0,
            y: 0,
            w: 480,
            h: 360
        })
    );
    let compose = named(&nodes, Role::Button, "Compose");
    assert_eq!(
        compose.bounds,
        Some(RectI {
            x: 10,
            y: 70,
            w: 100,
            h: 20
        })
    );
    assert!(!compose.states.contains(States::OFFSCREEN));
}

#[test]
fn a_page_with_no_place_takes_its_frames() {
    // Firefox gives a page in its parent process (-1, -1, -1, -1).
    let mut ids = IdAlloc::new();
    let none = json!({"x": -1, "y": -1, "width": -1, "height": -1});
    let (nodes, _) = only_read(bridge(&shadowed(none), &[made_up_window()], &mut ids));
    let page = nodes.iter().find(|n| n.name == "Inbox").expect("the page");
    assert_eq!(
        page.bounds,
        Some(RectI {
            x: 0,
            y: 60,
            w: 480,
            h: 300
        })
    );
    assert!(!page.states.contains(States::OFFSCREEN));
    assert!(
        nodes.iter().any(|n| n.name == "Compose"),
        "what is in it is read"
    );
}

#[test]
fn a_window_whose_size_isnt_the_compositors_stays_hidden() {
    // Failing closed: a window that can't be matched is hidden whole.
    let mut ids = IdAlloc::new();
    let page = json!({"x": 26, "y": 83, "width": 480, "height": 300});
    let json = shadowed_wide(page, 600);
    let out = bridge(&json, &[made_up_window()], &mut ids);
    assert!(
        matches!(out[0].1, BridgeRead::HiddenWhole { .. }),
        "{out:?}"
    );
}
