//! Zip files, most of them made to do harm, each with a test here. The zips
//! made by Plutos itself come last.

mod zipmaker;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes, Metadata, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use pikko_apps_core::zips::*;
use zipmaker::{Item, Maker, Sparse, UTF8, dos_time};

fn look_at(zip: &Maker, stem: &str) -> Result<Plan, ZipError> {
    look(&mut Cursor::new(zip.bytes()), stem, &|| true)
}

fn plan(items: impl IntoIterator<Item = Item>) -> Plan {
    look_at(&Maker::of(items), "x").unwrap()
}

fn names(p: &Plan) -> Vec<String> {
    p.first_names(1000)
}

/// The name a file gets, seen beside another one at the top.
fn name_of(file: Item) -> String {
    let p = plan([file, Item::stored("other", b"")]);
    names(&p).into_iter().find(|n| n != "other").unwrap()
}

/// What a person reads when this zip is looked at.
fn refused(zip: &Maker) -> String {
    look_at(zip, "x").unwrap_err().words().unwrap()
}

const CLIMBS: &str =
    "This zip tries to put files outside its own folder, so Plutos won't extract it.";
const TOO_MANY: &str = "This zip has too many files for Plutos to open.";
const TOO_DEEP: &str = "The folders in this zip go too deep for Plutos to open.";
const PASSWORD: &str = "This zip has a password. Plutos can't open those yet.";
const DAMAGED: &str = "This zip is damaged, so nothing was extracted.";
const PACKING: &str = "This zip is packed in a way Plutos can't open yet.";

// ------------------------------------------------------------ what is inside

#[test]
fn plain_zip() {
    let zip = Maker::of([
        Item::file("b/two.txt", b"two two"),
        Item::file("a/one.txt", b"one!"),
    ]);
    let p = look_at(&zip, "Goa trip").unwrap();
    assert_eq!((p.files(), p.folders(), p.size()), (2, 2, 11));
    assert_eq!(p.folder_name(), "Goa trip");
    assert_eq!(p.first_names(7), ["a/one.txt", "b/two.txt"]);
    assert_eq!(p.first_names(1), ["a/one.txt"]);
    assert_eq!(p.left_out(), None);
}

#[test]
fn names_come_in_the_order_people_count() {
    let p = plan(["img10.jpg", "img2.jpg", "IMG1.jpg"].map(|n| Item::stored(n, b"")));
    assert_eq!(names(&p), ["IMG1.jpg", "img2.jpg", "img10.jpg"]);
}

#[test]
fn one_folder_is_used_as_it_is() {
    for with_entry in [true, false] {
        let mut items = vec![
            Item::file("Trip/a.txt", b"a"),
            Item::file("Trip/day 1/b.txt", b"b"),
        ];
        if with_entry {
            items.insert(0, Item::folder("Trip/"));
        }
        let p = look_at(&Maker::of(items), "Goa trip").unwrap();
        assert_eq!(p.folder_name(), "Trip");
        assert_eq!((p.files(), p.folders()), (2, 1));
        assert_eq!(names(&p), ["a.txt", "day 1/b.txt"]);
    }
    // A second thing at the top, and the folder is one of two.
    let p = plan([Item::file("Trip/a.txt", b"a"), Item::file("b.txt", b"b")]);
    assert_eq!((p.folder_name(), p.folders()), ("x", 1));
}

#[test]
fn a_single_file_and_a_dot_folder_get_a_folder() {
    let one = [Item::file("note.txt", b"hi")];
    assert_eq!(plan(one.clone()).folder_name(), "x");
    assert_eq!(
        plan([Item::file(".config/autostart/a.desktop", b"hi")]).folder_name(),
        "x"
    );
    for (stem, want) in [(".profile", "profile"), ("...", "Archive"), ("", "Archive")] {
        let p = look_at(&Maker::of(one.clone()), stem).unwrap();
        assert_eq!(p.folder_name(), want, "{stem:?}");
    }
}

#[test]
fn the_name_without_zip() {
    assert_eq!(stem("Goa trip.zip"), "Goa trip");
    assert_eq!(stem("Goa trip.ZIP"), "Goa trip");
    assert_eq!(stem("v1.2.zip"), "v1.2");
    assert_eq!(stem("no ending"), "no ending");
    assert_eq!(stem(".zip"), "");
    assert_eq!(stem("é.zip"), "é");
}

#[test]
fn a_path_that_climbs_out_is_refused() {
    for bad in [
        "../x",
        "a/../../x",
        "a\\..\\x",
        "..",
        "a/..",
        "__MACOSX/../x",
        "/../x",
        "C:\\..\\x",
    ] {
        let zip = Maker::of([Item::file("fine.txt", b"a"), Item::file(bad, b"b")]);
        assert_eq!(refused(&zip), CLIMBS, "{bad}");
        // A link or a folder with such a name is no better.
        assert_eq!(refused(&Maker::of([Item::link(bad, "/etc")])), CLIMBS);
        assert_eq!(refused(&Maker::of([Item::folder(bad)])), CLIMBS);
    }
    // Two dots inside a name are only a name.
    assert_eq!(names(&plan([Item::file("a..b/..c", b"")])), ["..c"]);
}

#[test]
fn paths_from_the_root_are_ordinary() {
    let p = plan(
        [
            "/etc/passwd",
            "C:\\Users\\a.txt",
            "\\\\server\\b.txt",
            "./c//d.txt",
            "dir\\",
        ]
        .map(|n| Item::file(n, b"")),
    );
    assert_eq!(
        names(&p),
        ["c/d.txt", "etc/passwd", "server/b.txt", "Users/a.txt"]
    );
    assert_eq!(p.folders(), 5);
}

#[test]
fn links_and_devices_are_left_out() {
    let keep = Item::file("a.txt", b"a");
    let device = Item::stored("null", b"").mode(0o020666);
    let one = plan([keep.clone(), Item::link("l", "/etc/passwd")]);
    assert_eq!(one.files(), 1);
    assert_eq!(one.left_out().unwrap(), "1 link was left out.");
    let two = plan([keep.clone(), Item::link("l", "/"), Item::link("m", "..")]);
    assert_eq!(two.left_out().unwrap(), "2 links were left out.");
    let all = plan([
        keep.clone(),
        Item::link("l", "/"),
        Item::link("m", ".."),
        device.clone(),
    ]);
    assert_eq!(
        all.left_out().unwrap(),
        "2 links and 1 special file were left out."
    );
    for mode in [0o020666, 0o060666, 0o010666, 0o140666] {
        let p = plan([keep.clone(), Item::stored("s", b"").mode(mode)]);
        assert_eq!(p.left_out().unwrap(), "1 special file was left out.");
    }
    // Whatever system the entry says it came from.
    let sly = Item {
        system: 0,
        ..Item::link("l", "/etc/passwd")
    };
    assert_eq!(plan([keep, sly]).files(), 1);
}

#[test]
fn mac_notes_are_dropped() {
    let p = look_at(
        &Maker::of([
            Item::file("Trip/a.jpg", b"a"),
            Item::file("Trip/.DS_Store", b"notes"),
            Item::folder("__MACOSX/"),
            Item::file("__MACOSX/Trip/._a.jpg", b"notes"),
        ]),
        "x",
    )
    .unwrap();
    assert_eq!((p.files(), p.folder_name()), (1, "Trip"));
    assert_eq!(p.left_out(), None);
    // Deeper down it is someone's own folder.
    let p = plan([Item::file("a/__MACOSX/b", b"")]);
    assert_eq!(names(&p), ["__MACOSX/b"]);
}

#[test]
fn sizes_that_wrap_around_do_not() {
    let half = 1u64 << 63;
    let p = plan([
        Item::file("a", b"a").says(half),
        Item::file("b", b"b").says(half),
        Item::file("c", b"c"),
    ]);
    assert_eq!(p.size(), u64::MAX);
}

#[test]
fn too_many_files_is_refused() {
    let many = |n: usize| Maker::of((0..n).map(|i| Item::stored(format!("{i}"), b"")));
    assert_eq!(look_at(&many(100_000), "x").unwrap().files(), 100_000);
    assert_eq!(refused(&many(100_001)), TOO_MANY);
    // Folders that only appear in paths count too: 1,700 names make 103,700.
    let deep = "/d".repeat(59);
    let sneaky = Maker::of((0..1_700).map(|i| Item::stored(format!("{i}{deep}/f"), b"")));
    assert_eq!(refused(&sneaky), TOO_MANY);
}

#[test]
fn a_list_over_64_mb_is_refused_before_it_is_read() {
    let zip = |list: u64| {
        let end = Maker::default().end(0, list, 1_000);
        let len = list + end.len() as u64;
        let first = Item::stored("a", b"").entry(0);
        Sparse::new(len, vec![(0, first), (list, end)])
    };
    let mut too_long = zip(64_000_001);
    let e = look(&mut too_long, "x", &|| true).unwrap_err();
    assert_eq!(e.words().unwrap(), TOO_MANY);
    assert!(too_long.read.get() < 100_000, "{}", too_long.read.get());
    // One byte less is read (and is nonsense after its first entry).
    let e = look(&mut zip(64_000_000), "x", &|| true).unwrap_err();
    assert_eq!(e.words().unwrap(), DAMAGED);
}

#[test]
fn too_deep_is_refused() {
    let file = |folders: usize| Item::stored(format!("{}f", "d/".repeat(folders)), b"");
    assert_eq!(plan([file(64)]).files(), 1);
    assert_eq!(refused(&Maker::of([file(65)])), TOO_DEEP);
    let folder = |n: usize| Item::folder("d/".repeat(n));
    assert_eq!(plan([folder(64)]).files(), 0);
    assert_eq!(refused(&Maker::of([folder(65)])), TOO_DEEP);
    // Few folders with very long names: no program could open that path.
    let long = format!("{}/", "n".repeat(250)).repeat(20);
    assert_eq!(
        refused(&Maker::of([Item::stored(long + "f", b"")])),
        TOO_DEEP
    );
}

#[test]
fn a_password_is_said() {
    let a = Item::file("a.txt", b"a");
    let aes = Item {
        method: 99,
        ..a.clone()
    };
    for locked in [
        a.clone().flags(UTF8 | 1),
        a.clone().flags(UTF8 | (1 << 13)),
        aes,
    ] {
        let zip = Maker::of([Item::file("b.txt", b"b"), locked]);
        assert_eq!(refused(&zip), PASSWORD);
    }
}

#[test]
fn other_packing_is_said() {
    let a = Item::file("a.txt", b"a");
    for method in [1, 12, 14, 93, 95, 98] {
        let zip = Maker::of([Item {
            method,
            ..a.clone()
        }]);
        assert_eq!(refused(&zip), PACKING, "{method}");
    }
    let part_of_a_split_zip = Maker {
        disk: 1,
        ..Maker::of([a])
    };
    assert_eq!(refused(&part_of_a_split_zip), PACKING);
}

#[test]
fn damage_is_said() {
    let good = Maker::of([Item::file("a.txt", b"aaaa"), Item::file("b.txt", b"bbbb")]);
    let bytes = good.bytes();
    let of = |b: Vec<u8>| {
        look(&mut Cursor::new(b), "x", &|| true)
            .unwrap_err()
            .words()
            .unwrap()
    };
    assert_eq!(of(b"This is a letter, not a zip.".to_vec()), DAMAGED);
    assert_eq!(of(Vec::new()), DAMAGED);
    assert_eq!(of(bytes[..bytes.len() / 2].to_vec()), DAMAGED);
    assert_eq!(of(bytes[..bytes.len() - 1].to_vec()), DAMAGED);
    for (entries, list) in [
        (Some(3), None),
        (Some(1), None),
        (None, Some(90)),
        (None, Some(5_000)),
    ] {
        let zip = Maker {
            says_entries: entries,
            says_list_len: list,
            ..good.clone()
        };
        assert_eq!(refused(&zip), DAMAGED, "{entries:?} {list:?}");
    }
    // A file that lies in the list itself, or after the end.
    for at in [bytes.len() as u64 - 60, 1 << 40, u64::MAX] {
        let zip = Maker::of([Item {
            says_at: Some(at),
            ..Item::file("a.txt", b"aaaa")
        }]);
        assert_eq!(refused(&zip), DAMAGED, "{at}");
    }
    let too_long = Item {
        says_packed: 1 << 50,
        ..Item::file("a.txt", b"aaaa")
    };
    assert_eq!(refused(&Maker::of([too_long])), DAMAGED);
    // Bytes kept as they are have one size, not two.
    assert_eq!(
        refused(&Maker::of([Item::stored("a", b"aaaa").says(5)])),
        DAMAGED
    );
}

