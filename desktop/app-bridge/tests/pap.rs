//! PAP on the app bridge: the frames and invoke results a page may send its
//! host, and the events the host sends back. A page is untrusted: every frame
//! is size-capped before parsing, decodes with unknown fields rejected, and is
//! held to PAP's limits (2,000 nodes a frame, 4 KB strings, ids below 2^48).

use std::collections::BTreeMap;

use pikko_app_bridge::{
    AppCall, AppError, AppId, AppNs, MAX_MESSAGE_BYTES, MAX_PAGE_ID, MAX_PAP_MESSAGE_BYTES,
    PapHostEvent, PapInvokeStatus, PapPageFrame, PapPageInvoke, PapPageNode, PapPageResult,
    PapParam, PapRole, allowed, decode, decode_pap_frame, pap_invoke_event, pap_observed_event,
    pap_resync_event,
};
use serde_json::{Value, json};
use ts_rs::{Config, TS};

const ALL_APPS: [AppId; 18] = [
    AppId::Calculator,
    AppId::Notes,
    AppId::Files,
    AppId::Viewer,
    AppId::Convert,
    AppId::HwCheck,
    AppId::Store,
    AppId::Docs,
    AppId::Sheets,
    AppId::Slides,
    AppId::Photos,
    AppId::Music,
    AppId::MadeApp,
    AppId::Camera,
    AppId::Settings,
    AppId::Office,
    AppId::Browser,
    AppId::Clock,
];

fn envelope(call: &str, args: Value) -> String {
    json!({"id": 3, "body": {"call": call, "args": args}}).to_string()
}

/// A call that takes nothing (its canonical form has no `args`).
fn bare(call: &str) -> String {
    json!({"id": 3, "body": {"call": call}}).to_string()
}

fn frame(f: Value) -> String {
    envelope("pap_frame", json!({ "frame": f }))
}

fn snapshot(nodes: Value) -> Value {
    json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": nodes, "more": false})
}

fn malformed(app: AppId, raw: &str) -> bool {
    matches!(decode(app, raw), Err(AppError::Malformed(_)))
}

