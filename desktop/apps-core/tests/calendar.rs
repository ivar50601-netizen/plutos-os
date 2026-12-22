use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use pikko_apps_core::calendar::*;
use tempfile::tempdir;
use uuid::Uuid;

const BERLIN: Tz = chrono_tz::Europe::Berlin;
const DUBAI: Tz = chrono_tz::Asia::Dubai;

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
    day(y, m, d).and_hms_opt(h, min, 0).unwrap()
}

fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
    Utc.from_utc_datetime(&at(y, m, d, h, min))
}

fn timed(start: NaiveDateTime, minutes: i64, zone: Zone) -> When {
    When::Timed {
        start,
        end: start + chrono::TimeDelta::minutes(minutes),
        zone,
    }
}

fn berlin() -> Zone {
    Zone::Named("Europe/Berlin".into())
}

fn repeating(when: When, rule: Rule) -> Event {
    let mut e = Event::new("Test", when, 0);
    e.repeat = Repeat::Rule(rule);
    e
}

/// The local start dates of `e` in `from..to`, for checking which days a rule picks.
fn dates(e: &Event, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    occurrences_of(
        Uuid::nil(),
        e,
        Utc.from_utc_datetime(&from.and_hms_opt(0, 0, 0).unwrap()),
        Utc.from_utc_datetime(&to.and_hms_opt(0, 0, 0).unwrap()),
        &Tz::UTC,
    )
    .iter()
    .map(|o| o.instance.date())
    .collect()
}

fn utc_starts(occ: &[Occurrence]) -> Vec<DateTime<Utc>> {
    occ.iter()
        .map(|o| match o.span {
            Span::Timed { start, .. } => start,
            Span::AllDay { .. } => panic!("all-day"),
        })
        .collect()
}

// Repeats

#[test]
fn daily_with_a_count() {
    let mut r = Rule::every(Freq::Daily);
    r.count = Some(3);
    let e = repeating(timed(at(2027, 1, 1, 7, 0), 30, Zone::Utc), r);
    assert_eq!(
        dates(&e, day(2026, 12, 1), day(2027, 2, 1)),
        [day(2027, 1, 1), day(2027, 1, 2), day(2027, 1, 3)]
    );
}

#[test]
fn weekly_on_some_days_and_every_other_week() {
    let mut r = Rule::every(Freq::Weekly);
    r.by_day = vec![(None, Weekday::Mon), (None, Weekday::Wed)];
    let e = repeating(timed(at(2027, 3, 1, 9, 0), 30, Zone::Utc), r.clone());
    assert_eq!(
        dates(&e, day(2027, 3, 1), day(2027, 3, 11)),
        [
            day(2027, 3, 1),
            day(2027, 3, 3),
            day(2027, 3, 8),
            day(2027, 3, 10)
        ]
    );
    r.interval = 2;
    let e = repeating(timed(at(2027, 3, 1, 9, 0), 30, Zone::Utc), r);
    assert_eq!(
        dates(&e, day(2027, 3, 1), day(2027, 3, 20)),
        [
            day(2027, 3, 1),
            day(2027, 3, 3),
            day(2027, 3, 15),
            day(2027, 3, 17)
        ]
    );
}

#[test]
fn daily_on_weekdays_only() {
    let mut r = Rule::every(Freq::Daily);
    r.by_day = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
    ]
    .map(|d| (None, d))
    .to_vec();
    // Friday 26 March 2027, then the next week.
    let e = repeating(timed(at(2027, 3, 26, 9, 0), 30, Zone::Utc), r);
    assert_eq!(
        dates(&e, day(2027, 3, 26), day(2027, 3, 31)),
        [day(2027, 3, 26), day(2027, 3, 29), day(2027, 3, 30)]
    );
}

#[test]
fn monthly_on_the_31st_skips_short_months() {
    let e = repeating(
        timed(at(2027, 1, 31, 12, 0), 60, Zone::Utc),
        Rule::every(Freq::Monthly),
    );
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2027, 8, 1)),
        [
            day(2027, 1, 31),
            day(2027, 3, 31),
            day(2027, 5, 31),
            day(2027, 7, 31)
        ]
    );
}

