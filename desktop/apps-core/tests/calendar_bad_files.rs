//! Files from strangers: whatever is in one, Calendar goes on with the rest.

use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use pikko_apps_core::calendar::*;
use pikko_apps_core::ical;
use std::time::{Duration, Instant};
use tempfile::tempdir;

const DUBAI: Tz = chrono_tz::Asia::Dubai;
const GOOD: &str = "UID:good\nSUMMARY:Dentist\nDTSTART:20261224T090000Z\nDTEND:20261224T100000Z\nBEGIN:VALARM\nTRIGGER:-PT10M\nEND:VALARM";

fn file(events: &[String]) -> String {
    let events: String = events
        .iter()
        .map(|e| format!("BEGIN:VEVENT\n{e}\nEND:VEVENT\n"))
        .collect();
    format!("BEGIN:VCALENDAR\n{events}END:VCALENDAR\n")
}

fn noon(y: i32, m: u32, d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap()
}

/// Imports `events` beside a good one and uses the calendar as the app does.
/// How many of them were added.
fn used(events: &[String]) -> usize {
    let tmp = tempdir().unwrap();
    let store = CalendarStore::open(tmp.path()).unwrap();
    let cal = store.calendars().unwrap()[0].id;
    let mut all = events.to_vec();
    all.push(GOOD.to_string());
    let done = store.import_ics(cal, file(&all).as_bytes(), 0).unwrap();
    let kept = store.calendar(cal).unwrap().events;
    assert_eq!(kept.len(), done.added, "what was added can be read again");

    let month = store
        .occurrences(noon(2026, 11, 30), noon(2027, 1, 10), &DUBAI)
        .unwrap();
    assert!(month.iter().any(|o| o.title == "Dentist"), "{events:?}");
    for (from, to) in [
        (noon(1, 1, 2), noon(1, 2, 1)),
        (noon(9999, 11, 20), noon(9999, 12, 31)),
    ] {
        store.occurrences(from, to, &DUBAI).unwrap();
    }
    for event in &kept {
        let start = event.when.start_local();
        edit::wall(&span_at(event, start, &DUBAI), &DUBAI);
        words::repeats(event, &DUBAI, NaiveDate::MIN);
        let mut form = edit::draft(event, &DUBAI);
        form.wall.first = form.wall.first.pred_opt().unwrap();
        let _ = edit::changed(event, &form, &DUBAI, 0);
        edit::draft(&edit::alone(event, start, 0), &DUBAI);
    }

    let due = store
        .reminders_due(noon(2026, 12, 23), noon(2026, 12, 25), &DUBAI)
        .unwrap();
    assert!(due.iter().any(|d| d.occurrence.title == "Dentist"));
    done.added - 1
}

#[test]
fn a_repeat_with_a_huge_step_shows_once() {
    for freq in ["DAILY", "WEEKLY", "MONTHLY", "YEARLY", "MONTHLY;BYDAY=-1FR"] {
        for step in ["260116", "2147483647", "2147483648", "4294967295"] {
            for more in ["", ";COUNT=4294967295", ";UNTIL=99991231T235959Z"] {
                let e = format!(
                    "UID:x\nDTSTART:20261001T090000Z\nRRULE:FREQ={freq};INTERVAL={step}{more}"
                );
                assert_eq!(used(std::slice::from_ref(&e)), 1, "{e}");
            }
        }
    }
}

