//! The Messages app's calls on the host's path, without a window and
//! without a server: what is refused, and how, before anything reaches the
//! network; and the password is only ever asked in the desktop's own field.

use std::sync::Arc;

use pikko_messages::{MemoryKeyring, Messages, MessagesCall, NOT_SIGNED_IN};
use plutos_app::testing::{Harness, call_rule_problems};
use serde_json::{Value, json};

const OWNS: &[&str] = &["messages"];
const NOT_UNDERSTOOD: &str = "I didn't understand that request.";

fn app(dir: &std::path::Path, allow_http: bool) -> (Harness, Arc<MemoryKeyring>) {
    let keyring = Arc::new(MemoryKeyring::default());
    let app = Messages::new(dir.join("pikko/messages"), keyring.clone(), allow_http);
    (Harness::new(app, OWNS), keyring)
}

#[test]
fn its_calls_keep_the_call_rules() {
    // No field carries a secret or names a path, command or URL.
    assert_eq!(call_rule_problems::<MessagesCall>(), Vec::<String>::new());
}

#[test]
fn nobody_is_signed_in_at_first() {
    let t = tempfile::tempdir().unwrap();
    let (h, _) = app(t.path(), false);
    let r = h.call(r#"{"id":1,"body":{"call":"messages_state"}}"#);
    assert_eq!(r, json!({"id": 1, "ok": {"account": null}, "err": null}));
    for raw in [
        r#"{"id":2,"body":{"call":"messages_rooms"}}"#,
        r#"{"id":2,"body":{"call":"messages_read","args":{"room":"!a:b"}}}"#,
        r#"{"id":2,"body":{"call":"messages_send","args":{"room":"!a:b","text":"hi"}}}"#,
        r#"{"id":2,"body":{"call":"messages_set_assistant","args":{"room":"!a:b","on":true}}}"#,
    ] {
        assert_eq!(h.call(raw)["err"], NOT_SIGNED_IN, "{raw}");
    }
    // Nothing was written: no folder until someone signs in.
    assert!(!t.path().join("pikko").exists());
}

#[test]
fn only_its_own_calls_in_their_exact_shape() {
    let t = tempfile::tempdir().unwrap();
    let (h, _) = app(t.path(), false);
    let err = |raw: &str| h.call(raw)["err"].clone();
    for raw in [
        r#"{"id":4,"body":{"call":"agent_ask","args":{"text":"hi"}}}"#,
        r#"{"id":5,"body":{"call":"monitor_view"}}"#,
        r#"{"id":6,"body":{"call":"notes_list"}}"#,
    ] {
        assert_eq!(err(raw), "This app can't do that.", "{raw}");
    }
    for raw in [
        // A password is never a field.
        r#"{"id":7,"body":{"call":"messages_sign_in","args":{"server":"matrix.org","user":"rosa","password":"x"}}}"#,
        r#"{"id":8,"body":{"call":"messages_sign_in","args":{"server":"matrix.org"}}}"#,
        r#"{"id":9,"body":{"call":"messages_send","args":{"room":"!a:b","text":"   "}}}"#,
        r##"{"id":10,"body":{"call":"messages_send","args":{"room":"#alias:b","text":"hi"}}}"##,
        r#"{"id":11,"body":{"call":"messages_read","args":{"room":"x"}}}"#,
        r#"{"id":12,"body":{"call":"messages_state","args":{}}}"#,
        r#"{"id":13,"body":{"call":"messages_send_all"}}"#,
    ] {
        assert_eq!(err(raw), NOT_UNDERSTOOD, "{raw}");
    }
    let long = "x".repeat(pikko_messages::MAX_TEXT + 1);
    let raw = format!(
        r#"{{"id":14,"body":{{"call":"messages_send","args":{{"room":"!a:b","text":"{long}"}}}}}}"#
    );
    assert_eq!(err(&raw), NOT_UNDERSTOOD);
}

#[test]
fn a_bad_server_name_is_refused_before_the_password_is_asked() {
    let t = tempfile::tempdir().unwrap();
    let (h, _) = app(t.path(), false);
    h.answer_secrets(Some("not used"));
    for server in [
        "https://matrix.org",
        "http://127.0.0.1:1",
        "matrix.org/login",
        "",
    ] {
        let raw = json!({"id": 3, "body": {"call": "messages_sign_in", "args": {"server": server, "user": "rosa"}}});
        let r = h.call(&raw.to_string());
        assert_eq!(r["ok"], Value::Null, "{server}");
        assert!(
            r["err"]
                .as_str()
                .unwrap()
                .starts_with("That isn't a server name."),
            "{r}"
        );
    }
    let raw = json!({"id": 3, "body": {"call": "messages_sign_in", "args": {"server": "matrix.org", "user": "ro sa"}}});
    assert!(
        h.call(&raw.to_string())["err"]
            .as_str()
            .unwrap()
            .starts_with("That isn't a user name.")
    );
    assert!(
        h.secret_asks().is_empty(),
        "no prompt for a refused sign-in"
    );
}

#[test]
fn cancelling_the_password_changes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let (h, keyring) = app(t.path(), false);
    let r = h.call(
        r#"{"id":3,"body":{"call":"messages_sign_in","args":{"server":"matrix.org","user":"rosa"}}}"#,
    );
    assert_eq!(r, json!({"id": 3, "ok": {"account": null}, "err": null}));
    let asks = h.secret_asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].title, "Password for @rosa:matrix.org");
    assert_eq!(asks[0].field_label, "Password");
    assert_eq!(asks[0].accept, "Sign in");
    assert!(keyring.names().is_empty());
}

#[test]
fn a_server_that_isnt_there_says_so_and_keeps_nothing() {
    let t = tempfile::tempdir().unwrap();
    let (h, keyring) = app(t.path(), true);
    h.answer_secrets(Some("hunter2"));
    // Port 1 on this computer: nothing listens there.
    let r = h.call(
        r#"{"id":3,"body":{"call":"messages_sign_in","args":{"server":"http://127.0.0.1:1","user":"rosa"}}}"#,
    );
    let err = r["err"].as_str().unwrap();
    assert!(err.contains("127.0.0.1:1"), "{err}");
    assert!(!r.to_string().contains("hunter2"));
    assert!(keyring.names().is_empty());
    assert!(!t.path().join("pikko/messages/store").exists());
    assert!(!t.path().join("pikko/messages/account.json").exists());
}

#[test]
fn changes_waits_then_answers_the_count() {
    let t = tempfile::tempdir().unwrap();
    let (h, _) = app(t.path(), false);
    // Nothing happens while nobody is signed in: it waits its 20 seconds,
    // then answers the count, still 0.
    let started = std::time::Instant::now();
    let r = h.call(r#"{"id":3,"body":{"call":"messages_changes","args":{"after":0}}}"#);
    assert_eq!(r["ok"], json!(0));
    assert!(started.elapsed() >= std::time::Duration::from_secs(19));
}
