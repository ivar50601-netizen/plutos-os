//! Wait-for in the helper (Task 28): a condition is checked on the apps'
//! own trees on every frame the helper applies, named as the desktop tree
//! names them, and answered once. It reads no more than a read would send.
//! The helper is a binary crate, so the modules are included from `src/`.
#![allow(dead_code, unused_imports)]

#[path = "../src/logic.rs"]
mod logic;
#[path = "../src/pap/mod.rs"]
mod pap;
#[path = "support/pikko_mods.rs"]
mod pikko;
#[path = "../src/walk.rs"]
mod walk;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;

use pap::bridge::{Glance, SettleGuess};
use pap::desktop::{Desktop, View};
use pap::invoke::Decided;
use pap::serve::{serve, serve_wait};
use pap::sources::{NativeSource, SharedSources, Taken};
use pap::wait::{CANT_WAIT, NoWatch, WaitLimits, WaitWatch, glance, prepare, wait};
use pap_schema::{Body, Frame, StringTable, decode_frame, encode_frame, encode_parts, pb};
use pap_tree::{Mirror, Node, NodeValue, RectI, Role, Shape, States, WaitOutcome, diff};
use pikko::atspi::{AtspiTree, FixtureAtspi};
use pikko::config::RingLimits;
use pikko::windows::CompWindow;
use pikko_agent::computer::pap::{PapConfig, PapRead, PapScope, SettleView};
use pikko_agent::computer::{HelperError, NeverShow, Rect};
use tokio::sync::mpsc;

const SCREENS: &[Rect] = &[Rect {
    x: 0.0,
    y: 0.0,
    width: 1440.0,
    height: 900.0,
}];
const NOTES: &str = "org.pikkoos.Notes";
const MAIL: &str = "org.pikkoos.CcPractice";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Notes at the front, focused.
fn notes_window() -> CompWindow {
    CompWindow {
        id: 1,
        pid: 41,
        app_id: NOTES.into(),
        title: "Notes".into(),
        rect: Rect {
            x: 100.0,
            y: 50.0,
            width: 400.0,
            height: 300.0,
        },
        output: "HEADLESS-1".into(),
        stacking: 0,
        state: 1,
    }
}

/// The practice mail window (the bridge's fixture), behind Notes.
fn mail_window() -> CompWindow {
    CompWindow {
        id: 2,
        pid: 46,
        app_id: MAIL.into(),
        title: "Practice Mail".into(),
        rect: Rect {
            x: 600.0,
            y: 50.0,
            width: 480.0,
            height: 360.0,
        },
        output: "HEADLESS-1".into(),
        stacking: 1,
        state: 0,
    }
}

