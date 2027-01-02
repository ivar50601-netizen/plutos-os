//! The apps' rights in the text loop (Task 24): an app with no answer yet
//! is asked about once and read by today's screenshot step meanwhile; a yes
//! moves it to the text loop, a no hides it whole; `see text` and `act`
//! off take values and actions away; the screenshot loop never asks.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use image::{ImageFormat, Rgba, RgbaImage};
use pap_schema::{StringTable, encode_parts};
use pap_tree::{Mirror, Node, NodeValue, RectI, Refs, Role, States};
use pikko_agent::computer::consent::{FileAccess, ScreenAccess};
use pikko_agent::computer::pap::rights::{Decision, PapRights, app_name, desktop_name};
use pikko_agent::computer::pap::{PapSettings, Turn};
use pikko_agent::computer::rules::{
    NO_ACT_WORDS, PIKKO_OWN_WORDS, RIGHTS_WORDS, SEE_ONLY_WORDS, SETTINGS_APP,
};
use pikko_agent::computer::service::{
    ComputerService, HelperFactory, NO_ALWAYS, NOT_KEPT, NOT_READING, VisionSource,
};
use pikko_agent::computer::*;
use pikko_agent::ipc::pap_rights::{FIRST_USE_NO, FIRST_USE_YES, Rights};
use pikko_agent::ipc::{GrantUntil, Response};
use pikko_agent::lock::LockWatch;
use pikko_agent::model::{Used, VisionRoute, VisionSetupError};
use serde_json::{Value, json};
use uuid::Uuid;

const MAIL: &str = "org.example.Mail";
const NOTES: &str = "org.pikkoos.Notes";
const CONTACTS: &str = "org.pikkoos.Contacts";
const EDITOR: &str = "org.pikkoos.Editor";
const PRACTICE: &str = "org.pikkoos.CcPractice";
const KEEPASS: &str = "org.keepassxc.KeePassXC";
const ACT: &str = "computer__node__act";
const CLICK: &str = "computer__pointer__click";
const SCROLL: &str = "computer__pointer__scroll";
const DONE: &str = "computer__session__done";

fn rect(x: i32, y: i32, w: i32, h: i32) -> Option<RectI> {
    Some(RectI { x, y, w, h })
}

fn node(id: u64, role: Role, name: &str) -> Node {
    Node {
        name: name.into(),
        states: States::ENABLED,
        ..Node::new(id, role)
    }
}

/// The desktop (1): the window of `app` (2, "Practice Mail") in front with
/// "To" (5, holding friend@example.org, focused) and "Apply" (6, press),
/// and Notes (30, built in) beside it with "New note" (31).
fn desk_of(app: &str) -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 30],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{app}")),
            name: "Practice Mail".into(),
            bounds: rect(0, 0, 800, 600),
            children: vec![5, 6],
            ..Node::new(2, Role::Window)
        },
        Node {
            value: Some(NodeValue::Text("friend@example.org".into())),
            bounds: rect(10, 10, 300, 30),
            actions: vec![2, 3],
            ..node(5, Role::TextInput, "To")
        },
        Node {
            key: Some("apply".into()),
            bounds: rect(10, 50, 100, 30),
            actions: vec![1],
            ..node(6, Role::Button, "Apply")
        },
        Node {
            key: Some(format!("window.{NOTES}")),
            name: "Notes".into(),
            bounds: rect(820, 0, 600, 600),
            children: vec![31],
            ..Node::new(30, Role::Window)
        },
        Node {
            key: Some("notes.new".into()),
            bounds: rect(830, 10, 100, 30),
            actions: vec![1],
            ..node(31, Role::Button, "New note")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(5))
}

fn desk() -> Mirror {
    desk_of(MAIL)
}

/// `m` as the snapshot parts a helper sends, its last part at `seq`.
fn snap(m: &Mirror, seq: u64) -> Vec<Vec<u8>> {
    let mut strings = StringTable::default();
    let parts = m.to_snapshot(&mut strings);
    encode_parts(seq + 1 - parts.len() as u64, &parts)
}

