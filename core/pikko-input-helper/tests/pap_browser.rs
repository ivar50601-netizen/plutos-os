//! The browser's guarded way in (Task 44c): the add-on's pages reach the
//! helper through a socket that exists only while it reads, from the
//! installed host of a browser on screen alone; a page's tree is placed at
//! the page the bridge reads, only when exactly that page fits; and the
//! page's address never leaves the helper. The helper is a binary crate, so
//! the modules are included from `src/`.
#![cfg(target_os = "linux")]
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
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pap::bridge_act::{BridgeBus, BridgeJob, BridgeRate, BusDone, Gate};
use pap::browser::NOT_FRONT_WORDS;
use pap::browser::{
    BrowserDoor, DocBudget, DocEncoder, HOST_EXE, NOT_SAME_PERSON, Owners, PeerRules, peer_allowed,
};
use pap::desktop::{Desktop, NodeOrigin, SourceRef, View};
use pap::invoke::{InvokeEnv, NO_ACT_SITE_WORDS, RequestIds, SITE_CHANGED_WORDS, invoke};
use pap::serve::serve;
use pap::sources::{DocInfo, NativeSource, SharedSources, Taken};
use pap_page::browser::{
    FromBrowser, InvokeExpect, MAX_FROM_BROWSER_BYTES, ToBrowser, expect_from_node, wire,
};
use pap_page::{PapPageFrame, PapPageNode, PapSnapshotFrame, decode_frame};
use pap_schema::{decode_frame as decode_pap, pb};
use pap_tree::{Mirror, Node, RectI, Risk, Role, Shape, Site};
use pikko::atspi::{AtspiTree, FixtureAtspi, NodeRef};
use pikko::windows::CompWindow;
use pikko_agent::computer::pap::{PapInvoke, PapInvokeOutcome, PapRead, PapScope};
use pikko_agent::computer::{HelperError, NeverShow, Rect};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, watch};

const FIREFOX: &str = "firefox";
const MAIL: &str = "https://mail.example.com";
/// The page's whole address: for placing its tree only, never sent.
const ADDRESS: &str = "https://mail.example.com/inbox/42?token=SECRET";
const TITLE: &str = "Inbox - Mail";
/// The rights of a yes: see, see text, act, teach.
const YES: u8 = 23;
const SCREENS: &[Rect] = &[Rect {
    x: 0.0,
    y: 0.0,
    width: 1440.0,
    height: 900.0,
}];
const WAIT: Duration = Duration::from_secs(3);

// ---- the door and its streams -----------------------------------------------------

struct Fixed(Vec<(i32, String)>);

#[async_trait]
impl Owners for Fixed {
    async fn browsers(&self) -> Vec<(i32, String)> {
        self.0.clone()
    }
}

fn parent() -> i32 {
    // SAFETY: no failure mode.
    unsafe { libc::getppid() }
}

/// Rules this test passes: its own program is "the installed host", and
/// its parent "the browser".
fn rules_us() -> PeerRules {
    rules(
        std::env::current_exe().expect("own program"),
        vec![(parent(), FIREFOX.into())],
    )
}

fn rules(host_exe: PathBuf, owners: Vec<(i32, String)>) -> PeerRules {
    PeerRules {
        host_exe,
        owners: Arc::new(Fixed(owners)),
    }
}

/// A fresh place for a socket, as `$XDG_RUNTIME_DIR` would hold it.
fn temp_socket() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "pap-browser-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    pap::browser::socket_in(&dir)
}

fn is_socket(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_socket())
}

async fn send(s: &mut UnixStream, msg: &FromBrowser) {
    s.write_all(&wire(msg).unwrap()).await.unwrap();
}

/// The next message from the helper; None when the stream ended, or
/// nothing came in time.
async fn recv(s: &mut UnixStream) -> Option<ToBrowser> {
    let read = async {
        let len = s.read_u32_le().await.ok()? as usize;
        let mut buf = vec![0u8; len];
        s.read_exact(&mut buf).await.ok()?;
        Some(serde_json::from_slice::<ToBrowser>(&buf).expect("a message the host takes"))
    };
    tokio::time::timeout(WAIT, read).await.ok().flatten()
}

/// Whether the helper closed the stream (rather than nothing coming).
async fn closed(s: &mut UnixStream) -> bool {
    let mut b = [0u8; 1];
    matches!(
        tokio::time::timeout(WAIT, s.read(&mut b)).await,
        Ok(Ok(0)) | Ok(Err(_))
    )
}

fn frame(v: Value) -> PapPageFrame {
    decode_frame(&v).expect("a page frame")
}

/// The Send button's full address: never sent, only its site.
const SEND_TO: &str = "https://mail.example.com/send?token=SECRET";

/// A page's snapshot: a container (1, 400 by 300 CSS pixels) holding a
/// Send button (2) that goes to the mail site's send address.
fn snapshot(seq: u64, button: &str) -> PapPageFrame {
    snapshot_sized(seq, button, (400, 300))
}