#[test]
fn monthly_on_the_second_tuesday_and_the_last_friday() {
    let mut r = Rule::every(Freq::Monthly);
    r.by_day = vec![(Some(2), Weekday::Tue)];
    let e = repeating(timed(at(2027, 1, 12, 18, 0), 60, Zone::Utc), r);
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2027, 3, 1)),
        [day(2027, 1, 12), day(2027, 2, 9)]
    );
    let mut r = Rule::every(Freq::Monthly);
    r.by_day = vec![(Some(-1), Weekday::Fri)];
    let e = repeating(timed(at(2027, 1, 29, 18, 0), 60, Zone::Utc), r);
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2027, 5, 1)),
        [
            day(2027, 1, 29),
            day(2027, 2, 26),
            day(2027, 3, 26),
            day(2027, 4, 30)
        ]
    );
}

#[test]
fn monthly_on_the_last_day() {
    let mut r = Rule::every(Freq::Monthly);
    r.by_month_day = vec![-1];
    let e = repeating(
        When::AllDay {
            start: day(2028, 1, 31),
            end: day(2028, 2, 1),
        },
        r,
    );
    assert_eq!(
        dates(&e, day(2028, 1, 1), day(2028, 4, 1)),
        [day(2028, 1, 31), day(2028, 2, 29), day(2028, 3, 31)]
    );
}

#[test]
fn yearly_on_29_february_only_in_leap_years() {
    let e = repeating(
        When::AllDay {
            start: day(2028, 2, 29),
            end: day(2028, 3, 1),
        },
        Rule::every(Freq::Yearly),
    );
    assert_eq!(
        dates(&e, day(2028, 1, 1), day(2037, 1, 1)),
        [day(2028, 2, 29), day(2032, 2, 29), day(2036, 2, 29)]
    );
}

#[test]
fn yearly_on_the_fourth_thursday_of_november() {
    let mut r = Rule::every(Freq::Yearly);
    r.by_month = Some(11);
    r.by_day = vec![(Some(4), Weekday::Thu)];
    let e = repeating(
        When::AllDay {
            start: day(2027, 11, 25),
            end: day(2027, 11, 26),
        },
        r,
    );
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2029, 12, 31)),
        [day(2027, 11, 25), day(2028, 11, 23), day(2029, 11, 22)]
    );
}

#[test]
fn yearly_in_another_month_than_the_start() {
    let mut r = Rule::every(Freq::Yearly);
    r.by_month = Some(3);
    let e = repeating(timed(at(2027, 1, 14, 9, 0), 30, Zone::Utc), r);
    // The start always counts; then 14 March each year.
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2029, 1, 1)),
        [day(2027, 1, 14), day(2027, 3, 14), day(2028, 3, 14)]
    );
}

#[test]
fn until_is_inclusive_in_each_of_its_forms() {
    for until in [
        Until::Date(day(2027, 1, 3)),
        Until::Local(at(2027, 1, 3, 7, 0)),
        Until::Utc(utc(2027, 1, 3, 7, 0)),
    ] {
        let mut r = Rule::every(Freq::Daily);
        r.until = Some(until.clone());
        let e = repeating(timed(at(2027, 1, 1, 7, 0), 30, Zone::Utc), r);
        assert_eq!(
            dates(&e, day(2027, 1, 1), day(2027, 2, 1)).len(),
            3,
            "{until:?}"
        );
    }
    // A UTC end for a time in a zone: 9:00 in Berlin on the 3rd is 8:00 UTC.
    let mut r = Rule::every(Freq::Daily);
    r.until = Some(Until::Utc(utc(2027, 1, 3, 8, 0)));
    let e = repeating(timed(at(2027, 1, 1, 9, 0), 30, berlin()), r);
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2027, 2, 1)),
        [day(2027, 1, 1), day(2027, 1, 2), day(2027, 1, 3)]
    );
}

#[test]
fn a_taken_out_repeat_still_counts() {
    let mut r = Rule::every(Freq::Daily);
    r.count = Some(3);
    let mut e = repeating(timed(at(2027, 1, 1, 7, 0), 30, Zone::Utc), r);
    e.except = vec![at(2027, 1, 2, 7, 0)];
    assert_eq!(
        dates(&e, day(2027, 1, 1), day(2027, 2, 1)),
        [day(2027, 1, 1), day(2027, 1, 3)]
    );
}