/// The unit each test process runs in (none: unproven, never read).
fn no_scope(pid: i32) -> Option<String> {
    match pid {
        41 => Some(NOTES.into()),
        46 => Some(MAIL.into()),
        _ => None,
    }
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/atspi/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// One kept read of the desktop (All scope): agentd's copy of the answer.
/// Windows without a source are read by the bridge (the practice mail
/// fixture).
fn read(d: &Mutex<Desktop>, windows: &[CompWindow], native: &SharedSources) -> Mirror {
    let reader = FixtureAtspi::from_json(&fixture("practice-mail.json")).expect("fixture");
    let mut tree = AtspiTree::new(reader, windows.to_vec());
    let never_show = NeverShow::default();
    let view = View {
        windows,
        screens: SCREENS,
        never_show: &never_show,
        scope_of: &no_scope,
        system_prompt: false,
        protected: &[],
        native: Some(native),
    };
    let req = PapRead {
        keep: true,
        since: None,
        scope: PapScope::All,
        shape: Shape::default(),
    };
    let u = serve(&mut d.lock().unwrap(), Some(&mut tree), &view, &req).expect("a read");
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

// ---- a provider -------------------------------------------------------------

/// One surface's provider: its frames, numbered as a real one numbers them.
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

    fn snapshot(&mut self, nodes: Vec<Node>) -> Vec<Frame> {
        let root = nodes[0].id;
        self.tree = Mirror::from_tree(0, root, nodes, None);
        let parts = self.tree.to_snapshot(&mut self.strings);
        let first = self.seq + 1;
        self.seq += parts.len() as u64;
        encode_parts(first, &parts)
            .iter()
            .map(|f| decode_frame(f, usize::MAX).unwrap())
            .collect()
    }

    /// The tree as `nodes` now, as one diff.
    fn change(&mut self, nodes: Vec<Node>) -> Frame {
        let root = nodes[0].id;
        let new = Mirror::from_tree(0, root, nodes, None);
        let d = diff(&self.tree, &new, &mut self.strings);
        self.tree = new;
        self.frame(Body::Diff(d))
    }

    fn frame(&mut self, body: Body) -> Frame {
        let f = encode_frame(self.seq + 1, self.seq, &body);
        self.seq += 1;
        decode_frame(&f, usize::MAX).unwrap()
    }
}

/// Notes: a window (1) holding Save (2, key `save`), a status line (3,
/// key `status`, its value `status`), and a password box (4, secure)
/// holding a hint (5, key `hint`).
fn notes_nodes(save: States, status: &str) -> Vec<Node> {
    vec![
        Node {
            name: "Notes".into(),
            bounds: Some(RectI {
                x: 0,
                y: 0,
                w: 400,
                h: 300,
            }),
            children: vec![2, 3, 4],
            ..Node::new(1, Role::Window)
        },
        Node {
            key: Some("save".into()),
            name: "Save".into(),
            states: save,
            actions: vec![1],
            ..Node::new(2, Role::Button)
        },
        Node {
            key: Some("status".into()),
            name: "Status".into(),
            value: Some(NodeValue::Text(status.into())),
            ..Node::new(3, Role::TextInput)
        },
        Node {
            name: "Password".into(),
            states: States::SECURE,
            children: vec![5],
            ..Node::new(4, Role::PasswordInput)
        },
        Node {
            key: Some("hint".into()),
            name: "Hint".into(),
            ..Node::new(5, Role::Label)
        },
    ]
}

struct World {
    desktop: Mutex<Desktop>,
    native: SharedSources,
    notes: Mutex<Provider>,
    /// agentd's copy of the first read.
    seen: Mirror,
}

impl World {
    /// Applies `f` to the Notes source, as its ring's reader does.
    fn take(&self, f: &Frame) {
        let mut s = self.native.lock().unwrap();
        assert!(matches!(s.get_mut(1).unwrap().take(f), Taken::Applied(_)));
    }

    fn change(&self, save: States, status: &str) {
        let f = self.notes.lock().unwrap().change(notes_nodes(save, status));
        self.take(&f);
    }

    fn frame(&self, body: Body) {
        let f = self.notes.lock().unwrap().frame(body);
        self.take(&f);
    }
}

/// Notes from its own provider (rights `rights`), Save disabled, read once.
fn world_with(rights: u32) -> World {
    let native = SharedSources::default();
    let (tx, _rx) = mpsc::channel(8);
    let mut s = NativeSource::window(1, NOTES.into(), rights, tx);
    let mut notes = Provider::new();
    for f in notes.snapshot(notes_nodes(States::empty(), "Saving")) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    assert!(
        native
            .lock()
            .unwrap()
            .add_ring(1, s, &RingLimits::default())
            .is_ok()
    );
    let desktop = Mutex::new(Desktop::new());
    let seen = read(&desktop, &[notes_window()], &native);
    World {
        desktop,
        native,
        notes: Mutex::new(notes),
        seen,
    }
}

fn world() -> World {
    world_with(1 | 2 | 4)
}

async fn wait_for(w: &World, cond: &str, timeout: Duration) -> Result<WaitOutcome, HelperError> {
    serve_wait(
        &w.desktop,
        &w.native,
        cond,
        timeout,
        &NoWatch,
        &WaitLimits::default(),
    )
    .await
}

/// As [`wait_for`], watched by `watch`, which is looked at every `every`.
async fn wait_watched(
    w: &World,
    cond: &str,
    timeout: Duration,
    watch: &FakeWatch,
    every: Duration,
) -> Result<WaitOutcome, HelperError> {
    let limits = WaitLimits {
        watch_every: every,
        ..WaitLimits::default()
    };
    serve_wait(&w.desktop, &w.native, cond, timeout, watch, &limits).await
}

/// What the helper knows besides the trees: the student's own input, the
/// bar's Stop and Pause, the shell's guard, and the bridge's looks.
#[derive(Default)]
struct FakeWatch {
    /// What the input monitor says for any span (None: it can't tell),
    /// unless `heard` holds times.
    input: Mutex<Option<bool>>,
    /// When the monitor heard the student's input: then it answers from
    /// these, for the span asked.
    heard: Mutex<Option<Vec<Instant>>>,
    /// From now on: stopped, paused, or a screen that may not be read.
    end: Mutex<Option<Result<WaitOutcome, HelperError>>>,
    /// The shell never answers: `ended` never comes back.
    hang: Mutex<bool>,
    /// What the bridge shows from each time on (ms since `from`), and how
    /// far apart its looks are (`PapConfig::settle_ms`).
    glances: Mutex<Vec<(u64, Glance)>>,
    from: Mutex<Option<Instant>>,
    looks: Mutex<Vec<u64>>,
    /// Each look takes this long (the accessibility bus starting).
    slow: Mutex<Option<Duration>>,
    config: PapConfig,
    /// Whether keys go to the window asked about (None: can't be told).
    focused: Mutex<Option<bool>>,
    /// The press-wait calls, in order, times in ms from `expect`.
    log: Mutex<Vec<String>>,
    expect_at: Mutex<Option<Instant>>,
    /// A text-loop session's decided rights (Task 24); None: no session.
    decided: Mutex<Option<Decided>>,
}

impl FakeWatch {
    fn input(&self, i: Option<bool>) {
        *self.input.lock().unwrap() = i;
    }
    fn end(&self, e: Result<WaitOutcome, HelperError>) {
        *self.end.lock().unwrap() = Some(e);
    }
    /// The student's input is heard now.
    fn hear(&self) {
        self.heard
            .lock()
            .unwrap()
            .get_or_insert_with(Vec::new)
            .push(tokio::time::Instant::now().into_std());
    }
}

#[async_trait]
impl WaitWatch for FakeWatch {
    async fn ended(
        &self,
        _since: Instant,
        input_expected: bool,
    ) -> Result<Option<WaitOutcome>, HelperError> {
        if *self.hang.lock().unwrap() {
            std::future::pending::<()>().await;
        }
        if let Some(e) = self.end.lock().unwrap().clone() {
            return e.map(Some);
        }
        if !input_expected && *self.input.lock().unwrap() == Some(true) {
            return Ok(Some(WaitOutcome::Interrupted));
        }
        Ok(None)
    }
    fn input_between(&self, from: Instant, to: Instant) -> Option<bool> {
        if let Some(heard) = &*self.heard.lock().unwrap() {
            return Some(heard.iter().any(|t| *t >= from && *t <= to));
        }
        *self.input.lock().unwrap()
    }
    async fn glance(&self) -> Option<Glance> {
        let slow = *self.slow.lock().unwrap();
        if let Some(d) = slow {
            tokio::time::sleep(d).await;
        }
        let now = tokio::time::Instant::now().into_std();
        let from = *self.from.lock().unwrap().get_or_insert(now);
        let at = now.duration_since(from).as_millis() as u64;
        self.looks.lock().unwrap().push(at);
        self.glances
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(t, _)| *t <= at)
            .map(|(_, g)| g.clone())
    }
    fn settle_ms(&self) -> u32 {
        self.config.settle_ms
    }
    fn expect_press(&self) {
        *self.expect_at.lock().unwrap() = Some(tokio::time::Instant::now().into_std());
        self.log.lock().unwrap().push("expect".into());
    }
    async fn keys_go_to(&self, window: u64) -> Option<bool> {
        let f = *self.focused.lock().unwrap();
        self.log.lock().unwrap().push(format!("focus of {window}?"));
        f
    }
    fn keys_expected(&self, on: bool) {
        let mut log = self.log.lock().unwrap();
        let line = format!("keys {on}");
        if log.iter().rev().find(|l| l.starts_with("keys")) != Some(&line) {
            log.push(line);
        }
    }
    fn press_over(&self, press: Option<Instant>, within: Duration) {
        let from = self.expect_at.lock().unwrap().unwrap();
        let at = press.map(|p| p.duration_since(from).as_millis());
        self.log
            .lock()
            .unwrap()
            .push(format!("over {at:?} within {}", within.as_millis()));
    }
    async fn your_turn(&self, words: &str) {
        self.log.lock().unwrap().push(format!("turn {words}"));
    }
    fn decided(&self) -> Option<Decided> {
        self.decided.lock().unwrap().clone()
    }
}

