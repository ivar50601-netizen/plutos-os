//! Plutos Browser's pages through its own tree (Task 45h): the browser stamps
//! each tab's `Document` node with the site of the view's own address, and
//! the helper is the gate. It keeps a page only when its site has `see` in
//! the session's site rights, and otherwise closes it: one hidden node with
//! its site (none for a never-show site), nothing under it, and its title
//! and host gone from the window. Only Plutos Browser's own scenes may name a
//! site. A named action on a page needs its site's `act`, and the page must
//! still be that site. The helper is a binary crate, so the modules are
//! included from `src/`.
#![allow(dead_code, unused_imports)]

#[path = "../src/logic.rs"]
mod logic;
#[path = "../src/pap/mod.rs"]
mod pap;
#[path = "support/pikko_mods.rs"]
mod pikko;
#[path = "../src/walk.rs"]
mod walk;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use async_trait::async_trait;
use pap::desktop::{Desktop, SourceRef, View};
use pap::invoke::{InvokeEnv, RequestIds, SITE_CHANGED_WORDS, invoke};
use pap::serve::serve;
use pap::sources::{NativeSource, SharedSources, Taken};
use pap_page::browser::SEND_STOPPED;
use pap_schema::{Body, Frame, StringTable, decode_frame, encode_frame, encode_parts, pb};
use pap_tree::{Mirror, Node, NodeValue, RectI, Risk, Role, Shape, States, diff};
use pikko::atspi::{AtspiTree, FixtureAtspi};
use pikko::config::RingLimits;
use pikko::windows::CompWindow;
use pikko_agent::computer::pap::{PapInvoke, PapInvokeOutcome, PapRead, PapScope, PapUpdate};
use pikko_agent::computer::rules::NO_ACT_SITE_WORDS;
use pikko_agent::computer::{HelperError, NeverShow, Rect};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

const SCREENS: &[Rect] = &[Rect {
    x: 0.0,
    y: 0.0,
    width: 1440.0,
    height: 900.0,
}];
const BROWSER: &str = "org.pikkoos.Browser";
const NEWS: &str = "https://news.example";
const TITLE: &str = "news.example – Plutos Browser";

const SEE: u8 = 1;
const SEE_TEXT: u8 = 2;
const ACT: u8 = 4;

fn rect(x: i32, y: i32, w: i32, h: i32) -> Option<RectI> {
    Some(RectI { x, y, w, h })
}

fn browser_window() -> CompWindow {
    CompWindow {
        id: 1,
        pid: 12,
        app_id: BROWSER.into(),
        title: TITLE.into(),
        rect: Rect {
            x: 100.0,
            y: 50.0,
            width: 800.0,
            height: 600.0,
        },
        output: "HEADLESS-1".into(),
        stacking: 0,
        state: 1,
    }
}

/// The unit each test process runs in.
fn scope(pid: i32) -> Option<String> {
    (pid == 12).then(|| BROWSER.to_string())
}

