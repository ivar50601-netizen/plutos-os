use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use pikko_apps_core::calendar::*;
use pikko_apps_core::ical::{read, write, write_deleted};
use uuid::Uuid;

fn sample(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/data/calendar/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
    day(y, m, d).and_hms_opt(h, min, 0).unwrap()
}

fn find<'a>(events: &'a [Event], uid: &str) -> &'a Event {
    events.iter().find(|e| e.uid == uid).unwrap_or_else(|| {
        panic!(
            "no {uid} in {:#?}",
            events.iter().map(|e| &e.uid).collect::<Vec<_>>()
        )
    })
}

fn has_line(e: &Event, start: &str) -> bool {
    e.extras.iter().any(|l| l.0.starts_with(start))
}

#[test]
fn google_repeats_exceptions_and_a_moved_meeting() {
    let r = read(&sample("google.ics"), 1);
    assert_eq!(r.skipped, 0);
    assert_eq!(r.name.as_deref(), Some("Work (made up)"));
    let standup = find(&r.events, "standup-0001@example.com");
    assert_eq!(standup.title, "Stand-up");
    // Folded over three lines: once right after a backslash, once with a tab.
    assert_eq!(standup.notes, "Bring:\n- the plan, and\n- questions");
    assert_eq!(standup.location, "Room 4");
    assert_eq!(
        standup.when,
        When::Timed {
            start: at(2027, 3, 1, 9, 0),
            end: at(2027, 3, 1, 9, 30),
            zone: Zone::Named("Europe/Berlin".into())
        }
    );
    let Repeat::Rule(rule) = &standup.repeat else {
        panic!("{:?}", standup.repeat)
    };
    assert_eq!(rule.freq, Freq::Weekly);
    assert_eq!(rule.by_day, [(None, Weekday::Mon), (None, Weekday::Wed)]);
    // The EXDATE, the moved Monday, and the cancelled Wednesday (written in UTC).
    assert_eq!(
        standup.except,
        [
            at(2027, 3, 3, 9, 0),
            at(2027, 3, 8, 9, 0),
            at(2027, 3, 10, 9, 0)
        ]
    );
    assert_eq!(standup.reminders, [10]);
    assert_eq!(
        standup.created,
        Utc.with_ymd_and_hms(2026, 11, 20, 8, 0, 0)
            .unwrap()
            .timestamp()
    );
    assert!(has_line(standup, "ATTENDEE;CN=Ana Ruiz"));
    // The moved Monday is an event of its own; the cancelled Wednesday isn't one at all.
    let moved = find(&r.events, "standup-0001@example.com#20270308T090000");
    assert_eq!(moved.title, "Stand-up (later)");
    assert_eq!(moved.repeat, Repeat::Never);
    assert_eq!(r.events.len(), 3);

    let birthday = find(&r.events, "birthday-astrid@example.com");
    assert_eq!(
        birthday.when,
        When::AllDay {
            start: day(2027, 3, 14),
            end: day(2027, 3, 15)
        }
    );
    assert!(matches!(&birthday.repeat, Repeat::Rule(r) if r.freq == Freq::Yearly));
}

#[test]
fn what_google_shows_in_the_first_half_of_march() {
    let events = read(&sample("google.ics"), 1).events;
    let berlin = chrono_tz::Europe::Berlin;
    let mut titles: Vec<(NaiveDate, String)> = events
        .iter()
        .flat_map(|e| {
            occurrences_of(
                Uuid::nil(),
                e,
                Utc.with_ymd_and_hms(2027, 3, 1, 0, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2027, 3, 16, 0, 0, 0).unwrap(),
                &berlin,
            )
        })
        .map(|o| (o.instance.date(), o.title))
        .collect();
    titles.sort();
    assert_eq!(
        titles,
        [
            (day(2027, 3, 1), "Stand-up".to_string()),
            (day(2027, 3, 8), "Stand-up (later)".to_string()),
            (day(2027, 3, 14), "Astrid's birthday".to_string()),
            (day(2027, 3, 15), "Stand-up".to_string()),
        ]
    );
}

