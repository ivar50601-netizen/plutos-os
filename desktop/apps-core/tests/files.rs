use pikko_apps_core::files::*;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

fn e(name: &str, dir: bool, size: u64, modified: i64) -> EntryMeta {
    EntryMeta {
        name: name.into(),
        is_dir: dir,
        size,
        modified,
        kind: if dir {
            Kind::Folder
        } else {
            kind_of(name, None)
        },
        hidden: name.starts_with('.'),
    }
}
/// Which file a test's copy is.
const ID: FileId = FileId {
    dev: 1,
    ino: 2,
    born: None,
};

fn names(v: &[EntryMeta]) -> Vec<&str> {
    v.iter().map(|x| x.name.as_str()).collect()
}
const NAME_ASC: SortSpec = SortSpec {
    key: SortKey::Name,
    descending: false,
};

#[test]
fn natural_sort_and_folders_first() {
    let mut v = vec![
        e("file10.txt", false, 1, 0),
        e("Zeta", true, 0, 0),
        e("file2.txt", false, 1, 0),
        e("alpha", true, 0, 0),
        e("File1.txt", false, 1, 0),
    ];
    sort_entries(&mut v, NAME_ASC);
    assert_eq!(
        names(&v),
        ["alpha", "Zeta", "File1.txt", "file2.txt", "file10.txt"]
    );
    // folders stay first when descending too
    sort_entries(
        &mut v,
        SortSpec {
            key: SortKey::Name,
            descending: true,
        },
    );
    assert_eq!(
        names(&v),
        ["Zeta", "alpha", "file10.txt", "file2.txt", "File1.txt"]
    );
}

#[test]
fn sort_by_modified_descending() {
    let mut v = vec![
        e("a", false, 1, 10),
        e("d", true, 0, 1),
        e("b", false, 1, 30),
        e("c", false, 1, 20),
    ];
    sort_entries(
        &mut v,
        SortSpec {
            key: SortKey::Modified,
            descending: true,
        },
    );
    assert_eq!(names(&v), ["d", "b", "c", "a"]);
    sort_entries(
        &mut v,
        SortSpec {
            key: SortKey::Size,
            descending: false,
        },
    );
    assert_eq!(names(&v), ["d", "a", "b", "c"]);
}

#[test]
fn display_name_strips_bidi_and_controls() {
    let s = display_name(OsStr::new("Tax \u{202e}gpj.exe"));
    assert!(!s.contains('\u{202e}'));
    assert_eq!(s, "Tax \u{fffd}gpj.exe");
    let s = display_name(OsStr::new("a\u{0007}b"));
    assert_eq!(s, "a\u{fffd}b");
    for c in [
        '\u{202a}', '\u{202d}', '\u{2066}', '\u{2069}', '\u{7f}', '\u{85}', '\u{9f}', '\n',
        '\u{1b}', '\u{200e}', '\u{200f}', '\u{61c}',
    ] {
        let s = display_name(OsStr::new(&format!("x{c}y")));
        assert_eq!(s, "x\u{fffd}y", "{:?}", c);
    }
    let tamil = "த".repeat(85); // 255 bytes
    assert_eq!(tamil.len(), 255);
    assert_eq!(display_name(OsStr::new(&tamil)), tamil);
    // invalid UTF-8: one U+FFFD per bad byte
    assert_eq!(
        display_name(OsStr::from_bytes(b"a\xff\xfeb")),
        "a\u{fffd}\u{fffd}b"
    );
    assert_eq!(
        display_name(OsStr::from_bytes(b"a\xe2\x82")),
        "a\u{fffd}\u{fffd}"
    );
}

#[test]
fn markup_name_is_plain() {
    assert_eq!(display_name(OsStr::new("<b>x</b>.txt")), "<b>x</b>.txt");
}

