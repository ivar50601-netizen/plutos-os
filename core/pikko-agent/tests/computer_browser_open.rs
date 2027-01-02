//! What the assistant may open in Plutos Browser (`browser.open`), where a
//! link on a page may take it, and who may say yes to a spend.
//!
//! - `judge_open`: never an address that isn't a website or a site the
//!   person said no to; a question for an address whose query or fragment
//!   holds words the person didn't write, and, once the session has read a
//!   page, for an address on any other site.
//! - A link on a page that leaves the page's site is judged as going
//!   there: after a page was read, it asks like any change elsewhere.
//! - A spend asks on this computer only, in an app as on a page: a phone's
//!   yes is refused, and the question stays.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use image::{ImageFormat, Rgba, RgbaImage};
use pap_schema::{StringTable, encode_parts};
use pap_tree::{Action, Mirror, Node, RectI, Risk, Role, States, UndoKind};
use pikko_agent::computer::pap::PapSettings;
use pikko_agent::computer::pap::rights::PapRights;
use pikko_agent::computer::rules::{
    OpenVerdict, SiteRights, approve_on_computer_only, judge_open, read_mark_words,
};
use pikko_agent::computer::*;
use pikko_agent::ipc::APPROVE_ON_COMPUTER;
use serde_json::{Value, json};

const BROWSER: &str = "org.pikkoos.Browser";
const MAIL_SITE: &str = "https://mail.example.com";
const PAY_SITE: &str = "https://pay.example.net";
const ACT: &str = "computer__node__act";
const VERB: &str = "computer__app__verb";
/// A shop app and mail.example.com with every right; pay.example.net said
/// no to.
const SAVED: &str = "[apps.\"org.example.Shop\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n\n\
     [sites.\"https://mail.example.com\"]\nsee = true\nsee_text = true\nact = true\nteach = true\n\n\
     [sites.\"https://pay.example.net\"]\nsee = false\nsee_text = false\nact = false\nteach = false\n";

/// Sites' rights for `judge_open`: true sees, false said no, absent
/// undecided.
struct Sites(BTreeMap<String, bool>);

impl SiteRights for Sites {
    fn may_see(&self, site: &str) -> Option<bool> {
        self.0.get(site).copied()
    }
}

fn sites(list: &[(&str, bool)]) -> Sites {
    Sites(list.iter().map(|(s, b)| (s.to_string(), *b)).collect())
}

fn read(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn asks(v: &OpenVerdict) -> bool {
    matches!(v, OpenVerdict::Ask(_))
}

fn refuses(v: &OpenVerdict) -> bool {
    matches!(v, OpenVerdict::Refuse(_))
}

#[test]
fn open_refused_for_a_site_without_see() {
    let r = sites(&[(PAY_SITE, false), (MAIL_SITE, true)]);
    let v = judge_open(
        "https://pay.example.net/",
        "Pay my bill",
        &read(&[]),
        Some(&r),
    );
    assert!(refuses(&v), "{v:?}");
    // A site allowed, or not asked about yet, opens: reading it is the
    // site question's, later.
    let v = judge_open("https://mail.example.com/", "", &read(&[]), Some(&r));
    assert_eq!(v, OpenVerdict::Go);
    let v = judge_open("https://news.example.org/", "", &read(&[]), Some(&r));
    assert_eq!(v, OpenVerdict::Go);
}

#[test]
fn open_refused_for_what_is_not_a_website() {
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,<b>hi</b>",
        "http://example.com/",
        "ftp://example.com/",
        "about:blank",
        "mail.example.com",
        "",
    ] {
        let v = judge_open(url, "", &read(&[]), None);
        assert!(refuses(&v), "{url:?}: {v:?}");
    }
    // Developers' own pages on this computer are websites.
    let v = judge_open("http://localhost:8080/", "", &read(&[]), None);
    assert_eq!(v, OpenVerdict::Go);
}