fn png() -> Vec<u8> {
    let img = RgbaImage::from_fn(200, 150, |x, y| {
        Rgba([(x % 200) as u8 + 30, (y % 100) as u8 + 60, 200, 255])
    });
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn cap() -> Capture {
    Capture {
        png: png(),
        origin: Point { x: 0.0, y: 0.0 },
        scale: 1.0,
    }
}

fn el(id: &str, name: &str, app: &str, frame: Rect) -> Element {
    Element {
        id: ElementId(id.into()),
        role: "AXButton".into(),
        name: name.into(),
        frame,
        secure: false,
        enabled: true,
        app_bundle: app.into(),
        window_title: "Practice Mail".into(),
        default_button: false,
        default_button_unknown: false,
    }
}

fn frame(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

// ---- one session, by hand ---------------------------------------------------

struct Rig {
    helper: Arc<FakeHelper>,
    model: Arc<FakeVisionModel>,
    deps: SessionDeps,
}

fn rig(text_loop: bool, rights: PapRights) -> Rig {
    let helper = Arc::new(FakeHelper::new());
    helper.set_screens(vec![frame(0.0, 0.0, 1440.0, 900.0)]);
    helper.push_step(vec![], cap());
    let model = Arc::new(FakeVisionModel::new());
    let mut deps = SessionDeps::new(helper.clone(), model.clone());
    deps.clock = Arc::new(FakeClock::new());
    deps.pap = PapSettings {
        text_loop,
        settle_ms: 0,
        ..PapSettings::default()
    };
    deps.rights = Arc::new(Mutex::new(rights));
    Rig {
        helper,
        model,
        deps,
    }
}

/// The gate, with `pap-rights.toml` holding `text` (None: no file).
fn gate(text: Option<&str>) -> PapRights {
    PapRights::from_text(text, NeverShow::default())
}

fn session() -> Session {
    let mut s = Session::new("Write to my friend");
    let SessionState::WaitingApproval { id, .. } = s.state().clone() else {
        panic!("a new session waits for a yes");
    };
    s.approve(id);
    s
}

async fn step(r: &Rig, s: &mut Session, tool: &str, args: Value) -> SessionState {
    r.model.push(tool, args);
    s.step(&r.deps).await
}

fn asks(r: &Rig) -> Vec<String> {
    r.deps.rights.lock().unwrap().take_asks()
}

fn outline_of(c: &ModelCall) -> String {
    c.turns
        .iter()
        .map(|t| match t {
            Turn::Outline(o) => o.clone(),
            Turn::Step { diff, .. } => diff.clone(),
            Turn::Sites(_) => String::new(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn logs(s: &Session) -> Vec<String> {
    s.steps().iter().map(|l| l.text.clone()).collect()
}

#[test]
fn builtin_and_saved_rights_decide_and_others_wait() {
    let g = gate(None);
    assert_eq!(
        g.decision(NOTES),
        Decision::Decided(Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH)
    );
    assert_eq!(g.decision(MAIL), Decision::Undecided);
    let g = gate(Some(
        "[apps.\"org.example.Mail\"]\nsee = true\nteach = true\n",
    ));
    assert_eq!(
        g.decision(MAIL),
        Decision::Decided(Rights::SEE | Rights::TEACH)
    );
    // A saved entry overrides a built-in app's defaults.
    let g = gate(Some("[apps.\"org.pikkoos.Notes\"]\nteach = true\n"));
    assert_eq!(g.decision(NOTES), Decision::Decided(Rights::TEACH));
}

#[test]
fn damaged_file_fails_closed() {
    for damaged in [
        "[apps.\"org.example.Mail\"]\nsee = \"yes\"\n",
        "[apps.\"org.example.Mail\"]\nsea = true\n",
        "apps = 3\n",
        "not toml at all [",
        "[apps.\"two words\"]\nsee = true\n",
    ] {
        let g = gate(Some(damaged));
        // Nothing saved counts: the app is asked about, never granted.
        assert_eq!(g.decision(MAIL), Decision::Undecided, "{damaged}");
        assert_eq!(
            g.decision(NOTES),
            Decision::Decided(Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH),
            "{damaged}"
        );
    }
    // A file that can't be read counts for nothing either.
    let dir = tempfile::tempdir().unwrap();
    let g = PapRights::load(dir.path(), NeverShow::default());
    assert_eq!(g.decision(MAIL), Decision::Undecided);
    // A missing one is no answer yet.
    let g = PapRights::load(&dir.path().join("pap-rights.toml"), NeverShow::default());
    assert_eq!(g.decision(MAIL), Decision::Undecided);
}

#[test]
fn never_show_app_cannot_be_granted() {
    let mut g = gate(Some(
        "[apps.\"org.keepassxc.KeePassXC\"]\nsee = true\nsee_text = true\nact = true\n",
    ));
    assert_eq!(g.decision(KEEPASS), Decision::Decided(Rights::NONE));
    g.grant(KEEPASS, FIRST_USE_YES);
    assert_eq!(g.decision(KEEPASS), Decision::Decided(Rights::NONE));
    // Never asked about.
    let gated = g.gate(&desk_of(KEEPASS));
    assert!(gated.undecided.is_empty());
    assert!(g.take_asks().is_empty());
    // A window with no app id has no rights.
    assert_eq!(g.decision(""), Decision::Decided(Rights::NONE));
}

#[test]
fn an_app_on_the_never_show_list_by_name_cannot_be_granted() {
    // Its window's app id is its name ("Bitwarden", its X11 class), not
    // an id on the list.
    let mut g = gate(Some(
        "[apps.\"Bitwarden\"]\nsee = true\nsee_text = true\nact = true\n",
    ));
    for app in ["Bitwarden", "bitwarden", "1Password", "keepassxc"] {
        g.grant(app, FIRST_USE_YES);
        assert_eq!(g.decision(app), Decision::Decided(Rights::NONE), "{app}");
    }
    let gated = g.gate(&desk_of("Bitwarden"));
    assert!(gated.undecided.is_empty());
    assert!(g.take_asks().is_empty(), "never asked about");
    assert!(gated.hidden.contains(&"Bitwarden".to_string()));
}

#[test]
fn rig_practice_app_is_pre_granted() {
    let text = include_str!("../../../desktop/docker/rig/pap-rights.toml");
    let mut g = gate(Some(text));
    assert_eq!(
        g.decision(PRACTICE),
        Decision::Decided(Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::TEACH)
    );
    let gated = g.gate(&desk_of(PRACTICE));
    assert!(gated.undecided.is_empty(), "{:?}", gated.undecided);
    assert!(g.take_asks().is_empty(), "no question in the rig");
}

#[tokio::test(start_paused = true)]
async fn screenshot_loop_ignores_the_rights_gate() {
    let r = rig(false, gate(None));
    r.helper.push_pap(snap(&desk(), 10));
    let apply = el("e6", "Apply", MAIL, frame(10.0, 50.0, 100.0, 30.0));
    r.helper.push_step(vec![apply.clone()], cap());
    r.helper.advance();
    r.helper.set_element_at(Some(apply));
    let mut s = session();
    step(&r, &mut s, CLICK, json!({ "element": "e6" })).await;
    let calls = r.model.calls();
    assert_eq!(calls.len(), 1);
    assert!(!calls[0].by_turns, "today's loop");
    assert_eq!(r.helper.captures(), 1, "a picture, as today");
    assert_eq!(r.helper.performed().len(), 1, "the click, as today");
    assert!(r.helper.pap_calls().is_empty(), "no tree read");
    assert!(asks(&r).is_empty(), "no question");
}

#[tokio::test(start_paused = true)]
async fn undecided_app_uses_screenshot_step_in_text_loop() {
    let r = rig(true, gate(None));
    r.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let calls = r.model.calls();
    assert!(!calls[0].by_turns, "today's screenshot step");
    assert_eq!(r.helper.captures(), 1, "a picture step");
    assert!(
        black(&calls[0].png, 0, 0, 200, 150),
        "Mail, unanswered, is blacked out (option A)"
    );
    assert_eq!(asks(&r), vec![MAIL.to_string()], "asked about, once");
    // Still no answer: today's step again, and no second question.
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    assert!(!r.model.calls()[1].by_turns);
    assert!(asks(&r).is_empty(), "asked once a session");
    // A yes: the text loop, with the app's text.
    r.deps.rights.lock().unwrap().grant(MAIL, FIRST_USE_YES);
    step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
    let calls = r.model.calls();
    assert!(calls[2].by_turns, "the text loop");
    let outline = outline_of(&calls[2]);
    assert!(outline.contains("friend@example.org"), "{outline}");
    assert!(outline.contains("Apply"), "{outline}");
}

#[tokio::test(start_paused = true)]
async fn contacts_is_asked_about_though_it_is_built_in() {
    asked_about_though_built_in(CONTACTS).await;
}

#[tokio::test(start_paused = true)]
async fn the_editor_is_asked_about_though_it_is_built_in() {
    asked_about_though_built_in(EDITOR).await;
}

async fn asked_about_though_built_in(app: &str) {
    let r = rig(true, gate(None));
    r.helper.push_pap(snap(&desk_of(app), 10));
    let mut s = session();
    let scroll = json!({ "direction": "down", "amount": 1 });
    step(&r, &mut s, SCROLL, scroll).await;
    let calls = r.model.calls();
    assert!(!calls[0].by_turns);
    assert!(black(&calls[0].png, 0, 0, 200, 150), "blacked out");
    assert_eq!(asks(&r), vec![app.to_string()], "asked about");
    // A yes shows it.
    r.deps.rights.lock().unwrap().grant(app, FIRST_USE_YES);
    step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
    let outline = outline_of(&r.model.calls()[1]);
    assert!(outline.contains("friend@example.org"), "{outline}");
    assert!(asks(&r).is_empty(), "asked once");
}

#[tokio::test(start_paused = true)]
async fn a_no_hides_the_app_whole() {
    let mut g = gate(None);
    g.grant(MAIL, FIRST_USE_NO);
    let r = rig(true, g);
    r.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(&r, &mut s, ACT, json!({ "node": "#6", "action": "press" })).await;
    let calls = r.model.calls();
    assert!(calls[0].by_turns, "no question open: the text loop");
    let outline = outline_of(&calls[0]);
    for gone in ["Practice Mail", "friend@example.org", "Apply", MAIL] {
        assert!(!outline.contains(gone), "{gone} in {outline}");
    }
    assert!(outline.contains("New note"), "Notes is read: {outline}");
    assert!(r.helper.invokes().is_empty(), "nothing in it is pressed");
    assert!(r.helper.performed().is_empty());
    assert!(asks(&r).is_empty());
}

#[tokio::test(start_paused = true)]
async fn see_text_off_drops_values() {
    let r = rig(
        true,
        gate(Some(
            "[apps.\"org.example.Mail\"]\nsee = true\nact = true\nteach = true\n",
        )),
    );
    r.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
    let calls = r.model.calls();
    assert!(calls[0].by_turns);
    let outline = outline_of(&calls[0]);
    assert!(outline.contains("\"To\""), "{outline}");
    assert!(!outline.contains("friend@example.org"), "{outline}");
}

#[tokio::test(start_paused = true)]
async fn act_off_makes_the_app_see_only() {
    let r = rig(
        true,
        gate(Some(
            "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nteach = true\n",
        )),
    );
    r.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(&r, &mut s, ACT, json!({ "node": "#6", "action": "press" })).await;
    step(&r, &mut s, CLICK, json!({ "element": "#6" })).await;
    assert!(r.helper.invokes().is_empty(), "never pressed");
    assert!(r.helper.performed().is_empty(), "never clicked");
    let said = logs(&s).join("\n");
    assert!(said.contains(SEE_ONLY_WORDS), "{said}");
    // The text is still read.
    let outline = outline_of(&r.model.calls()[0]);
    assert!(outline.contains("friend@example.org"), "{outline}");
    assert_eq!(
        NO_ACT_WORDS,
        "You haven't let me use that app, so I didn't touch it."
    );
}

#[test]
fn covered_home_is_never_acted_on() {
    // The home (on the bottom layer) comes after the windows: a point a
    // window covers is the window's, and the home itself is Plutos's.
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 40],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{PRACTICE}")),
            name: "Practice Mail".into(),
            bounds: rect(0, 0, 800, 600),
            children: vec![6],
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(10, 50, 100, 30),
            actions: vec![1],
            ..node(6, Role::Button, "Apply")
        },
        Node {
            key: Some("shell.home".into()),
            bounds: rect(0, 0, 1440, 900),
            children: vec![41],
            ..Node::new(40, Role::Pane)
        },
        Node {
            bounds: rect(20, 50, 200, 30),
            ..node(41, Role::Button, "Ask")
        },
    ];
    let m = Mirror::from_tree(7, 1, nodes, None);
    let refs = Refs::new(&m);
    let ns = NeverShow::default();
    let click = |target: Target| ComputerAction::Click {
        target,
        button: Button::Left,
        count: 1,
    };
    // By ref, the covered home's button: refused.
    assert_eq!(
        judge_pap(
            &click(Target::Element(ElementId("#41".into()))),
            &m,
            &refs,
            &ns
        ),
        Verdict::Reject {
            reason: PIKKO_OWN_WORDS.into()
        }
    );
    // A point the window covers is the window's, not Plutos's: off a
    // canvas it is asked first (Task 34), never refused as Plutos's own.
    assert_eq!(
        judge_pap(
            &click(Target::Point(Point { x: 60.0, y: 65.0 })),
            &m,
            &refs,
            &ns
        ),
        Verdict::AskFirst {
            preview: "Click at (60, 65), outside a drawing area.".into()
        }
    );
    // A point only the home has: Plutos's.
    assert_eq!(
        judge_pap(
            &click(Target::Point(Point {
                x: 1000.0,
                y: 800.0
            })),
            &m,
            &refs,
            &ns
        ),
        Verdict::Reject {
            reason: PIKKO_OWN_WORDS.into()
        }
    );
}

#[test]
fn the_question_names_the_app_by_its_desktop_entry() {
    let dir = tempfile::tempdir().unwrap();
    let apps = dir.path().join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(
        apps.join("org.example.Mail.desktop"),
        "[Desktop Action New]\nName=New message\n\n[Desktop Entry]\nType=Application\nName=Example\u{7} Mail\n",
    )
    .unwrap();
    let dirs = vec![dir.path().to_path_buf()];
    assert_eq!(desktop_name(MAIL, &dirs).as_deref(), Some("Example Mail"));
    assert_eq!(desktop_name("org.example.Other", &dirs), None);
    assert_eq!(desktop_name("../applications/x", &dirs), None);
    // No entry: the id's last part.
    assert_eq!(app_name("org.example.NoSuchApp"), "NoSuchApp");
}

// ---- through the service ----------------------------------------------------

struct Locked(AtomicBool);
impl LockWatch for Locked {
    fn locked(&self) -> bool {
        self.0.load(SeqCst)
    }
}

struct Source(Arc<FakeVisionModel>);

#[async_trait]
impl VisionSource for Source {
    fn device_only(&self) -> bool {
        false
    }
    async fn cloud_route(&self) -> Result<VisionRoute, VisionSetupError> {
        Ok(VisionRoute {
            model: self.0.clone(),
            budget: Arc::new(NoBudget),
            used: Used::Cloud,
        })
    }
}

struct Factory(Arc<FakeHelper>, AtomicUsize);
impl HelperFactory for Factory {
    fn start(&self) -> Result<Arc<dyn InputHelper>, String> {
        self.1.fetch_add(1, SeqCst);
        Ok(self.0.clone())
    }
}

struct Svc {
    dir: tempfile::TempDir,
    computer: Arc<ComputerService>,
    helper: Arc<FakeHelper>,
    model: Arc<FakeVisionModel>,
    events: Arc<pikko_agent::events::EventHub>,
}

/// A service with the text loop on and `pap-rights.toml` holding `saved`
/// (None: no file).
fn svc(saved: Option<&str>) -> Svc {
    svc_on(saved, false)
}

/// The on-device model, with "This device only" on.
struct DeviceSource(Arc<FakeVisionModel>);

#[async_trait]
impl VisionSource for DeviceSource {
    fn device_only(&self) -> bool {
        true
    }
    async fn cloud_route(&self) -> Result<VisionRoute, VisionSetupError> {
        Err(VisionSetupError("no cloud here".into()))
    }
    async fn local_route(&self) -> Result<VisionRoute, VisionSetupError> {
        Ok(VisionRoute {
            model: self.0.clone(),
            budget: Arc::new(NoBudget),
            used: Used::Local,
        })
    }
}

/// [`svc`], with `device` the on-device model ("This device only").
fn svc_on(saved: Option<&str>, device: bool) -> Svc {
    let dir = tempfile::tempdir().unwrap();
    let access = Arc::new(FileAccess(dir.path().join("screen-access")));
    access.set(true).unwrap();
    let helper = Arc::new(FakeHelper::new());
    helper.set_screens(vec![frame(0.0, 0.0, 200.0, 150.0)]);
    helper.push_step(vec![], cap());
    let model = Arc::new(FakeVisionModel::new());
    let events = Arc::new(pikko_agent::events::EventHub::new());
    let computer = ComputerService::new(
        access,
        Arc::new(Locked(AtomicBool::new(false))),
        events.clone(),
        if device {
            Arc::new(DeviceSource(model.clone())) as Arc<dyn VisionSource>
        } else {
            Arc::new(Source(model.clone()))
        },
        Arc::new(Factory(helper.clone(), AtomicUsize::new(0))),
        Arc::new(FakeClock::new()),
        Duration::from_secs(30),
    );
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "[pap]\ntext_loop = true\nsettle_ms = 0\n").unwrap();
    computer.set_pap_config(config);
    let rights = dir.path().join("pap-rights.toml");
    if let Some(text) = saved {
        std::fs::write(&rights, text).unwrap();
    }
    computer.set_pap_rights(rights);
    Svc {
        dir,
        computer,
        helper,
        model,
        events,
    }
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for: {what}");
}

fn approval_id(r: &Response) -> Uuid {
    match r {
        Response::NeedsApproval { id, .. } => *id,
        other => panic!("expected a question, got {other:?}"),
    }
}

/// Starts a session whose first step clicks "Send" (a question): the
/// step's questions are open when it returns.
/// The service tests' desktop on a 200x150 screen: "Practice Mail"
/// (unanswered unless saved, 0,0 100x75) and Notes (built in, 100,0 100x75).
fn svc_desk() -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 30],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{MAIL}")),
            name: "Practice Mail".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![5],
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(10, 10, 40, 20),
            actions: vec![1],
            ..node(5, Role::Button, "Apply")
        },
        Node {
            key: Some(format!("window.{NOTES}")),
            name: "Notes".into(),
            bounds: rect(100, 0, 100, 75),
            children: vec![31],
            ..Node::new(30, Role::Window)
        },
        Node {
            bounds: rect(110, 10, 40, 20),
            actions: vec![1],
            ..node(31, Role::Button, "New note")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(5))
}

async fn start_with_send(s: &Svc) {
    // Send is in Notes (built in), beside Mail, which waits for its answer.
    let send = el("send", "Send", NOTES, frame(150.0, 40.0, 40.0, 20.0));
    s.helper.push_step(vec![send.clone()], cap());
    s.helper.advance();
    s.helper.set_element_at(Some(send));
    s.helper.push_pap(snap(&svc_desk(), 10));
    s.model.push(CLICK, json!({ "element": "send" }));
    s.model.push(DONE, json!({ "summary": "Sent." }));
    let ask = s.computer.start("Send the draft".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("both questions", || s.computer.pending().len() == 2).await;
}

fn rights_question(s: &Svc) -> pikko_agent::ipc::PendingQuestion {
    s.computer
        .pending()
        .into_iter()
        .find(|q| q.summary.starts_with("Let Plutos"))
        .expect("the first-use question")
}

fn click_question(s: &Svc) -> pikko_agent::ipc::PendingQuestion {
    s.computer
        .pending()
        .into_iter()
        .find(|q| !q.summary.starts_with("Let Plutos"))
        .expect("the click question")
}

fn grants(rx: &mut tokio::sync::broadcast::Receiver<Response>) -> Vec<(String, u8, GrantUntil)> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let Response::PapGrant {
            app_id,
            rights,
            until,
            site: None,
        } = e
        {
            out.push((app_id, rights, until));
        }
    }
    out
}