#[test]
fn pap_frame_decodes_and_rejects_unknown_fields() {
    let raw = frame(json!({
        "kind": "snapshot", "seq": 1, "root": 1, "more": false, "focus": 2,
        "nodes": [
            {"id": 1, "role": "Window", "name": "Notes", "children": [2, 3]},
            {"id": 2, "key": "save", "role": "Button", "name": "Save", "states": 1,
             "bounds": {"x": -4, "y": 0, "w": 80, "h": 24}, "actions": [1, 100]},
            {"id": 3, "role": "Slider", "value": {"number": 0.5},
             "relations": [{"kind": "labelled_by", "targets": [2]}],
             "text": {"caret": 1, "lineStarts": [0]}, "rowCount": 5},
        ],
        "actions": [{"index": 100, "id": "notes.new", "label": "New note",
                     "params": [{"name": "kind", "kind": "one_of", "choices": ["a", "b"]}],
                     "risk": "change", "undo": "app", "shortcut": "Ctrl+N"}],
        "documents": ["tok-1"],
    }));
    let env = decode(AppId::Notes, &raw).unwrap();
    assert_eq!(env.body.namespace(), AppNs::Pap);
    let AppCall::PapFrame {
        frame: PapPageFrame::Snapshot(s),
    } = &env.body
    else {
        panic!("{:?}", env.body)
    };
    assert_eq!((s.seq, s.root, s.focus, s.more), (1, 1, Some(2), false));
    assert_eq!(s.nodes[1].key.as_deref(), Some("save"));
    assert_eq!(s.nodes[1].role, Some(PapRole::Button));
    assert_eq!(s.nodes[1].name.as_deref(), Some("Save"));
    assert_eq!(s.nodes[1].bounds.as_ref().map(|b| b.x), Some(-4));
    assert_eq!(s.nodes[2].value.as_ref().and_then(|v| v.number), Some(0.5));
    assert_eq!(s.actions.as_ref().unwrap()[0].id, "notes.new");

    // A whole number in a float field is what JSON.stringify sends.
    let whole = frame(snapshot(json!([{"id": 1, "value": {"number": 2}}])));
    assert!(decode(AppId::Notes, &whole).is_ok());

    // The other kinds a page sends.
    for f in [
        json!({"kind": "diff", "seq": 2, "upserts": [{"id": 2, "states": 0, "name": ""}], "removed": [3], "more": false}),
        json!({"kind": "diff", "seq": 2, "upserts": [], "removed": [], "focus": 0, "more": true}),
        json!({"kind": "text_delta", "seq": 3, "node": 2, "start": 0, "deleteLen": 1, "insert": "தமிழ்"}),
        json!({"kind": "settle", "seq": 4, "busy": true}),
        json!({"kind": "activated", "seq": 5, "node": 2, "byUser": false}),
    ] {
        assert!(decode(AppId::Notes, &frame(f.clone())).is_ok(), "{f}");
    }

    // Unknown fields, at every level, and unknown kinds and roles.
    for f in [
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false, "extra": 1}),
        snapshot(json!([{"id": 1, "valueText": "x"}])),
        snapshot(json!([{"id": 1, "value": {"text": "a", "bold": true}}])),
        snapshot(json!([{"id": 1, "bounds": {"x": 0, "y": 0, "w": 1, "h": 1, "z": 0}}])),
        snapshot(json!([{"id": 1, "relations": [{"kind": "owns", "targets": [1]}]}])),
        snapshot(json!([{"id": 1, "text": {"caret": 0, "anchor": 0}}])),
        snapshot(json!([{"id": 1, "role": "Sparkline"}])),
        // The helper's merged root, never a page's.
        snapshot(json!([{"id": 1, "role": "Desktop"}])),
        json!({"kind": "hello", "seq": 1, "features": []}),
        json!({"kind": "invoke_result", "seq": 1, "requestId": 1}),
        json!({"kind": "settle", "seq": 1, "busy": true, "who": "me"}),
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false,
               "actions": [{"index": 100, "id": "a.b", "label": "x", "params": [], "risk": "read", "undo": "none", "run": "rm"}]}),
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false,
               "actions": [{"index": 100, "id": "a.b", "label": "x", "params": [{"name": "p", "kind": "path"}], "risk": "read", "undo": "none"}]}),
    ] {
        assert!(malformed(AppId::Notes, &frame(f.clone())), "{f}");
    }
    // A frame's call takes exactly `frame`.
    let extra = envelope(
        "pap_frame",
        json!({"frame": json!({"kind": "settle", "seq": 1, "busy": false}), "tab": 1}),
    );
    assert!(malformed(AppId::Notes, &extra));
}

#[test]
fn oversized_pap_frame_is_refused() {
    assert_eq!(MAX_PAP_MESSAGE_BYTES, 64 * 1024 + 4 * 1024);
    let delta = |len: usize| {
        let base = frame(
            json!({"kind": "text_delta", "seq": 2, "node": 1, "start": 0, "deleteLen": 0, "insert": ""}),
        );
        let insert = "a".repeat(len - base.len());
        let raw = frame(
            json!({"kind": "text_delta", "seq": 2, "node": 1, "start": 0, "deleteLen": 0, "insert": insert}),
        );
        assert_eq!(raw.len(), len);
        raw
    };
    // A full 64 KiB part with its envelope is over the usual message cap,
    // and still decodes.
    let full = delta(MAX_MESSAGE_BYTES + 1024);
    assert!(decode(AppId::Notes, &full).is_ok());
    assert!(decode(AppId::Notes, &delta(MAX_PAP_MESSAGE_BYTES)).is_ok());
    // One byte more is refused before parsing.
    assert_eq!(
        decode(AppId::Notes, &delta(MAX_PAP_MESSAGE_BYTES + 1)),
        Err(AppError::TooLarge)
    );
    // Not even a made app may send more.
    assert_eq!(
        decode(AppId::MadeApp, &delta(MAX_PAP_MESSAGE_BYTES + 1)),
        Err(AppError::TooLarge)
    );
    // Only a PAP frame may go over the usual cap: a title of the same size
    // may not.
    let title = envelope(
        "app_set_title",
        json!({"title": "a".repeat(MAX_MESSAGE_BYTES + 10)}),
    );
    assert_eq!(decode(AppId::Notes, &title), Err(AppError::TooLarge));
    let result = envelope(
        "pap_result",
        json!({"result": {"requestId": 1, "status": "done", "resultSeq": 0,
                          "message": "a".repeat(MAX_MESSAGE_BYTES)}}),
    );
    assert_eq!(decode(AppId::Notes, &result), Err(AppError::TooLarge));
}

