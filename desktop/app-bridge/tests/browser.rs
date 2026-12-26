//! Plutos Browser's chrome calls (Tasks 45c and 45d): only the browser may
//! make them, each in its exact shape, with an address bar's worth of text,
//! and each is bounded.

use pikko_app_bridge::{
    AppCall, AppError, AppId, AppNs, BookmarkOp, DownloadOp, MAX_BROWSER_INPUT_BYTES, MenuItem,
    TabOp, allowed, decode,
};
use serde_json::{Value, json};

fn envelope(call: &str, args: Option<Value>) -> String {
    match args {
        Some(args) => json!({"id": 7, "body": {"call": call, "args": args}}).to_string(),
        None => json!({"id": 7, "body": {"call": call}}).to_string(),
    }
}

#[test]
fn tab_calls_decode_for_the_browser() {
    let cases = [
        (json!({"op": "new"}), TabOp::New),
        (json!({"op": "close", "id": 3}), TabOp::Close { id: 3 }),
        (json!({"op": "switch", "id": 4}), TabOp::Switch { id: 4 }),
        (
            json!({"op": "move", "id": 4, "to": 0}),
            TabOp::Move { id: 4, to: 0 },
        ),
        (json!({"op": "reopen"}), TabOp::Reopen),
    ];
    for (op, want) in cases {
        let env = decode(
            AppId::Browser,
            &envelope("browser_tab", Some(json!({"op": op}))),
        )
        .unwrap();
        assert_eq!(env.body, AppCall::BrowserTab { op: want });
    }
    let env = decode(
        AppId::Browser,
        &envelope("browser_suggest", Some(json!({"text": "plu"}))),
    )
    .unwrap();
    assert_eq!(env.body, AppCall::BrowserSuggest { text: "plu".into() });
    let env = decode(
        AppId::Browser,
        &envelope("browser_resend", Some(json!({"send": false}))),
    )
    .unwrap();
    assert_eq!(env.body, AppCall::BrowserResend { send: false });
    let env = decode(AppId::Browser, &envelope("browser_restart", None)).unwrap();
    assert_eq!(env.body, AppCall::BrowserRestart);
    let env = decode(AppId::Browser, &envelope("browser_start", None)).unwrap();
    assert_eq!(env.body, AppCall::BrowserStart);
    let env = decode(
        AppId::Browser,
        &envelope("browser_first_run", Some(json!({"engine": "duckduckgo"}))),
    )
    .unwrap();
    assert_eq!(
        env.body,
        AppCall::BrowserFirstRun {
            engine: "duckduckgo".into()
        }
    );
}

#[test]
fn only_the_browser_may_make_them() {
    assert!(allowed(AppId::Browser, AppNs::Browser));
    assert!(!allowed(AppId::Browser, AppNs::Files));
    assert!(!allowed(AppId::Browser, AppNs::Agent));
    for a in [
        AppId::Notes,
        AppId::Files,
        AppId::Camera,
        AppId::Settings,
        AppId::MadeApp,
        AppId::Office,
    ] {
        assert!(!allowed(a, AppNs::Browser), "{a:?}");
        assert_eq!(
            decode(a, &envelope("browser_restart", None)),
            Err(AppError::NotAllowed(AppNs::Browser))
        );
    }
    assert_eq!(AppId::Browser.app_id(), "org.pikkoos.Browser");
}

#[test]
fn odd_shapes_and_long_text_are_refused() {
    let malformed =
        |raw: String| matches!(decode(AppId::Browser, &raw), Err(AppError::Malformed(_)));
    assert!(malformed(envelope(
        "browser_tab",
        Some(json!({"op": {"op": "close"}}))
    )));
    assert!(malformed(envelope(
        "browser_tab",
        Some(json!({"op": {"op": "close", "id": 1, "url": "x"}}))
    )));
    assert!(malformed(envelope(
        "browser_tab",
        Some(json!({"op": {"op": "open"}}))
    )));
    assert!(malformed(envelope(
        "browser_tab",
        Some(json!({"op": {"op": "switch", "id": -1}}))
    )));
    let long = "a".repeat(MAX_BROWSER_INPUT_BYTES + 1);
    assert!(malformed(envelope(
        "browser_suggest",
        Some(json!({"text": long}))
    )));
    assert!(malformed(envelope(
        "browser_navigate",
        Some(json!({"input": long}))
    )));
    let fits = "a".repeat(MAX_BROWSER_INPUT_BYTES);
    assert!(
        decode(
            AppId::Browser,
            &envelope("browser_suggest", Some(json!({"text": fits})))
        )
        .is_ok()
    );
    for engine in ["", "Duck", "../x", "duck duck", &"a".repeat(33)] {
        assert!(
            malformed(envelope(
                "browser_first_run",
                Some(json!({"engine": engine}))
            )),
            "{engine:?}"
        );
    }
}

