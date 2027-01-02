//! The helper's invoke path (Task 17): a named action is sent to the app's
//! own tree with a wall-clock deadline; a node the bridge read, a node
//! without that action, and an invoke that wasn't answered in time fall back
//! to input only within the risk rules; nothing lands in a see-only node or
//! a Settings window. The helper is a binary crate, so the modules are
//! included from `src/`; the input itself is a recording stand-in.
#![allow(dead_code, unused_imports)]

#[path = "../src/logic.rs"]
mod logic;
#[path = "../src/pap/mod.rs"]
mod pap;
#[path = "support/pikko_mods.rs"]
mod pikko;
#[path = "../src/walk.rs"]
mod walk;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use pap::desktop::{Desktop, SourceRef, View};
use pap::invoke::{
    Decided, InvokeEnv, NO_ACT_WORDS, RequestIds, SETTINGS_WORDS, TIMED_OUT, UNPROVEN_WORDS, files,
    input_refusal, input_refusal_with, invoke, picture_apps, seen_at, source_window_focused,
};
use pap::serve::serve;
use pap::sources::{NativeSource, Refusal, SharedSources, Taken};
use pap_schema::{Body, Frame, StringTable, decode_frame, encode_frame, encode_parts, pb};
use pap_tree::{Action, Mirror, Node, RectI, Risk, Role, Shape, States, UndoKind, diff};
use pikko::atspi::{AtspiTree, FixtureAtspi};
use pikko::config::RingLimits;
use pikko::windows::CompWindow;
use pikko_agent::computer::bench::Fallback;
use pikko_agent::computer::pap::CHANGED;
use pikko_agent::computer::pap::{
    PapFilesQuery, PapInvoke, PapInvokeOutcome, PapRead, PapScope, PapUpdate,
};
use pikko_agent::computer::rules::SEE_ONLY_WORDS;
use pikko_agent::computer::{HelperError, NeverShow, Point, Rect};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

const SCREENS: &[Rect] = &[Rect {
    x: 0.0,
    y: 0.0,
    width: 1440.0,
    height: 900.0,
}];
const APP: &str = "org.pikkoos.CcPractice";
const SETTINGS: &str = "org.pikkoos.Settings";
/// The helper's wall clock in these tests.
const NOW_MS: u64 = 1_765_000_000_123;

fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Option<RectI> {
    Some(RectI { x, y, w, h })
}

/// The practice mail window: client area at 100,50, at the front, focused.
fn mail_window() -> CompWindow {
    CompWindow {
        id: 1,
        pid: 46,
        app_id: APP.into(),
        title: "Practice Mail".into(),
        rect: r(100.0, 50.0, 480.0, 360.0),
        output: "HEADLESS-1".into(),
        stacking: 0,
        state: 1,
    }
}