#[test]
fn a_repeat_calendar_cannot_follow_shows_once_and_says_so() {
    let mut e = Event::new("Report", timed(at(2027, 1, 5, 8, 30), 30, Zone::Utc), 0);
    e.repeat = Repeat::Unsupported("FREQ=MONTHLY;BYSETPOS=-1;BYDAY=MO,TU".into());
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 1, 1, 0, 0),
        utc(2028, 1, 1, 0, 0),
        &Tz::UTC,
    );
    assert_eq!(o.len(), 1);
    assert!(o[0].repeat_unknown && !o[0].repeats);
}

#[test]
fn a_long_running_daily_event_is_quick_to_look_up_far_ahead() {
    let e = repeating(
        timed(at(1990, 1, 1, 7, 0), 30, Zone::Utc),
        Rule::every(Freq::Daily),
    );
    let t = std::time::Instant::now();
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2060, 6, 1, 0, 0),
        utc(2060, 6, 8, 0, 0),
        &Tz::UTC,
    );
    assert_eq!(o.len(), 7);
    // Generous, so a slow machine doesn't fail it; walking day by day is still far quicker.
    assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
}

// Time zones

#[test]
fn a_weekly_meeting_stays_at_nine_when_the_clocks_change() {
    let mut r = Rule::every(Freq::Weekly);
    r.by_day = vec![(None, Weekday::Mon)];
    let e = repeating(timed(at(2027, 3, 22, 9, 0), 30, berlin()), r);
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 3, 20, 0, 0),
        utc(2027, 4, 1, 0, 0),
        &DUBAI,
    );
    // 9:00 in winter is 8:00 UTC; after 28 March it's 7:00 UTC.
    assert_eq!(
        utc_starts(&o),
        [utc(2027, 3, 22, 8, 0), utc(2027, 3, 29, 7, 0)]
    );
}

#[test]
fn a_time_the_clocks_skip_uses_the_offset_from_before() {
    // 02:30 on 28 March 2027 doesn't exist in Berlin: it's 03:30 summer time, 01:30 UTC.
    assert_eq!(
        to_utc(&BERLIN, at(2027, 3, 28, 2, 30)),
        utc(2027, 3, 28, 1, 30)
    );
    // 01:30 on 7 November 2027 happens twice in New York: the first is 05:30 UTC.
    assert_eq!(
        to_utc(&chrono_tz::America::New_York, at(2027, 11, 7, 1, 30)),
        utc(2027, 11, 7, 5, 30)
    );
}

#[test]
fn a_repeat_starting_in_the_skipped_hour_keeps_its_length() {
    let mut r = Rule::every(Freq::Weekly);
    r.by_day = vec![(None, Weekday::Sun)];
    // Sundays 02:30 to 03:00 in Berlin; on 28 March 2027 02:30 is skipped.
    let e = repeating(timed(at(2027, 3, 21, 2, 30), 30, berlin()), r);
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 3, 28, 0, 0),
        utc(2027, 3, 29, 0, 0),
        &Tz::UTC,
    );
    let Span::Timed { start, end } = o[0].span else {
        panic!("{:?}", o[0].span)
    };
    assert_eq!(start, utc(2027, 3, 28, 1, 30));
    assert!(end >= start, "{start} to {end}");
    assert_eq!(end - start, chrono::TimeDelta::minutes(30));
}

#[test]
fn floating_times_follow_the_person() {
    let e = Event::new("Run", timed(at(2027, 1, 15, 7, 0), 45, Zone::Floating), 0);
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 1, 14, 0, 0),
        utc(2027, 1, 16, 0, 0),
        &DUBAI,
    );
    assert_eq!(utc_starts(&o), [utc(2027, 1, 15, 3, 0)]);
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 1, 14, 0, 0),
        utc(2027, 1, 16, 0, 0),
        &BERLIN,
    );
    assert_eq!(utc_starts(&o), [utc(2027, 1, 15, 6, 0)]);
}

#[test]
fn an_all_day_event_is_its_days_where_the_person_is() {
    let e = Event::new(
        "Trip",
        When::AllDay {
            start: day(2027, 4, 10),
            end: day(2027, 4, 13),
        },
        0,
    );
    // In Dubai the trip starts at 20:00 UTC on the 9th: a range ending then misses it.
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 4, 9, 0, 0),
        utc(2027, 4, 9, 20, 0),
        &DUBAI,
    );
    assert!(o.is_empty());
    let o = occurrences_of(
        Uuid::nil(),
        &e,
        utc(2027, 4, 9, 0, 0),
        utc(2027, 4, 9, 20, 1),
        &DUBAI,
    );
    assert_eq!(
        o[0].span,
        Span::AllDay {
            start: day(2027, 4, 10),
            end: day(2027, 4, 13)
        }
    );
    assert_eq!(o[0].starts(&DUBAI), utc(2027, 4, 9, 20, 0));
}

