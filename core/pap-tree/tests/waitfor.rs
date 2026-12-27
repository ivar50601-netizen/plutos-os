//! Wait-for conditions (Task 28): the grammar, and a `Waiter` that is
//! checked on every applied frame and wakes its caller once.

use std::time::{Duration, Instant};

use pap_schema::{Body, Frame, decode_frame, encode_frame, pb};
use pap_tree::*;

/// A frame as a reader gets it: encoded, then decoded.
fn frame(seq: u64, base_seq: u64, body: Body) -> Frame {
    decode_frame(&encode_frame(seq, base_seq, &body), 1 << 20).unwrap()
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A Notes window (1, key `window.org.pikkoos.Notes`) with a Save button
/// (2, key `save`) and a status line (3) that reads `status`.
fn notes(seq: u64, save: States, status: &str) -> Mirror {
    let window = Node {
        key: Some("window.org.pikkoos.Notes".into()),
        name: "Notes".into(),
        children: vec![2, 3],
        ..Node::new(1, Role::Window)
    };
    let save = Node {
        key: Some("save".into()),
        name: "Save".into(),
        states: save,
        actions: vec![1],
        ..Node::new(2, Role::Button)
    };
    let status = Node {
        name: "Status".into(),
        value: Some(NodeValue::Text(status.into())),
        ..Node::new(3, Role::Label)
    };
    Mirror::from_tree(seq, 1, vec![window, save, status], None)
}

/// A diff frame that changes nothing the conditions look at: only that a
/// frame came.
fn nothing(seq: u64) -> Frame {
    frame(seq, seq - 1, Body::Diff(pb::Diff::default()))
}

fn settle(seq: u64, busy: bool) -> Frame {
    frame(
        seq,
        seq - 1,
        Body::Settle(pb::Settle {
            busy,
            test_sent_unix_us: None,
        }),
    )
}

fn activated(seq: u64, node: u64, by_user: bool) -> Frame {
    frame(
        seq,
        seq - 1,
        Body::Activated(pb::Activated { node, by_user }),
    )
}

fn cond(s: &str) -> Cond {
    parse(s).unwrap_or_else(|e| panic!("{s:?}: {e}"))
}

#[test]
fn parses_every_example() {
    let node = |r: &str, state, negate| Cond::Node {
        r: r.into(),
        state,
        negate,
    };
    assert_eq!(
        cond("node save enabled"),
        node("save", StateWord::Enabled, false)
    );
    assert_eq!(
        cond("not node save busy"),
        node("save", StateWord::Busy, true)
    );
    assert_eq!(cond("exists #45"), Cond::Exists("#45".into()));
    assert_eq!(cond("gone dialog.saved"), Cond::Gone("dialog.saved".into()));
    assert_eq!(
        cond(r#"value #12 = "Done""#),
        Cond::ValueIs("#12".into(), "Done".into())
    );
    assert_eq!(
        cond("settled 150"),
        Cond::Settled {
            ms: 150,
            window: None
        }
    );
    assert_eq!(
        cond("settled 150 in window.org.pikkoos.Notes"),
        Cond::Settled {
            ms: 150,
            window: Some("window.org.pikkoos.Notes".into())
        }
    );
    assert_eq!(
        cond("pressed export.pdf"),
        Cond::Pressed("export.pdf".into())
    );
    assert_eq!(
        cond("all(node save enabled, gone dialog.saved)"),
        Cond::All(vec![
            node("save", StateWord::Enabled, false),
            Cond::Gone("dialog.saved".into()),
        ])
    );
    assert_eq!(
        cond(r#"any(settled 150, value #12 = "a, b (c)", all(exists #3))"#),
        Cond::Any(vec![
            Cond::Settled {
                ms: 150,
                window: None
            },
            Cond::ValueIs("#12".into(), "a, b (c)".into()),
            Cond::All(vec![Cond::Exists("#3".into())]),
        ])
    );
    // Refs as the outline writes them, and every state word.
    assert_eq!(cond("exists [save]"), Cond::Exists("save".into()));
    assert_eq!(cond("exists [#45]"), Cond::Exists("#45".into()));
    assert_eq!(cond("exists 45"), Cond::Exists("#45".into()));
    for w in StateWord::ALL {
        assert_eq!(
            cond(&format!("node save {}", w.word())),
            node("save", w, false)
        );
    }
    // Spaces are free, and a quote or backslash in a value is escaped.
    assert_eq!(
        cond(r#"  value  #12="say \"hi\" \\ bye"  "#),
        Cond::ValueIs("#12".into(), r#"say "hi" \ bye"#.into())
    );
}

#[test]
fn bad_condition_is_refused_in_words() {
    assert_eq!(CANT_WAIT, "I can't wait for that.");
    let too_deep = "all(".repeat(10) + "exists #1" + &")".repeat(10);
    let too_many = format!("any({})", vec!["exists #1"; 40].join(", "));
    let too_long = format!(r#"value #1 = "{}""#, "x".repeat(4096));
    for bad in [
        "",
        "   ",
        "wait a bit",
        "node save",
        "node save shiny",
        "not exists save",
        "exists",
        "exists save please",
        "exists sa ve",
        "exists #",
        "exists #12x",
        "exists 1:2.3",
        "value #12 Done",
        r#"value #12 = Done"#,
        r#"value #12 = "Done"#,
        "settled",
        "settled soon",
        "settled -5",
        "settled 99999999999",
        "settled 150 in",
        "settled 150 on save",
        "pressed",
        "all()",
        "all(exists #1",
        "all(exists #1,)",
        "exists #1)",
        "any exists #1",
        too_deep.as_str(),
        too_many.as_str(),
        too_long.as_str(),
    ] {
        let why = parse(bad).expect_err(bad);
        assert!(why.starts_with(CANT_WAIT), "{bad:?}: {why}");
        assert!(
            why.len() > CANT_WAIT.len() + 1,
            "{bad:?} has a reason: {why}"
        );
    }
}

#[test]
fn the_refusal_says_which_part_could_not_be_read() {
    let too_deep = "all(".repeat(10) + "exists #1" + &")".repeat(10);
    let too_many = format!("any({})", vec!["exists #1"; 40].join(", "));
    let too_long = format!(r#"value #1 = "{}""#, "x".repeat(4096));
    for (bad, reason) in [
        (too_long.as_str(), "too long"),
        (too_deep.as_str(), "too deeply"),
        (too_many.as_str(), "too many parts"),
        ("wait a bit", r#"I couldn't read "wait"."#),
        (
            "exists #1 and more",
            r#"I couldn't read "and" after the end."#,
        ),
        ("exists #1)", r#"I couldn't read ")" after the end."#),
        ("node save shiny", r#"I couldn't read "shiny"."#),
        ("exists sa ve", r#"I couldn't read "ve" after the end."#),
        ("exists #12x", r##"I couldn't read "#12x"."##),
        ("settled soon", r#"I couldn't read "soon"."#),
        ("not exists save", r#""not" only goes with "node""#),
        ("all(exists #1", "ends too soon"),
        ("", "ends too soon"),
        (r#"value #1 = "open"#, "quote"),
        ("value #12 Done", r#"I couldn't read "Done"."#),
        ("all exists #1", r#"I couldn't read "exists"."#),
    ] {
        let why = parse(bad).expect_err(bad);
        assert_eq!(
            why.strip_prefix(CANT_WAIT)
                .map(str::trim_start)
                .map(|r| r.contains(reason)),
            Some(true),
            "{bad:?}: {why}"
        );
    }
}

#[test]
fn a_word_in_the_refusal_is_cut_short_and_quoted() {
    let long = "x".repeat(500);
    let why = parse(&format!("{long} save")).unwrap_err();
    assert!(why.len() < CANT_WAIT.len() + 80, "{why}");
    assert!(why.contains('…'), "{why}");
    // A quote or a newline in the word can't break out of the reason.
    let why = parse("ex\"ists\nsave").unwrap_err();
    assert!(!why.contains('\n'), "{why:?}");
    let why = parse(r#"exists save)""#).unwrap_err();
    assert!(why.starts_with(CANT_WAIT), "{why}");
}

#[test]
fn settled_needs_idle_and_no_frames_for_ms() {
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    assert_eq!(w.check(&m, t0), None);
    // A frame at 100 ms: quiet only from then.
    m.apply(&nothing(11)).unwrap();
    assert_eq!(w.check(&m, t0 + ms(100)), None);
    assert_eq!(w.check(&m, t0 + ms(200)), None, "only 100 ms quiet");
    assert_eq!(
        w.wake_at(t0 + ms(200)),
        t0 + ms(250),
        "when time alone does it"
    );
    assert_eq!(
        w.check(&m, t0 + ms(250)),
        Some(WaitOutcome::True {
            after_ms: 250,
            idle: None
        })
    );
    // Woken once.
    assert_eq!(w.check(&m, t0 + ms(300)), None);

    // Busy with no frames is not settled, however long.
    let t0 = Instant::now();
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    m.apply(&settle(12, true)).unwrap();
    assert_eq!(w.check(&m, t0), None);
    assert_eq!(w.check(&m, t0 + ms(1000)), None, "the app is busy");
    m.apply(&settle(13, false)).unwrap();
    assert_eq!(w.check(&m, t0 + ms(1100)), None, "idle just now");
    assert_eq!(
        w.check(&m, t0 + ms(1250)),
        Some(WaitOutcome::True {
            after_ms: 1250,
            idle: None
        })
    );

    // A busy node holding the window counts as busy too.
    let t0 = Instant::now();
    let m = notes(20, States::ENABLED, "");
    let nodes: Vec<Node> = m
        .iter()
        .map(|n| {
            let mut n = n.clone();
            if n.id == 1 {
                n.states |= States::BUSY;
            }
            n
        })
        .collect();
    let busy = Mirror::from_tree(20, 1, nodes, None);
    let mut w = Waiter::new(
        cond("settled 150 in window.org.pikkoos.Notes"),
        ms(5000),
        t0,
    );
    assert_eq!(w.check(&busy, t0 + ms(500)), None);
    assert_eq!(
        w.check(&m, t0 + ms(650)),
        None,
        "quiet from when it stopped being busy"
    );
    assert!(w.check(&m, t0 + ms(800)).is_some());
}

#[test]
fn busy_frame_resets_settle_timer() {
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    assert_eq!(w.check(&m, t0), None);
    // 140 ms in, a save starts: the 150 ms start again, and don't end
    // while it is busy.
    m.apply(&settle(11, true)).unwrap();
    assert_eq!(w.check(&m, t0 + ms(140)), None);
    assert_eq!(w.check(&m, t0 + ms(400)), None);
    // Its idle frame: 150 ms from it.
    m.apply(&settle(12, false)).unwrap();
    assert_eq!(w.check(&m, t0 + ms(450)), None);
    assert_eq!(w.check(&m, t0 + ms(599)), None);
    assert_eq!(
        w.check(&m, t0 + ms(600)),
        Some(WaitOutcome::True {
            after_ms: 600,
            idle: None
        })
    );
}

#[test]
fn pressed_matches_activated_by_user_only() {
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    let mut w = Waiter::new(cond("pressed save"), ms(5000), t0);
    // The agent's own invoke pressed it: not the student.
    let a = m.apply(&activated(11, 2, false)).unwrap();
    w.applied(&m, &a);
    assert_eq!(w.check(&m, t0 + ms(10)), None);
    // Another node, by the student.
    let a = m.apply(&activated(12, 3, true)).unwrap();
    w.applied(&m, &a);
    assert_eq!(w.check(&m, t0 + ms(20)), None);
    // Save, by the student: latched even after the button goes.
    let a = m.apply(&activated(13, 2, true)).unwrap();
    w.applied(&m, &a);
    let gone = Mirror::from_tree(
        14,
        1,
        vec![Node {
            key: Some("window.org.pikkoos.Notes".into()),
            ..Node::new(1, Role::Window)
        }],
        None,
    );
    assert_eq!(
        w.check(&gone, t0 + ms(30)),
        Some(WaitOutcome::True {
            after_ms: 30,
            idle: None
        })
    );

    // By id, as the outline names a node without a key.
    let mut w = Waiter::new(cond("pressed #2"), ms(5000), t0);
    w.activated(&m, 2, true);
    assert!(w.check(&m, t0).is_some());
}

#[test]
fn timeout_wakes_once() {
    let t0 = Instant::now();
    let m = notes(10, States::empty(), "Saving");
    let mut w = Waiter::new(
        cond(r#"all(node save enabled, value #3 = "Saved")"#),
        ms(1000),
        t0,
    );
    assert_eq!(w.check(&m, t0 + ms(500)), None);
    assert_eq!(
        w.wake_at(t0 + ms(500)),
        t0 + ms(1000),
        "nothing but the timeout"
    );
    assert_eq!(w.check(&m, t0 + ms(1000)), Some(WaitOutcome::TimedOut));
    assert_eq!(w.check(&m, t0 + ms(1001)), None, "woken once");
    let done = notes(11, States::ENABLED, "Saved");
    assert_eq!(w.check(&done, t0 + ms(1002)), None, "still once");
    assert!(w.is_done());
}

#[test]
fn node_value_exists_and_gone_read_the_mirror() {
    let t0 = Instant::now();
    let before = notes(10, States::empty(), "Saving");
    let after = notes(11, States::ENABLED, "Saved");
    let case = |c: &str, before_true: bool, after_true: bool| {
        let mut w = Waiter::new(cond(c), ms(5000), t0);
        assert_eq!(w.check(&before, t0).is_some(), before_true, "{c} before");
        let mut w = Waiter::new(cond(c), ms(5000), t0);
        assert_eq!(w.check(&after, t0).is_some(), after_true, "{c} after");
    };
    case("node save enabled", false, true);
    case("not node save enabled", true, false);
    case("not node save busy", true, true);
    case("node #2 enabled", false, true);
    case(r#"value #3 = "Saved""#, false, true);
    case("exists save", true, true);
    case("exists dialog.saved", false, false);
    case("gone dialog.saved", true, true);
    case("gone #99", true, true);
    case("all(node save enabled, exists #3)", false, true);
    case(r#"any(node save enabled, value #3 = "Saving")"#, true, true);
    // A missing node has no state, set or not.
    case("not node gone.key busy", false, false);
    // A secure node's value is never compared.
    let secret = Mirror::from_tree(
        1,
        1,
        vec![
            Node {
                children: vec![2],
                ..Node::new(1, Role::Window)
            },
            Node {
                states: States::SECURE,
                value: Some(NodeValue::Text("hunter2".into())),
                ..Node::new(2, Role::TextInput)
            },
        ],
        None,
    );
    let mut w = Waiter::new(cond(r#"value #2 = "hunter2""#), ms(5000), t0);
    assert_eq!(w.check(&secret, t0), None);
    // A key two nodes share names neither: it isn't gone, and has no state.
    let twice = Mirror::from_tree(
        1,
        1,
        vec![
            Node {
                children: vec![2, 3],
                ..Node::new(1, Role::Window)
            },
            Node {
                key: Some("row".into()),
                states: States::ENABLED,
                ..Node::new(2, Role::ListItem)
            },
            Node {
                key: Some("row".into()),
                states: States::ENABLED,
                ..Node::new(3, Role::ListItem)
            },
        ],
        None,
    );
    for (c, t) in [
        ("exists row", true),
        ("gone row", false),
        ("node row enabled", false),
    ] {
        let mut w = Waiter::new(cond(c), ms(5000), t0);
        assert_eq!(w.check(&twice, t0).is_some(), t, "{c}");
    }
}

#[test]
fn wait_outcome_wire_shape_is_fixed() {
    assert_eq!(
        serde_json::to_string(&WaitOutcome::True {
            after_ms: 12,
            idle: None
        })
        .unwrap(),
        r#"{"true":{"after_ms":12}}"#
    );
    assert_eq!(
        serde_json::to_string(&WaitOutcome::TimedOut).unwrap(),
        r#""timed_out""#
    );
    // Ended early by the student: Stop, or their own mouse or keyboard.
    assert_eq!(
        serde_json::to_string(&WaitOutcome::Stopped).unwrap(),
        r#""stopped""#
    );
    assert_eq!(
        serde_json::to_string(&WaitOutcome::Interrupted).unwrap(),
        r#""interrupted""#
    );
    assert!(Cond::Pressed("save".into()).waits_for_the_student());
    assert!(cond("any(settled 150, all(pressed export.pdf))").waits_for_the_student());
    assert!(!cond("all(node save enabled, settled 150)").waits_for_the_student());
}

// ---- the stage 4 benchmark's idle mark (Task 30) -----------------------------

/// An idle frame as a test build of an app sends it: stamped `at_us`.
fn idle_at(seq: u64, at_us: u64) -> Frame {
    frame(
        seq,
        seq - 1,
        Body::Settle(pb::Settle {
            busy: false,
            test_sent_unix_us: Some(at_us),
        }),
    )
}

const STAMP: u64 = 1_700_000_000_000_000;

#[cfg(feature = "test-hooks")]
#[test]
fn an_idle_frame_during_the_wait_marks_the_outcome() {
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    m.apply(&settle(11, true)).unwrap();
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    assert_eq!(w.check(&m, t0), None);
    // The app's idle frame, 100 ms in.
    m.apply(&idle_at(12, STAMP)).unwrap();
    assert_eq!(m.idle_stamp(), Some(STAMP));
    assert_eq!(w.check(&m, t0 + ms(100)), None);
    // Its tree goes on changing for 40 ms after it.
    m.apply(&nothing(13)).unwrap();
    assert_eq!(w.check(&m, t0 + ms(140)), None);
    assert_eq!(m.idle_stamp(), Some(STAMP), "a diff keeps the stamp");
    assert_eq!(
        w.check(&m, t0 + ms(290)),
        Some(WaitOutcome::True {
            after_ms: 290,
            idle: Some(IdleMark {
                at_us: STAMP,
                stable_ms: Some(40),
            }),
        })
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn an_idle_frame_from_before_the_wait_has_no_stable_time() {
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    m.apply(&settle(11, true)).unwrap();
    m.apply(&idle_at(12, STAMP)).unwrap();
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    assert_eq!(w.check(&m, t0), None);
    assert_eq!(
        w.check(&m, t0 + ms(150)),
        Some(WaitOutcome::True {
            after_ms: 150,
            idle: Some(IdleMark {
                at_us: STAMP,
                stable_ms: None,
            }),
        })
    );
    // A condition with no settled part: the stamp, no stable time.
    let mut w = Waiter::new(cond("node save enabled"), ms(5000), t0);
    assert_eq!(
        w.check(&m, t0),
        Some(WaitOutcome::True {
            after_ms: 0,
            idle: Some(IdleMark {
                at_us: STAMP,
                stable_ms: None,
            }),
        })
    );
}

#[test]
fn only_a_stamped_idle_frame_marks_the_outcome() {
    // An app built without test hooks: idle with no stamp, no mark.
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    m.apply(&settle(11, true)).unwrap();
    assert_eq!(w.check(&m, t0), None);
    m.apply(&settle(12, false)).unwrap();
    assert_eq!(w.check(&m, t0 + ms(10)), None);
    assert_eq!(
        w.check(&m, t0 + ms(160)),
        Some(WaitOutcome::True {
            after_ms: 160,
            idle: None,
        })
    );
    assert_eq!(m.idle_stamp(), None);
    // A stamp on a busy frame is no idle stamp, and busy again forgets
    // the last idle one.
    m.apply(&idle_at(13, STAMP)).unwrap();
    m.apply(&frame(
        14,
        13,
        Body::Settle(pb::Settle {
            busy: true,
            test_sent_unix_us: Some(STAMP + 1),
        }),
    ))
    .unwrap();
    assert_eq!(m.idle_stamp(), None);
    // On the wire: the mark only when there is one.
    let marked = WaitOutcome::True {
        after_ms: 12,
        idle: Some(IdleMark {
            at_us: 5,
            stable_ms: Some(3),
        }),
    };
    let json = serde_json::to_string(&marked).unwrap();
    assert_eq!(
        json,
        r#"{"true":{"after_ms":12,"idle":{"at_us":5,"stable_ms":3}}}"#
    );
    assert_eq!(serde_json::from_str::<WaitOutcome>(&json).unwrap(), marked);
    assert_eq!(
        serde_json::from_str::<WaitOutcome>(r#"{"true":{"after_ms":12}}"#).unwrap(),
        WaitOutcome::True {
            after_ms: 12,
            idle: None,
        }
    );
}

/// Built without test hooks, a waiter never sees a stamp (ADR-0038); the
/// mirror keeps it as data.
#[cfg(not(feature = "test-hooks"))]
#[test]
fn a_release_waiter_ignores_the_stamp() {
    let t0 = Instant::now();
    let mut m = notes(10, States::ENABLED, "");
    m.apply(&settle(11, true)).unwrap();
    let mut w = Waiter::new(cond("settled 150"), ms(5000), t0);
    assert_eq!(w.check(&m, t0), None);
    m.apply(&idle_at(12, STAMP)).unwrap();
    assert_eq!(m.idle_stamp(), Some(STAMP));
    assert_eq!(w.check(&m, t0 + ms(100)), None);
    assert_eq!(
        w.check(&m, t0 + ms(250)),
        Some(WaitOutcome::True {
            after_ms: 250,
            idle: None,
        })
    );
}
