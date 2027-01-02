//! The page contract and its encoder, as every host of pages uses them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pap_page::{
    MAX_PAP_REQUEST_ID, OnePage, PageError, PapActivatedFrame, PapDiffFrame, PapHostEvent,
    PapInvokeStatus, PapPageFrame, PapPageInvoke, PapPageNode, PapPageResult, PapParam,
    PapParamKind, PapRect, PapRelationJson, PapRelationKind, PapRisk, PapRole, PapSettleFrame,
    PapSnapshotFrame, PapTextDeltaFrame, PapTextInfoJson, PapUndoKind, PapValueJson, ParamSpecView,
    Secrecy, VerbDescriptorView, check_result, cut_diff, decode_frame, diff_parts, drop_secrets,
    held_cost, node_pb, status,
};
use pap_schema::{StringTable, pb, states};
use prost::Message;
use serde_json::{Value, json};
use ts_rs::{Config, TS};

fn frames_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames")
}

fn snapshot(nodes: Value) -> Value {
    json!({"kind": "snapshot", "seq": 1, "root": 1, "nodes": nodes, "more": false})
}

// ---- the generated TypeScript ----------------------------------------------

/// Every file the contract generates, as committed.
const GENERATED: [&str; 23] = [
    "PapActivatedFrame.ts",
    "PapDiffFrame.ts",
    "PapHostEvent.ts",
    "PapInvokeStatus.ts",
    "PapPageFrame.ts",
    "PapPageInvoke.ts",
    "PapPageNode.ts",
    "PapPageResult.ts",
    "PapParam.ts",
    "PapParamKind.ts",
    "PapRect.ts",
    "PapRelationJson.ts",
    "PapRelationKind.ts",
    "PapRisk.ts",
    "PapRole.ts",
    "PapSettleFrame.ts",
    "PapSnapshotFrame.ts",
    "PapTextDeltaFrame.ts",
    "PapTextInfoJson.ts",
    "PapUndoKind.ts",
    "PapValueJson.ts",
    "ParamSpecView.ts",
    "VerbDescriptorView.ts",
];

/// `text` with its `import` lines in order: ts-rs writes a file's imports in
/// a different order from run to run.
fn imports_sorted(text: &str) -> String {
    let (mut imports, rest): (Vec<&str>, Vec<&str>) =
        text.lines().partition(|l| l.starts_with("import "));
    imports.sort_unstable();
    imports.extend(rest);
    imports.join("\n")
}

/// The TypeScript the contract generates is the committed
/// `desktop/ui/src/gen/apps/` byte for byte (imports in any order), and the
/// same files: the page side didn't change when the types moved here.
#[test]
fn generated_types_are_byte_identical() {
    // `export_to` is "../../../desktop/ui/src/gen/apps/" from the export
    // base, so a base at `<tmp>/desktop/a/bindings` writes the files to
    // `<tmp>/desktop/ui/src/gen/apps`.
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pap_page_generated");
    let _ = std::fs::remove_dir_all(&tmp);
    let cfg = Config::new().with_out_dir(tmp.join("desktop/a/bindings"));
    PapActivatedFrame::export_all(&cfg).unwrap();
    PapDiffFrame::export_all(&cfg).unwrap();
    PapHostEvent::export_all(&cfg).unwrap();
    PapInvokeStatus::export_all(&cfg).unwrap();
    PapPageFrame::export_all(&cfg).unwrap();
    PapPageInvoke::export_all(&cfg).unwrap();
    PapPageNode::export_all(&cfg).unwrap();
    PapPageResult::export_all(&cfg).unwrap();
    PapParam::export_all(&cfg).unwrap();
    PapParamKind::export_all(&cfg).unwrap();
    PapRect::export_all(&cfg).unwrap();
    PapRelationJson::export_all(&cfg).unwrap();
    PapRelationKind::export_all(&cfg).unwrap();
    PapRisk::export_all(&cfg).unwrap();
    PapRole::export_all(&cfg).unwrap();
    PapSettleFrame::export_all(&cfg).unwrap();
    PapSnapshotFrame::export_all(&cfg).unwrap();
    PapTextDeltaFrame::export_all(&cfg).unwrap();
    PapTextInfoJson::export_all(&cfg).unwrap();
    PapUndoKind::export_all(&cfg).unwrap();
    PapValueJson::export_all(&cfg).unwrap();
    ParamSpecView::export_all(&cfg).unwrap();
    VerbDescriptorView::export_all(&cfg).unwrap();

    let fresh_dir = tmp.join("desktop/ui/src/gen/apps");
    let mut made: Vec<String> = std::fs::read_dir(&fresh_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    made.sort();
    assert_eq!(made, GENERATED, "the files the contract generates");
    // Nothing went anywhere else.
    let mut everything: Vec<PathBuf> = Vec::new();
    let mut dirs = vec![tmp.clone()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                everything.push(p);
            }
        }
    }
    assert_eq!(everything.len(), GENERATED.len(), "{everything:?}");

    let committed = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/ui/src/gen/apps");
    for name in GENERATED {
        let fresh = std::fs::read_to_string(fresh_dir.join(name)).unwrap();
        let done = std::fs::read_to_string(committed.join(name)).unwrap();
        assert_eq!(
            imports_sorted(&fresh),
            imports_sorted(&done),
            "desktop/ui/src/gen/apps/{name} differs: the generated TypeScript changed"
        );
        assert_eq!(fresh.len(), done.len(), "{name}");
    }
}