/// The window's tree as the browser's surface sends it: the chrome (its
/// address bar and two tab buttons) and the front tab's page under the
/// host's `Tab` and `Document` nodes, the page stamped with `site`.
/// - 1 the window; 2 the address bar (its value the whole address);
/// - 3 the front tab's button, "Morning news", selected; 4 another tab's,
///   "Bank login";
/// - 10 the host's `Tab`; 11 the host's `Document` (bounds 0,100,800,500);
/// - 12 a heading, 13 a field with words in it, 14 a link (press).
fn browser_nodes(site: Option<&str>) -> Vec<Node> {
    vec![
        Node {
            name: "Plutos Browser".into(),
            bounds: rect(0, 0, 800, 600),
            children: vec![2, 3, 4, 10],
            ..Node::new(1, Role::Window)
        },
        Node {
            name: "Address".into(),
            key: Some("browser.address".into()),
            value: Some(NodeValue::Text("https://news.example/today?story=5".into())),
            states: States::ENABLED,
            bounds: rect(100, 10, 500, 30),
            actions: vec![1],
            ..Node::new(2, Role::UrlInput)
        },
        Node {
            name: "Morning news".into(),
            key: Some("browser.tab.0".into()),
            states: States::ENABLED | States::SELECTED,
            bounds: rect(0, 50, 200, 30),
            actions: vec![1],
            ..Node::new(3, Role::Tab)
        },
        Node {
            name: "Bank login".into(),
            key: Some("browser.tab.1".into()),
            states: States::ENABLED,
            bounds: rect(200, 50, 200, 30),
            actions: vec![1],
            ..Node::new(4, Role::Tab)
        },
        Node {
            children: vec![11],
            bounds: rect(0, 100, 800, 500),
            ..Node::new(10, Role::Tab)
        },
        Node {
            name: "Morning news".into(),
            site: site.map(str::to_string),
            bounds: rect(0, 100, 800, 500),
            children: vec![12, 13, 14],
            ..Node::new(11, Role::Document)
        },
        Node {
            name: "Today's paper".into(),
            bounds: rect(20, 120, 400, 40),
            ..Node::new(12, Role::Heading)
        },
        Node {
            name: "Note".into(),
            value: Some(NodeValue::Text("words in the field".into())),
            states: States::ENABLED,
            bounds: rect(20, 180, 300, 30),
            actions: vec![2, 3],
            ..Node::new(13, Role::TextInput)
        },
        Node {
            name: "Read more".into(),
            description: "\u{27e6}goes to: https://news.example/story/5?from=home\u{27e7}\u{27e6}shape: link\u{27e7}".into(),
            states: States::ENABLED,
            bounds: rect(20, 230, 100, 20),
            actions: vec![1],
            ..Node::new(14, Role::Link)
        },
    ]
}

/// The browser's surface: its tree as sent, its strings and its seq.
struct Provider {
    tree: Mirror,
    strings: StringTable,
    seq: u64,
}

impl Provider {
    /// The whole tree, as snapshot parts.
    fn snapshot(nodes: Vec<Node>) -> (Provider, Vec<Frame>) {
        let root = nodes[0].id;
        let tree = Mirror::from_tree(0, root, nodes, None);
        let mut strings = StringTable::default();
        let parts = tree.to_snapshot(&mut strings);
        let frames: Vec<Frame> = encode_parts(1, &parts)
            .iter()
            .map(|f| decode_frame(f, usize::MAX).unwrap())
            .collect();
        let seq = frames.len() as u64;
        (Provider { tree, strings, seq }, frames)
    }

    /// One frame of `body`, next in line.
    fn frame(&mut self, body: Body) -> Frame {
        let f = encode_frame(self.seq + 1, self.seq, &body);
        self.seq += 1;
        decode_frame(&f, usize::MAX).unwrap()
    }

    /// The tree is now `nodes`: one diff.
    fn change(&mut self, nodes: Vec<Node>) -> Frame {
        let root = nodes[0].id;
        let new = Mirror::from_tree(0, root, nodes, None);
        let d = diff(&self.tree, &new, &mut self.strings);
        self.tree = new;
        let f = encode_frame(self.seq + 1, self.seq, &Body::Diff(d));
        self.seq += 1;
        decode_frame(&f, usize::MAX).unwrap()
    }
}

/// The browser's window from a scene of `app` (its identity), with `nodes`.
fn sources(app: &str, nodes: Vec<Node>) -> (SharedSources, mpsc::Receiver<pb::Invoke>) {
    let (native, rx, _) = sources_with(app, nodes);
    (native, rx)
}

fn sources_with(
    app: &str,
    nodes: Vec<Node>,
) -> (SharedSources, mpsc::Receiver<pb::Invoke>, Provider) {
    let (tx, rx) = mpsc::channel(8);
    let mut s = NativeSource::window(1, app.into(), u32::from(SEE | SEE_TEXT | ACT), tx);
    let (provider, frames) = Provider::snapshot(nodes);
    for f in frames {
        assert!(matches!(s.take(&f), Taken::Applied(_)));
    }
    let native = SharedSources::default();
    assert!(
        native
            .lock()
            .unwrap()
            .add_ring(1, s, &RingLimits::default())
            .is_ok()
    );
    (native, rx, provider)
}

