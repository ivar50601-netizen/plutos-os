//! The recordings: their list and names, what a crash leaves, and which microphone is used.

mod opusmaker;

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use chrono::{NaiveDate, NaiveDateTime};
use opusmaker::{HALF_SECOND, LEAD_IN, NO_TIME, opus, page};
use pikko_apps_core::recorder::{Finished, GONE, Recordings, microphones, pick, sound};
use tempfile::TempDir;

struct Place(TempDir);

impl Place {
    fn new() -> Place {
        Place(tempfile::tempdir().expect("a folder"))
    }
    fn folder(&self) -> PathBuf {
        self.0.path().join("Music/Recordings")
    }
    fn kept(&self) -> PathBuf {
        self.0.path().join("state/recorder.json")
    }
    fn open(&self) -> Recordings {
        let mut all = Recordings::open(self.folder(), self.kept());
        all.look().expect("the folder is read");
        while all.measure() {}
        all
    }
    fn put(&self, name: &str, bytes: &[u8], changed_s: u64) {
        fs::create_dir_all(self.folder()).expect("made");
        let mut f = File::create(self.folder().join(name)).expect("made");
        f.write_all(bytes).expect("written");
        f.set_modified(UNIX_EPOCH + Duration::from_secs(changed_s))
            .expect("set");
    }
    fn files(&self) -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(self.folder())
            .expect("a folder")
            .map(|e| e.expect("there").file_name().into_string().expect("text"))
            .collect();
        all.sort();
        all
    }
    /// A recording that the computer's power cut short, `bytes` into it.
    fn crash_after(&self, bytes: &[u8]) {
        let mut all = self.open();
        let mut f = all.begin(two_oclock()).expect("begun");
        f.write_all(bytes).expect("written");
    }
}

fn two_oclock() -> NaiveDateTime {
    let day = NaiveDate::from_ymd_opt(2026, 12, 22).expect("a day");
    day.and_hms_opt(14, 5, 30).expect("a time")
}

fn names(all: &Recordings) -> Vec<&str> {
    all.list().iter().map(|r| r.name.as_str()).collect()
}

fn length(file: &Path) -> Option<(u64, u64)> {
    let mut f = File::open(file).expect("there");
    sound(&mut f).expect("read").map(|s| (s.ms, s.end))
}

const NAME: &str = "Recording 2026-12-22 14.05.30";

#[test]
fn a_file_is_as_long_as_its_whole_pages() {
    let tmp = tempfile::tempdir().expect("a folder");
    let file = tmp.path().join("a.ogg");
    let read = |bytes: &[u8]| {
        fs::write(&file, bytes).expect("written");
        length(&file)
    };
    let (whole, three) = (opus(4), opus(3).len());
    assert_eq!(read(&whole), Some((2000, whole.len() as u64)));
    let cut_short = Some((1500, three as u64));
    for cut in [three, three + 1, three + 26, three + 40, whole.len() - 1] {
        assert_eq!(read(&whole[..cut]), cut_short, "cut at {cut}");
    }
    let mut damaged = whole.clone();
    damaged[three + 100] ^= 1;
    assert_eq!(read(&damaged), cut_short, "a page that is damaged");
    let mut untimed = opus(3);
    untimed.extend(page(NO_TIME, b"the middle of something long"));
    assert_eq!(read(&untimed), cut_short, "a page where nothing ends");
    // The biggest page there is, cut short: the one before it is far from the end.
    let mut big = opus(3);
    big.extend(&page(LEAD_IN + 4 * HALF_SECOND, &[1; 64_000])[..60_000]);
    assert_eq!(read(&big), cut_short, "a big page");
}

#[test]
fn what_isnt_a_recording_has_no_length() {
    let tmp = tempfile::tempdir().expect("a folder");
    let file = tmp.path().join("a.ogg");
    let other = page(0, b"\x01vorbis and so on");
    for bytes in [
        &b""[..],
        b"OggS",
        b"Only words.",
        &other,
        &page(0, b"OpusHead"),
    ] {
        fs::write(&file, bytes).expect("written");
        assert_eq!(length(&file), None, "{:?}", String::from_utf8_lossy(bytes));
    }
}

