use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use pikko_apps_core::calendar::reminders::{self, Seen, notices};
use pikko_apps_core::calendar::*;
use tempfile::tempdir;
use uuid::Uuid;

const DUBAI: Tz = chrono_tz::Asia::Dubai;
const KOLKATA: Tz = chrono_tz::Asia::Kolkata;

/// In Dubai, in December 2026. The 23rd is a Wednesday.
fn at(day: u32, h: u32, min: u32) -> DateTime<Utc> {
    let local = DUBAI.with_ymd_and_hms(2026, 12, day, h, min, 0);
    local.unwrap().with_timezone(&Utc)
}

/// An hour, with a reminder ten minutes before.
fn event(title: &str, start: DateTime<Utc>) -> (Uuid, Event) {
    let start = start.naive_utc();
    let when = When::Timed {
        start,
        end: start + TimeDelta::hours(1),
        zone: Zone::Utc,
    };
    let mut e = Event::new(title, when, 0);
    e.reminders = vec![10];
    (Uuid::nil(), e)
}

/// Every day from `start` on.
fn daily(title: &str, start: DateTime<Utc>) -> (Uuid, Event) {
    let (id, mut e) = event(title, start);
    e.repeat = Repeat::Rule(Rule::every(Freq::Daily));
    (id, e)
}

/// A whole day, with a reminder at 9:00 the day before.
fn whole(title: &str, day: u32) -> (Uuid, Event) {
    let start = NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
    let end = start.succ_opt().unwrap();
    let mut e = Event::new(title, When::AllDay { start, end }, 0);
    e.reminders = vec![15 * 60];
    (Uuid::nil(), e)
}

/// What the program does each time it wakes: the titles that are shown now.
fn look(seen: &mut Seen, events: &[(Uuid, Event)], now: DateTime<Utc>, zone: &Tz) -> Vec<String> {
    let due = seen.due(events, now, zone);
    let shown = due.iter().map(|d| d.occurrence.title.clone()).collect();
    seen.mark(&due);
    seen.done(now, zone);
    shown
}

/// As it comes back from the disk.
fn again(seen: &Seen) -> Seen {
    serde_json::from_slice(&serde_json::to_vec(seen).unwrap()).unwrap()
}

#[test]
fn each_is_shown_once_and_only_when_its_time_comes() {
    let events = [
        event("Dentist", at(23, 14, 30)),
        event("Piano", at(23, 18, 0)),
    ];
    let mut seen = Seen::new(at(23, 9, 0), &DUBAI);
    assert_eq!(seen.next(&events, at(23, 9, 0), &DUBAI), at(23, 14, 20));
    assert!(look(&mut seen, &events, at(23, 14, 19), &DUBAI).is_empty());
    assert_eq!(
        look(&mut seen, &events, at(23, 14, 20), &DUBAI),
        ["Dentist"]
    );
    let mut seen = again(&seen);
    assert_eq!(seen.next(&events, at(23, 14, 20), &DUBAI), at(23, 17, 50));
    assert!(look(&mut seen, &events, at(23, 14, 21), &DUBAI).is_empty());
    assert_eq!(look(&mut seen, &events, at(23, 17, 50), &DUBAI), ["Piano"]);
    let far = seen.next(&events, at(23, 17, 50), &DUBAI) - at(23, 17, 50);
    assert!(far > TimeDelta::days(50), "nothing to wake for: {far}");
}

#[test]
fn those_missed_while_it_was_off_are_shown_and_very_old_ones_arent() {
    let mut seen = Seen::new(at(1, 9, 0), &DUBAI);
    let events = [
        event("Dentist", at(2, 14, 30)),
        event("Piano", at(20, 18, 0)),
    ];
    assert_eq!(
        look(&mut again(&seen), &events, at(23, 9, 0), &DUBAI),
        ["Dentist", "Piano"]
    );
    let late = at(23, 9, 0) + TimeDelta::days(20);
    assert_eq!(look(&mut seen, &events, late, &DUBAI), ["Piano"]);
}