/// A small zip could keep a computer busy for hours if all its entries meant
/// the same bytes.
#[test]
fn parts_that_lie_over_each_other_are_damage() {
    let zip = |item: &Item, entries: usize| {
        let files = [item.head(), item.packed.clone()].concat();
        let list = item.entry(0).repeat(entries);
        let end = Maker::default().end(files.len() as u64, list.len() as u64, entries as u64);
        Cursor::new([files, list, end].concat())
    };
    for item in [
        Item::stored("a", b""),
        Item::stored("a", &[7; 1_000]),
        Item::file("a", &[7; 1_000]),
    ] {
        let one = look(&mut zip(&item, 1), "x", &|| true).unwrap();
        assert_eq!(one.files(), 1);
        for entries in [2, 1_000] {
            let e = look(&mut zip(&item, entries), "x", &|| true).unwrap_err();
            assert_eq!(e.words().unwrap(), DAMAGED, "{entries}");
        }
    }
    // Being left out is no excuse.
    let e = look(&mut zip(&Item::link("a", "/etc"), 1_000), "x", &|| true).unwrap_err();
    assert_eq!(e.words().unwrap(), DAMAGED);
}

#[test]
fn a_big_file_with_the_wrong_name_costs_nothing() {
    let mut film = Sparse::new(50_000_000_000, vec![]);
    let e = look(&mut film, "film", &|| true).unwrap_err();
    assert_eq!(e.words().unwrap(), DAMAGED);
    assert!(film.read.get() <= 70_000, "{}", film.read.get());
}

#[test]
fn names_in_other_alphabets() {
    let tamil = "படங்கள்/கடற்கரை 🏖.txt";
    let file = |name: &[u8], flags: u16| Item::file(name, b"").flags(flags);
    assert_eq!(name_of(file(tamil.as_bytes(), UTF8)), tamil);
    // No flag, but it can only be UTF-8 (zips made on a Mac).
    assert_eq!(name_of(file(tamil.as_bytes(), 0)), tamil);
    // The old letters of DOS: 0x81 is ü, 0x9B is ¢, 0xE1 is ß.
    assert_eq!(name_of(file(b"M\x81nchen \x9b \xe1", 0)), "München ¢ ß");
    // The Unicode name field, when it belongs to this name.
    let plain = file(b"a\x81.txt", 0);
    assert_eq!(
        name_of(plain.clone().unicode_name(tamil, b"a\x81.txt")),
        tamil
    );
    assert_eq!(name_of(plain.unicode_name(tamil, b"other")), "aü.txt");
    // Said to be UTF-8 and isn't: the bad bytes are cleaned, not refused.
    assert_eq!(name_of(file(b"a\xff.txt", UTF8)), "a_.txt");
}

#[test]
fn names_are_cleaned() {
    let one = |n: &str| name_of(Item::file(n, b""));
    assert_eq!(one("a\u{202e}gpj.exe"), "a_gpj.exe");
    assert_eq!(one("a\n.txt"), "a_.txt");
    assert_eq!(one("a\0b"), "a_b");
    assert_eq!(one("a/.../b"), "a/___/b");
    let long = one(&format!("{}.jpeg", "n".repeat(300)));
    assert_eq!((long.len(), long.ends_with("n.jpeg")), (255, true));
    // Cut between letters, not inside one.
    let long = one(&format!("{}.txt", "த".repeat(100)));
    assert_eq!(long, format!("{}.txt", "த".repeat(83)));
}

#[test]
fn zips_over_four_gigabytes() {
    // A file at 5 GB that says it is 6 GB long, in a zip that is mostly holes.
    let at = 5_000_000_000;
    let film = Item {
        says_packed: 6_000_000_000,
        ..Item::stored("film.mp4", b"").says(6_000_000_000)
    };
    let small = Item::stored("a.txt", b"a");
    let list = [small.entry(0), film.entry(at)].concat();
    let list_at = at + 7_000_000_000;
    let maker = Maker {
        big: true,
        ..Maker::default()
    };
    let end = maker.end(list_at, list.len() as u64, 2);
    let len = list_at + (list.len() + end.len()) as u64;
    let mut zip = Sparse::new(
        len,
        vec![
            (0, small.head()),
            (at, film.head()),
            (list_at, list.clone()),
            (list_at + list.len() as u64, end),
        ],
    );
    let p = look(&mut zip, "x", &|| true).unwrap();
    assert_eq!((p.files(), p.size()), (2, 6_000_000_001));

    // More entries than the old end record can count: with the larger record,
    // and as old programs wrote it (the count starts again at 65,536).
    let many = Maker::of((0..70_000).map(|i| Item::stored(format!("{i}"), b"")));
    assert_eq!(look_at(&many, "x").unwrap().files(), 70_000);
    let many = Maker { big: true, ..many };
    assert_eq!(look_at(&many, "x").unwrap().files(), 70_000);
}

#[test]
fn data_before_the_zip_and_a_comment() {
    let items = [Item::file("a.txt", b"a")];
    let mut comment = b"see PK\x05\x06".to_vec();
    comment.extend([0u8; 30]);
    for big in [false, true] {
        let zip = Maker {
            before: vec![7; 1000],
            comment: comment.clone(),
            big,
            ..Maker::of(items.clone())
        };
        assert_eq!(names(&look_at(&zip, "x").unwrap()), ["a.txt"], "{big}");
    }
    // Something after it (a download that went on too long).
    let zip = Maker {
        after: vec![0; 40],
        ..Maker::of(items)
    };
    assert_eq!(names(&look_at(&zip, "x").unwrap()), ["a.txt"]);
}

#[test]
fn a_zip_of_nothing_says_so() {
    assert_eq!(refused(&Maker::default()), "This zip is empty.");
    assert_eq!(
        refused(&Maker::of([Item::link("a", "b"), Item::link("c", "d")])),
        "There is nothing to extract in this zip. 2 links were left out."
    );
    // Only folders is something.
    let p = plan([Item::folder("a/"), Item::folder("b/")]);
    assert_eq!((p.files(), p.folders()), (0, 2));
    assert_eq!(names(&p), ["a", "b"]);
}

#[test]
fn a_look_can_be_stopped() {
    let zip = Maker::of((0..5_000).map(|i| Item::stored(format!("{i}"), b"")));
    let asked = Cell::new(0);
    let go_on = || {
        asked.set(asked.get() + 1);
        asked.get() < 3
    };
    let e = look(&mut Cursor::new(zip.bytes()), "x", &go_on).unwrap_err();
    assert!(matches!(e, ZipError::Stopped));
    // Few entries can be a long list too.
    let few = Maker::of((0..100).map(|i| Item::stored(format!("{i}"), b"").extra(9, &[0; 60_000])));
    asked.set(0);
    let e = look(&mut Cursor::new(few.bytes()), "x", &go_on).unwrap_err();
    assert!(matches!(e, ZipError::Stopped));
}

/// Every entry here has a name of 64 KB, and 7,000 more fields that each say
/// they know its checksum.
#[test]
fn a_list_made_to_be_slow_is_read_quickly() {
    let name = "n".repeat(65_000);
    let slow = (0..60).map(|_| {
        let mut item = Item::stored(&name, b"").flags(0);
        item.extra = [0x75, 0x70, 5, 0, 1, 0, 0, 0, 0].repeat(7_000);
        item
    });
    let zip = Maker::of(slow).bytes();
    let from = std::time::Instant::now();
    assert_eq!(
        look(&mut Cursor::new(zip), "x", &|| true).unwrap().files(),
        60
    );
    let took = from.elapsed();
    assert!(took.as_secs() < 20, "{took:?}");
}

#[test]
fn a_disk_that_fails_is_not_a_damaged_zip() {
    struct Pulled(Cursor<Vec<u8>>);
    impl Read for Pulled {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("pulled out"))
        }
    }
    impl Seek for Pulled {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    let zip = Maker::of([Item::file("a", b"a")]).bytes();
    let e = look(&mut Pulled(Cursor::new(zip)), "x", &|| true).unwrap_err();
    assert!(matches!(e, ZipError::Io(_)));
    assert_eq!(e.words(), None);
}

#[test]
fn size_words_are_short() {
    for (n, want) in [
        (0, "0 B"),
        (999, "999 B"),
        (1_000, "1 KB"),
        (1_234_567, "1.2 MB"),
        (2_000_000, "2 MB"),
        (486_000_000, "486 MB"),
        (999_999_999, "1 GB"),
        (1_500_000_000, "1.5 GB"),
        (40_000_000_000, "40 GB"),
        (u64::MAX, "18 EB"),
    ] {
        assert_eq!(size_words(n), want);
    }
}

// ------------------------------------------------------------- taking it out

/// The disk the tests run on. It never says how much is free.
struct Plain;

fn days_since_1970(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

impl Disk for Plain {
    fn free(&self, _: &Path) -> Option<u64> {
        None
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if fs::symlink_metadata(to).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(from, to)
    }
    fn local_time(&self, t: LocalTime) -> Option<i64> {
        if !(1..=12).contains(&t.month) || !(1..=31).contains(&t.day) {
            return None;
        }
        let days = days_since_1970(t.year.into(), t.month.into(), t.day.into());
        let seconds = i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second);
        Some(days * 86_400 + seconds)
    }
    fn clock(&self, unix: i64) -> Option<LocalTime> {
        let (days, second) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
        let year = (1900..2200).rfind(|y| days_since_1970(*y, 1, 1) <= days)?;
        let month = (1..=12).rfind(|m| days_since_1970(year, *m, 1) <= days)?;
        Some(LocalTime {
            year: year as u16,
            month: month as u8,
            day: (days - days_since_1970(year, month, 1) + 1) as u8,
            hour: (second / 3600) as u8,
            minute: (second / 60 % 60) as u8,
            second: (second % 60) as u8,
        })
    }
}

/// Files to compress, read in the simplest way there is. (The one Files has
/// follows no link: see its own tests.)
impl Origin for Plain {
    fn facts(&self, at: &Path) -> io::Result<Metadata> {
        fs::symlink_metadata(at)
    }
    fn list(&self, at: &Path, each: &mut dyn FnMut(OsString, Metadata) -> bool) -> io::Result<()> {
        for e in fs::read_dir(at)? {
            let e = e?;
            if !each(e.file_name(), e.metadata()?) {
                break;
            }
        }
        Ok(())
    }
    fn open(&self, at: &Path) -> io::Result<File> {
        File::open(at)
    }
}

/// A folder to extract into, beside one that must never change.
struct Place {
    temp: tempfile::TempDir,
    dest: PathBuf,
}

impl Place {
    fn new() -> Place {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        fs::create_dir(temp.path().join("beside")).unwrap();
        fs::write(temp.path().join("beside/keep.txt"), "keep").unwrap();
        Place { temp, dest }
    }

    /// Everything in `dest`, as paths with the bytes of files.
    fn all(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        tree(&self.dest)
    }

    fn is_empty(&self) -> bool {
        self.all().is_empty()
    }

    fn others_unchanged(&self) {
        let mut all = tree(self.temp.path());
        all.retain(|k, _| !k.starts_with("dest"));
        let want = [
            ("beside".to_owned(), None),
            ("beside/keep.txt".to_owned(), Some(b"keep".to_vec())),
        ];
        assert_eq!(all, BTreeMap::from(want));
    }
}

fn tree(top: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut left = vec![top.to_path_buf()];
    while let Some(dir) = left.pop() {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let kind = e.file_type().unwrap();
            assert!(kind.is_dir() || kind.is_file(), "{:?} is special", e.path());
            let name = e
                .path()
                .strip_prefix(top)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            if kind.is_dir() {
                left.push(e.path());
                out.insert(name, None);
            } else {
                out.insert(name, Some(fs::read(e.path()).unwrap()));
            }
        }
    }
    out
}

fn take_from(
    zip: &mut (impl Read + Seek),
    stem: &str,
    place: &Place,
    disk: &dyn Disk,
    tick: &mut dyn FnMut(Progress) -> bool,
) -> Result<PathBuf, ZipError> {
    let plan = look(zip, stem, &|| true)?;
    let part = place.dest.join(part_name(plan.folder_name(), "1f2e"));
    extract(zip, &plan, &part, false, disk, tick)?;
    finish(&part, plan.folder_name(), true, disk, &|_| false, &|| true).map_err(ZipError::Io)
}

fn take_on(zip: &Maker, place: &Place, disk: &dyn Disk) -> Result<PathBuf, ZipError> {
    let mut zip = Cursor::new(zip.bytes());
    take_from(&mut zip, "Goa trip", place, disk, &mut |_| true)
}