/// Settings, behind the mail window and to its right.
fn settings_window() -> CompWindow {
    CompWindow {
        id: 2,
        pid: 47,
        app_id: SETTINGS.into(),
        title: "Settings".into(),
        rect: r(700.0, 50.0, 500.0, 400.0),
        output: "HEADLESS-1".into(),
        stacking: 1,
        state: 0,
    }
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/atspi/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The practice mail window as the bridge reads it, its "To" field
/// pressable (a click puts the caret there).
fn mail_fixture() -> String {
    fn add_click(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(o) => {
                if o.get("name") == Some(&json!("To")) && o.get("role") == Some(&json!("text")) {
                    o.insert("actions".into(), json!(["click"]));
                }
                o.values_mut().for_each(add_click);
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(add_click),
            _ => {}
        }
    }
    let mut v: serde_json::Value = serde_json::from_str(&fixture("practice-mail.json")).unwrap();
    add_click(&mut v);
    v.to_string()
}

/// The unit each test process runs in (a window whose process is in none
/// is unproven: never read, never acted on).
fn no_scope(pid: i32) -> Option<String> {
    match pid {
        46 => Some(APP.into()),
        47 => Some(SETTINGS.into()),
        _ => None,
    }
}

/// One read of the desktop (All scope): agentd's copy of the answer.
fn read(d: &mut Desktop, windows: &[CompWindow], native: Option<&SharedSources>) -> Mirror {
    let reader = FixtureAtspi::from_json(&mail_fixture()).expect("fixture");
    let mut tree = AtspiTree::new(reader, windows.to_vec());
    let never_show = NeverShow::default();
    let view = View {
        windows,
        screens: SCREENS,
        never_show: &never_show,
        scope_of: &no_scope,
        system_prompt: false,
        protected: &[],
        native,
    };
    let req = PapRead {
        keep: true,
        since: None,
        scope: PapScope::All,
        shape: Shape::default(),
    };
    let u = serve(d, Some(&mut tree), &view, &req).expect("a read");
    let mut m = Mirror::new();
    for f in &u.frames {
        m.apply(&decode_frame(f, usize::MAX).unwrap()).unwrap();
    }
    m
}

fn keyed(m: &Mirror, key: &str) -> u64 {
    m.iter()
        .find(|n| n.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no [{key}]"))
        .id
}

fn named(m: &Mirror, name: &str) -> u64 {
    m.iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("no {name:?}"))
        .id
}

// ---- a provider -------------------------------------------------------------

/// One surface's provider: its frames, as a real one numbers them.
struct Provider {
    tree: Mirror,
    strings: StringTable,
    seq: u64,
}

impl Provider {
    fn new() -> Provider {
        Provider {
            tree: Mirror::new(),
            strings: StringTable::default(),
            seq: 0,
        }
    }

    fn snapshot(&mut self, nodes: Vec<Node>, actions: Vec<Action>) -> Vec<Frame> {
        self.snapshot_with(nodes, actions, vec![])
    }

    fn snapshot_with(
        &mut self,
        nodes: Vec<Node>,
        actions: Vec<Action>,
        documents: Vec<String>,
    ) -> Vec<Frame> {
        let root = nodes[0].id;
        self.tree = Mirror::from_tree(0, root, nodes, None);
        self.tree.set_actions(actions);
        self.tree.set_documents(documents);
        let parts = self.tree.to_snapshot(&mut self.strings);
        let first = self.seq + 1;
        self.seq += parts.len() as u64;
        encode_parts(first, &parts)
            .iter()
            .map(|f| decode_frame(f, usize::MAX).unwrap())
            .collect()
    }

    fn frame(&mut self, body: Body) -> Frame {
        let f = encode_frame(self.seq + 1, self.seq, &body);
        self.seq += 1;
        decode_frame(&f, usize::MAX).unwrap()
    }
}

/// The practice window's own tree:
/// - 2 "New note" (`notes.new`, press) at 10,20;
/// - 3 a see-only part holding 4, an "Auto-send" switch (press);
/// - verbs: 100 `doc.outline` (read, shortcut Ctrl+S), 101 `mail.send_now`
///   (send), 102 `mail.discard` (delete), 103 `doc.rename` (change, a
///   string param `name`).
fn mail_nodes() -> (Vec<Node>, Vec<Action>) {
    let nodes = vec![
        Node {
            name: "Practice Mail".into(),
            bounds: rect(0, 0, 480, 360),
            children: vec![2, 3],
            actions: vec![100, 101, 102, 103],
            ..Node::new(1, Role::Window)
        },
        Node {
            name: "New note".into(),
            key: Some("notes.new".into()),
            states: States::ENABLED,
            bounds: rect(10, 20, 100, 30),
            actions: vec![1],
            ..Node::new(2, Role::Button)
        },
        Node {
            name: "Rules".into(),
            states: States::ENABLED | States::SEE_ONLY,
            bounds: rect(200, 100, 200, 100),
            children: vec![4],
            actions: vec![7],
            ..Node::new(3, Role::Group)
        },
        Node {
            name: "Auto-send".into(),
            states: States::ENABLED,
            bounds: rect(210, 110, 80, 30),
            actions: vec![1],
            ..Node::new(4, Role::Switch)
        },
    ];
    let verb = |index, id: &str, label: &str, risk, shortcut: Option<&str>| Action {
        index,
        id: id.into(),
        label: label.into(),
        params: vec![],
        risk,
        undo: UndoKind::App,
        shortcut: shortcut.map(str::to_string),
    };
    let mut rename = verb(103, "doc.rename", "Rename", Risk::Change, None);
    rename.params = vec![pb::ParamSpec {
        name: "name".into(),
        kind: pb::ParamKind::String as i32,
        choices: vec![],
    }];
    let actions = vec![
        verb(
            100,
            "doc.outline",
            "Show outline",
            Risk::Read,
            Some("Ctrl+S"),
        ),
        verb(101, "mail.send_now", "Send now", Risk::Send, None),
        verb(102, "mail.discard", "Discard", Risk::Delete, None),
        rename,
    ];
    (nodes, actions)
}

fn add(native: &SharedSources, tag: u32, s: NativeSource) {
    let limits = RingLimits::default();
    assert!(native.lock().unwrap().add_ring(tag, s, &limits).is_ok());
}

/// The mail window's source, and where its invokes arrive.
fn mail_source() -> (NativeSource, mpsc::Receiver<pb::Invoke>, Provider) {
    let (tx, rx) = mpsc::channel(8);
    let mut s = NativeSource::window(1, APP.into(), 1 | 2 | 4, tx);
    let mut p = Provider::new();
    let (nodes, actions) = mail_nodes();
    for f in p.snapshot(nodes, actions) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    (s, rx, p)
}

struct World {
    desktop: Mutex<Desktop>,
    native: SharedSources,
    rx: mpsc::Receiver<pb::Invoke>,
    provider: Provider,
    /// agentd's copy of the first read.
    seen: Mirror,
    src: SourceRef,
}

/// The mail window from its own provider, read once.
fn world() -> World {
    let native = SharedSources::default();
    let (s, rx, provider) = mail_source();
    let serial = s.serial;
    add(&native, 1, s);
    let mut d = Desktop::new();
    let seen = read(&mut d, &[mail_window()], Some(&native));
    World {
        desktop: Mutex::new(d),
        native,
        rx,
        provider,
        seen,
        src: SourceRef { tag: 1, serial },
    }
}

/// The bridge's practice mail window, read once (no native source).
fn bridge_world() -> (Mutex<Desktop>, SharedSources, Mirror) {
    let native = SharedSources::default();
    let mut d = Desktop::new();
    let seen = read(&mut d, &[mail_window()], Some(&native));
    (Mutex::new(d), native, seen)
}

// ---- the input stand-in -----------------------------------------------------

#[derive(Default)]
struct Env {
    active: Mutex<bool>,
    /// What `shortcut` answers: whether the source's window has focus.
    unfocused: Mutex<bool>,
    presses: Mutex<Vec<u64>>,
    /// The seq and name each press was told to expect.
    pressed_as: Mutex<Vec<(u64, String)>>,
    /// How long `user_active_since` takes (the clock is paused in tests).
    check_takes: Mutex<std::time::Duration>,
    shortcuts: Mutex<Vec<(SourceRef, String)>>,
    /// What `press_node` answers instead of Ok.
    press_error: Mutex<Option<HelperError>>,
    active_checks: Mutex<usize>,
}

impl Env {
    fn presses(&self) -> Vec<u64> {
        self.presses.lock().unwrap().clone()
    }
    fn shortcuts(&self) -> Vec<(SourceRef, String)> {
        self.shortcuts.lock().unwrap().clone()
    }
    fn no_input(&self) {
        assert!(self.presses().is_empty(), "pressed {:?}", self.presses());
        assert!(self.shortcuts().is_empty(), "keys {:?}", self.shortcuts());
    }
}

#[async_trait]
impl InvokeEnv for Env {
    fn now_unix_ms(&self) -> u64 {
        NOW_MS
    }
    async fn user_active_since(&self, _t: Instant) -> Result<bool, HelperError> {
        *self.active_checks.lock().unwrap() += 1;
        let takes = *self.check_takes.lock().unwrap();
        tokio::time::sleep(takes).await;
        Ok(*self.active.lock().unwrap())
    }
    async fn press_node(&self, id: u64, seq: u64, name: &str) -> Result<(), HelperError> {
        if let Some(e) = self.press_error.lock().unwrap().clone() {
            return Err(e);
        }
        self.presses.lock().unwrap().push(id);
        self.pressed_as
            .lock()
            .unwrap()
            .push((seq, name.to_string()));
        Ok(())
    }
    async fn shortcut(&self, src: &SourceRef, combo: &str) -> Result<bool, HelperError> {
        if *self.unfocused.lock().unwrap() {
            return Ok(false);
        }
        self.shortcuts
            .lock()
            .unwrap()
            .push((src.clone(), combo.to_string()));
        Ok(true)
    }
}

/// What agentd sends after judging `action` on `node` in `seen`, as read.
fn inv(seen: &Mirror, node: Option<u64>, action: &str) -> PapInvoke {
    PapInvoke {
        node,
        action: action.into(),
        params: json!({}),
        change_id: Uuid::new_v4(),
        pap_seq: seen.seq(),
        risk: Risk::Read,
        wait_for: None,
        timeout_ms: 2000,
        press_unchecked: false,
    }
}

/// `i`, judged `risk` (and said yes to, when it asks).
fn judged(mut i: PapInvoke, risk: Risk) -> PapInvoke {
    i.risk = risk;
    i
}

async fn run(w: &World, env: &Env, ids: &RequestIds, i: PapInvoke) -> PapInvokeOutcome {
    invoke(&w.desktop, &w.native, ids, env, i)
        .await
        .expect("an outcome")
}

/// The invokes the provider got so far.
fn sent(rx: &mut mpsc::Receiver<pb::Invoke>) -> Vec<pb::Invoke> {
    let mut out = Vec::new();
    while let Ok(i) = rx.try_recv() {
        out.push(i);
    }
    out
}

/// Answers the next invoke the provider gets, as the provider would.
async fn answer_next(
    rx: &mut mpsc::Receiver<pb::Invoke>,
    provider: &mut Provider,
    native: &SharedSources,
    status: pb::InvokeStatus,
    token: Option<Vec<u8>>,
) {
    let i = rx.recv().await.expect("an invoke");
    let f = provider.frame(Body::InvokeResult(pb::InvokeResult {
        request_id: i.request_id,
        status: status as i32,
        result_seq: provider.seq + 1,
        undo_token: token,
        message: None,
    }));
    let mut sources = native.lock().unwrap();
    let s = sources.get_mut(1).expect("the source");
    assert!(matches!(s.take(&f), Taken::Applied(_)));
}

// ---- the brief's tests ------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn timeout_falls_back_to_shortcut_then_point() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let window = named(&w.seen, "Practice Mail");
    let new_note = keyed(&w.seen, "notes.new");

    // A read verb with a shortcut: after the timeout, its key.
    let start = tokio::time::Instant::now();
    let out = run(&w, &env, &ids, inv(&w.seen, Some(window), "doc.outline")).await;
    assert_eq!(out, PapInvokeOutcome::FellBack(Fallback::Shortcut));
    assert!(start.elapsed() >= std::time::Duration::from_millis(2000));
    assert_eq!(env.shortcuts(), vec![(w.src.clone(), "Ctrl+S".to_string())]);
    assert!(env.presses().is_empty());
    let got = sent(&mut w.rx);
    assert_eq!(got.len(), 1, "sent once, never again");
    assert_eq!(
        (got[0].node, got[0].action),
        (None, 100),
        "an app verb takes no node"
    );

    // A plain press without one: a click at its centre.
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::FellBack(Fallback::Point));
    assert_eq!(env.presses(), vec![new_note]);
    assert_eq!(
        env.pressed_as.lock().unwrap().clone(),
        vec![(w.seen.seq(), "New note".to_string())],
        "pressed only while it is the node that was judged"
    );
    let got = sent(&mut w.rx);
    assert_eq!(
        (got[0].node, got[0].action),
        (Some(2), 1),
        "the provider's own id"
    );

    // With the window not focused the key would go elsewhere: no key.
    *env.unfocused.lock().unwrap() = true;
    let out = run(&w, &env, &ids, inv(&w.seen, Some(window), "doc.outline")).await;
    assert!(
        matches!(out, PapInvokeOutcome::Failed(_)),
        "nothing to click for a verb: {out:?}"
    );
    assert_eq!(env.shortcuts().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn bridge_node_falls_back_at_once() {
    let (desktop, native, seen) = bridge_world();
    let env = Env::default();
    let ids = RequestIds::new();
    let to = named(&seen, "To");
    let start = tokio::time::Instant::now();
    let out = invoke(&desktop, &native, &ids, &env, inv(&seen, Some(to), "press"))
        .await
        .unwrap();
    assert_eq!(out, PapInvokeOutcome::FellBack(Fallback::Point));
    assert_eq!(start.elapsed(), std::time::Duration::ZERO, "no wait");
    assert_eq!(env.presses(), vec![to]);
    // A bridge node has no app verbs.
    let out = invoke(
        &desktop,
        &native,
        &ids,
        &env,
        inv(&seen, Some(to), "doc.outline"),
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        PapInvokeOutcome::Refused("I can't do that on screen.".into())
    );
    assert_eq!(env.presses().len(), 1);
}

#[tokio::test]
async fn invoke_carries_unix_deadline_and_no_wait_for() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::starting_at(70_000);
    let new_note = keyed(&w.seen, "notes.new");
    let mut i = inv(&w.seen, Some(new_note), "press");
    i.timeout_ms = 1500;
    i.wait_for = Some("node save enabled".into());
    let change_id = i.change_id;
    let next = w.desktop.lock().unwrap().next_seq();
    let (out, ()) = tokio::join!(invoke(&w.desktop, &w.native, &ids, &env, i), async {
        // Peek at what was sent, then answer it.
        let got = loop {
            if let Ok(i) = w.rx.try_recv() {
                break i;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(got.deadline_unix_ms, NOW_MS + 1500);
        assert_eq!(got.request_id, 70_000);
        assert_eq!(got.change_id, change_id.to_string());
        assert_eq!((got.node, got.action), (Some(2), 1));
        assert!(
            !has_field(&prost::Message::encode_to_vec(&got), 6),
            "no wait_for on the wire"
        );
        let f = w.provider.frame(Body::InvokeResult(pb::InvokeResult {
            request_id: got.request_id,
            status: pb::InvokeStatus::Done as i32,
            // This very frame shows it.
            result_seq: w.provider.seq + 1,
            undo_token: Some(vec![1, 2, 3]),
            message: None,
        }));
        let mut sources = w.native.lock().unwrap();
        assert!(matches!(
            sources.get_mut(1).unwrap().take(&f),
            Taken::Applied(_)
        ));
    });
    assert_eq!(
        out.unwrap(),
        PapInvokeOutcome::Done {
            result_seq: next,
            undo_token: Some(vec![1, 2, 3])
        }
    );
    env.no_input();
}

/// True when the protobuf bytes have a field `n` at the top level.
fn has_field(mut b: &[u8], n: u64) -> bool {
    fn varint(b: &mut &[u8]) -> u64 {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = b[0];
            *b = &b[1..];
            v |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
        }
        v
    }
    while !b.is_empty() {
        let key = varint(&mut b);
        if key >> 3 == n {
            return true;
        }
        match key & 7 {
            0 => {
                varint(&mut b);
            }
            1 => b = &b[8..],
            2 => {
                let len = varint(&mut b) as usize;
                b = &b[len..];
            }
            5 => b = &b[4..],
            _ => panic!("bad wire type"),
        }
    }
    false
}

#[tokio::test(start_paused = true)]
async fn late_send_hands_over_never_falls_back() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let window = named(&w.seen, "Practice Mail");
    for (verb, risk) in [
        ("mail.send_now", Risk::Send),
        ("mail.discard", Risk::Delete),
    ] {
        let out = run(
            &w,
            &env,
            &ids,
            judged(inv(&w.seen, Some(window), verb), risk),
        )
        .await;
        assert!(
            matches!(out, PapInvokeOutcome::HandOver(_)),
            "{verb}: {out:?}"
        );
    }
    assert_eq!(sent(&mut w.rx).len(), 2, "each sent once");
    env.no_input();
    assert_eq!(*env.active_checks.lock().unwrap(), 0, "not even looked for");

    // A bridge button that sends is never clicked either.
    let (desktop, native, seen) = bridge_world();
    let send = named(&seen, "Send");
    let i = judged(inv(&seen, Some(send), "press"), Risk::Send);
    let out = invoke(&desktop, &native, &ids, &env, i).await.unwrap();
    assert!(matches!(out, PapInvokeOutcome::HandOver(_)), "{out:?}");
    env.no_input();
}