#[test]
fn one_made_after_its_reminders_time_is_shown_at_once_until_it_starts() {
    let mut seen = Seen::new(at(23, 9, 0), &DUBAI);
    look(&mut seen, &[], at(23, 14, 55), &DUBAI);
    let events = [event("Dentist", at(23, 15, 0))];
    let mut late = again(&seen);
    assert_eq!(late.next(&events, at(23, 14, 55), &DUBAI), at(23, 14, 55));
    assert_eq!(
        look(&mut late, &events, at(23, 14, 55), &DUBAI),
        ["Dentist"]
    );
    let mut late = again(&late);
    assert!(look(&mut late, &events, at(23, 14, 56), &DUBAI).is_empty());
    assert!(late.next(&events, at(23, 14, 56), &DUBAI) > at(24, 0, 0));
    // By its start it is too late.
    assert!(look(&mut again(&seen), &events, at(23, 15, 0), &DUBAI).is_empty());
}

#[test]
fn one_that_is_moved_closer_is_shown_at_once() {
    let mut seen = Seen::new(at(23, 9, 0), &DUBAI);
    let (id, mut dentist) = event("Dentist", at(24, 9, 0));
    look(&mut seen, &[(id, dentist.clone())], at(23, 14, 0), &DUBAI);
    dentist.when = event("", at(23, 14, 5)).1.when;
    let events = [(id, dentist)];
    assert_eq!(look(&mut seen, &events, at(23, 14, 1), &DUBAI), ["Dentist"]);
    assert!(look(&mut seen, &events, at(23, 14, 2), &DUBAI).is_empty());
}

#[test]
fn a_late_one_is_only_for_the_next_time_and_only_if_nothing_was_shown_for_it() {
    // Three days before, every day: only the next of them, not the two after it.
    let (id, mut standup) = daily("Standup", at(1, 9, 0));
    standup.reminders = vec![3 * 24 * 60, 10];
    let events = [(id, standup)];
    let mut seen = Seen::new(at(23, 12, 0), &DUBAI);
    let due = seen.due(&events, at(23, 12, 0), &DUBAI);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].occurrence.starts(&DUBAI), at(24, 9, 0));
    look(&mut seen, &events, at(23, 12, 0), &DUBAI);
    // A new reminder, for an event they already heard of.
    let (id, mut dentist) = event("Dentist", at(23, 15, 0));
    dentist.reminders = vec![60];
    let mut seen = Seen::new(at(23, 13, 0), &DUBAI);
    let before = [(id, dentist.clone())];
    assert_eq!(look(&mut seen, &before, at(23, 14, 0), &DUBAI).len(), 1);
    look(&mut seen, &before, at(23, 14, 40), &DUBAI);
    dentist.reminders = vec![30];
    assert!(look(&mut seen, &[(id, dentist)], at(23, 14, 40), &DUBAI).is_empty());
}

#[test]
fn a_clock_that_is_set_back_shows_nothing_twice_and_misses_nothing() {
    let events = [event("Dentist", at(23, 14, 30))];
    let mut seen = Seen::new(at(23, 9, 0), &DUBAI);
    assert_eq!(
        look(&mut seen, &events, at(23, 14, 40), &DUBAI),
        ["Dentist"]
    );
    assert!(look(&mut seen, &events, at(23, 13, 0), &DUBAI).is_empty());
    let events = [events[0].clone(), event("Call", at(23, 13, 40))];
    assert_eq!(seen.next(&events, at(23, 13, 0), &DUBAI), at(23, 13, 30));
    assert_eq!(look(&mut seen, &events, at(23, 14, 40), &DUBAI), ["Call"]);
}

#[test]
fn a_clock_that_was_wrong_for_a_while_changes_nothing() {
    let events = [
        daily("Standup", at(1, 9, 0)),
        event("Dentist", at(23, 14, 30)),
    ];
    let mut seen = Seen::new(at(22, 12, 0), &DUBAI);
    assert_eq!(look(&mut seen, &events, at(23, 9, 0), &DUBAI), ["Standup"]);
    // It starts in the year 2020, until the network says what time it is.
    let wrong = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
    assert!(look(&mut seen, &events, wrong, &DUBAI).is_empty());
    let mut seen = again(&seen);
    let shown = look(&mut seen, &events, at(23, 9, 5), &DUBAI);
    assert!(!shown.contains(&"Dentist".to_string()));
    // It is ten years ahead: today's are still shown today.
    let ahead = Utc.with_ymd_and_hms(2036, 1, 1, 0, 0, 0).unwrap();
    look(&mut seen, &events, ahead, &DUBAI);
    assert!(look(&mut seen, &events, at(23, 9, 10), &DUBAI).is_empty());
    assert_eq!(
        look(&mut seen, &events, at(23, 14, 20), &DUBAI),
        ["Dentist"]
    );
}