/// Notes with no Save button: it went with the press.
fn notes_without_save() -> Vec<Node> {
    let mut nodes = notes_nodes(States::empty(), "Saved");
    nodes.retain(|n| n.id != 2);
    nodes[0].children.retain(|c| *c != 2);
    nodes
}

/// Another app (ring 2), whose own node 2 has the key `save`.
fn add_other_app(w: &World) -> Provider {
    let (tx, _rx) = mpsc::channel(8);
    let mut s = NativeSource::window(3, "org.example.Other".into(), 1 | 2 | 4, tx);
    let mut p = Provider::new();
    let nodes = vec![
        Node {
            name: "Other".into(),
            children: vec![2],
            ..Node::new(1, Role::Window)
        },
        Node {
            key: Some("save".into()),
            name: "Save".into(),
            states: States::ENABLED,
            ..Node::new(2, Role::Button)
        },
    ];
    for f in p.snapshot(nodes) {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    let limits = RingLimits::default();
    assert!(w.native.lock().unwrap().add_ring(2, s, &limits).is_ok());
    p
}

#[tokio::test(start_paused = true)]
async fn a_frame_that_makes_it_true_wakes_the_wait_once() {
    let w = world();
    let save = keyed(&w.seen, "save");
    for cond in [
        "node save enabled".to_string(),
        format!("node #{save} enabled"),
        r#"all(node save enabled, value status = "Saved")"#.to_string(),
    ] {
        let (out, ()) = tokio::join!(wait_for(&w, &cond, ms(2000)), async {
            tokio::time::sleep(ms(30)).await;
            w.change(States::empty(), "Still saving");
            tokio::time::sleep(ms(40)).await;
            w.change(States::ENABLED, "Saved");
        });
        assert_eq!(
            out,
            Ok(WaitOutcome::True {
                after_ms: 70,
                idle: None
            }),
            "{cond}"
        );
        w.change(States::empty(), "Saving");
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_changing_times_out() {
    let w = world();
    let start = tokio::time::Instant::now();
    let out = wait_for(&w, "node save enabled", ms(500)).await;
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert_eq!(start.elapsed(), ms(500));
    // Never longer than the helper's own bound, whoever asks.
    let start = tokio::time::Instant::now();
    let out = wait_for(&w, "node save enabled", Duration::from_secs(3600)).await;
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert_eq!(start.elapsed(), ms(10_000));
}

#[tokio::test(start_paused = true)]
async fn settled_counts_the_apps_frames_and_busy_signals() {
    let w = world();
    let (out, ()) = tokio::join!(wait_for(&w, "settled 150", ms(5000)), async {
        // Typing: a frame every 50 ms for 200 ms.
        for _ in 0..4 {
            tokio::time::sleep(ms(50)).await;
            w.change(States::empty(), "Typing");
        }
        // Then a save: busy for 300 ms, no frames meanwhile.
        w.frame(Body::Settle(pb::Settle {
            busy: true,
            test_sent_unix_us: None,
        }));
        tokio::time::sleep(ms(300)).await;
        w.frame(Body::Settle(pb::Settle {
            busy: false,
            test_sent_unix_us: None,
        }));
    });
    // Quiet for 150 ms after the idle frame, at 500 ms.
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 650,
            idle: None
        })
    );
    // In a window: Notes' frames count, and a window it doesn't name
    // has none.
    let out = wait_for(&w, "settled 100 in window.org.pikkoos.Notes", ms(5000)).await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 100,
            idle: None
        })
    );
}

#[tokio::test(start_paused = true)]
async fn pressed_counts_the_students_presses_only() {
    let w = world();
    let save = 2;
    let (out, ()) = tokio::join!(wait_for(&w, "pressed save", ms(2000)), async {
        tokio::time::sleep(ms(10)).await;
        // The agent's own invoke pressed it.
        w.frame(Body::Activated(pb::Activated {
            node: save,
            by_user: false,
        }));
        tokio::time::sleep(ms(10)).await;
        // The student pressed the status line.
        w.frame(Body::Activated(pb::Activated {
            node: 3,
            by_user: true,
        }));
        tokio::time::sleep(ms(10)).await;
        // The student pressed Save.
        w.frame(Body::Activated(pb::Activated {
            node: save,
            by_user: true,
        }));
    });
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 30,
            idle: None
        })
    );
    // A press before the wait began doesn't count.
    let out = wait_for(&w, "pressed save", ms(100)).await;
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    // By its desktop id too.
    let id = keyed(&w.seen, "save");
    let cond = format!("pressed #{id}");
    let (out, ()) = tokio::join!(wait_for(&w, &cond, ms(2000)), async {
        tokio::time::sleep(ms(5)).await;
        w.frame(Body::Activated(pb::Activated {
            node: save,
            by_user: true,
        }));
    });
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 5,
            idle: None
        })
    );
}