/// Extracts `items` and gives what is in the new folder.
fn taken(items: impl IntoIterator<Item = Item>) -> BTreeMap<String, Option<Vec<u8>>> {
    let place = Place::new();
    let to = take_on(&Maker::of(items), &place, &Plain).unwrap();
    place.others_unchanged();
    tree(&to)
}

fn kind(e: ZipError) -> io::ErrorKind {
    match e {
        ZipError::Io(e) => e.kind(),
        e => panic!("{e:?}"),
    }
}

#[test]
fn everything_comes_out() {
    let long: Vec<u8> = (0..400_000u32)
        .flat_map(|i| (i / 7).to_le_bytes())
        .collect();
    let zip = Maker::of([
        Item::file("one.txt", b"one"),
        Item::stored("day 1/two.bin", &long),
        Item::file("day 1/\u{1F3D6}/three.bin", &long),
        Item::file("empty", b""),
    ]);
    let place = Place::new();
    let mut seen = Vec::new();
    let to = take_from(
        &mut Cursor::new(zip.bytes()),
        "Goa trip",
        &place,
        &Plain,
        &mut |p| {
            seen.push(p);
            true
        },
    )
    .unwrap();
    assert_eq!(to, place.dest.join("Goa trip"));
    let want = [
        ("Goa trip", None),
        ("Goa trip/one.txt", Some(b"one".to_vec())),
        ("Goa trip/day 1", None),
        ("Goa trip/day 1/two.bin", Some(long.clone())),
        ("Goa trip/day 1/\u{1F3D6}", None),
        ("Goa trip/day 1/\u{1F3D6}/three.bin", Some(long.clone())),
        ("Goa trip/empty", Some(Vec::new())),
    ];
    let want: BTreeMap<_, _> = want.map(|(k, v)| (k.to_owned(), v)).into();
    assert!(place.all() == want, "{:?}", place.all().keys());
    place.others_unchanged();
    // It says how far it is, piece by piece, up to the end.
    let bytes = 3 + 2 * long.len() as u64;
    assert_eq!(seen.last(), Some(&Progress { files: 4, bytes }));
    assert!(seen.windows(2).all(|w| w[0].bytes <= w[1].bytes));
    assert!(
        seen.windows(2)
            .all(|w| w[1].bytes - w[0].bytes <= 128 * 1024)
    );
}

#[test]
fn dates_are_kept() {
    let at = |p: &Path| fs::metadata(p).unwrap().mtime();
    let ntfs = |unix: i64| {
        let t = ((unix + 11_644_473_600) * 10_000_000).to_le_bytes();
        [&[0u8, 0, 0, 0, 1, 0, 24, 0][..], &t, &t, &t].concat()
    };
    let unix = |t: i32| [&[1u8][..], &t.to_le_bytes()].concat();
    let dos = dos_time(2025, 7, 14, 9, 30, 20);
    assert_eq!(days_since_1970(2025, 7, 14), 20_283);
    let july = 20_283 * 86_400 + 9 * 3600 + 30 * 60 + 20;
    let zip = Maker::of([
        Item::folder("old/").extra(0x5455, &unix(1_000_000_000)),
        Item::file("dos", b""),
        Item::file("unix", b"").extra(0x5455, &unix(1_234_567_890)),
        Item::file("before 1970", b"").extra(0x5455, &unix(-86_400)),
        Item::file("ntfs", b"").extra(0x000A, &ntfs(1_500_000_000)),
        Item::file("both", b"")
            .extra(0x000A, &ntfs(1_500_000_000))
            .extra(0x5455, &unix(1_234_567_890)),
        Item::file("old/in it", b""),
    ]);
    assert_eq!(zip.items[1].dos_time, dos);
    let place = Place::new();
    let to = take_on(&zip, &place, &Plain).unwrap();
    for (name, want) in [
        ("dos", july),
        ("unix", 1_234_567_890),
        ("before 1970", -86_400),
        ("ntfs", 1_500_000_000),
        ("both", 1_234_567_890),
        ("old", 1_000_000_000),
    ] {
        assert_eq!(at(&to.join(name)), want, "{name}");
    }
    // A day that isn't there is left as it is: now.
    let odd = Item {
        dos_time: 15 << 21,
        ..Item::file("odd", b"")
    };
    let place = Place::new();
    let to = take_on(&Maker::of([odd]), &place, &Plain).unwrap();
    assert!(at(&to.join("odd")) > 1_700_000_000);
}

#[test]
fn empty_folders_come_out() {
    let got = taken([
        Item::folder("a/"),
        Item::folder("b/c/"),
        Item::link("l", "a"),
    ]);
    let names: Vec<_> = got.keys().map(String::as_str).collect();
    assert_eq!(names, ["a", "b", "b/c"]);
    // One empty folder is that folder.
    let place = Place::new();
    let to = take_on(&Maker::of([Item::folder("Trip/")]), &place, &Plain).unwrap();
    assert_eq!(to, place.dest.join("Trip"));
}

#[test]
fn nothing_is_replaced() {
    let place = Place::new();
    fs::create_dir(place.dest.join("Trip")).unwrap();
    fs::write(place.dest.join("Trip/a.txt"), "old").unwrap();
    fs::write(place.dest.join("Trip (2)"), "a file").unwrap();
    let zip = Maker::of([Item::file("Trip/a.txt", b"new")]);
    let to = take_on(&zip, &place, &Plain).unwrap();
    assert_eq!(to, place.dest.join("Trip (3)"));
    let all = place.all();
    assert_eq!(all["Trip/a.txt"].as_deref(), Some(&b"old"[..]));
    assert_eq!(all["Trip (2)"].as_deref(), Some(&b"a file"[..]));
    assert_eq!(all["Trip (3)/a.txt"].as_deref(), Some(&b"new"[..]));
    // A link with that name is there too, even one that leads nowhere.
    std::os::unix::fs::symlink("nowhere", place.dest.join("Trip (4)")).unwrap();
    let to = take_on(&zip, &place, &Plain).unwrap();
    assert_eq!(to, place.dest.join("Trip (5)"));
}

#[test]
fn finish_gives_the_first_free_name() {
    let place = Place::new();
    let part = place.dest.join(".x.pikko-part");
    let finish = |name: &str, taken: &dyn Fn(&str) -> bool| {
        fs::create_dir(&part).unwrap();
        let to = finish(&part, name, true, &Plain, taken, &|| true).unwrap();
        assert!(!part.exists());
        to.file_name().unwrap().to_str().unwrap().to_owned()
    };
    assert_eq!(finish("bin", &|n| n == "bin"), "bin (2)");
    assert_eq!(finish("v1.2", &|_| false), "v1.2");
    // A folder has no ending to keep.
    assert_eq!(finish("v1.2", &|_| false), "v1.2 (2)");
    assert_eq!(finish("v1.2 (2)", &|_| false), "v1.2 (3)");
}

/// A disk that says every name is taken.
struct AllTaken(Cell<u32>);

impl Disk for AllTaken {
    fn free(&self, _: &Path) -> Option<u64> {
        None
    }
    fn rename(&self, _: &Path, _: &Path) -> io::Result<()> {
        self.0.set(self.0.get() + 1);
        Err(io::ErrorKind::AlreadyExists.into())
    }
    fn local_time(&self, _: LocalTime) -> Option<i64> {
        None
    }
    fn clock(&self, _: i64) -> Option<LocalTime> {
        None
    }
}

#[test]
fn finish_gives_up_and_hears_cancel() {
    let place = Place::new();
    let part = place.dest.join(".x.pikko-part");
    fs::write(&part, "zip").unwrap();
    let disk = AllTaken(Cell::new(0));
    let e = finish(&part, "Report.zip", false, &disk, &|_| false, &|| true).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    let tries = disk.0.get();
    assert!((100_000..=100_002).contains(&tries), "{tries}");
    // Cancel is heard between one name and the next.
    let asked = Cell::new(0);
    let go_on = || {
        asked.set(asked.get() + 1);
        asked.get() < 3
    };
    let e = finish(&part, "Report.zip", false, &disk, &|_| false, &go_on).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::Interrupted);
    assert_eq!(disk.0.get(), tries + 2);
    assert!(part.exists());
}

#[test]
fn a_jobs_own_name_is_hidden_and_plain() {
    assert_eq!(part_name("Goa trip", "1f2e"), ".Goa trip.1f2e.pikko-part");
    assert_eq!(part_name("a:b?", "1"), ".a_b_.1.pikko-part");
    assert!(part_name(&"n".repeat(255), "0123456789abcdef").len() <= 200);
}

#[test]
fn a_file_longer_than_it_said_is_stopped() {
    let place = Place::new();
    let zip = Maker::of([
        Item::file("a", b"first"),
        Item::file("b", &vec![0; 10_000_000]).says(10),
    ]);
    let mut most = 0;
    let e = take_from(
        &mut Cursor::new(zip.bytes()),
        "x",
        &place,
        &Plain,
        &mut |p| {
            most = p.bytes;
            true
        },
    );
    assert!(matches!(e, Err(ZipError::Damaged)), "{e:?}");
    assert!(most <= 1_000_000, "{most}");
    assert!(place.is_empty());
}

#[test]
fn a_shorter_file_and_a_wrong_checksum_are_damage() {
    let good = Item::file("a", b"0123456789");
    let wrong = Item {
        crc: 1,
        ..good.clone()
    };
    let cut = Item {
        packed: good.packed[..5].to_vec(),
        says_packed: 5,
        ..good.clone()
    };
    let stored_wrong = Item {
        crc: 1,
        ..Item::stored("a", b"0123456789")
    };
    for bad in [good.says(11), wrong, cut, stored_wrong] {
        let place = Place::new();
        let e = take_on(&Maker::of([bad.clone()]), &place, &Plain);
        assert!(matches!(e, Err(ZipError::Damaged)), "{bad:?} {e:?}");
        assert!(place.is_empty());
    }
}

#[test]
fn a_head_that_is_not_there_is_damage() {
    let zip = Maker::of([Item::file("a", b"aaaa"), Item::file("b", b"bbbb")]);
    let mut bytes = zip.bytes();
    bytes[0] = b'X';
    let place = Place::new();
    let e = take_from(&mut Cursor::new(bytes), "x", &place, &Plain, &mut |_| true);
    assert!(matches!(e, Err(ZipError::Damaged)));
    assert!(place.is_empty());
    // A head whose own fields are so long that the bytes lie in the list.
    let mut bytes = zip.bytes();
    bytes[28..30].copy_from_slice(&5_000u16.to_le_bytes());
    let e = take_from(&mut Cursor::new(bytes), "x", &place, &Plain, &mut |_| true);
    assert!(matches!(e, Err(ZipError::Damaged)));
    assert!(place.is_empty());
}

#[test]
fn the_same_name_twice_gets_a_number() {
    let got = taken([
        Item::file("a.txt", b"1"),
        Item::file("a.txt", b"2"),
        Item::file("a.txt", b"3"),
        Item::file("b", b"file"),
        Item::file("b/c.tar.gz", b"4"),
        Item::file("b/c.tar.gz", b"5"),
    ]);
    let want = [
        ("a.txt", Some("1")),
        ("a (2).txt", Some("2")),
        ("a (3).txt", Some("3")),
        ("b", Some("file")),
        ("b (2)", None),
        ("b (2)/c.tar.gz", Some("4")),
        ("b (2)/c (2).tar.gz", Some("5")),
    ];
    let want = want.map(|(k, v)| (k.to_owned(), v.map(|v| v.as_bytes().to_vec())));
    assert_eq!(got, BTreeMap::from(want));
    // A number no computer can count on from.
    let last = format!("a ({})", u64::MAX);
    let got = taken([Item::file(&last, b"1"), Item::file(&last, b"2")]);
    let names: Vec<_> = got.keys().map(String::as_str).collect();
    assert_eq!(names, [last.as_str(), "a (2)"]);
    // The longest name there can be still gets one.
    let long = "n".repeat(251) + ".txt";
    let got = taken([Item::file(&long, b"1"), Item::file(&long, b"2")]);
    assert_eq!(got.len(), 2);
    assert!(got.keys().all(|k| k.len() <= 255 && k.ends_with(".txt")));
}

/// A stick: `A.txt` and `a.txt` are one name, as are all that differ only in
/// letters whose big or small ones are the same. Some letters can't be in a
/// name. Counts the tries.
#[derive(Default)]
struct Stick {
    names: RefCell<std::collections::HashSet<String>>,
    tries: Cell<usize>,
}

impl Stick {
    fn check(&self, at: &Path) -> io::Result<()> {
        self.tries.set(self.tries.get() + 1);
        let name = at.file_name().unwrap().to_str().unwrap();
        if name.contains([':', '?', '*']) || name.ends_with([' ', '.']) {
            return Err(io::Error::from_raw_os_error(22)); // EINVAL
        }
        if !self
            .names
            .borrow_mut()
            .insert(at.to_str().unwrap().to_lowercase().to_uppercase())
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(())
    }
}