#[tokio::test]
async fn first_use_question_asks_and_this_time_grants_for_the_session() {
    let s = svc(None);
    let mut rx = s.events.subscribe();
    start_with_send(&s).await;
    let q = rights_question(&s);
    assert_eq!(q.summary, "Let Plutos see and use Mail?");
    assert_eq!(
        q.details,
        vec![
            "It will read what Mail shows and can press its buttons, asking first for anything risky."
                .to_string()
        ]
    );
    assert_eq!(q.approve_label.as_deref(), Some("This time"));
    assert!(
        !s.model.calls()[0].by_turns,
        "the screenshot step meanwhile"
    );
    match s.computer.approve(q.id).await.expect("ours") {
        Response::Done { message, .. } => {
            assert_eq!(message, "Okay, I'll read and use Mail for this job.");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        grants(&mut rx),
        vec![(MAIL.to_string(), FIRST_USE_YES.bits(), GrantUntil::Session)]
    );
    s.computer
        .approve(click_question(&s).id)
        .await
        .expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    let calls = s.model.calls();
    assert!(calls[1].by_turns, "a yes moves it to the text loop");
    // Nothing is saved by agentd: the shell writes the file.
    assert!(!s.dir.path().join("pap-rights.toml").exists());
}

#[tokio::test]
async fn always_is_only_for_the_first_use_question() {
    let s = svc(None);
    let mut rx = s.events.subscribe();
    start_with_send(&s).await;
    // The click question has no Always: refused, and it keeps waiting.
    let click = click_question(&s);
    assert_eq!(
        s.computer.approve_always(click.id).await,
        Response::Error {
            message: NO_ALWAYS.into()
        }
    );
    assert_eq!(s.computer.pending().len(), 2);
    assert_eq!(
        s.computer.approve_always(Uuid::new_v4()).await,
        Response::Error {
            message: NO_ALWAYS.into()
        }
    );
    match s.computer.approve_always(rights_question(&s).id).await {
        Response::Done { message, .. } => {
            assert_eq!(message, "Okay, I'll read and use Mail from now on.");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        grants(&mut rx),
        vec![(MAIL.to_string(), FIRST_USE_YES.bits(), GrantUntil::Always)]
    );
    s.computer.approve(click.id).await.expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
}

#[tokio::test]
async fn session_grant_ends_with_session() {
    let s = svc(None);
    start_with_send(&s).await;
    s.computer
        .approve(rights_question(&s).id)
        .await
        .expect("ours");
    s.computer
        .approve(click_question(&s).id)
        .await
        .expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    // The next session asks again.
    start_with_send(&s).await;
    let q = rights_question(&s);
    assert_eq!(q.summary, "Let Plutos see and use Mail?");
    s.computer.decline(q.id).expect("ours");
    s.computer.decline(click_question(&s).id).expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    // A no hides the app from the next step on.
    let last = s.model.calls().last().cloned().expect("a call");
    assert!(last.by_turns);
    assert!(!outline_of(&last).contains("Practice Mail"));
}

#[tokio::test]
async fn an_unanswered_question_goes_with_its_session() {
    let s = svc(None);
    let mut rx = s.events.subscribe();
    start_with_send(&s).await;
    let q = rights_question(&s);
    s.computer.stop().await;
    assert!(s.computer.pending().iter().all(|p| p.id != q.id));
    let mut closed = false;
    while let Ok(e) = rx.try_recv() {
        if matches!(e, Response::QuestionClosed { id, .. } if id == q.id) {
            closed = true;
        }
    }
    assert!(closed, "its card is told");
}

#[tokio::test]
async fn saved_rights_ask_nothing() {
    let s = svc(Some(
        "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n",
    ));
    s.helper.push_pap(snap(&desk(), 10));
    s.model.push(DONE, json!({ "summary": "Done." }));
    let ask = s.computer.start("Look at the mail".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    assert!(s.computer.pending().is_empty(), "no question");
    assert!(s.model.calls()[0].by_turns, "the text loop at once");
}

// ---- fix round 1: screenshot steps honour every saved limit, identity -----

const OTHER: &str = "org.example.Other";
const DOCS: &str = "org.pikkoos.Docs";

/// A desktop of two windows side by side: `left` (0,0 100x75; hidden whole
/// when `unread`, with `states` on its window node) holding a button
/// "Mail button", and an unanswered app's window (100,0 100x75), so the step
/// is a screenshot step.
fn two_windows(left: &str, unread: bool, states: States) -> Mirror {
    let mut win = Node {
        key: Some(format!("window.{left}")),
        name: if unread { String::new() } else { "Left".into() },
        bounds: rect(0, 0, 100, 75),
        states,
        children: if unread { vec![] } else { vec![5] },
        ..Node::new(2, Role::Window)
    };
    if unread {
        win.states |= States::HIDDEN;
    }
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 30],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        win,
        Node {
            value: Some(NodeValue::Text("secret words".into())),
            bounds: rect(10, 10, 40, 20),
            actions: vec![1],
            ..node(5, Role::Button, "Mail button")
        },
        Node {
            key: Some(format!("window.{OTHER}")),
            name: "Other".into(),
            bounds: rect(100, 0, 100, 75),
            ..Node::new(30, Role::Window)
        },
    ];
    Mirror::from_tree(0, 1, nodes, None)
}

/// True when every pixel of the picture in the box is black.
fn black(png: &[u8], x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
    let img = image::load_from_memory(png).unwrap().to_rgba8();
    (y0..y1).all(|y| {
        (x0..x1).all(|x| {
            let p = img.get_pixel(x, y);
            p[0] <= 8 && p[1] <= 8 && p[2] <= 8
        })
    })
}

fn small_rig(rights: PapRights, tree: &Mirror, elements: Vec<Element>) -> Rig {
    let r = rig(true, rights);
    r.helper.set_screens(vec![frame(0.0, 0.0, 200.0, 150.0)]);
    r.helper.push_step(elements, cap());
    r.helper.advance();
    r.helper.push_pap(snap(tree, 10));
    r
}

#[tokio::test(start_paused = true)]
async fn a_no_for_an_app_with_its_own_tree_sends_none_of_its_pixels() {
    // Mail has its own tree (the helper got no scene before its answer, so
    // it shows the window hidden whole) and the person said no.
    let mut g = gate(None);
    g.grant(MAIL, FIRST_USE_NO);
    let r = small_rig(g, &two_windows(MAIL, true, States::empty()), vec![]);
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let call = &r.model.calls()[0];
    assert!(!call.by_turns, "Other has no answer: a screenshot step");
    assert!(black(&call.png, 0, 0, 100, 75), "none of Mail's pixels");
    assert!(
        !black(&call.png, 0, 80, 200, 150),
        "what no window covers is shown"
    );
}

#[tokio::test(start_paused = true)]
async fn no_see_text_is_blacked_out_in_screenshot_steps() {
    let g = gate(Some(
        "[apps.\"org.example.Mail\"]\nsee = true\nact = true\nteach = true\n",
    ));
    let button = el("e1", "Mail button", MAIL, frame(10.0, 10.0, 40.0, 20.0));
    let desk = el(
        "e3",
        "Desk button",
        "org.example.Desk",
        frame(20.0, 100.0, 40.0, 20.0),
    );
    let r = small_rig(
        g,
        &two_windows(MAIL, false, States::empty()),
        vec![button, desk],
    );
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let call = &r.model.calls()[0];
    assert!(!call.by_turns);
    assert!(
        black(&call.png, 0, 0, 100, 75),
        "Mail's text isn't in the picture"
    );
    assert!(!call.outline.contains("Mail button"), "{}", call.outline);
    assert!(call.outline.contains("Desk button"), "{}", call.outline);
}

#[tokio::test(start_paused = true)]
async fn no_act_app_refuses_clicks_in_screenshot_steps() {
    let g = gate(Some(
        "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nteach = true\n",
    ));
    let button = el("e1", "Mail button", MAIL, frame(10.0, 10.0, 40.0, 20.0));
    let r = small_rig(
        g,
        &two_windows(MAIL, false, States::empty()),
        vec![button.clone()],
    );
    r.helper.set_element_at(Some(button));
    let mut s = session();
    step(&r, &mut s, CLICK, json!({ "element": "e1" })).await;
    assert!(!r.model.calls()[0].by_turns, "a screenshot step");
    assert!(r.helper.performed().is_empty(), "never clicked");
    let said = logs(&s).join("\n");
    assert!(said.contains(NO_ACT_WORDS), "{said}");
}

#[tokio::test(start_paused = true)]
async fn an_unproven_window_counts_as_unanswered() {
    // A window whose own app id isn't its unit's: keyed by a built-in id,
    // and by an id the person said Always to. Neither is read as text, and
    // neither is asked about again.
    for (app, saved) in [
        (DOCS, None),
        (
            MAIL,
            Some(
                "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n",
            ),
        ),
    ] {
        let tree = desk_of(app);
        let mut nodes: Vec<Node> = tree.iter().cloned().collect();
        nodes
            .iter_mut()
            .find(|n| n.id == 2)
            .unwrap()
            .states
            .insert(States::UNPROVEN);
        let tree = Mirror::from_tree(0, 1, nodes, Some(5));
        let r = rig(true, gate(saved));
        r.helper.push_pap(snap(&tree, 10));
        let mut s = session();
        step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
        assert!(!r.model.calls()[0].by_turns, "{app}: today's step");
        assert!(asks(&r).is_empty(), "{app}: its id is decided already");
        // The helper keeps input out of it: only Notes is decided.
        let sent = r.helper.pap_rights_sent();
        assert_eq!(sent.len(), 1, "{app}");
        assert!(sent[0].contains_key(NOTES), "{app}: {sent:?}");
        assert!(!sent[0].contains_key(app), "{app}: {sent:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_helper_is_told_the_decided_rights_once_and_on_change() {
    let r = rig(true, gate(None));
    r.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    // Mail has no answer: not in it; Notes is built in.
    let sent = r.helper.pap_rights_sent();
    assert_eq!(sent.len(), 1, "sent once while nothing changed: {sent:?}");
    assert_eq!(sent[0].get(NOTES), Some(&23));
    assert!(!sent[0].contains_key(MAIL));
    r.deps.rights.lock().unwrap().grant(MAIL, FIRST_USE_YES);
    step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
    let sent = r.helper.pap_rights_sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1].get(MAIL), Some(&23));
    // No gate (a service with no rights file): nothing is sent.
    let open = rig(true, PapRights::open());
    open.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(&open, &mut s, DONE, json!({ "summary": "ok" })).await;
    assert!(open.helper.pap_rights_sent().is_empty());
}

#[test]
fn a_saved_list_over_256_kib_counts_as_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pap-rights.toml");
    let mut text = String::from(
        "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n",
    );
    while text.len() <= 256 * 1024 {
        text.push_str("# padding padding padding padding padding padding padding\n");
    }
    std::fs::write(&path, &text).unwrap();
    let g = PapRights::load(&path, NeverShow::default());
    assert!(g.is_damaged());
    assert_eq!(g.decision(MAIL), Decision::Undecided);
    // The same file under the cap counts.
    std::fs::write(&path, &text[..1000]).unwrap();
    let g = PapRights::load(&path, NeverShow::default());
    assert!(!g.is_damaged());
    assert_eq!(g.decision(MAIL), Decision::Decided(FIRST_USE_YES));
}