#[test]
fn a_whole_day_moves_with_the_time_zone() {
    // At 9:00 on the 23rd, wherever the person is.
    let events = [
        whole("Asha's birthday", 24),
        event("Dentist", at(23, 14, 30)),
    ];
    // It is 8:00 in Dubai when they are in Kolkata, where it is 9:30 already.
    let mut seen = Seen::new(at(22, 12, 0), &DUBAI);
    assert!(look(&mut seen, &events, at(23, 8, 0), &DUBAI).is_empty());
    let mut seen = again(&seen);
    assert_eq!(
        look(&mut seen, &events, at(23, 8, 0), &KOLKATA),
        ["Asha's birthday"]
    );
    // Back in Dubai 9:00 comes again.
    assert!(look(&mut seen, &events, at(23, 8, 1), &DUBAI).is_empty());
    assert!(look(&mut seen, &events, at(23, 9, 0), &DUBAI).is_empty());
    // A new time zone doesn't show again what was shown late in the old one.
    let mut seen = Seen::new(at(23, 12, 0), &DUBAI);
    let birthday = &events[..1];
    assert_eq!(look(&mut seen, birthday, at(23, 12, 0), &DUBAI).len(), 1);
    assert!(look(&mut seen, birthday, at(23, 12, 0), &KOLKATA).is_empty());
}