fn snapshot_sized(seq: u64, button: &str, (w, h): (i32, i32)) -> PapPageFrame {
    frame(
        json!({"kind": "snapshot", "seq": seq, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "GenericContainer", "children": [2],
             "bounds": {"x": 0, "y": 0, "w": w, "h": h}},
            {"id": 2, "role": "Button", "name": button, "actions": [1],
             "description": format!("\u{27e6}goes to: {SEND_TO}\u{27e7}"),
             "bounds": {"x": 10, "y": 5, "w": 80, "h": 10}},
        ]}),
    )
}

fn doc(doc: u64, url: &str) -> FromBrowser {
    FromBrowser::Doc {
        doc,
        window: 1,
        url: url.into(),
        front: true,
        zoom: 1.0,
        scale: 1.0,
    }
}

/// The source of the document at `url`, as `f` sees it.
fn with_doc<T>(
    shared: &SharedSources,
    url: &str,
    f: impl FnOnce(&mut NativeSource) -> T,
) -> Option<T> {
    let mut all = shared.lock().unwrap();
    let tag = all
        .iter()
        .find(|(_, s)| s.document.as_ref().is_some_and(|d| d.url == url))
        .map(|(t, _)| *t)?;
    all.get_mut(tag).map(f)
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let by = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < by, "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn name_of(shared: &SharedSources, url: &str, id: u64) -> Option<String> {
    with_doc(shared, url, |s| s.mirror.node(id).map(|n| n.name.clone())).flatten()
}

/// A door with `rules`, reading `sites`, and a stream connected to it.
async fn door_and_stream(
    rules: PeerRules,
    sites: watch::Receiver<Vec<String>>,
) -> (BrowserDoor, UnixStream, SharedSources) {
    let path = temp_socket();
    let shared = SharedSources::default();
    let door = BrowserDoor::open(&path, rules, shared.clone(), sites).expect("the door");
    let s = UnixStream::connect(&path).await.expect("connects");
    (door, s, shared)
}

#[tokio::test]
async fn socket_exists_only_while_reading() {
    let path = temp_socket();
    assert!(!path.exists(), "nothing before anybody reads");
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let door = BrowserDoor::open(&path, rules_us(), SharedSources::default(), rx.clone())
        .expect("the door");
    assert!(is_socket(&path), "the socket while reading");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "only this person may connect");
    let dir = std::fs::metadata(path.parent().unwrap()).unwrap();
    assert_eq!(dir.permissions().mode() & 0o777, 0o700);
    door.close().await;
    assert!(!path.exists(), "the socket goes when the session ends");
    // A helper that ends without closing takes it too.
    let door =
        BrowserDoor::open(&path, rules_us(), SharedSources::default(), rx).expect("the door again");
    assert!(is_socket(&path));
    drop(door);
    assert!(!path.exists(), "the socket goes with the helper");
}

#[tokio::test]
async fn peer_must_be_the_installed_host() {
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    // This test's program is not the installed host.
    let installed = rules(HOST_EXE.into(), vec![(parent(), FIREFOX.into())]);
    let (_door, mut s, _) = door_and_stream(installed, rx.clone()).await;
    assert!(closed(&mut s).await, "another program is closed at once");
    // The same peer, taken as the host: it hears which sites it may read.
    let (_door, mut s, _) = door_and_stream(rules_us(), rx).await;
    assert_eq!(
        recv(&mut s).await,
        Some(ToBrowser::Observe {
            sites: vec![MAIL.into()]
        })
    );
    // Nor another person's program.
    // SAFETY: no failure mode.
    let me = unsafe { libc::getuid() };
    assert_eq!(
        peer_allowed(
            me.wrapping_add(1),
            Some(std::process::id() as i32),
            &std::env::current_exe().unwrap(),
            &[(parent(), FIREFOX.into())]
        ),
        Err(NOT_SAME_PERSON)
    );
}

#[tokio::test]
async fn host_must_be_a_child_of_the_window_owner() {
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let me = std::env::current_exe().unwrap();
    // The browser on screen is another process than the host's parent.
    let other = rules(
        me.clone(),
        vec![(std::process::id() as i32, FIREFOX.into())],
    );
    let (_door, mut s, _) = door_and_stream(other, rx.clone()).await;
    assert!(closed(&mut s).await, "a host no browser on screen started");
    // No browser on screen at all.
    let (_door, mut s, _) = door_and_stream(rules(me, Vec::new()), rx.clone()).await;
    assert!(closed(&mut s).await, "no browser, no host");
    let (_door, mut s, _) = door_and_stream(rules_us(), rx).await;
    assert!(matches!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { .. })
    ));
}