#[tokio::test]
async fn always_on_a_damaged_list_says_it_was_not_kept() {
    let s = svc(Some("not toml ["));
    let mut rx = s.events.subscribe();
    start_with_send(&s).await;
    match s.computer.approve_always(rights_question(&s).id).await {
        Response::Done { message, .. } => {
            assert_eq!(
                message,
                format!("Okay, I'll read and use Mail for this job. {NOT_KEPT}")
            );
        }
        other => panic!("{other:?}"),
    }
    // Given for this job only.
    assert_eq!(
        grants(&mut rx),
        vec![(MAIL.to_string(), FIRST_USE_YES.bits(), GrantUntil::Session)]
    );
    s.computer
        .approve(click_question(&s).id)
        .await
        .expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
}

#[tokio::test]
async fn the_dock_is_offered_always_before_the_question() {
    let s = svc(None);
    let mut rx = s.events.subscribe();
    start_with_send(&s).await;
    let q = rights_question(&s);
    let mut seen = Vec::new();
    while let Ok(e) = rx.try_recv() {
        match e {
            Response::PapAsk {
                id,
                always_label,
                decline_label,
            } if id == q.id => seen.push(format!("ask {always_label} {decline_label}")),
            Response::NeedsApproval { id, .. } if id == q.id => seen.push("question".into()),
            _ => {}
        }
    }
    assert_eq!(seen, vec!["ask Always No".to_string(), "question".into()]);
    s.computer.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_app_never_reaches_the_model_until_this_time() {
    // The founder's option A: until the person answers, an app is blacked
    // out in every screenshot step, picture and element list, as a no; the
    // model is told why. "This time" shows it from the next step.
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![30, 40],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{NOTES}")),
            name: "Notes".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![31],
            ..Node::new(30, Role::Window)
        },
        Node {
            bounds: rect(10, 10, 40, 20),
            actions: vec![1],
            ..node(31, Role::Button, "New note")
        },
        Node {
            key: Some(format!("window.{OTHER}")),
            name: "Other".into(),
            bounds: rect(100, 0, 100, 75),
            children: vec![41],
            ..Node::new(40, Role::Window)
        },
        Node {
            bounds: rect(110, 10, 40, 20),
            actions: vec![1],
            ..node(41, Role::Button, "Other button")
        },
    ];
    let tree = Mirror::from_tree(0, 1, nodes, Some(31));
    let notes = el("e1", "New note", NOTES, frame(10.0, 10.0, 40.0, 20.0));
    let other = el("e2", "Other button", OTHER, frame(110.0, 10.0, 40.0, 20.0));
    let r = small_rig(gate(None), &tree, vec![notes, other]);
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let call = &r.model.calls()[0];
    assert!(!call.by_turns, "a screenshot step");
    assert!(black(&call.png, 100, 0, 200, 75), "none of Other's pixels");
    assert!(!black(&call.png, 0, 0, 100, 75), "Notes is shown");
    assert!(!call.outline.contains("Other button"), "{}", call.outline);
    assert!(call.outline.contains("New note"), "{}", call.outline);
    assert!(
        call.history
            .iter()
            .any(|h| h == &pikko_agent::computer::session::waiting_words("Other")),
        "{:?}",
        call.history
    );
    assert_eq!(asks(&r), vec![OTHER.to_string()], "asked at once");
    // "This time": the next step sees it.
    r.deps.rights.lock().unwrap().grant(OTHER, FIRST_USE_YES);
    step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
    let call = &r.model.calls()[1];
    assert!(call.by_turns, "the text loop");
    assert!(
        outline_of(call).contains("Other button"),
        "{}",
        outline_of(call)
    );
}

// ---- fix round 2 ----------------------------------------------------------

#[test]
fn a_late_answer_after_close_changes_nothing() {
    let mut g = gate(None);
    g.close();
    assert!(!g.grant(MAIL, FIRST_USE_YES), "a yes after the end");
    assert_eq!(g.decision(MAIL), Decision::Undecided);
    assert!(!g.grant(MAIL, FIRST_USE_NO), "a no after the end");
    assert_eq!(g.decision(MAIL), Decision::Undecided);
    // Before the end, the same answer counts.
    let mut g = gate(None);
    assert!(g.grant(MAIL, FIRST_USE_NO));
    assert_eq!(g.decision(MAIL), Decision::Decided(FIRST_USE_NO));
}

#[tokio::test(start_paused = true)]
async fn a_window_to_black_out_with_no_place_stops_the_session() {
    // An unanswered app's window the helper gave no bounds: nothing to black
    // out, so the step gives up in plain words and sends nothing.
    let mut tree: Vec<Node> = desk().iter().cloned().collect();
    tree.iter_mut().find(|n| n.id == 2).unwrap().bounds = None;
    let tree = Mirror::from_tree(0, 1, tree, Some(5));
    let r = rig(true, gate(None));
    r.helper.push_pap(snap(&tree, 10));
    let mut s = session();
    let st = step(&r, &mut s, DONE, json!({ "summary": "ok" })).await;
    assert_eq!(
        st,
        SessionState::GaveUp {
            reason: "I couldn't hide private parts of the screen, so I stopped.".into()
        }
    );
    assert!(r.model.calls().is_empty(), "nothing went to the model");
    assert_eq!(r.helper.captures(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_first_read_that_fails_shows_nothing_the_rights_dont_allow() {
    // The session's first tree read fails (too slow, Task 8's list): no gate
    // has run, so the picture step fails closed. Mail said no, another app
    // has no answer yet; Notes (built in) may be seen.
    let mut g = gate(None);
    g.grant(MAIL, FIRST_USE_NO);
    let r = rig(true, g);
    r.helper.set_screens(vec![frame(0.0, 0.0, 200.0, 150.0)]);
    r.helper.push_step(
        vec![
            el("e1", "Secret mail", MAIL, frame(0.0, 0.0, 100.0, 60.0)),
            el(
                "e2",
                "Unknown app",
                "org.example.Other",
                frame(100.0, 0.0, 100.0, 60.0),
            ),
            el("e3", "New note", NOTES, frame(0.0, 100.0, 100.0, 40.0)),
        ],
        cap(),
    );
    r.helper.advance();
    // Frames that make no tree: the read fails.
    r.helper.push_pap(vec![vec![1, 2, 3]]);
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let calls = r.model.calls();
    assert_eq!(calls.len(), 1);
    assert!(!calls[0].by_turns, "a picture step");
    // The helper was told the session's rights first: none decided yet, so
    // it blacks out every window it can't prove allowed.
    assert_eq!(
        r.helper.pap_rights_sent(),
        vec![std::collections::BTreeMap::new()]
    );
    for gone in ["Secret mail", "Unknown app"] {
        assert!(
            !calls[0].outline.contains(gone),
            "{gone}: {}",
            calls[0].outline
        );
    }
    assert!(
        calls[0].outline.contains("New note"),
        "{}",
        calls[0].outline
    );
    assert!(black(&calls[0].png, 0, 0, 100, 60), "Mail's pixels");
    assert!(
        black(&calls[0].png, 100, 0, 200, 60),
        "the unanswered app's pixels"
    );
}

// ---- Task 25: the looking dot ----------------------------------------------

/// Mail saved with see, see text, act and teach.
const MAIL_SAVED: &str =
    "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n";

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn reading_lists_the_apps_whose_windows_are_read() {
    // Mail (saved) and Notes (built in) are both read.
    let mut g = gate(Some(MAIL_SAVED));
    g.gate(&desk());
    assert_eq!(g.reading(), ids(&[MAIL, NOTES]));
    assert_eq!(g.reading_news(), Some(ids(&[MAIL, NOTES])));
    assert_eq!(g.reading_news(), None, "each change is told once");
    // An app with no answer yet isn't read, nor one the person said no to.
    let mut g = gate(None);
    g.gate(&desk());
    assert_eq!(g.reading(), ids(&[NOTES]));
    let mut g = gate(Some("[apps.\"org.example.Mail\"]\nteach = true\n"));
    g.gate(&desk());
    assert_eq!(g.reading(), ids(&[NOTES]));
    // At the session's end nothing is read, and the shell is told so.
    assert_eq!(g.reading_news(), Some(ids(&[NOTES])));
    g.close();
    assert_eq!(g.reading_news(), Some(vec![]));
    g.gate(&desk());
    assert!(g.reading().is_empty(), "a step after the end reads nothing");
}

#[test]
fn stop_reading_hides_the_app_for_the_rest_of_the_session() {
    let mut g = gate(Some(MAIL_SAVED));
    g.gate(&desk());
    assert!(g.stop_reading(MAIL));
    // See goes, and with it see text, act and pixels: only teach stays.
    assert_eq!(g.decision(MAIL), Decision::Decided(Rights::TEACH));
    assert_eq!(g.reading(), ids(&[NOTES]), "off the list at once");
    let shown = g.gate(&desk());
    assert!(shown.hidden.contains(&MAIL.to_string()));
    assert!(
        shown.tree.node(5).is_none(),
        "nothing of its window is shown"
    );
    assert!(shown.tree.node(6).is_none());
    assert_eq!(g.reading(), ids(&[NOTES]));
    assert!(g.take_asks().is_empty(), "it is never asked about");
    // An app not read yet (no answer) is simply never read this session; it
    // keeps teach, its default, as the shell gives it.
    let mut g = gate(None);
    assert!(g.stop_reading(MAIL));
    assert_eq!(g.decision(MAIL), Decision::Decided(Rights::TEACH));
    g.gate(&desk());
    assert!(g.take_asks().is_empty());
    assert!(g.reading().iter().all(|a| a != MAIL));
    // After the end, and with no gate at all, nothing changes.
    let mut g = gate(Some(MAIL_SAVED));
    g.close();
    assert!(!g.stop_reading(MAIL));
    assert!(!PapRights::open().stop_reading(MAIL));
}

/// Mail (saved) and Notes side by side; Notes has a "Send" button, which
/// asks first.
fn dot_desk() -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 30],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{MAIL}")),
            name: "Practice Mail".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![5],
            ..Node::new(2, Role::Window)
        },
        Node {
            value: Some(NodeValue::Text("friend@example.org".into())),
            bounds: rect(10, 10, 40, 20),
            actions: vec![2, 3],
            ..node(5, Role::TextInput, "To")
        },
        Node {
            key: Some(format!("window.{NOTES}")),
            name: "Notes".into(),
            bounds: rect(100, 0, 100, 75),
            children: vec![31],
            ..Node::new(30, Role::Window)
        },
        Node {
            bounds: rect(110, 10, 40, 20),
            actions: vec![1],
            ..node(31, Role::Button, "Send")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(5))
}

/// The lists the shell was told (`PapReading`), by app id.
fn readings(rx: &mut tokio::sync::broadcast::Receiver<Response>) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let Response::PapReading { apps } = e {
            out.push(apps.into_iter().map(|a| a.app_id).collect());
        }
    }
    out
}