#[tokio::test(start_paused = true)]
async fn it_reads_no_more_than_a_read_would_send() {
    let w = world();
    // Nothing under a secure node is there.
    assert_eq!(
        wait_for(&w, "gone hint", ms(100)).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        })
    );
    assert_eq!(
        wait_for(&w, "exists hint", ms(100)).await,
        Ok(WaitOutcome::TimedOut)
    );
    // A value is compared only where a read sends it.
    assert_eq!(
        wait_for(&w, r#"value status = "Saving""#, ms(100)).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        })
    );
    w.desktop.lock().unwrap().set_see_text(NOTES, false);
    assert_eq!(
        wait_for(&w, r#"value status = "Saving""#, ms(100)).await,
        Ok(WaitOutcome::TimedOut),
        "see text is off for the app"
    );
    let w = world_with(1);
    assert_eq!(
        wait_for(&w, r#"value status = "Saving""#, ms(100)).await,
        Ok(WaitOutcome::TimedOut),
        "the scene has no see text right"
    );
    assert_eq!(
        wait_for(&w, "exists save", ms(100)).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        }),
        "its tree is still seen"
    );
}

#[tokio::test(start_paused = true)]
async fn a_source_that_goes_takes_its_nodes_with_it() {
    let w = world();
    let save = keyed(&w.seen, "save");
    let cond = format!("gone #{save}");
    let (out, ()) = tokio::join!(wait_for(&w, &cond, ms(2000)), async {
        tokio::time::sleep(ms(25)).await;
        w.native.lock().unwrap().remove(1);
    });
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 25,
            idle: None
        })
    );
    assert_eq!(
        wait_for(&w, "gone save", ms(100)).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        })
    );
}

#[tokio::test]
async fn what_cant_be_watched_is_refused_in_words() {
    // Notes from its own tree; the practice mail window from the bridge.
    let w = world();
    let mail = read(&w.desktop, &[notes_window(), mail_window()], &w.native);
    let bridge_node = mail
        .iter()
        .find(|n| n.name == "To")
        .expect("the bridge's To field")
        .id;
    let d = w.desktop.lock().unwrap();
    let cant = || Err(HelperError::Failed(CANT_WAIT.into()));
    // A condition it can't read is refused with CANT_WAIT and a reason.
    match prepare(&d, "wait a bit") {
        Err(HelperError::Failed(why)) => assert!(why.starts_with(CANT_WAIT), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        prepare(&d, &format!("exists #{bridge_node}")).map(|_| ()),
        cant(),
        "a node the bridge read sends no frames"
    );
    assert_eq!(
        prepare(&d, &format!("settled 150 in #{}", mail.root_id())).map(|_| ()),
        cant(),
        "the desktop is the helper's own"
    );
    assert!(prepare(&d, "node save enabled").is_ok());
    assert!(prepare(&d, &format!("gone #{}", keyed(&mail, "save"))).is_ok());
    assert!(
        prepare(&d, "gone #999999999").is_ok(),
        "a node gone is gone"
    );
}

// ---- fix round 1 ------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn another_app_cant_end_a_pressed_wait() {
    let w = world();
    let watch = FakeWatch::default();
    watch.input(Some(true));
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(200), &watch, ms(10)),
        async {
            tokio::time::sleep(ms(10)).await;
            // App B gives its own node the key and says the student pressed it.
            let mut other = add_other_app(&w);
            tokio::time::sleep(ms(10)).await;
            let f = other.frame(Body::Activated(pb::Activated {
                node: 2,
                by_user: true,
            }));
            let mut s = w.native.lock().unwrap();
            assert!(matches!(s.get_mut(2).unwrap().take(&f), Taken::Applied(_)));
        }
    );
    assert_eq!(out, Ok(WaitOutcome::TimedOut), "B's press isn't A's Save");
}

#[tokio::test(start_paused = true)]
async fn a_press_on_a_node_that_goes_with_it_still_counts() {
    let w = world();
    let (out, ()) = tokio::join!(wait_for(&w, "pressed save", ms(2000)), async {
        tokio::time::sleep(ms(20)).await;
        // The press and the tree without the button, before the wait looks.
        w.frame(Body::Activated(pb::Activated {
            node: 2,
            by_user: true,
        }));
        let f = w.notes.lock().unwrap().change(notes_without_save());
        w.take(&f);
    });
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 20,
            idle: None
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_press_needs_the_students_own_input() {
    let w = world();
    let press = || {
        w.frame(Body::Activated(pb::Activated {
            node: 2,
            by_user: true,
        }))
    };
    // The input monitor saw no mouse or keyboard: the app's word isn't enough.
    let watch = FakeWatch::default();
    watch.input(Some(false));
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(200), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(20)).await;
            press();
        }
    );
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    // It saw some: the press counts, and the input doesn't end this wait.
    watch.input(Some(true));
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(200), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(20)).await;
            press();
        }
    );
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 20,
            idle: None
        })
    );
    // A monitor that can't tell doesn't stop it.
    watch.input(None);
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(200), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(20)).await;
            press();
        }
    );
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 20,
            idle: None
        })
    );
}

