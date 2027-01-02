//! The Recordings folder: names, the list, finishing a recording, and
//! recovering one a crash left unfinished.

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use pikko_recorder::shelf::{MAX_NAME, Shelf, clean_name};

fn put(dir: &Path, file: &str, bytes: &[u8]) {
    fs::write(dir.join(file), bytes).unwrap();
}

fn made_at(dir: &Path, file: &str, secs: u64) {
    let f = fs::File::options()
        .write(true)
        .open(dir.join(file))
        .unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn names_a_person_can_type() {
    assert_eq!(
        clean_name("  Interview with Ana  "),
        Ok("Interview with Ana".into())
    );
    assert_eq!(clean_name("Idée n° 3"), Ok("Idée n° 3".into()));
    for bad in [
        "",
        "   ",
        ".hidden",
        "a/b",
        "..",
        "../up",
        "a\\b",
        "line\nbreak",
        "tab\there",
        "right\u{202E}left",
    ] {
        assert!(clean_name(bad).is_err(), "{bad:?}");
    }
    assert!(clean_name(&"a".repeat(MAX_NAME)).is_ok());
    assert!(clean_name(&"a".repeat(MAX_NAME + 1)).is_err());
}

#[test]
fn new_recordings_count_up_from_the_highest() {
    let t = tempfile::tempdir().unwrap();
    let shelf = Shelf::new(t.path().to_path_buf());
    assert_eq!(shelf.next_name(), "Recording 1");
    put(t.path(), "Recording 1.ogg", b"x");
    put(t.path(), "Recording 7.ogg", b"x");
    put(t.path(), "Recording seven.ogg", b"x");
    assert_eq!(shelf.next_name(), "Recording 8");
    // One being made counts too.
    put(t.path(), ".Recording 8.ogg.part", b"x");
    assert_eq!(shelf.next_name(), "Recording 9");
}

#[test]
fn the_list_is_recordings_only_newest_first() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    put(d, "Old.ogg", b"old");
    made_at(d, "Old.ogg", 1_000);
    put(d, "New.ogg", b"newer");
    made_at(d, "New.ogg", 2_000);
    put(d, ".Being made.ogg.part", b"x");
    put(d, ".hidden.ogg", b"x");
    put(d, "notes.txt", b"x");
    fs::create_dir(d.join("Folder.ogg")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.join("Old.ogg"), d.join("Link.ogg")).unwrap();

    let shelf = Shelf::new(d.to_path_buf());
    let list = shelf.list();
    let names: Vec<&str> = list.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["New", "Old"]);
    assert_eq!((list[0].bytes, list[0].made), (5, 2_000));
    // Not a sound file: its length is unknown.
    assert_eq!(list[0].seconds, 0);

    assert!(shelf.file("Old").is_ok());
    for not in [
        "Link",
        "Folder",
        "Being made",
        ".hidden",
        "../Old",
        "Missing",
    ] {
        assert!(shelf.file(not).is_err(), "{not}");
    }
}

#[test]
fn stop_names_the_part_file_and_an_empty_one_goes() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    let shelf = Shelf::new(d.to_path_buf());

    put(d, ".Recording 1.ogg.part", b"OggS");
    assert_eq!(shelf.finish("Recording 1"), Ok("Recording 1".into()));
    assert!(d.join("Recording 1.ogg").is_file());
    assert!(!d.join(".Recording 1.ogg.part").exists());

    // The name was taken meanwhile: the next free one.
    put(d, ".Recording 1.ogg.part", b"OggS");
    assert_eq!(shelf.finish("Recording 1"), Ok("Recording 1 (2)".into()));

    put(d, ".Recording 3.ogg.part", b"");
    assert!(shelf.finish("Recording 3").is_err());
    assert!(!d.join(".Recording 3.ogg.part").exists());
    assert!(shelf.finish("Never started").is_err());
}

#[test]
fn a_crash_leaves_a_recording_that_gets_its_name_at_the_next_start() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    put(d, ".Recording 4.ogg.part", b"OggS and some pages");
    put(d, ".Talk.ogg.part", b"OggS");
    put(d, "Talk (recovered).ogg", b"from before");
    put(d, ".Empty.ogg.part", b"");

    let shelf = Shelf::new(d.to_path_buf());
    assert_eq!(
        shelf.recover(),
        ["Recording 4 (recovered)", "Talk (recovered) (2)"]
    );
    assert_eq!(
        fs::read(d.join("Recording 4 (recovered).ogg")).unwrap(),
        b"OggS and some pages"
    );
    assert!(!d.join(".Empty.ogg.part").exists());
    assert!(shelf.recover().is_empty(), "only once");
}

#[test]
fn rename_keeps_to_the_rules() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    put(d, "Recording 1.ogg", b"one");
    put(d, "Recording 2.ogg", b"two");
    let shelf = Shelf::new(d.to_path_buf());

    assert_eq!(
        shelf.rename("Recording 1", "  Ana, 3 June "),
        Ok("Ana, 3 June".into())
    );
    assert_eq!(fs::read(d.join("Ana, 3 June.ogg")).unwrap(), b"one");
    assert_eq!(
        shelf.rename("Recording 2", "Ana, 3 June"),
        Err("There's already a recording called Ana, 3 June.".into())
    );
    assert!(shelf.rename("Recording 2", "../outside").is_err());
    assert!(shelf.rename("Recording 2", ".hidden").is_err());
    assert!(shelf.rename("Recording 9", "Other").is_err());
    assert_eq!(
        shelf.rename("Recording 2", "Recording 2"),
        Ok("Recording 2".into())
    );
    assert!(!t.path().parent().unwrap().join("outside.ogg").exists());
}