#[test]
fn apple_last_friday_and_alarms_it_cannot_show() {
    let r = read(&sample("apple.ics"), 1);
    assert_eq!(r.events.len(), 3);
    let club = find(&r.events, "9C0E2A66-0000-4000-8000-000000000001");
    let Repeat::Rule(rule) = &club.repeat else {
        panic!()
    };
    assert_eq!(rule.by_day, [(Some(-1), Weekday::Fri)]);
    // An alarm at a fixed time and one before the end are kept as they were, with their lines;
    // 15 minutes before the end isn't 15 minutes before the start.
    assert_eq!(club.reminders, [90]);
    assert!(has_line(club, "TRIGGER;VALUE=DATE-TIME:20270129T120000Z"));
    assert!(has_line(club, "TRIGGER;RELATED=END:-PT15M"));
    assert_eq!(
        club.extras.iter().filter(|l| l.0 == "BEGIN:VALARM").count(),
        2
    );
    assert!(has_line(club, "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR"));

    let trip = find(&r.events, "9C0E2A66-0000-4000-8000-000000000002");
    assert_eq!(
        trip.when,
        When::AllDay {
            start: day(2027, 4, 10),
            end: day(2027, 4, 13)
        }
    );
    let run = find(&r.events, "9C0E2A66-0000-4000-8000-000000000003");
    assert_eq!(
        run.when,
        When::Timed {
            start: at(2027, 1, 15, 7, 0),
            end: at(2027, 1, 15, 7, 45),
            zone: Zone::Floating
        }
    );
    let runs = occurrences_of(
        Uuid::nil(),
        run,
        Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap(),
        Utc.with_ymd_and_hms(2027, 3, 1, 0, 0, 0).unwrap(),
        &Tz::UTC,
    );
    assert_eq!(runs.len(), 5, "COUNT=5");
}

#[test]
fn outlook_windows_zones_and_a_rule_calendar_cannot_follow() {
    let r = read(&sample("outlook.ics"), 1);
    assert_eq!(r.events.len(), 4);
    let zone = |uid: &str| match &find(&r.events, uid).when {
        When::Timed { zone, .. } => zone.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        zone("040000008200E00074C5B7101A82E00800000000AAAA"),
        Zone::Named("Europe/Berlin".into())
    );
    assert_eq!(
        zone("040000008200E00074C5B7101A82E00800000000BBBB"),
        Zone::Named("Asia/Dubai".into())
    );
    // A zone Outlook made up itself can't be known: the time follows the person.
    assert_eq!(
        zone("040000008200E00074C5B7101A82E00800000000DDDD"),
        Zone::Named("Customized Time Zone".into())
    );
    assert_eq!(
        find(&r.events, "040000008200E00074C5B7101A82E00800000000BBBB").repeat,
        Repeat::Unsupported("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1".into())
    );
    let planning = find(&r.events, "040000008200E00074C5B7101A82E00800000000AAAA");
    assert_eq!(planning.title, "Planning");
    assert!(!has_line(planning, "SUMMARY;LANGUAGE=en-us:Planning"));
    let anniversary = find(&r.events, "040000008200E00074C5B7101A82E00800000000CCCC");
    let Repeat::Rule(rule) = &anniversary.repeat else {
        panic!()
    };
    assert_eq!(
        (rule.by_month, rule.by_month_day.as_slice()),
        (Some(3), &[14][..])
    );
}

#[test]
fn thunderbird_zone_names_with_a_prefix() {
    let r = read(&sample("thunderbird.ics"), 1);
    let e = &r.events[0];
    assert_eq!(
        e.when,
        When::Timed {
            start: at(2027, 11, 7, 1, 30),
            end: at(2027, 11, 7, 2, 0),
            zone: Zone::Named("America/New_York".into())
        }
    );
    // 01:30 happens twice that night: it's the first one, in summer time. 02:00 is winter time.
    let o = occurrences_of(
        Uuid::nil(),
        e,
        Utc.with_ymd_and_hms(2027, 11, 7, 0, 0, 0).unwrap(),
        Utc.with_ymd_and_hms(2027, 11, 8, 0, 0, 0).unwrap(),
        &Tz::UTC,
    );
    assert_eq!(
        o[0].span,
        Span::Timed {
            start: Utc.with_ymd_and_hms(2027, 11, 7, 5, 30, 0).unwrap(),
            end: Utc.with_ymd_and_hms(2027, 11, 7, 7, 0, 0).unwrap(),
        }
    );
}

