//! Mail's calls on the host's path, without a window, against the practice
//! mail server (tests/support/practice.rs) on 127.0.0.1: routed, decoded
//! only in their exact shape, then answered by the app with the real IMAP
//! and SMTP code. The keyring is a memory store; the host's password field
//! is the harness's.

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use pikko_mail::engine::Security;
use pikko_mail::secrets::{MemoryStore, SecretStore};
use pikko_mail::{Mail, MailCall};
use plutos_app::testing::{Harness, call_rule_problems};
use serde_json::{Value, json};
use support::practice::Practice;

const OWNS: &[&str] = &["mail"];
const PASS: &str = "app-pass-1234";

struct Rig {
    h: Harness,
    server: Practice,
    store: Arc<MemoryStore>,
    opened: Rc<RefCell<Vec<String>>>,
    _dir: tempfile::TempDir,
}

fn rig() -> Rig {
    let server = Practice::start("asha@example.org", PASS);
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let o = Rc::clone(&opened);
    let mail = Mail::new(
        dir.path().join("pikko/mail"),
        store.clone(),
        Security::PlainLoopback,
        move |a| {
            o.borrow_mut().push(a);
            async { Ok(()) }
        },
    );
    Rig {
        h: Harness::new(mail, OWNS),
        server,
        store,
        opened,
        _dir: dir,
    }
}

impl Rig {
    fn call(&self, call: Value) -> Value {
        let raw = json!({ "id": 5, "body": call }).to_string();
        self.h.call(&raw)
    }
    fn ok(&self, call: Value) -> Value {
        let r = self.call(call.clone());
        assert_eq!(r["err"], Value::Null, "{call} -> {r}");
        r["ok"].clone()
    }
    fn err(&self, call: Value) -> String {
        let r = self.call(call.clone());
        r["err"]
            .as_str()
            .unwrap_or_else(|| panic!("{call} -> {r}"))
            .to_owned()
    }
    fn spec(&self) -> Value {
        json!({
            "name": "Asha Rao",
            "address": "Asha@example.org",
            "imap_host": "127.0.0.1",
            "imap_port": self.server.imap_port,
            "smtp_host": "127.0.0.1",
            "smtp_port": self.server.smtp_port,
            "user": "asha@example.org",
        })
    }
    fn add(&self) -> Value {
        self.h.answer_secrets(Some(PASS));
        self.ok(json!({"call": "mail_account_add", "args": {"account": self.spec()}}))
    }
}

const ID: &str = "asha@example.org";

#[test]
fn an_account_is_added_with_a_password_typed_in_the_hosts_field() {
    let r = rig();
    assert_eq!(
        r.ok(json!({"call": "mail_accounts"})),
        json!({"accounts": []})
    );

    // Cancel: nothing is saved, and the server was never asked.
    r.h.answer_secrets(None);
    let ok = r.ok(json!({"call": "mail_account_add", "args": {"account": r.spec()}}));
    assert_eq!(ok, json!({"account": null}));
    assert_eq!(
        r.ok(json!({"call": "mail_accounts"})),
        json!({"accounts": []})
    );

    // A wrong password: the server says no, nothing is saved.
    r.h.answer_secrets(Some("wrong"));
    let e = r.err(json!({"call": "mail_account_add", "args": {"account": r.spec()}}));
    assert_eq!(e, "127.0.0.1 didn't accept the user name or app password.");
    assert!(r.store.names().is_empty());
    assert_eq!(
        r.ok(json!({"call": "mail_accounts"})),
        json!({"accounts": []})
    );

    // The right one: kept in the keyring, the rest in the accounts file.
    let added = r.add();
    assert_eq!(added["account"]["id"], ID, "{added}");
    assert_eq!(added["account"]["address"], "Asha@example.org");
    assert_eq!(r.store.names(), ["mail:asha@example.org"]);
    assert_eq!(r.store.get("mail:asha@example.org").as_deref(), Some(PASS));
    let listed = r.ok(json!({"call": "mail_accounts"}));
    assert_eq!(listed["accounts"][0]["imap_host"], "127.0.0.1");
    assert_eq!(
        r.h.secret_asks()
            .iter()
            .map(|a| (a.title.as_str(), a.field_label.as_str()))
            .collect::<Vec<_>>(),
        [("App password for Asha@example.org", "App password"); 3],
        "the host's own field each time"
    );
    // The password is nowhere in what the page heard, and not in the file.
    for v in [&added, &listed] {
        assert!(!v.to_string().contains(PASS));
    }
    let file = std::fs::read_to_string(r._dir.path().join("pikko/mail/accounts.json")).unwrap();
    assert!(!file.contains(PASS), "{file}");
    // Nor in what the server logged, save the LOGIN it checked.
    let s = r.server.state.lock().unwrap();
    assert!(s.commands.iter().all(|c| !c.contains(PASS)));
    assert_eq!((s.logins, s.refused), (1, 1));
}