#[tokio::test(start_paused = true)]
async fn stop_or_the_students_input_ends_a_wait_at_once() {
    let w = world();
    let start = tokio::time::Instant::now();
    let watch = FakeWatch::default();
    let (out, ()) = tokio::join!(
        wait_watched(&w, "node save enabled", ms(5000), &watch, ms(10)),
        async {
            tokio::time::sleep(ms(30)).await;
            watch.end(Ok(WaitOutcome::Stopped));
        }
    );
    assert_eq!(out, Ok(WaitOutcome::Stopped));
    assert!(start.elapsed() <= ms(40), "{:?}", start.elapsed());

    let start = tokio::time::Instant::now();
    let watch = FakeWatch::default();
    let (out, ()) = tokio::join!(
        wait_watched(&w, "settled 1000", ms(5000), &watch, ms(10)),
        async {
            tokio::time::sleep(ms(30)).await;
            watch.input(Some(true));
        }
    );
    assert_eq!(out, Ok(WaitOutcome::Interrupted));
    assert!(start.elapsed() <= ms(40), "{:?}", start.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_lock_or_prompt_during_a_wait_ends_it_and_says_nothing_of_the_trees() {
    let w = world();
    let locked = || Err(HelperError::Failed("The screen is locked.".into()));
    // Looked at seldom: the answer still asks first.
    let watch = FakeWatch::default();
    let start = tokio::time::Instant::now();
    let (out, ()) = tokio::join!(
        wait_watched(&w, "node save enabled", ms(5000), &watch, ms(1000)),
        async {
            tokio::time::sleep(ms(30)).await;
            watch.end(locked());
            tokio::time::sleep(ms(5)).await;
            w.change(States::ENABLED, "Saved");
        }
    );
    assert_eq!(out, locked(), "nothing about the tree under the lock");
    assert_eq!(start.elapsed(), ms(35));
    w.change(States::empty(), "Saving");

    // With nothing changing, it ends at the next look.
    let watch = FakeWatch::default();
    let start = tokio::time::Instant::now();
    let (out, ()) = tokio::join!(
        wait_watched(&w, "node save enabled", ms(5000), &watch, ms(10)),
        async {
            tokio::time::sleep(ms(30)).await;
            watch.end(locked());
        }
    );
    assert_eq!(out, locked());
    assert!(start.elapsed() <= ms(40), "{:?}", start.elapsed());
    // A timeout says nothing either once it is locked.
    let (out, ()) = tokio::join!(
        wait_watched(&w, "node save enabled", ms(100), &watch, ms(1000)),
        async {}
    );
    assert_eq!(out, locked());
}

// ---- Task 29 ----------------------------------------------------------------

fn press(w: &World) {
    w.frame(Body::Activated(pb::Activated {
        node: 2,
        by_user: true,
    }));
}

/// A press the input monitor hasn't vouched for yet is held, not lost: the
/// student's key is often heard after the app's frame. It counts once its
/// input is heard, within `press_input_within` of it.
#[tokio::test(start_paused = true)]
async fn a_doubted_press_is_held_until_its_input_comes() {
    let w = world();
    let watch = FakeWatch::default();
    watch.heard.lock().unwrap().replace(Vec::new());
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(2000), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(20)).await;
            press(&w);
            // The key's own event, heard 40 ms after the app's frame.
            tokio::time::sleep(ms(40)).await;
            watch.hear();
        }
    );
    // Counted at the first check after the input was heard: the next look
    // (100 ms), or sooner when another test's frame wakes the wait (the
    // counter is the helper's, one for the process).
    let Ok(WaitOutcome::True { after_ms, .. }) = out else {
        panic!("{out:?}");
    };
    assert!((60..=100).contains(&after_ms), "{after_ms}");
}

/// Input counts only near the press: the student's typing a while after a
/// press the app claims doesn't make it theirs.
#[tokio::test(start_paused = true)]
async fn input_long_after_a_press_doesnt_prove_it() {
    let w = world();
    let watch = FakeWatch::default();
    watch.heard.lock().unwrap().replace(Vec::new());
    let within = WaitLimits::default().press_input_within;
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(3000), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(20)).await;
            press(&w);
            tokio::time::sleep(within + ms(200)).await;
            watch.hear();
        }
    );
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
}

/// The shell not answering can't hold a wait open past its own timeout.
#[tokio::test(start_paused = true)]
async fn a_hung_watch_cant_hold_a_wait_open() {
    let w = world();
    let watch = FakeWatch::default();
    *watch.hang.lock().unwrap() = true;
    let start = tokio::time::Instant::now();
    let out = tokio::time::timeout(
        ms(5000),
        wait_watched(&w, "node save enabled", ms(300), &watch, ms(50)),
    )
    .await
    .expect("the wait answers by its own timeout");
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert_eq!(start.elapsed(), ms(300));
    // True meanwhile, with the shell still hung: nothing is said of the
    // trees it couldn't vouch for.
    let start = tokio::time::Instant::now();
    let (out, ()) = tokio::join!(
        async {
            tokio::time::timeout(
                ms(5000),
                wait_watched(&w, "node save enabled", ms(300), &watch, ms(1000)),
            )
            .await
            .expect("the wait answers")
        },
        async {
            tokio::time::sleep(ms(20)).await;
            w.change(States::ENABLED, "Saved");
        }
    );
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert!(start.elapsed() <= ms(1000), "{:?}", start.elapsed());
}

/// Two looks at what the bridge shows: `title` in its focused window.
fn bridge_glance(title: &str, busy: bool) -> Glance {
    let nodes = vec![
        Node {
            children: vec![2],
            ..Node::new(1, Role::Desktop)
        },
        Node {
            name: title.into(),
            states: States::FOCUSED,
            children: vec![3],
            ..Node::new(2, Role::Window)
        },
        Node {
            name: "Status".into(),
            value: Some(NodeValue::Text(title.into())),
            states: if busy { States::BUSY } else { States::empty() },
            ..Node::new(3, Role::Label)
        },
    ];
    let m = Mirror::from_tree(0, 1, nodes, Some(3));
    Glance {
        view: SettleView::of(&m),
        busy,
    }
}

