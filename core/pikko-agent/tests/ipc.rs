use pikko_agent::Tier;
use pikko_agent::ipc::{Request, Response};
use uuid::Uuid;

#[test]
fn requests_round_trip_as_one_line_of_json() {
    let reqs = [
        Request::Ask {
            text: "brightness up".into(),
            stream: false,
            accept: vec![],
        },
        Request::Approve { id: Uuid::new_v4() },
        Request::Undo { change_id: None },
        Request::SetTier {
            action: "audio.volume".into(),
            tier: Tier::AsksFirst,
        },
    ];
    for r in reqs {
        let line = serde_json::to_string(&r).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), r);
    }
}

#[test]
fn responses_round_trip() {
    let r = Response::NeedsApproval {
        id: Uuid::new_v4(),
        summary: "Free up 1.0 GB (2 items)".into(),
        details: vec!["/home/a/x".into()],
        not_run: vec![],
        approve_label: None,
        place: None,
    };
    let line = serde_json::to_string(&r).unwrap();
    assert_eq!(serde_json::from_str::<Response>(&line).unwrap(), r);
    let h = Response::History(vec![]);
    assert_eq!(
        serde_json::from_str::<Response>(&serde_json::to_string(&h).unwrap()).unwrap(),
        h
    );
}

#[test]
fn terminal_control_sequences_are_removed() {
    use pikko_agent::text::strip_control;
    assert_eq!(strip_control("evil\x1b[2Jname.iso", false), "evilname.iso");
    assert_eq!(strip_control("a\x1b]0;title\x07b", false), "ab");
    assert_eq!(strip_control("a\x1b]0;t\x1b\\b", false), "ab");
    assert_eq!(
        strip_control("bell\x07 and \u{9b}31m c1", false),
        "bell and 31m c1"
    );
    assert_eq!(strip_control("one\ntwo\tthree", true), "one\ntwo\tthree");
    assert_eq!(strip_control("one\ntwo", false), "one two");
    assert_eq!(strip_control("naïve café 日本", false), "naïve café 日本");
}

#[test]
fn escapes_with_intermediate_characters_are_dropped_whole() {
    use pikko_agent::text::strip_control;
    // Charset code, as printed by `tput sgr0` on many terminals.
    assert_eq!(strip_control("a\x1b(Bb", false), "ab");
    assert_eq!(strip_control("a\x1b)0b", false), "ab");
    // A plain two-character escape.
    assert_eq!(strip_control("a\x1bcb", false), "ab");
    // Cut off at the end of the text.
    assert_eq!(strip_control("a\x1b(", false), "a");
    assert_eq!(strip_control("a\x1b", false), "a");
}