#[test]
fn a_bad_spec_is_refused_before_anything_is_asked() {
    let r = rig();
    let mut spec = r.spec();
    spec["smtp_host"] = json!("smtp example");
    let e = r.err(json!({"call": "mail_account_add", "args": {"account": spec}}));
    assert_eq!(e, "That outgoing mail server doesn't look right.");
    assert!(r.h.secret_asks().is_empty());
}

#[test]
fn without_tls_only_127_0_0_1_is_talked_to() {
    let r = rig();
    let mut spec = r.spec();
    spec["imap_host"] = json!("imap.example.org");
    r.h.answer_secrets(Some(PASS));
    let e = r.err(json!({"call": "mail_account_add", "args": {"account": spec}}));
    assert_eq!(e, "Without TLS, Mail only talks to 127.0.0.1.");
}

#[test]
fn folders_inbox_first_then_by_use_and_never_one_that_holds_no_mail() {
    let r = rig();
    r.add();
    let f = r.ok(json!({"call": "mail_folders", "args": {"account": ID}}));
    let names: Vec<(&str, &str, &str)> = f["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["id"].as_str().unwrap(),
                f["name"].as_str().unwrap(),
                f["role"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("INBOX", "Inbox", "inbox"),
            ("Sent", "Sent", "sent"),
            ("Drafts", "Drafts", "drafts"),
            ("Trash", "Trash", "trash"),
            ("Caf&AOk-", "Café", "other"),
        ]
    );
}

#[test]
fn the_inbox_newest_first_and_listing_marks_nothing_read() {
    let r = rig();
    r.add();
    let l = r.ok(json!({"call": "mail_list", "args": {"account": ID, "folder": "INBOX"}}));
    assert_eq!(l["total"], 3);
    let m = &l["messages"];
    assert_eq!(m[0]["subject"], "Saturday at the bakery");
    assert_eq!(m[0]["from"], "Rosa Marin");
    assert_eq!(m[0]["from_address"], "rosa@example.org");
    assert_eq!(m[0]["seen"], false);
    assert_eq!(m[0]["date"], 1_798_135_500_i64);
    assert_eq!(m[0]["uid"], 102);
    assert_eq!(m[1]["from"], "Northwind Bank");
    assert_eq!(m[2]["seen"], true);
    let s = r.server.state.lock().unwrap();
    assert!(
        s.folder("INBOX").mails[2].flags.is_empty(),
        "EXAMINE and PEEK"
    );
    assert!(s.commands.iter().any(|c| c.contains("EXAMINE \"INBOX\"")));
}

#[test]
fn a_plain_mail_is_read_and_marked_read() {
    let r = rig();
    r.add();
    let m =
        r.ok(json!({"call": "mail_read", "args": {"account": ID, "folder": "INBOX", "uid": 102}}));
    assert_eq!(m["subject"], "Saturday at the bakery");
    assert_eq!(m["to"], json!(["Asha Rao <asha@example.org>"]));
    assert!(
        m["text"]
            .as_str()
            .unwrap()
            .contains("Shall we meet at ten?")
    );
    assert_eq!(m["html"], Value::Null);
    assert_eq!(m["message_id"], "saturday@example.org");
    let s = r.server.state.lock().unwrap();
    assert_eq!(s.folder("INBOX").mails[2].flags, ["\\Seen"]);
}