#[test]
fn a_recording_is_made_kept_and_listed() {
    let place = Place::new();
    let mut all = place.open();
    assert_eq!(names(&all), [""; 0]);
    assert!(
        !place.folder().exists(),
        "nothing is made before it records"
    );

    let mut f = all.begin(two_oclock()).expect("begun");
    assert_eq!(place.files(), [format!("{NAME}.ogg")]);
    f.write_all(&opus(5)).expect("written");
    all.look().expect("read");
    assert_eq!(names(&all), [""; 0], "not in the list while it records");
    let Finished::Saved(id) = all.finish() else {
        panic!("not saved");
    };
    all.measure();
    let r = &all.list()[0];
    assert_eq!((r.id, r.name.as_str(), r.ms), (id, NAME, Some(2500)));
    assert!(!r.rescued);
    let path = all.path_of(id).expect("there");
    assert_eq!(fs::read(path).expect("read"), opus(5));

    // Another one in the same second.
    let mut f = all.begin(two_oclock()).expect("begun");
    f.write_all(&opus(1)).expect("written");
    assert!(matches!(all.finish(), Finished::Saved(_)));
    let second = format!("{NAME} (2)");
    assert_eq!(names(&all), [second.as_str(), NAME]);
    assert!(place.open().list().iter().all(|r| !r.rescued));
}

#[test]
fn a_recording_without_sound_leaves_no_file() {
    let place = Place::new();
    let mut all = place.open();
    for bytes in [Vec::new(), opus(0)] {
        let mut f = all.begin(two_oclock()).expect("begun");
        f.write_all(&bytes).expect("written");
        assert_eq!(all.finish(), Finished::Empty);
        assert_eq!(place.files(), [""; 0]);
    }
}

#[test]
fn a_file_that_goes_away_while_it_records_is_noticed() {
    let place = Place::new();
    let mut all = place.open();
    all.begin(two_oclock()).expect("begun");
    fs::remove_file(place.folder().join(format!("{NAME}.ogg"))).expect("removed");
    assert_eq!(all.finish(), Finished::Gone);
}

#[test]
fn a_crash_loses_only_the_last_moment_and_is_offered_again() {
    let place = Place::new();
    place.crash_after(&opus(4)[..opus(4).len() - 10]);
    // Until the person decides, it is offered at each start.
    for _ in 0..2 {
        let all = place.open();
        let r = &all.list()[0];
        assert_eq!((r.name.as_str(), r.ms, r.rescued), (NAME, Some(1500), true));
        let file = fs::read(all.path_of(r.id).expect("there")).expect("read");
        assert_eq!(file, opus(3), "nothing half written is left at the end");
    }
    let mut all = place.open();
    all.keep(all.list()[0].id).expect("kept");
    assert!(!all.list()[0].rescued);
    let all = place.open();
    assert_eq!((names(&all), all.list()[0].rescued), (vec![NAME], false));
}

#[test]
fn renaming_what_a_crash_left_keeps_it() {
    let place = Place::new();
    place.crash_after(&opus(2));
    let mut all = place.open();
    all.rename(all.list()[0].id, "Interview").expect("renamed");
    assert!(!all.list()[0].rescued);
    let all = place.open();
    assert_eq!(
        (names(&all), all.list()[0].rescued),
        (vec!["Interview"], false)
    );
}

#[test]
fn a_crash_before_there_was_sound_leaves_nothing() {
    let place = Place::new();
    for bytes in [&b""[..], &opus(0), &opus(1)[..opus(1).len() - 1]] {
        place.crash_after(bytes);
        assert_eq!(names(&place.open()), [""; 0]);
        assert_eq!(place.files(), [""; 0]);
    }
}

#[test]
fn what_was_noted_is_only_ever_a_recording_in_the_folder() {
    let place = Place::new();
    place.put("notes.txt", b"mine", 100);
    fs::write(place.0.path().join("Music/other.ogg"), b"mine").expect("written");
    symlink(
        place.folder().join("notes.txt"),
        place.folder().join("link.ogg"),
    )
    .expect("a link");
    let noted = br#"{"unfinished": ["notes.txt", "../other.ogg", "link.ogg", "gone.ogg"]}"#;
    fs::create_dir_all(place.0.path().join("state")).expect("made");
    fs::write(place.kept(), noted).expect("written");
    let all = place.open();
    assert_eq!(names(&all), [""; 0]);
    assert_eq!(place.files(), ["link.ogg", "notes.txt"]);
    let other = fs::read(place.0.path().join("Music/other.ogg"));
    assert_eq!(other.expect("still there"), b"mine");
}