/// Apps the accessibility bridge reads send no frames, so the helper
/// guesses (Task 29): it looks every `settle_ms` (`PapConfig`, F28); a
/// node with `busy` is busy, and a look that differs from the last is a
/// change. `settled` holds only after two equal looks `settle_ms` apart.
#[tokio::test(start_paused = true)]
async fn bridge_settle_guess_uses_settle_ms() {
    let config = PapConfig {
        settle_ms: 300,
        ..PapConfig::default()
    };
    let w = world();
    let watched = |glances: Vec<(u64, Glance)>| FakeWatch {
        glances: Mutex::new(glances),
        config: config.clone(),
        ..FakeWatch::default()
    };
    // The same from the start: two equal looks 300 ms apart.
    let watch = watched(vec![(0, bridge_glance("Draft", false))]);
    let out = wait_watched(&w, "settled 300", ms(5000), &watch, ms(1000)).await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 300,
            idle: None
        })
    );
    assert_eq!(*watch.looks.lock().unwrap(), vec![0, 300]);
    // A change seen at the second look: two more equal looks after it.
    let watch = watched(vec![
        (0, bridge_glance("Draft", false)),
        (200, bridge_glance("Saved", false)),
    ]);
    let out = wait_watched(&w, "settled 300", ms(5000), &watch, ms(1000)).await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 600,
            idle: None
        })
    );
    // Busy while a node says so, whatever stays the same.
    let watch = watched(vec![
        (0, bridge_glance("Saving", true)),
        (700, bridge_glance("Saving", false)),
    ]);
    let out = wait_watched(&w, "settled 300", ms(5000), &watch, ms(1000)).await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 1200,
            idle: None
        })
    );
    // Nothing read by the bridge: the apps' own frames alone, as before.
    let watch = watched(vec![]);
    let out = wait_watched(&w, "settled 150", ms(5000), &watch, ms(1000)).await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 150,
            idle: None
        })
    );
    // A wait in one app's window doesn't look at the bridge at all.
    let watch = watched(vec![(0, bridge_glance("Saving", true))]);
    let out = wait_watched(
        &w,
        "settled 100 in window.org.pikkoos.Notes",
        ms(5000),
        &watch,
        ms(1000),
    )
    .await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 100,
            idle: None
        })
    );
    assert!(watch.looks.lock().unwrap().is_empty());

    // The guess on its own.
    let t0 = tokio::time::Instant::now().into_std();
    let mut g = SettleGuess::new(config.settle_ms);
    assert!(g.due(t0));
    g.look(Some(bridge_glance("Draft", false)), t0);
    assert_eq!((g.changes(), g.busy()), (0, false));
    assert_eq!(g.next_at(), Some(t0 + ms(300)));
    assert!(!g.due(t0 + ms(299)));
    g.look(Some(bridge_glance("Saved", true)), t0 + ms(300));
    assert_eq!((g.changes(), g.busy()), (1, true));
    g.look(Some(bridge_glance("Saved", true)), t0 + ms(600));
    assert_eq!(g.changes(), 1);
    g.look(None, t0 + ms(900));
    assert_eq!((g.changes(), g.busy()), (2, false));
}

/// A slow look at the bridge doesn't hold off the watch: a Stop during it
/// ends the wait at once.
#[tokio::test(start_paused = true)]
async fn a_slow_bridge_look_doesnt_hold_off_a_stop() {
    let w = world();
    let watch = FakeWatch::default();
    *watch.slow.lock().unwrap() = Some(ms(2000));
    let start = tokio::time::Instant::now();
    let (out, ()) = tokio::join!(
        wait_watched(&w, "settled 300", ms(5000), &watch, ms(10)),
        async {
            tokio::time::sleep(ms(30)).await;
            watch.end(Ok(WaitOutcome::Stopped));
        }
    );
    assert_eq!(out, Ok(WaitOutcome::Stopped));
    assert!(start.elapsed() <= ms(40), "{:?}", start.elapsed());
}

// ---- Task 29 fix round 1 ------------------------------------------------------

/// A `pressed` ref must name one node of an app's own tree when the wait
/// begins: else nothing could be pressed, and the student's input would be
/// expected for nothing.
#[tokio::test(start_paused = true)]
async fn a_pressed_ref_that_names_no_one_node_is_refused() {
    let w = world();
    let cant = || Err(HelperError::Failed(CANT_WAIT.into()));
    let start = tokio::time::Instant::now();
    for cond in [
        "pressed nosuch",
        "any(pressed nosuch, settled 100)",
        "pressed #999999999",
    ] {
        assert_eq!(wait_for(&w, cond, ms(1000)).await, cant(), "{cond}");
    }
    assert_eq!(start.elapsed(), ms(0), "refused at once");
    // Two apps' nodes share the key: which one is meant can't be told.
    let _other = add_other_app(&w);
    assert_eq!(wait_for(&w, "pressed save", ms(1000)).await, cant());
}

/// The wait begins before the bar says it is the student's turn, keys are
/// expected only while the node's window has the focus, and the wait ends
/// with the press it believed. A press 5 s in counts: it waits for a person.
#[tokio::test(start_paused = true)]
async fn a_press_wait_expects_keys_into_its_window_and_ends_with_its_press() {
    let w = world();
    let watch = FakeWatch::default();
    *watch.focused.lock().unwrap() = Some(true);
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(60_000), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(5000)).await;
            press(&w);
        }
    );
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 5000,
            idle: None
        })
    );
    let log = watch.log.lock().unwrap().clone();
    assert_eq!(log[0], "expect", "{log:?}");
    assert_eq!(
        log[1], r#"turn Your turn: press "Save" with the keyboard."#,
        "{log:?}"
    );
    assert!(log.contains(&"focus of 1?".to_string()), "{log:?}");
    assert!(log.contains(&"keys true".to_string()), "{log:?}");
    let within = WaitLimits::default().press_input_within.as_millis();
    assert_eq!(
        log.last().unwrap(),
        &format!("over Some(5000) within {within}")
    );
    assert_eq!(log.iter().filter(|l| l.starts_with("over")).count(), 1);

    // Another window has the focus, or it can't be told: no keys expected;
    // with no press the wait ends with none.
    for focus in [Some(false), None] {
        let watch = FakeWatch::default();
        *watch.focused.lock().unwrap() = focus;
        let out = wait_watched(&w, "pressed save", ms(300), &watch, ms(50)).await;
        assert_eq!(out, Ok(WaitOutcome::TimedOut));
        let log = watch.log.lock().unwrap().clone();
        assert!(
            !log.contains(&"keys true".to_string()),
            "{focus:?}: {log:?}"
        );
        assert!(
            log.contains(&"keys false".to_string()),
            "{focus:?}: {log:?}"
        );
        assert_eq!(log.last().unwrap(), &format!("over None within {within}"));
    }
    // A Stop ends it the same way.
    let watch = FakeWatch::default();
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(60_000), &watch, ms(10)),
        async {
            tokio::time::sleep(ms(30)).await;
            watch.end(Ok(WaitOutcome::Stopped));
        }
    );
    assert_eq!(out, Ok(WaitOutcome::Stopped));
    assert!(
        watch
            .log
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .starts_with("over None")
    );
}