#[test]
fn valid_new_name_rules() {
    assert_eq!(valid_new_name("a/b"), Err(NameError::HasSlash));
    assert_eq!(valid_new_name(".."), Err(NameError::Dot));
    assert_eq!(valid_new_name("."), Err(NameError::Dot));
    assert_eq!(valid_new_name(""), Err(NameError::Empty));
    assert_eq!(valid_new_name(&"a".repeat(256)), Err(NameError::TooLong));
    assert_eq!(valid_new_name("a\0b"), Err(NameError::HasNul));
    assert!(valid_new_name(&"a".repeat(255)).is_ok());
    assert!(valid_new_name("-rf").is_ok());
    for er in [
        NameError::Empty,
        NameError::Dot,
        NameError::HasSlash,
        NameError::TooLong,
        NameError::HasNul,
    ] {
        assert!(!er.words().is_empty());
    }
}

#[test]
fn unique_name_cases() {
    let taken = |t: &'static [&'static str]| move |n: &str| t.contains(&n);
    assert_eq!(unique_name("new.txt", &taken(&[])), "new.txt");
    assert_eq!(unique_name("a.txt", &taken(&["a.txt"])), "a (2).txt");
    assert_eq!(
        unique_name("a.tar.gz", &taken(&["a.tar.gz"])),
        "a (2).tar.gz"
    );
    assert_eq!(unique_name(".bashrc", &taken(&[".bashrc"])), ".bashrc (2)");
    assert_eq!(
        unique_name("a.txt", &taken(&["a.txt", "a (2).txt"])),
        "a (3).txt"
    );
    assert_eq!(
        unique_name("a (2).txt", &taken(&["a (2).txt"])),
        "a (3).txt"
    );
    assert_eq!(unique_name("Notes", &taken(&["Notes"])), "Notes (2)");
}

#[test]
fn smart_folders() {
    let now = 10_000_000i64;
    let week = 7 * 24 * 3600;
    let mut f = e("a.txt", false, 5, now - week);
    assert!(smart_matches(SmartFolder::Recent, &f, now));
    f.modified = now - week - 1;
    assert!(!smart_matches(SmartFolder::Recent, &f, now));
    let mb100 = 100 * 1024 * 1024;
    assert!(!smart_matches(
        SmartFolder::LargeFiles,
        &e("v.mp4", false, mb100, 0),
        now
    ));
    assert!(smart_matches(
        SmartFolder::LargeFiles,
        &e("v.mp4", false, mb100 + 1, 0),
        now
    ));
    assert!(smart_matches(
        SmartFolder::Pictures,
        &e("p.jpg", false, 1, 0),
        now
    ));
    assert!(!smart_matches(
        SmartFolder::Pictures,
        &e("p.pdf", false, 1, 0),
        now
    ));
    assert!(smart_matches(
        SmartFolder::Documents,
        &e("p.pdf", false, 1, 0),
        now
    ));
    assert!(smart_matches(
        SmartFolder::Documents,
        &e("p.docx", false, 1, 0),
        now
    ));
    assert!(!smart_matches(
        SmartFolder::Documents,
        &e("p.jpg", false, 1, 0),
        now
    ));
    assert!(!smart_matches(
        SmartFolder::Recent,
        &e("dir", true, 0, now),
        now
    ));
    assert_eq!(SMART_BUDGET.max_depth, 6);
    assert_eq!(SMART_BUDGET.max_entries, 20_000);
    assert_eq!(SMART_BUDGET.max_time, std::time::Duration::from_millis(800));
}

#[test]
fn undo_stack_caps_at_20() {
    let mut s = UndoStack::default();
    for i in 0..25 {
        s.push(UndoStep::RemoveEmptyFolder {
            path: PathBuf::from(format!("/h/{i}")),
        });
    }
    assert_eq!(s.len(), 20);
    match s.pop() {
        Some(UndoStep::RemoveEmptyFolder { path }) => assert_eq!(path, PathBuf::from("/h/24")),
        o => panic!("{o:?}"),
    }
    let mut last = None;
    while let Some(x) = s.pop() {
        last = Some(x);
    }
    match last {
        Some(UndoStep::RemoveEmptyFolder { path }) => assert_eq!(path, PathBuf::from("/h/5")),
        o => panic!("{o:?}"),
    }
    assert!(s.is_empty());
}