#[test]
fn broken_events_are_skipped_and_counted() {
    let r = read(&sample("broken.ics"), 1);
    let titles: Vec<&str> = r.events.iter().map(|e| e.title.as_str()).collect();
    // No start, ends before it starts, and cut off at the end of the file.
    assert_eq!(titles, ["Good"]);
    assert_eq!(r.skipped, 3);
}

#[test]
fn not_a_calendar_reads_as_nothing() {
    let r = read(b"just some text\nwith lines", 1);
    assert!(r.events.is_empty() && r.skipped == 0);
    let r = read(&[0xff, 0xfe, 0x00], 1);
    assert!(r.events.is_empty());
}

#[test]
fn every_sample_survives_writing_and_reading() {
    for name in [
        "google.ics",
        "apple.ics",
        "outlook.ics",
        "thunderbird.ics",
        "broken.ics",
    ] {
        let first = read(&sample(name), 1);
        let text = write("Copy", &first.events);
        let second = read(text.as_bytes(), 1);
        assert_eq!(second.skipped, 0, "{name}:\n{text}");
        assert_eq!(second.events, first.events, "{name}:\n{text}");
        assert_eq!(second.name.as_deref(), Some("Copy"));
    }
}

#[test]
fn written_files_have_crlf_and_short_lines() {
    let mut e = Event::new(
        &"Ünïcødé title that goes on and on ".repeat(5),
        When::AllDay {
            start: day(2027, 1, 1),
            end: day(2027, 1, 2),
        },
        0,
    );
    e.notes = "a;b,c\\d\ne".into();
    let text = write("Mine", &[e.clone()]);
    assert!(text.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n"));
    assert!(text.ends_with("END:VCALENDAR\r\n"));
    assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
    for line in text.split("\r\n") {
        assert!(line.len() <= 75, "{} bytes: {line}", line.len());
    }
    assert!(text.contains("DTSTART;VALUE=DATE:20270101\r\n"));
    assert_eq!(read(text.as_bytes(), 0).events, [e]);
}

#[test]
fn times_are_written_in_their_own_form() {
    let make = |zone: Zone| {
        Event::new(
            "x",
            When::Timed {
                start: at(2027, 1, 1, 9, 0),
                end: at(2027, 1, 1, 10, 0),
                zone,
            },
            0,
        )
    };
    let text = write(
        "x",
        &[
            make(Zone::Utc),
            make(Zone::Named("Asia/Dubai".into())),
            make(Zone::Floating),
        ],
    );
    assert!(text.contains("DTSTART:20270101T090000Z\r\n"));
    assert!(text.contains("DTSTART;TZID=Asia/Dubai:20270101T090000\r\n"));
    assert!(text.contains("DTSTART:20270101T090000\r\n"));
}

#[test]
fn reminders_are_written_as_alarms_before_the_start() {
    let mut e = Event::new(
        "x",
        When::AllDay {
            start: day(2027, 1, 1),
            end: day(2027, 1, 2),
        },
        0,
    );
    e.reminders = vec![0, 90];
    let text = write("x", &[e.clone()]);
    assert!(text.contains("TRIGGER:PT0S\r\n"));
    assert!(text.contains("TRIGGER:-PT90M\r\n"));
    assert_eq!(read(text.as_bytes(), 0).events[0].reminders, [0, 90]);
}

#[test]
fn a_deleted_event_remembers_its_calendar() {
    let e = Event::new(
        "x",
        When::AllDay {
            start: day(2027, 1, 1),
            end: day(2027, 1, 2),
        },
        0,
    );
    let from = Uuid::new_v4();
    let r = read(write_deleted(from, &e).as_bytes(), 0);
    assert_eq!(r.from, Some(from.to_string()));
    assert_eq!(r.events, [e]);
}

#[test]
fn commas_and_semicolons_are_escaped_on_the_wire() {
    let e = Event::new(
        "a,b;c",
        When::AllDay {
            start: day(2027, 1, 1),
            end: day(2027, 1, 2),
        },
        0,
    );
    let text = write("x", &[e]);
    assert!(text.contains("SUMMARY:a\\,b\\;c\r\n"), "{text}");
}

#[test]
fn rules_are_written_back_as_they_mean() {
    let mut rule = Rule::every(Freq::Monthly);
    rule.interval = 2;
    rule.until = Some(Until::Utc(
        Utc.with_ymd_and_hms(2027, 12, 31, 23, 0, 0).unwrap(),
    ));
    rule.by_day = vec![(Some(-1), Weekday::Fri), (Some(2), Weekday::Tue)];
    let mut e = Event::new(
        "x",
        When::Timed {
            start: at(2027, 1, 1, 9, 0),
            end: at(2027, 1, 1, 10, 0),
            zone: Zone::Named("Europe/Berlin".into()),
        },
        0,
    );
    e.repeat = Repeat::Rule(rule);
    let text = write("x", &[e.clone()]);
    assert!(
        text.contains("RRULE:FREQ=MONTHLY;INTERVAL=2;UNTIL=20271231T230000Z;BYDAY=-1FR,2TU\r\n"),
        "{text}"
    );
    assert_eq!(read(text.as_bytes(), 0).events, [e]);
}

#[test]
fn until_is_written_in_the_form_of_the_start() {
    let with_until = |when: When, until: Until| {
        let mut rule = Rule::every(Freq::Daily);
        rule.until = Some(until);
        let mut e = Event::new("x", when, 0);
        e.repeat = Repeat::Rule(rule);
        let text = write("x", &[e]);
        let rrule = text.lines().find(|l| l.starts_with("RRULE:")).unwrap();
        rrule.trim_end().to_string()
    };
    let all_day = When::AllDay {
        start: day(2027, 1, 1),
        end: day(2027, 1, 2),
    };
    let berlin = When::Timed {
        start: at(2027, 1, 1, 9, 0),
        end: at(2027, 1, 1, 10, 0),
        zone: Zone::Named("Europe/Berlin".into()),
    };
    // An all-day event ends on a date.
    assert_eq!(
        with_until(all_day.clone(), Until::Date(day(2027, 12, 31))),
        "RRULE:FREQ=DAILY;UNTIL=20271231"
    );
    assert_eq!(
        with_until(
            all_day,
            Until::Utc(Utc.with_ymd_and_hms(2027, 12, 31, 23, 0, 0).unwrap())
        ),
        "RRULE:FREQ=DAILY;UNTIL=20271231"
    );
    // A time in a zone ends in UTC: 9:00 in Berlin in winter is 8:00 UTC.
    assert_eq!(
        with_until(berlin.clone(), Until::Local(at(2027, 12, 31, 9, 0))),
        "RRULE:FREQ=DAILY;UNTIL=20271231T080000Z"
    );
    assert_eq!(
        with_until(berlin, Until::Date(day(2027, 12, 31))),
        "RRULE:FREQ=DAILY;UNTIL=20271231T225959Z"
    );
}

#[test]
fn rules_that_are_kept_as_written() {
    for rule in [
        "FREQ=MONTHLY;BYSETPOS=-1;BYDAY=MO",
        "FREQ=HOURLY",
        "FREQ=WEEKLY;BYDAY=2MO",
        "FREQ=DAILY;COUNT=3;UNTIL=20270101",
        "FREQ=MONTHLY;BYDAY=MO;BYMONTHDAY=1",
        "FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=MO,SU",
        "FREQ=MONTHLY;BYDAY=1ⅯO",
        // Without BYMONTH, these are days in every month of the year.
        "FREQ=YEARLY;BYDAY=-1FR",
        "FREQ=YEARLY;BYMONTHDAY=1",
    ] {
        let ics = format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nDTSTART:20270101T090000Z\nRRULE:{rule}\nEND:VEVENT\nEND:VCALENDAR\n"
        );
        let r = read(ics.as_bytes(), 0);
        assert_eq!(
            r.events[0].repeat,
            Repeat::Unsupported(rule.into()),
            "{rule}"
        );
    }
}