#[test]
fn an_html_mail_runs_nothing_and_loads_no_picture() {
    let r = rig();
    r.add();
    let m =
        r.ok(json!({"call": "mail_read", "args": {"account": ID, "folder": "INBOX", "uid": 101}}));
    let html = m["html"].to_string();
    for gone in [
        "<script",
        "<style",
        "onclick",
        "style=",
        "<form",
        "<input",
        "track.example.net",
        "javascript",
        "src=",
    ] {
        assert!(!html.contains(gone), "{gone} in {html}");
    }
    assert!(html.contains("Your statement is ready"), "{html}");
    assert!(html.contains("See your statement"), "{html}");
    assert_eq!(m["remote_pictures"], 2);
    assert_eq!(
        m["links"],
        json!(["https://northwind-statements.example.net/s?id=4410"])
    );
    assert_eq!(m["text"], Value::Null);

    // The link opens only by its number, and only from the mail read last.
    assert_eq!(
        r.ok(json!({"call": "mail_open_link", "args": {"link": 0}})),
        Value::Null
    );
    assert_eq!(
        *r.opened.borrow(),
        ["https://northwind-statements.example.net/s?id=4410"]
    );
    assert_eq!(
        r.err(json!({"call": "mail_open_link", "args": {"link": 1}})),
        "That link isn't in the mail that is open."
    );
    let _ =
        r.ok(json!({"call": "mail_read", "args": {"account": ID, "folder": "INBOX", "uid": 102}}));
    assert_eq!(
        r.err(json!({"call": "mail_open_link", "args": {"link": 0}})),
        "That link isn't in the mail that is open."
    );
    assert_eq!(r.opened.borrow().len(), 1);
}

#[test]
fn attachments_are_named_not_opened() {
    let r = rig();
    r.add();
    let m =
        r.ok(json!({"call": "mail_read", "args": {"account": ID, "folder": "INBOX", "uid": 100}}));
    assert_eq!(m["attachments"], json!([{"name": "due.pdf", "size": 9}]));
    assert!(m["text"].as_str().unwrap().contains("Two books are due"));
}

#[test]
fn a_mail_that_isnt_there_says_so() {
    let r = rig();
    r.add();
    assert_eq!(
        r.err(json!({"call": "mail_read", "args": {"account": ID, "folder": "INBOX", "uid": 999}})),
        "That mail isn't there any more."
    );
    assert_eq!(
        r.err(json!({"call": "mail_list", "args": {"account": "nobody@example.org", "folder": "INBOX"}})),
        "Mail doesn't know that account any more."
    );
}

#[test]
fn sending_goes_through_smtp_and_keeps_a_copy_in_sent() {
    let r = rig();
    r.add();
    let draft = json!({
        "to": ["rosa@example.org"],
        "cc": [],
        "subject": "Re: Saturday at the bakery",
        "body": "Ten is good. See you there.\n\nAsha",
        "in_reply_to": "saturday@example.org",
    });
    let ok = r.ok(json!({"call": "mail_send", "args": {"account": ID, "draft": draft}}));
    assert_eq!(ok, json!({"kept_copy": true}));
    let s = r.server.state.lock().unwrap();
    assert_eq!(s.taken.len(), 1);
    let t = &s.taken[0];
    assert_eq!(t.from, "Asha@example.org");
    assert_eq!(t.to, ["rosa@example.org"]);
    let data = String::from_utf8_lossy(&t.data);
    assert!(
        data.contains("Subject: Re: Saturday at the bakery"),
        "{data}"
    );
    assert!(
        data.contains("In-Reply-To: <saturday@example.org>"),
        "{data}"
    );
    assert!(data.contains("Ten is good."), "{data}");
    let sent = &s.folder("Sent").mails;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].flags, ["\\Seen"]);
    assert!(String::from_utf8_lossy(&sent[0].raw).contains("Ten is good."));
}