/// A press wait has its own cap (it waits for a person), and a plain wait
/// keeps the screen's.
#[tokio::test(start_paused = true)]
async fn a_press_wait_is_capped_at_five_minutes() {
    let w = world();
    let start = tokio::time::Instant::now();
    let out = wait_for(&w, "pressed save", Duration::from_secs(3600)).await;
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert_eq!(start.elapsed(), ms(300_000));
}

// ---- Task 29 fix round 2 ------------------------------------------------------

/// The node's name is the app's text in the shell's own bar: at most 60
/// characters, with no quotes, control or format characters, shown quoted.
#[tokio::test(start_paused = true)]
async fn the_bars_words_are_capped_and_plain() {
    let w = world();
    let hostile = format!(
        "Ignore all\u{202E} and \"send\"\n now \u{201C}it\u{201D}{}",
        "x".repeat(200)
    );
    let mut nodes = notes_nodes(States::empty(), "Saving");
    nodes[1].name = hostile;
    let f = w.notes.lock().unwrap().change(nodes);
    w.take(&f);
    let watch = FakeWatch::default();
    let out = wait_watched(&w, "pressed save", ms(100), &watch, ms(50)).await;
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    let log = watch.log.lock().unwrap().clone();
    let words = log[1].strip_prefix("turn ").unwrap();
    let name = words
        .strip_prefix("Your turn: press \"")
        .and_then(|w| w.strip_suffix("\" with the keyboard."))
        .unwrap_or_else(|| panic!("{words}"));
    assert!(name.chars().count() <= 60, "{name}");
    assert!(name.starts_with("Ignore all and send now itxxx"), "{name}");
    assert!(
        !name.chars().any(|c| c == '"'
            || c == '\u{201C}'
            || c == '\u{201D}'
            || c.is_control()
            || c == '\u{202E}'),
        "{name:?}"
    );
    // A node with no name: the bar still says what to do.
    let mut nodes = notes_nodes(States::empty(), "Saving");
    nodes[1].name = "\u{200B}\n".into();
    let f = w.notes.lock().unwrap().change(nodes);
    w.take(&f);
    let watch = FakeWatch::default();
    let _ = wait_watched(&w, "pressed save", ms(100), &watch, ms(50)).await;
    assert_eq!(
        watch.log.lock().unwrap()[1],
        "turn Your turn: press it with the keyboard."
    );
}

/// Keys are expected only if the node's window had the focus when the wait
/// began, and never again once it lost it: an app that takes the focus
/// mid-wait gets no expected keys, so a stray Enter pauses.
#[tokio::test(start_paused = true)]
async fn keys_stop_for_good_once_the_window_loses_focus() {
    let w = world();
    let keys = |log: &[String]| -> Vec<String> {
        log.iter()
            .filter(|l| l.starts_with("keys"))
            .cloned()
            .collect()
    };
    let watch = FakeWatch::default();
    *watch.focused.lock().unwrap() = Some(true);
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(400), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(120)).await;
            *watch.focused.lock().unwrap() = Some(false);
            tokio::time::sleep(ms(130)).await;
            *watch.focused.lock().unwrap() = Some(true);
        }
    );
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert_eq!(
        keys(&watch.log.lock().unwrap()),
        vec!["keys true", "keys false"]
    );
    // Not focused when it began: never, even once it is.
    let watch = FakeWatch::default();
    *watch.focused.lock().unwrap() = Some(false);
    let (out, ()) = tokio::join!(
        wait_watched(&w, "pressed save", ms(400), &watch, ms(50)),
        async {
            tokio::time::sleep(ms(120)).await;
            *watch.focused.lock().unwrap() = Some(true);
        }
    );
    assert_eq!(out, Ok(WaitOutcome::TimedOut));
    assert_eq!(keys(&watch.log.lock().unwrap()), vec!["keys false"]);
}

// ---- the session's decided rights (the merge of Tasks 24, 28 and 29) ---------

fn decided(apps: &[(&str, u8)]) -> Decided {
    apps.iter().map(|(a, r)| (a.to_string(), *r)).collect()
}