#[test]
fn what_is_gone_takes_its_steps_off_the_list() {
    let at = |p: &str| PathBuf::from(p);
    let copy = |p: &str| Copied {
        path: at(p),
        id: ID,
    };
    let made = |p: &str| UndoStep::TrashCopies {
        copies: vec![copy(p)],
    };
    let moved = |from: &str, to: &str| UndoStep::MoveBack {
        from: at(to),
        to: at(from),
    };
    let folder = UndoStep::RemoveEmptyFolder { path: at("/h/new") };
    let left = |steps: &[UndoStep], gone: &str| {
        let mut s = UndoStack::default();
        steps.iter().for_each(|step| s.push(step.clone()));
        s.forget(&at(gone));
        let mut left: Vec<_> = std::iter::from_fn(|| s.pop()).collect();
        left.reverse();
        left
    };
    // The oldest step is the first here.
    let mut steps = vec![made("/h/a.zip"), folder.clone(), made("/h/b.zip")];
    assert_eq!(left(&steps, "/h/c.zip"), steps);
    assert_eq!(left(&steps, "/h/a.zip"), steps[1..]);
    assert_eq!(left(&steps, "/h/b.zip"), steps[..2]);
    // A new name, another folder, and a new name for that folder.
    steps.push(moved("/h/a.zip", "/h/x.zip"));
    steps.push(moved("/h/x.zip", "/h/Post/x.zip"));
    steps.push(moved("/h/Post", "/h/Mail"));
    let others = [folder.clone(), made("/h/b.zip"), steps[5].clone()];
    assert_eq!(left(&steps, "/h/Mail/x.zip"), others);
    // Another one with the old name is another one.
    steps.push(made("/h/a.zip"));
    assert_eq!(left(&steps, "/h/a.zip"), steps[..6]);
    let others = [others.as_slice(), &steps[6..]].concat();
    assert_eq!(left(&steps, "/h/Mail/x.zip"), others);
    // Moved or copied together with others.
    let both = UndoStep::Batch(vec![
        moved("/h/a.zip", "/h/Post/a.zip"),
        moved("/h/b.zip", "/h/Post/b.zip"),
    ]);
    let one = UndoStep::Batch(vec![moved("/h/b.zip", "/h/Post/b.zip")]);
    let steps = [made("/h/a.zip"), both];
    assert_eq!(left(&steps, "/h/Post/a.zip"), [one]);
    let copies = UndoStep::TrashCopies {
        copies: vec![copy("/h/a"), copy("/h/b")],
    };
    assert_eq!(left(&[copies], "/h/a"), [made("/h/b")]);
    // What a job made goes the same way.
    let id = FileId {
        dev: 1,
        ino: 2,
        born: None,
    };
    let job = |p: &str| UndoStep::TrashMade {
        path: at(p),
        id,
        folder: false,
    };
    let steps = [
        job("/h/a.zip"),
        moved("/h/a.zip", "/h/x.zip"),
        folder.clone(),
    ];
    assert_eq!(left(&steps, "/h/x.zip"), [folder]);
    assert_eq!(left(&steps, "/h/y.zip"), steps);
    assert!(left(&steps[..1], "/h/a.zip").is_empty());
}

