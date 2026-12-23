use chrono::{NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use pikko_apps_core::calendar::edit::*;
use pikko_apps_core::calendar::*;
use pikko_apps_core::ical;
use tempfile::tempdir;
use uuid::Uuid;

const BERLIN: Tz = chrono_tz::Europe::Berlin;
const DUBAI: Tz = chrono_tz::Asia::Dubai;

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, m, d).unwrap()
}

fn at(m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
    day(m, d).and_hms_opt(h, min, 0).unwrap()
}

/// Half an hour in Berlin.
fn event(start: NaiveDateTime, rule: Option<Rule>) -> Event {
    let when = When::Timed {
        start,
        end: start + TimeDelta::minutes(30),
        zone: Zone::Named("Europe/Berlin".into()),
    };
    let mut e = Event::new("Piano", when, 5);
    e.repeat = rule.map_or(Repeat::Never, Repeat::Rule);
    e
}

fn weekly(days: &[Weekday]) -> Rule {
    let mut rule = Rule::every(Freq::Weekly);
    rule.by_day = days.iter().map(|d| (None, *d)).collect();
    rule
}

/// The days and times `e` is on in 2027, in its own zone.
fn starts(e: &Event) -> Vec<NaiveDateTime> {
    let from = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
    let to = Utc.with_ymd_and_hms(2028, 1, 1, 0, 0, 0).unwrap();
    let on = occurrences_of(Uuid::nil(), e, from, to, &BERLIN);
    on.iter().map(|o| o.instance).collect()
}

#[test]
fn a_wall_is_the_persons_own_clock() {
    let span = |from: NaiveDateTime, to: NaiveDateTime| Span::Timed {
        start: Utc.from_utc_datetime(&from),
        end: Utc.from_utc_datetime(&to),
    };
    let w = wall(&span(at(1, 4, 21, 30), at(1, 4, 22, 0)), &DUBAI);
    assert_eq!((w.first, w.last), (day(1, 5), day(1, 5)));
    assert_eq!((w.start, w.end), (90, 120));
    // One that ends at midnight isn't on the next day.
    let w = wall(&span(at(1, 4, 18, 0), at(1, 4, 20, 0)), &DUBAI);
    assert_eq!((w.first, w.last, w.end), (day(1, 4), day(1, 4), 1440));
    let w = wall(&span(at(1, 4, 20, 0), at(1, 4, 20, 0)), &DUBAI);
    assert_eq!((w.first, w.last), (day(1, 5), day(1, 5)));
    assert_eq!((w.start, w.end), (0, 0));
    let whole = Span::AllDay {
        start: day(1, 4),
        end: day(1, 7),
    };
    let w = wall(&whole, &DUBAI);
    assert_eq!((w.all_day, w.first, w.last), (true, day(1, 4), day(1, 6)));
}

#[test]
fn a_simple_way_to_repeat_is_one_of_the_forms() {
    use Weekday::*;
    // Monday 4 January.
    let start = at(1, 4, 9, 0);
    let every = |freq, interval| Rule {
        interval,
        ..Rule::every(freq)
    };
    let week = [Mon, Tue, Wed, Thu, Fri];
    for (rule, choice) in [
        (every(Freq::Daily, 1), Choice::Daily),
        (every(Freq::Daily, 2), Choice::Other),
        (weekly(&[]), Choice::Weekly),
        (weekly(&[Mon]), Choice::Weekly),
        (weekly(&[Tue]), Choice::Other),
        (weekly(&[Mon, Wed]), Choice::Other),
        (weekly(&week), Choice::Weekdays),
        (every(Freq::Weekly, 2), Choice::TwoWeeks),
        (every(Freq::Monthly, 1), Choice::Monthly),
        (every(Freq::Monthly, 3), Choice::Other),
        (
            Rule {
                by_month_day: vec![4],
                ..every(Freq::Monthly, 1)
            },
            Choice::Monthly,
        ),
        (
            Rule {
                by_month_day: vec![-1],
                ..every(Freq::Monthly, 1)
            },
            Choice::Other,
        ),
        (
            Rule {
                by_day: vec![(Some(1), Mon)],
                ..every(Freq::Monthly, 1)
            },
            Choice::Other,
        ),
        (
            Rule {
                by_month: Some(1),
                ..every(Freq::Yearly, 1)
            },
            Choice::Yearly,
        ),
        (
            Rule {
                by_month: Some(2),
                ..every(Freq::Yearly, 1)
            },
            Choice::Other,
        ),
        (
            Rule {
                count: Some(3),
                ..every(Freq::Daily, 1)
            },
            Choice::Other,
        ),
    ] {
        let e = event(start, Some(rule));
        assert_eq!(draft(&e, &BERLIN).repeat, choice, "{:?}", e.repeat);
    }
}