#[test]
fn a_send_without_an_address_or_with_a_bad_one_is_refused_before_smtp() {
    let r = rig();
    r.add();
    let send = |to: Value| {
        r.err(
            json!({"call": "mail_send", "args": {"account": ID, "draft": {
            "to": to, "cc": [], "subject": "Hi", "body": "Hi", "in_reply_to": null}}}),
        )
    };
    assert_eq!(
        send(json!([])),
        "Who is this mail to? Type an address in To."
    );
    assert_eq!(
        send(json!(["rosa"])),
        "\u{201C}rosa\u{201D} isn't an email address."
    );
    assert!(r.server.state.lock().unwrap().taken.is_empty());
}

#[test]
fn removing_an_account_deletes_its_password() {
    let r = rig();
    r.add();
    assert_eq!(
        r.ok(json!({"call": "mail_account_remove", "args": {"account": ID}})),
        Value::Null
    );
    assert!(r.store.names().is_empty());
    assert_eq!(
        r.ok(json!({"call": "mail_accounts"})),
        json!({"accounts": []})
    );
}

#[test]
fn a_password_turned_off_is_typed_again() {
    let r = rig();
    r.add();
    r.server.state.lock().unwrap().pass = "new-pass-5678".into();
    assert_eq!(
        r.err(json!({"call": "mail_folders", "args": {"account": ID}})),
        "127.0.0.1 didn't accept the user name or app password."
    );
    r.h.answer_secrets(Some("new-pass-5678"));
    let ok = r.ok(json!({"call": "mail_account_password", "args": {"account": ID}}));
    assert_eq!(ok["account"]["id"], ID);
    assert_eq!(
        r.store.get("mail:asha@example.org").as_deref(),
        Some("new-pass-5678")
    );
    let _ = r.ok(json!({"call": "mail_folders", "args": {"account": ID}}));
}

#[test]
fn framework_calls_stay_with_their_app() {
    let r = rig();
    let err = |raw: &str| r.h.call(raw)["err"].clone();
    for raw in [
        r#"{"id":4,"body":{"call":"agent_ask","args":{"text":"hi"}}}"#,
        r#"{"id":5,"body":{"call":"monitor_view"}}"#,
        r#"{"id":6,"body":{"call":"notes_list"}}"#,
    ] {
        assert_eq!(err(raw), "This app can't do that.", "{raw}");
    }
    for raw in [
        r#"{"id":7,"body":{"call":"mail_accounts","args":{}}}"#,
        r#"{"id":8,"body":{"call":"mail_open_link","args":{"link":-1}}}"#,
        r#"{"id":9,"body":{"call":"mail_list","args":{"account":"a"}}}"#,
        r#"{"id":10,"body":{"call":"mail_account_add","args":{"account":{"name":"a","address":"a@b.c","imap_host":"h","imap_port":993,"smtp_host":"h","smtp_port":465,"user":"u","password":"x"}}}}"#,
        r#"{"id":11,"body":{"call":"mail_move","args":{"account":"a","folder":"INBOX","uid":1,"to":"Archive"}}}"#,
        r#"{"id":12,"body":{"call":"mail_archive","args":{"account":"a","folder":"INBOX","uid":1}}}"#,
        r#"{"id":13,"body":{"call":"mail_delete","args":{"account":"a","folder":"INBOX","uid":1}}}"#,
    ] {
        assert_eq!(err(raw), "I didn't understand that request.", "{raw}");
    }
    // Too long: refused by check() before anything runs.
    let long = format!(
        r#"{{"id":14,"body":{{"call":"mail_folders","args":{{"account":"{}"}}}}}}"#,
        "a".repeat(300)
    );
    assert_eq!(err(&long), "I didn't understand that request.");
}

#[test]
fn its_calls_keep_the_call_rules() {
    assert_eq!(call_rule_problems::<MailCall>(), Vec::<String>::new());
}