// ---- Task 45d ----

fn env(call: &str, args: serde_json::Value) -> String {
    json!({"id": 7, "body": {"call": call, "args": args}}).to_string()
}

#[test]
fn browser_calls_are_the_browsers_only() {
    assert_eq!(AppId::Browser.app_id(), "org.pikkoos.Browser");
    assert!(allowed(AppId::Browser, AppNs::Browser));
    assert!(allowed(AppId::Browser, AppNs::App));
    assert!(!allowed(AppId::Browser, AppNs::Agent));
    assert!(!allowed(AppId::Browser, AppNs::Files));
    for app in [
        AppId::Notes,
        AppId::Files,
        AppId::Camera,
        AppId::MadeApp,
        AppId::Office,
    ] {
        assert!(!allowed(app, AppNs::Browser), "{app:?}");
    }
    let menu = env("browser_menu", json!({"item": "show"}));
    assert!(decode(AppId::MadeApp, &menu).is_err());
    let ok = decode(AppId::Browser, &menu).unwrap();
    assert_eq!(
        ok.body,
        AppCall::BrowserMenu {
            item: MenuItem::Show
        }
    );
}

#[test]
fn browser_calls_decode_and_are_bounded() {
    let b = decode(
        AppId::Browser,
        &env(
            "browser_bookmark",
            json!({"op": {"kind": "remove", "id": 4}}),
        ),
    )
    .unwrap();
    assert_eq!(
        b.body,
        AppCall::BrowserBookmark {
            op: BookmarkOp::Remove { id: 4 }
        }
    );
    let t = decode(
        AppId::Browser,
        &env("browser_bookmark", json!({"op": {"kind": "toggle"}})),
    )
    .unwrap();
    assert_eq!(
        t.body,
        AppCall::BrowserBookmark {
            op: BookmarkOp::Toggle
        }
    );
    let d = decode(
        AppId::Browser,
        &env("browser_downloads", json!({"op": {"kind": "clear"}})),
    )
    .unwrap();
    assert_eq!(
        d.body,
        AppCall::BrowserDownloads {
            op: DownloadOp::Clear
        }
    );
    // A download is named by its id; there is no way to name a path.
    assert!(
        decode(
            AppId::Browser,
            &env(
                "browser_downloads",
                json!({"op": {"kind": "open", "id": 1, "path": "/etc"}})
            )
        )
        .is_err()
    );

    let f = decode(
        AppId::Browser,
        &env("browser_find", json!({"text": "apple", "backwards": false})),
    )
    .unwrap();
    assert_eq!(
        f.body,
        AppCall::BrowserFind {
            text: "apple".into(),
            backwards: false
        }
    );
    assert!(
        decode(
            AppId::Browser,
            &env(
                "browser_find",
                json!({"text": "a".repeat(501), "backwards": false})
            )
        )
        .is_err()
    );

    let z = decode(AppId::Browser, &env("browser_zoom", json!({"level": 1.25}))).unwrap();
    assert_eq!(z.body, AppCall::BrowserZoom { level: 1.25 });
    assert!(
        decode(
            AppId::Browser,
            &env("browser_zoom", json!({"level": "big"}))
        )
        .is_err()
    );

    let p = decode(
        AppId::Browser,
        &env(
            "browser_permission",
            json!({"allow": true, "remember": false}),
        ),
    )
    .unwrap();
    assert_eq!(
        p.body,
        AppCall::BrowserPermission {
            allow: true,
            remember: false
        }
    );
    // The page can't name the site it answers for: the browser knows which one asked.
    assert!(
        decode(
            AppId::Browser,
            &env(
                "browser_permission",
                json!({"allow": true, "remember": true, "site": "https://a.example"})
            )
        )
        .is_err()
    );
}