#[tokio::test(start_paused = true)]
async fn late_change_fails_without_input() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let window = named(&w.seen, "Practice Mail");
    let mut i = judged(inv(&w.seen, Some(window), "doc.rename"), Risk::Change);
    i.params = json!({ "name": "Draft" });
    let out = run(&w, &env, &ids, i).await;
    assert_eq!(out, PapInvokeOutcome::Failed(TIMED_OUT.into()));
    assert_eq!(
        TIMED_OUT,
        "It didn't answer in time; it may or may not have happened."
    );
    env.no_input();
    let got = sent(&mut w.rx);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].params.len(), 1);
    assert_eq!(got[0].params[0].name, "name");
    assert_eq!(
        got[0].params[0].value,
        Some(pb::param_value::Value::Text("Draft".into()))
    );
}

#[tokio::test(start_paused = true)]
async fn fallback_pauses_when_student_typed() {
    let mut w = world();
    let env = Env::default();
    *env.active.lock().unwrap() = true;
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::Paused);
    env.no_input();
    assert_eq!(sent(&mut w.rx).len(), 1);
    // A bridge node too, with no invoke to wait for.
    let (desktop, native, seen) = bridge_world();
    let out = invoke(
        &desktop,
        &native,
        &ids,
        &env,
        inv(&seen, Some(named(&seen, "To")), "press"),
    )
    .await
    .unwrap();
    assert_eq!(out, PapInvokeOutcome::Paused);
    env.no_input();
}

// ---- the rulings' tests -----------------------------------------------------

#[tokio::test]
async fn an_answered_invoke_is_done_refused_or_failed() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    for (status, want) in [
        (
            pb::InvokeStatus::Refused,
            PapInvokeOutcome::Refused("The app didn't do it.".into()),
        ),
        (
            pb::InvokeStatus::Failed,
            PapInvokeOutcome::Failed("The app couldn't do it.".into()),
        ),
    ] {
        let i = inv(&w.seen, Some(new_note), "press");
        let (out, ()) = tokio::join!(
            invoke(&w.desktop, &w.native, &ids, &env, i),
            answer_next(&mut w.rx, &mut w.provider, &w.native, status, None)
        );
        assert_eq!(out.unwrap(), want);
    }
    env.no_input();
}

#[tokio::test]
async fn what_the_compositor_refuses_is_never_done_another_way() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    for (why, want) in [
        (Refusal::Gone, PapInvokeOutcome::Gone),
        (
            Refusal::NoAct,
            PapInvokeOutcome::Refused("I'm not allowed to do things in that app.".into()),
        ),
        (
            Refusal::Locked,
            PapInvokeOutcome::Refused("The screen is locked, so I didn't do it.".into()),
        ),
    ] {
        let i = inv(&w.seen, Some(new_note), "press");
        let (out, ()) = tokio::join!(invoke(&w.desktop, &w.native, &ids, &env, i), async {
            let i = w.rx.recv().await.expect("an invoke");
            let mut sources = w.native.lock().unwrap();
            let s = sources.get_mut(1).expect("the source");
            s.refuse(i.request_id, why);
        });
        assert_eq!(out.unwrap(), want);
    }
    let i = inv(&w.seen, Some(new_note), "press");
    let (out, ()) = tokio::join!(invoke(&w.desktop, &w.native, &ids, &env, i), async {
        let i = w.rx.recv().await.expect("an invoke");
        let mut sources = w.native.lock().unwrap();
        let s = sources.get_mut(1).expect("the source");
        s.refuse(i.request_id, Refusal::RateLimited);
    });
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Refused(_)));
    assert!(sent(&mut w.rx).is_empty(), "never sent again");
    env.no_input();
}

