//! Frame header, bodies, snapshot parts, string table and JSON mirror.

use pap_schema::pb;
use pap_schema::*;
use prost::Message;

fn with_kind(kind: u16) -> Vec<u8> {
    let body = pb::Settle {
        busy: true,
        test_sent_unix_us: None,
    }
    .encode_to_vec();
    let h = Header {
        version: SCHEMA_VERSION,
        kind,
        seq: 1,
        base_seq: 0,
        body_len: body.len() as u32,
    };
    let mut out = h.encode().to_vec();
    out.extend_from_slice(&body);
    out
}

fn roundtrip_node(n: pb::Node) -> pb::Node {
    let body = Body::Diff(pb::Diff {
        upserts: vec![n],
        ..Default::default()
    });
    let bytes = encode_frame(2, 1, &body);
    match decode_frame(&bytes, MAX_PART_BYTES).unwrap().body {
        Body::Diff(d) => d.upserts.into_iter().next().unwrap(),
        other => panic!("not a diff: {other:?}"),
    }
}

fn text_value(s: &str) -> Option<pb::Value> {
    Some(pb::Value {
        kind: Some(pb::value::Kind::Text(s.to_string())),
    })
}

fn small_node(id: u64) -> pb::Node {
    pb::Node {
        id,
        role: Some(pb::Role::ListItem as i32),
        name_ref: Some(1),
        states: Some(1),
        bounds: Some(pb::Rect {
            x: 10,
            y: id as i32 * 20,
            w: 300,
            h: 20,
        }),
        value: text_value(&"x".repeat(40)),
        ..Default::default()
    }
}

fn nodes_in(b: &Body) -> usize {
    match b {
        Body::Snapshot(s) => s.nodes.len(),
        _ => 0,
    }
}

#[test]
fn header_is_28_bytes_and_roundtrips() {
    let h = Header {
        version: 1,
        kind: 3,
        seq: 9,
        base_seq: 8,
        body_len: 42,
    };
    let b = h.encode();
    assert_eq!(b.len(), HEADER_LEN);
    assert_eq!(HEADER_LEN, 28);
    assert_eq!(&b[..4], b"PAP1");
    assert_eq!(Header::decode(&b).unwrap(), h);
}