#[tokio::test]
async fn the_dot_hears_what_is_read_and_stop_reading_reaches_the_session() {
    let s = svc(Some(MAIL_SAVED));
    let mut rx = s.events.subscribe();
    // Nothing runs: nothing to stop.
    match s.computer.stop_reading(MAIL) {
        Response::Done { message, .. } => assert_eq!(message, NOT_READING),
        other => panic!("{other:?}"),
    }
    s.helper.push_pap(snap(&dot_desk(), 10));
    s.model
        .push(ACT, json!({ "node": "#31", "action": "press" }));
    s.model.push(DONE, json!({ "summary": "Done." }));
    let ask = s.computer.start("Send the note".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    // The press of Send waits for a yes: the first step has read both apps.
    until("the click question", || s.computer.pending().len() == 1).await;
    assert_eq!(readings(&mut rx), vec![ids(&[MAIL, NOTES])]);
    assert!(outline_of(&s.model.calls()[0]).contains("Practice Mail"));

    // "Stop reading Mail", mid-session.
    match s.computer.stop_reading(MAIL) {
        Response::Done { message, .. } => {
            assert!(
                message.starts_with("Okay, I've stopped reading "),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(readings(&mut rx), vec![ids(&[NOTES])], "told at once");
    s.computer.decline(click_question(&s).id).expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    // The next step showed Mail as one hidden window, nothing in it (the
    // earlier turns stay in the history as they were).
    let last = s.model.calls().last().cloned().expect("a call");
    assert!(last.by_turns);
    let turn = match last.turns.last().expect("a turn") {
        Turn::Outline(o) => o.clone(),
        Turn::Step { diff, .. } => diff.clone(),
        Turn::Sites(_) => String::new(),
    };
    for gone in ["Practice Mail", "friend@example.org"] {
        assert!(!turn.contains(gone), "{gone} in {turn}");
    }
    // The helper keeps input out of it: teach is all it has.
    let sent = s.helper.pap_rights_sent();
    assert_eq!(sent.last().and_then(|r| r.get(MAIL)), Some(&16), "{sent:?}");
    // The session's end: nothing is read, and the dot goes.
    assert_eq!(readings(&mut rx), vec![Vec::<String>::new()]);
    // Nothing was saved: the shell writes the file, and this is for the
    // session only.
    assert_eq!(
        std::fs::read_to_string(s.dir.path().join("pap-rights.toml")).unwrap(),
        MAIL_SAVED
    );
    match s.computer.stop_reading(MAIL) {
        Response::Done { message, .. } => assert_eq!(message, NOT_READING),
        other => panic!("{other:?}"),
    }
}

/// Fix round 1 (Critical): the assistant never changes its own rights
/// through Settings. While Mail's first-use question waits, the step is a
/// screenshot step, where Settings is otherwise acted on as before; a click
/// on its "Use" switch is refused and recorded, and the saved file stays as
/// it was.
#[tokio::test]
async fn a_screenshot_step_never_clicks_a_rights_switch_in_settings() {
    let saved = "[apps.\"org.example.Other\"]\nsee = true\nteach = true\n";
    let s = svc(Some(saved));
    let file = s.dir.path().join("pap-rights.toml");
    let before = std::fs::read(&file).unwrap();
    let use_switch = Element {
        role: "switch".into(),
        window_title: "Settings".into(),
        ..el("use", "Use", SETTINGS_APP, frame(150.0, 40.0, 40.0, 20.0))
    };
    s.helper.push_step(vec![use_switch.clone()], cap());
    s.helper.advance();
    s.helper.set_element_at(Some(use_switch));
    s.helper.push_pap(snap(&svc_desk(), 10));
    s.model.push(CLICK, json!({ "element": "use" }));
    s.model.push(DONE, json!({ "summary": "Done." }));
    let ask = s
        .computer
        .start("Let yourself use Mail".into(), false)
        .await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    assert!(
        !s.model.calls()[0].by_turns,
        "a screenshot step while the question waits"
    );
    assert!(s.helper.performed().is_empty(), "nothing was clicked");
    let log: Vec<String> = s
        .computer
        .last_session_log()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        log.iter().any(|t| t.contains(RIGHTS_WORDS)),
        "the refusal is recorded: {log:?}"
    );
    assert_eq!(
        std::fs::read(&file).unwrap(),
        before,
        "the file is as it was"
    );
}

#[test]
fn the_rights_switches_are_refused_in_any_loop_and_the_rest_of_settings_is_as_before() {
    use pikko_agent::computer::rules::{
        RIGHTS_SWITCHES, SETTINGS_WORDS, Verdict, judge, judge_text,
    };
    let screens = [frame(0.0, 0.0, 200.0, 150.0)];
    let never = NeverShow::default();
    let on = |id: &str| ComputerAction::Click {
        target: Target::Element(ElementId(id.into())),
        button: Button::Left,
        count: 1,
    };
    let refused = |v: Verdict, why: &str| v == Verdict::Reject { reason: why.into() };
    for name in RIGHTS_SWITCHES {
        let e = el("s", name, SETTINGS_APP, frame(150.0, 40.0, 40.0, 20.0));
        assert!(
            refused(
                judge(&on("s"), Some(&e), None, &screens, &never),
                RIGHTS_WORDS
            ),
            "{name}"
        );
        assert!(
            refused(
                judge_text(&on("s"), Some(&e), None, &screens, &never),
                RIGHTS_WORDS
            ),
            "{name}"
        );
        // A space or Enter on it, as on a focused switch.
        let space = ComputerAction::Press {
            combo: "space".into(),
        };
        assert!(
            refused(
                judge(&space, None, Some(&e), &screens, &never),
                RIGHTS_WORDS
            ),
            "{name}"
        );
    }
    // The rest of Settings: today's loop as before, the text loop look-only.
    let wifi = el("w", "Wi-Fi", SETTINGS_APP, frame(150.0, 40.0, 40.0, 20.0));
    assert_eq!(
        judge(&on("w"), Some(&wifi), None, &screens, &never),
        Verdict::Allow
    );
    assert!(refused(
        judge_text(&on("w"), Some(&wifi), None, &screens, &never),
        SETTINGS_WORDS
    ));
    // The same names in another app are any app's buttons.
    let other = el("u", "Use", MAIL, frame(10.0, 10.0, 40.0, 20.0));
    assert_eq!(
        judge(&on("u"), Some(&other), None, &screens, &never),
        Verdict::Allow
    );
}

// ---- Task 44a: rights per site, for every browser ---------------------------

const FIREFOX: &str = "firefox";
const MAIL_SITE: &str = "https://mail.example.com";
const BROWSER_SAVED: &str =
    "[apps.\"firefox\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n";

/// The desktop (1): Firefox's window (2, "Inbox - Mozilla Firefox", at
/// 0,0 800x600) with its address bar (4) and a page (3, at 0,40 800x560) of
/// `site` (as the helper names it) holding "Compose" (5, press) and
/// "Search" (6, holding "invoice"). With `closed`, the page is as the
/// helper sends one it closed: no name, nothing under it.
fn browser_desk(site: Option<&str>, closed: bool) -> Mirror {
    let mut nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{FIREFOX}")),
            name: "Inbox - Mozilla Firefox".into(),
            bounds: rect(0, 0, 800, 600),
            children: vec![4, 3],
            ..Node::new(2, Role::Window)
        },
        Node {
            value: Some(NodeValue::Text("mail.example.com".into())),
            actions: vec![2, 3],
            ..node(4, Role::TextInput, "Address")
        },
    ];
    if closed {
        nodes.push(Node {
            site: site.map(str::to_string),
            states: States::HIDDEN,
            bounds: rect(0, 40, 800, 560),
            ..Node::new(3, Role::RootWebArea)
        });
    } else {
        nodes.extend([
            Node {
                site: site.map(str::to_string),
                bounds: rect(0, 40, 800, 560),
                children: vec![5, 6],
                ..node(3, Role::RootWebArea, "Inbox")
            },
            Node {
                bounds: rect(10, 50, 100, 30),
                actions: vec![1],
                ..node(5, Role::Button, "Compose")
            },
            Node {
                value: Some(NodeValue::Text("invoice".into())),
                bounds: rect(10, 90, 300, 30),
                actions: vec![2, 3],
                ..node(6, Role::TextInput, "Search")
            },
        ]);
    }
    Mirror::from_tree(0, 1, nodes, Some(5))
}

fn page_of(m: &Mirror) -> &Node {
    m.node(3).expect("the page node")
}

#[test]
fn undecided_site_asks_once() {
    use pikko_agent::computer::pap::rights::SiteAsk;
    let mut g = gate(Some(BROWSER_SAVED));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    // As an undecided app: a picture step, the browser's window blacked out.
    assert_eq!(gated.undecided, vec![FIREFOX.to_string()]);
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 600
        }]
    );
    assert_eq!(gated.waiting_sites, vec!["mail.example.com".to_string()]);
    assert!(gated.waiting.is_empty(), "the browser itself is decided");
    // Its page is closed in the tree, its site kept, its title gone.
    let p = page_of(&gated.tree);
    assert!(p.states.contains(States::HIDDEN) && p.children.is_empty());
    assert_eq!(p.site.as_deref(), Some(MAIL_SITE));
    assert!(gated.tree.iter().all(|n| n.name != "Compose"));
    assert_eq!(gated.tree.node(2).unwrap().name, "");
    // Asked once, about the site, by its browser; never about the browser.
    assert_eq!(
        g.take_site_asks(),
        vec![SiteAsk {
            browser: FIREFOX.into(),
            site: MAIL_SITE.into()
        }]
    );
    assert!(g.take_asks().is_empty());
    g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert!(g.take_site_asks().is_empty(), "each site once a session");
    // On the device there is no picture step: the page stays closed and
    // the step goes on.
    let mut d = gate(Some(BROWSER_SAVED));
    let gated = d.gate_for(&browser_desk(Some(MAIL_SITE), false), false);
    assert!(gated.undecided.is_empty());
    assert!(page_of(&gated.tree).states.contains(States::HIDDEN));
    // A yes: the page is read from the next step, and the helper hears it.
    assert!(g.grant_site(MAIL_SITE, FIRST_USE_YES));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert!(gated.undecided.is_empty());
    // Only the strip down to the page: its address bar has no place in the
    // tree (A2).
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 40
        }]
    );
    assert!(gated.tree.iter().any(|n| n.name == "Compose"));
    assert_eq!(gated.tree.node(2).unwrap().name, "Inbox - Mozilla Firefox");
    assert_eq!(g.helper_sites().get(MAIL_SITE), Some(&FIRST_USE_YES.bits()));
}

#[test]
fn site_never_has_more_than_its_browser() {
    let site_all = "[sites.\"https://mail.example.com\"]\nsee = true\nsee_text = true\nact = true\npixels = true\nteach = true\n";
    // The browser may be read but not used: the page can't be used either.
    let mut g = gate(Some(
        format!("[apps.\"firefox\"]\nsee = true\nsee_text = true\nteach = true\n\n{site_all}")
            .as_str(),
    ));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert!(
        gated.tree.iter().all(|n| n.actions.is_empty()),
        "nothing to press"
    );
    assert!(
        gated
            .tree
            .node(2)
            .unwrap()
            .states
            .contains(States::SEE_ONLY)
    );
    // The browser may not read text: nor may the page.
    let mut g = gate(Some(
        format!("[apps.\"firefox\"]\nsee = true\nact = true\nteach = true\n\n{site_all}").as_str(),
    ));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert!(gated.tree.iter().all(|n| n.value.is_none()));
    // The browser has no answer yet: it is asked about first, as any app,
    // and its sites aren't.
    let mut g = gate(Some(site_all));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert_eq!(gated.waiting, vec![FIREFOX.to_string()]);
    assert!(gated.waiting_sites.is_empty());
    assert_eq!(g.take_asks(), vec![FIREFOX.to_string()]);
    assert!(g.take_site_asks().is_empty());
    // And the other way: a site that may be read but not used is see-only
    // in a browser that may do everything.
    let mut g = gate(Some(
        format!(
            "{BROWSER_SAVED}\n[sites.\"https://mail.example.com\"]\nsee = true\nsee_text = true\n"
        )
        .as_str(),
    ));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    let page = page_of(&gated.tree);
    assert!(page.states.contains(States::SEE_ONLY));
    assert!(gated.tree.node(5).unwrap().actions.is_empty());
    assert_eq!(
        gated.tree.node(4).unwrap().actions,
        vec![2, 3],
        "the browser's own bar is the browser's"
    );
}

#[test]
fn grant_for_one_site_does_not_cover_a_subdomain() {
    let mut g = gate(Some(format!(
        "{BROWSER_SAVED}\n[sites.\"https://example.com\"]\nsee = true\nsee_text = true\nact = true\n"
    ).as_str()));
    assert!(matches!(
        g.site_decision("https://example.com"),
        Decision::Decided(_)
    ));
    for other in [
        MAIL_SITE,
        "https://evil.example.com",
        "https://example.com:8443",
    ] {
        assert_eq!(g.site_decision(other), Decision::Undecided, "{other}");
    }
    assert!(g.grant_site(MAIL_SITE, FIRST_USE_YES));
    assert_eq!(
        g.site_decision("https://www.mail.example.com"),
        Decision::Undecided
    );
    let gated = g.gate(&browser_desk(Some("https://evil.example.com"), false));
    assert!(page_of(&gated.tree).states.contains(States::HIDDEN));
    assert_eq!(
        g.take_site_asks()
            .into_iter()
            .map(|a| a.site)
            .collect::<Vec<_>>(),
        vec!["https://evil.example.com".to_string()]
    );
    // A site not written as one in the file makes it damaged: nothing counts.
    let g = gate(Some(
        format!("{BROWSER_SAVED}\n[sites.\"https://Example.com/\"]\nsee = true\n").as_str(),
    ));
    assert!(g.is_damaged());
}

