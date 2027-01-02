use pikko_shell_core::toplevel::{
    Toplevel, ToplevelEvent, ToplevelStates, ToplevelTracker, Toplevels,
};
use serde_json::json;

/// `zwlr_foreign_toplevel_handle_v1.state` sends an array of u32 values in
/// the host's byte order: maximized 0, minimized 1, activated 2, fullscreen 3.
fn states(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

const RLO_TITLE: &str = "Tax \u{202e}gpj.exe";

#[test]
fn states_are_read_from_the_array() {
    assert_eq!(ToplevelStates::parse(&[]), ToplevelStates::default());
    assert_eq!(
        ToplevelStates::parse(&states(&[2])),
        ToplevelStates {
            activated: true,
            minimised: false,
            maximised: false,
            fullscreen: false
        }
    );
    assert_eq!(
        ToplevelStates::parse(&states(&[0, 1, 3, 99])),
        ToplevelStates {
            activated: false,
            minimised: true,
            maximised: true,
            fullscreen: true
        }
    );
    // A trailing partial value is ignored, not misread.
    let mut raw = states(&[2]);
    raw.push(0);
    assert!(ToplevelStates::parse(&raw).activated);
}

#[test]
fn ids_are_per_session_counters_from_one() {
    let mut t = ToplevelTracker::default();
    let a = t.add();
    let b = t.add();
    let c = t.add();
    assert_eq!((a, b, c), (1, 2, 3));
    t.closed(b);
    assert_eq!(t.add(), 4, "an id is never reused");
}

#[test]
fn nothing_is_reported_before_done() {
    let mut t = ToplevelTracker::default();
    let id = t.add();
    t.title(id, "Draft".into());
    t.app_id(id, "org.pikkoos.TestApp".into());
    // Closed before the first done: the window was never reported.
    assert_eq!(t.closed(id), None);
}

#[test]
fn first_done_is_new_then_changed_then_closed() {
    let mut t = ToplevelTracker::default();
    let id = t.add();
    t.title(id, RLO_TITLE.into());
    t.app_id(id, "org.pikkoos.TestApp".into());
    t.state(id, &states(&[2]));
    t.output_enter(id, "HEADLESS-1".into());
    let first = Toplevel {
        id,
        app_id: "org.pikkoos.TestApp".into(),
        title: RLO_TITLE.into(),
        activated: true,
        minimised: false,
        maximised: false,
        fullscreen: false,
        outputs: vec!["HEADLESS-1".into()],
    };
    assert_eq!(t.done(id), Some(ToplevelEvent::New(first.clone())));
    // A done with nothing new is not reported again.
    assert_eq!(t.done(id), None);

    // Changes wait for done.
    t.state(id, &states(&[0]));
    t.output_enter(id, "HEADLESS-2".into());
    t.output_enter(id, "HEADLESS-2".into());
    let changed = Toplevel {
        activated: false,
        maximised: true,
        outputs: vec!["HEADLESS-1".into(), "HEADLESS-2".into()],
        ..first.clone()
    };
    assert_eq!(t.done(id), Some(ToplevelEvent::Changed(changed)));

    t.output_leave(id, "HEADLESS-1");
    let left = t.done(id);
    match left {
        Some(ToplevelEvent::Changed(tl)) => assert_eq!(tl.outputs, ["HEADLESS-2"]),
        other => panic!("want Changed, got {other:?}"),
    }

    assert_eq!(t.closed(id), Some(ToplevelEvent::Closed(id)));
    // Gone: later events for it are ignored.
    t.title(id, "late".into());
    assert_eq!(t.done(id), None);
    assert_eq!(t.closed(id), None);
}

#[test]
fn unknown_ids_are_ignored() {
    let mut t = ToplevelTracker::default();
    t.title(7, "x".into());
    t.state(7, &states(&[2]));
    t.output_enter(7, "HEADLESS-1".into());
    assert_eq!(t.done(7), None);
    assert_eq!(t.closed(7), None);
}

#[test]
fn the_list_follows_new_changed_and_closed() {
    let mut list = Toplevels::default();
    let a = Toplevel {
        id: 1,
        app_id: "a".into(),
        title: RLO_TITLE.into(),
        ..Toplevel::default()
    };
    let b = Toplevel {
        id: 2,
        app_id: "b".into(),
        activated: true,
        ..Toplevel::default()
    };
    list.apply(ToplevelEvent::New(a.clone()));
    list.apply(ToplevelEvent::New(b.clone()));
    assert_eq!(list.all(), [a.clone(), b.clone()]);
    assert_eq!(list.get(1).map(|t| t.title.as_str()), Some(RLO_TITLE));

    // A Changed for a window never announced is not a window.
    list.apply(ToplevelEvent::Changed(Toplevel {
        id: 9,
        ..Toplevel::default()
    }));
    assert_eq!(list.all().len(), 2);

    let a2 = Toplevel {
        activated: true,
        ..a.clone()
    };
    list.apply(ToplevelEvent::Changed(a2.clone()));
    assert_eq!(list.get(1), Some(&a2));
    // A repeated New replaces, it does not duplicate.
    list.apply(ToplevelEvent::New(a2.clone()));
    assert_eq!(list.all().len(), 2);

    list.apply(ToplevelEvent::Closed(1));
    assert_eq!(list.all(), [b]);
    list.apply(ToplevelEvent::Closed(1));
    assert_eq!(list.all().len(), 1);
}

/// The test hooks report toplevels as JSON by these names; the id is a
/// plain number (never a bigint on the TypeScript side).
#[test]
fn toplevel_json_fields() {
    let t = Toplevel {
        id: 4_000_000_000,
        app_id: "org.pikkoos.TestApp".into(),
        title: RLO_TITLE.into(),
        activated: true,
        minimised: false,
        maximised: true,
        fullscreen: false,
        outputs: vec!["HEADLESS-1".into()],
    };
    let v = serde_json::to_value(&t).unwrap();
    assert_eq!(
        v,
        json!({
            "id": 4_000_000_000u32, "app_id": "org.pikkoos.TestApp", "title": RLO_TITLE,
            "activated": true, "minimised": false, "maximised": true,
            "fullscreen": false, "outputs": ["HEADLESS-1"]
        })
    );
    let back: Toplevel = serde_json::from_value(v).unwrap();
    assert_eq!(back, t);
}

#[test]
fn ids_wrap_past_zero_and_skip_open_windows() {
    let mut t = ToplevelTracker::default();
    let one = t.add();
    t.title(one, "still open".into());
    assert_eq!(t.done(one).map(|_| ()), Some(()));
    t.skip_to(u32::MAX - 1);
    assert_eq!(t.add(), u32::MAX);
    // 0 is never an id, and 1 is still open.
    assert_eq!(t.add(), 2);
    t.closed(one);
    t.skip_to(u32::MAX);
    assert_eq!(
        t.add(),
        1,
        "a closed window's id may come back after a wrap"
    );
}

#[test]
fn close_all_reports_every_reported_window() {
    let mut t = ToplevelTracker::default();
    let a = t.add();
    let b = t.add();
    let unreported = t.add();
    t.done(a);
    t.done(b);
    assert_eq!(
        t.close_all(),
        [ToplevelEvent::Closed(a), ToplevelEvent::Closed(b)]
    );
    assert_eq!(t.done(unreported), None, "every window is forgotten");
    assert_eq!(t.close_all(), []);
}

/// An output whose name arrives after the window entered it: a window
/// already reported changes at once (without publishing a half-sent
/// batch); one not yet reported gets it with its first done.
#[test]
fn a_late_output_name_updates_the_window() {
    let mut t = ToplevelTracker::default();
    let id = t.add();
    t.title(id, "first".into());
    t.done(id);
    // A new batch is half sent when the name arrives.
    t.title(id, "second".into());
    match t.output_named(id, "HEADLESS-2".into()) {
        Some(ToplevelEvent::Changed(tl)) => {
            assert_eq!(tl.outputs, ["HEADLESS-2"]);
            assert_eq!(tl.title, "first", "the half-sent title waits for done");
        }
        other => panic!("want Changed, got {other:?}"),
    }
    match t.done(id) {
        Some(ToplevelEvent::Changed(tl)) => {
            assert_eq!(tl.title, "second");
            assert_eq!(tl.outputs, ["HEADLESS-2"]);
        }
        other => panic!("want Changed, got {other:?}"),
    }
    // Already there: nothing to say.
    assert_eq!(t.output_named(id, "HEADLESS-2".into()), None);

    let fresh = t.add();
    assert_eq!(t.output_named(fresh, "HEADLESS-1".into()), None);
    match t.done(fresh) {
        Some(ToplevelEvent::New(tl)) => assert_eq!(tl.outputs, ["HEADLESS-1"]),
        other => panic!("want New, got {other:?}"),
    }
    assert_eq!(t.output_named(99, "HEADLESS-1".into()), None);
}

#[test]
fn clearing_the_list_forgets_every_window() {
    let mut list = Toplevels::default();
    list.apply(ToplevelEvent::New(Toplevel {
        id: 1,
        ..Toplevel::default()
    }));
    list.clear();
    assert_eq!(list.all(), []);
}
