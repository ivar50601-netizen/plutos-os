//! Every JSON example in `README.md` parses as the type it claims to be, so
//! the page for client authors can't drift from the protocol.

use pikko_ipc::{PROTOCOL_VERSION, Request, Response};

const README: &str = include_str!("../README.md");

/// The lines of every fenced block whose first line is "```json <kind>".
fn examples(kind: &str) -> Vec<String> {
    let open = format!("```json {kind}");
    let mut out = Vec::new();
    let mut inside = false;
    for line in README.lines() {
        if line == open {
            inside = true;
        } else if line.starts_with("```") {
            inside = false;
        } else if inside && !line.trim().is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

#[test]
fn every_request_example_is_a_request() {
    let all = examples("request");
    assert!(all.len() >= 8, "the page shows the requests it names");
    for line in all {
        serde_json::from_str::<Request>(&line).unwrap_or_else(|e| panic!("{line}: {e}"));
    }
}

#[test]
fn every_response_example_is_a_response() {
    let all = examples("response");
    assert!(all.len() >= 7, "the page shows the replies it names");
    for line in all {
        serde_json::from_str::<Response>(&line).unwrap_or_else(|e| panic!("{line}: {e}"));
    }
}

#[test]
fn an_example_is_one_line_and_survives_a_round_trip() {
    // A client may rely on the bytes, so what the page shows is what the
    // types write back (field order aside).
    for line in examples("request") {
        let r: Request = serde_json::from_str(&line).unwrap();
        let again = serde_json::to_value(&r).unwrap();
        assert_eq!(
            again,
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            "{line}"
        );
    }
    for line in examples("response") {
        let r: Response = serde_json::from_str(&line).unwrap();
        let again = serde_json::to_value(&r).unwrap();
        assert_eq!(
            again,
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            "{line}"
        );
    }
}

#[test]
fn the_status_example_is_not_from_the_future() {
    let status = examples("response")
        .into_iter()
        .find(|l| l.starts_with(r#"{"type":"status""#))
        .expect("a status reply is shown");
    match serde_json::from_str::<Response>(&status).unwrap() {
        Response::Status(s) => assert!(s.protocol <= PROTOCOL_VERSION, "{}", s.protocol),
        other => panic!("{other:?}"),
    }
}