#[test]
fn a_thing_is_followed_to_where_it_went() {
    for (at, from, to, now) in [
        ("/h/a.zip", "/h/a.zip", "/h/b.zip", Some("/h/b.zip")),
        ("/h/a/1.zip", "/h/a", "/m/c", Some("/m/c/1.zip")),
        ("/h/ab.zip", "/h/a", "/h/c", None),
        ("/h/a", "/h/a/1.zip", "/h/1.zip", None),
    ] {
        let found = follow(Path::new(at), Path::new(from), Path::new(to));
        // As text: a path with a slash at its end counts as the same.
        assert_eq!(found.as_deref().and_then(Path::to_str), now, "{at}");
    }
}

#[test]
fn what_was_done_on_a_drive_goes_with_it() {
    let at = |p: &str| PathBuf::from(p);
    let moved = |from: &str, to: &str| UndoStep::MoveBack {
        from: at(from),
        to: at(to),
    };
    let copied = |p: &str| UndoStep::TrashCopies {
        copies: [at("/h/a"), at(p)]
            .map(|path| Copied { path, id: ID })
            .to_vec(),
    };
    let made = |p: &str| UndoStep::RemoveEmptyFolder { path: at(p) };
    let binned = UndoStep::Restore {
        bin_uri: "trash:///a".into(),
    };
    let gone = UndoStep::DriveGone;
    let job = |p: &str| UndoStep::TrashMade {
        path: at(p),
        id: FileId {
            dev: 1,
            ino: 2,
            born: None,
        },
        folder: true,
    };
    let mut s = UndoStack::default();
    for step in [
        job("/media/me/STICK/Goa trip"),
        job("/h/Goa trip"),
        binned.clone(),
        made("/media/me/STICK/new"),
        made("/media/me/STICK 2/new"),
        copied("/media/me/STICK/b"),
        copied("/h/b"),
        moved("/media/me/STICK/c", "/h/c"),
        moved("/h/d", "/media/me/STICK/d"),
        UndoStep::Batch(vec![
            moved("/h/e", "/h/f/e"),
            moved("/h/g", "/media/me/STICK/g"),
        ]),
    ] {
        s.push(step);
    }
    s.drive_gone(Path::new("/media/me/STICK"));
    let left: Vec<_> = std::iter::from_fn(|| s.pop()).collect();
    let want = [
        UndoStep::Batch(vec![moved("/h/e", "/h/f/e"), gone.clone()]),
        gone.clone(),
        gone.clone(),
        copied("/h/b"),
        gone.clone(),
        made("/media/me/STICK 2/new"),
        gone.clone(),
        binned,
        job("/h/Goa trip"),
        gone,
    ];
    assert_eq!(left, want);
}

#[test]
fn kind_of_extensions_and_override() {
    assert_eq!(kind_of("a.pdf", None), Kind::Pdf);
    assert_eq!(kind_of("A.DOCX", None), Kind::Document);
    assert_eq!(kind_of("a.xlsx", None), Kind::Spreadsheet);
    assert_eq!(kind_of("a.pptx", None), Kind::Presentation);
    assert_eq!(kind_of("a.jpg", None), Kind::Image);
    assert_eq!(kind_of("a.zip", None), Kind::Archive);
    assert_eq!(kind_of("a.mp3", None), Kind::Audio);
    assert_eq!(kind_of("a.mp4", None), Kind::Video);
    assert_eq!(kind_of("a.txt", None), Kind::Text);
    assert_eq!(kind_of("a.weird", None), Kind::Other);
    assert_eq!(kind_of("noext", None), Kind::Other);
    assert_eq!(kind_of("data.bin", Some("application/pdf")), Kind::Pdf);
    assert_eq!(kind_of("a.txt", Some("image/png")), Kind::Image);
    assert_eq!(kind_of("a.pdf", Some("application/x-unknown")), Kind::Pdf);
    assert_eq!(kind_of("x", Some("inode/directory")), Kind::Folder);
}

#[test]
fn free_text_truncates_on_char_boundary() {
    assert_eq!(free_text("short", 10), "short");
    assert_eq!(free_text("abcdef", 3), "abc…");
    assert_eq!(free_text("தமிழ்", 4), "த…");
}