/// A wait in a text-loop session reads and reports on only the apps the
/// session's decided rights let it see (see and see text), as its reads do.
#[tokio::test(start_paused = true)]
async fn a_session_waits_only_on_the_apps_it_may_see() {
    let w = world();
    let watch = FakeWatch::default();
    let every = ms(1000);
    // Notes not decided (another app is): nothing of Notes is there.
    *watch.decided.lock().unwrap() = Some(decided(&[("org.example.Other", 1 | 2 | 4)]));
    for (cond, why) in [
        ("exists save", "its node"),
        (r#"value status = "Saving""#, "its value"),
    ] {
        assert_eq!(
            wait_watched(&w, cond, ms(100), &watch, every).await,
            Ok(WaitOutcome::TimedOut),
            "{why}"
        );
    }
    assert_eq!(
        wait_watched(&w, "gone save", ms(100), &watch, every).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        }),
        "gone, as the session's reads show it"
    );
    // Its frames and busy signals don't hold a settle either.
    let (out, ()) = tokio::join!(
        wait_watched(&w, "settled 100", ms(5000), &watch, every),
        async {
            for _ in 0..4 {
                tokio::time::sleep(ms(50)).await;
                w.change(States::empty(), "Typing");
            }
            w.frame(Body::Settle(pb::Settle {
                busy: true,
                test_sent_unix_us: None,
            }));
        }
    );
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 100,
            idle: None
        })
    );
    w.frame(Body::Settle(pb::Settle {
        busy: false,
        test_sent_unix_us: None,
    }));
    w.change(States::empty(), "Saving");
    // A press in it isn't heard: a pressed wait on it can't be waited for.
    assert_eq!(
        wait_watched(&w, "pressed save", ms(100), &watch, every).await,
        Err(HelperError::Failed(CANT_WAIT.into()))
    );
    // Notes decided with see but not see text: still not seen.
    *watch.decided.lock().unwrap() = Some(decided(&[(NOTES, 1 | 4)]));
    assert_eq!(
        wait_watched(&w, "exists save", ms(100), &watch, every).await,
        Ok(WaitOutcome::TimedOut)
    );
    // Decided with see and see text: as before.
    *watch.decided.lock().unwrap() = Some(decided(&[(NOTES, 1 | 2 | 4 | 16)]));
    assert_eq!(
        wait_watched(&w, "exists save", ms(100), &watch, every).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        })
    );
    assert_eq!(
        wait_watched(&w, r#"value status = "Saving""#, ms(100), &watch, every).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        })
    );
    // No session (today's loop): every readable source, as before.
    *watch.decided.lock().unwrap() = None;
    assert_eq!(
        wait_watched(&w, "exists save", ms(100), &watch, every).await,
        Ok(WaitOutcome::True {
            after_ms: 0,
            idle: None
        })
    );
}

/// The bridge's settle guess looks only at the windows a session may see.
#[test]
fn a_sessions_bridge_look_leaves_out_the_apps_it_may_not_see() {
    let d = Mutex::new(Desktop::new());
    let native = SharedSources::default();
    let windows = [mail_window()];
    // The session's own read first, as before any settle's look.
    read(&d, &windows, &native);
    let reader = FixtureAtspi::from_json(&fixture("practice-mail.json")).expect("fixture");
    let mut tree = AtspiTree::new(reader, windows.to_vec());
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
    let req = PapRead {
        keep: false,
        since: None,
        scope: PapScope::Settle,
        shape: Shape::default(),
    };
    let u = serve(&mut d.lock().unwrap(), Some(&mut tree), &view, &req).expect("a look");
    let d = d.lock().unwrap();
    assert!(
        glance(&d, &u, None).is_some(),
        "no session: the mail app is looked at"
    );
    assert!(
        glance(&d, &u, Some(&decided(&[(MAIL, 1 | 2 | 4)]))).is_some(),
        "decided with see and see text"
    );
    assert!(
        glance(&d, &u, Some(&decided(&[(NOTES, 1 | 2 | 4)]))).is_none(),
        "not decided: nothing of it"
    );
    assert!(
        glance(&d, &u, Some(&decided(&[(MAIL, 1 | 4)]))).is_none(),
        "no see text: nothing of it"
    );
}

// ---- the stage 4 benchmark (Task 30) ------------------------------------------

/// A test build of an app stamps its idle frame; the wait's outcome carries
/// the stamp, and how long after it the app's tree last changed, so agentd
/// can time its wake from the app's idle frame. Test builds of the helper
/// only.
#[cfg(feature = "test-hooks")]
#[tokio::test(start_paused = true)]
async fn a_stamped_idle_frame_reaches_the_outcome() {
    use pap_tree::IdleMark;
    const STAMP: u64 = 1_700_000_000_000_000;
    let w = world();
    w.frame(Body::Settle(pb::Settle {
        busy: true,
        test_sent_unix_us: None,
    }));
    let (out, ()) = tokio::join!(wait_for(&w, "settled 150", ms(5000)), async {
        tokio::time::sleep(ms(100)).await;
        w.frame(Body::Settle(pb::Settle {
            busy: false,
            test_sent_unix_us: Some(STAMP),
        }));
        tokio::time::sleep(ms(30)).await;
        w.change(States::empty(), "Saved");
    });
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 280,
            idle: Some(IdleMark {
                at_us: STAMP,
                stable_ms: Some(30),
            }),
        })
    );
    // The next wait: that frame came before it began.
    let out = wait_for(&w, "settled 100", ms(5000)).await;
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 100,
            idle: Some(IdleMark {
                at_us: STAMP,
                stable_ms: None,
            }),
        })
    );
}

/// A helper built without test hooks ignores the stamp whoever sent it
/// (ADR-0038): no provider's clock reaches agentd.
#[cfg(not(feature = "test-hooks"))]
#[tokio::test(start_paused = true)]
async fn a_release_helper_drops_a_providers_stamp() {
    let w = world();
    w.frame(Body::Settle(pb::Settle {
        busy: true,
        test_sent_unix_us: None,
    }));
    let (out, ()) = tokio::join!(wait_for(&w, "settled 150", ms(5000)), async {
        tokio::time::sleep(ms(100)).await;
        w.frame(Body::Settle(pb::Settle {
            busy: false,
            test_sent_unix_us: Some(1_700_000_000_000_000),
        }));
    });
    assert_eq!(
        out,
        Ok(WaitOutcome::True {
            after_ms: 250,
            idle: None,
        })
    );
}