// ---- frames recorded before the move ----------------------------------------

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(2 * bytes.len());
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// One page frame as protobuf bodies, as `pikko-web-host`'s test of the
/// same name makes them (its `one_page_body`), with this crate's encoder.
fn one_page_body(
    f: &PapPageFrame,
    strings: &mut StringTable,
    secrecy: &mut BTreeMap<u64, Secrecy>,
) -> Result<Vec<String>, String> {
    use pap_page::{Space, action_pb};
    let space = OnePage;
    let mut out = Vec::new();
    match f {
        PapPageFrame::Snapshot(s) => {
            let nodes = s
                .nodes
                .iter()
                .map(|n| node_pb(n, &space, strings))
                .collect::<Result<Vec<_>, _>>()?;
            for u in &nodes {
                secrecy.insert(u.id, Secrecy::default().after(u));
            }
            let actions = s
                .actions
                .iter()
                .flatten()
                .map(|a| action_pb(a, &space, strings))
                .collect::<Result<Vec<_>, _>>()?;
            let body = pb::Snapshot {
                root: space.node(s.root)?,
                nodes,
                focus: s.focus.map(|f| space.focus(f)).transpose()?,
                new_strings: strings.take_new(),
                actions,
                more: s.more,
                documents: Vec::new(),
            };
            out.push(format!("snapshot {}", hex(&body.encode_to_vec())));
        }
        PapPageFrame::Diff(d) => {
            out.push(format!("cost {}", held_cost(d)));
            let mut parts = diff_parts(d, &space, strings)?;
            for u in &mut parts.upserts {
                let before = secrecy.get(&u.id).copied();
                secrecy.insert(u.id, drop_secrets(u, before));
            }
            let focus = d.focus.map(|f| space.focus(f)).transpose()?;
            let cut = cut_diff(
                parts.upserts,
                parts.removed,
                focus,
                parts.actions,
                strings.take_new(),
            )?;
            for c in cut {
                out.push(format!("diff {}", hex(&c.encode_to_vec())));
            }
        }
        _ => {}
    }
    Ok(out)
}

/// What one page's frames become is byte for byte what `pikko-web-host`
/// made of them before the encoder moved here (recorded from it with
/// `PAP_RECORD=1`, `tests/frames/one-page-bodies.txt`).
#[test]
fn page_frame_encodes_as_before() {
    let text = std::fs::read_to_string(frames_dir().join("pages.json")).unwrap();
    let pages: Vec<Value> = serde_json::from_str(&text).unwrap();
    let mut strings = StringTable::default();
    let mut secrecy = BTreeMap::new();
    let mut got = Vec::new();
    for p in &pages {
        let f = decode_frame(p).unwrap_or_else(|e| panic!("{e}: {p}"));
        match one_page_body(&f, &mut strings, &mut secrecy) {
            Ok(lines) => got.extend(lines),
            Err(e) => got.push(format!("error {e}")),
        }
    }
    for s in [
        PapInvokeStatus::Done,
        PapInvokeStatus::Refused,
        PapInvokeStatus::Failed,
    ] {
        got.push(format!("status {}", status(s) as i32));
    }
    let want = std::fs::read_to_string(frames_dir().join("one-page-bodies.txt")).unwrap();
    let want: Vec<&str> = want.lines().collect();
    assert_eq!(got.len(), want.len(), "{got:#?}");
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        assert_eq!(got, want, "line {}", i + 1);
    }
}

// ---- what a page may send ---------------------------------------------------