#[tokio::test]
async fn frame_from_a_site_not_allowed_is_dropped() {
    let (tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let (_door, mut s, shared) = door_and_stream(rules_us(), rx).await;
    assert!(matches!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { .. })
    ));
    let bank = "https://bank.example.com/statements";
    send(&mut s, &doc(1, bank)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: snapshot(1, "Pay"),
        },
    )
    .await;
    send(&mut s, &doc(2, ADDRESS)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 2,
            frame: snapshot(1, "Send"),
        },
    )
    .await;
    until("the allowed page's tree", || {
        name_of(&shared, ADDRESS, 2).as_deref() == Some("Send")
    })
    .await;
    assert_eq!(
        with_doc(&shared, bank, |s| s.mirror.is_empty()),
        Some(true),
        "a page of a site not allowed has no tree"
    );
    // The session takes its yes back: the page's tree goes, and the add-on
    // hears it may read nothing.
    tx.send(Vec::new()).unwrap();
    assert_eq!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { sites: vec![] })
    );
    assert_eq!(
        with_doc(&shared, ADDRESS, |s| s.mirror.is_empty()),
        Some(true)
    );
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 2,
            frame: snapshot(2, "Send"),
        },
    )
    .await;
    send(&mut s, &doc(3, ADDRESS.replace("42", "43").as_str())).await;
    until("the third document", || {
        with_doc(&shared, &ADDRESS.replace("42", "43"), |_| ()).is_some()
    })
    .await;
    assert_eq!(
        with_doc(&shared, ADDRESS, |s| s.mirror.is_empty()),
        Some(true)
    );
}

#[tokio::test]
async fn lost_frame_asks_for_a_snapshot() {
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let (_door, mut s, shared) = door_and_stream(rules_us(), rx).await;
    assert!(matches!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { .. })
    ));
    send(&mut s, &doc(1, ADDRESS)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: snapshot(1, "Send"),
        },
    )
    .await;
    until("the tree", || name_of(&shared, ADDRESS, 2).is_some()).await;
    // Frame 2 never came: frame 3 can't follow the tree.
    let diff = frame(
        json!({"kind": "diff", "seq": 3, "removed": [], "more": false,
                            "upserts": [{"id": 2, "name": "Send now"}]}),
    );
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: diff,
        },
    )
    .await;
    assert_eq!(recv(&mut s).await, Some(ToBrowser::Snapshot { doc: 1 }));
    assert_eq!(name_of(&shared, ADDRESS, 2).as_deref(), Some("Send"));
    // The snapshot asked for puts it right.
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: snapshot(4, "Send now"),
        },
    )
    .await;
    until("the fresh tree", || {
        name_of(&shared, ADDRESS, 2).as_deref() == Some("Send now")
    })
    .await;
}

#[tokio::test]
async fn oversized_frame_closes_the_stream() {
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let (_door, mut s, shared) = door_and_stream(rules_us(), rx).await;
    assert!(matches!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { .. })
    ));
    send(&mut s, &doc(1, ADDRESS)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: snapshot(1, "Send"),
        },
    )
    .await;
    until("the tree", || name_of(&shared, ADDRESS, 2).is_some()).await;
    let too_long = u32::try_from(MAX_FROM_BROWSER_BYTES + 1).unwrap();
    s.write_all(&too_long.to_le_bytes()).await.unwrap();
    assert!(closed(&mut s).await, "the stream is closed");
    until("the stream's documents go", || {
        with_doc(&shared, ADDRESS, |_| ()).is_none()
    })
    .await;
}

#[tokio::test]
async fn an_invoke_goes_with_what_was_judged() {
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let (_door, mut s, shared) = door_and_stream(rules_us(), rx).await;
    assert!(matches!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { .. })
    ));
    send(&mut s, &doc(1, ADDRESS)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: snapshot(1, "Send"),
        },
    )
    .await;
    until("the tree", || name_of(&shared, ADDRESS, 2).is_some()).await;
    let desc = format!("\u{27e6}goes to: {SEND_TO}\u{27e7}");
    let inv = |id: u64| pb::Invoke {
        request_id: id,
        node: Some(2),
        action: 1,
        params: Vec::new(),
        change_id: String::new(),
        deadline_unix_ms: 123,
        approved_risk: None,
        expect: None,
    };
    let rx = with_doc(&shared, ADDRESS, |src| {
        src.send_invoke_expecting(inv(9), expect_from_node("Send", &desc))
    })
    .unwrap()
    .expect("sent");
    let Some(ToBrowser::Invoke {
        doc,
        invoke,
        expect,
    }) = recv(&mut s).await
    else {
        panic!("no invoke");
    };
    assert_eq!(doc, 1);
    assert_eq!(
        (invoke.request_id, invoke.node, invoke.action),
        (9, Some(2), 1)
    );
    assert_eq!(invoke.deadline_unix_ms, 123);
    assert_eq!(
        expect,
        InvokeExpect {
            name: "Send".into(),
            shown: "Send".into(),
            address: SEND_TO.into(),
            method: String::new(),
            target: String::new(),
        }
    );
    let done: pap_page::PapPageResult =
        serde_json::from_value(json!({"requestId": 9, "status": "done", "resultSeq": 0})).unwrap();
    send(
        &mut s,
        &FromBrowser::Result {
            doc: 1,
            result: done,
        },
    )
    .await;
    let r = tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    assert_eq!(r.status, pb::InvokeStatus::Done as i32);
    assert_eq!(r.undo_token, None, "a website's action can't be undone");
    // Without what was judged, nothing reaches the page.
    let rx = with_doc(&shared, ADDRESS, |src| src.send_invoke(inv(10)))
        .unwrap()
        .expect("queued");
    let r = tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    assert_eq!(r.status, pb::InvokeStatus::Refused as i32);
    let nothing = tokio::time::timeout(Duration::from_millis(300), async {
        let mut b = [0u8; 1];
        s.read(&mut b).await
    })
    .await;
    assert!(nothing.is_err(), "nothing was sent to the page");
}