impl Disk for Stick {
    fn free(&self, _: &Path) -> Option<u64> {
        None
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.check(to)?;
        Plain.rename(from, to)
    }
    fn local_time(&self, _: LocalTime) -> Option<i64> {
        None
    }
    fn clock(&self, _: i64) -> Option<LocalTime> {
        None
    }
    fn make_file(&self, at: &Path, mode: u32) -> io::Result<File> {
        self.check(at)?;
        Plain.make_file(at, mode)
    }
    fn make_folder(&self, at: &Path, mode: u32) -> io::Result<()> {
        self.check(at)?;
        Plain.make_folder(at, mode)
    }
}

#[test]
fn big_and_small_letters_on_a_stick() {
    let items = [
        Item::file("A.txt", b"1"),
        Item::file("a.txt", b"2"),
        Item::file("Photos/x", b"3"),
        Item::file("photos/x", b"4"),
    ];
    let place = Place::new();
    let to = take_on(&Maker::of(items.clone()), &place, &Stick::default()).unwrap();
    let names: Vec<_> = tree(&to).into_keys().collect();
    let want = [
        "A.txt",
        "Photos",
        "Photos/x",
        "a (2).txt",
        "photos (2)",
        "photos (2)/x",
    ];
    assert_eq!(names, want);
    // On this computer's own disk, whichever kind it is, all four are there.
    let files = taken(items).into_values().flatten().collect::<Vec<_>>();
    assert_eq!(files.len(), 4);
}

#[test]
fn equal_names_cost_about_one_try_each() {
    let n = 20_000;
    let items = (0..n).map(|i| match i % 4 {
        0 => Item::stored("a.txt", b""),
        1 => Item::stored("A (7).TXT", b""),
        2 => Item::stored("a (2).txt", b""),
        _ => Item::stored(format!("{}{i}", "n".repeat(250)), b""),
    });
    let (place, stick) = (Place::new(), Stick::default());
    let to = take_on(&Maker::of(items), &place, &stick).unwrap();
    assert_eq!(fs::read_dir(to).unwrap().count(), n);
    assert!(stick.tries.get() < 3 * n, "{}", stick.tries.get());
    // `s` and the old `ſ` have the same big letter, `k` and the sign for
    // Kelvin the same small one: 1,024 names that are all one on a stick.
    for (a, b) in [('s', 'ſ'), ('k', '\u{212A}')] {
        let items = (0..1_024u32).map(|i| {
            let letter = |bit: u32| if i >> bit & 1 == 0 { a } else { b };
            Item::stored((0..10).map(letter).collect::<String>(), b"")
        });
        let (place, stick) = (Place::new(), Stick::default());
        take_on(&Maker::of(items), &place, &stick).unwrap();
        assert!(stick.tries.get() < 3 * 1_024, "{}", stick.tries.get());
    }
}

#[test]
fn a_name_the_disk_refuses_is_cleaned() {
    let place = Place::new();
    let items = [
        Item::file("12:30?.txt", b"1"),
        Item::file("12_30_.txt", b"2"),
        Item::file("what? /a*b", b"3"),
        Item::file("fine.txt", b"4"),
        // Cut to 140 letters, these end with a space and with a dot.
        Item::file(format!(":{} {}", "s".repeat(138), "x".repeat(40)), b"5"),
        Item::file(format!(":{}.{}", "t".repeat(138), "x".repeat(40)), b"6"),
    ];
    let zip = Maker::of(items);
    let mut zip = Cursor::new(zip.bytes());
    let to = take_from(&mut zip, "Goa: 1?", &place, &Stick::default(), &mut |_| {
        true
    })
    .unwrap();
    assert_eq!(to, place.dest.join("Goa_ 1_"));
    let names: Vec<_> = tree(&to).into_keys().collect();
    let [space, dot] = ["s", "t"].map(|letter| format!("_{}", letter.repeat(138)));
    let want = [
        "12_30_ (2).txt",
        "12_30_.txt",
        space.as_str(),
        dot.as_str(),
        "fine.txt",
        "what_",
        "what_/a_b",
    ];
    assert_eq!(names, want);
}

/// What this person's settings take away from new files.
fn mask(place: &Place) -> u32 {
    use std::os::unix::fs::OpenOptionsExt;
    let probe = place.dest.join("probe");
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o777)
        .open(&probe)
        .unwrap();
    let mode = fs::metadata(&probe).unwrap().permissions().mode() & 0o777;
    fs::remove_file(probe).unwrap();
    0o777 & !mode
}