#[test]
fn what_the_form_leaves_alone_stays_as_it_was() {
    let mut rule = weekly(&[Weekday::Mon]);
    // Before the time of the day: the last one is a week earlier.
    rule.until = Some(Until::Utc(Utc.from_utc_datetime(&at(1, 25, 0, 0))));
    let mut e = event(at(1, 4, 9, 0), Some(rule));
    e.except = vec![at(1, 11, 9, 0)];
    let mut form = draft(&e, &DUBAI);
    assert_eq!(form.until, Some(day(1, 24)));
    form.title = " Piano lesson ".into();
    form.reminders = vec![15];
    let new = changed(&e, &form, &DUBAI, 9).unwrap();
    let mut want = e.clone();
    want.title = "Piano lesson".into();
    want.reminders = vec![15];
    want.updated = 9;
    assert_eq!(new, want);
}

#[test]
fn a_new_time_keeps_the_zone_and_what_was_taken_out() {
    let mut rule = weekly(&[Weekday::Mon]);
    rule.until = Some(Until::Utc(Utc.from_utc_datetime(&at(1, 25, 8, 0))));
    let mut e = event(at(1, 4, 9, 0), Some(rule));
    e.except = vec![at(1, 11, 9, 0)];
    let mut form = draft(&e, &DUBAI);
    // 9:00 in Berlin is noon in Dubai.
    assert_eq!((form.wall.start, form.until), (720, Some(day(1, 25))));
    form.wall.start = 780;
    form.wall.end = 840;
    let new = changed(&e, &form, &DUBAI, 9).unwrap();
    assert_eq!(
        starts(&new),
        [at(1, 4, 10, 0), at(1, 18, 10, 0), at(1, 25, 10, 0)]
    );
    assert_eq!(
        new.when,
        When::Timed {
            start: at(1, 4, 10, 0),
            end: at(1, 4, 11, 0),
            zone: Zone::Named("Europe/Berlin".into()),
        }
    );
    // A day later, it repeats on that day.
    form.wall.first = day(1, 5);
    form.wall.last = day(1, 5);
    let new = changed(&e, &form, &DUBAI, 9).unwrap();
    assert_eq!(starts(&new), [at(1, 5, 10, 0), at(1, 19, 10, 0)]);
}

#[test]
fn another_way_to_repeat_lasts_to_the_end_of_its_last_day() {
    let e = event(at(1, 4, 9, 0), None);
    let mut form = draft(&e, &BERLIN);
    form.repeat = Choice::TwoWeeks;
    form.until = Some(day(2, 1));
    let new = changed(&e, &form, &BERLIN, 9).unwrap();
    let want = [at(1, 4, 9, 0), at(1, 18, 9, 0), at(2, 1, 9, 0)];
    assert_eq!(starts(&new), want);
    assert_eq!(draft(&new, &BERLIN).until, Some(day(2, 1)));
    // Written to a file and read again, it is the same.
    let read = ical::read(ical::write("x", std::slice::from_ref(&new)).as_bytes(), 0);
    assert_eq!(starts(&read.events[0]), want);
    // Without a repeat, nothing stays taken out.
    let mut taken = new;
    taken.except = vec![at(1, 4, 9, 0)];
    form.repeat = Choice::Never;
    form.until = None;
    let once = changed(&taken, &form, &BERLIN, 9).unwrap();
    assert_eq!(starts(&once), [at(1, 4, 9, 0)]);
}