#[test]
fn ranges_include_what_overlaps_and_nothing_that_just_touches() {
    let e = Event::new("Call", timed(at(2027, 1, 1, 10, 0), 60, Zone::Utc), 0);
    let count = |from, to| occurrences_of(Uuid::nil(), &e, from, to, &Tz::UTC).len();
    assert_eq!(count(utc(2027, 1, 1, 10, 30), utc(2027, 1, 1, 10, 31)), 1);
    assert_eq!(
        count(utc(2027, 1, 1, 11, 0), utc(2027, 1, 1, 12, 0)),
        0,
        "ended as it began"
    );
    assert_eq!(
        count(utc(2027, 1, 1, 9, 0), utc(2027, 1, 1, 10, 0)),
        0,
        "starts as it ends"
    );
    let moment = Event::new("Moment", timed(at(2027, 1, 1, 10, 0), 0, Zone::Utc), 0);
    let o = occurrences_of(
        Uuid::nil(),
        &moment,
        utc(2027, 1, 1, 10, 0),
        utc(2027, 1, 1, 11, 0),
        &Tz::UTC,
    );
    assert_eq!(o.len(), 1, "an event with no length counts where it starts");
}

// Reminders

#[test]
fn reminders_in_a_window_including_ones_missed_while_off() {
    let mut r = Rule::every(Freq::Daily);
    r.count = Some(3);
    let mut e = repeating(timed(at(2027, 1, 1, 9, 0), 30, Zone::Utc), r);
    e.reminders = vec![10, 0];
    let ev = [(Uuid::nil(), e)];
    // The computer was off from the evening of the 1st to the morning of the 3rd.
    let due = reminders_due(&ev, utc(2027, 1, 1, 20, 0), utc(2027, 1, 3, 8, 0), &Tz::UTC);
    let times: Vec<DateTime<Utc>> = due.iter().map(|d| d.at).collect();
    assert_eq!(times, [utc(2027, 1, 2, 8, 50), utc(2027, 1, 2, 9, 0)]);
    // Looking again right after shows nothing twice.
    assert!(reminders_due(&ev, utc(2027, 1, 3, 8, 0), utc(2027, 1, 3, 8, 49), &Tz::UTC).is_empty());
    let next = reminders_due(
        &ev,
        utc(2027, 1, 3, 8, 49),
        utc(2027, 1, 3, 8, 50),
        &Tz::UTC,
    );
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].minutes_before, 10);
}

#[test]
fn an_all_day_reminder_is_before_midnight_where_the_person_is() {
    let mut e = Event::new(
        "Birthday",
        When::AllDay {
            start: day(2027, 3, 14),
            end: day(2027, 3, 15),
        },
        0,
    );
    e.reminders = vec![24 * 60];
    let due = reminders_due(
        &[(Uuid::nil(), e)],
        utc(2027, 3, 12, 0, 0),
        utc(2027, 3, 14, 0, 0),
        &DUBAI,
    );
    // Midnight on the 14th in Dubai is 20:00 UTC on the 13th; a day before is the 12th.
    assert_eq!(
        due.iter().map(|d| d.at).collect::<Vec<_>>(),
        [utc(2027, 3, 12, 20, 0)]
    );
}

// The store

fn store() -> (tempfile::TempDir, CalendarStore) {
    let d = tempdir().unwrap();
    let s = CalendarStore::open(d.path()).unwrap();
    (d, s)
}

fn personal(s: &CalendarStore) -> Uuid {
    s.calendars().unwrap()[0].id
}

#[test]
fn a_new_store_has_a_personal_calendar_and_keeps_it() {
    let (d, s) = store();
    let cals = s.calendars().unwrap();
    assert_eq!(cals.len(), 1);
    assert_eq!(cals[0].name, "Personal");
    let again = CalendarStore::open(d.path()).unwrap();
    assert_eq!(again.calendars().unwrap(), cals);
}