// ---- placing a document --------------------------------------------------------

fn node(role: &str, name: &str, states: &[&str], at: (i32, i32, i32, i32), kids: Value) -> Value {
    json!({"role": role, "name": name, "states": states,
           "extents": {"x": at.0, "y": at.1, "width": at.2, "height": at.3},
           "children": kids})
}

/// One Firefox window titled `title`: its address bar and the page shown,
/// at `url`, with the bridge's own "Compose" button in it.
fn firefox_frame(title: &str, url: &str) -> Value {
    let mut compose = node(
        "push button",
        "Compose",
        &["sensitive", "showing"],
        (20, 30, 80, 10),
        json!([]),
    );
    compose["actions"] = json!(["press"]);
    let mut page = node(
        "document web",
        TITLE,
        &["sensitive", "showing"],
        (10, 20, 400, 300),
        json!([compose]),
    );
    page["doc_url"] = json!(url);
    let mut bar = node(
        "entry",
        "Address",
        &["editable", "sensitive"],
        (0, 0, 400, 20),
        json!([]),
    );
    bar["value"] = json!(url.trim_start_matches("https://"));
    node(
        "frame",
        title,
        &["sensitive", "showing"],
        (0, 0, 480, 360),
        json!([bar, page]),
    )
}

/// Firefox (pid 7) with a window for each of `pages` (its title, its page's
/// address).
fn firefox(pages: &[(&str, &str)]) -> (String, Vec<CompWindow>) {
    let frames: Vec<Value> = pages.iter().map(|(t, u)| firefox_frame(t, u)).collect();
    let json = json!({"apps": [{"name": "Firefox", "pid": 7, "root": {
        "role": "application", "name": "Firefox", "states": [], "extents": null,
        "children": frames}}]})
    .to_string();
    let windows = pages
        .iter()
        .enumerate()
        .map(|(i, (t, _))| CompWindow {
            id: 5 + i as u32,
            pid: 7,
            app_id: FIREFOX.into(),
            title: t.to_string(),
            rect: Rect {
                x: 100.0 + 500.0 * i as f64,
                y: 50.0,
                width: 480.0,
                height: 360.0,
            },
            output: "HEADLESS-1".into(),
            stacking: i as u32,
            state: if i == 0 { 1 } else { 0 },
        })
        .collect();
    (json, windows)
}

fn scope(pid: i32) -> Option<String> {
    (pid == 7).then(|| FIREFOX.to_string())
}

/// A document of Firefox's (pid 7) at `url`, the tab shown, with the
/// snapshot's tree; and where its invokes go.
fn doc_source(url: &str) -> (SharedSources, u64, mpsc::Receiver<pb::Invoke>) {
    doc_source_at(url, 1.0, snapshot(1, "Send"))
}

/// As `doc_source`, the browser saying the page is at `zoom`.
fn doc_source_at(
    url: &str,
    zoom: f64,
    tree: PapPageFrame,
) -> (SharedSources, u64, mpsc::Receiver<pb::Invoke>) {
    let shared = SharedSources::default();
    let info = DocInfo {
        owner: 7,
        window: 1,
        url: url.into(),
        site: Site::from_url(url),
        front: true,
        zoom,
        scale: 2.0,
    };
    let (tx, rx) = mpsc::channel(4);
    let mut src = NativeSource::document(info, FIREFOX.into(), tx);
    let f = DocEncoder::default()
        .encode(&tree)
        .expect("encodes")
        .expect("a frame");
    assert!(matches!(src.take(&f), Taken::Applied(_)));
    let serial = src.serial;
    shared.lock().unwrap().add_document(0x8000_0001, src);
    (shared, serial, rx)
}

/// One read of the desktop, the session having said yes to the mail site,
/// and the tree agentd gets (with every frame it was sent in).
fn read(pages: &[(&str, &str)], shared: &SharedSources) -> (Desktop, Mirror, Vec<Vec<u8>>) {
    // The browser's documents say device scale 2; so does the screen.
    read_on(pages, shared, &[("HEADLESS-1", 2.0)])
}

