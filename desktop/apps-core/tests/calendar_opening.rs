//! Taking in `.ics` files: a file is shown first, and nothing of it is written, so none of its
//! reminders can show, until Add. Then Undo takes it back.

use chrono::{DateTime, TimeZone, Utc};
use pikko_apps_core::calendar::opening::{MAX_FILE_BYTES, Opening, SHOWN, read_file};
use pikko_apps_core::calendar::reminders;
use pikko_apps_core::calendar::*;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use uuid::Uuid;

/// Wednesday 23 December 2026, 9:00 UTC.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 9, 0, 0).unwrap()
}

struct Fixture {
    dir: TempDir,
    store: CalendarStore,
    calendar: Uuid,
    opening: Opening,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = CalendarStore::open(&dir.path().join("calendar")).unwrap();
    let calendar = store.calendars().unwrap()[0].id;
    Fixture {
        dir,
        store,
        calendar,
        opening: Opening::default(),
    }
}

impl Fixture {
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let file = self.dir.path().join(name);
        fs::write(&file, text).unwrap();
        file
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("calendar")
    }

    fn preview(&mut self, files: &[PathBuf]) -> Result<opening::Preview, String> {
        self.opening
            .preview(&self.store, self.calendar, files, now().timestamp())
    }

    fn add(&mut self) -> Option<opening::Added> {
        self.opening.add(&self.store, now().timestamp()).unwrap()
    }

    fn titles(&self) -> Vec<String> {
        let c = self.store.calendar(self.calendar).unwrap();
        c.events.into_iter().map(|e| e.title).collect()
    }

    fn on_disk(&self) -> Vec<Vec<u8>> {
        let mut all: Vec<_> = fs::read_dir(self.root().join("calendars"))
            .unwrap()
            .map(|e| fs::read(e.unwrap().path()).unwrap())
            .collect();
        all.sort();
        all
    }
}

const HOLIDAYS: &str = "BEGIN:VCALENDAR
BEGIN:VEVENT
UID:a
SUMMARY:Office party
DTSTART:20261224T120000Z
DTEND:20261224T140000Z
BEGIN:VALARM
TRIGGER:-PT10M
END:VALARM
END:VEVENT
BEGIN:VEVENT
UID:b
SUMMARY:Last year
DTSTART;VALUE=DATE:20251224
BEGIN:VALARM
TRIGGER:-PT10M
END:VALARM
END:VEVENT
BEGIN:VEVENT
UID:c
SUMMARY:Every hour
DTSTART:20261222T120000Z
RRULE:FREQ=HOURLY
END:VEVENT
BEGIN:VEVENT
UID:d
SUMMARY:No start
END:VEVENT
END:VCALENDAR";

const ONE: &str = "BEGIN:VCALENDAR
BEGIN:VEVENT
UID:a
SUMMARY:Office party
DTSTART:20261224T120000Z
DTEND:20261224T140000Z
END:VEVENT
END:VCALENDAR";

#[test]
fn a_file_shown_writes_nothing_and_no_reminder_of_it_can_show() {
    let mut f = fixture();
    let file = f.file("holidays.ics", HOLIDAYS);
    let before = f.on_disk();
    let shown = f.preview(std::slice::from_ref(&file)).unwrap();
    assert_eq!(
        shown.message,
        "Add 3 events to your calendar? 1 event couldn't be read."
    );
    assert_eq!(shown.adds, 3);
    let titles: Vec<&str> = shown.events.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["Office party", "Last year", "Every hour"]);
    assert!(f.opening.is_held());

    assert_eq!(f.on_disk(), before);
    assert!(f.titles().is_empty());
    assert!(reminders::events(&f.root()).unwrap().is_empty());
    let soon = now() + chrono::TimeDelta::days(2);
    let due = f.store.reminders_due(now(), soon, &chrono_tz::UTC).unwrap();
    assert!(due.is_empty());

    // Closed without Add: still nothing, and Add then adds nothing.
    f.opening.forget();
    assert!(f.add().is_none());
    assert_eq!(f.on_disk(), before);
}

#[test]
fn add_adds_what_was_shown_once_and_undo_takes_it_back() {
    let mut f = fixture();
    let file = f.file("holidays.ics", HOLIDAYS);
    f.preview(std::slice::from_ref(&file)).unwrap();
    // The file changes after it was shown: what was shown is added.
    fs::write(&file, ONE.replace("Office party", "Something else")).unwrap();
    let done = f.add().unwrap();
    assert_eq!(done.message, "Added 3 events. 1 event couldn't be read.");
    assert_eq!(done.added, 3);
    assert_eq!(done.new.len(), 3);
    assert_eq!(f.titles(), ["Office party", "Last year", "Every hour"]);
    assert_eq!(reminders::events(&f.root()).unwrap().len(), 2);
    let soon = now() + chrono::TimeDelta::days(2);
    let due = f.store.reminders_due(now(), soon, &chrono_tz::UTC).unwrap();
    assert_eq!(due.len(), 1);
    assert!(f.add().is_none());

    f.opening.take_back(&f.store).unwrap();
    assert!(f.titles().is_empty());
    assert_eq!(f.opening.take_back(&f.store).unwrap(), None);
}