#[test]
fn events_are_added_changed_and_read_back_exactly() {
    let (_d, s) = store();
    let cal = personal(&s);
    let mut e = Event::new(
        "Dentist; bring the form, please",
        timed(at(2027, 2, 3, 15, 0), 45, berlin()),
        100,
    );
    e.location = "Example Street 1\nFloor 2".into();
    e.notes = "Ask about the bill.".into();
    e.reminders = vec![60, 15];
    s.add(cal, &e).unwrap();
    assert_eq!(s.calendar(cal).unwrap().events, [e.clone()]);
    e.title = "Dentist".into();
    e.updated = 200;
    s.change(cal, &e).unwrap();
    assert_eq!(s.calendar(cal).unwrap().events, [e]);
}

#[test]
fn the_store_refuses_what_makes_no_sense() {
    let (_d, s) = store();
    let cal = personal(&s);
    let backwards = When::Timed {
        start: at(2027, 1, 1, 10, 0),
        end: at(2027, 1, 1, 9, 0),
        zone: Zone::Utc,
    };
    assert!(matches!(
        s.add(cal, &Event::new("x", backwards, 0)),
        Err(CalendarError::Backwards)
    ));
    let ok = Event::new("x", timed(at(2027, 1, 1, 9, 0), 30, Zone::Utc), 0);
    assert!(matches!(
        s.change(cal, &ok),
        Err(CalendarError::NoSuchEvent)
    ));
    s.add(cal, &ok).unwrap();
    assert!(matches!(s.add(cal, &ok), Err(CalendarError::AlreadyThere)));
    let mut long = ok.clone();
    long.title = "x".repeat(MAX_TITLE + 1);
    assert!(matches!(
        s.change(cal, &long),
        Err(CalendarError::TitleTooLong)
    ));
    let mut early = ok.clone();
    early.reminders = vec![MAX_REMINDER_MINUTES + 1];
    assert!(matches!(
        s.change(cal, &early),
        Err(CalendarError::ReminderTooEarly)
    ));
    assert!(matches!(
        s.add(Uuid::new_v4(), &ok),
        Err(CalendarError::NoSuchCalendar)
    ));
    assert_eq!(s.calendar(cal).unwrap().events, [ok]);
}

#[test]
fn delete_and_restore_put_an_event_back_where_it_was() {
    let (_d, s) = store();
    let work = s.add_calendar("Work").unwrap();
    let e = Event::new("Review", timed(at(2027, 1, 4, 10, 0), 60, Zone::Utc), 0);
    s.add(work, &e).unwrap();
    s.delete(work, &e.uid).unwrap();
    assert!(s.calendar(work).unwrap().events.is_empty());
    assert_eq!(s.restore(&e.uid).unwrap(), work);
    assert_eq!(s.calendar(work).unwrap().events, std::slice::from_ref(&e));
    assert!(matches!(s.restore(&e.uid), Err(CalendarError::NoSuchEvent)));
}

#[test]
fn restore_goes_to_another_calendar_when_its_own_is_gone() {
    let (d, s) = store();
    let work = s.add_calendar("Work").unwrap();
    let e = Event::new("Review", timed(at(2027, 1, 4, 10, 0), 60, Zone::Utc), 0);
    s.add(work, &e).unwrap();
    s.delete(work, &e.uid).unwrap();
    std::fs::remove_file(d.path().join("calendars").join(format!("{work}.ics"))).unwrap();
    let to = s.restore(&e.uid).unwrap();
    assert_eq!(to, personal(&s));
    assert_eq!(s.calendar(to).unwrap().events, [e]);
}

#[test]
fn the_bin_is_emptied_after_30_days() {
    let (_d, s) = store();
    let cal = personal(&s);
    let e = Event::new("Old", timed(at(2027, 1, 4, 10, 0), 60, Zone::Utc), 0);
    s.add(cal, &e).unwrap();
    s.delete(cal, &e.uid).unwrap();
    let now = Utc::now().timestamp();
    assert_eq!(s.purge_deleted(now + 29 * 86_400), 0);
    assert_eq!(s.purge_deleted(now + 31 * 86_400), 1);
    assert!(s.restore(&e.uid).is_err());
}