#[test]
fn a_program_stays_one_without_extra_rights() {
    let place = Place::new();
    let mask = mask(&place);
    let file = |name: &str, mode| Item::file(name, b"#!").mode(mode);
    let zip = Maker::of([
        file("setuid", 0o104755),
        file("setgid and sticky", 0o103777),
        file("read only", 0o100444),
        file("nothing", 0o100000),
        file("from windows", 0),
        Item::folder("d/").mode(0o047000),
        Item::folder("w/").mode(0),
    ]);
    let to = take_on(&zip, &place, &Plain).unwrap();
    for (name, want) in [
        ("setuid", 0o755),
        ("setgid and sticky", 0o777),
        ("read only", 0o644),
        ("nothing", 0o600),
        ("from windows", 0o666),
        ("d", 0o700),
        ("w", 0o777),
    ] {
        let mode = fs::metadata(to.join(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, want & !mask, "{name} {mode:o}");
    }
}

#[test]
fn a_folder_that_cannot_be_written_says_so() {
    let place = Place::new();
    let closed = fs::Permissions::from_mode(0o500);
    fs::set_permissions(&place.dest, closed).unwrap();
    if File::create(place.dest.join("probe")).is_ok() {
        return; // this is root, whom nothing stops
    }
    let e = take_on(&Maker::of([Item::file("a", b"a")]), &place, &Plain);
    assert_eq!(kind(e.unwrap_err()), io::ErrorKind::PermissionDenied);
    assert!(place.is_empty());
    let gone = Place {
        dest: place.dest.join("gone"),
        ..Place::new()
    };
    let e = take_on(&Maker::of([Item::file("a", b"a")]), &gone, &Plain);
    assert_eq!(kind(e.unwrap_err()), io::ErrorKind::NotFound);
}

// ---------------------------------------------------------------------- room

#[test]
fn it_has_to_fit() {
    const GB: u64 = 1_000_000_000;
    let of = |size: u64| plan([Item::file("a", b"").says(size)]);
    let words = |p: &Plan, free, own| p.fits(Some(free), own).err().map(|e| e.words().unwrap());
    // Whole blocks of 4,096 bytes.
    let p = of(10_000);
    assert_eq!(words(&p, 12_288, false), None);
    assert_eq!(
        words(&p, 12_287, false).unwrap(),
        "This zip needs 12 KB, and only 12 KB is free there."
    );
    assert_eq!(
        words(&of(40 * GB), 12 * GB, true).unwrap(),
        "This zip needs 40 GB, and only 12 GB is free there."
    );
    // Over 100 MB, the computer's own disk keeps 1 GB; a stick needn't.
    let p = of(101_000_000);
    let needed = 101_000_000u64.div_ceil(4096) * 4096;
    assert_eq!(words(&p, needed + GB, true), None);
    assert_eq!(
        words(&p, needed + GB - 1, true).unwrap(),
        "This zip needs 101 MB, which would leave less than 1 GB free on this computer."
    );
    assert_eq!(words(&p, needed, false), None);
    let small = of(99_000_000);
    assert_eq!(words(&small, 100_000_000, true), None);
    // Sizes made up so that their sum comes out small.
    let trick = plan([
        Item::file("a", b"").says(1 << 63),
        Item::file("b", b"").says(1 << 63),
    ]);
    for free in [None, Some(0), Some(u64::MAX)] {
        let e = trick.fits(free, false).unwrap_err();
        let want = "This zip needs more room than any disk has.";
        assert_eq!(e.words().unwrap(), want);
    }
    // A disk that doesn't say is tried.
    assert!(p.fits(None, true).is_ok());
}

#[test]
fn the_question() {
    let of = |size: u64| plan([Item::file("a", b"").says(size)]);
    assert_eq!(
        of(40_000_000_000).question(2_000_000).unwrap(),
        "This 2 MB zip holds 40 GB. Extract it anyway?"
    );
    assert_eq!(of(1_000_000_000).question(1_000), None);
    assert!(of(1_000_000_001).question(1_000).is_some());
    assert_eq!(of(2_000_000_000).question(20_000_000), None);
    assert!(of(2_000_000_001).question(20_000_000).is_some());
}

/// A disk that other programs fill while a job runs.
struct Filling(Cell<u64>);

impl Disk for Filling {
    fn free(&self, _: &Path) -> Option<u64> {
        let free = self.0.get();
        self.0.set(free / 1_000);
        Some(free)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Plain.rename(from, to)
    }
    fn local_time(&self, _: LocalTime) -> Option<i64> {
        None
    }
    fn clock(&self, _: i64) -> Option<LocalTime> {
        None
    }
}

#[test]
fn room_is_checked_while_writing() {
    // In the middle of one long file, and between many small ones.
    let long = Maker::of([Item::file("film", &vec![0; 80_000_000])]);
    let many = Maker::of((0..1_000).map(|i| Item::stored(format!("{i}"), &[1; 100])));
    for zip in [long, many] {
        let place = Place::new();
        let disk = Filling(Cell::new(10_000_000_000));
        let e = take_on(&zip, &place, &disk);
        assert_eq!(kind(e.unwrap_err()), io::ErrorKind::StorageFull);
        assert!(place.is_empty());
        assert!(disk.0.get() < 10_000_000_000);
    }
}

/// A disk whose files take no bytes.
#[cfg(target_os = "linux")]
struct Broken(fn() -> File);

#[cfg(target_os = "linux")]
impl Disk for Broken {
    fn free(&self, _: &Path) -> Option<u64> {
        None
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Plain.rename(from, to)
    }
    fn local_time(&self, _: LocalTime) -> Option<i64> {
        None
    }
    fn clock(&self, _: i64) -> Option<LocalTime> {
        None
    }
    fn make_file(&self, at: &Path, _: u32) -> io::Result<File> {
        File::create(at)?;
        Ok((self.0)())
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_leaves_nothing() {
    let full = Broken(|| OpenOptions::new().write(true).open("/dev/full").unwrap());
    let place = Place::new();
    let e = take_on(&Maker::of([Item::file("a", b"a")]), &place, &full);
    assert_eq!(kind(e.unwrap_err()), io::ErrorKind::StorageFull);
    assert!(place.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn a_file_the_disk_cannot_hold_says_so() {
    // The end of the longest file this disk takes: one more byte is too many.
    let end = Broken(|| {
        let mut f = tempfile::tempfile().unwrap();
        for longest in [i64::MAX as u64, 17_592_186_040_320] {
            if f.seek(SeekFrom::Start(longest)).is_ok() {
                break;
            }
        }
        f
    });
    let place = Place::new();
    let e = take_on(&Maker::of([Item::file("a", b"a")]), &place, &end);
    assert_eq!(kind(e.unwrap_err()), io::ErrorKind::FileTooLarge);
    assert!(place.is_empty());
}

// -------------------------------------------------------------------- cancel

#[test]
fn cancel_leaves_nothing() {
    let many = Maker::of((0..3).map(|i| Item::file(format!("d{i}/{i}.txt"), b"x")));
    let long = Maker::of([Item::file("film", &vec![0; 50_000_000])]);
    type GoOn = fn(Progress) -> bool;
    let stop: [(&Maker, GoOn); 3] = [
        (&many, |p| p.files < 1),
        (&long, |p| p.bytes < 20_000_000),
        (&many, |_| false),
    ];
    for (zip, go_on) in stop {
        let place = Place::new();
        let mut last = Progress::default();
        let mut tick = |p| {
            last = p;
            go_on(p)
        };
        let mut bytes = Cursor::new(zip.bytes());
        let e = take_from(&mut bytes, "x", &place, &Plain, &mut tick);
        assert!(matches!(e, Err(ZipError::Stopped)), "{e:?}");
        assert!(place.is_empty());
        place.others_unchanged();
        // At once, not at the end of the file.
        assert!(last.bytes < 20_200_000, "{last:?}");
    }
}

/// Two million bytes of nothing: 400,000 empty pieces, and the last one.
#[test]
fn a_file_that_gives_nothing_out_can_be_stopped() {
    let mut packed = [0, 0, 0, 0xFF, 0xFF].repeat(400_000);
    packed.extend([1, 0, 0, 0xFF, 0xFF]);
    let item = Item {
        says_packed: packed.len() as u64,
        packed,
        method: 8,
        ..Item::stored("a", b"")
    };
    let zip = Maker::of([item]).bytes();
    let take = |most: u32| {
        let place = Place::new();
        let mut zip = Sparse::new(zip.len() as u64, vec![(0, zip.clone())]);
        let mut asked = 0;
        let done = take_from(&mut zip, "x", &place, &Plain, &mut |_| {
            asked += 1;
            asked <= most
        });
        place.others_unchanged();
        (done.map(drop), place.all().len(), zip.read.get())
    };
    let (done, there, _) = take(u32::MAX);
    assert!(matches!((&done, there), (Ok(()), 2)), "{done:?} {there}");
    let (done, there, read) = take(3);
    assert!(
        matches!((&done, there), (Err(ZipError::Stopped), 0)),
        "{done:?} {there}"
    );
    // At once, not at its end.
    assert!(read < 500_000, "{read}");
}

// ------------------------------------------------------- zips made elsewhere

#[test]
fn a_file_at_five_gigabytes_comes_out() {
    let at = 5_000_000_000;
    let a = Item::file("a.txt", b"far away");
    let list = a.entry(at);
    let list_at = at + 1_000;
    let maker = Maker {
        big: true,
        ..Maker::default()
    };
    let end = maker.end(list_at, list.len() as u64, 1);
    let mut zip = Sparse::new(
        list_at + (list.len() + end.len()) as u64,
        vec![
            (at, [a.head(), a.packed.clone()].concat()),
            (list_at, [list, end].concat()),
        ],
    );
    let place = Place::new();
    let to = take_from(&mut zip, "x", &place, &Plain, &mut |_| true).unwrap();
    assert_eq!(fs::read(to.join("a.txt")).unwrap(), b"far away");
}

/// Takes out one of tests/data/zips, whose README says what made it.
fn sample(name: &str) -> (Place, PathBuf) {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/zips");
    let mut zip = File::open(data.join(name)).unwrap();
    let place = Place::new();
    let to = take_from(&mut zip, "sample", &place, &Plain, &mut |_| true).unwrap();
    (place, to)
}

#[test]
fn zips_from_a_mac_windows_and_linux() {
    let file = |bytes: &str| Some(bytes.as_bytes().to_vec());
    let all = BTreeMap::from([
        ("notes.txt", file("Bring the blue towel.\n")),
        ("day 1", None),
        ("day 1/beach.txt", file(&"Sand everywhere.\n".repeat(200))),
        ("day 1/படங்கள்.txt", file("Photos\n")),
        ("empty", None),
    ]);
    let mut linux = all.clone();
    linux.insert("hello.sh", file("#!/bin/sh\necho hello\n"));
    linux.insert(".hidden", file("hidden\n"));
    for (zip, want) in [
        ("mac.zip", all.clone()),
        ("linux.zip", linux),
        ("powershell.zip", all),
    ] {
        let (place, to) = sample(zip);
        assert_eq!(to, place.dest.join("Goa trip"), "{zip}");
        let got = tree(&to);
        let got: BTreeMap<_, _> = got.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        assert_eq!(got, want, "{zip}");
        for name in want.iter().filter(|(_, v)| v.is_some()).map(|(k, _)| k) {
            // 2025-07-14 09:30:20
            let at = fs::metadata(to.join(name)).unwrap().mtime();
            assert_eq!(at, 1_752_485_420, "{zip} {name}");
        }
        let mode = |name: &str| fs::metadata(to.join(name)).unwrap().permissions().mode();
        if zip == "linux.zip" {
            assert_eq!(mode("hello.sh") & 0o700, 0o700);
            assert_eq!(mode(".hidden") & 0o777, 0o600);
        }
    }
}

#[test]
fn deflate64_comes_out() {
    let one: String = (1..=9_000).map(|i| format!("{i}\n")).collect();
    let (_place, to) = sample("deflate64.zip");
    let got = fs::read_to_string(to.join("far.txt")).unwrap();
    assert!(got == one.repeat(3), "{} bytes", got.len());
}

#[test]
fn a_deflate64_file_that_ends_early_is_damage() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/zips");
    let whole = fs::read(data.join("deflate64.zip")).unwrap();
    // The bytes of `far.txt`, the one file in it.
    let packed = &whole[37..10_039];
    let first = |n: usize| Item {
        packed: packed[..n].to_vec(),
        says_packed: n as u64,
        method: 9,
        crc: 0xC94D_9E6F,
        ..Item::stored("far.txt", b"").says(131_679)
    };
    assert_eq!(taken([first(packed.len())]).len(), 1);
    for n in [0, 1, 100, 5_000, 9_000] {
        let place = Place::new();
        let e = take_on(&Maker::of([first(n)]), &place, &Plain);
        assert!(matches!(e, Err(ZipError::Damaged)), "{n} {e:?}");
        assert!(place.is_empty());
    }
}

/// The library that unpacks it is a small one: whatever it is given, it has to
/// come back with an answer.
#[test]
fn damaged_deflate64_leaves_nothing() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/zips");
    let whole = fs::read(data.join("deflate64.zip")).unwrap();
    let mut dice = Dice(20_261_218);
    let mut refused = 0;
    for round in 0..600 {
        let mut zip = whole.clone();
        for _ in 0..=dice.below(4) {
            let at = dice.below(zip.len());
            zip[at] = dice.below(256) as u8;
        }
        let place = Place::new();
        let mut bytes = Cursor::new(zip);
        let done = take_from(&mut bytes, "x", &place, &Plain, &mut |_| true);
        place.others_unchanged();
        assert_eq!(done.is_err(), place.is_empty(), "{round}");
        refused += usize::from(done.is_err());
    }
    assert!(refused > 400, "{refused}");
}

/// Numbers that look random and are the same every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn path(&mut self) -> String {
        const PARTS: [&str; 22] = [
            "a",
            "a",
            "A",
            "b",
            "b",
            "a.txt",
            "a.txt",
            "a (2).txt",
            "",
            ".",
            "...",
            "..",
            "C:",
            "c:d",
            "\u{202e}gpj.exe",
            "new\nline",
            "nul\0",
            "__MACOSX",
            ".DS_Store",
            ".profile",
            "\u{0BAA}\u{0B9F}\u{0BAE}\u{0BCD}",
            "long",
        ];
        let mut path = String::new();
        for _ in 0..=self.below(4) {
            match PARTS[self.below(PARTS.len())] {
                "long" => path += &"l".repeat(self.below(400)),
                part => path += part,
            }
            path += ["/", "/", "/", "\\"][self.below(4)];
        }
        if self.below(5) > 0 {
            path.pop();
        }
        path
    }

    fn item(&mut self) -> Item {
        let path = self.path();
        let bytes = vec![b'x'; self.below(3_000)];
        let item = match self.below(12) {
            0 => Item::link(&path, "../../beside/keep.txt"),
            1 => Item::folder(&path),
            2 => Item::stored(&path, b"").mode(0o020666),
            3..6 => Item::stored(&path, &bytes),
            _ => Item::file(&path, &bytes),
        };
        match self.below(10) {
            0 => item.flags(0),
            1 => item.says(self.0),
            2 => item.mode(0),
            _ => item,
        }
    }
}

#[test]
fn thousands_of_random_zips() {
    let mut dice = Dice(20_261_217);
    let (mut fine, mut refused) = (0, 0);
    for round in 0..4_000 {
        let place = Place::new();
        let items: Vec<_> = (0..=dice.below(5)).map(|_| dice.item()).collect();
        let mut zip = Maker::of(items).bytes();
        // Every other one gets some of its bytes changed, or is cut.
        if round % 2 == 1 {
            for _ in 0..=dice.below(4) {
                let at = dice.below(zip.len());
                zip[at] = dice.below(256) as u8;
            }
            if dice.below(8) == 0 {
                zip.truncate(dice.below(zip.len()));
            }
        }
        let mut bytes = Cursor::new(zip);
        let done = take_from(&mut bytes, "x", &place, &Plain, &mut |_| true);
        place.others_unchanged();
        let there = fs::read_dir(&place.dest).unwrap().count();
        match done {
            Ok(to) => {
                assert_eq!((there, to.parent()), (1, Some(&*place.dest)), "{round}");
                fine += 1;
            }
            Err(e) => {
                assert_eq!(there, 0, "{round} {e:?}");
                refused += 1;
            }
        }
    }
    assert!(fine > 800 && refused > 800, "{fine} {refused}");
}

/// The most memory this program has used, in MB.
#[cfg(target_os = "linux")]
fn most_memory() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    let kb = line.split_whitespace().nth(1).unwrap();
    kb.parse::<u64>().unwrap() / 1_000
}

/// Alone, as it writes 5 GB and measures the memory of the whole program:
/// `cargo test -p pikko-apps-core --test zips -- --ignored over_four`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "writes 5 GB"]
fn over_four_gigabytes_in_little_memory() {
    const SIZE: u64 = 5_000_000_000;
    let mut zeros = crc32fast::Hasher::new();
    let mb = vec![0u8; 1_000_000];
    for _ in 0..SIZE / 1_000_000 {
        zeros.update(&mb);
    }
    let film = Item {
        crc: zeros.finalize(),
        says_packed: SIZE,
        ..Item::stored("film.mp4", b"").says(SIZE)
    };
    let small = Item::file("after it.txt", b"still here");
    let (film_end, list_at) = (SIZE + 1_000, SIZE + 2_000);
    let list = [film.entry(0), small.entry(film_end)].concat();
    let maker = Maker {
        big: true,
        ..Maker::default()
    };
    let end = maker.end(list_at, list.len() as u64, 2);
    let mut zip = Sparse::new(
        list_at + (list.len() + end.len()) as u64,
        vec![
            (0, film.head()),
            (film_end, [small.head(), small.packed.clone()].concat()),
            (list_at, [list, end].concat()),
        ],
    );
    let place = Place::new();
    let to = take_from(&mut zip, "x", &place, &Plain, &mut |_| true).unwrap();
    assert_eq!(fs::metadata(to.join("film.mp4")).unwrap().len(), SIZE);
    assert_eq!(fs::read(to.join("after it.txt")).unwrap(), b"still here");
    let used = most_memory();
    println!("5 GB: {used} MB of memory");
    assert!(used < 50, "{used} MB");
}

/// The zip that takes the most memory of all that are allowed: the bytes of
/// the zip itself are not counted, as Files never has them in memory.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "measures the whole program"]
fn the_longest_list_in_little_memory() {
    let path = tempfile::NamedTempFile::new().unwrap();
    {
        let mut out = io::BufWriter::new(path.as_file());
        let (mut at, mut len) = (0, 0);
        let mut list = tempfile::tempfile().unwrap();
        let mut to_list = io::BufWriter::new(&mut list);
        for i in 0..100_000 {
            let i = Item::stored(format!("{i:0>255}"), b"");
            let entry = i.entry(at);
            let head = i.head();
            to_list.write_all(&entry).unwrap();
            out.write_all(&head).unwrap();
            at += head.len() as u64;
            len += entry.len() as u64;
        }
        to_list.flush().unwrap();
        drop(to_list);
        list.seek(SeekFrom::Start(0)).unwrap();
        io::copy(&mut list, &mut out).unwrap();
        out.write_all(&Maker::default().end(at, len, 100_000))
            .unwrap();
        out.flush().unwrap();
    }
    let before = most_memory();
    let place = Place::new();
    let mut zip = File::open(path.path()).unwrap();
    let to = take_from(&mut zip, "x", &place, &Plain, &mut |_| true).unwrap();
    assert_eq!(fs::read_dir(to).unwrap().count(), 100_000);
    let used = most_memory();
    println!("100,000 long names: {used} MB of memory ({before} MB before)");
    assert!(used < 50, "{used} MB");
}

// -------------------------------------------------------------- making a zip

/// Things to compress.
struct Things(tempfile::TempDir);

impl Things {
    /// Files, with the folders they are in. A name that ends with `/` is an
    /// empty folder.
    fn new(all: &[(&str, &[u8])]) -> Things {
        let things = Things(tempfile::tempdir().unwrap());
        for (name, bytes) in all {
            let at = things.at(name);
            if name.ends_with('/') {
                fs::create_dir_all(at).unwrap();
            } else {
                fs::create_dir_all(at.parent().unwrap()).unwrap();
                fs::write(at, bytes).unwrap();
            }
        }
        things
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }
}