#[test]
fn pap_frame_over_2000_nodes_is_refused() {
    let nodes = |n: u64| -> Value { (1..=n).map(|id| json!({"id": id})).collect() };
    assert!(decode(AppId::Notes, &frame(snapshot(nodes(2_000)))).is_ok());
    assert!(malformed(AppId::Notes, &frame(snapshot(nodes(2_001)))));
    let diff = |n: u64| {
        frame(json!({"kind": "diff", "seq": 2, "upserts": nodes(n), "removed": [], "more": true}))
    };
    assert!(decode(AppId::Notes, &diff(2_000)).is_ok());
    assert!(malformed(AppId::Notes, &diff(2_001)));
}

#[test]
fn only_built_in_apps_may_send_pap() {
    let raw = frame(json!({"kind": "settle", "seq": 1, "busy": false}));
    for a in ALL_APPS {
        // A made app is untrusted code: it gets PAP rights with stage 3's.
        let no_tree = matches!(a, AppId::HwCheck | AppId::Convert | AppId::MadeApp);
        assert_eq!(allowed(a, AppNs::Pap), !no_tree, "{a:?}");
        if no_tree {
            assert_eq!(decode(a, &raw), Err(AppError::NotAllowed(AppNs::Pap)));
            assert_eq!(
                decode(a, &envelope("pap_open", json!({"token": "a1"}))),
                Err(AppError::NotAllowed(AppNs::Pap))
            );
        } else {
            assert!(decode(a, &raw).is_ok(), "{a:?}");
        }
    }
}

#[test]
fn ids_strings_and_values_are_bounded() {
    let too_big = MAX_PAGE_ID + 1;
    assert_eq!(MAX_PAGE_ID, (1 << 48) - 1);
    let long = "a".repeat(4_097);
    for f in [
        snapshot(json!([{"id": 0}])),
        snapshot(json!([{"id": too_big}])),
        snapshot(json!([{"id": 1, "children": [too_big]}])),
        snapshot(json!([{"id": 1, "relations": [{"kind": "controls", "targets": [0]}]}])),
        json!({"kind": "snapshot", "seq": 1, "root": too_big, "nodes": [], "more": false}),
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false, "focus": too_big}),
        json!({"kind": "snapshot", "seq": 0, "root": 1, "nodes": [], "more": false}),
        json!({"kind": "diff", "seq": 2, "upserts": [], "removed": [too_big], "more": false}),
        json!({"kind": "text_delta", "seq": 2, "node": 0, "start": 0, "deleteLen": 0, "insert": "a"}),
        json!({"kind": "activated", "seq": 2, "node": too_big, "byUser": true}),
        snapshot(json!([{"id": 1, "name": long}])),
        snapshot(json!([{"id": 1, "key": long}])),
        snapshot(json!([{"id": 1, "description": long}])),
        snapshot(json!([{"id": 1, "roleRaw": long}])),
        snapshot(json!([{"id": 1, "value": {"text": "a", "number": 1}}])),
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false, "documents": [long]}),
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false,
               "actions": [{"index": 100, "id": "a.b", "label": long, "params": [], "risk": "read", "undo": "none"}]}),
        json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": [], "more": false,
               "actions": [{"index": 0, "id": "a.b", "label": "x", "params": [], "risk": "read", "undo": "none"}]}),
    ] {
        assert!(malformed(AppId::Notes, &frame(f.clone())), "{f}");
    }
    // A value of exactly 4,096 bytes is fine (the string table's limit).
    let edge = "é".repeat(2_048);
    assert!(
        decode(
            AppId::Notes,
            &frame(snapshot(json!([{"id": 1, "name": edge}])))
        )
        .is_ok()
    );
}