#[test]
fn a_note_that_cant_be_read_doesnt_stop_it() {
    let place = Place::new();
    fs::create_dir_all(place.0.path().join("state")).expect("made");
    fs::write(place.kept(), b"{\"unfin").expect("written");
    let mut all = place.open();
    let mut f = all.begin(two_oclock()).expect("begun");
    f.write_all(&opus(2)).expect("written");
    drop(all);
    assert!(place.open().list()[0].rescued, "it is written anew");
}

#[test]
fn the_list_has_the_newest_first_and_only_recordings() {
    let place = Place::new();
    place.put("Old.ogg", &opus(2), 1_000);
    place.put("New.OPUS", &opus(4), 3_000);
    place.put("Middle.oga", b"another kind of sound", 2_000);
    place.put(".hidden.ogg", &opus(1), 4_000);
    place.put("notes.txt", b"words", 4_000);
    fs::create_dir(place.folder().join("folder.ogg")).expect("made");
    symlink(
        place.folder().join("Old.ogg"),
        place.folder().join("link.ogg"),
    )
    .expect("a link");
    let mut all = place.open();
    let seen: Vec<_> = all
        .list()
        .iter()
        .map(|r| (r.name.as_str(), r.ms, r.made))
        .collect();
    assert_eq!(
        seen,
        [
            ("New", Some(2000), 3_000),
            ("Middle", None, 2_000),
            ("Old", Some(1000), 1_000)
        ]
    );

    // The others keep their numbers when one comes, goes or changes.
    let ids = |all: &Recordings| -> Vec<(String, u32)> {
        all.list().iter().map(|r| (r.name.clone(), r.id)).collect()
    };
    let before = ids(&all);
    assert!(!all.look().expect("read"), "nothing changed");
    fs::remove_file(place.folder().join("Middle.oga")).expect("removed");
    place.put("Old.ogg", &opus(6), 1_500);
    place.put("Newest.ogg", &opus(1), 5_000);
    assert!(all.look().expect("read"));
    assert!(!all.measure());
    let after = ids(&all);
    assert_eq!(names(&all), ["Newest", "New", "Old"]);
    assert_eq!((&after[1], &after[2]), (&before[0], &before[2]));
    assert!(before.iter().all(|(_, id)| *id != after[0].1));
    assert_eq!(
        all.list()[2].ms,
        Some(3000),
        "a file that changed is read again"
    );
}

#[test]
fn a_big_folder_is_measured_a_part_at_a_time() {
    let place = Place::new();
    for n in 0..60 {
        place.put(&format!("{n}.ogg"), &opus(1), 1_000 + n);
    }
    let mut all = Recordings::open(place.folder(), place.kept());
    all.look().expect("read");
    let known = |all: &Recordings| all.list().iter().take_while(|r| r.ms.is_some()).count();
    assert_eq!(known(&all), 0);
    assert!(all.measure(), "there are more");
    assert_eq!(known(&all), 50, "the newest first");
    assert!(!all.measure());
    assert_eq!(known(&all), 60);
}