#[test]
fn occurrences_of_an_imported_outlook_meeting_are_in_berlin_time() {
    let events = read(&sample("outlook.ics"), 1).events;
    let planning = find(&events, "040000008200E00074C5B7101A82E00800000000AAAA");
    let o = occurrences_of(
        Uuid::nil(),
        planning,
        Utc.with_ymd_and_hms(2027, 4, 1, 0, 0, 0).unwrap(),
        Utc.with_ymd_and_hms(2027, 4, 2, 0, 0, 0).unwrap(),
        &Tz::UTC,
    );
    // 14:00 in Berlin in summer time.
    assert_eq!(
        o[0].starts(&Tz::UTC),
        Utc.with_ymd_and_hms(2027, 4, 1, 12, 0, 0).unwrap()
    );
}

#[test]
fn a_list_of_exceptions_takes_out_each_of_them() {
    let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nDTSTART;TZID=Europe/Berlin:20270301T090000\nRRULE:FREQ=DAILY\nEXDATE;TZID=Europe/Berlin:20270303T090000,20270315T090000\nEND:VEVENT\nEND:VCALENDAR\n";
    let e = &read(ics.as_bytes(), 0).events[0];
    assert_eq!(e.except, [at(2027, 3, 3, 9, 0), at(2027, 3, 15, 9, 0)]);
}