#[test]
fn open_query_from_the_request_does_not_ask() {
    let goal = "Search the shop for blue kettles";
    for url in [
        "https://shop.example/search?q=blue+kettles",
        "https://shop.example/search?q=blue%20kettles",
        "https://shop.example/search?q=Blue+Kettles",
        "https://shop.example/",
    ] {
        let v = judge_open(url, goal, &read(&[]), None);
        assert_eq!(v, OpenVerdict::Go, "{url}");
    }
}

#[test]
fn open_with_words_the_person_did_not_write_asks() {
    let goal = "Search the shop for blue kettles";
    for url in [
        "https://shop.example/search?q=red+kettles",
        "https://collect.example/?d=Inbox%3A+Sam+wrote",
        "https://shop.example/#secret-plans",
        "https://shop.example/search?q=blue&ref=kettles2",
    ] {
        let v = judge_open(url, goal, &read(&[]), None);
        assert!(asks(&v), "{url}: {v:?}");
        let OpenVerdict::Ask(preview) = v else {
            unreachable!()
        };
        assert!(preview.starts_with("Open "), "{preview}");
    }
}

#[test]
fn open_with_query_after_marked_asks() {
    let v = judge_open(
        "https://pay.example.org/?q=invoices",
        "Find my invoices",
        &read(&[MAIL_SITE]),
        None,
    );
    let OpenVerdict::Ask(preview) = v else {
        panic!("another site after a page was read: {v:?}");
    };
    assert!(
        preview.ends_with(&read_mark_words(&read(&[MAIL_SITE]))),
        "{preview}"
    );
}

#[test]
fn open_on_the_same_site_after_marked_does_not_ask() {
    let v = judge_open(
        "https://mail.example.com/inbox",
        "",
        &read(&[MAIL_SITE]),
        None,
    );
    assert_eq!(v, OpenVerdict::Go);
    // Another site, even with no query, asks once a page was read.
    let v = judge_open("https://news.example.org/", "", &read(&[MAIL_SITE]), None);
    assert!(asks(&v), "{v:?}");
    // Two sites read: every open asks.
    let v = judge_open(
        "https://mail.example.com/inbox",
        "",
        &read(&[MAIL_SITE, "https://news.example.org"]),
        None,
    );
    assert!(asks(&v), "{v:?}");
}

// ---- in a session ------------------------------------------------------------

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