#[test]
fn a_recording_gets_another_name() {
    let place = Place::new();
    place.put("One.ogg", &opus(2), 2_000);
    place.put("Two.oga", &opus(1), 1_000);
    let mut all = place.open();
    let (one, two) = (all.list()[0].id, all.list()[1].id);
    all.rename(one, "  Talk with Asha.ogg ").expect("renamed");
    all.rename(two, "Idea 2.0").expect("renamed");
    all.rename(two, "Idea 2.0").expect("the same name is fine");
    assert_eq!(place.files(), ["Idea 2.0.oga", "Talk with Asha.ogg"]);
    assert_eq!(names(&all), ["Talk with Asha", "Idea 2.0"]);
    assert_eq!((all.list()[0].id, all.list()[1].id), (one, two));

    let long = "a".repeat(252);
    for (to, why) in [
        ("", "Give it a name."),
        ("   ", "Give it a name."),
        ("a/b", "A name can't have a slash in it."),
        ("..", "That name can't be just dots."),
        (".secret", "A name can't start with a dot."),
        (long.as_str(), "That name is too long."),
    ] {
        assert_eq!(all.rename(one, to), Err(why.to_owned()), "{to:?}");
    }
    // A name that is taken, also by something that isn't in the list.
    fs::create_dir(place.folder().join("Folder.ogg")).expect("made");
    let taken = "There is a recording with that name already. Choose another name.";
    assert_eq!(all.rename(one, "Folder"), Err(taken.to_owned()));
    assert_eq!(
        names(&all),
        ["Talk with Asha", "Idea 2.0"],
        "nothing changed"
    );
    assert_eq!(
        fs::read(all.path_of(one).expect("there")).expect("read"),
        opus(2)
    );

    fs::remove_file(place.folder().join("Talk with Asha.ogg")).expect("removed");
    assert_eq!(all.rename(one, "New"), Err(GONE.to_owned()));
    assert_eq!(all.rename(999, "New"), Err(GONE.to_owned()));
}

const DUMP: &str = r#"[
  {"id": 31, "type": "PipeWire:Interface:Node", "info": {"props": {
    "media.class": "Audio/Source", "node.name": "built-in", "node.description": "Built-in Audio"}}},
  {"id": 32, "type": "PipeWire:Interface:Node", "info": {"props": {
    "media.class": "Audio/Sink", "node.name": "speakers", "node.description": "Speakers"}}},
  {"id": 33, "type": "PipeWire:Interface:Node", "info": {"props": {
    "media.class": "Audio/Source", "node.name": "usb", "node.nick": "Desk\nmic"}}},
  {"id": 34, "type": "PipeWire:Interface:Node", "info": {"props": {
    "media.class": "Audio/Source", "node.description": "No name of its own"}}},
  {"id": 40, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"},
   "metadata": [
    {"key": "default.audio.sink", "value": {"name": "speakers"}},
    {"key": "default.audio.source", "value": DEFAULT}]}
]"#;

#[test]
fn the_microphones_are_the_ones_pipewire_has() {
    for default in [r#"{"name": "usb"}"#, r#""{\"name\": \"usb\"}""#] {
        let all = microphones(&DUMP.replace("DEFAULT", default)).expect("read");
        let seen: Vec<_> = all
            .iter()
            .map(|m| (m.id, m.node.as_str(), m.default))
            .collect();
        assert_eq!(seen, [(31, "built-in", false), (33, "usb", true)]);
        assert_eq!(all[0].name, "Built-in Audio");
        assert_eq!(all[1].name, "Desk\u{FFFD}mic");
    }
    assert_eq!(microphones("[]"), Some(Vec::new()), "there is none");
    assert_eq!(
        microphones("pw-dump: no such thing"),
        None,
        "it isn't known"
    );
}

#[test]
fn the_chosen_microphone_is_used_while_it_is_connected() {
    let all = microphones(&DUMP.replace("DEFAULT", r#"{"name": "usb"}"#)).expect("read");
    let used = |chosen| pick(&all, chosen).map(|m| m.node.as_str());
    assert_eq!(used(Some("built-in")), Some("built-in"));
    assert_eq!(used(Some("unplugged")), Some("usb"));
    assert_eq!(used(None), Some("usb"));
    let without = microphones(&DUMP.replace("DEFAULT", "null")).expect("read");
    assert_eq!(pick(&without, None).map(|m| m.id), Some(31));
    assert_eq!(pick(&[], Some("usb")), None);
}

#[test]
fn the_chosen_microphone_is_remembered() {
    let place = Place::new();
    let mut all = place.open();
    assert_eq!(all.microphone(), None);
    all.choose_microphone("usb").expect("kept");
    // A recording in between leaves the choice alone.
    let mut f = all.begin(two_oclock()).expect("begun");
    f.write_all(&opus(1)).expect("written");
    all.finish();
    assert_eq!(place.open().microphone(), Some("usb"));
}
