//! The chrome's verbs (Task 45m): which addresses the assistant may open or
//! download, and that no verb reaches a password, a private window or a
//! site's rights. Pure: no display needed.

use pikko_browser::verbs::{NOT_A_SITE, OpenToken, VERBS, target};

#[test]
fn only_a_website_s_address_is_opened() {
    for url in [
        "https://news.example/today?story=5",
        "https://news.example",
        "http://localhost:8080/page",
        "https://localhost/",
    ] {
        assert_eq!(target(url).as_deref(), Ok(url), "{url}");
    }
    for url in [
        "",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,<p>hi",
        "blob:https://news.example/1",
        "about:blank",
        "pikko://app/settings/",
        "http://news.example/",
        "https://user:secret@news.example/",
        "https://news.example/a b",
        "https://news.example/\n",
        "ftp://news.example/",
    ] {
        assert_eq!(target(url), Err(NOT_A_SITE), "{url:?}");
    }
}

#[test]
fn no_verb_reaches_passwords_or_private() {
    let ids: Vec<&str> = VERBS.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(
        ids,
        [
            "browser.open",
            "browser.download",
            "browser.print",
            "browser.open_in_firefox",
            "browser.undo",
        ]
    );
    for id in ids {
        for word in [
            "password", "sign_in", "private", "right", "site", "fill", "key",
        ] {
            assert!(!id.contains(word), "{id}");
        }
    }
}

#[test]
fn print_always_asks() {
    // A print is a send (it leaves the computer) with no undo: agentd asks.
    let print = VERBS
        .iter()
        .find(|(id, _, _)| *id == "browser.print")
        .unwrap();
    assert_eq!((print.1, print.2), ("send", "none"));
    // Every verb but open has no undo, so each asks first too.
    for (id, risk, undo) in VERBS {
        assert_ne!(*risk, "read", "{id}");
        if *id != "browser.open" {
            assert_eq!(*undo, "none", "{id}");
        }
    }
}

#[test]
fn an_open_s_token_names_its_tab() {
    let t = OpenToken { tab: 3, new: true };
    assert_eq!(OpenToken::parse(&t.to_token()), Some(t));
    assert_eq!(OpenToken::parse(r#"{"tab":0,"new":false}"#), None);
    assert_eq!(OpenToken::parse(r#"{"tab":3,"new":false,"url":"x"}"#), None);
    assert_eq!(OpenToken::parse("nonsense"), None);
}