#[test]
fn header_layout_is_little_endian() {
    let h = Header {
        version: 1,
        kind: 2,
        seq: 0x0102_0304_0506_0708,
        base_seq: 5,
        body_len: 0x0A0B_0C0D,
    };
    let b = h.encode();
    assert_eq!(&b[4..6], &[1, 0]);
    assert_eq!(&b[6..8], &[2, 0]);
    assert_eq!(&b[8..16], &[8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(&b[16..24], &[5, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&b[24..28], &[0x0D, 0x0C, 0x0B, 0x0A]);
}

#[test]
fn bad_magic_and_newer_schema_are_refused() {
    let mut b = with_kind(3);
    b[..4].copy_from_slice(b"PAP2");
    assert_eq!(Header::decode(&b), Err(FrameError::BadMagic));
    assert_eq!(decode_frame(&b, 1 << 20).unwrap_err(), FrameError::BadMagic);

    let mut b = with_kind(3);
    b[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(Header::decode(&b), Err(FrameError::NewerSchema(2)));
    assert_eq!(
        decode_frame(&b, 1 << 20).unwrap_err(),
        FrameError::NewerSchema(2)
    );
}

#[test]
fn short_input_is_truncated_never_a_panic() {
    let full = with_kind(5);
    for n in 0..full.len() {
        assert_eq!(
            decode_frame(&full[..n], 1 << 20).unwrap_err(),
            FrameError::Truncated,
            "prefix of {n} bytes"
        );
    }
    assert!(decode_frame(&full, 1 << 20).is_ok());
}

#[test]
fn garbage_body_is_a_body_error() {
    let mut b = Header {
        version: 1,
        kind: 3,
        seq: 1,
        base_seq: 0,
        body_len: 3,
    }
    .encode()
    .to_vec();
    b.extend_from_slice(&[0x0A, 0xFF, 0xFF]);
    assert!(matches!(
        decode_frame(&b, 1 << 20).unwrap_err(),
        FrameError::Body(_)
    ));
}

#[test]
fn unknown_kind_is_skipped_not_an_error() {
    assert!(matches!(
        decode_frame(&with_kind(99), 1 << 20).unwrap().body,
        Body::Unknown(99)
    ));
}

#[test]
fn body_over_max_is_too_big() {
    let h = Header {
        version: 1,
        kind: 2,
        seq: 1,
        base_seq: 0,
        body_len: 70_000,
    };
    // Only the header: the size check comes before reading the body.
    assert_eq!(
        decode_frame(&h.encode(), 65_536).unwrap_err(),
        FrameError::TooBig(70_000)
    );
    let h = Header {
        body_len: u32::MAX,
        ..h
    };
    assert_eq!(
        decode_frame(&h.encode(), usize::MAX).unwrap_err(),
        FrameError::Truncated
    );
}

#[test]
fn every_kind_roundtrips() {
    let bodies = vec![
        Body::Hello(pb::Hello {
            features: vec!["text_delta".into(), "snapshot_parts".into()],
        }),
        Body::Snapshot(pb::Snapshot {
            root: 1,
            nodes: vec![small_node(1)],
            focus: Some(1),
            new_strings: vec!["Row".into()],
            more: false,
            ..Default::default()
        }),
        Body::Diff(pb::Diff {
            removed: vec![4, 5],
            ..Default::default()
        }),
        Body::TextDelta(pb::TextDelta {
            node: 3,
            start: 6,
            delete_len: 5,
            insert: "there".into(),
        }),
        Body::Settle(pb::Settle {
            busy: true,
            test_sent_unix_us: None,
        }),
        Body::InvokeResult(pb::InvokeResult {
            request_id: 7,
            status: pb::InvokeStatus::Refused as i32,
            result_seq: 0,
            undo_token: None,
            message: Some("late".into()),
        }),
        Body::Activated(pb::Activated {
            node: 7,
            by_user: true,
        }),
    ];
    for (i, body) in bodies.into_iter().enumerate() {
        let bytes = encode_frame(10 + i as u64, 9 + i as u64, &body);
        let f = decode_frame(&bytes, MAX_PART_BYTES).unwrap();
        assert_eq!(f.header.kind, body.kind());
        assert_eq!(f.header.seq, 10 + i as u64);
        assert_eq!(f.header.base_seq, 9 + i as u64);
        assert_eq!(f.header.body_len as usize, bytes.len() - HEADER_LEN);
        assert_eq!(f.body, body);
    }
    assert_eq!(FrameKind::from_u16(4), Some(FrameKind::TextDelta));
    assert_eq!(FrameKind::from_u16(8), None);
}

#[test]
fn upsert_with_only_name_leaves_other_fields_absent() {
    let n = roundtrip_node(pb::Node {
        id: 5,
        name_ref: Some(3),
        ..Default::default()
    });
    assert_eq!(n.id, 5);
    assert_eq!(n.name_ref, Some(3));
    assert_eq!(n.states, None);
    assert_eq!(n.children, None);
    assert_eq!(n.role, None);
    assert_eq!(n.value, None);
    assert_eq!(n.bounds, None);
    assert_eq!(n.row_count, None);
}

#[test]
fn empty_children_differs_from_unchanged_children() {
    let emptied = roundtrip_node(pb::Node {
        id: 5,
        children: Some(pb::IdList { ids: vec![] }),
        ..Default::default()
    });
    let unchanged = roundtrip_node(pb::Node {
        id: 5,
        ..Default::default()
    });
    assert_eq!(emptied.children, Some(pb::IdList { ids: vec![] }));
    assert_eq!(unchanged.children, None);
    assert_ne!(emptied.children, unchanged.children);
}

#[test]
fn snapshot_parts_roundtrip() {
    // About 300 KB of small nodes.
    let nodes: Vec<pb::Node> = (1..=4_500).map(small_node).collect();
    let snap = pb::Snapshot {
        root: 1,
        nodes: nodes.clone(),
        focus: Some(17),
        new_strings: vec!["Row".into()],
        ..Default::default()
    };
    assert!(snap.encoded_len() >= 300_000, "{}", snap.encoded_len());
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    assert!(parts.len() >= 5, "{} parts", parts.len());
    let mut got = Vec::new();
    let mut strings = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let Body::Snapshot(s) = p else {
            panic!("part {i} is not a snapshot")
        };
        assert!(encode_body(p).len() <= MAX_PART_BYTES);
        assert!(s.nodes.len() <= MAX_PART_NODES);
        assert_eq!(s.root, 1);
        assert_eq!(s.more, i + 1 < parts.len(), "part {i}");
        got.extend(s.nodes.iter().cloned());
        strings.extend(s.new_strings.iter().cloned());
    }
    assert_eq!(got, nodes);
    assert_eq!(strings, vec!["Row".to_string()]);
    let Some(Body::Snapshot(last)) = parts.last() else {
        unreachable!()
    };
    assert_eq!(last.focus, Some(17));
    // Strings ride no later than the first part: refs resolve part by part.
    let Body::Snapshot(first) = &parts[0] else {
        unreachable!()
    };
    assert_eq!(first.new_strings, vec!["Row".to_string()]);
}

#[test]
fn small_snapshot_is_one_part() {
    let snap = pb::Snapshot {
        root: 1,
        nodes: vec![small_node(1)],
        focus: Some(1),
        actions: vec![pb::ActionDescriptor {
            index: 100,
            id: "doc.export_pdf".into(),
            label_ref: 1,
            ..Default::default()
        }],
        documents: vec!["/home/s/essay.odt".into()],
        ..Default::default()
    };
    let parts = split_snapshot(snap.clone(), MAX_PART_BYTES, MAX_PART_NODES);
    assert_eq!(parts, vec![Body::Snapshot(snap)]);
}

#[test]
fn parts_cap_nodes_at_2000() {
    let nodes: Vec<pb::Node> = (1..=5_000)
        .map(|id| pb::Node {
            id,
            ..Default::default()
        })
        .collect();
    let snap = pb::Snapshot {
        root: 1,
        nodes,
        ..Default::default()
    };
    assert!(snap.encoded_len() < MAX_PART_BYTES);
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let counts: Vec<usize> = parts.iter().map(nodes_in).collect();
    assert_eq!(counts, vec![2000, 2000, 1000]);
}

#[test]
fn long_value_goes_as_text_deltas_inside_parts() {
    // 300 kB with multi-byte characters, so chunks must cut on char bounds.
    let long: String = "Ünïcode essay line. ".repeat(14_000);
    assert!(long.len() >= 300_000);
    let snap = pb::Snapshot {
        root: 1,
        nodes: vec![
            pb::Node {
                id: 1,
                children: Some(pb::IdList { ids: vec![2] }),
                ..Default::default()
            },
            pb::Node {
                id: 2,
                role: Some(pb::Role::MultilineTextInput as i32),
                value: text_value(&long),
                ..Default::default()
            },
        ],
        focus: Some(2),
        ..Default::default()
    };
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let Body::Snapshot(first) = &parts[0] else {
        panic!("first body is not a snapshot")
    };
    assert_eq!(first.nodes[1].value, text_value(""));
    assert!(first.more);

    let mut rebuilt = String::new();
    let mut deltas = 0;
    for p in &parts {
        assert!(encode_body(p).len() <= MAX_PART_BYTES);
        if let Body::TextDelta(d) = p {
            assert_eq!(d.node, 2);
            assert_eq!(d.delete_len, 0);
            assert_eq!(d.start as usize, rebuilt.chars().count());
            rebuilt.push_str(&d.insert);
            deltas += 1;
        }
    }
    assert!(deltas >= 5, "{deltas} deltas");
    assert_eq!(rebuilt, long);
    let Some(Body::Snapshot(last)) = parts.last() else {
        panic!("the last body is not a snapshot")
    };
    assert!(!last.more);
    assert_eq!(last.focus, Some(2));
    for p in &parts[..parts.len() - 1] {
        if let Body::Snapshot(s) = p {
            assert!(s.more);
        }
    }
}

#[test]
fn part_seqs_chain_from_zero() {
    let parts: Vec<Body> = (0..3)
        .map(|i| {
            Body::Snapshot(pb::Snapshot {
                root: 1,
                more: i < 2,
                ..Default::default()
            })
        })
        .collect();
    let frames = encode_parts(10, &parts);
    let heads: Vec<(u64, u64)> = frames
        .iter()
        .map(|f| {
            let h = Header::decode(f).unwrap();
            (h.seq, h.base_seq)
        })
        .collect();
    assert_eq!(heads, vec![(10, 0), (11, 10), (12, 11)]);
}

#[test]
fn invoke_deadline_is_u64_unix_ms() {
    let inv = pb::Invoke {
        request_id: 3,
        node: None,
        action: 100,
        params: vec![pb::ParamValue {
            name: "format".into(),
            value: Some(pb::param_value::Value::Text("pdf".into())),
        }],
        change_id: String::new(),
        deadline_unix_ms: 1_765_000_000_123,
        approved_risk: None,
        expect: None,
    };
    let back = pb::Invoke::decode(inv.encode_to_vec().as_slice()).unwrap();
    assert_eq!(back.deadline_unix_ms, 1_765_000_000_123);
    assert_eq!(back, inv);
}

#[test]
fn row_count_and_hidden_bit_roundtrip() {
    let n = roundtrip_node(pb::Node {
        id: 9,
        row_count: Some(5000),
        states: Some(states::HIDDEN),
        ..Default::default()
    });
    assert_eq!(n.row_count, Some(5000));
    assert_eq!(n.states, Some(1 << 10));
    assert_eq!(states::ENABLED, 1);
    assert_eq!(states::INVALID, 1 << 9);
}

#[test]
fn string_table_refs_are_one_based_and_capped() {
    let mut t = StringTable::default();
    assert_eq!(t.get(0), None);
    assert_eq!(t.intern("Save"), 1);
    assert_eq!(t.intern("Open"), 2);
    assert_eq!(t.intern("Save"), 1);
    assert_eq!(t.take_new(), vec!["Save".to_string(), "Open".to_string()]);
    assert!(t.take_new().is_empty());
    assert_eq!(t.get(1), Some("Save"));
    assert_eq!(t.get(3), None);

    let mut c = StringTable::default();
    c.extend(&["Save".to_string()]).unwrap();
    assert_eq!(c.get(1), Some("Save"));
    assert!(c.extend(&["x".repeat(MAX_STRING_BYTES + 1)]).is_err());
    assert_eq!(c.len(), 1, "a refused frame adds nothing");

    let many: Vec<String> = (0..MAX_STRINGS).map(|i| i.to_string()).collect();
    let mut full = StringTable::default();
    full.extend(&many[..MAX_STRINGS - 1]).unwrap();
    full.extend(&many[MAX_STRINGS - 1..]).unwrap();
    assert_eq!(full.len(), 65_536);
    assert!(full.extend(&["one more".to_string()]).is_err());
    assert_eq!(full.len(), 65_536);

    full.clear();
    assert_eq!(full.get(1), None);
    assert!(full.is_empty());
}

#[test]
fn string_table_never_grows_past_its_limits_when_interning() {
    let mut t = StringTable::default();
    let long = "é".repeat(MAX_STRING_BYTES); // 2 bytes each: twice the cap
    let r = t.intern(&long);
    let kept = t.get(r).unwrap().to_string();
    assert!(kept.len() <= MAX_STRING_BYTES);
    assert!(long.starts_with(&kept));
    // The consumer accepts what the producer sends.
    let mut c = StringTable::default();
    c.extend(&t.take_new()).unwrap();
    assert_eq!(c.get(r), Some(kept.as_str()));
}

#[test]
fn json_mirror_names_fields() {
    let mut strings = StringTable::default();
    let body = Body::Diff(pb::Diff {
        upserts: vec![pb::Node {
            id: 5,
            name_ref: Some(1),
            ..Default::default()
        }],
        new_strings: vec!["Save".into()],
        more: true,
        ..Default::default()
    });
    let f = decode_frame(&encode_frame(4, 3, &body), MAX_PART_BYTES).unwrap();
    if let Body::Diff(d) = &f.body {
        strings.extend(&d.new_strings).unwrap();
    }
    let j = frame_to_json(&f, &strings);
    assert_eq!(j["kind"], "diff");
    assert_eq!(j["seq"], 4);
    assert_eq!(j["base_seq"], 3);
    assert_eq!(j["upserts"], serde_json::json!([{"id": 5, "name": "Save"}]));
    // A split diff's frames say that more of the same change follows.
    assert_eq!(j["more"], true);
}

#[test]
fn json_mirror_shows_roles_values_and_actions_by_name() {
    let mut strings = StringTable::default();
    strings
        .extend(&["Export".to_string(), "sparkline".to_string()])
        .unwrap();
    let body = Body::Snapshot(pb::Snapshot {
        root: 1,
        nodes: vec![
            pb::Node {
                id: 1,
                role: Some(pb::Role::TextInput as i32),
                value: text_value("Hello"),
                children: Some(pb::IdList { ids: vec![] }),
                text: Some(pb::TextInfo {
                    caret: Some(5),
                    ..Default::default()
                }),
                ..Default::default()
            },
            pb::Node {
                id: 2,
                role: Some(0),
                role_raw_ref: Some(2),
                name_ref: Some(99),
                ..Default::default()
            },
        ],
        actions: vec![pb::ActionDescriptor {
            index: 100,
            id: "doc.export_pdf".into(),
            label_ref: 1,
            params: vec![pb::ParamSpec {
                name: "format".into(),
                kind: pb::ParamKind::OneOf as i32,
                choices: vec!["pdf".into()],
            }],
            risk: pb::Risk::Change as i32,
            undo: pb::UndoKind::Files as i32,
            shortcut: None,
        }],
        ..Default::default()
    });
    let f = Frame {
        header: Header {
            version: 1,
            kind: body.kind(),
            seq: 1,
            base_seq: 0,
            body_len: 0,
        },
        body,
    };
    let j = frame_to_json(&f, &strings);
    assert_eq!(j["kind"], "snapshot");
    assert_eq!(
        j["nodes"][0],
        serde_json::json!({"id": 1, "role": "TextInput", "value": "Hello", "children": [],
            "text": {"caret": 5, "line_starts": []}})
    );
    // A ref that doesn't resolve stays visible as a ref.
    assert_eq!(
        j["nodes"][1],
        serde_json::json!({"id": 2, "role": "Unknown", "role_raw": "sparkline", "name_ref": 99})
    );
    assert_eq!(
        j["actions"][0],
        serde_json::json!({
            "index": 100, "id": "doc.export_pdf", "label": "Export",
            "params": [{"name": "format", "kind": "one_of", "choices": ["pdf"]}],
            "risk": "change", "undo": "files"
        })
    );
    assert_eq!(j["more"], false);
}

#[test]
fn role_debug_names_are_the_proto_names() {
    // The JSON form of a role is its Rust variant name, which must be the
    // proto name without ROLE_ in UpperCamelCase (AccessKit's variant name).
    for n in 0..1100 {
        let Ok(role) = pb::Role::try_from(n) else {
            continue;
        };
        let camel = format!("{role:?}");
        let mut snake = String::from("ROLE_");
        for (i, c) in camel.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                snake.push('_');
            }
            snake.push(c.to_ascii_uppercase());
        }
        assert_eq!(snake, role.as_str_name());
    }
    assert_eq!(pb::Role::Unknown as i32, 0);
    assert_eq!(pb::Role::Desktop as i32, 1000);
}

#[test]
fn oversize_node_is_cut_to_fit_a_part() {
    // A list with 100,000 children sent without viewport-only; each child
    // has one child of its own.
    let kids: Vec<u64> = (1_000_000..1_100_000).collect();
    let mut nodes = vec![pb::Node {
        id: 1,
        children: Some(pb::IdList { ids: kids.clone() }),
        ..Default::default()
    }];
    for &k in &kids {
        nodes.push(pb::Node {
            id: k,
            children: Some(pb::IdList {
                ids: vec![k + 1_000_000],
            }),
            ..Default::default()
        });
        nodes.push(pb::Node {
            id: k + 1_000_000,
            ..Default::default()
        });
    }
    let snap = pb::Snapshot {
        root: 1,
        nodes,
        ..Default::default()
    };
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let mut all = Vec::new();
    for p in &parts {
        assert!(encode_body(p).len() <= MAX_PART_BYTES);
        assert!(nodes_in(p) <= MAX_PART_NODES);
        if let Body::Snapshot(s) = p {
            all.extend(s.nodes.iter().cloned());
        }
    }
    let list = &all[0];
    let kept = &list.children.as_ref().unwrap().ids;
    assert!(!kept.is_empty() && kept.len() < 100_000);
    assert_eq!(kept[0], 1_000_000, "the start of reading order is kept");
    assert_eq!(list.row_count, Some(100_000), "the cut is marked");

    // No orphans: every node but the root is some kept node's child.
    let reachable: std::collections::HashSet<u64> = all
        .iter()
        .flat_map(|n| n.children.iter().flat_map(|c| c.ids.iter().copied()))
        .collect();
    for n in &all[1..] {
        assert!(reachable.contains(&n.id), "orphan node {}", n.id);
    }
    assert_eq!(all.len(), 1 + 2 * kept.len());
}

#[test]
fn a_set_row_count_is_kept_when_children_are_cut() {
    let snap = pb::Snapshot {
        root: 1,
        nodes: vec![pb::Node {
            id: 1,
            row_count: Some(250_000),
            children: Some(pb::IdList {
                ids: (1_000_000..1_100_000).collect(),
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let Body::Snapshot(s) = &parts[0] else {
        unreachable!()
    };
    assert_eq!(s.nodes[0].row_count, Some(250_000));
}

#[test]
fn a_cut_leaves_no_dangling_focus_or_relations() {
    // Node 1 (root) holds a label (2) and a huge list (3). The list's
    // children are cut; focus sits on a grandchild in the cut part, and the
    // label has a relation to a cut row and to the list.
    let rows: Vec<u64> = (1_000_000..1_100_000).collect();
    let last_row = *rows.last().unwrap();
    let focused = last_row + 5_000_000;
    let mut nodes = vec![
        pb::Node {
            id: 1,
            children: Some(pb::IdList { ids: vec![2, 3] }),
            ..Default::default()
        },
        pb::Node {
            id: 2,
            relations: Some(pb::RelationList {
                relations: vec![
                    pb::Relation {
                        kind: pb::RelationKind::Controls as i32,
                        targets: vec![3, last_row],
                    },
                    pb::Relation {
                        kind: pb::RelationKind::LabelledBy as i32,
                        targets: vec![focused],
                    },
                ],
            }),
            ..Default::default()
        },
        pb::Node {
            id: 3,
            children: Some(pb::IdList { ids: rows.clone() }),
            ..Default::default()
        },
        pb::Node {
            id: last_row,
            children: Some(pb::IdList { ids: vec![focused] }),
            ..Default::default()
        },
        pb::Node {
            id: focused,
            ..Default::default()
        },
    ];
    nodes.push(pb::Node {
        id: rows[0],
        ..Default::default()
    });
    let snap = pb::Snapshot {
        root: 1,
        nodes,
        focus: Some(focused),
        ..Default::default()
    };
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let mut all = Vec::new();
    for p in &parts {
        assert!(encode_body(p).len() <= MAX_PART_BYTES);
        if let Body::Snapshot(s) = p {
            all.extend(s.nodes.iter().cloned());
        }
    }
    let ids: std::collections::HashSet<u64> = all.iter().map(|n| n.id).collect();
    assert!(!ids.contains(&last_row) && !ids.contains(&focused));
    assert!(ids.contains(&rows[0]), "kept rows stay");
    let Some(Body::Snapshot(last)) = parts.last() else {
        unreachable!()
    };
    assert_eq!(last.focus, Some(3), "focus moves to the cut node");
    let label = all.iter().find(|n| n.id == 2).unwrap();
    let rels = &label.relations.as_ref().unwrap().relations;
    assert_eq!(rels.len(), 1, "a relation left with no targets goes");
    assert_eq!(rels[0].targets, vec![3]);
    for n in &all {
        for r in n.relations.iter().flat_map(|r| &r.relations) {
            for t in &r.targets {
                assert!(ids.contains(t), "dangling relation target {t}");
            }
        }
    }
}

#[test]
fn focus_outside_a_cut_is_left_alone() {
    let snap = pb::Snapshot {
        root: 1,
        nodes: vec![
            pb::Node {
                id: 1,
                children: Some(pb::IdList {
                    ids: (1_000_000..1_100_000).collect(),
                }),
                ..Default::default()
            },
            pb::Node {
                id: 1_000_000,
                ..Default::default()
            },
        ],
        focus: Some(1_000_000),
        ..Default::default()
    };
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let Some(Body::Snapshot(last)) = parts.last() else {
        unreachable!()
    };
    assert_eq!(last.focus, Some(1_000_000));
}

#[test]
fn huge_choices_list_is_cut_to_fit_a_part() {
    let choices: Vec<String> = (0..7_000).map(|i| format!("choice{i:04}")).collect();
    let snap = pb::Snapshot {
        root: 1,
        nodes: vec![pb::Node {
            id: 1,
            ..Default::default()
        }],
        actions: vec![pb::ActionDescriptor {
            index: 100,
            id: "doc.pick".into(),
            params: vec![pb::ParamSpec {
                name: "item".into(),
                kind: pb::ParamKind::OneOf as i32,
                choices: choices.clone(),
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(snap.actions[0].encoded_len() > 70 * 1024);
    let parts = split_snapshot(snap, MAX_PART_BYTES, MAX_PART_NODES);
    let mut actions = Vec::new();
    for p in &parts {
        assert!(encode_body(p).len() <= MAX_PART_BYTES);
        if let Body::Snapshot(s) = p {
            actions.extend(s.actions.iter().cloned());
        }
    }
    assert_eq!(actions.len(), 1);
    let kept = &actions[0].params[0].choices;
    assert!(!kept.is_empty() && kept.len() < choices.len());
    assert_eq!(kept[..], choices[..kept.len()]);
}

#[test]
fn every_body_fits_for_any_input() {
    let big = |n: usize| "w".repeat(n);
    let snap = pb::Snapshot {
        root: 1,
        nodes: vec![
            pb::Node {
                id: 1,
                children: Some(pb::IdList {
                    ids: (2..60_000).collect(),
                }),
                relations: Some(pb::RelationList {
                    relations: vec![pb::Relation {
                        kind: 1,
                        targets: (1..40_000).map(|t| t * 1_000_003).collect(),
                    }],
                }),
                actions: Some(pb::U32List {
                    values: (100..30_000).collect(),
                }),
                text: Some(pb::TextInfo {
                    caret: Some(1),
                    line_starts: (0..50_000).map(|l| l * 80).collect(),
                    ..Default::default()
                }),
                value: text_value(&big(31 * 1024)),
                ..Default::default()
            },
            pb::Node {
                id: 2,
                value: text_value(&big(300_000)),
                ..Default::default()
            },
        ],
        focus: Some(2),
        new_strings: (0..40).map(|_| big(10_000)).collect(),
        actions: vec![
            pb::ActionDescriptor {
                index: 100,
                id: big(100_000),
                ..Default::default()
            },
            pb::ActionDescriptor {
                index: 101,
                id: "ok".into(),
                shortcut: Some(big(100_000)),
                ..Default::default()
            },
            pb::ActionDescriptor {
                index: 102,
                id: "doc.pick".into(),
                params: vec![pb::ParamSpec {
                    name: "x".into(),
                    kind: pb::ParamKind::OneOf as i32,
                    choices: vec![big(70_000), "a".into()],
                }],
                ..Default::default()
            },
            pb::ActionDescriptor {
                index: 103,
                id: "doc.fine".into(),
                ..Default::default()
            },
        ],
        documents: vec![big(10_000), "/home/s/a.odt".into()],
        more: false,
    };
    for (max_bytes, max_nodes) in [(MAX_PART_BYTES, MAX_PART_NODES), (8_192, 50), (20_000, 1)] {
        let parts = split_snapshot(snap.clone(), max_bytes, max_nodes);
        for p in &parts {
            let len = encode_body(p).len();
            assert!(len <= max_bytes, "{len} > {max_bytes}");
            assert!(nodes_in(p) <= max_nodes);
        }
        let Some(Body::Snapshot(last)) = parts.last() else {
            panic!("the last body is not a snapshot")
        };
        assert!(!last.more);
        assert_eq!(last.focus, Some(2));
        let ids: Vec<u32> = parts
            .iter()
            .filter_map(|p| match p {
                Body::Snapshot(s) => Some(s.actions.iter().map(|a| a.index)),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(ids, vec![103], "only descriptors that can fit are kept");
        // Every node id that's listed as a child is sent.
        let sent: std::collections::HashSet<u64> = parts
            .iter()
            .filter_map(|p| match p {
                Body::Snapshot(s) => Some(s.nodes.iter().map(|n| n.id)),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(sent.contains(&1) && sent.contains(&2));
    }
}

#[test]
fn frames_with_too_many_nodes_are_refused() {
    let node = |id| pb::Node {
        id,
        ..Default::default()
    };
    let ok = Body::Snapshot(pb::Snapshot {
        root: 1,
        nodes: (1..=MAX_PART_NODES as u64).map(node).collect(),
        ..Default::default()
    });
    assert!(decode_frame(&encode_frame(1, 0, &ok), MAX_PART_BYTES).is_ok());
    let over = Body::Snapshot(pb::Snapshot {
        root: 1,
        nodes: (1..=MAX_PART_NODES as u64 + 1).map(node).collect(),
        ..Default::default()
    });
    assert!(matches!(
        decode_frame(&encode_frame(1, 0, &over), MAX_PART_BYTES).unwrap_err(),
        FrameError::Body(_)
    ));
    let diff = Body::Diff(pb::Diff {
        upserts: (1..=MAX_PART_NODES as u64 + 1).map(node).collect(),
        ..Default::default()
    });
    assert!(matches!(
        decode_frame(&encode_frame(2, 1, &diff), MAX_PART_BYTES).unwrap_err(),
        FrameError::Body(_)
    ));
    // A 64 KiB body of empty nodes (2 bytes each) is refused before decoding.
    let mut raw = Vec::new();
    for _ in 0..(MAX_PART_BYTES / 2) {
        raw.extend_from_slice(&[0x12, 0x00]);
    }
    let mut f = Header {
        version: 1,
        kind: 2,
        seq: 1,
        base_seq: 0,
        body_len: raw.len() as u32,
    }
    .encode()
    .to_vec();
    f.extend_from_slice(&raw);
    assert!(matches!(
        decode_frame(&f, MAX_PART_BYTES).unwrap_err(),
        FrameError::Body(_)
    ));
}

#[test]
fn hostile_bodies_never_panic() {
    // A small deterministic generator: random bodies under a valid header,
    // for every kind, must decode to Ok or Err, never panic.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for round in 0..20_000 {
        let len = (next() % 64) as usize;
        let body: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let kind = (round % 9) as u16;
        let mut f = Header {
            version: 1,
            kind,
            seq: 1,
            base_seq: 0,
            body_len: len as u32,
        }
        .encode()
        .to_vec();
        f.extend_from_slice(&body);
        let _ = decode_frame(&f, MAX_PART_BYTES);
    }
}

#[test]
fn string_table_bytes_are_capped() {
    let big = "x".repeat(MAX_STRING_BYTES);
    let fill: Vec<String> = (0..MAX_STRING_TABLE_BYTES / MAX_STRING_BYTES)
        .map(|_| big.clone())
        .collect();
    let mut t = StringTable::default();
    t.extend(&fill).unwrap();
    assert!(t.extend(&["y".to_string()]).is_err());
    // The producer side returns 0 (the empty string) when the table is full.
    let mut p = StringTable::default();
    for i in 0..MAX_STRING_TABLE_BYTES / MAX_STRING_BYTES {
        let s = format!("{i:0>4096}");
        assert_ne!(p.intern(&s), 0);
    }
    assert_eq!(p.intern("one more"), 0);
}