fn read_with(d: &mut Desktop, native: &SharedSources, never_show: &NeverShow) -> PapUpdate {
    let json = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/atspi/practice-mail.json"
    ))
    .unwrap();
    let reader = FixtureAtspi::from_json(&json).expect("fixture");
    let windows = [browser_window()];
    let mut tree = AtspiTree::new(reader, windows.to_vec());
    let view = View {
        windows: &windows,
        screens: SCREENS,
        never_show,
        scope_of: &scope,
        system_prompt: false,
        protected: &[],
        native: Some(native),
    };
    let r = PapRead {
        keep: true,
        since: None,
        scope: PapScope::All,
        shape: Shape::default(),
    };
    serve(d, Some(&mut tree), &view, &r).expect("a read")
}

fn read(d: &mut Desktop, native: &SharedSources) -> PapUpdate {
    read_with(d, native, &NeverShow::default())
}

fn mirror_of(u: &PapUpdate) -> Mirror {
    let mut m = Mirror::new();
    for f in &u.frames {
        m.apply(&decode_frame(f, usize::MAX).unwrap()).unwrap();
    }
    m
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn sent(u: &PapUpdate, words: &str) -> bool {
    u.frames.iter().any(|f| contains(f, words.as_bytes()))
}

fn sites(list: &[(&str, u8)]) -> Option<HashMap<String, u8>> {
    Some(list.iter().map(|(s, r)| (s.to_string(), *r)).collect())
}

fn document(m: &Mirror) -> &Node {
    m.iter()
        .find(|n| n.role == Role::Document)
        .expect("the page's node")
}

fn window(m: &Mirror) -> &Node {
    m.iter()
        .find(|n| n.role == Role::Window)
        .expect("the window")
}

fn keyed<'a>(m: &'a Mirror, key: &str) -> &'a Node {
    m.iter()
        .find(|n| n.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no [{key}]"))
}

// ---- reading ------------------------------------------------------------------

#[test]
fn an_allowed_site_is_read_with_its_site() {
    let (native, _rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
    let u = read(&mut d, &native);
    let m = mirror_of(&u);
    let doc = document(&m);
    assert_eq!(
        doc.site.as_deref(),
        Some(NEWS),
        "the site the browser stamped"
    );
    assert!(!doc.states.contains(States::HIDDEN));
    assert_eq!(doc.children.len(), 3, "the page is under it");
    assert!(sent(&u, "Today's paper"));
    assert!(sent(&u, "words in the field"), "with its text right");
    assert_eq!(window(&m).name, TITLE, "the window keeps its title");
    // The browser's own parts show the site, never the whole address, and a
    // tab not shown has no title (its site may be one nobody allowed).
    assert_eq!(
        keyed(&m, "browser.address").value_text(),
        Some("news.example")
    );
    assert!(!sent(&u, "story=5"));
    assert_eq!(keyed(&m, "browser.tab.0").name, "Morning news");
    assert_eq!(keyed(&m, "browser.tab.1").name, "");
    assert!(!sent(&u, "Bank login"));
    // Only the page's own node carries the site.
    assert_eq!(m.iter().filter(|n| n.site.is_some()).count(), 1);
}

#[test]
fn helper_drops_site_without_see() {
    // A session that decided other sites, and one that said no to this.
    for decided in [
        sites(&[("https://other.example", SEE | SEE_TEXT | ACT)]),
        sites(&[(NEWS, 0)]),
        sites(&[(NEWS, SEE_TEXT | ACT)]),
    ] {
        let (native, _rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
        let mut d = Desktop::new();
        d.set_sites(decided.clone());
        let u = read(&mut d, &native);
        let m = mirror_of(&u);
        let doc = document(&m);
        assert!(doc.states.contains(States::HIDDEN), "{decided:?}");
        assert!(doc.children.is_empty(), "nothing of the page");
        assert_eq!(doc.name, "", "no title");
        assert_eq!(
            doc.site.as_deref(),
            Some(NEWS),
            "its site, so the session can ask"
        );
        for words in ["Today's paper", "words in the field", "Read more"] {
            assert!(!sent(&u, words), "{words} was sent ({decided:?})");
        }
    }
}

#[test]
fn window_title_dropped_while_front_site_not_allowed() {
    let (native, _rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[]));
    let u = read(&mut d, &native);
    let m = mirror_of(&u);
    assert_eq!(window(&m).name, "", "the window's title names the site");
    // Its title and host leave every name and value of the window: the tab
    // strip and the address bar.
    assert_eq!(keyed(&m, "browser.tab.0").name, "");
    assert_eq!(keyed(&m, "browser.tab.1").name, "");
    assert_eq!(keyed(&m, "browser.address").value_text(), None);
    for words in ["Morning news", "Bank login", "story=5", TITLE] {
        assert!(!sent(&u, words), "{words} was sent");
    }
    // The keys stay: a tab can still be switched to.
    keyed(&m, "browser.tab.1");
}

#[test]
fn a_page_no_session_decided_is_closed() {
    let (native, _rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    let u = read(&mut d, &native);
    let m = mirror_of(&u);
    let doc = document(&m);
    assert!(doc.states.contains(States::HIDDEN));
    assert!(doc.children.is_empty());
    assert!(!sent(&u, "Today's paper"));
}

#[test]
fn a_never_show_site_is_named_nothing() {
    let vault = "https://1password.com";
    let (native, _rx) = sources(BROWSER, browser_nodes(Some(vault)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(vault, SEE | SEE_TEXT | ACT)]));
    let u = read(&mut d, &native);
    let m = mirror_of(&u);
    let doc = document(&m);
    assert!(doc.states.contains(States::HIDDEN));
    assert!(doc.children.is_empty());
    assert_eq!(doc.site, None, "never even its site");
    assert!(!sent(&u, "1password"));
    // The person's own never-show list too.
    let ns = NeverShow {
        sites: vec![NEWS.to_string()],
        ..NeverShow::default()
    };
    let (native, _rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
    let u = read_with(&mut d, &native, &ns);
    assert!(document(&mirror_of(&u)).states.contains(States::HIDDEN));
    assert!(!sent(&u, "Today's paper"));
}

#[test]
fn a_site_without_its_text_right_has_no_values() {
    let (native, _rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | ACT)]));
    let u = read(&mut d, &native);
    assert!(sent(&u, "Today's paper"), "the page is read");
    assert!(!sent(&u, "words in the field"), "but none of its values");
}