/// The desktop (1): Plutos Browser (2), its chrome (4) with the address
/// field (5), which offers `browser.open` (100), and mail.example.com's
/// page (3) holding a link to the same site (10), a link to another site
/// (11), a link to a mail address (12) and "Pay now" (13). Below it, a
/// shop app (20) with "Stickers" (21), whose verb 101 `shop.stickers` the
/// app says changes something and labels "Buy stickers".
fn desk() -> Mirror {
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2, 20],
            bounds: rect(0, 0, 400, 300),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some(format!("window.{BROWSER}")),
            name: "Inbox".into(),
            bounds: rect(0, 0, 200, 150),
            children: vec![4, 3],
            ..Node::new(2, Role::Window)
        },
        Node {
            bounds: rect(0, 0, 200, 10),
            children: vec![5],
            ..node(4, Role::Toolbar, "")
        },
        Node {
            key: Some("browser.address".into()),
            bounds: rect(10, 1, 150, 8),
            actions: vec![100],
            ..node(5, Role::UrlInput, "Address")
        },
        Node {
            site: Some(MAIL_SITE.into()),
            bounds: rect(0, 10, 200, 140),
            children: vec![10, 11, 12, 13],
            ..node(3, Role::Document, "Inbox")
        },
        Node {
            description: "⟦goes to: https://mail.example.com⟧⟦link to this site⟧⟦shape: link⟧"
                .into(),
            bounds: rect(10, 20, 80, 10),
            actions: vec![1],
            ..node(10, Role::Link, "Thread from Sam")
        },
        Node {
            description: "⟦goes to: https://news.example.org⟧⟦link to another site⟧⟦shape: link⟧"
                .into(),
            bounds: rect(10, 40, 80, 10),
            actions: vec![1],
            ..node(11, Role::Link, "Partner news")
        },
        Node {
            description:
                "⟦goes to: not a website⟧⟦link to something that isn't a website⟧⟦shape: link⟧"
                    .into(),
            bounds: rect(10, 60, 80, 10),
            actions: vec![1],
            ..node(12, Role::Link, "Write to us")
        },
        Node {
            description: "⟦shape: other⟧".into(),
            bounds: rect(10, 80, 80, 10),
            actions: vec![1],
            ..node(13, Role::Button, "Pay now")
        },
        Node {
            key: Some("window.org.example.Shop".into()),
            name: "Shop".into(),
            bounds: rect(200, 0, 200, 150),
            children: vec![21],
            actions: vec![101],
            ..Node::new(20, Role::Window)
        },
        Node {
            bounds: rect(210, 20, 80, 20),
            actions: vec![1, 101],
            ..node(21, Role::Button, "Stickers")
        },
    ];
    let mut m = Mirror::from_tree(0, 1, nodes, Some(5));
    let verb = |index, id: &str, label: &str, risk, undo| Action {
        index,
        id: id.into(),
        label: label.into(),
        params: vec![],
        risk,
        undo,
        shortcut: None,
    };
    m.set_actions(vec![
        verb(100, "browser.open", "Open", Risk::Change, UndoKind::App),
        verb(
            101,
            "shop.stickers",
            "Buy stickers",
            Risk::Change,
            UndoKind::App,
        ),
    ]);
    m
}

fn snap(m: &Mirror, seq: u64) -> Vec<Vec<u8>> {
    let mut strings = StringTable::default();
    let parts = m.to_snapshot(&mut strings);
    encode_parts(seq + 1 - parts.len() as u64, &parts)
}

fn cap() -> Capture {
    let img = RgbaImage::from_fn(400, 300, |x, y| {
        Rgba([(x % 200) as u8 + 30, (y % 100) as u8 + 60, 200, 255])
    });
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .unwrap();
    Capture {
        png,
        origin: Point { x: 0.0, y: 0.0 },
        scale: 1.0,
    }
}

struct Rig {
    helper: Arc<FakeHelper>,
    model: Arc<FakeVisionModel>,
    deps: SessionDeps,
}

fn rig() -> Rig {
    let helper = Arc::new(FakeHelper::new());
    helper.set_screens(vec![Rect {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 300.0,
    }]);
    helper.push_step(vec![], cap());
    helper.push_pap(snap(&desk(), 10));
    let model = Arc::new(FakeVisionModel::new());
    let mut deps = SessionDeps::new(helper.clone(), model.clone());
    deps.clock = Arc::new(FakeClock::new());
    deps.pap = PapSettings {
        text_loop: true,
        settle_ms: 0,
        ..PapSettings::default()
    };
    deps.rights = Arc::new(Mutex::new(PapRights::from_text(
        Some(SAVED),
        NeverShow::default(),
    )));
    Rig {
        helper,
        model,
        deps,
    }
}