/// Makes a zip of `items` in `place`, as Files does. Where it is.
fn make(
    items: &[PathBuf],
    from: &dyn Origin,
    place: &Place,
    disk: &dyn Disk,
    tick: &mut dyn FnMut(Progress) -> bool,
) -> Result<PathBuf, ZipError> {
    let load = gather(items, from, &|| true)?;
    let name = zip_name(items, items[0].is_dir());
    let part = place.dest.join(part_name(&name, "1f2e"));
    compress(load, from, &part, false, disk, tick)?;
    finish(&part, &name, false, disk, &|_| false, &|| true).map_err(ZipError::Io)
}

fn made(items: &[PathBuf], place: &Place) -> PathBuf {
    make(items, &Plain, place, &Plain, &mut |_| true).unwrap()
}

/// Why there is no zip of `items`, in the words for the person.
fn not_made(
    items: &[PathBuf],
    from: &dyn Origin,
    tick: &mut dyn FnMut(Progress) -> bool,
) -> String {
    let place = Place::new();
    let e = make(items, from, &place, &Plain, tick).unwrap_err();
    assert!(place.is_empty(), "{e:?}");
    place.others_unchanged();
    e.making_words().unwrap()
}

/// Takes everything out of `zip` again, somewhere else.
fn back(zip: &Path) -> (Place, PathBuf) {
    let place = Place::new();
    let name = zip.file_name().unwrap().to_str().unwrap();
    let mut file = File::open(zip).unwrap();
    let to = take_from(&mut file, stem(name), &place, &Plain, &mut |_| true).unwrap();
    (place, to)
}

/// What is in the zip of `items`, as text: its files with their bytes, and
/// its folders.
fn inside(items: &[PathBuf]) -> BTreeMap<String, Option<String>> {
    let place = Place::new();
    let (_back, to) = back(&made(items, &place));
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    tree(&to)
        .into_iter()
        .map(|(k, v)| (k, v.map(text)))
        .collect()
}

fn texts<const N: usize>(all: [(&str, Option<&str>); N]) -> BTreeMap<String, Option<String>> {
    all.map(|(k, v)| (k.to_owned(), v.map(str::to_owned)))
        .into()
}

/// Gives `at`, a file or a folder, the date `unix`.
fn date(at: &Path, unix: i64) {
    let d = Duration::from_secs(unix.unsigned_abs());
    let when = match unix {
        ..0 => SystemTime::UNIX_EPOCH - d,
        _ => SystemTime::UNIX_EPOCH + d,
    };
    let times = FileTimes::new().set_modified(when);
    File::open(at).unwrap().set_times(times).unwrap();
}

/// The numbers at `at` in a zip.
fn u16_in(zip: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([zip[at], zip[at + 1]])
}