#[test]
fn a_last_day_takes_the_place_of_a_number_of_times() {
    let mut rule = Rule::every(Freq::Daily);
    rule.count = Some(10);
    let e = event(at(1, 4, 9, 0), Some(rule));
    let mut form = draft(&e, &BERLIN);
    form.wall.start = 600;
    form.wall.end = 630;
    let moved = changed(&e, &form, &BERLIN, 9).unwrap();
    assert_eq!(starts(&moved).len(), 10);
    form.until = Some(day(1, 6));
    let shorter = changed(&e, &form, &BERLIN, 9).unwrap();
    assert_eq!(starts(&shorter).len(), 3);
    assert!(matches!(&shorter.repeat, Repeat::Rule(r) if r.count.is_none()));
}

#[test]
fn whole_days_and_times_turn_into_each_other() {
    let mut e = event(at(1, 4, 9, 0), Some(weekly(&[])));
    e.except = vec![at(1, 11, 9, 0)];
    let mut form = draft(&e, &BERLIN);
    form.until = Some(day(1, 18));
    form.wall.all_day = true;
    form.wall.last = day(1, 5);
    let days = changed(&e, &form, &BERLIN, 9).unwrap();
    assert_eq!(
        days.when,
        When::AllDay {
            start: day(1, 4),
            end: day(1, 6)
        }
    );
    assert_eq!(starts(&days), [at(1, 4, 0, 0), at(1, 18, 0, 0)]);
    let mut form = draft(&days, &DUBAI);
    form.wall.all_day = false;
    form.wall.last = day(1, 4);
    form.wall.start = 600;
    form.wall.end = 660;
    let times = changed(&days, &form, &DUBAI, 9).unwrap();
    assert_eq!(starts(&times), [at(1, 4, 10, 0), at(1, 18, 10, 0)]);
    assert!(matches!(times.when, When::Timed { zone: Zone::Named(z), .. } if z == "Asia/Dubai"));
}

#[test]
fn a_repeat_that_makes_no_sense_is_refused() {
    let form = |e: &Event, set: &dyn Fn(&mut Draft)| {
        let mut form = draft(e, &BERLIN);
        set(&mut form);
        changed(e, &form, &BERLIN, 9).map(|_| ())
    };
    // A Saturday.
    let e = event(at(1, 9, 9, 0), None);
    assert_eq!(
        form(&e, &|f| f.repeat = Choice::Weekdays),
        Err(Refused::NotAWeekday)
    );
    let soon = |f: &mut Draft| {
        f.repeat = Choice::Daily;
        f.until = Some(day(1, 8));
    };
    assert_eq!(form(&e, &soon), Err(Refused::StopsTooSoon));

    let e = event(at(1, 4, 9, 0), Some(weekly(&[Weekday::Mon, Weekday::Wed])));
    let move_to = |d: u32| {
        move |f: &mut Draft| {
            f.wall.first = day(1, d);
            f.wall.last = day(1, d);
        }
    };
    assert_eq!(form(&e, &move_to(5)), Err(Refused::NotOneOfItsDays));
    assert_eq!(form(&e, &move_to(6)), Ok(()));

    let mut e = event(at(1, 4, 9, 0), None);
    e.repeat = Repeat::Unsupported("FREQ=HOURLY".into());
    assert_eq!(form(&e, &|f| f.title = "x".into()), Err(Refused::Fixed));
}