/// A scene that goes, or whose app may not be seen any more, while the app
/// is being asked: the asker doesn't wait on, it is asked once, and no change
/// is done another way.
#[tokio::test(start_paused = true)]
async fn losing_a_ring_during_an_invoke_ends_it_at_once_and_unrepeated() {
    for lost in ["removed", "rights"] {
        let mut w = world();
        let env = Env::default();
        let ids = RequestIds::new();
        let new_note = keyed(&w.seen, "notes.new");
        let i = judged(inv(&w.seen, Some(new_note), "press"), Risk::Change);
        let began = tokio::time::Instant::now();
        let (out, ()) = tokio::join!(invoke(&w.desktop, &w.native, &ids, &env, i), async {
            w.rx.recv().await.expect("an invoke");
            let mut all = w.native.lock().unwrap();
            if lost == "removed" {
                all.remove(1);
            } else {
                all.get_mut(1).unwrap().stop_reading();
            }
        });
        assert_eq!(
            out.unwrap(),
            PapInvokeOutcome::Failed(TIMED_OUT.into()),
            "{lost}: it may have happened"
        );
        assert!(began.elapsed() < std::time::Duration::from_millis(2000));
        assert!(sent(&mut w.rx).is_empty(), "{lost}: asked once");
        env.no_input();
        // What was seen before names nothing now.
        let again = judged(inv(&w.seen, Some(new_note), "press"), Risk::Change);
        let out = run(&w, &env, &ids, again).await;
        assert_eq!(out, PapInvokeOutcome::Gone, "{lost}");
        env.no_input();
    }
}

#[tokio::test]
async fn a_gone_node_is_gone_never_a_bridge_node_with_its_key() {
    // The provider's button carries the key the bridge's Send has.
    let native = SharedSources::default();
    let (tx, mut rx) = mpsc::channel(8);
    let mut s = NativeSource::window(1, APP.into(), 1 | 2 | 4, tx);
    let (mut nodes, actions) = mail_nodes();
    nodes[1].key = Some("send-btn".into());
    nodes[1].name = "Draft".into();
    for f in Provider::new().snapshot(nodes, actions) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    add(&native, 1, s);
    let mut d = Desktop::new();
    let seen = read(&mut d, &[mail_window()], Some(&native));
    let old = keyed(&seen, "send-btn");
    let desktop = Mutex::new(d);
    let env = Env::default();
    let ids = RequestIds::new();

    // The app goes: its node is gone at once, before any read.
    assert!(native.lock().unwrap().remove(1).is_some());
    let out = invoke(
        &desktop,
        &native,
        &ids,
        &env,
        inv(&seen, Some(old), "press"),
    )
    .await
    .unwrap();
    assert_eq!(out, PapInvokeOutcome::Gone);
    // And after the bridge reads the window (its Send is [send-btn] now).
    let now = read(
        &mut desktop.lock().unwrap(),
        &[mail_window()],
        Some(&native),
    );
    let bridge_send = keyed(&now, "send-btn");
    assert_ne!(bridge_send, old);
    let out = invoke(
        &desktop,
        &native,
        &ids,
        &env,
        inv(&seen, Some(old), "press"),
    )
    .await
    .unwrap();
    assert_eq!(out, PapInvokeOutcome::Gone);
    env.no_input();
    assert!(rx.try_recv().is_err(), "nothing was sent");
    // An id no read ever handed out is gone too.
    let out = invoke(&desktop, &native, &ids, &env, inv(&seen, Some(1), "press"))
        .await
        .unwrap();
    assert_eq!(out, PapInvokeOutcome::Gone);
}

#[tokio::test]
async fn a_node_the_provider_dropped_is_gone() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    // The provider's tree loses "New note" (a dialog closed).
    let (mut nodes, actions) = mail_nodes();
    nodes[0].children = vec![3];
    nodes.remove(1);
    let new = {
        let mut m = Mirror::from_tree(0, 1, nodes, None);
        m.set_actions(actions);
        m
    };
    let d = diff(&w.provider.tree, &new, &mut w.provider.strings);
    w.provider.tree = new;
    let f = w.provider.frame(Body::Diff(d));
    assert!(matches!(
        w.native.lock().unwrap().get_mut(1).unwrap().take(&f),
        Taken::Applied(_)
    ));
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::Gone);
    env.no_input();
    assert!(sent(&mut w.rx).is_empty());
}

#[tokio::test]
async fn see_only_nodes_get_no_verb_but_scrolling() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let rules = named(&w.seen, "Rules");
    let switch = named(&w.seen, "Auto-send");
    // The merged tree keeps the provider's bit.
    let n = w.seen.node(rules).unwrap();
    assert!(n.states.contains(States::SEE_ONLY));
    for node in [switch, rules] {
        let out = run(&w, &env, &ids, inv(&w.seen, Some(node), "press")).await;
        assert_eq!(out, PapInvokeOutcome::Refused(SEE_ONLY_WORDS.into()));
    }
    assert!(sent(&mut w.rx).is_empty(), "not invoked");
    env.no_input();
    // Scrolling it into view changes nothing: it is sent.
    let i = inv(&w.seen, Some(rules), "scroll_into_view");
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
}

#[test]
fn input_never_lands_in_see_only_or_settings() {
    let native = SharedSources::default();
    let (s, _rx, _p) = mail_source();
    let serial = s.serial;
    add(&native, 1, s);
    let sources = native.lock().unwrap();
    let windows = [mail_window(), settings_window()];
    let at = |x, y| Some(Point { x, y });
    // Inside the see-only part (200,100 in the window at 100,50).
    assert_eq!(
        input_refusal(&windows, &sources, at(320.0, 170.0)),
        Some(SEE_ONLY_WORDS)
    );
    // Its switch, under it.
    assert_eq!(
        input_refusal(&windows, &sources, at(315.0, 165.0)),
        Some(SEE_ONLY_WORDS)
    );
    // "New note" is fine.
    assert_eq!(input_refusal(&windows, &sources, at(150.0, 80.0)), None);
    // Anywhere in a Settings window, whatever reads it.
    assert_eq!(
        input_refusal(&windows, &sources, at(900.0, 200.0)),
        Some(SETTINGS_WORDS)
    );
    assert_eq!(
        SETTINGS_WORDS,
        "Settings is yours to change, so I didn't touch it."
    );
    // Off every window.
    assert_eq!(input_refusal(&windows, &sources, at(50.0, 800.0)), None);
    // Typing goes to the focused window: the mail window, fine...
    assert_eq!(input_refusal(&windows, &sources, None), None);
    // ...but not once Settings has focus.
    let mut front = settings_window();
    front.state = 1;
    front.stacking = 0;
    let mut back = mail_window();
    back.state = 0;
    back.stacking = 1;
    assert_eq!(
        input_refusal(&[back, front], &sources, None),
        Some(SETTINGS_WORDS)
    );
    // The source's window has focus; with Settings in front it hasn't.
    let me = SourceRef { tag: 1, serial };
    assert!(source_window_focused(&windows, &sources, &me));
    let mut back = mail_window();
    back.state = 0;
    assert!(!source_window_focused(&[back], &sources, &me));
    let other = SourceRef { serial: 0, ..me };
    assert!(!source_window_focused(&windows, &sources, &other));
}

#[test]
fn input_never_lands_in_an_app_without_act() {
    // Task 24: the compositor says the app may be read, not used. No
    // click or key lands in its window, however the window is read (a
    // bridge press, a fallback click after an invoke that wasn't answered).
    let native = SharedSources::default();
    let (mut s, _rx, _p) = mail_source();
    s.rights = 1 | 2;
    add(&native, 1, s);
    let sources = native.lock().unwrap();
    let windows = [mail_window(), settings_window()];
    let at = |x, y| Some(Point { x, y });
    // "New note", fine with act, is refused without it.
    assert_eq!(
        input_refusal(&windows, &sources, at(150.0, 80.0)),
        Some(NO_ACT_WORDS)
    );
    // Keys go to the focused window: the same.
    assert_eq!(input_refusal(&windows, &sources, None), Some(NO_ACT_WORDS));
    // Off its window nothing changes.
    assert_eq!(input_refusal(&windows, &sources, at(50.0, 800.0)), None);
    drop(sources);
    // act given again (scene_rights): it may.
    native.lock().unwrap().get_mut(1).unwrap().rights = 1 | 2 | 4;
    let sources = native.lock().unwrap();
    assert_eq!(input_refusal(&windows, &sources, at(150.0, 80.0)), None);
}