#[test]
fn never_show_site_cannot_be_granted() {
    let vault = "https://vault.bitwarden.com";
    let mut g = gate(Some(
        format!("{BROWSER_SAVED}\n[sites.\"{vault}\"]\nsee = true\nsee_text = true\nact = true\n")
            .as_str(),
    ));
    assert_eq!(g.site_decision(vault), Decision::Decided(Rights::NONE));
    assert!(!g.grant_site(vault, FIRST_USE_YES));
    assert_eq!(g.site_decision(vault), Decision::Decided(Rights::NONE));
    assert!(!g.helper_sites().contains_key(vault));
    let gated = g.gate(&browser_desk(Some(vault), false));
    assert!(page_of(&gated.tree).states.contains(States::HIDDEN));
    assert!(g.take_site_asks().is_empty(), "never asked about");
    // The person's own never-show sites, written as an address.
    let ns =
        NeverShow::from_toml("sites = [\"https://intranet.example.com/login?next=/\"]\n").unwrap();
    assert!(ns.hides_site("https://intranet.example.com"));
    assert!(ns.hides_site(vault), "the built-in list stays");
    let mut g = PapRights::from_text(Some(BROWSER_SAVED), ns);
    assert!(!g.grant_site("https://intranet.example.com", FIRST_USE_YES));
}

#[test]
fn denied_site_is_hidden_and_its_title_too() {
    let mut g = gate(Some(BROWSER_SAVED));
    g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert_eq!(g.take_site_asks().len(), 1, "asked, and the answer is no");
    assert!(g.grant_site(MAIL_SITE, FIRST_USE_NO));
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    let p = page_of(&gated.tree);
    assert!(p.states.contains(States::HIDDEN));
    assert!(p.children.is_empty() && p.name.is_empty());
    assert!(
        gated
            .tree
            .iter()
            .all(|n| n.name != "Compose" && n.name != "Inbox")
    );
    // The window keeps its place and the browser's own parts, not its title.
    let w = gated.tree.node(2).unwrap();
    assert_eq!(w.name, "");
    assert!(gated.tree.node(4).is_some());
    // Not a question any more; a picture would black the window out.
    assert!(gated.undecided.is_empty() && gated.waiting_sites.is_empty());
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 600
        }]
    );
    assert!(g.take_site_asks().is_empty());
}

#[test]
fn browser_without_a_document_url_is_hidden_in_the_text_loop() {
    // The helper closed a page with no site: it stays closed, and nothing
    // is asked.
    let mut g = gate(Some(BROWSER_SAVED));
    let gated = g.gate(&browser_desk(None, true));
    let p = page_of(&gated.tree);
    assert!(p.states.contains(States::HIDDEN) && p.site.is_none());
    assert_eq!(gated.tree.node(2).unwrap().name, "");
    assert!(g.take_site_asks().is_empty());
    // Even a page a helper sent open, with no site, is closed here.
    let gated = g.gate(&browser_desk(None, false));
    assert!(page_of(&gated.tree).states.contains(States::HIDDEN));
    assert!(gated.tree.iter().all(|n| n.name != "Compose"));
    // A page in an app that is no browser is that app's.
    let mut m = browser_desk(None, false);
    let mut w = m.node(2).unwrap().clone();
    w.key = Some(format!("window.{NOTES}"));
    let nodes: Vec<Node> = m
        .iter()
        .map(|n| if n.id == 2 { w.clone() } else { n.clone() })
        .collect();
    m = Mirror::from_tree(0, 1, nodes, Some(5));
    let gated = g.gate(&m);
    assert!(gated.tree.iter().any(|n| n.name == "Compose"));
}

/// The service's browser desktop on a 200x150 screen: Firefox (0,0 100x75)
/// showing a page of mail.example.com, and Notes (built in, 100,0 100x75).
fn svc_browser_desk() -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 30],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{FIREFOX}")),
            name: "Inbox - Mozilla Firefox".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![3],
            ..Node::new(2, Role::Window)
        },
        Node {
            site: Some(MAIL_SITE.into()),
            states: States::HIDDEN,
            bounds: rect(0, 10, 100, 65),
            ..Node::new(3, Role::RootWebArea)
        },
        Node {
            key: Some(format!("window.{NOTES}")),
            name: "Notes".into(),
            bounds: rect(100, 0, 100, 75),
            children: vec![31],
            ..Node::new(30, Role::Window)
        },
        Node {
            bounds: rect(110, 10, 40, 20),
            actions: vec![1],
            ..node(31, Role::Button, "New note")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(31))
}

#[tokio::test]
async fn the_site_question_names_the_site_and_always_reaches_the_shell() {
    let s = svc(Some(BROWSER_SAVED));
    let mut rx = s.events.subscribe();
    let send = el("send", "Send", NOTES, frame(150.0, 40.0, 40.0, 20.0));
    s.helper.push_step(vec![send.clone()], cap());
    s.helper.advance();
    s.helper.set_element_at(Some(send));
    s.helper.push_pap(snap(&svc_browser_desk(), 10));
    s.model.push(CLICK, json!({ "element": "send" }));
    s.model.push(DONE, json!({ "summary": "Sent." }));
    let ask = s.computer.start("Send the draft".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("both questions", || s.computer.pending().len() == 2).await;
    let q = rights_question(&s);
    assert_eq!(q.summary, "Let Plutos read and use mail.example.com?");
    assert_eq!(
        q.details,
        vec![
            "It will read what the page shows and can press its buttons, asking first for anything risky."
                .to_string()
        ]
    );
    assert_eq!(q.approve_label.as_deref(), Some("This time"));
    // Before the yes, the helper was told no site may be read.
    assert_eq!(s.helper.pap_sites_sent().first(), Some(&Default::default()));
    match s.computer.approve_always(q.id).await {
        Response::Done { message, .. } => {
            assert_eq!(
                message,
                "Okay, I'll read and use mail.example.com from now on."
            );
        }
        other => panic!("{other:?}"),
    }
    let mut seen = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let Response::PapGrant {
            app_id,
            rights,
            until,
            site,
        } = e
        {
            seen.push((app_id, rights, until, site));
        }
    }
    assert_eq!(
        seen,
        vec![(
            FIREFOX.to_string(),
            FIRST_USE_YES.bits(),
            GrantUntil::Always,
            Some(MAIL_SITE.to_string())
        )]
    );
    s.computer
        .approve(click_question(&s).id)
        .await
        .expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    // The next read went with the site's rights, on their own line.
    let sent = s.helper.pap_sites_sent();
    assert_eq!(
        sent.last().and_then(|m| m.get(MAIL_SITE)),
        Some(&FIRST_USE_YES.bits()),
        "{sent:?}"
    );
    // The app grants are as before: the browser's own rights are untouched.
    assert!(
        s.helper
            .pap_rights_sent()
            .iter()
            .all(|m| m.get(FIREFOX) == Some(&23))
    );
}

// ---- Task 44a, fix round 1 ---------------------------------------------------

/// Firefox's window as a read that found no page in it (Epiphany's page
/// lives in another process): its address bar only.
fn browser_without_page(app: &str) -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{app}")),
            name: "Inbox - Web".into(),
            bounds: rect(0, 0, 800, 600),
            children: vec![4],
            ..Node::new(2, Role::Window)
        },
        Node {
            actions: vec![2, 3],
            ..node(4, Role::TextInput, "Address")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(4))
}

#[test]
fn a_browser_whose_page_isnt_found_fails_closed() {
    let mut g = gate(Some(BROWSER_SAVED));
    let gated = g.gate(&browser_without_page(FIREFOX));
    // Nobody can tell which site it shows: blacked out in pictures, no
    // title, and said so; nothing to ask about.
    assert_eq!(gated.unknown_sites, vec![FIREFOX.to_string()]);
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 600
        }]
    );
    assert_eq!(gated.hidden, vec![FIREFOX.to_string()]);
    assert_eq!(gated.tree.node(2).unwrap().name, "");
    assert!(g.take_site_asks().is_empty());
    assert!(gated.browsers);
    // An app that is no browser with no page is just the app.
    let mut g = gate(None);
    let gated = g.gate(&browser_without_page(NOTES));
    assert!(gated.unknown_sites.is_empty() && gated.blackout.is_empty());
    assert!(!gated.browsers);
}

#[tokio::test(start_paused = true)]
async fn a_picture_step_with_a_browser_reads_again_before_its_capture() {
    // The page waits for its answer: a picture step. Its black-out comes from
    // a read just before the capture, not the step's first read.
    let r = rig(true, gate(Some(BROWSER_SAVED)));
    r.helper
        .push_pap(snap(&browser_desk(Some(MAIL_SITE), false), 10));
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let reads = r
        .helper
        .pap_calls()
        .iter()
        .filter(|c| **c == "read")
        .count();
    assert_eq!(reads, 2, "{:?}", r.helper.pap_calls());
    assert_eq!(r.helper.captures(), 1);
    // Without a browser on screen, a picture step reads once, as before.
    let r = rig(true, gate(None));
    r.helper.push_pap(snap(&desk(), 10));
    let mut s = session();
    step(
        &r,
        &mut s,
        SCROLL,
        json!({ "direction": "down", "amount": 1 }),
    )
    .await;
    let reads = r
        .helper
        .pap_calls()
        .iter()
        .filter(|c| **c == "read")
        .count();
    assert_eq!(reads, 1, "{:?}", r.helper.pap_calls());
}

#[test]
fn the_built_in_never_show_sites_cover_their_subdomains() {
    let g = gate(Some(BROWSER_SAVED));
    for s in [
        "https://acme.1password.com",
        "https://www.lastpass.com",
        "https://vault.bitwarden.com",
    ] {
        assert_eq!(g.site_decision(s), Decision::Decided(Rights::NONE), "{s}");
    }
    // The person's own list is exact.
    let ns = NeverShow::from_toml("sites = [\"https://intranet.example.com\"]\n").unwrap();
    assert!(ns.hides_site("https://intranet.example.com"));
    assert!(!ns.hides_site("https://www.intranet.example.com"));
}

// ---- approval cards show the real button (Task 36) -----------------------------

use base64::Engine as _;
use pikko_agent::computer::pap::WORDS_NOT_CHECKED;
use pikko_agent::ipc::CHECK_ON_COMPUTER;

const MAIL_WITH_PIXELS: &str = "[apps.\"org.example.Mail\"]\nsee = true\nsee_text = true\nact = true\npixels = true\nteach = true\n";

/// Mail (0,0 100x75) with "Send" (6, at 80,10 40x20, `mail.send`), half
/// over Notes (100,0 100x75, built in: its Pixels switch is off).
fn card_desk() -> Mirror {
    card_desk_with(|_| {})
}

/// `card_desk()` with its nodes changed by `edit` first.
fn card_desk_with(edit: impl FnOnce(&mut Vec<Node>)) -> Mirror {
    let mut nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 30],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{MAIL}")),
            name: "Practice Mail".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![6],
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(80, 10, 40, 20),
            actions: vec![1, 100],
            ..node(6, Role::Button, "Send")
        },
        Node {
            key: Some(format!("window.{NOTES}")),
            name: "Notes".into(),
            bounds: rect(100, 0, 100, 75),
            children: vec![31],
            ..Node::new(30, Role::Window)
        },
        Node {
            bounds: rect(110, 10, 40, 20),
            actions: vec![1],
            ..node(31, Role::Button, "New note")
        },
    ];
    edit(&mut nodes);
    let mut m = Mirror::from_tree(0, 1, nodes, Some(6));
    m.set_actions(vec![pap_tree::Action {
        index: 100,
        id: "mail.send".into(),
        label: "Send".into(),
        params: vec![],
        risk: pap_tree::Risk::Send,
        undo: pap_tree::UndoKind::None,
        shortcut: None,
    }]);
    m
}