#[test]
fn there_and_back() {
    let long: Vec<u8> = (0..200_000u32)
        .flat_map(|i| (i / 7).to_le_bytes())
        .collect();
    let things = Things::new(&[
        ("Goa trip/notes.txt", b"Bring the blue towel.\n"),
        ("Goa trip/.hidden", b"hidden"),
        ("Goa trip/.config/deep/settings", b"on"),
        (
            "Goa trip/day 1/\u{0BAA}\u{0B9F}\u{0BAE}\u{0BCD}.txt",
            b"Photos",
        ),
        ("Goa trip/day 1/\u{1F3D6}/long.bin", &long),
        ("Goa trip/day 1/\u{1F3D6}/long.mp4", &long),
        ("Goa trip/run.sh", b"#!/bin/sh\necho hello\n"),
        ("Goa trip/empty", b""),
        ("Goa trip/empty folder/", b""),
    ]);
    let top = things.at("Goa trip");
    let place = Place::new();
    let mask = mask(&place);
    for (name, mode) in [
        ("notes.txt", 0o640),
        ("run.sh", 0o755),
        (".hidden", 0o600),
        ("day 1", 0o700),
        ("empty folder", 0o750),
    ] {
        fs::set_permissions(top.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    // Dates to the second, also odd ones, and those of folders.
    let all: Vec<String> = tree(&top).into_keys().collect();
    for (name, i) in all.iter().zip(0..) {
        date(&top.join(name), 1_500_000_001 + i * 100_000);
    }
    date(&top, 1_400_000_001);

    let mut seen = Vec::new();
    let zip = make(
        std::slice::from_ref(&top),
        &Plain,
        &place,
        &Plain,
        &mut |p| {
            seen.push(p);
            true
        },
    )
    .unwrap();
    assert_eq!(zip, place.dest.join("Goa trip.zip"));
    assert_eq!(place.all().len(), 1);
    place.others_unchanged();
    assert!(fs::metadata(&zip).unwrap().len() < 1_200_000);

    let (there, to) = back(&zip);
    assert_eq!(to, there.dest.join("Goa trip"));
    assert!(tree(&to) == tree(&top), "{:?}", tree(&to).keys());
    for name in all.iter().map(String::as_str).chain([""]) {
        let facts = |top: &Path| {
            let m = fs::metadata(top.join(name)).unwrap();
            (m.mtime(), m.permissions().mode() & 0o777 & !mask)
        };
        assert_eq!(facts(&to), facts(&top), "{name}");
    }

    // It says how far it is, piece by piece, up to the end.
    let bytes = tree(&top).values().flatten().map(|b| b.len() as u64).sum();
    assert_eq!(seen.last(), Some(&Progress { files: 8, bytes }));
    for w in seen.windows(2) {
        assert!(w[0].bytes <= w[1].bytes && w[1].bytes - w[0].bytes <= 128 * 1024);
    }
}

#[test]
fn the_same_things_make_the_same_zip() {
    let names: Vec<String> = (0..50).map(|i| format!("d/{}.txt", i * 37 % 50)).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    let things = Things::new(&files);
    let place = Place::new();
    let [one, two] = [1, 2].map(|_| fs::read(made(&[things.at("d")], &place)).unwrap());
    assert!(one == two);
}

#[test]
fn one_item_and_several() {
    let name = |name: &str, folder| zip_name(&[Path::new("/x").join(name)], folder);
    for (file, want) in [
        ("Report.pdf", "Report.zip"),
        ("Report", "Report.zip"),
        ("notes.tar.gz", "notes.zip"),
        ("photos.zip", "photos.zip"),
        // Not hidden, and not an ending.
        (".bashrc", "bashrc.zip"),
        ("Dr. Rao", "Dr. Rao.zip"),
        ("...", "Archive.zip"),
        ("a\u{202e}gpj.exe", "a_gpj.zip"),
    ] {
        assert_eq!(name(file, false), want);
    }
    assert_eq!(name("v1.2", true), "v1.2.zip");
    assert_eq!(name(".config", true), "config.zip");
    let long = name(&"n".repeat(255), true);
    assert!(long.len() <= 210 && long.ends_with(".zip"));

    let things = Things::new(&[
        ("Report.pdf", b"report"),
        ("Photos/a.jpg", b"a"),
        ("Photos/b/c.jpg", b"c"),
    ]);
    let (report, photos) = (things.at("Report.pdf"), things.at("Photos"));
    assert_eq!(
        inside(std::slice::from_ref(&report)),
        texts([("Report.pdf", Some("report"))])
    );
    let want = [("a.jpg", Some("a")), ("b", None), ("b/c.jpg", Some("c"))];
    assert_eq!(inside(std::slice::from_ref(&photos)), texts(want));
    let both = [report, photos];
    let want = [
        ("Photos", None),
        ("Photos/a.jpg", Some("a")),
        ("Photos/b", None),
        ("Photos/b/c.jpg", Some("c")),
        ("Report.pdf", Some("report")),
    ];
    assert_eq!(inside(&both), texts(want));
    // Nothing is replaced: the second one gets a number.
    let place = Place::new();
    assert_eq!(made(&both, &place), place.dest.join("Archive.zip"));
    assert_eq!(made(&both, &place), place.dest.join("Archive (2).zip"));
    let one = fs::read(place.dest.join("Archive.zip")).unwrap();
    assert!(one == fs::read(place.dest.join("Archive (2).zip")).unwrap());
}

#[test]
fn the_same_name_from_two_folders() {
    // Files found in several places and compressed together.
    let things = Things::new(&[
        ("a/report.pdf", b"1"),
        ("b/report.pdf", b"2"),
        ("c/report (2).pdf", b"3"),
        ("a/Photos/x", b"4"),
        ("b/Photos/x", b"5"),
    ]);
    let items = [
        "a/report.pdf",
        "b/report.pdf",
        "c/report (2).pdf",
        "a/Photos",
        "b/Photos",
    ];
    let want = [
        ("report.pdf", Some("1")),
        ("report (2).pdf", Some("2")),
        ("report (3).pdf", Some("3")),
        ("Photos", None),
        ("Photos/x", Some("4")),
        ("Photos (2)", None),
        ("Photos (2)/x", Some("5")),
    ];
    assert_eq!(inside(&items.map(|i| things.at(i))), texts(want));
}

#[test]
fn links_are_left_out_and_counted() {
    use std::os::unix::fs::symlink;
    let things = Things::new(&[("d/a.txt", b"a"), ("secret/key", b"key"), ("l/", b"")]);
    let d = things.at("d");
    symlink(things.at("secret/key"), d.join("to a file")).unwrap();
    symlink(things.at("secret"), d.join("to a folder")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(d.join("s")).unwrap();
    let load = gather(std::slice::from_ref(&d), &Plain, &|| true).unwrap();
    assert_eq!((load.files(), load.size()), (1, 1));
    assert_eq!(
        load.left_out().unwrap(),
        "2 links and 1 special file were left out."
    );
    assert_eq!(inside(&[d]), texts([("a.txt", Some("a"))]));
    // Nothing but a link. A folder with nothing else in it is still one.
    let link = things.at("link");
    symlink(things.at("secret"), &link).unwrap();
    assert_eq!(
        not_made(std::slice::from_ref(&link), &Plain, &mut |_| true),
        "There is nothing to compress here. 1 link was left out."
    );
    symlink(things.at("secret"), things.at("l/link")).unwrap();
    assert_eq!(inside(&[things.at("l"), link]), texts([]));
}

#[test]
fn names_become_ones_that_come_out_again() {
    let things = Things::new(&[
        ("d/a\\b.txt", b"1"),
        ("d/a_b.txt", b"2"),
        ("d/a\u{202e}b.txt", b"3"),
        ("d/new\nline/x\\y", b"4"),
        ("C:", b"5"),
    ]);
    let want = [
        ("C_", Some("5")),
        ("d", None),
        ("d/a_b.txt", Some("2")),
        ("d/a_b (2).txt", Some("1")),
        ("d/a_b (3).txt", Some("3")),
        ("d/new_line", None),
        ("d/new_line/x_y", Some("4")),
    ];
    assert_eq!(inside(&[things.at("d"), things.at("C:")]), texts(want));
}

/// Names from before everyone wrote them the same way. (A Mac has none.)
#[cfg(target_os = "linux")]
#[test]
fn names_that_are_no_text() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let things = Things::new(&[("d/caf_.txt", b"1")]);
    let old = |b: &[u8]| things.at("d").join(OsStr::from_bytes(b));
    fs::write(old(b"caf\xe9.txt"), "2").unwrap();
    fs::create_dir(old(b"\xff")).unwrap();
    fs::write(old(b"\xff").join(OsStr::from_bytes(b"\xfe")), "3").unwrap();
    let want = [
        ("_", None),
        ("_/_", Some("3")),
        ("caf_.txt", Some("1")),
        ("caf_ (2).txt", Some("2")),
    ];
    assert_eq!(inside(&[things.at("d")]), texts(want));
    assert_eq!(zip_name(&[old(b"caf\xe9.txt")], false), "caf_.zip");
}

/// Also the marks that only say which way to read: they turn `exe.pdf`
/// around as well.
#[test]
fn marks_that_turn_text_around_go() {
    for c in ['\u{200e}', '\u{200f}', '\u{61c}', '\u{202e}', '\u{2067}'] {
        let name = format!("Report{c}.pdf");
        assert_eq!(
            zip_name(&[PathBuf::from(name)], false),
            "Report_.zip",
            "{c:?}"
        );
    }
    let things = Things::new(&[("d/a\u{200f}b.txt", b"1")]);
    assert_eq!(inside(&[things.at("d")]), texts([("a_b.txt", Some("1"))]));
}

/// A file that is gone as soon as it was listed.
struct Gone(&'static str);

impl Origin for Gone {
    fn facts(&self, at: &Path) -> io::Result<Metadata> {
        if at.ends_with(self.0) {
            return Err(io::ErrorKind::NotFound.into());
        }
        Plain.facts(at)
    }
    fn list(&self, at: &Path, each: &mut dyn FnMut(OsString, Metadata) -> bool) -> io::Result<()> {
        Plain.list(at, each)
    }
    fn open(&self, at: &Path) -> io::Result<File> {
        Plain.open(at)
    }
}

/// `a_b.txt` went away after the list was read, so `a\b.txt` could have
/// its name: a zip has every name once.
#[test]
fn a_name_is_in_a_zip_once() {
    let things = Things::new(&[("d/a_b.txt", b"1"), ("d/a\\b.txt", b"2")]);
    assert_eq!(
        not_made(&[things.at("d")], &Gone("a_b.txt"), &mut |_| true),
        "d changed while Plutos was reading it, so no zip was made."
    );
}

/// One file or folder that the person may not read.
struct Shut(&'static str);

impl Shut {
    fn check(&self, at: &Path) -> io::Result<()> {
        if at.ends_with(self.0) {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
}

impl Origin for Shut {
    fn facts(&self, at: &Path) -> io::Result<Metadata> {
        Plain.facts(at)
    }
    fn list(&self, at: &Path, each: &mut dyn FnMut(OsString, Metadata) -> bool) -> io::Result<()> {
        self.check(at)?;
        Plain.list(at, each)
    }
    fn open(&self, at: &Path) -> io::Result<File> {
        self.check(at)?;
        Plain.open(at)
    }
}

#[test]
fn a_file_that_cannot_be_read_leaves_no_zip() {
    let far = format!("Report/{0}/{0}", "n".repeat(50));
    let things = Things::new(&[
        ("Report/a.txt", b"a"),
        ("Report/day 1/notes.txt", b"notes"),
        (&format!("{far}/last.txt"), b"last"),
        ("notes.txt", b"notes"),
    ]);
    let go_on = &mut |_: Progress| true;
    let report = [things.at("Report")];
    assert_eq!(
        not_made(&[things.at("notes.txt")], &Shut("notes.txt"), go_on),
        "Plutos couldn't read notes.txt, so no zip was made."
    );
    assert_eq!(
        not_made(&report, &Shut("notes.txt"), go_on),
        "Plutos couldn't read Report/day 1/notes.txt, so no zip was made."
    );
    assert_eq!(
        not_made(&report, &Shut("day 1"), go_on),
        "Plutos couldn't read Report/day 1, so no zip was made."
    );
    // Only the name, when the way there is too long to read.
    assert_eq!(
        not_made(&report, &Shut("last.txt"), go_on),
        "Plutos couldn't read last.txt, so no zip was made."
    );
    assert_eq!(
        not_made(&[things.at("gone")], &Plain, go_on),
        "Plutos couldn't read gone, so no zip was made."
    );
    // Deleted, or a folder by now, when its turn comes.
    let at = things.at("Report/day 1/notes.txt");
    for folder in [false, true] {
        let load = gather(&report, &Plain, &|| true).unwrap();
        fs::remove_file(&at).unwrap();
        if folder {
            fs::create_dir(&at).unwrap();
        }
        let place = Place::new();
        let part = place.dest.join("part");
        let e = compress(load, &Plain, &part, false, &Plain, go_on).unwrap_err();
        assert_eq!(
            e.making_words().unwrap(),
            "Plutos couldn't read Report/day 1/notes.txt, so no zip was made."
        );
        assert!(place.is_empty());
        if folder {
            fs::remove_dir(&at).unwrap();
        }
        fs::write(&at, "notes").unwrap();
    }
}

#[test]
fn a_file_that_grows_meanwhile() {
    let film = vec![7u8; 400_000];
    let things = Things::new(&[("d/a.bin", &film), ("d/b.txt", b"b")]);
    let (a, b) = (things.at("d/a.bin"), things.at("d/b.txt"));
    let d = [things.at("d")];
    let once = |change: &dyn Fn()| {
        fs::write(&a, &film).unwrap();
        fs::write(&b, "b").unwrap();
        date(&a, 1_500_000_000);
        let mut done = false;
        let place = Place::new();
        let mut tick = |p: Progress| {
            if p.bytes > 0 && !done {
                done = true;
                change();
            }
            true
        };
        let zip = make(&d, &Plain, &place, &Plain, &mut tick);
        assert!(done);
        match zip {
            Ok(zip) => Ok(tree(&back(&zip).1)),
            Err(e) => {
                assert!(place.is_empty());
                Err(e.making_words().unwrap())
            }
        }
    };
    let add = |to: &Path| {
        let mut f = OpenOptions::new().append(true).open(to).unwrap();
        f.write_all(b" and more").unwrap();
    };
    let changed = Some("d/a.bin changed while Plutos was reading it, so no zip was made.");
    assert_eq!(once(&|| add(&a)).err().as_deref(), changed);
    let shorter = || {
        let f = OpenOptions::new().write(true).open(&a).unwrap();
        f.set_len(300_000).unwrap();
    };
    assert_eq!(once(&shorter).err().as_deref(), changed);
    // As long as it was, with other bytes.
    let other = || {
        fs::write(&a, vec![8u8; 400_000]).unwrap();
        date(&a, 1_500_000_001);
    };
    assert_eq!(once(&other).err().as_deref(), changed);
    // And with its date set back: the time of the change can't be. (The
    // clock of a file moves on a few times a second.)
    let back_dated = || {
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&a, vec![8u8; 400_000]).unwrap();
        date(&a, 1_500_000_000);
    };
    assert_eq!(once(&back_dated).err().as_deref(), changed);
    // One whose turn has not come is taken as it is then.
    let got = once(&|| add(&b)).unwrap();
    assert_eq!(got["b.txt"].as_deref(), Some(&b"b and more"[..]));
    assert!(got["a.bin"].as_deref() == Some(&film[..]));
    // One that is deleted while it is read is still read to its end.
    let got = once(&|| fs::remove_file(&a).unwrap()).unwrap();
    assert!(got["a.bin"].as_deref() == Some(&film[..]));
}

#[test]
fn the_zip_is_not_put_in_itself() {
    let place = Place::new();
    fs::write(place.dest.join("keep.txt"), "keep").unwrap();
    let dest = [place.dest.clone()];
    let zip = made(&dest, &place);
    assert_eq!(zip, place.dest.join("dest.zip"));
    let names = |zip: &Path| tree(&back(zip).1).into_keys().collect::<Vec<_>>();
    assert_eq!(names(&zip), ["keep.txt"]);
    // The first one is a file like any other by now.
    let zip = made(&dest, &place);
    assert_eq!(zip, place.dest.join("dest (2).zip"));
    assert_eq!(names(&zip), ["dest.zip", "keep.txt"]);
}

#[test]
fn cancel_leaves_no_zip() {
    let names: Vec<String> = (0..9).map(|i| format!("many/{i}/{i}.txt")).collect();
    let mut all: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    let film = vec![0u8; 30_000_000];
    all.push(("film.mp4", &film));
    let things = Things::new(&all);
    // At once, not at the end of a file.
    let place = Place::new();
    let mut last = 0;
    let e = make(&[things.at("film.mp4")], &Plain, &place, &Plain, &mut |p| {
        last = p.bytes;
        p.bytes < 20_000_000
    });
    assert!(matches!(e, Err(ZipError::Stopped)), "{e:?}");
    assert!(place.is_empty());
    assert!(last < 20_200_000, "{last}");
    // At every step there is, also while the list is written.
    let many = [things.at("many")];
    let mut steps = 0;
    let mut count = |_| {
        steps += 1;
        true
    };
    make(&many, &Plain, &Place::new(), &Plain, &mut count).unwrap();
    assert!(steps > 40, "{steps}");
    for most in 0..steps {
        let place = Place::new();
        let mut left = most;
        let mut go_on = |_| {
            left -= 1;
            left >= 0
        };
        let e = make(&many, &Plain, &place, &Plain, &mut go_on);
        assert!(matches!(e, Err(ZipError::Stopped)), "{most} {e:?}");
        assert!(place.is_empty(), "{most}");
    }
    // While it looks at what there is: one step for each of the 19 things.
    for most in 0..19 {
        let left = Cell::new(most);
        let go_on = || {
            left.set(left.get() - 1);
            left.get() >= 0
        };
        let e = gather(&many, &Plain, &go_on);
        assert!(matches!(e, Err(ZipError::Stopped)), "{most} {e:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_leaves_no_zip() {
    let things = Things::new(&[("a.txt", b"a"), ("film.mp4", &[7; 1_000_000])]);
    let full = Broken(|| OpenOptions::new().write(true).open("/dev/full").unwrap());
    for name in ["a.txt", "film.mp4"] {
        let place = Place::new();
        let e = make(&[things.at(name)], &Plain, &place, &full, &mut |_| true);
        assert_eq!(kind(e.unwrap_err()), io::ErrorKind::StorageFull);
        assert!(place.is_empty());
    }
}

#[test]
fn room_is_checked_while_compressing() {
    let things = Things::new(&[]);
    let sparse = |name: &str, len: u64| {
        let at = things.at(name);
        File::create(&at).unwrap().set_len(len).unwrap();
        at
    };
    // Other programs fill the disk: what still has to be written won't fit.
    let film = sparse("film.mp4", 80_000_000);
    let (place, disk) = (Place::new(), Filling(Cell::new(10_000_000_000)));
    let e = make(&[film], &Plain, &place, &disk, &mut |_| true);
    assert_eq!(kind(e.unwrap_err()), io::ErrorKind::StorageFull);
    assert!(place.is_empty());

    // On the computer's own disk a zip over 100 MB leaves 1 GB free.
    let compress_on = |film: &Path, free, own_disk| {
        let (place, disk) = (Place::new(), Free(free));
        let load = gather(&[film.to_path_buf()], &Plain, &|| true).unwrap();
        let part = place.dest.join("part");
        let mut read = 0;
        let done = compress(load, &Plain, &part, own_disk, &disk, &mut |p| {
            read = p.bytes;
            true
        });
        (done.map_err(kind), read)
    };
    let film = sparse("long film.mp4", 101_000_000);
    let full = Err(io::ErrorKind::StorageFull);
    let (done, read) = compress_on(&film, 1_050_000_000, true);
    assert_eq!(done, full);
    assert!(read < 17_000_000, "{read}");
    assert_eq!(compress_on(&film, 2_000_000_000, true).0, Ok(()));
    assert_eq!(compress_on(&film, 200_000_000, false).0, Ok(()));
    let short = sparse("short film.mp4", 99_000_000);
    assert_eq!(compress_on(&short, 200_000_000, true).0, Ok(()));
}

/// The list at the end of a zip can be long too: there has to be room for it
/// before it is written.
#[test]
fn room_is_checked_for_the_list() {
    let things = Things::new(&[("d/", b"")]);
    for i in 0..200 {
        File::create(things.at("d").join(format!("{i:0>200}"))).unwrap();
    }
    let d = [things.at("d")];
    let (place, disk) = (Place::new(), Free(10_000));
    let e = make(&d, &Plain, &place, &disk, &mut |_| true);
    assert_eq!(kind(e.unwrap_err()), io::ErrorKind::StorageFull);
    assert!(place.is_empty());
    let (place, disk) = (Place::new(), Free(200_000));
    assert!(make(&d, &Plain, &place, &disk, &mut |_| true).is_ok());
}

/// A disk with this much free, whatever is written to it.
struct Free(u64);

impl Disk for Free {
    fn free(&self, _: &Path) -> Option<u64> {
        Some(self.0)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Plain.rename(from, to)
    }
    fn local_time(&self, _: LocalTime) -> Option<i64> {
        None
    }
    fn clock(&self, _: i64) -> Option<LocalTime> {
        None
    }
}

#[test]
fn a_new_zip_has_to_fit() {
    const GB: u64 = 1_000_000_000;
    let things = Things::new(&[]);
    let load = |name: &str, size: u64| {
        let at = things.at(name);
        File::create(&at).unwrap().set_len(size).unwrap();
        gather(&[at], &Plain, &|| true).unwrap()
    };
    let words = |l: &Load, free, own| {
        let e = l.fits(Some(free), own).err();
        e.map(|e| e.making_words().unwrap())
    };
    let film = load("film.mp4", 40 * GB);
    assert_eq!(film.size(), 40 * GB);
    assert_eq!(
        words(&film, 12 * GB, true).unwrap(),
        "This zip needs at least 40 GB, and only 12 GB is free there."
    );
    assert_eq!(
        words(&film, 41 * GB, true).unwrap(),
        "This zip needs at least 40 GB, which would leave less than 1 GB free on this computer."
    );
    assert_eq!(words(&film, 41 * GB + 1_000, true), None);
    assert_eq!(words(&film, 41 * GB, false), None);
    assert!(film.fits(None, true).is_ok());
    // How far a text is squeezed shows only while it is written.
    let text = load("log.txt", 40 * GB);
    assert_eq!(words(&text, GB, true), None);
}

#[test]
fn squeezed_files_are_stored() {
    let bytes = [b'x'; 10_000];
    for (name, method) in [
        ("a.jpg", 0),
        ("a.PNG", 0),
        ("film.mp4", 0),
        ("song.Mp3", 0),
        ("old.zip", 0),
        ("letter.docx", 0),
        ("a.tar.gz", 0),
        ("a.txt", 8),
        ("a.pdf", 8),
        ("jpg", 8),
        ("a.j", 8),
        (".zip", 8),
    ] {
        let things = Things::new(&[(name, &bytes)]);
        let place = Place::new();
        let zip = fs::read(made(&[things.at(name)], &place)).unwrap();
        assert_eq!(u16_in(&zip, 8), method, "{name}");
        assert_eq!(zip.len() < 1_000, method == 8, "{name}");
    }
    // Nothing is squeezed into two bytes.
    let things = Things::new(&[("empty.txt", b"")]);
    let zip = fs::read(made(&[things.at("empty.txt")], &Place::new())).unwrap();
    assert_eq!(u16_in(&zip, 8), 0);
}

#[test]
fn dates_in_a_new_zip() {
    let things = Things::new(&[("a", b"a")]);
    let a = things.at("a");
    for (unix, dos) in [
        // 2025-07-14 09:30:21, where DOS has only even seconds
        (1_752_485_421, dos_time(2025, 7, 14, 9, 30, 20)),
        (1_456_786_799, dos_time(2016, 2, 29, 22, 59, 58)),
        // before 1980 and before 1970, where DOS has nothing
        (157_766_401, dos_time(1980, 1, 1, 0, 0, 0)),
        (-86_399, dos_time(1980, 1, 1, 0, 0, 0)),
        // after 2038, where the date in seconds ends
        (2_524_608_000, dos_time(2050, 1, 1, 0, 0, 0)),
    ] {
        date(&a, unix);
        let there = fs::metadata(&a).unwrap().mtime();
        if there != unix {
            continue; // this disk has no such date
        }
        let place = Place::new();
        let zip = made(std::slice::from_ref(&a), &place);
        let bytes = fs::read(&zip).unwrap();
        let says = u32::from(u16_in(&bytes, 10)) | u32::from(u16_in(&bytes, 12)) << 16;
        assert_eq!(says, dos, "{unix}");
        let (_back, to) = back(&zip);
        assert_eq!(fs::metadata(to.join("a")).unwrap().mtime(), unix);
    }
}

/// Nobody may read or change a zip who may not read or change all that is in
/// it.
#[test]
fn a_zip_is_as_private_as_what_is_in_it() {
    let things = Things::new(&[("d/a.txt", b"a"), ("d/b.txt", b"b")]);
    let set = |name: &str, mode| {
        fs::set_permissions(things.at(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    let place = Place::new();
    let mask = mask(&place);
    let mode_of = |zip: &Path| fs::metadata(zip).unwrap().permissions().mode() & 0o777;
    set("d/b.txt", 0o666);
    for (a, d, want) in [
        (0o666, 0o777, 0o666),
        (0o644, 0o755, 0o644),
        (0o640, 0o755, 0o640),
        (0o600, 0o755, 0o600),
        // A folder the others can't look into or open.
        (0o644, 0o700, 0o600),
        (0o644, 0o711, 0o600),
        (0o644, 0o751, 0o640),
    ] {
        set("d/a.txt", a);
        set("d", d);
        let zip = made(&[things.at("d")], &place);
        assert_eq!(mode_of(&zip), want & !mask, "{a:o} in {d:o}");
        fs::remove_file(zip).unwrap();
    }
    // One file alone.
    set("d", 0o755);
    set("d/a.txt", 0o600);
    let zip = made(&[things.at("d/a.txt")], &place);
    assert_eq!(mode_of(&zip), 0o600 & !mask);
    fs::remove_file(zip).unwrap();
    // Made more private while it is read.
    set("d/a.txt", 0o644);
    let once = Cell::new(false);
    let zip = make(&[things.at("d")], &Plain, &place, &Plain, &mut |_| {
        if !once.replace(true) {
            set("d/a.txt", 0o600);
        }
        true
    });
    assert_eq!(mode_of(&zip.unwrap()), 0o600 & !mask);
}

#[test]
fn a_program_goes_in_without_extra_rights() {
    let things = Things::new(&[("run", b"#!"), ("d/", b"")]);
    for (name, mode) in [("run", 0o4755), ("d", 0o1777)] {
        let at = things.at(name);
        fs::set_permissions(&at, fs::Permissions::from_mode(mode)).unwrap();
        let place = Place::new();
        let zip = fs::read(made(&[at], &place)).unwrap();
        let list = zip.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        let says = u16_in(&zip, list + 40);
        let kind = if name == "d" { 0o040_000 } else { 0o100_000 };
        assert_eq!(u32::from(says), kind | mode & 0o777, "{name}");
    }
}

#[test]
fn what_is_too_much_for_one_zip() {
    // What isn't opened here isn't made either.
    let deep = |n: usize| format!("{}x", "d/".repeat(n));
    let things = Things::new(&[(&deep(65), b"x")]);
    assert_eq!(
        not_made(&[things.at("d")], &Plain, &mut |_| true),
        "The folders go too deep for one zip, so no zip was made."
    );
    fs::remove_file(things.at(&deep(65))).unwrap();
    fs::remove_dir(things.at(&"d/".repeat(65))).unwrap();
    fs::write(things.at(&deep(64)), "x").unwrap();
    let got = inside(&[things.at("d")]);
    assert_eq!(got.len(), 64);
    assert_eq!(got[&deep(63)].as_deref(), Some("x"));
    // A path no program could open. (A Mac doesn't even let it be made.)
    if !cfg!(target_os = "linux") {
        return;
    }
    let long = format!("{}/", "l".repeat(200)).repeat(15);
    let things = Things::new(&[(&long, b"")]);
    let top = things.at(&"l".repeat(200));
    assert_eq!(
        not_made(&[top], &Plain, &mut |_| true),
        "The folders go too deep for one zip, so no zip was made."
    );
}

/// The same with names that have to change in the zip, which are kept as they
/// are on the disk too. `cargo test --release -p pikko-apps-core --test zips
/// -- --ignored odd_names`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "measures the whole program"]
fn odd_names_in_little_memory() {
    let things = Things::new(&[("long/", b""), ("d/", b"")]);
    let file = |folder: &str, name: String| File::create(things.at(folder).join(name)).unwrap();
    for i in 1..100_000 {
        // A `\` is between folders to Windows.
        file("d", format!("{i:0>99}\\"));
        file("long", format!("{i:0>254}\\"));
    }
    let before = most_memory();
    let place = Place::new();
    let zip = made(&[things.at("d")], &place);
    let used = most_memory();
    println!("100,000 names that change in: {used} MB of memory ({before} MB before)");
    assert!(used < 50, "{used} MB");
    let files = look(&mut File::open(zip).unwrap(), "x", &|| true)
        .unwrap()
        .files();
    assert_eq!(files, 99_999);
    let too_many = "There are too many files for one zip, so no zip was made.";
    // Of the longest, it stops before the memory is used up.
    assert_eq!(
        not_made(&[things.at("long")], &Plain, &mut |_| true),
        too_many
    );
    let used = most_memory();
    println!("and as many of the longest as fit: {used} MB");
    assert!(used < 50, "{used} MB");
    file("d", format!("{:0>99}\\", 0));
    assert_eq!(not_made(&[things.at("d")], &Plain, &mut |_| true), too_many);
}

/// From here on the number of entries doesn't fit where it used to be.
#[cfg(target_os = "linux")] // only because it is slow on a Mac
#[test]
fn a_zip_of_65_535_things() {
    let things = Things::new(&[("d/", b"")]);
    for i in 0..65_534 {
        File::create(things.at("d").join(i.to_string())).unwrap();
    }
    let place = Place::new();
    let zip = made(&[things.at("d")], &place);
    let p = look(&mut File::open(zip).unwrap(), "x", &|| true).unwrap();
    assert_eq!((p.files(), p.folder_name()), (65_534, "d"));
}

/// What other programs say of a zip made here. None: they aren't installed.
fn others_say(zip: &Path) -> usize {
    let programs: [(&str, &[&str]); 2] = [
        ("unzip", &["-tq"]),
        ("python3", &["-I", "-m", "zipfile", "-t"]),
    ];
    let mut asked = 0;
    for (program, args) in programs {
        let Ok(out) = Command::new(program).args(args).arg(zip).output() else {
            println!("{program} isn't here");
            continue;
        };
        let said = [out.stdout, out.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        assert!(
            out.status.success() && !said.contains("corrupt") && !said.contains("warning"),
            "{program}: {said}"
        );
        asked += 1;
    }
    asked
}

#[test]
fn other_programs_open_it() {
    let long = "Sand everywhere.\n".repeat(20_000);
    let things = Things::new(&[
        ("Goa trip/notes.txt", long.as_bytes()),
        ("Goa trip/film.mp4", long.as_bytes()),
        ("Goa trip/empty", b""),
        ("Goa trip/empty folder/", b""),
        (
            "Goa trip/\u{0BAA}\u{0B9F}\u{0BAE}\u{0BCD}/\u{1F3D6}.txt",
            b"beach",
        ),
    ]);
    date(&things.at("Goa trip/empty"), 157_766_400);
    let place = Place::new();
    let zip = made(&[things.at("Goa trip")], &place);
    println!("{} other programs opened it", others_say(&zip));
}

/// A disk that keeps only small files: the bytes of the others are checked
/// and gone.
#[cfg(target_os = "linux")]
struct Nowhere;

#[cfg(target_os = "linux")]
impl Disk for Nowhere {
    fn free(&self, _: &Path) -> Option<u64> {
        None
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Plain.rename(from, to)
    }
    fn local_time(&self, _: LocalTime) -> Option<i64> {
        None
    }
    fn clock(&self, _: i64) -> Option<LocalTime> {
        None
    }
    fn make_file(&self, at: &Path, mode: u32) -> io::Result<File> {
        if at.ends_with("after them.txt") {
            return Plain.make_file(at, mode);
        }
        OpenOptions::new().write(true).open("/dev/null")
    }
}

/// Alone, as it writes 5 GB and measures the memory of the whole program:
/// `cargo test --release -p pikko-apps-core --test zips -- --ignored there_and_back`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "writes 5 GB"]
fn over_four_gigabytes_there_and_back() {
    const SIZE: u64 = 4_500_000_000;
    let things = Things::new(&[("d/z/after them.txt", b"still here")]);
    for name in ["d/film.mp4", "d/log.txt"] {
        let mut f = File::create(things.at(name)).unwrap();
        f.set_len(SIZE).unwrap();
        f.seek(SeekFrom::Start(SIZE - 7)).unwrap();
        f.write_all(b"the end").unwrap();
    }
    let place = Place::new();
    let zip = made(&[things.at("d")], &place);
    let used = most_memory();
    println!("9 GB in: {used} MB of memory");
    assert!(used < 50, "{used} MB");
    let len = fs::metadata(&zip).unwrap().len();
    assert!((SIZE..SIZE + 20_000_000).contains(&len), "{len}");

    let mut file = File::open(&zip).unwrap();
    let p = look(&mut file, "x", &|| true).unwrap();
    assert_eq!((p.files(), p.size()), (3, 2 * SIZE + 10));
    let out = Place::new();
    let to = take_from(&mut file, "x", &out, &Nowhere, &mut |_| true).unwrap();
    let small = fs::read(to.join("z/after them.txt")).unwrap();
    assert_eq!(small, b"still here");
    println!("{} other programs opened it", others_say(&zip));
}

/// The zip that takes the most memory to make. `cargo test --release -p
/// pikko-apps-core --test zips -- --ignored the_most_files`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "measures the whole program"]
fn the_most_files_in_little_memory() {
    let things = Things::new(&[("d/", b"")]);
    let file = |i: u32| File::create(things.at("d").join(format!("{i:0>255}"))).unwrap();
    for i in 1..100_000 {
        file(i);
    }
    let before = most_memory();
    let place = Place::new();
    let zip = made(&[things.at("d")], &place);
    let used = most_memory();
    println!("100,000 long names in: {used} MB of memory ({before} MB before)");
    assert!(used < 50, "{used} MB");
    let p = look(&mut File::open(zip).unwrap(), "x", &|| true).unwrap();
    assert_eq!(p.files(), 99_999);
    file(0);
    assert_eq!(
        not_made(&[things.at("d")], &Plain, &mut |_| true),
        "There are too many files for one zip, so no zip was made."
    );
}