#[test]
fn teach_follows_the_scene_rights() {
    let (mut s, _rx, _p) = mail_source();
    assert!(!s.may_teach(), "teach wasn't given");
    s.rights |= 16;
    assert!(s.may_teach());
    let (tx, _rx) = mpsc::channel(1);
    let shell = NativeSource::shell(
        "dock".into(),
        RectI {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        },
        1 | 2 | 16,
        tx,
    );
    assert!(!shell.may_teach(), "never over the shell's own surfaces");
}

#[test]
fn request_ids_start_somewhere_new_and_never_repeat() {
    let firsts: Vec<u64> = (0..4).map(|_| RequestIds::new().take()).collect();
    for f in &firsts {
        assert!((1 << 16..1 << 32).contains(f), "{f}");
    }
    assert!(firsts.windows(2).any(|w| w[0] != w[1]), "{firsts:?}");
    let ids = RequestIds::starting_at(5);
    assert_eq!((ids.take(), ids.take()), (5, 6));
    // They stay within what a page's JSON number holds exactly.
    let ids = RequestIds::starting_at((1 << 53) - 1);
    assert_eq!(ids.take(), (1 << 53) - 1);
    let next = ids.take();
    assert!((1..1 << 53).contains(&next), "{next}");
}

#[tokio::test]
async fn an_app_verb_without_a_node_needs_one_window_with_it() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let i = inv(&w.seen, None, "doc.outline");
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
    // A standard verb needs a node; an unknown verb is refused.
    for (node, verb) in [
        (None, "press"),
        (None, "doc.frobnicate"),
        (None, "frobnicate"),
    ] {
        let out = run(&w, &env, &ids, inv(&w.seen, node, verb)).await;
        assert_eq!(
            out,
            PapInvokeOutcome::Refused("I can't do that on screen.".into()),
            "{verb}"
        );
    }
    // Params that don't fit the verb are refused before anything is sent.
    let mut i = inv(&w.seen, None, "doc.rename");
    i.params = json!({ "name": 5 });
    let out = run(&w, &env, &ids, i).await;
    assert!(matches!(out, PapInvokeOutcome::Refused(_)), "{out:?}");
    assert!(sent(&mut w.rx).is_empty());
}

#[tokio::test]
async fn a_tabs_verb_runs_only_in_the_tab_it_was_chosen_from() {
    // A window of two workbooks, as the app host merges them: each Tab node
    // offers its own page's `sheet.insert_row`, at an index of its own.
    const TAB: [u32; 2] = [(1 << 16) | 100, (2 << 16) | 100];
    let tab = |n: u64| Node {
        name: "Marks".into(),
        key: Some(format!("tab.{n}")),
        actions: vec![TAB[n as usize]],
        ..Node::new(10 + n, Role::Tab)
    };
    let nodes = vec![
        Node {
            bounds: rect(0, 0, 480, 360),
            children: vec![10, 11],
            ..Node::new(1, Role::GenericContainer)
        },
        tab(0),
        tab(1),
    ];
    let actions = TAB.map(|index| Action {
        index,
        id: "sheet.insert_row".into(),
        label: "Insert row".into(),
        params: vec![],
        risk: Risk::Change,
        undo: UndoKind::App,
        shortcut: None,
    });
    let (tx, mut rx) = mpsc::channel(8);
    let mut s = NativeSource::window(1, APP.into(), 1 | 2 | 4, tx);
    let mut provider = Provider::new();
    for f in provider.snapshot(nodes, actions.to_vec()) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    let native = SharedSources::default();
    add(&native, 1, s);
    let mut d = Desktop::new();
    let seen = read(&mut d, &[mail_window()], Some(&native));
    let desktop = Mutex::new(d);
    let (env, ids) = (Env::default(), RequestIds::new());
    let ask = |node| judged(inv(&seen, node, "sheet.insert_row"), Risk::Change);
    for n in [1, 0] {
        let node = keyed(&seen, &format!("tab.{n}"));
        let (out, got) = tokio::join!(
            invoke(&desktop, &native, &ids, &env, ask(Some(node))),
            async {
                let i = rx.recv().await.expect("an invoke");
                let f = provider.frame(Body::InvokeResult(pb::InvokeResult {
                    request_id: i.request_id,
                    status: pb::InvokeStatus::Done as i32,
                    result_seq: 0,
                    undo_token: None,
                    message: None,
                }));
                native.lock().unwrap().get_mut(1).unwrap().take(&f);
                i.action
            }
        );
        assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
        assert_eq!(got, TAB[n], "tab {n}'s verb went to tab {n}");
    }
    // With no tab named, or only the window, nothing says which: refused.
    let window = keyed(&seen, &format!("window.{APP}"));
    for node in [None, Some(window)] {
        let out = invoke(&desktop, &native, &ids, &env, ask(node)).await;
        assert!(matches!(out, Ok(PapInvokeOutcome::Refused(_))), "{out:?}");
    }
    assert!(sent(&mut rx).is_empty());
    env.no_input();
}