fn screen_px(x: u32, y: u32) -> Rgba<u8> {
    Rgba([(x % 200) as u8 + 30, (y % 100) as u8 + 60, 200, 255])
}

fn send_by_name() -> Value {
    json!({ "node": "#6", "action": "mail.send" })
}

/// The card's picture is for the person (F19): the Pixels switch, which
/// is what the assistant may see, changes nothing in it. A password field
/// in it is black.
#[tokio::test(start_paused = true)]
async fn a_card_shows_its_crop_whatever_the_pixels_switch() {
    for saved in [MAIL_WITH_PIXELS, MAIL_SAVED] {
        let r = rig(true, gate(Some(saved)));
        // A password field under the left of "Send".
        let desk = card_desk_with(|nodes| {
            nodes[1].children.push(7);
            nodes.push(Node {
                states: States::ENABLED | States::SECURE,
                bounds: rect(80, 10, 10, 20),
                ..node(7, Role::PasswordInput, "Password")
            });
        });
        r.helper.push_pap(snap(&desk, 10));
        let mut s = session();
        let st = step(&r, &mut s, ACT, send_by_name()).await;
        assert!(matches!(st, SessionState::WaitingApproval { .. }), "{st:?}");
        let card = s.card().expect("a send shows what it would press");
        let png = card.picture.as_deref().expect("a picture, Pixels or not");
        let img = image::load_from_memory_with_format(png, ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(img.dimensions(), (40, 20));
        for (x, y, p) in img.enumerate_pixels() {
            if x < 10 {
                assert_eq!(*p, Rgba([0, 0, 0, 255]), "password at {x},{y}");
            } else {
                assert_eq!(*p, screen_px(80 + x, 10 + y), "{saved}: at {x},{y}");
            }
        }
        assert_eq!(
            card.notes,
            vec![WORDS_NOT_CHECKED.to_string(), CHECK_ON_COMPUTER.to_string()]
        );
    }
}

/// "This device only" keeps the card's picture: it never leaves this
/// computer. The model is still sent none.
#[tokio::test(start_paused = true)]
async fn this_device_only_keeps_the_card_picture() {
    let mut r = rig(true, gate(Some(MAIL_WITH_PIXELS)));
    r.deps.pictures = false;
    r.helper.push_pap(snap(&card_desk(), 10));
    let mut s = session();
    let st = step(&r, &mut s, ACT, send_by_name()).await;
    assert!(matches!(st, SessionState::WaitingApproval { .. }), "{st:?}");
    let card = s.card().expect("a card");
    assert!(card.picture.is_some(), "the person's picture");
    assert_eq!(r.helper.captures(), 1, "the card's alone");
    assert!(r.model.calls().iter().all(|c| c.picture.is_none()));
}

/// The card's picture goes to this computer's card alone: an event just
/// before its question, never in the question itself (what `Pending` and
/// `QuestionDetails` answer, and so what pikko-link shows a phone), and
/// never to the model. A phone's card gets the line instead.
#[tokio::test]
async fn crop_never_goes_to_phone_or_model() {
    let s = svc(Some(MAIL_WITH_PIXELS));
    s.computer.set_label_check(None);
    let mut rx = s.events.subscribe();
    s.helper.push_pap(snap(&card_desk(), 10));
    s.model.push(ACT, send_by_name());
    let ask = s.computer.start("Send the draft".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("the send question", || s.computer.pending().len() == 1).await;
    let q = s.computer.pending().remove(0);
    assert!(q.summary.contains("Send"), "{}", q.summary);
    // The question itself carries its lines, so a card that never gets the
    // picture (a phone's, or this computer's after a reconnect) still says
    // to check the screen.
    let lines = vec![WORDS_NOT_CHECKED.to_string(), CHECK_ON_COMPUTER.to_string()];
    assert_eq!(q.details, lines);
    // The events: the picture, then the question it belongs to.
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    let at = |want: &dyn Fn(&Response) -> bool| events.iter().position(want);
    let pic = at(&|e| matches!(e, Response::QuestionPicture { id, .. } if *id == q.id))
        .expect("the picture event");
    let asked = at(&|e| matches!(e, Response::NeedsApproval { id, .. } if *id == q.id))
        .expect("the question");
    assert!(pic < asked, "the picture comes first");
    let Response::NeedsApproval { details, .. } = &events[asked] else {
        unreachable!()
    };
    assert_eq!(details, &lines, "without the picture too");
    let Response::QuestionPicture { png_base64, .. } = &events[pic] else {
        unreachable!()
    };
    let png = base64::engine::general_purpose::STANDARD
        .decode(png_base64)
        .unwrap();
    let img = image::load_from_memory_with_format(&png, ImageFormat::Png)
        .unwrap()
        .to_rgba8();
    assert_eq!(img.dimensions(), (40, 20));
    // Nowhere else: not in any other event, not in the question as any
    // client (a phone included) reads it.
    for (i, e) in events.iter().enumerate() {
        if i != pic {
            let line = serde_json::to_string(e).unwrap();
            assert!(!line.contains(png_base64.as_str()), "{line}");
        }
    }
    let listed = serde_json::to_string(&Response::Pending(s.computer.pending())).unwrap();
    assert!(!listed.contains(png_base64.as_str()));
    assert!(!listed.contains("iVBOR"), "no PNG at all");
    let one = serde_json::to_string(&s.computer.pending_one(q.id)).unwrap();
    assert!(!one.contains("iVBOR"));
    // Never the model's.
    for c in s.model.calls() {
        assert_ne!(c.picture.as_ref(), Some(&png));
        assert_ne!(c.png, png);
    }
    s.computer.decline(q.id).expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
}

/// A session stopped while its card is open closes the question for every
/// client: the dock drops the card and its picture on `QuestionClosed`
/// (shell-core's `a_closed_question_drops_its_picture`), so nothing keeps
/// or hands them again.
#[tokio::test]
async fn stop_closes_an_open_card_question() {
    let s = svc(Some(MAIL_WITH_PIXELS));
    s.computer.set_label_check(None);
    s.helper.push_pap(snap(&card_desk(), 10));
    s.model.push(ACT, send_by_name());
    let ask = s.computer.start("Send the draft".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("the send question", || s.computer.pending().len() == 1).await;
    let q = s.computer.pending().remove(0);
    let mut rx = s.events.subscribe();
    s.computer.stop().await;
    assert!(s.computer.pending().is_empty());
    let mut closed = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let Response::QuestionClosed { id, .. } = e {
            closed.push(id);
        }
    }
    assert_eq!(closed, vec![q.id], "the card's question is closed");
}

#[test]
fn a_picture_never_shows_a_pages_address() {
    // A2: in every picture of a browser window the address bar is blacked
    // out, where the tree places it.
    let mut g = gate(Some(&format!(
        "{BROWSER_SAVED}\n[sites.\"https://mail.example.com\"]\nsee = true\nsee_text = true\nact = true\n"
    )));
    let placed = {
        let m = browser_desk(Some(MAIL_SITE), false);
        let mut nodes: Vec<Node> = m.iter().cloned().collect();
        for n in &mut nodes {
            if n.id == 4 {
                n.bounds = rect(120, 8, 500, 24);
            }
        }
        Mirror::from_tree(0, 1, nodes, Some(5))
    };
    let gated = g.gate(&placed);
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 120,
            y: 8,
            w: 500,
            h: 24
        }]
    );
    assert!(gated.undecided.is_empty(), "the page itself is allowed");
    // Not placed: the strip from the window's top to the page.
    let gated = g.gate(&browser_desk(Some(MAIL_SITE), false));
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 40
        }]
    );
    // No page placed either: the whole window.
    let gated = g.gate(&browser_without_page(FIREFOX));
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 600
        }]
    );
    // An app that is no browser loses nothing.
    let gated = gate(None).gate(&desk());
    assert!(!gated.blackout.contains(&RectI {
        x: 0,
        y: 0,
        w: 800,
        h: 40
    }));
}

#[test]
fn a_picture_never_shows_the_tabs_not_shown() {
    // The pages of other tabs are not in the tree (the helper leaves out a
    // page not shown): their tabs' titles are blacked out in a picture, and
    // the window and its page shown are used as they are.
    let mut g = gate(Some(&format!(
        "{BROWSER_SAVED}\n[sites.\"https://mail.example.com\"]\nsee = true\nsee_text = true\nact = true\n"
    )));
    let with_tabs = |other: Option<RectI>| {
        let m = browser_desk(Some(MAIL_SITE), false);
        let mut nodes: Vec<Node> = m.iter().cloned().collect();
        for n in &mut nodes {
            if n.id == 2 {
                n.children.insert(0, 20);
            }
            if n.id == 4 {
                n.bounds = rect(120, 8, 500, 24);
            }
        }
        nodes.extend([
            Node {
                children: vec![21, 22],
                bounds: rect(0, 0, 800, 8),
                ..Node::new(20, Role::TabList)
            },
            Node {
                states: States::SELECTED,
                bounds: rect(0, 0, 200, 8),
                ..node(21, Role::Tab, "Inbox")
            },
            Node {
                bounds: other,
                ..node(22, Role::Tab, "")
            },
        ]);
        Mirror::from_tree(0, 1, nodes, Some(5))
    };
    let gated = g.gate(&with_tabs(rect(200, 0, 200, 8)));
    assert_eq!(
        gated.blackout,
        vec![
            RectI {
                x: 120,
                y: 8,
                w: 500,
                h: 24
            },
            RectI {
                x: 200,
                y: 0,
                w: 200,
                h: 8
            }
        ]
    );
    assert!(gated.hidden.is_empty() && gated.undecided.is_empty() && !gated.cant_hide);
    assert!(gated.tree.iter().any(|n| n.name == "Compose"));
    // A tab with no place: the picture can't hide it.
    assert!(g.gate(&with_tabs(None)).cant_hide);
}

// ---- Plutos Browser: every page its own yes (KB ADR-0041) ---------------------

const PLUTOS_BROWSER: &str = "org.pikkoos.Browser";

/// Plutos Browser's window from its own ring: its chrome (address bar,
/// Back), and the web view its page is drawn in; with `page`, a document
/// with no site holding "Compose".
fn plutos_browser_desk(page: bool) -> Mirror {
    let mut kids = vec![4, 7];
    let mut nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{PLUTOS_BROWSER}")),
            name: "Inbox - Plutos Browser".into(),
            bounds: rect(0, 0, 800, 600),
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(60, 8, 600, 24),
            actions: vec![2, 3],
            ..node(4, Role::TextInput, "Address")
        },
        Node {
            bounds: rect(8, 8, 40, 24),
            actions: vec![1],
            ..node(7, Role::Button, "Back")
        },
    ];
    if page {
        kids.push(3);
        nodes.push(Node {
            bounds: rect(0, 40, 800, 560),
            children: vec![5],
            ..node(3, Role::RootWebArea, "Inbox")
        });
        nodes.push(Node {
            bounds: rect(10, 50, 100, 30),
            actions: vec![1],
            ..node(5, Role::Button, "Compose")
        });
    }
    nodes[1].children = kids;
    Mirror::from_tree(0, 1, nodes, Some(4))
}