/// Title and words of what is shown at `now`.
fn said(
    events: &[(Uuid, Event)],
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Vec<(String, String)> {
    let due = Seen::new(since, &DUBAI).due(events, now, &DUBAI);
    let all = due.len();
    let notices = notices(due, now, &DUBAI, false);
    assert_eq!(
        notices.iter().map(|n| n.of.len()).sum::<usize>(),
        all,
        "each is in one of them"
    );
    notices.into_iter().map(|n| (n.title, n.body)).collect()
}

#[test]
fn it_says_when_the_event_starts() {
    let said = |e: (Uuid, Event), now: DateTime<Utc>| said(&[e], at(1, 0, 0), now)[0].1.clone();
    let now = at(23, 14, 20);
    let ahead = |start: DateTime<Utc>| {
        let (id, mut e) = event("Dentist", start);
        e.reminders = vec![3 * 24 * 60];
        (id, e)
    };
    assert_eq!(
        said(event("Dentist", at(23, 14, 30)), now),
        "Starts at 14:30"
    );
    assert_eq!(
        said(event("Dentist", at(23, 14, 20)), now),
        "Starts at 14:20"
    );
    assert_eq!(
        said(event("Dentist", at(23, 14, 10)), now),
        "Started at 14:10"
    );
    assert_eq!(
        said(event("Dentist", at(22, 9, 5)), now),
        "Started yesterday at 9:05"
    );
    assert_eq!(
        said(event("Dentist", at(21, 9, 5)), now),
        "Started on Monday 21 December at 9:05"
    );
    assert_eq!(said(ahead(at(24, 9, 0)), now), "Starts tomorrow at 9:00");
    assert_eq!(
        said(ahead(at(25, 9, 0)), now),
        "Starts on Friday 25 December at 9:00"
    );
    assert_eq!(said(whole("Asha's birthday", 24), now), "Tomorrow");
    assert_eq!(said(whole("Asha's birthday", 23), now), "Today");
    assert_eq!(
        said(whole("Asha's birthday", 21), now),
        "Monday 21 December"
    );
    let due = Seen::new(at(23, 9, 0), &DUBAI).due(&[event("Dentist", at(23, 14, 30))], now, &DUBAI);
    assert_eq!(notices(due, now, &DUBAI, true)[0].body, "Starts at 2:30 PM");
}

#[test]
fn an_event_is_there_once_and_many_are_one_list() {
    let own = |title: &str, body: &str| (title.to_string(), body.to_string());
    let events = [
        daily("Standup", at(1, 9, 0)),
        event("", at(22, 11, 0)),
        event("Piano\nlesson", at(23, 9, 10)),
    ];
    // Three standups were missed.
    assert_eq!(
        said(&events, at(20, 12, 0), at(23, 9, 2)),
        [
            own("No title", "Started yesterday at 11:00"),
            own("Standup", "Started at 9:00"),
            own("Piano lesson", "Starts at 9:10"),
        ]
    );
    let mut events = events.to_vec();
    events.push(whole("Asha's birthday", 24));
    assert_eq!(
        said(&events, at(20, 12, 0), at(23, 9, 2)),
        [own(
            "4 reminders",
            "Standup: started at 9:00\nPiano lesson: starts at 9:10\nAsha's birthday: tomorrow\nNo title: started yesterday at 11:00"
        )]
    );
    events.extend((1..=5).map(|i| event(&"long ".repeat(40), at(i, 9, 0))));
    let (title, body) = said(&events, at(1, 0, 0), at(23, 9, 2)).remove(0);
    assert_eq!(title, "9 reminders");
    assert_eq!(body.lines().last(), Some("And 3 more."));
    assert_eq!(body.lines().count(), 7);
    assert!(body.chars().count() < 1000, "{body}");
}

#[test]
fn only_events_with_a_reminder_are_read_and_nothing_is_made() {
    let tmp = tempdir().unwrap();
    assert!(reminders::events(tmp.path()).is_err());
    let store = CalendarStore::open(tmp.path()).unwrap();
    let calendar = store.calendars().unwrap()[0].id;
    let (_, mut dentist) = event("Dentist", at(23, 14, 30));
    dentist.notes = "Bring the card".into();
    let (_, mut walk) = event("Walk", at(23, 14, 30));
    walk.reminders.clear();
    store.add(calendar, &dentist).unwrap();
    store.add(calendar, &walk).unwrap();
    let read = reminders::events(tmp.path()).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!((read[0].0, read[0].1.title.as_str()), (calendar, "Dentist"));
    assert_eq!(read[0].1.notes, "");
}

#[test]
fn a_file_made_to_break_it_stops_none_of_the_others() {
    let tmp = tempdir().unwrap();
    let store = CalendarStore::open(tmp.path()).unwrap();
    let calendar = store.calendars().unwrap()[0].id;
    let alarm = |before: &str| format!("BEGIN:VALARM\nTRIGGER:{before}\nEND:VALARM\n");
    let bad = [
        "DTSTART:20261223T100000Z\nRRULE:FREQ=YEARLY;INTERVAL=260116\n",
        "DTSTART:20261223T100000Z\nDURATION:P99999999D\n",
        "DTSTART:00010101T000000Z\nDTEND:99980101T000000Z\nRRULE:FREQ=DAILY\n",
        "DTSTART:20200210T090000Z\nRRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30\n",
    ];
    let mut events = String::new();
    for (i, lines) in bad.iter().enumerate() {
        let alarms: String = (0..200).map(|m| alarm(&format!("-PT{m}M"))).collect();
        events += &format!(
            "BEGIN:VEVENT\nUID:{i}\n{lines}{alarms}{}END:VEVENT\n",
            alarm("-P99999999999999W")
        );
    }
    let file = format!("BEGIN:VCALENDAR\n{events}END:VCALENDAR\n");
    let done = store.import_ics(calendar, file.as_bytes(), 0).unwrap();
    assert_eq!((done.added, done.skipped), (3, 1));
    store
        .add(calendar, &event("Dentist", at(23, 9, 30)).1)
        .unwrap();
    let events = reminders::events(tmp.path()).unwrap();
    let mut seen = Seen::new(at(23, 9, 0), &DUBAI);
    look(&mut seen, &events, at(23, 9, 0), &DUBAI);
    assert_eq!(seen.next(&events, at(23, 9, 0), &DUBAI), at(23, 9, 20));
    assert!(look(&mut seen, &events, at(23, 9, 20), &DUBAI).contains(&"Dentist".to_string()));
    // Each of them is shown once, however many there are.
    let mut now = at(23, 9, 20);
    for _ in 0..60 {
        let next = seen.next(&events, now, &DUBAI);
        assert!(next > now, "again at {next}");
        look(&mut seen, &events, next, &DUBAI);
        now = next;
    }
}