#[test]
fn a_moved_repeat_written_in_another_zone_replaces_the_right_one() {
    let ics = "BEGIN:VCALENDAR
BEGIN:VEVENT
UID:m
DTSTART;TZID=Europe/Berlin:20270301T090000
DTEND;TZID=Europe/Berlin:20270301T093000
RRULE:FREQ=DAILY;COUNT=3
SUMMARY:Daily
END:VEVENT
BEGIN:VEVENT
UID:m
RECURRENCE-ID;TZID=Europe/Berlin:20270302T090000
DTSTART:20270302T120000Z
DTEND:20270302T123000Z
SUMMARY:Moved
END:VEVENT
END:VCALENDAR
";
    let events = read(ics.as_bytes(), 0).events;
    assert_eq!(find(&events, "m").except, [at(2027, 3, 2, 9, 0)]);
    let mut on_the_2nd: Vec<(String, DateTime<Utc>)> = events
        .iter()
        .flat_map(|e| {
            occurrences_of(
                Uuid::nil(),
                e,
                Utc.with_ymd_and_hms(2027, 3, 2, 0, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2027, 3, 3, 0, 0, 0).unwrap(),
                &Tz::UTC,
            )
        })
        .map(|o| (o.title.clone(), o.starts(&Tz::UTC)))
        .collect();
    on_the_2nd.sort();
    assert_eq!(
        on_the_2nd,
        [(
            "Moved".to_string(),
            Utc.with_ymd_and_hms(2027, 3, 2, 12, 0, 0).unwrap()
        )]
    );
}

#[test]
fn a_missing_end_is_one_day_or_no_time_at_all() {
    let ics = "BEGIN:VCALENDAR
BEGIN:VEVENT
UID:day
DTSTART;VALUE=DATE:20270301
END:VEVENT
BEGIN:VEVENT
UID:moment
DTSTART:20270301T090000Z
END:VEVENT
BEGIN:VEVENT
UID:days
DTSTART;VALUE=DATE:20270301
DURATION:P2D
END:VEVENT
END:VCALENDAR
";
    let events = read(ics.as_bytes(), 0).events;
    assert_eq!(
        find(&events, "day").when,
        When::AllDay {
            start: day(2027, 3, 1),
            end: day(2027, 3, 2)
        }
    );
    assert_eq!(
        find(&events, "moment").when,
        When::Timed {
            start: at(2027, 3, 1, 9, 0),
            end: at(2027, 3, 1, 9, 0),
            zone: Zone::Utc
        }
    );
    // A DURATION on an all-day event is whole days.
    assert_eq!(
        find(&events, "days").when,
        When::AllDay {
            start: day(2027, 3, 1),
            end: day(2027, 3, 3)
        }
    );
}