#[test]
fn pap_result_decodes_and_is_bounded() {
    let raw = envelope(
        "pap_result",
        json!({"result": {"requestId": 7, "status": "refused", "resultSeq": 0, "message": "late"}}),
    );
    let env = decode(AppId::Notes, &raw).unwrap();
    assert_eq!(
        env.body,
        AppCall::PapResult {
            result: PapPageResult {
                request_id: 7,
                status: PapInvokeStatus::Refused,
                result_seq: 0,
                undo_token: None,
                message: Some("late".into()),
            }
        }
    );
    // A long undo token or message is the host's to answer (FAILED, or cut
    // short), never a refusal of the call: the helper would wait for a
    // result that never comes.
    for r in [
        json!({"requestId": 7, "status": "done", "resultSeq": 3, "undoToken": "t".repeat(4_097)}),
        json!({"requestId": 7, "status": "failed", "resultSeq": 0, "message": "m".repeat(2_049)}),
    ] {
        let raw = envelope("pap_result", json!({ "result": r }));
        assert!(decode(AppId::Notes, &raw).is_ok(), "{r}");
    }
    for r in [
        json!({"requestId": 7, "status": "maybe", "resultSeq": 0}),
        json!({"requestId": 7, "status": "done", "resultSeq": 0, "extra": 1}),
        json!({"requestId": (1u64 << 53), "status": "done", "resultSeq": 0}),
    ] {
        assert!(
            malformed(
                AppId::Notes,
                &envelope("pap_result", json!({ "result": r }))
            ),
            "{r}"
        );
    }
    // Open takes the page's token, and close nothing.
    assert_eq!(
        decode(AppId::Notes, &envelope("pap_open", json!({"token": "a1"})))
            .unwrap()
            .body,
        AppCall::PapOpen { token: "a1".into() }
    );
    assert!(malformed(AppId::Notes, &bare("pap_open")));
    assert_eq!(
        decode(AppId::Office, &bare("pap_close"))
            .unwrap()
            .body
            .namespace(),
        AppNs::Pap
    );
}

#[test]
fn invoke_event_carries_the_deadline_as_a_decimal_string() {
    let inv = PapPageInvoke {
        request_id: 9,
        node: Some(5),
        action: 3,
        params: BTreeMap::from([
            ("text".to_owned(), PapParam::Text("hi".into())),
            ("dy".to_owned(), PapParam::Number(-2.5)),
            ("all".to_owned(), PapParam::Flag(true)),
        ]),
        change_id: None,
        deadline_unix_ms: u64::MAX,
    };
    let ev: Value = serde_json::from_str(&pap_invoke_event(&inv)).unwrap();
    assert_eq!(
        ev,
        json!({"event": "pap_invoke", "data": {
            "requestId": 9, "node": 5, "action": 3,
            "params": {"all": true, "dy": -2.5, "text": "hi"},
            "deadlineUnixMs": "18446744073709551615"
        }})
    );
    // It reads back exactly: no precision is lost on the way.
    let back: PapHostEvent = serde_json::from_value(ev).unwrap();
    assert_eq!(back, PapHostEvent::PapInvoke(inv));
    for bad in ["", "-1", "1e3", " 5", "18446744073709551616", "0x10"] {
        let v = json!({"requestId": 1, "action": 1, "params": {}, "deadlineUnixMs": bad});
        assert!(serde_json::from_value::<PapPageInvoke>(v).is_err(), "{bad}");
    }
    let observed: Value = serde_json::from_str(&pap_observed_event(true)).unwrap();
    assert_eq!(
        observed,
        json!({"event": "pap_observed", "data": {"on": true}})
    );
    // The host asks a page for a fresh snapshot (a change it never finished).
    let resync: Value = serde_json::from_str(&pap_resync_event()).unwrap();
    assert_eq!(resync, json!({"event": "pap_resync"}));
    let back: PapHostEvent = serde_json::from_value(resync).unwrap();
    assert_eq!(back, PapHostEvent::PapResync);
}