#[tokio::test]
async fn a_hidden_tabs_node_is_never_clicked_but_takes_its_verbs() {
    // Two workbooks, the second showing. The app sends a hidden page's nodes
    // offscreen and with no bounds, so a click by position finds nothing to
    // land on: not its Save, not a password field (whose offscreen state
    // alone wouldn't stop it).
    let hidden = States::ENABLED | States::OFFSCREEN;
    let page = |n: u64, states: States, shows: bool| {
        let at = |y| rect(10, y, 100, 30).filter(|_| shows);
        let node = |id: u64, key: &str, role, states, y| Node {
            name: key.into(),
            key: Some(format!("{key}.{n}")),
            states,
            bounds: at(y),
            actions: vec![1],
            ..Node::new(id, role)
        };
        vec![
            Node {
                name: "Marks".into(),
                key: Some(format!("tab.{n}")),
                children: vec![n * 10 + 21],
                ..Node::new(10 + n, Role::Tab)
            },
            Node {
                name: "Marks".into(),
                states,
                bounds: rect(0, 40, 480, 320).filter(|_| shows),
                children: vec![n * 10 + 22, n * 10 + 23],
                ..Node::new(n * 10 + 21, Role::Document)
            },
            node(n * 10 + 22, "save", Role::Button, states, 50),
            node(
                n * 10 + 23,
                "pin",
                Role::PasswordInput,
                states | States::SECURE,
                90,
            ),
        ]
    };
    let mut nodes = vec![Node {
        bounds: rect(0, 0, 480, 360),
        children: vec![10, 11],
        ..Node::new(1, Role::GenericContainer)
    }];
    nodes.extend(page(0, hidden, false));
    nodes.extend(page(1, States::ENABLED, true));
    let (tx, mut rx) = mpsc::channel(8);
    let mut s = NativeSource::window(1, APP.into(), 1 | 2 | 4, tx);
    let mut provider = Provider::new();
    for f in provider.snapshot(nodes, vec![]) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    let native = SharedSources::default();
    add(&native, 1, s);
    let mut d = Desktop::new();
    let windows = [mail_window()];
    let seen = read(&mut d, &windows, Some(&native));

    let never_show = NeverShow::default();
    let view = View {
        windows: &windows,
        screens: SCREENS,
        never_show: &never_show,
        scope_of: &no_scope,
        system_prompt: false,
        protected: &[],
        native: Some(&native),
    };
    let reader = FixtureAtspi::from_json(&mail_fixture()).expect("fixture");
    let mut tree = AtspiTree::new(reader, windows.to_vec());
    let save = keyed(&seen, "save.0");
    for key in ["save.0", "pin.0"] {
        for r in [key.to_string(), format!("#{}", keyed(&seen, key))] {
            let e = d.ref_now(Some(&mut tree), &view, &r, Some(seen.seq()));
            assert!(e.is_none(), "{r}: {e:?}");
        }
    }
    let e = d.ref_now(Some(&mut tree), &view, "save.1", Some(seen.seq()));
    assert_eq!(e.unwrap().frame, r(110.0, 100.0, 100.0, 30.0));

    // Its Save is still pressed by name.
    let desktop = Mutex::new(d);
    let (env, ids) = (Env::default(), RequestIds::new());
    let (out, ()) = tokio::join!(
        invoke(
            &desktop,
            &native,
            &ids,
            &env,
            judged(inv(&seen, Some(save), "press"), Risk::Change)
        ),
        answer_next(
            &mut rx,
            &mut provider,
            &native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
    env.no_input();
}

#[test]
fn invoke_runs_on_any_thread() {
    // The helper's `pap_invoke` is an async-trait method: its future must
    // be Send, so no lock is held across a wait.
    fn send<T: Send>(_: &T) {}
    let w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let f = invoke(
        &w.desktop,
        &w.native,
        &ids,
        &env,
        inv(&w.seen, None, "doc.outline"),
    );
    send(&f);
}

// ---- what was approved is what is done ------------------------------------

/// The provider's tree as `mail_nodes()` changed by `edit`, sent as a diff.
fn change_tree(w: &mut World, edit: impl FnOnce(&mut Vec<Node>, &mut Vec<Action>)) {
    let (mut nodes, mut actions) = mail_nodes();
    edit(&mut nodes, &mut actions);
    let new = {
        let mut m = Mirror::from_tree(0, 1, nodes, None);
        m.set_actions(actions);
        m
    };
    let d = diff(&w.provider.tree, &new, &mut w.provider.strings);
    w.provider.tree = new;
    let f = w.provider.frame(Body::Diff(d));
    assert!(matches!(
        w.native.lock().unwrap().get_mut(1).unwrap().take(&f),
        Taken::Applied(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn a_node_relabelled_send_after_the_read_is_refused_unsent() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    // The model saw "New note" (a read: it just happens). Before the
    // invoke, the app calls it "Send".
    change_tree(&mut w, |nodes, _| nodes[1].name = "Send".into());
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::Refused(CHANGED.into()));
    assert_eq!(CHANGED, "It changed since you saw it, so I didn't do it.");
    assert!(sent(&mut w.rx).is_empty(), "never sent");
    env.no_input();
    // Any other new name: not the node that was judged either.
    change_tree(&mut w, |nodes, _| nodes[1].name = "Newer note".into());
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::Refused(CHANGED.into()));
    assert!(sent(&mut w.rx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_app_verb_whose_risk_went_up_is_refused_unsent() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let window = named(&w.seen, "Practice Mail");
    // `doc.outline` was a read when judged; now the app says it sends.
    change_tree(&mut w, |_, actions| actions[0].risk = Risk::Send);
    let out = run(&w, &env, &ids, inv(&w.seen, Some(window), "doc.outline")).await;
    assert_eq!(out, PapInvokeOutcome::Refused(CHANGED.into()));
    let out = run(&w, &env, &ids, inv(&w.seen, None, "doc.outline")).await;
    assert_eq!(out, PapInvokeOutcome::Refused(CHANGED.into()), "no node");
    assert!(sent(&mut w.rx).is_empty());
    env.no_input();
    // Judged a send (and said yes to), it goes.
    let i = judged(inv(&w.seen, Some(window), "doc.outline"), Risk::Send);
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
}

/// agentd and the helper read an action's words through the same cut
/// (`pap_tree::wire_text`): a label that differs only past the cut reads
/// the same on both sides, so it is never refused as "changed".
#[tokio::test(start_paused = true)]
async fn a_label_cut_on_the_wire_is_not_changed() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let window = named(&w.seen, "Practice Mail");
    // The wire cuts it just inside "Sender": the helper's copy ends "Send".
    let long = format!("{} Sender", "a".repeat(pap_schema::MAX_STRING_BYTES - 5));
    let label = long.clone();
    change_tree(&mut w, move |_, actions| actions[0].label = label);
    // agentd judged the whole label (a read verb).
    let risk = Risk::Read.max(pap_tree::plutos_risk("doc.outline", &long, ""));
    assert_eq!(risk, Risk::Send, "read as the wire carries it");
    let i = judged(inv(&w.seen, Some(window), "doc.outline"), risk);
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_verb_index_that_became_another_verb_is_refused_unsent() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let window = named(&w.seen, "Practice Mail");
    // Index 100 was `doc.outline`; the app now says it is `doc.print`.
    change_tree(&mut w, |_, actions| actions[0].id = "doc.print".into());
    for node in [Some(window), None] {
        let out = run(&w, &env, &ids, inv(&w.seen, node, "doc.outline")).await;
        assert_eq!(out, PapInvokeOutcome::Refused(CHANGED.into()), "{node:?}");
    }
    assert!(sent(&mut w.rx).is_empty());
    env.no_input();
}

#[tokio::test]
async fn a_tree_the_helper_no_longer_keeps_is_gone() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    let mut i = inv(&w.seen, Some(new_note), "press");
    i.pap_seq = w.seen.seq() + 1000;
    assert_eq!(run(&w, &env, &ids, i).await, PapInvokeOutcome::Gone);
    assert!(sent(&mut w.rx).is_empty());
    env.no_input();
}

#[tokio::test]
async fn a_settings_window_takes_no_named_action_but_scrolling() {
    let native = SharedSources::default();
    let (tx, mut rx) = mpsc::channel(8);
    let mut s = NativeSource::window(2, SETTINGS.into(), 1 | 2 | 4, tx);
    let mut provider = Provider::new();
    let (nodes, actions) = mail_nodes();
    for f in provider.snapshot(nodes, actions) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    add(&native, 2, s);
    let mut d = Desktop::new();
    let seen = read(&mut d, &[settings_window()], Some(&native));
    let desktop = Mutex::new(d);
    let env = Env::default();
    let ids = RequestIds::new();
    let refused = PapInvokeOutcome::Refused(SETTINGS_WORDS.into());
    let window = named(&seen, "Settings");
    for i in [
        inv(&seen, Some(keyed(&seen, "notes.new")), "press"),
        inv(&seen, Some(window), "doc.outline"),
        inv(&seen, None, "doc.outline"),
    ] {
        let out = invoke(&desktop, &native, &ids, &env, i).await.unwrap();
        assert_eq!(out, refused);
    }
    assert!(rx.try_recv().is_err(), "nothing sent");
    env.no_input();
    // Scrolling changes nothing: it is sent.
    let i = inv(&seen, Some(named(&seen, "Rules")), "scroll_into_view");
    let invoke_it = invoke(&desktop, &native, &ids, &env, i);
    let answer = async {
        let got = rx.recv().await.expect("an invoke");
        let f = provider.frame(Body::InvokeResult(pb::InvokeResult {
            request_id: got.request_id,
            status: pb::InvokeStatus::Done as i32,
            result_seq: 1,
            undo_token: None,
            message: None,
        }));
        let mut sources = native.lock().unwrap();
        assert!(matches!(
            sources.get_mut(2).unwrap().take(&f),
            Taken::Applied(_)
        ));
    };
    let (out, ()) = tokio::join!(invoke_it, answer);
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
}

#[tokio::test(start_paused = true)]
async fn no_input_starts_after_agentd_stops_waiting() {
    use pikko_agent::computer::pap::INVOKE_INPUT_BY;
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    // 2 s for the app, then checks that take 11 s: past INVOKE_INPUT_BY.
    *env.check_takes.lock().unwrap() = std::time::Duration::from_secs(11);
    assert_eq!(INVOKE_INPUT_BY, std::time::Duration::from_secs(12));
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::Failed(TIMED_OUT.into()));
    env.no_input();
    assert_eq!(sent(&mut w.rx).len(), 1);
    // A bridge press whose checks run late: not pressed either.
    let (desktop, native, seen) = bridge_world();
    *env.check_takes.lock().unwrap() = std::time::Duration::from_secs(13);
    let i = inv(&seen, Some(named(&seen, "To")), "press");
    let out = invoke(&desktop, &native, &ids, &env, i).await.unwrap();
    assert_eq!(out, PapInvokeOutcome::Failed(TIMED_OUT.into()));
    env.no_input();
    // In time, it is.
    *env.check_takes.lock().unwrap() = std::time::Duration::from_secs(9);
    let out = run(&w, &env, &ids, inv(&w.seen, Some(new_note), "press")).await;
    assert_eq!(out, PapInvokeOutcome::FellBack(Fallback::Point));
}

// ---- Task 5 carries -----------------------------------------------------------

#[tokio::test]
async fn a_windows_own_name_counts_for_risk_on_neither_side() {
    use pap_tree::Refs;
    use pikko_agent::computer::ComputerAction;
    use pikko_agent::computer::rules::plan_pap;
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    // The app calls its window "Send now", and offers a press on it.
    change_tree(&mut w, |nodes, _| {
        nodes[0].name = "Send now".into();
        nodes[0].states |= States::ENABLED;
        nodes[0].actions.push(1);
    });
    let seen = read(
        &mut w.desktop.lock().unwrap(),
        &[mail_window()],
        Some(&w.native),
    );
    let window = named(&seen, "Practice Mail");
    // agentd: the window's name is its title, which says nothing of a press.
    let act = ComputerAction::Act {
        node: format!("#{window}"),
        action: "press".into(),
        params: json!({}),
        wait_for: None,
    };
    let plan = plan_pap(&act, &seen, &Refs::new(&seen), &NeverShow::default()).unwrap();
    assert_eq!(plan.risk, Risk::Read);
    // The helper reads the same: it asks the app, never "it changed".
    let i = inv(&seen, Some(window), "press");
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
}

#[tokio::test]
async fn done_names_the_desktop_seq_not_the_apps() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    let next = w.desktop.lock().unwrap().next_seq();
    assert!(next > w.seen.seq());
    let i = inv(&w.seen, Some(new_note), "press");
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            Some(vec![7])
        )
    );
    // The provider's own seq is small; agentd only knows the desktop's.
    assert!(w.provider.seq < 10);
    assert_eq!(
        out.unwrap(),
        PapInvokeOutcome::Done {
            result_seq: next,
            undo_token: Some(vec![7])
        }
    );
    // The next read is a tree at or past it.
    let m = read(
        &mut w.desktop.lock().unwrap(),
        &[mail_window()],
        Some(&w.native),
    );
    assert!(m.seq() >= next);
}