/// As `read`, the compositor giving each screen's device scale as `scales`.
fn read_on(
    pages: &[(&str, &str)],
    shared: &SharedSources,
    scales: &[(&str, f64)],
) -> (Desktop, Mirror, Vec<Vec<u8>>) {
    let (json, windows) = firefox(pages);
    let reader = FixtureAtspi::from_json(&json).expect("fixture");
    let mut tree = AtspiTree::new(reader, windows.clone());
    let never_show = NeverShow::default();
    let mut d = Desktop::new();
    d.set_sites(Some([(MAIL.to_string(), YES)].into_iter().collect()));
    d.set_output_scales(scales.iter().map(|(o, s)| (o.to_string(), *s)).collect());
    let view = View {
        windows: &windows,
        screens: SCREENS,
        never_show: &never_show,
        scope_of: &scope,
        system_prompt: false,
        protected: &[],
        native: Some(shared),
    };
    let req = PapRead {
        keep: true,
        since: None,
        scope: PapScope::All,
        shape: Shape::default(),
    };
    let update = serve(&mut d, Some(&mut tree), &view, &req).expect("a read");
    let mut m = Mirror::new();
    for f in &update.frames {
        m.apply(&decode_pap(f, usize::MAX).unwrap()).unwrap();
    }
    (d, m, update.frames.clone())
}

fn named<'a>(m: &'a Mirror, name: &str) -> Vec<&'a Node> {
    m.iter().filter(|n| n.name == name).collect()
}

fn pages(m: &Mirror) -> Vec<&Node> {
    m.iter().filter(|n| n.role == Role::RootWebArea).collect()
}