/// Every frame kind, and an invoke result, with a field the contract doesn't
/// have: refused, whatever the field and wherever it is.
#[test]
fn unknown_field_is_refused() {
    let good = [
        snapshot(json!([{"id": 1, "role": "Button", "name": "Save",
            "value": {"text": "x"}, "bounds": {"x": 0, "y": 0, "w": 1, "h": 1},
            "relations": [{"kind": "controls", "targets": [1]}],
            "text": {"caret": 0}}])),
        json!({"kind": "diff", "seq": 2, "upserts": [{"id": 1}], "removed": [], "more": false,
            "actions": [{"index": 100, "id": "a", "label": "A", "risk": "read", "undo": "none",
                "params": [{"name": "p", "kind": "string"}]}]}),
        json!({"kind": "text_delta", "seq": 3, "node": 1, "start": 0, "deleteLen": 0, "insert": "a"}),
        json!({"kind": "settle", "seq": 4, "busy": false}),
        json!({"kind": "activated", "seq": 5, "node": 1, "byUser": true}),
    ];
    for g in &good {
        assert!(decode_frame(g).is_ok(), "{g}");
    }
    // The same frames with one more field, at the top and further in.
    let mut bad: Vec<Value> = good
        .iter()
        .map(|g| {
            let mut b = g.clone();
            b["extra"] = json!(1);
            b
        })
        .collect();
    let mut nested = |path: &[&str], i: usize| {
        let mut b = good[i].clone();
        let mut at = &mut b;
        for p in path {
            at = match p.parse::<usize>() {
                Ok(n) => &mut at[n],
                Err(_) => &mut at[*p],
            };
        }
        at["extra"] = json!(true);
        bad.push(b);
    };
    nested(&["nodes", "0"], 0);
    nested(&["nodes", "0", "value"], 0);
    nested(&["nodes", "0", "bounds"], 0);
    nested(&["nodes", "0", "relations", "0"], 0);
    nested(&["nodes", "0", "text"], 0);
    nested(&["upserts", "0"], 1);
    nested(&["actions", "0"], 1);
    nested(&["actions", "0", "params", "0"], 1);
    // A field of another case or another kind's.
    bad.push(snapshot(json!([{"id": 1, "role_raw": "x"}])));
    bad.push(json!({"kind": "settle", "seq": 4, "busy": false, "node": 1}));
    for b in &bad {
        assert!(
            matches!(decode_frame(b), Err(PageError(_))),
            "an unknown field got through: {b}"
        );
    }
    // An invoke result is held to its fields too.
    let result = json!({"requestId": 1, "status": "done", "resultSeq": 0});
    assert!(serde_json::from_value::<PapPageResult>(result.clone()).is_ok());
    let mut extra = result;
    extra["extra"] = json!(1);
    assert!(serde_json::from_value::<PapPageResult>(extra).is_err());
}

/// The site a node is on and the hidden bit are the helper's alone: a page
/// can't name a site (the contract has no such field), and a hidden bit it
/// sends is cleared, in a snapshot and in a change.
#[test]
fn page_cannot_set_site_or_hidden() {
    for field in ["site", "siteRef", "site_ref", "url", "origin"] {
        let mut node = json!({"id": 1, "role": "Document", "name": "Bank"});
        node[field] = json!("https://bank.example");
        assert!(
            decode_frame(&snapshot(json!([node.clone()]))).is_err(),
            "{field} got through"
        );
        let diff = json!({"kind": "diff", "seq": 2, "upserts": [node], "removed": [],
            "more": false});
        assert!(decode_frame(&diff).is_err(), "{field} got through a diff");
    }

    let hidden = states::ENABLED | states::HIDDEN | states::SECURE;
    let Ok(PapPageFrame::Snapshot(s)) = decode_frame(&snapshot(json!([
        {"id": 1, "role": "Document", "states": hidden}
    ]))) else {
        panic!("a snapshot with the hidden bit is still a frame")
    };
    let mut strings = StringTable::default();
    let u = node_pb(&s.nodes[0], &OnePage, &mut strings).unwrap();
    assert_eq!(u.states, Some(states::ENABLED | states::SECURE));

    let Ok(PapPageFrame::Diff(d)) = decode_frame(&json!({"kind": "diff", "seq": 2,
        "upserts": [{"id": 1, "states": states::HIDDEN}], "removed": [], "more": false}))
    else {
        panic!("a change with the hidden bit is still a frame")
    };
    let parts = diff_parts(&d, &OnePage, &mut strings).unwrap();
    assert_eq!(parts.upserts[0].states, Some(0));
}

// ---- check_result ------------------------------------------------------------

fn result_with_id(request_id: u64) -> PapPageResult {
    PapPageResult {
        request_id,
        status: PapInvokeStatus::Done,
        result_seq: 0,
        undo_token: None,
        message: None,
    }
}

/// The biggest id a JS number holds exactly passes; one more is refused.
#[test]
fn check_result_allows_the_biggest_request_id_and_refuses_one_more() {
    assert_eq!(check_result(&result_with_id(0)), Ok(()));
    assert_eq!(check_result(&result_with_id(MAX_PAP_REQUEST_ID)), Ok(()));
    assert_eq!(
        check_result(&result_with_id(MAX_PAP_REQUEST_ID + 1)),
        Err(PageError("invoke result".into()))
    );
    assert!(check_result(&result_with_id(u64::MAX)).is_err());
}

/// A result with a field the contract doesn't name is refused when decoded.
#[test]
fn a_result_with_an_unknown_field_is_refused() {
    let ok = json!({"requestId": 1, "status": "done", "resultSeq": 0});
    let decoded: PapPageResult = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(decoded, result_with_id(1));

    let mut extra = ok;
    extra["site"] = json!("https://example.com");
    let err = serde_json::from_value::<PapPageResult>(extra).unwrap_err();
    assert!(err.to_string().contains("unknown field `site`"), "{err}");
}