#[tokio::test(start_paused = true)]
async fn done_waits_until_the_apps_tree_shows_it() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    let next = w.desktop.lock().unwrap().next_seq();
    let t = tokio::time::Instant::now();
    let i = inv(&w.seen, Some(new_note), "press");
    let native = w.native.clone();
    let (out, ()) = tokio::join!(invoke(&w.desktop, &w.native, &ids, &env, i), async {
        let i = w.rx.recv().await.expect("an invoke");
        // Done "from the frame after this one", which comes 300 ms later.
        let result = w.provider.frame(Body::InvokeResult(pb::InvokeResult {
            request_id: i.request_id,
            status: pb::InvokeStatus::Done as i32,
            result_seq: w.provider.seq + 2,
            undo_token: None,
            message: None,
        }));
        assert!(matches!(
            native.lock().unwrap().get_mut(1).unwrap().take(&result),
            Taken::Applied(_)
        ));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let f = w.provider.frame(Body::Settle(pb::Settle {
            busy: false,
            test_sent_unix_us: None,
        }));
        assert!(matches!(
            native.lock().unwrap().get_mut(1).unwrap().take(&f),
            Taken::Applied(_)
        ));
    });
    assert_eq!(
        out.unwrap(),
        PapInvokeOutcome::Done {
            result_seq: next,
            undo_token: None
        }
    );
    assert!(t.elapsed() >= std::time::Duration::from_millis(300));
    // An app whose tree never shows it by the deadline: done, at no seq.
    let i = inv(&w.seen, Some(new_note), "press");
    let (out, ()) = tokio::join!(invoke(&w.desktop, &w.native, &ids, &env, i), async {
        let i = w.rx.recv().await.expect("an invoke");
        let result = w.provider.frame(Body::InvokeResult(pb::InvokeResult {
            request_id: i.request_id,
            status: pb::InvokeStatus::Done as i32,
            result_seq: w.provider.seq + 50,
            undo_token: None,
            message: None,
        }));
        assert!(matches!(
            native.lock().unwrap().get_mut(1).unwrap().take(&result),
            Taken::Applied(_)
        ));
    });
    assert_eq!(
        out.unwrap(),
        PapInvokeOutcome::Done {
            result_seq: 0,
            undo_token: None
        }
    );
    env.no_input();
}

// ---- the files an action may change (Task 17a) ------------------------------

#[test]
fn files_are_the_windows_own_documents_and_tokens_stay_unknown() {
    let mut w = world();
    let (nodes, actions) = mail_nodes();
    let frames = w
        .provider
        .snapshot_with(nodes, actions, vec!["/home/s/Marks.xlsx".into()]);
    {
        let mut n = w.native.lock().unwrap();
        let s = n.get_mut(1).unwrap();
        for f in &frames {
            assert!(matches!(s.take(f), Taken::Applied(_)));
        }
    }
    // A new snapshot is a new tree (Task 26): the nodes are read again.
    w.seen = read(
        &mut w.desktop.lock().unwrap(),
        &[mail_window()],
        Some(&w.native),
    );
    let window = w
        .seen
        .iter()
        .find(|n| n.role == Role::Window)
        .expect("the mail window")
        .id;
    let q = PapFilesQuery {
        node: window,
        pap_seq: w.seen.seq(),
        tokens: vec!["tok1".into()],
    };
    let d = w.desktop.lock().unwrap();
    let got = files(&d, &w.native.lock().unwrap(), &q);
    assert_eq!(got.documents, vec!["/home/s/Marks.xlsx".to_string()]);
    // Only the app host can say which file a token is.
    assert_eq!(got.tokens, vec![None]);
    // A node the helper doesn't know: nothing, never another window's files.
    let got = files(
        &d,
        &w.native.lock().unwrap(),
        &PapFilesQuery { node: 999_999, ..q },
    );
    assert!(got.documents.is_empty());
    assert_eq!(got.tokens, vec![None]);
}

/// A window names its open files, not which tab has which: with several tabs
/// the answer says so, for a tab's node and any node in it.
#[test]
fn the_files_of_a_window_with_several_tabs_are_shared() {
    for (tabs, shared) in [(1, false), (2, true)] {
        let tab = |n: u64| Node {
            key: Some(format!("tab.{n}")),
            children: vec![20 + n],
            ..Node::new(10 + n, Role::Tab)
        };
        let mut nodes = vec![Node {
            bounds: rect(0, 0, 480, 360),
            children: std::iter::once(2)
                .chain((0..tabs).map(|n| 10 + n))
                .collect(),
            ..Node::new(1, Role::GenericContainer)
        }];
        // Office's own page, whose tab bar isn't a tab's page.
        nodes.push(Node {
            children: vec![3],
            ..Node::new(2, Role::RootWebArea)
        });
        nodes.push(Node {
            key: Some("tab.close".into()),
            ..Node::new(3, Role::Tab)
        });
        for n in 0..tabs {
            nodes.push(tab(n));
            nodes.push(Node {
                key: Some(format!("page.{n}")),
                ..Node::new(20 + n, Role::RootWebArea)
            });
        }
        let (tx, _rx) = mpsc::channel(8);
        let mut s = NativeSource::window(1, APP.into(), 1 | 2 | 4, tx);
        let mut provider = Provider::new();
        for f in provider.snapshot_with(nodes, vec![], vec!["/home/s/Marks.xlsx".into()]) {
            assert!(matches!(s.take(&f), Taken::Applied(_)));
        }
        let native = SharedSources::default();
        add(&native, 1, s);
        let mut d = Desktop::new();
        let seen = read(&mut d, &[mail_window()], Some(&native));
        let ask = |key: &str| {
            let q = PapFilesQuery {
                node: keyed(&seen, key),
                pap_seq: seen.seq(),
                tokens: vec![],
            };
            files(&d, &native.lock().unwrap(), &q)
        };
        for key in ["tab.0", "page.0"] {
            let got = ask(key);
            assert_eq!(got.documents, ["/home/s/Marks.xlsx"]);
            assert_eq!(got.shared, shared, "{key} of {tabs}");
        }
        assert!(!ask("tab.close").shared, "not in a tab's page");
    }
}

#[test]
fn a_bridge_window_names_no_files() {
    let (d, native, seen) = bridge_world();
    let window = seen.iter().find(|n| n.role == Role::Window).unwrap().id;
    let q = PapFilesQuery {
        node: window,
        pap_seq: seen.seq(),
        tokens: vec![],
    };
    let got = files(&d.lock().unwrap(), &native.lock().unwrap(), &q);
    assert!(got.documents.is_empty());
}