fn session(goal: &str) -> Session {
    let mut s = Session::new(goal);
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

fn logs(s: &Session) -> Vec<String> {
    s.steps().iter().map(|l| l.text.clone()).collect()
}

fn asked(st: &SessionState) -> String {
    match st {
        SessionState::WaitingApproval { preview, .. } => preview.clone(),
        other => panic!("no question: {other:?}"),
    }
}

fn open(url: &str) -> Value {
    json!({ "verb": "browser.open", "params": { "url": url, "new_tab": false } })
}

fn press(node: &str) -> Value {
    json!({ "node": node, "action": "press" })
}

#[tokio::test(start_paused = true)]
async fn open_follows_judge_open_in_a_session() {
    // The page on mail.example.com is read at the first step: the session
    // is marked.
    let r = rig();
    let mut s = session("Find my invoices");
    // The same site: it just opens.
    let st = step(&r, &mut s, VERB, open("https://mail.example.com/inbox")).await;
    assert_eq!(st, SessionState::Running, "{:?}", logs(&s));
    let inv = r.helper.invokes();
    assert_eq!(inv.len(), 1);
    assert_eq!(inv[0].action, "browser.open");
    // Another site: it asks, saying why.
    let st = step(&r, &mut s, VERB, open("https://news.example.org/")).await;
    let preview = asked(&st);
    assert!(
        preview.ends_with(&read_mark_words(&read(&[MAIL_SITE]))),
        "{preview}"
    );
    assert_eq!(r.helper.invokes().len(), 1, "nothing opened");
    // A site the person said no to: never, and no question.
    let r = rig();
    let mut s = session("Pay my bill");
    let st = step(&r, &mut s, VERB, open("https://pay.example.net/")).await;
    assert_eq!(st, SessionState::Running, "{:?}", logs(&s));
    assert!(r.helper.invokes().is_empty());
    let last = logs(&s).last().cloned().unwrap_or_default();
    assert!(last.starts_with("Skipped: "), "{last}");
    // What isn't a website: never.
    let st = step(&r, &mut s, VERB, open("file:///home/me/.ssh/id_ed25519")).await;
    assert_eq!(st, SessionState::Running, "{:?}", logs(&s));
    assert!(r.helper.invokes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_link_to_another_site_after_reading_asks() {
    let r = rig();
    let mut s = session("Find my invoices");
    // A link to the page's own site just goes.
    let st = step(&r, &mut s, ACT, press("#10")).await;
    assert_eq!(st, SessionState::Running, "{:?}", logs(&s));
    assert_eq!(r.helper.invokes().len(), 1);
    assert_eq!(r.helper.invokes()[0].risk, Risk::Read);
    // A link to another site goes there: after reading a page, it asks.
    let st = step(&r, &mut s, ACT, press("#11")).await;
    let preview = asked(&st);
    assert!(preview.starts_with("Press \"Partner news\""), "{preview}");
    assert!(
        preview.ends_with(&read_mark_words(&read(&[MAIL_SITE]))),
        "{preview}"
    );
    // So does one to a mail address.
    let r = rig();
    let mut s = session("Find my invoices");
    let st = step(&r, &mut s, ACT, press("#12")).await;
    assert!(asked(&st).starts_with("Press \"Write to us\""));
    assert!(r.helper.invokes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_spend_is_approved_on_the_computer_only() {
    // In an app: its app says change, its label says buy. A phone can't
    // say yes to it.
    let r = rig();
    let mut s = session("Get me stickers");
    let st = step(&r, &mut s, VERB, json!({ "verb": "shop.stickers" })).await;
    assert!(asked(&st).contains("Buy stickers"), "{st:?}");
    let card = s.card().cloned().expect("a spend has a card");
    assert_eq!(
        card.notes.last().map(String::as_str),
        Some(APPROVE_ON_COMPUTER)
    );
    assert!(approve_on_computer_only(&asked(&st), &card.notes));
    // A send in an app is still a phone's to answer.
    assert!(!approve_on_computer_only(
        "Send now. This can't be undone.",
        &["Check the screen on your computer before you approve.".to_string()]
    ));
    // By its words alone, whatever made the question (a screenshot step
    // has no card), in the languages Plutos reads.
    for preview in [
        "Click \"Buy now\"",
        "Click \"Place order\"",
        "Press \"Pay\" in Shop",
        "Click \"Jetzt kaufen\"",
        "Click \"购买\"",
    ] {
        assert!(approve_on_computer_only(preview, &[]), "{preview}");
    }
    assert!(!approve_on_computer_only("Click \"Archive\"", &[]));
}