#[test]
fn times_nobody_can_count_to_are_left_out() {
    for (what, added) in [
        ("DTSTART:20260101T090000Z\nDURATION:P99999999D", 0),
        (
            "DTSTART:20260101T090000Z\nDURATION:P9223372036854775807W",
            0,
        ),
        (
            "DTSTART:20260101T090000Z\nDURATION:PT9223372036854775807S",
            0,
        ),
        (
            "DTSTART:20260101T090000Z\nDURATION:P106751991167DT106751991167D",
            0,
        ),
        (
            "DTSTART:20260101T090000Z\nDURATION:P100000000000DT2000000000000H",
            0,
        ),
        ("DTSTART;VALUE=DATE:20260101\nDURATION:P99999999999D", 0),
        ("DTSTART;VALUE=DATE:99991231", 0),
        ("DTSTART:99991231T230000Z\nDURATION:P2D", 0),
        ("DTSTART:+2621421231T230000Z", 0),
        ("DTSTART;VALUE=DATE:-2621430101", 0),
        (
            "DTSTART;TZID=Asia/Tokyo:00010101T000000\nRRULE:FREQ=YEARLY",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nBEGIN:VALARM\nTRIGGER:-P99999999999999W\nEND:VALARM",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nBEGIN:VALARM\nTRIGGER:P9223372036854775807D\nEND:VALARM",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nBEGIN:VALARM\nTRIGGER:-PT-5M\nEND:VALARM",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nEXDATE:+2621421231T235959Z,99991231T235959",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nRECURRENCE-ID:+2621421231T235959Z",
            1,
        ),
        ("DTSTART:20261224T090000Z\nCREATED:-2621430101T000000Z", 1),
        (
            "DTSTART;TZID=America/New_York:20261224T090000\nRRULE:FREQ=DAILY;UNTIL=99991231",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nRRULE:FREQ=DAILY;UNTIL=+2621421231T235959Z",
            1,
        ),
        (
            "DTSTART:20261224T090000Z\nRRULE:FREQ=DAILY;BYDAY=\u{0660}\u{0661}MO",
            1,
        ),
        (
            "DTSTART:99991201T090000Z\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1",
            1,
        ),
    ] {
        assert_eq!(used(&[format!("UID:x\n{what}")]), added, "{what}");
    }
}

#[test]
fn a_last_day_far_away_stays_a_repeat() {
    let e = "UID:x\nDTSTART;TZID=America/New_York:20261224T090000\nRRULE:FREQ=DAILY;UNTIL=99991231";
    let events = ical::read(file(&[e.into()]).as_bytes(), 0).events;
    let again = ical::read(ical::write("", &events).as_bytes(), 0).events;
    assert!(matches!(again[0].repeat, Repeat::Rule(_)), "{again:?}");
}

/// Far less than the old way took, and far more than the new way needs on a slow computer.
const QUICK: Duration = Duration::from_secs(20);

#[test]
fn rules_that_never_match_are_quick() {
    let never = [
        "DTSTART:20200210T090000Z\nRRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30",
        "DTSTART:20200210T090000Z\nRRULE:FREQ=MONTHLY;INTERVAL=12;BYMONTHDAY=30",
        "DTSTART:20200210T090000Z\nRRULE:FREQ=DAILY;INTERVAL=7;BYDAY=TU",
        "DTSTART:00010101T090000Z\nRRULE:FREQ=DAILY",
    ];
    let events: Vec<String> = (0..400)
        .map(|i| format!("UID:{i}\n{}", never[i % never.len()]))
        .collect();
    let start = Instant::now();
    assert_eq!(used(&events), 400);
    assert!(start.elapsed() < QUICK, "{:?}", start.elapsed());
}

#[test]
fn a_file_with_many_events_or_exceptions_is_quick() {
    let mut events: Vec<String> = (0..9_000)
        .map(|i| format!("UID:{}{i}\nDTSTART:20261224T090000Z", "x".repeat(200)))
        .collect();
    let out: Vec<String> = (0..60_000)
        .map(|i| {
            let at = noon(2027, 1, 1) + TimeDelta::minutes(i);
            at.format("%Y%m%dT%H%M%SZ").to_string()
        })
        .collect();
    events.push(format!(
        "UID:x\nDTSTART:20261224T090000Z\nRRULE:FREQ=DAILY\nEXDATE:{}",
        out.join(",")
    ));
    let start = Instant::now();
    assert_eq!(used(&events), 9_001);
    let nested = format!("BEGIN:VCALENDAR\n{}", "BEGIN:A\n".repeat(300_000));
    assert!(ical::read(nested.as_bytes(), 0).events.is_empty());
    assert!(start.elapsed() < QUICK, "{:?}", start.elapsed());
}

#[test]
fn a_repeat_that_lasts_for_ages_doesnt_push_the_others_out() {
    let long = "DTSTART:00010101T090000Z\nDTEND:99980101T090000Z\nRRULE:FREQ=DAILY";
    let events: Vec<String> = (0..100).map(|i| format!("UID:{i}\n{long}")).collect();
    assert_eq!(used(&events), 100);
}

#[test]
fn an_old_daily_event_is_still_on() {
    let old = "UID:x\nSUMMARY:Sunrise\nDTSTART:17000101T060000Z\nRRULE:FREQ=DAILY";
    let event = &ical::read(file(&[old.into()]).as_bytes(), 0).events[0];
    let on = occurrences_of(
        uuid::Uuid::nil(),
        event,
        noon(2026, 12, 1),
        noon(2026, 12, 4),
        &Tz::UTC,
    );
    assert_eq!(on.len(), 3);
}