#[test]
fn input_needs_a_decided_right_in_a_text_loop_session() {
    // Task 24: a text-loop session tells the helper the rights it decided;
    // from then input lands only in a window whose app (its unit's) has
    // `act`, and never in one whose own app id isn't its unit's.
    let native = SharedSources::default();
    let sources = native.lock().unwrap();
    let windows = [mail_window(), settings_window()];
    let at = Some(Point { x: 150.0, y: 80.0 });
    let no_unit = |_: i32| None;
    let unit = |pid: i32| no_scope(pid);
    // Today's loop: the other rules only, but a window in no unit is
    // unproven for any input (Task 41 ruling).
    assert_eq!(
        input_refusal_with(&windows, &sources, at, None, &unit),
        None
    );
    assert_eq!(
        input_refusal_with(&windows, &sources, at, None, &no_unit),
        Some(UNPROVEN_WORDS)
    );
    let mut decided = Decided::new();
    // No answer yet: fail closed.
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &unit),
        Some(NO_ACT_WORDS)
    );
    decided.insert(APP.into(), 1 | 2 | 16);
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &unit),
        Some(NO_ACT_WORDS),
        "read but not used"
    );
    decided.insert(APP.into(), 1 | 2 | 4 | 16);
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &unit),
        None
    );
    assert_eq!(
        input_refusal_with(&windows, &sources, None, Some(&decided), &unit),
        None,
        "keys to the focused window"
    );
    // In no unit: never, whatever its own id was told.
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &no_unit),
        Some(UNPROVEN_WORDS)
    );
    // Its unit names it the same: still by its unit's id.
    let same = |_: i32| Some(APP.to_string());
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &same),
        None
    );
    // Its unit names another app (it claims APP's id): never, whatever
    // APP was told, and not under the other id either.
    let other = |_: i32| Some("com.example.Evil".to_string());
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &other),
        Some(UNPROVEN_WORDS)
    );
    // Without decided rights (today's loop), only a window in no unit is
    // refused as unproven; one in a unit that calls itself another app id
    // gets the other rules, as in Task 24 (the founder's ruling on Task 41).
    assert_eq!(
        input_refusal_with(&windows, &sources, at, None, &other),
        None
    );
    decided.insert("com.example.Evil".into(), 1 | 2 | 4 | 16);
    assert_eq!(
        input_refusal_with(&windows, &sources, at, Some(&decided), &other),
        Some(UNPROVEN_WORDS)
    );
    // Settings stays Settings.
    assert_eq!(
        input_refusal_with(
            &windows,
            &sources,
            Some(Point { x: 900.0, y: 200.0 }),
            Some(&decided),
            &no_unit
        ),
        Some(SETTINGS_WORDS)
    );
}

#[test]
fn a_picture_names_only_the_apps_it_may_show() {
    // KB #71: the compositor masks a session's pictures by the apps the
    // helper names: those decided with see and see text, less any app one
    // of whose windows names itself otherwise than its unit (unproven).
    // An app decided but with no window now is named: a window of it may
    // map while the picture is taken. In name order.
    let windows = [mail_window(), settings_window()];
    let no_unit = |_: i32| None;
    let mut decided = Decided::new();
    decided.insert(APP.into(), 1 | 2 | 4 | 16);
    decided.insert(SETTINGS.into(), 1 | 16);
    decided.insert("org.example.Later".into(), 1 | 2);
    decided.insert("org.example.No".into(), 0);
    assert_eq!(
        picture_apps(&windows, &decided, &no_scope),
        vec!["org.example.Later".to_string(), APP.to_string()]
    );
    // A window in no unit is unproven (the founder's ruling on Task 41):
    // its app is never named.
    assert_eq!(
        picture_apps(&windows, &decided, &no_unit),
        vec!["org.example.Later".to_string()]
    );
    // Every window says it is something its unit is not.
    let other = |_: i32| Some("com.example.Evil".to_string());
    decided.insert("com.example.Evil".into(), 1 | 2 | 4);
    assert_eq!(
        picture_apps(&windows, &decided, &other),
        vec!["org.example.Later".to_string(), APP.to_string()],
        "an unproven app is never named"
    );
    assert!(picture_apps(&[], &Decided::new(), &no_unit).is_empty());
}

#[test]
fn a_session_sees_only_the_windows_it_may() {
    // Task 24: what the helper lists for a text-loop session (and keeps in
    // its pictures) is in a proven window decided with see and see text,
    // and only while the focused window is one (its popups lie anywhere).
    let windows = [mail_window(), settings_window()];
    let no_unit = |pid: i32| no_scope(pid);
    let mut decided = Decided::new();
    decided.insert(APP.into(), 1 | 2 | 4 | 16);
    decided.insert(SETTINGS.into(), 1 | 2 | 4 | 16);
    let at = |x, y| Point { x, y };
    // A window in no unit is never seen (Task 41 ruling).
    assert!(!seen_at(&windows, at(150.0, 80.0), &decided, &|_| None));
    assert!(seen_at(&windows, at(150.0, 80.0), &decided, &no_unit));
    assert!(seen_at(&windows, at(900.0, 200.0), &decided, &no_unit));
    assert!(
        !seen_at(&windows, at(50.0, 800.0), &decided, &no_unit),
        "outside every window: a popup, the desktop"
    );
    let other = |_: i32| Some("com.example.Evil".to_string());
    assert!(
        !seen_at(&windows, at(150.0, 80.0), &decided, &other),
        "unproven"
    );
    // Mail (focused) without see text: nothing is seen, Settings neither.
    decided.insert(APP.into(), 1 | 16);
    assert!(!seen_at(&windows, at(150.0, 80.0), &decided, &no_unit));
    assert!(!seen_at(&windows, at(900.0, 200.0), &decided, &no_unit));
    // An app not decided at all (a window that appeared since): unseen.
    decided.remove(APP);
    assert!(!seen_at(&windows, at(150.0, 80.0), &decided, &no_unit));
}

// ---- wait_for (Task 28) -----------------------------------------------------

#[tokio::test(start_paused = true)]
async fn wait_for_is_read_first_and_waited_for_after_the_action() {
    let mut w = world();
    let env = Env::default();
    let ids = RequestIds::new();
    let new_note = keyed(&w.seen, "notes.new");
    let ms = std::time::Duration::from_millis;

    // A condition it can't wait for: refused, and nothing sent or pressed.
    let mut i = inv(&w.seen, Some(new_note), "press");
    i.wait_for = Some("wait a bit".into());
    match run(&w, &env, &ids, i).await {
        PapInvokeOutcome::Refused(why) => {
            assert!(why.starts_with("I can't wait for that."), "{why}");
            assert!(why.contains("wait"), "the reason names the word: {why}");
        }
        other => panic!("{other:?}"),
    }
    assert!(sent(&mut w.rx).is_empty());
    env.no_input();

    // Done, then the answer waits until the app's tree shows the condition.
    let mut i = inv(&w.seen, Some(new_note), "press");
    i.wait_for = Some("node notes.new focused".into());
    let start = tokio::time::Instant::now();
    let (rx, provider, native) = (&mut w.rx, &mut w.provider, &w.native);
    let (out, ()) = tokio::join!(invoke(&w.desktop, native, &ids, &env, i), async move {
        answer_next(rx, provider, native, pb::InvokeStatus::Done, None).await;
        tokio::time::sleep(ms(40)).await;
        let (mut nodes, actions) = mail_nodes();
        nodes[1].states |= States::FOCUSED;
        let mut new = Mirror::from_tree(0, 1, nodes, None);
        new.set_actions(actions);
        let d = diff(&provider.tree, &new, &mut provider.strings);
        provider.tree = new;
        let f = provider.frame(Body::Diff(d));
        let mut sources = native.lock().unwrap();
        assert!(matches!(
            sources.get_mut(1).unwrap().take(&f),
            Taken::Applied(_)
        ));
    });
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
    assert_eq!(start.elapsed(), ms(40), "answered once it held");

    // One that never holds: the answer is the same, after the invoke's
    // own timeout.
    let mut i = inv(&w.seen, Some(new_note), "press");
    i.wait_for = Some("node notes.new busy".into());
    i.timeout_ms = 1500;
    let start = tokio::time::Instant::now();
    let (out, ()) = tokio::join!(
        invoke(&w.desktop, &w.native, &ids, &env, i),
        answer_next(
            &mut w.rx,
            &mut w.provider,
            &w.native,
            pb::InvokeStatus::Done,
            None
        )
    );
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
    assert_eq!(start.elapsed(), ms(1500));
    env.no_input();
}