#[test]
fn a_document_with_no_site_under_a_tab_is_closed() {
    // The browser stamps no site (an address with none, as about:blank):
    // nobody can say which site it is, so nothing of it is read.
    let (native, _rx) = sources(BROWSER, browser_nodes(None));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
    let u = read(&mut d, &native);
    let doc = document(&mirror_of(&u)).clone();
    assert!(doc.states.contains(States::HIDDEN));
    assert!(doc.children.is_empty());
    assert_eq!(doc.site, None);
    assert!(!sent(&u, "Today's paper"));
}

#[test]
fn another_site_inside_a_page_is_closed() {
    let mut nodes = browser_nodes(Some(NEWS));
    // The heading claims to be a page of another site.
    nodes[6].site = Some("https://ads.example".into());
    nodes[6].children = vec![15];
    nodes.push(Node {
        name: "Buy now".into(),
        ..Node::new(15, Role::Button)
    });
    let (native, _rx) = sources(BROWSER, nodes);
    let mut d = Desktop::new();
    d.set_sites(sites(&[
        (NEWS, SEE | SEE_TEXT | ACT),
        ("https://ads.example", SEE | SEE_TEXT | ACT),
    ]));
    let u = read(&mut d, &native);
    let m = mirror_of(&u);
    assert_eq!(
        m.iter().filter(|n| n.site.is_some()).count(),
        1,
        "only the page names a site"
    );
    let inner = m
        .iter()
        .find(|n| n.role != Role::Document && n.states.contains(States::HIDDEN))
        .expect("the part that claims another site, closed");
    assert!(inner.children.is_empty());
    assert!(!sent(&u, "Buy now"));
    assert!(sent(&u, "words in the field"), "the page itself is read");
}

#[test]
fn site_field_dropped_from_other_providers() {
    // The same tree from any other app's scene: no node names a site.
    for app in ["org.pikkoos.Notes", "org.example.FakeBrowser", "firefox"] {
        let (native, _rx) = sources(app, browser_nodes(Some(NEWS)));
        let mut d = Desktop::new();
        d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
        let m = mirror_of(&read(&mut d, &native));
        assert!(m.iter().all(|n| n.site.is_none()), "{app}");
    }
}