#[test]
fn one_repeat_is_changed_alone_in_one_write() {
    let tmp = tempdir().unwrap();
    let store = CalendarStore::open(tmp.path()).unwrap();
    let cal = store.calendars().unwrap()[0].id;
    let mut e = event(at(1, 4, 9, 0), Some(weekly(&[])));
    e.extras = vec![Line("URL:https://example.com".into())];
    store.add(cal, &e).unwrap();
    let second = at(1, 11, 9, 0);
    assert!(is_on(&e, second, &BERLIN) && !is_on(&e, at(1, 12, 9, 0), &BERLIN));

    let one = alone(&e, second, 7);
    let mut form = draft(&one, &BERLIN);
    assert_eq!((form.wall.first, form.repeat), (day(1, 11), Choice::Never));
    form.wall.start = 660;
    form.wall.end = 690;
    let one = changed(&one, &form, &BERLIN, 7).unwrap();
    store.take_out(cal, &e.uid, second, Some(&one)).unwrap();
    let kept = store.calendar(cal).unwrap().events;
    assert_eq!(kept.len(), 2);
    assert!(!is_on(&kept[0], second, &BERLIN));
    assert_eq!(starts(&kept[1]), [at(1, 11, 11, 0)]);
    assert_eq!(kept[1].extras, [Line("URL:https://example.com".into())]);

    // Taken out twice is taken out once, and an event that can't be kept changes nothing.
    store.take_out(cal, &e.uid, second, None).unwrap();
    let mut long = one;
    long.title = "x".repeat(MAX_TITLE + 1);
    let third = at(1, 18, 9, 0);
    assert!(store.take_out(cal, &e.uid, third, Some(&long)).is_err());
    assert_eq!(store.calendar(cal).unwrap().events, kept);
}

#[test]
fn a_changed_repeat_is_followed() {
    let e = event(at(1, 4, 9, 0), Some(weekly(&[])));
    let third = at(1, 18, 9, 0);
    let mut form = draft(&e, &BERLIN);
    form.wall.first = day(1, 5);
    form.wall.last = day(1, 5);
    form.wall.start = 600;
    form.wall.end = 660;
    let new = changed(&e, &form, &BERLIN, 9).unwrap();
    assert_eq!(followed(&e, &new, third, &BERLIN), at(1, 19, 10, 0));
    form.repeat = Choice::Monthly;
    let new = changed(&e, &form, &BERLIN, 9).unwrap();
    assert_eq!(followed(&e, &new, third, &BERLIN), at(1, 5, 10, 0));
}

#[test]
fn the_calendars_are_in_the_data_folder() {
    let folder = |xdg| here::folder(xdg, std::path::Path::new("/home/x"));
    assert_eq!(folder(Some("/d")).to_str(), Some("/d/pikko/calendar"));
    for none in [None, Some(""), Some("d")] {
        let want = Some("/home/x/.local/share/pikko/calendar");
        assert_eq!(folder(none).to_str(), want, "{none:?}");
    }
}

#[test]
fn an_import_can_be_taken_back() {
    let tmp = tempdir().unwrap();
    let store = CalendarStore::open(tmp.path()).unwrap();
    let cal = store.calendars().unwrap()[0].id;
    let mine = event(at(1, 4, 9, 0), None);
    store.add(cal, &mine).unwrap();
    let new = event(at(1, 5, 9, 0), None);
    let file = ical::write("Work", &[mine.clone(), new.clone()]);
    let done = store.import_ics(cal, file.as_bytes(), 7).unwrap();
    assert_eq!((done.added, done.already), (1, 1));
    assert_eq!(store.undo_import(cal, &[new]).unwrap(), 0);
    assert_eq!(store.calendar(cal).unwrap().events, [mine]);
}

#[test]
fn the_words_for_when() {
    let today = day(1, 4);
    let mut w = Wall {
        all_day: false,
        first: day(1, 7),
        last: day(1, 7),
        start: 870,
        end: 900,
    };
    let said = |w: &Wall, h12| (words::when(w, h12, today), words::times(w, h12, today));
    let both = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        said(&w, false),
        both("Thursday 7 January, 14:30 to 15:00", "14:30 to 15:00")
    );
    assert_eq!(said(&w, true).1, "2:30 PM to 3:00 PM");
    w.end = 1440;
    assert_eq!(said(&w, true).1, "2:30 PM to 12:00 AM");
    w.end = w.start;
    assert_eq!(said(&w, false).1, "14:30");
    w.last = NaiveDate::from_ymd_opt(2028, 1, 7).unwrap();
    assert_eq!(
        said(&w, false),
        both(
            "Thursday 7 January, 14:30 to Friday 7 January 2028, 14:30",
            "14:30 to Friday 7 January 2028, 14:30"
        )
    );
    w.all_day = true;
    w.last = day(1, 8);
    assert_eq!(
        said(&w, false),
        both(
            "Thursday 7 January to Friday 8 January, all day",
            "All day, until Friday 8 January"
        )
    );
    w.last = w.first;
    assert_eq!(
        said(&w, false),
        both("Thursday 7 January, all day", "All day")
    );
}