#[test]
fn document_is_placed_where_the_browser_says() {
    let (shared, serial, _rx) = doc_source(ADDRESS);
    let (d, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    let page = pages(&m)[0];
    assert_eq!(page.site.as_deref(), Some(MAIL));
    // The add-on's tree under the page's node, the bridge's walk of it not.
    assert!(
        named(&m, "Compose").is_empty(),
        "the bridge's walk of the page"
    );
    let send = named(&m, "Send");
    assert_eq!(send.len(), 1);
    let root = m.node(page.children[0]).expect("the document's root");
    assert_eq!(page.children.len(), 1);
    assert_eq!(root.role, Role::GenericContainer);
    assert_eq!(root.children, vec![send[0].id]);
    // At the page's place on the screen: the window at (100, 50), the page
    // at (10, 20) in it, the button at (10, 5) in the page.
    assert_eq!(
        send[0].bounds,
        Some(RectI {
            x: 120,
            y: 75,
            w: 80,
            h: 10
        })
    );
    assert_eq!(send[0].actions, vec![1]);
    // An invoke on it goes to the document, as the page's own node 2.
    match d.node_origin(send[0].id) {
        NodeOrigin::Native(src, own) => {
            assert_eq!(src.serial, serial);
            assert_eq!(own, 2);
        }
        other => panic!("not the document's: {other:?}"),
    }
    let place = d.doc_place(serial).expect("placed");
    assert_eq!((place.window, place.site.as_str()), (5, MAIL));
}

#[test]
fn two_windows_that_fit_use_the_bridge() {
    let (shared, _, _rx) = doc_source(ADDRESS);
    let other = "Inbox (2) - Mail";
    let (_, m, _) = read(&[(TITLE, ADDRESS), (other, ADDRESS)], &shared);
    assert_eq!(pages(&m).len(), 2, "both windows' pages are read");
    assert!(named(&m, "Send").is_empty(), "placed in neither");
    assert_eq!(named(&m, "Compose").len(), 2, "the bridge reads both");
}

#[test]
fn address_mismatch_uses_the_bridge() {
    // The same site, another page: the add-on's document isn't this one.
    let (shared, _, _rx) = doc_source("https://mail.example.com/inbox/43?token=SECRET");
    let (_, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    assert!(named(&m, "Send").is_empty());
    assert_eq!(named(&m, "Compose").len(), 1, "the bridge reads the page");
    // Nor a document that isn't the tab shown.
    let (shared, _, _rx) = doc_source(ADDRESS);
    with_doc(&shared, ADDRESS, |s| {
        s.document.as_mut().unwrap().front = false
    });
    let (_, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    assert!(named(&m, "Send").is_empty());
    assert_eq!(named(&m, "Compose").len(), 1);
}

#[test]
fn full_address_never_reaches_agentd() {
    let (shared, _, _rx) = doc_source(ADDRESS);
    let (_, m, frames) = read(&[(TITLE, ADDRESS)], &shared);
    assert_eq!(named(&m, "Send").len(), 1, "the document is placed");
    let sent: Vec<u8> = frames.concat();
    let has = |s: &str| sent.windows(s.len()).any(|w| w == s.as_bytes());
    assert!(has(MAIL), "its site is sent");
    for secret in ["token=SECRET", "SECRET", "/inbox/42", "inbox/42?", "/send"] {
        assert!(!has(secret), "{secret} reached agentd");
    }
    // The button's link: its site, and a plain hint.
    let send = named(&m, "Send")[0];
    assert_eq!(
        send.description,
        "\u{27e6}goes to: https://mail.example.com\u{27e7}\u{27e6}link to this site\u{27e7}"
    );
    // Nor in anything the helper could log of it.
    let shown = format!(
        "{:?}",
        with_doc(&shared, ADDRESS, |s| s.document.clone()).unwrap()
    );
    assert!(shown.contains(MAIL) && !shown.contains("SECRET"), "{shown}");
}

// ---- an invoke on a placed page --------------------------------------------------

/// The bus as the gate sees it: the site's `act`, and the address the
/// page shown has now.
struct Bus {
    acts: bool,
    at: &'static str,
    rate: BridgeRate,
}

#[async_trait]
impl BridgeBus for Bus {
    async fn locked(&self) -> Result<Option<String>, HelperError> {
        Ok(None)
    }
    async fn gate(&self, window: u32) -> Result<Gate, HelperError> {
        assert_eq!(window, 5, "the window the page was placed in");
        Ok(Gate::Go(FIREFOX.into()))
    }
    fn rate(&self) -> &BridgeRate {
        &self.rate
    }
    fn site_acts(&self, site: &str) -> bool {
        self.acts && site == MAIL
    }
    async fn run(&self, _job: BridgeJob, _began: Instant) -> Result<BusDone, HelperError> {
        panic!("a document's node never goes through the bus");
    }
    async fn page_still(&self, _page: &NodeRef, url: &str) -> Result<bool, HelperError> {
        Ok(url == self.at)
    }
}

struct Env(Bus);

#[async_trait]
impl InvokeEnv for Env {
    fn now_unix_ms(&self) -> u64 {
        1_765_000_000_000
    }
    async fn user_active_since(&self, _t: Instant) -> Result<bool, HelperError> {
        Ok(false)
    }
    async fn press_node(&self, _id: u64, _seq: u64, _name: &str) -> Result<(), HelperError> {
        panic!("nothing is pressed by input here");
    }
    async fn shortcut(&self, _src: &SourceRef, _combo: &str) -> Result<bool, HelperError> {
        Ok(false)
    }
    fn bridge(&self) -> Option<&dyn BridgeBus> {
        Some(&self.0)
    }
}

fn env(acts: bool, at: &'static str) -> Env {
    Env(Bus {
        acts,
        at,
        rate: BridgeRate::default(),
    })
}

#[tokio::test]
async fn an_invoke_on_a_placed_page_is_checked_first_and_carries_what_was_judged() {
    let (shared, _, mut rx) = doc_source(ADDRESS);
    let (d, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    let desktop = std::sync::Mutex::new(d);
    let send = named(&m, "Send")[0].clone();
    let press = || PapInvoke {
        node: Some(send.id),
        action: "press".into(),
        params: Value::Null,
        change_id: uuid::Uuid::new_v4(),
        pap_seq: m.seq(),
        risk: Risk::Spend,
        wait_for: None,
        timeout_ms: 2000,
        press_unchecked: false,
    };
    let ids = RequestIds::new();
    let run = |e: Env| {
        let (desktop, shared, ids, inv) = (&desktop, &shared, &ids, press());
        async move { invoke(desktop, shared, ids, &e, inv).await }
    };
    let refused = |w: &str| PapInvokeOutcome::Refused(w.into());
    // The site may be read, not used.
    assert_eq!(
        run(env(false, ADDRESS)).await.unwrap(),
        refused(NO_ACT_SITE_WORDS)
    );
    // The page moved on since: another site, or only another page of the
    // same site (the whole address is read again).
    for at in [
        "https://bank.example.com/",
        "https://mail.example.com/inbox/43?token=SECRET",
    ] {
        assert_eq!(
            run(env(true, at)).await.unwrap(),
            refused(SITE_CHANGED_WORDS),
            "{at}"
        );
    }
    // The document isn't the tab shown any more.
    with_doc(&shared, ADDRESS, |s| {
        s.document.as_mut().unwrap().front = false
    });
    assert_eq!(
        run(env(true, ADDRESS)).await.unwrap(),
        refused(NOT_FRONT_WORDS)
    );
    with_doc(&shared, ADDRESS, |s| {
        s.document.as_mut().unwrap().front = true
    });
    assert!(rx.try_recv().is_err(), "nothing went to the page");
    // All well: it goes, with what was judged.
    let answer = async {
        let got = tokio::time::timeout(WAIT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        let expect = with_doc(&shared, ADDRESS, |s| s.take_expect(got.request_id)).flatten();
        with_doc(&shared, ADDRESS, |s| {
            s.answered(&pb::InvokeResult {
                request_id: got.request_id,
                status: pb::InvokeStatus::Done as i32,
                ..Default::default()
            })
        });
        (got, expect)
    };
    let (out, (got, expect)) = tokio::join!(run(env(true, ADDRESS)), answer);
    assert!(matches!(out.unwrap(), PapInvokeOutcome::Done { .. }));
    assert_eq!(
        (got.node, got.action),
        (Some(2), 1),
        "the page's own node, press"
    );
    assert_eq!(
        expect,
        Some(InvokeExpect {
            name: "Send".into(),
            shown: "Send".into(),
            address: SEND_TO.into(),
            method: String::new(),
            target: String::new(),
        })
    );
}

#[test]
fn link_and_form_addresses_reach_agentd_as_their_site_only() {
    use pap::browser::site_only;
    let mail = Site::from_url(MAIL);
    let cut = |d: &str| site_only(d, mail.as_ref());
    let o = |m: &str| format!("\u{27e6}{m}\u{27e7}");
    assert_eq!(
        cut(&format!(
            "Pay {} now",
            o("goes to: https://bank.example.net/pay?token=SECRET#x")
        )),
        format!(
            "Pay {}{} now",
            o("goes to: https://bank.example.net"),
            o("link to another site")
        )
    );
    assert_eq!(
        cut(&format!(
            "{}{}",
            o("form sends to: https://mail.example.com/send?id=7"),
            o("method: post")
        )),
        format!(
            "{}{}{}",
            o("form sends to: https://mail.example.com"),
            o("form to this site"),
            o("method: post")
        )
    );
    // No website: nothing of the address.
    assert_eq!(
        cut(&o("goes to: mailto:boss@example.com?subject=SECRET")),
        format!(
            "{}{}",
            o("goes to: not a website"),
            o("link to something that isn't a website")
        )
    );
    // Other marks, and words around them, as they were.
    let other = format!(
        "{} plain words {}",
        o("the screen shows: Send"),
        o("shape: submit")
    );
    assert_eq!(cut(&other), other);
    assert_eq!(cut(""), "");
}

#[test]
fn document_is_placed_at_its_zoom() {
    // At 150%, the page's 400 points are 267 CSS pixels.
    let (shared, _, _rx) = doc_source_at(ADDRESS, 1.5, snapshot_sized(1, "Send", (267, 200)));
    let (_, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    let send = named(&m, "Send");
    assert_eq!(send.len(), 1, "placed");
    // The page at (110, 70) on the screen; the button at (10, 5) CSS
    // pixels in it, 80 by 10, is (15, 8) points in, 120 by 15.
    assert_eq!(
        send[0].bounds,
        Some(RectI {
            x: 125,
            y: 78,
            w: 120,
            h: 15
        })
    );
    // A zoom that doesn't fit the page: the bridge reads it.
    let (shared, _, _rx) = doc_source_at(ADDRESS, 1.0, snapshot_sized(1, "Send", (267, 200)));
    let (_, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    assert!(named(&m, "Send").is_empty(), "a zoom that doesn't match");
    assert_eq!(named(&m, "Compose").len(), 1);
    // No zoom known: nothing placed either.
    for zoom in [0.0, f64::NAN, 100.0] {
        let (shared, _, _rx) = doc_source_at(ADDRESS, zoom, snapshot(1, "Send"));
        let (_, m, _) = read(&[(TITLE, ADDRESS)], &shared);
        assert!(named(&m, "Send").is_empty(), "zoom {zoom}");
        assert_eq!(named(&m, "Compose").len(), 1);
    }
}

#[test]
fn document_is_placed_only_at_its_screens_scale() {
    let (shared, _, _rx) = doc_source(ADDRESS);
    // The browser says scale 2, and the window's screen is at 2.
    let (_, m, _) = read_on(&[(TITLE, ADDRESS)], &shared, &[("HEADLESS-1", 2.0)]);
    assert_eq!(named(&m, "Send").len(), 1, "placed");
    // The screen is at 1 (or 1.25, or 2 on another screen than the
    // window's), or its scale isn't known: nothing placed, and the bridge
    // reads the page.
    let screens: [&[(&str, f64)]; 4] = [
        &[("HEADLESS-1", 1.0)],
        &[("HEADLESS-1", 1.25)],
        &[("HEADLESS-2", 2.0)],
        &[],
    ];
    for scales in screens {
        let (_, m, _) = read_on(&[(TITLE, ADDRESS)], &shared, scales);
        assert!(named(&m, "Send").is_empty(), "screens {scales:?}");
        assert_eq!(named(&m, "Compose").len(), 1, "screens {scales:?}");
    }
}

// ---- what the helper holds of a page ------------------------------------------

/// A snapshot part of `n` buttons from id `first`, more to come or not.
fn part(seq: u64, first: u64, n: u64, more: bool) -> PapPageFrame {
    let node = |id: u64| -> PapPageNode {
        serde_json::from_value(json!({"id": id, "role": "Button"})).unwrap()
    };
    let mut nodes: Vec<PapPageNode> = (first..first + n).map(node).collect();
    if first == 1 {
        nodes[0].children = Some((2..2 + n.min(5)).collect());
    }
    PapPageFrame::Snapshot(PapSnapshotFrame {
        seq,
        root: 1,
        nodes,
        focus: None,
        actions: None,
        more,
        documents: None,
    })
}

#[test]
fn what_the_helper_holds_of_a_snapshot_is_capped() {
    let max = pap_tree::MAX_NODES;
    // A snapshot that grows past any tree's size.
    let mut enc = DocEncoder::default();
    let mut seq = 0;
    let mut refused = false;
    for i in 0..60u64 {
        seq += 1;
        match enc.encode(&part(seq, 1 + i * 2000, 2000, true)) {
            Ok(_) => assert!(enc.held() <= max + 2000, "{}", enc.held()),
            Err(_) => {
                refused = true;
                break;
            }
        }
    }
    assert!(refused, "a snapshot over the cap is refused");
    assert_eq!(enc.held(), 0, "and what it held goes");
    // The rest of it is dropped, to its last part.
    seq += 1;
    assert!(matches!(enc.encode(&part(seq, 1, 1, true)), Ok(None)));
    seq += 1;
    assert!(matches!(enc.encode(&part(seq, 1, 1, false)), Ok(None)));
    // A snapshot that never ends.
    let mut enc = DocEncoder::default();
    let mut refused = false;
    for seq in 1..=(pap::browser::MAX_SNAPSHOT_PARTS as u64 + 1) {
        if enc.encode(&part(seq, seq, 1, true)).is_err() {
            refused = true;
            break;
        }
    }
    assert!(refused, "a snapshot that never ends is refused");
    assert_eq!(enc.held(), 0);
}

#[tokio::test]
async fn pages_are_held_to_a_memory_budget() {
    // What one page's tree takes.
    let one = {
        let (shared, _, _rx) = doc_source(ADDRESS);
        with_doc(&shared, ADDRESS, |s| s.memory()).unwrap()
    };
    let (_tx, rx) = watch::channel(vec![MAIL.to_string()]);
    let path = temp_socket();
    let shared = SharedSources::default();
    let budget = DocBudget {
        stream: one * 3 / 2,
        total: one * 100,
    };
    let _door = BrowserDoor::open_with(&path, rules_us(), shared.clone(), rx, budget).unwrap();
    let mut s = UnixStream::connect(&path).await.unwrap();
    assert!(matches!(
        recv(&mut s).await,
        Some(ToBrowser::Observe { .. })
    ));
    let second = "https://mail.example.com/inbox/43";
    send(&mut s, &doc(1, ADDRESS)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 1,
            frame: snapshot(1, "Send"),
        },
    )
    .await;
    until("the first page", || name_of(&shared, ADDRESS, 2).is_some()).await;
    // Its encoder's tables count in its memory, not its mirror alone.
    let held = with_doc(&shared, ADDRESS, |s| {
        (s.encoder, s.memory(), s.mirror.memory())
    })
    .unwrap();
    assert!(held.0 > 0 && held.1 == held.2 + held.0, "{held:?}");
    send(&mut s, &doc(2, second)).await;
    send(
        &mut s,
        &FromBrowser::Frame {
            doc: 2,
            frame: snapshot(1, "Send"),
        },
    )
    .await;
    // Two don't fit: the page updated longest ago loses its tree, and is
    // asked for a snapshot when there is room again.
    assert_eq!(recv(&mut s).await, Some(ToBrowser::Snapshot { doc: 1 }));
    assert_eq!(
        with_doc(&shared, ADDRESS, |s| s.mirror.is_empty()),
        Some(true)
    );
    assert_eq!(name_of(&shared, second, 2).as_deref(), Some("Send"));
}

#[test]
fn the_rings_budget_leaves_pages_alone() {
    let (shared, _, _rx) = doc_source(ADDRESS);
    let limits = pikko::config::RingLimits {
        app_bytes: 0,
        total_bytes: 0,
        ..Default::default()
    };
    let stopped = shared.lock().unwrap().keep_within(&limits);
    assert!(stopped.is_empty(), "{stopped:?}");
    assert_eq!(with_doc(&shared, ADDRESS, |s| s.unread), Some(false));
}

#[test]
fn nothing_inside_a_page_is_a_window() {
    let tree = frame(
        json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "GenericContainer", "children": [2, 3],
             "bounds": {"x": 0, "y": 0, "w": 400, "h": 300}},
            {"id": 2, "role": "Window", "name": "Plutos", "bounds": {"x": 0, "y": 0, "w": 100, "h": 50}},
            {"id": 3, "role": "RootWebArea", "name": "Bank", "children": [4]},
            {"id": 4, "role": "Pane", "name": "Settings"},
        ]}),
    );
    let (shared, _, _rx) = doc_source_at(ADDRESS, 1.0, tree);
    let (_, m, _) = read(&[(TITLE, ADDRESS)], &shared);
    for name in ["Plutos", "Bank", "Settings"] {
        let n = named(&m, name);
        assert_eq!(n.len(), 1, "{name}");
        assert_eq!(n[0].role, Role::GenericContainer, "{name}");
    }
}

#[test]
fn a_pid_taken_after_the_connection_is_not_the_peer() {
    use pap::browser::{STARTED_AFTER, read_peer, uptime};
    // SAFETY: no failure mode.
    let me = unsafe { libc::getuid() };
    let connected = uptime();
    std::thread::sleep(Duration::from_millis(200));
    // A program that started after the connection, at the pid the kernel
    // gave.
    let mut later = std::process::Command::new("sleep")
        .arg("5")
        .spawn()
        .unwrap();
    let exe = std::fs::read_link(format!("/proc/{}/exe", later.id())).unwrap();
    let pid = Some(later.id() as i32);
    assert_eq!(read_peer(me, pid, &exe, connected), Err(STARTED_AFTER));
    // The same program, had it connected now, is what it says.
    assert!(read_peer(me, pid, &exe, uptime()).is_ok());
    let _ = later.kill();
    let _ = later.wait();
}