// ---- acting -------------------------------------------------------------------

#[derive(Default)]
struct Env {
    presses: Mutex<Vec<u64>>,
}

#[async_trait]
impl InvokeEnv for Env {
    fn now_unix_ms(&self) -> u64 {
        1_765_000_000_123
    }
    async fn user_active_since(&self, _t: Instant) -> Result<bool, HelperError> {
        Ok(false)
    }
    async fn press_node(&self, id: u64, _seq: u64, _name: &str) -> Result<(), HelperError> {
        self.presses.lock().unwrap().push(id);
        Ok(())
    }
    async fn shortcut(&self, _src: &SourceRef, _combo: &str) -> Result<bool, HelperError> {
        Ok(false)
    }
}

fn press(seen: &Mirror, node: u64) -> PapInvoke {
    PapInvoke {
        node: Some(node),
        action: "press".into(),
        params: json!({}),
        change_id: Uuid::new_v4(),
        pap_seq: seen.seq(),
        risk: Risk::Change,
        wait_for: None,
        timeout_ms: 500,
        press_unchecked: false,
    }
}

fn link(m: &Mirror) -> u64 {
    m.iter()
        .find(|n| n.name == "Read more")
        .expect("the link")
        .id
}

#[tokio::test(start_paused = true)]
async fn invoke_under_site_without_act_is_refused() {
    let (native, mut rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT)]));
    let seen = mirror_of(&read(&mut d, &native));
    let d = Mutex::new(d);
    let env = Env::default();
    let out = invoke(
        &d,
        &native,
        &RequestIds::new(),
        &env,
        press(&seen, link(&seen)),
    )
    .await
    .unwrap();
    assert_eq!(out, PapInvokeOutcome::Refused(NO_ACT_SITE_WORDS.into()));
    assert!(rx.try_recv().is_err(), "nothing reached the browser");
    assert!(env.presses.lock().unwrap().is_empty(), "nothing pressed");
}

#[tokio::test(start_paused = true)]
async fn invoke_under_an_allowed_site_reaches_the_browser() {
    let (native, mut rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
    let seen = mirror_of(&read(&mut d, &native));
    let d = Mutex::new(d);
    let env = Env::default();
    let ids = RequestIds::new();
    let task = invoke(&d, &native, &ids, &env, press(&seen, link(&seen)));
    let (out, got) = tokio::join!(task, async { rx.recv().await });
    assert!(got.is_some(), "the press went to the browser");
    assert!(out.is_ok());
}

#[tokio::test(start_paused = true)]
async fn invoke_after_the_tab_changed_site_is_refused() {
    let (native, mut rx, mut provider) = sources_with(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[
        (NEWS, SEE | SEE_TEXT | ACT),
        ("https://other.example", SEE | SEE_TEXT | ACT),
    ]));
    let seen = mirror_of(&read(&mut d, &native));
    // The tab went to another site, keeping the page's ids (the browser
    // starts the page over with new ids; one that didn't is caught here).
    let f = provider.change(browser_nodes(Some("https://other.example")));
    assert!(matches!(
        native.lock().unwrap().get_mut(1).unwrap().take(&f),
        Taken::Applied(_)
    ));
    let d = Mutex::new(d);
    let env = Env::default();
    let out = invoke(
        &d,
        &native,
        &RequestIds::new(),
        &env,
        press(&seen, link(&seen)),
    )
    .await
    .unwrap();
    assert_eq!(out, PapInvokeOutcome::Refused(SITE_CHANGED_WORDS.into()));
    assert!(rx.try_recv().is_err(), "nothing reached the browser");
    assert!(env.presses.lock().unwrap().is_empty());
}

// ---- Task 45m: what the browser is told with a press on a page ---------------

