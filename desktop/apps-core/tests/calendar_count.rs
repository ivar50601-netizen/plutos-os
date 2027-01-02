//! A repeat with a number of times (COUNT) far from its first start: what is on is right, and
//! a view or a reminder's wake doesn't walk every repeat from the first one each time.

use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use pikko_apps_core::calendar::*;
use uuid::Uuid;

const UTC: Tz = chrono_tz::UTC;

/// Every day at 9:00 from 1 January 2000, 10,000 times, with a reminder ten minutes before.
fn daily_10000() -> Event {
    let start = NaiveDate::from_ymd_opt(2000, 1, 1)
        .unwrap()
        .and_hms_opt(9, 0, 0)
        .unwrap();
    let when = When::Timed {
        start,
        end: start + TimeDelta::hours(1),
        zone: Zone::Utc,
    };
    let mut e = Event::new("Stand-up", when, 0);
    let mut rule = Rule::every(Freq::Daily);
    rule.count = Some(10_000);
    e.repeat = Repeat::Rule(rule);
    e.reminders = vec![10];
    e
}

fn day(y: i32, m: u32, d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap()
}

#[test]
fn the_number_of_times_is_kept_far_from_the_start() {
    let e = daily_10000();
    // The 10,000th time is 9,999 days after the first: 18 May 2027.
    let last = NaiveDate::from_ymd_opt(2000, 1, 1).unwrap() + TimeDelta::days(9_999);
    assert_eq!(last, NaiveDate::from_ymd_opt(2027, 5, 18).unwrap());
    let week = occurrences_of(Uuid::nil(), &e, day(2026, 12, 21), day(2026, 12, 28), &UTC);
    assert_eq!(week.len(), 7);
    let around = occurrences_of(Uuid::nil(), &e, day(2027, 5, 15), day(2027, 5, 25), &UTC);
    let days: Vec<NaiveDate> = around.iter().map(|o| o.instance.date()).collect();
    assert_eq!(days.last(), Some(&last));
    assert_eq!(days.len(), 4);
    assert!(occurrences_of(Uuid::nil(), &e, day(2028, 1, 1), day(2028, 2, 1), &UTC).is_empty());
}

#[test]
fn a_view_or_a_wake_far_from_the_start_doesnt_walk_from_it_each_time() {
    let e = daily_10000();
    let events = vec![(Uuid::nil(), e.clone())];
    let before = periods_walked();
    for i in 0..30 {
        let from = day(2026, 12, 1) + TimeDelta::days(i);
        let on = occurrences_of(Uuid::nil(), &e, from, from + TimeDelta::days(7), &UTC);
        assert_eq!(on.len(), 7);
        let due = reminders_due(&events, from, from + TimeDelta::hours(24), &UTC);
        assert_eq!(due.len(), 1);
    }
    // Walking from the first start each time would be some 9,800 periods for each of the 60
    // queries; the last start is found once.
    let walked = periods_walked() - before;
    assert!(walked < 20_000, "{walked} periods walked");
}