#[test]
fn a_plutos_browser_page_isnt_read_under_the_browsers_app_rights() {
    // Built in: the Browser itself may be seen, read and used, with nothing
    // saved. Its page still needs its own yes.
    let mut g = gate(None);
    assert!(
        matches!(g.decision(PLUTOS_BROWSER), Decision::Decided(r) if r.contains(Rights::SEE | Rights::ACT))
    );
    // Its page can't be placed: blacked out in pictures, no title, said so;
    // its own controls stay in the tree.
    let gated = g.gate(&plutos_browser_desk(false));
    assert_eq!(gated.unknown_sites, vec![PLUTOS_BROWSER.to_string()]);
    assert_eq!(
        gated.blackout,
        vec![RectI {
            x: 0,
            y: 0,
            w: 800,
            h: 600
        }]
    );
    assert_eq!(gated.tree.node(2).unwrap().name, "");
    assert_eq!(
        gated.tree.node(7).unwrap().actions,
        vec![1],
        "Back is the Browser's"
    );
    // A page in its tree with no site the Browser named: closed.
    let gated = g.gate(&plutos_browser_desk(true));
    assert!(gated.tree.iter().all(|n| n.name != "Compose"));
    assert!(gated.tree.node(3).unwrap().states.contains(States::HIDDEN));
    assert!(g.take_site_asks().is_empty());
}

// ---- Task 44f: a web send is said yes to on the computer --------------------

/// The service's desktop with mail.example.com open in Firefox (0,0
/// 100x75), its "Done" (7) submitting a form.
fn svc_page_desk() -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{FIREFOX}")),
            name: "Inbox - Mozilla Firefox".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![3],
            ..Node::new(2, Role::Window)
        },
        Node {
            site: Some(MAIL_SITE.into()),
            bounds: rect(0, 10, 100, 65),
            children: vec![7],
            ..node(3, Role::RootWebArea, "Inbox")
        },
        Node {
            description: "⟦shape: submit⟧".into(),
            bounds: rect(60, 20, 30, 10),
            actions: vec![1],
            ..node(7, Role::Button, "Done")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(7))
}

#[tokio::test]
async fn a_phone_can_not_say_yes_to_a_web_send() {
    let saved = format!(
        "{BROWSER_SAVED}\n[sites.\"{MAIL_SITE}\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n"
    );
    let s = svc(Some(&saved));
    s.helper.push_pap(snap(&svc_page_desk(), 10));
    s.model
        .push(ACT, json!({ "node": "#7", "action": "press" }));
    s.model.push(DONE, json!({ "summary": "Sent." }));
    let ask = s.computer.start("Send the form".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("the press question", || !s.computer.pending().is_empty()).await;
    let q = s.computer.pending()[0].clone();
    assert!(
        q.summary.starts_with("Press \"Done\" on mail.example.com"),
        "{q:?}"
    );
    assert_eq!(
        q.details.last().map(String::as_str),
        Some(pikko_agent::ipc::APPROVE_ON_COMPUTER)
    );
    // A phone's yes is refused, and the question stays for the computer.
    match s.computer.refuses_remote_yes(q.id) {
        Some(Response::Refused { message, .. }) => {
            assert_eq!(message, pikko_agent::ipc::APPROVE_ON_COMPUTER)
        }
        other => panic!("{other:?}"),
    }
    assert!(s.computer.pending_one(q.id).is_some());
    // The computer's yes goes.
    s.computer.approve(q.id).await.expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    assert_eq!(s.helper.invokes().len(), 1);
    // Any other question is a phone's to answer.
    assert!(
        s.computer
            .refuses_remote_yes(uuid::Uuid::new_v4())
            .is_none()
    );
}

// ---- Task 45m (D6): a spend is said yes to on the computer, in any app ------

/// Mail (2) alone, with "Pay invoice" (7): no web page anywhere.
fn svc_spend_desk() -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2],
            bounds: rect(0, 0, 200, 150),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{MAIL}")),
            name: "Invoices".into(),
            bounds: rect(0, 0, 100, 75),
            children: vec![7],
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(60, 20, 30, 10),
            actions: vec![1],
            ..node(7, Role::Button, "Pay invoice")
        },
    ];
    Mirror::from_tree(0, 1, nodes, Some(7))
}

#[tokio::test]
async fn a_phone_can_never_say_yes_to_a_spend() {
    let s = svc(Some(MAIL_SAVED));
    s.helper.push_pap(snap(&svc_spend_desk(), 10));
    s.model
        .push(ACT, json!({ "node": "#7", "action": "press" }));
    s.model.push(DONE, json!({ "summary": "Paid." }));
    let ask = s.computer.start("Pay the invoice".into(), false).await;
    s.computer.approve(approval_id(&ask)).await.expect("ours");
    until("the press question", || !s.computer.pending().is_empty()).await;
    let q = s.computer.pending()[0].clone();
    assert!(q.summary.contains("Pay invoice"), "{q:?}");
    // Every card says where to say yes, a phone's too.
    assert_eq!(
        q.details.last().map(String::as_str),
        Some(pikko_agent::ipc::APPROVE_ON_COMPUTER)
    );
    // A phone's yes is refused, whatever its signature says, and the
    // question stays for the computer.
    match s.computer.refuses_remote_yes(q.id) {
        Some(Response::Refused { message, .. }) => {
            assert_eq!(message, pikko_agent::ipc::APPROVE_ON_COMPUTER)
        }
        other => panic!("{other:?}"),
    }
    assert!(s.computer.pending_one(q.id).is_some());
    assert!(s.helper.invokes().is_empty(), "nothing paid");
    // The computer's yes goes.
    s.computer.approve(q.id).await.expect("ours");
    until("the session to end", || !s.computer.session_active()).await;
    assert_eq!(s.helper.invokes().len(), 1);
}

// ---- A look and the phone's snapshot go by the same rights --------------------

/// Mail with "See" off.
const MAIL_UNSEEN: &str = "[apps.\"org.example.Mail\"]\nteach = true\n";
/// A password manager's site: never read, whatever is saved.
const NEVER_READ_SITE: &str = "https://bitwarden.com";

/// A button in Mail's window and one in Notes' (`svc_desk`).
fn mail_and_notes() -> Vec<Element> {
    vec![
        el("m", "Mail button", MAIL, frame(10.0, 10.0, 40.0, 20.0)),
        el("n", "Notes button", NOTES, frame(110.0, 10.0, 40.0, 20.0)),
    ]
}

/// A cloud look, approved: what the model was shown.
async fn look_now(s: &Svc) -> ModelCall {
    s.model.push_text("What is on the screen.");
    let id = approval_id(&s.computer.look(None).await);
    match s.computer.approve(id).await.expect("ours") {
        Response::Looked { .. } => {}
        other => panic!("{other:?}"),
    }
    s.model.describe_calls().pop().expect("one look")
}

/// The phone's snapshot, decoded.
async fn snapshot_now(s: &Svc) -> image::RgbImage {
    use base64::Engine as _;
    match s.computer.snapshot().await {
        Response::Snapshot { jpeg_base64, .. } => {
            let jpeg = base64::engine::general_purpose::STANDARD
                .decode(jpeg_base64)
                .unwrap();
            image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg)
                .unwrap()
                .to_rgb8()
        }
        other => panic!("{other:?}"),
    }
}

/// True when the snapshot is dark over the box (a JPEG is never exact).
fn dark(img: &image::RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
    (y0..y1).all(|y| (x0..x1).all(|x| img.get_pixel(x, y).0.iter().all(|c| *c < 24)))
}

fn mail_told(s: &Svc) -> Rights {
    let sent = s.helper.pap_rights_sent();
    let last = sent.last().expect("the helper is told the rights");
    Rights::from_bits(*last.get(MAIL).expect("Mail is decided"))
}

#[tokio::test]
async fn look_blacks_out_an_app_whose_see_is_off() {
    let s = svc(Some(MAIL_UNSEEN));
    s.helper.push_step(mail_and_notes(), cap());
    s.helper.advance();
    s.helper.push_pap(snap(&svc_desk(), 10));
    let call = look_now(&s).await;
    assert!(black(&call.png, 0, 0, 100, 75), "none of Mail's pixels");
    assert!(!black(&call.png, 100, 0, 200, 75), "Notes is shown");
    assert!(!call.outline.contains("Mail button"), "{}", call.outline);
    assert!(call.outline.contains("Notes button"), "{}", call.outline);
    // The helper takes the picture by the same rights, and lets them go after.
    assert!(!mail_told(&s).contains(Rights::SEE));
    assert_eq!(s.helper.pap_ends(), 1);
}

#[tokio::test]
async fn snapshot_blacks_out_an_app_whose_see_is_off() {
    let s = svc(Some(MAIL_UNSEEN));
    s.helper.push_step(mail_and_notes(), cap());
    s.helper.advance();
    s.helper.push_pap(snap(&svc_desk(), 10));
    let img = snapshot_now(&s).await;
    assert!(dark(&img, 4, 4, 96, 71), "none of Mail's pixels");
    assert!(!dark(&img, 104, 4, 196, 71), "Notes is shown");
    assert!(!mail_told(&s).contains(Rights::SEE));
    assert_eq!(s.helper.pap_ends(), 1);
}

#[tokio::test]
async fn look_and_snapshot_black_out_a_page_that_is_never_read() {
    let s = svc(Some(BROWSER_SAVED));
    s.helper.push_step(
        vec![el("c", "Compose", FIREFOX, frame(10.0, 50.0, 100.0, 30.0))],
        cap(),
    );
    s.helper.advance();
    s.helper
        .push_pap(snap(&browser_desk(Some(NEVER_READ_SITE), false), 10));
    let call = look_now(&s).await;
    assert!(
        black(&call.png, 0, 0, 200, 150),
        "none of the page's pixels"
    );
    assert!(!call.outline.contains("Compose"), "{}", call.outline);
    let img = snapshot_now(&s).await;
    assert!(dark(&img, 4, 4, 196, 146), "none of the page's pixels");
    // The helper is told the sites before each read.
    assert_eq!(s.helper.pap_sites_sent().len(), 2);
}

#[tokio::test]
async fn look_shows_a_page_whose_site_may_be_seen() {
    let saved = format!("{BROWSER_SAVED}[sites.\"{MAIL_SITE}\"]\nsee = true\nsee_text = true\n");
    let s = svc(Some(&saved));
    s.helper.push_step(
        vec![el("c", "Compose", FIREFOX, frame(10.0, 50.0, 100.0, 30.0))],
        cap(),
    );
    s.helper.advance();
    s.helper
        .push_pap(snap(&browser_desk(Some(MAIL_SITE), false), 10));
    let call = look_now(&s).await;
    assert!(!black(&call.png, 0, 50, 200, 150), "the page is shown");
    assert!(call.outline.contains("Compose"), "{}", call.outline);
}

#[tokio::test]
async fn snapshot_with_no_tree_shows_only_apps_that_may_be_seen() {
    // The tree can't be read: nobody knows where Mail's window is, so the
    // helper is told no app may be seen, and Mail's parts are black.
    let s = svc(Some(MAIL_UNSEEN));
    // On the JPEG's 8-pixel blocks, so no edge blurs into the boxes.
    s.helper.push_step(
        vec![
            el("m", "Mail button", MAIL, frame(16.0, 16.0, 32.0, 16.0)),
            el("n", "Notes button", NOTES, frame(112.0, 16.0, 32.0, 16.0)),
        ],
        cap(),
    );
    s.helper.advance();
    let img = snapshot_now(&s).await;
    assert!(dark(&img, 16, 16, 48, 32), "Mail's button is black");
    assert!(!dark(&img, 112, 16, 144, 32), "Notes' button is shown");
    assert_eq!(
        s.helper.pap_rights_sent().last(),
        Some(&std::collections::BTreeMap::new())
    );
    assert_eq!(s.helper.pap_ends(), 1);
}

#[tokio::test]
async fn look_on_the_device_leaves_out_an_app_whose_see_is_off() {
    let s = svc_on(Some(MAIL_UNSEEN), true);
    s.helper.push_pap(snap(&svc_desk(), 10));
    s.model.push_text("What is on the screen.");
    let id = approval_id(&s.computer.look(None).await);
    match s.computer.approve(id).await.expect("ours") {
        Response::Looked { .. } => {}
        other => panic!("{other:?}"),
    }
    let call = s.model.describe_calls().pop().expect("one look");
    assert!(!call.outline.contains("Apply"), "{}", call.outline);
    assert!(call.outline.contains("New note"), "{}", call.outline);
}