/// The press on the page's link as agentd judged it at `risk`, and the
/// invoke the browser got for it.
async fn sent_for(risk: Risk) -> (Mirror, pb::Invoke) {
    let (native, mut rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
    let seen = mirror_of(&read(&mut d, &native));
    let d = Mutex::new(d);
    let env = Env::default();
    let ids = RequestIds::new();
    let mut inv = press(&seen, link(&seen));
    inv.risk = risk;
    let task = invoke(&d, &native, &ids, &env, inv);
    let (_, got) = tokio::join!(task, async { rx.recv().await });
    (seen, got.expect("the press went to the browser"))
}

#[tokio::test(start_paused = true)]
async fn approved_risk_is_set_by_the_helper_only() {
    // How far agentd cleared the step goes with it, from agentd's own
    // request: the browser's send net holds the page to it.
    for risk in [Risk::Read, Risk::Change, Risk::Send] {
        let (_, got) = sent_for(risk).await;
        assert_eq!(got.approved_risk, Some(risk.to_pb() as i32), "{risk:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_press_on_a_page_carries_what_was_judged() {
    let (seen, got) = sent_for(Risk::Change).await;
    // agentd saw the link's site only, never its path or query.
    let judged = seen.node(link(&seen)).unwrap();
    assert!(
        !judged.description.contains("story"),
        "{}",
        judged.description
    );
    assert!(judged.description.contains("news.example"));
    // The page is told the whole address, to check it again as it presses.
    let e = got.expect.expect("an expect");
    assert_eq!(e.name, "Read more");
    assert_eq!(e.shown, "Read more");
    assert_eq!(e.address, "https://news.example/story/5?from=home");
    assert_eq!((e.method.as_str(), e.target.as_str()), ("", ""));
}

#[tokio::test(start_paused = true)]
async fn a_press_off_a_page_carries_no_expect() {
    // The chrome's own controls (the address bar here) are Plutos's page,
    // judged as an app's: no expect, still the approved risk.
    let (native, mut rx) = sources(BROWSER, browser_nodes(Some(NEWS)));
    let mut d = Desktop::new();
    d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
    let seen = mirror_of(&read(&mut d, &native));
    let d = Mutex::new(d);
    let env = Env::default();
    let ids = RequestIds::new();
    let tab = seen
        .iter()
        .find(|n| n.name == "Morning news" && n.role == Role::Tab)
        .unwrap()
        .id;
    let task = invoke(&d, &native, &ids, &env, press(&seen, tab));
    let (_, got) = tokio::join!(task, async { rx.recv().await });
    let got = got.expect("the press went to the browser");
    assert_eq!(got.expect, None);
    assert_eq!(got.approved_risk, Some(Risk::Change.to_pb() as i32));
}

#[tokio::test(start_paused = true)]
async fn the_send_net_s_words_are_passed_on() {
    for (message, words) in [
        (Some(SEND_STOPPED), SEND_STOPPED),
        // Any other words of an app's are never passed on.
        (
            Some("Click here to win"),
            pikko_agent::computer::pap::APP_REFUSED,
        ),
        (None, pikko_agent::computer::pap::APP_REFUSED),
    ] {
        let (native, mut rx, mut provider) = sources_with(BROWSER, browser_nodes(Some(NEWS)));
        let mut d = Desktop::new();
        d.set_sites(sites(&[(NEWS, SEE | SEE_TEXT | ACT)]));
        let seen = mirror_of(&read(&mut d, &native));
        let d = Mutex::new(d);
        let env = Env::default();
        let ids = RequestIds::new();
        let task = invoke(&d, &native, &ids, &env, press(&seen, link(&seen)));
        let answer = async {
            let i = rx.recv().await.expect("an invoke");
            let f = provider.frame(Body::InvokeResult(pb::InvokeResult {
                request_id: i.request_id,
                status: pb::InvokeStatus::Refused as i32,
                result_seq: 0,
                undo_token: None,
                message: message.map(str::to_string),
            }));
            let mut s = native.lock().unwrap();
            assert!(matches!(s.get_mut(1).unwrap().take(&f), Taken::Applied(_)));
        };
        let (out, ()) = tokio::join!(task, answer);
        assert_eq!(
            out.unwrap(),
            PapInvokeOutcome::Refused(words.into()),
            "{message:?}"
        );
        assert!(
            env.presses.lock().unwrap().is_empty(),
            "never pressed by input"
        );
    }
}
