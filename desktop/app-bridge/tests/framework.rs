//! The boundary between the apps on the old path and the apps in their own
//! folders, with no GLib: a framework app gets the host's `App` and `Pap`
//! calls and its own namespaces, and nothing else; an old app gets none of a
//! framework app's namespaces. The app host runs every page message through
//! these two functions.

use pikko_app_bridge::framework::{Framed, decode_legacy, route_framework};
use pikko_app_bridge::{AppId, MAX_PAP_MESSAGE_BYTES};
use plutos_app::CallError;
use plutos_app::registry::Entry;
use serde_json::json;

fn msg(call: &str) -> String {
    format!(r#"{{"id":4,"body":{{"call":"{call}"}}}}"#)
}

fn with_args(call: &str, args: &str) -> String {
    format!(r#"{{"id":4,"body":{{"call":"{call}","args":{args}}}}}"#)
}

/// An app shaped as the System monitor's registry entry is.
const PILOT: Entry = Entry {
    id: "org.pikkoos.Monitor",
    name: "System monitor",
    command: "monitor",
    aliases: &[],
    width: 720,
    height: 600,
    targets: false,
    owns: &["monitor"],
    pap: true,
    make: None,
    flags: &[],
    launch: None,
    top_icon: None,
};

#[test]
fn legacy_apps_cant_use_framework_namespaces() {
    let framework = [PILOT];
    for app in [AppId::Files, AppId::Calculator, AppId::Viewer] {
        for raw in [
            msg("monitor_view"),
            with_args(
                "monitor_force_quit",
                r#"{"id":"org.pikkoos.Files.desktop"}"#,
            ),
        ] {
            match decode_legacy(&framework, app, &raw) {
                Err(e @ CallError::NotAllowed(_)) => {
                    assert_eq!(e.words(), "This app can't do that.")
                }
                other => panic!("{app:?} {raw}: {other:?}"),
            }
        }
    }
    // Too large is too large, whatever it names, before anything reads it.
    let padded = with_args(
        "monitor_view",
        &format!(r#"{{"pad":"{}"}}"#, "x".repeat(MAX_PAP_MESSAGE_BYTES)),
    );
    assert_eq!(
        decode_legacy(&framework, AppId::Files, &padded).unwrap_err(),
        CallError::TooLarge
    );
    // A name written with JSON escapes is refused too (the old path decodes
    // no framework call).
    let escaped = r#"{"id":4,"body":{"call":"monitor\u005fview"}}"#;
    assert!(decode_legacy(&framework, AppId::Files, escaped).is_err());
    // Their own calls take the old path as before, and the gate still holds.
    assert!(decode_legacy(&framework, AppId::Calculator, &msg("calc_grouping")).is_ok());
    assert!(decode_legacy(&framework, AppId::Calculator, &msg("app_ready")).is_ok());
    assert!(matches!(
        decode_legacy(&framework, AppId::Files, &msg("calc_grouping")),
        Err(CallError::NotAllowed(_))
    ));
}

#[test]
fn a_namespace_a_framework_app_owns_leaves_the_old_path_at_once() {
    // Were a framework app ever given a namespace the old path still
    // decodes, the old path would stop answering it, not answer it twice.
    let calc = Entry {
        owns: &["calc"],
        ..PILOT
    };
    assert!(decode_legacy(&[], AppId::Calculator, &msg("calc_grouping")).is_ok());
    assert!(matches!(
        decode_legacy(&[calc], AppId::Calculator, &msg("calc_grouping")),
        Err(CallError::NotAllowed(call)) if call == "calc_grouping"
    ));
    // A namespace that only starts the same way is another namespace.
    let cal = Entry {
        owns: &["cal"],
        ..PILOT
    };
    assert!(decode_legacy(&[cal], AppId::Calculator, &msg("calc_grouping")).is_ok());
}

#[test]
fn framework_apps_get_app_and_pap_only() {
    let app = &PILOT;
    let shared =
        |entry: &Entry, raw: &str| matches!(route_framework(entry, raw), Ok(Framed::Shared(_)));
    for raw in [
        msg("app_ready"),
        with_args("app_set_title", r#"{"title":"Busy"}"#),
        with_args("app_save_state", r#"{"state":"{}"}"#),
        msg("app_request_close"),
        with_args("pap_open", r#"{"token":"a1"}"#),
        msg("pap_close"),
    ] {
        assert!(shared(app, &raw), "{raw}");
    }
    // Its own namespace goes to it, as `{"call", "args"}`.
    match route_framework(app, &msg("monitor_view")) {
        Ok(Framed::Own { id, ns, body }) => {
            assert_eq!((id, ns), (4, "monitor"));
            assert_eq!(body, json!({ "call": "monitor_view" }));
        }
        other => panic!("{other:?}"),
    }
    // Nothing of the old path's: no other app's calls, no assistant, no Office.
    for raw in [
        msg("notes_list"),
        with_args("agent_ask", r#"{"text":"hi"}"#),
        msg("calc_grouping"),
        with_args("office_dirty", r#"{"count":1}"#),
        msg("viewer_info"),
    ] {
        assert!(
            matches!(route_framework(app, &raw), Err(CallError::NotAllowed(_))),
            "{raw}"
        );
    }
    // The host's calls are decoded strictly, and a tab is Office's alone.
    for raw in [
        msg("app_set_title"),
        msg("app_bogus"),
        r#"{"id":4,"body":{"call":"app_ready"},"tab":0}"#.to_owned(),
        r#"{"id":4,"body":{"call":"monitor_view"},"tab":0}"#.to_owned(),
    ] {
        assert!(
            matches!(route_framework(app, &raw), Err(CallError::Malformed(_))),
            "{raw}"
        );
    }
    // An app without PAP rights gets no PAP call; its others still pass.
    let no_pap = Entry {
        pap: false,
        ..PILOT
    };
    assert!(matches!(
        route_framework(&no_pap, &with_args("pap_open", r#"{"token":"a1"}"#)),
        Err(CallError::NotAllowed(_))
    ));
    assert!(shared(&no_pap, &msg("app_ready")));
}

#[test]
fn max_call_bytes_is_the_bridges() {
    assert_eq!(
        plutos_app::MAX_CALL_BYTES,
        pikko_app_bridge::MAX_MESSAGE_BYTES
    );
}