#[test]
fn roles_are_the_proto_numbers() {
    let mut seen = 0;
    for role in PapRole::ALL {
        let name = serde_json::to_value(role).unwrap();
        let name = name.as_str().unwrap();
        let mut snake = String::new();
        for (i, c) in name.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                snake.push('_');
            }
            snake.push(c.to_ascii_uppercase());
        }
        let pb = pap_schema::pb::Role::from_str_name(&format!("ROLE_{snake}"))
            .unwrap_or_else(|| panic!("{name} is not a proto role"));
        assert_eq!(role.number(), pb as i32, "{name}");
        seen += 1;
    }
    // Every proto role has its twin.
    let proto = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../core/pap-schema/proto/pap-v1.proto"),
    )
    .unwrap();
    let start = proto.find("enum Role {").unwrap();
    let block = &proto[start..start + proto[start..].find("\n}").unwrap()];
    let in_proto = block
        .lines()
        .filter(|l| l.trim_start().starts_with("ROLE_"))
        .count();
    assert_eq!(seen, in_proto);
}

#[test]
fn ids_are_numbers_and_the_deadline_a_string_in_typescript() {
    let cfg = Config::new();
    let node = PapPageNode::inline(&cfg);
    assert!(node.contains("id: number"), "{node}");
    let inv = PapPageInvoke::inline(&cfg);
    assert!(inv.contains("deadlineUnixMs: string"), "{inv}");
    assert!(inv.contains("requestId: number"), "{inv}");
    assert!(
        inv.contains("params: Record<string, string | number | boolean>"),
        "{inv}"
    );
    for t in [
        node,
        inv,
        PapPageFrame::inline(&cfg),
        PapPageResult::inline(&cfg),
    ] {
        assert!(!t.contains("bigint"), "{t}");
    }
}

/// A shell surface's frame (`pikko_bridge::Call::PapFrame` carries it as
/// JSON) is held to exactly the rules an app's is: its canonical shape with
/// unknown fields refused, a whole number in a float field, and PAP's limits.
#[test]
fn shell_frames_are_held_to_the_apps_rules() {
    let ok = json!({
        "kind": "snapshot", "seq": 1, "root": 1, "more": false,
        "nodes": [{"id": 1, "role": "Pane", "name": "Dock", "children": [2],
                   "bounds": {"x": 0, "y": 804, "w": 1440, "h": 96}},
                  {"id": 2, "role": "Slider", "value": {"number": 2}}],
    });
    let Ok(PapPageFrame::Snapshot(s)) = decode_pap_frame(&ok) else {
        panic!("{ok}")
    };
    assert_eq!((s.seq, s.root, s.nodes.len()), (1, 1, 2));
    assert_eq!(s.nodes[1].value.as_ref().and_then(|v| v.number), Some(2.0));
    let nodes = |n: u64| -> Value { (1..=n).map(|id| json!({"id": id})).collect() };
    assert!(decode_pap_frame(&snapshot(nodes(2_000))).is_ok());
    for bad in [
        snapshot(nodes(2_001)),
        snapshot(json!([{"id": 0}])),
        snapshot(json!([{"id": MAX_PAGE_ID + 1}])),
        snapshot(json!([{"id": 1, "valueText": "x"}])),
        snapshot(json!([{"id": 1, "role": "Desktop"}])),
        snapshot(json!([{"id": 1, "name": "a".repeat(4_097)}])),
        // Not the canonical form: an array for a node, a null where a key is
        // left out, a string for a number.
        snapshot(json!([[1, "Button"]])),
        snapshot(json!([{"id": 1, "key": null}])),
        json!({"kind": "settle", "seq": "1", "busy": false}),
        json!({"kind": "settle", "seq": 0, "busy": false}),
        json!({"kind": "invoke_result", "seq": 1, "requestId": 1}),
        json!("snapshot"),
    ] {
        assert!(
            matches!(decode_pap_frame(&bad), Err(AppError::Malformed(_))),
            "{bad}"
        );
    }
}