#[test]
fn a_byte_order_mark_at_the_start_is_ignored() {
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend(sample("apple.ics"));
    let r = read(&bytes, 1);
    assert_eq!(r.name.as_deref(), Some("Home (made up)"));
    assert_eq!(r.events, read(&sample("apple.ics"), 1).events);
}

#[test]
fn a_repeat_written_in_more_than_one_line_is_kept_and_not_misread() {
    for lines in [
        "RRULE:FREQ=WEEKLY\nRDATE:20270106T090000Z",
        "RDATE;VALUE=DATE:20270106",
        "RRULE:FREQ=DAILY\nEXRULE:FREQ=WEEKLY;BYDAY=SA,SU",
        "RRULE:FREQ=WEEKLY\nRRULE:FREQ=MONTHLY",
    ] {
        let ics = format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nDTSTART:20270101T090000Z\n{lines}\nEND:VEVENT\nEND:VCALENDAR\n"
        );
        let events = read(ics.as_bytes(), 0).events;
        assert!(
            matches!(events[0].repeat, Repeat::Unsupported(_)),
            "{lines}: {:?}",
            events[0].repeat
        );
        let text = write("", &events);
        for line in lines.lines() {
            assert_eq!(text.matches(&format!("{line}\r\n")).count(), 1, "{text}");
        }
        assert_eq!(read(text.as_bytes(), 0).events, events);
    }
}

#[test]
fn a_time_zone_nobody_knows_is_kept() {
    let line = "DTSTART;TZID=\"Office: 2nd floor\":20270101T090000";
    let ics = format!(
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\n{line}\nRRULE:FREQ=DAILY;UNTIL=20270105T090000\nEXDATE:20270102T090000Z\nEND:VEVENT\nEND:VCALENDAR\n"
    );
    let events = read(ics.as_bytes(), 0).events;
    let text = write("", &events);
    assert!(text.contains(&format!("{line}\r\n")), "{text}");
    assert_eq!(read(text.as_bytes(), 0).events, events);
    // The time follows the person.
    let (from, to) = (at(2027, 1, 1, 0, 0), at(2027, 1, 9, 0, 0));
    let dubai = chrono_tz::Asia::Dubai;
    let on = occurrences_of(
        Uuid::nil(),
        &events[0],
        from.and_utc(),
        to.and_utc(),
        &dubai,
    );
    assert_eq!(on.len(), 4);
    assert_eq!(on[0].starts(&dubai), at(2027, 1, 1, 5, 0).and_utc());
}

/// Dates written the plain way are read without chrono's own parser: whatever that one takes or
/// refuses besides stays as it was.
#[test]
fn dates_that_arent_plain_are_read_as_before() {
    let start = |value: &str| {
        let file = format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\nDTSTART{value}\nEND:VEVENT\nEND:VCALENDAR\n"
        );
        let got = read(file.as_bytes(), 0);
        got.events.first().map(|e| e.when.start_local().to_string())
    };
    for (value, want) in [
        (":20261224T090000Z", Some("2026-12-24 09:00:00")),
        (";VALUE=DATE:20261224", Some("2026-12-24 00:00:00")),
        (":20261224", Some("2026-12-24 00:00:00")),
        // A leap second is a real time.
        (":20161231T235960Z", Some("2016-12-31 23:59:60")),
        // After a sign, all the digits are the year.
        (":+20261224T090000", None),
        // A name for the zone may have the line's own marks in it.
        (
            ";TZID=\"a;b:c\":20261224T090000",
            Some("2026-12-24 09:00:00"),
        ),
        (":20270229T090000Z", None),
        (":20261224T250000Z", None),
        (":20261224t090000Z", None),
        (":2026122aT090000Z", None),
    ] {
        assert_eq!(start(value).as_deref(), want, "{value}");
    }
}
