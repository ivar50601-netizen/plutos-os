//! Clock's calls as its page sends them: each decodes only in its exact shape, is in the
//! namespace `clock`, and keeps its limits; and what `pikko-app clock` is launched with. The app
//! that answers them needs GLib, so its own tests are in `src/app.rs` (the `host` feature).

use pikko_clock::{ClockCall, ClockPress, parse_launch};
use plutos_app::testing::call_rule_problems;
use plutos_app::{Call, CallError, from_value_exact};
use serde_json::{Value, json};

/// The call `name` with `args`, as the page's `body`.
fn call(name: &str, args: Value) -> Value {
    if args.is_null() {
        json!({ "call": name })
    } else {
        json!({ "call": name, "args": args })
    }
}

/// `set` on a good call that makes an alarm.
fn alarm(set: &[(&str, Value)]) -> Value {
    let mut args = json!({
        "id": null, "hour": 7, "minute": 0, "days": 31, "name": "Wake up", "on": true,
    });
    for (key, value) in set {
        args[*key] = value.clone();
    }
    call("clock_set_alarm", args)
}

/// What the app would get: decoded exactly, then checked.
fn decode(body: &Value) -> Result<ClockCall, CallError> {
    let c: ClockCall = from_value_exact(body)?;
    c.check().map_err(CallError::Malformed)?;
    Ok(c)
}

#[test]
fn every_clock_call_decodes_in_its_exact_shape_in_the_clock_namespace() {
    for body in [
        call("clock_state", Value::Null),
        call("clock_try_again", Value::Null),
        call("clock_say", json!({"text": "Wake me at 8 tomorrow"})),
        call("clock_say", json!({"text": "weekdays at 7", "half": "pm"})),
        alarm(&[]),
        alarm(&[("id", 7.into()), ("days", 0.into())]),
        call("clock_switch_alarm", json!({"id": 7, "on": false})),
        call("clock_delete_alarm", json!({"id": 7})),
        call("clock_start_timer", json!({"seconds": 600, "name": ""})),
        call("clock_pause_timer", json!({"id": 8})),
        call("clock_resume_timer", json!({"id": 8})),
        call("clock_stop_timer", json!({"id": 8})),
        call("clock_put_back", json!({"id": 8})),
        call("clock_hear", Value::Null),
        call("clock_stopwatch", json!({"press": "lap"})),
        call("clock_find_city", json!({"text": "bom"})),
        call("clock_add_city", json!({"id": 1275339})),
        call("clock_add_city", json!({"id": 1275339, "at": 0})),
        call("clock_remove_city", json!({"id": 1275339})),
    ] {
        let c = decode(&body).unwrap_or_else(|e| panic!("{body}: {e:?}"));
        assert_eq!(c.namespace(), "clock", "{body}");
    }
    assert_eq!(
        decode(&call("clock_stopwatch", json!({"press": "start"}))).unwrap(),
        ClockCall::ClockStopwatch {
            press: ClockPress::Start
        }
    );
}

#[test]
fn the_clock_calls_are_bounded() {
    let text = |n: usize| json!({ "text": "ழ".repeat(n) });
    let timer = |seconds: u32, name: usize| {
        call(
            "clock_start_timer",
            json!({"seconds": seconds, "name": "ழ".repeat(name)}),
        )
    };
    let named = |n: usize| alarm(&[("name", "ழ".repeat(n).into())]);
    for body in [
        call("clock_say", text(200)),
        call("clock_find_city", text(200)),
        alarm(&[("hour", 23.into()), ("minute", 59.into())]),
        alarm(&[("days", 127.into())]),
        named(60),
        timer(1, 60),
        timer(86_400, 0),
    ] {
        assert!(decode(&body).is_ok(), "{body}");
    }
    for body in [
        call("clock_say", text(201)),
        call("clock_say", json!({"text": "at 7", "half": "evening"})),
        call("clock_find_city", text(201)),
        alarm(&[("hour", 24.into())]),
        alarm(&[("minute", 60.into())]),
        alarm(&[("days", 128.into())]),
        alarm(&[("hour", (-1).into())]),
        alarm(&[("hour", "7".into())]),
        alarm(&[("date", "2026-12-24".into())]),
        named(61),
        timer(0, 0),
        timer(86_401, 0),
        timer(600, 61),
        call("clock_stopwatch", json!({"press": "again"})),
        call(
            "clock_add_city",
            json!({"id": 1275339, "zone": "Asia/Kolkata"}),
        ),
        call("clock_add_city", json!({"id": 1.5})),
        call("clock_state", json!({"extra": 1})),
        call("calc_grouping", Value::Null),
    ] {
        match decode(&body) {
            Err(e) => assert_eq!(e.words(), "I didn't understand that request.", "{body}"),
            Ok(c) => panic!("{body} decoded as {c:?}"),
        }
    }
}

#[test]
fn its_calls_keep_the_call_rules() {
    assert_eq!(call_rule_problems::<ClockCall>(), Vec::<String>::new());
}

#[test]
fn an_alarm_to_show_is_a_number() {
    let flags = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(f, v)| (f.to_string(), v.to_string()))
            .collect()
    };
    // Its page hears this as `launch` in its `app_ready` answer.
    assert_eq!(parse_launch(&[]), Ok(json!({ "alarm": null })));
    assert_eq!(
        parse_launch(&flags(&[("--alarm", "12")])),
        Ok(json!({ "alarm": 12 }))
    );
    assert_eq!(
        parse_launch(&flags(&[("--alarm", "4294967295")])),
        Ok(json!({ "alarm": u32::MAX }))
    );
    for value in ["", "+7", "-1", "seven", "1.5", " 7", "4294967296"] {
        assert_eq!(
            parse_launch(&flags(&[("--alarm", value)])),
            Err("--alarm needs a number".to_owned()),
            "{value:?}"
        );
    }
}

/// A u64 or a float would reach the page as something it can't count with.
#[test]
fn no_u64_or_float_reaches_its_page() {
    use pikko_clock::*;
    use ts_rs::{Config, TS};
    let cfg = Config::new();
    let decls = [
        ClockCall::decl(&cfg),
        ClockView::decl(&cfg),
        ClockAlarm::decl(&cfg),
        ClockTimer::decl(&cfg),
        ClockWatch::decl(&cfg),
        ClockCity::decl(&cfg),
        ClockFoundReply::decl(&cfg),
        ClockSaidReply::decl(&cfg),
        ClockMadeReply::decl(&cfg),
        ClockEvent::decl(&cfg),
    ];
    for decl in decls {
        assert!(!decl.contains("bigint"), "{decl}");
    }
    assert!(
        ClockWatch::decl(&cfg).contains("elapsed_ms: number"),
        "{}",
        ClockWatch::decl(&cfg)
    );
}