#[test]
fn the_words_for_how_it_repeats() {
    for (rule, want) in [
        ("FREQ=DAILY", "Every day"),
        ("FREQ=DAILY;INTERVAL=3", "Every 3 days"),
        ("FREQ=WEEKLY;BYDAY=MO", "Every week"),
        (
            "FREQ=WEEKLY;BYDAY=FR,TU,MO",
            "Every week on Monday, Tuesday and Friday",
        ),
        ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", "Every weekday"),
        ("FREQ=WEEKLY;INTERVAL=2", "Every 2 weeks"),
        ("FREQ=MONTHLY", "Every month on the 4th"),
        (
            "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=21",
            "Every 2 months on the 21st",
        ),
        ("FREQ=MONTHLY;BYMONTHDAY=-1", "Every month on the last day"),
        (
            "FREQ=MONTHLY;BYMONTHDAY=-2",
            "Every month on the second last day",
        ),
        (
            "FREQ=MONTHLY;BYDAY=2TU,-1FR",
            "Every month on the last Friday and the second Tuesday",
        ),
        ("FREQ=YEARLY", "Every year"),
        (
            "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH",
            "Every year on the fourth Thursday of November",
        ),
        ("FREQ=DAILY;COUNT=10", "Every day, 10 times"),
        (
            "FREQ=WEEKLY;UNTIL=20270201T080000Z",
            "Every week, until Monday 1 February",
        ),
        (
            "FREQ=WEEKLY;UNTIL=20280201T075959Z",
            "Every week, until Monday 31 January 2028",
        ),
        ("FREQ=HOURLY", ""),
    ] {
        let file = format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nDTSTART;TZID=Europe/Berlin:20270104T090000\nRRULE:{rule}\nEND:VEVENT\nEND:VCALENDAR"
        );
        let e = ical::read(file.as_bytes(), 0).events.remove(0);
        assert_eq!(words::repeats(&e, &BERLIN, day(1, 4)), want, "{rule}");
    }
}

#[test]
fn the_words_for_an_import() {
    let said = |added, already, skipped| {
        words::imported(&Imported {
            added,
            already,
            skipped,
            ..Imported::default()
        })
    };
    let odd = words::imported(&Imported {
        added: 4,
        different: 2,
        no_zone: 2,
        no_reminder: 2,
        ..Imported::default()
    });
    assert_eq!(
        odd,
        "Added 4 events. 2 events are here already with other details, and weren't changed. \
         The time zone of 2 events isn't known, so they are at your own time. \
         2 events have a reminder Calendar can't show."
    );
    assert_eq!(words::left(0), None);
    assert_eq!(
        words::left(2).unwrap(),
        "2 events that you changed since then were left."
    );
    assert_eq!(said(1, 0, 0), "Added 1 event.");
    assert_eq!(said(12, 0, 1), "Added 12 events. 1 event couldn't be read.");
    assert_eq!(said(2, 1, 0), "Added 2 events. 1 more was here already.");
    assert_eq!(said(0, 1, 0), "Nothing new: that event was here already.");
    assert_eq!(
        said(0, 3, 2),
        "Nothing new: those 3 events were here already. 2 events couldn't be read."
    );
    assert_eq!(said(0, 0, 2), "2 events couldn't be read.");
    assert_eq!(said(0, 0, 0), "There are no events in that file.");
}