#[test]
fn a_file_shown_again_says_what_is_there_already() {
    let mut f = fixture();
    let file = f.file("holidays.ics", HOLIDAYS);
    f.preview(std::slice::from_ref(&file)).unwrap();
    f.add().unwrap();

    let notes = f.file("notes.ics", "Buy milk");
    let shown = f.preview(&[file, notes.clone()]).unwrap();
    assert_eq!(
        shown.message,
        "Nothing new: those 3 events are here already. 1 event couldn't be read. \
         notes.ics isn't a calendar file. Choose one whose name ends in .ics."
    );
    assert_eq!((shown.adds, shown.events.len()), (0, 0));
    assert!(!f.opening.is_held());
    assert!(f.add().is_none());

    assert!(f.preview(&[notes]).is_err());
    let folder = f.dir.path().to_path_buf();
    assert!(f.preview(&[folder]).is_err());
    let gone = f.preview(&[f.dir.path().join("gone.ics")]).unwrap_err();
    assert!(
        gone.starts_with("Calendar couldn't open gone.ics."),
        "{gone}"
    );
}

#[test]
fn what_is_different_from_the_file_is_said_before_and_after() {
    let mut f = fixture();
    f.preview(&[f.file("one.ics", ONE)]).unwrap();
    f.add().unwrap();
    let moved = f.file("moved.ics", &ONE.replace("T12", "T11"));
    let shown = f.preview(&[moved]).unwrap();
    assert_eq!(
        shown.message,
        "There is nothing to add. 1 event is here already with other details, and won't be changed."
    );
    let odd = ONE.replace("UID:a", "UID:b").replace(
        "DTSTART:20261224T120000Z\nDTEND:20261224T140000Z",
        "DTSTART;TZID=Mars:20261224T120000\nBEGIN:VALARM\nACTION:DISPLAY\nTRIGGER:PT5M\nEND:VALARM\n\
         BEGIN:VALARM\nACTION:NONE\nTRIGGER;VALUE=DATE-TIME:19760401T005545Z\nEND:VALARM",
    );
    let shown = f.preview(&[f.file("odd.ics", &odd)]).unwrap();
    assert_eq!(
        shown.message,
        "Add 1 event to your calendar? The time zone of 1 event isn't known, so it is at your own \
         time. 1 event has a reminder Calendar can't show."
    );
    assert_eq!(
        f.add().unwrap().message,
        "Added 1 event. The time zone of 1 event isn't known, so it is at your own time. \
         1 event has a reminder Calendar can't show."
    );
}

#[test]
fn a_file_with_too_many_events_adds_none() {
    let mut f = fixture();
    let one = |i: usize| format!("BEGIN:VEVENT\nUID:{i}\nDTSTART:20261224T120000Z\nEND:VEVENT\n");
    let events: String = (0..10_001).map(one).collect();
    let file = f.file(
        "many.ics",
        &format!("BEGIN:VCALENDAR\n{events}END:VCALENDAR"),
    );
    assert_eq!(
        f.preview(&[file]).unwrap_err(),
        "many.ics has more than 10,000 events, which is too many for Calendar. Nothing in it was added."
    );
    assert!(f.add().is_none());
    assert!(f.titles().is_empty());
}

#[test]
fn a_preview_lists_the_first_events_only() {
    let mut f = fixture();
    let one = |i: usize| {
        format!("BEGIN:VEVENT\nUID:{i}\nSUMMARY:E{i}\nDTSTART:20261224T120000Z\nEND:VEVENT\n")
    };
    let events: String = (0..SHOWN + 5).map(one).collect();
    let file = f.file(
        "many.ics",
        &format!("BEGIN:VCALENDAR\n{events}END:VCALENDAR"),
    );
    let shown = f.preview(&[file]).unwrap();
    assert_eq!((shown.adds, shown.events.len()), (SHOWN + 5, SHOWN));
}

#[test]
fn a_file_too_big_is_not_read() {
    let f = fixture();
    let big = f.dir.path().join("big.ics");
    let file = fs::File::create(&big).unwrap();
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    assert_eq!(
        read_file(&big).unwrap_err(),
        "big.ics is too big for Calendar."
    );
    let small = f.file("small.ics", ONE);
    assert_eq!(read_file(&small).unwrap(), ONE.as_bytes());
    assert!(read_file(Path::new("/dev/zero")).is_err());
}