#[test]
fn calendars_are_listed_by_name_and_can_be_renamed() {
    let (_d, s) = store();
    let b = s.add_calendar("birthdays").unwrap();
    s.add_calendar("Work").unwrap();
    let names = |s: &CalendarStore| -> Vec<String> {
        s.calendars().unwrap().into_iter().map(|c| c.name).collect()
    };
    assert_eq!(names(&s), ["birthdays", "Personal", "Work"]);
    s.rename_calendar(b, "Family").unwrap();
    assert_eq!(names(&s), ["Family", "Personal", "Work"]);
    assert!(matches!(
        s.rename_calendar(Uuid::new_v4(), "x"),
        Err(CalendarError::NoSuchCalendar)
    ));
}

#[test]
fn occurrences_and_reminders_come_from_every_calendar_in_order() {
    let (_d, s) = store();
    let home = personal(&s);
    let work = s.add_calendar("Work").unwrap();
    let mut a = Event::new("Later", timed(at(2027, 1, 4, 11, 0), 30, Zone::Utc), 0);
    a.reminders = vec![5];
    let b = Event::new("Earlier", timed(at(2027, 1, 4, 9, 0), 30, Zone::Utc), 0);
    s.add(home, &a).unwrap();
    s.add(work, &b).unwrap();
    let o = s
        .occurrences(utc(2027, 1, 4, 0, 0), utc(2027, 1, 5, 0, 0), &Tz::UTC)
        .unwrap();
    let titles: Vec<(&str, Uuid)> = o.iter().map(|o| (o.title.as_str(), o.calendar)).collect();
    assert_eq!(titles, [("Earlier", work), ("Later", home)]);
    let due = s
        .reminders_due(utc(2027, 1, 4, 0, 0), utc(2027, 1, 4, 12, 0), &Tz::UTC)
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].at, utc(2027, 1, 4, 10, 55));
}

#[test]
fn importing_the_same_file_twice_adds_nothing_the_second_time() {
    let (_d, s) = store();
    let cal = personal(&s);
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/calendar/apple.ics"
    ))
    .unwrap();
    let first = s.import_ics(cal, &bytes, 100).unwrap();
    assert_eq!((first.added, first.already, first.skipped), (3, 0, 0));
    let second = s.import_ics(cal, &bytes, 100).unwrap();
    assert_eq!((second.added, second.already, second.skipped), (0, 3, 0));
    assert_eq!(s.calendar(cal).unwrap().events.len(), 3);
}

#[test]
fn export_then_import_gives_the_same_events() {
    let (_d, s) = store();
    let cal = personal(&s);
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/calendar/google.ics"
    ))
    .unwrap();
    s.import_ics(cal, &bytes, 100).unwrap();
    let text = s.export_ics(cal).unwrap();
    let other = s.add_calendar("Copy").unwrap();
    s.import_ics(other, text.as_bytes(), 100).unwrap();
    assert_eq!(
        s.calendar(other).unwrap().events,
        s.calendar(cal).unwrap().events
    );
}

#[test]
fn a_look_returns_at_most_the_most_occurrences() {
    let (_d, s) = store();
    let cal = personal(&s);
    let e = repeating(
        timed(at(2027, 1, 1, 9, 0), 30, Zone::Utc),
        Rule::every(Freq::Daily),
    );
    s.add(cal, &e).unwrap();
    // About 12,000 days; only the first ones come back.
    let o = s
        .occurrences(utc(2027, 1, 1, 0, 0), utc(2060, 1, 1, 0, 0), &Tz::UTC)
        .unwrap();
    assert_eq!(o.len(), MAX_OCCURRENCES);
    assert_eq!(o[0].instance, at(2027, 1, 1, 9, 0));
}

#[test]
fn a_reminder_on_the_edge_of_two_looks_shows_once() {
    let mut e = Event::new("Call", timed(at(2027, 1, 1, 9, 0), 30, Zone::Utc), 0);
    e.reminders = vec![10];
    let ev = [(Uuid::nil(), e)];
    // The first look ends exactly when the reminder is due; the next starts there.
    let first = reminders_due(&ev, utc(2027, 1, 1, 8, 0), utc(2027, 1, 1, 8, 50), &Tz::UTC);
    let second = reminders_due(
        &ev,
        utc(2027, 1, 1, 8, 50),
        utc(2027, 1, 1, 9, 30),
        &Tz::UTC,
    );
    assert_eq!((first.len(), second.len()), (1, 0));
}
