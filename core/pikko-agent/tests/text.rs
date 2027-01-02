use pikko_agent::text::{clean_plain, has_stripped, write_atomic};

#[test]
fn bidi_controls_are_removed() {
    assert_eq!(clean_plain("a\u{202E}b\u{2066}c\u{061C}d", 50), "abcd");
    assert!(has_stripped("a\u{202E}b"));
    assert!(has_stripped("a\u{2066}b"));
    assert!(has_stripped("a\u{061C}b"));
    assert!(!has_stripped("plain"));
}

#[test]
fn joiners_are_kept() {
    let s = "a\u{200C}b\u{200D}c";
    assert_eq!(clean_plain(s, 50), s);
    assert!(!has_stripped(s));
}

#[test]
fn the_cut_counts_characters_not_bytes() {
    // Each Tamil letter is three bytes.
    let tamil = "தமிழ்தமிழ்";
    let cut = clean_plain(tamil, 3);
    assert_eq!(cut.chars().count(), 3);
    assert_eq!(cut, tamil.chars().take(3).collect::<String>());
}

#[test]
fn write_atomic_makes_folders_replaces_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a/b/file.json");
    write_atomic(&path, b"one").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"one");
    write_atomic(&path, b"two").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
    let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("file.json")]);
}

#[test]
fn saves_at_the_same_time_never_mix_their_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.txt");
    let a = "A".repeat(200_000);
    let b = "B".repeat(150_000);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                for _ in 0..5 {
                    write_atomic(&path, a.as_bytes()).unwrap();
                }
            });
            s.spawn(|| {
                for _ in 0..5 {
                    write_atomic(&path, b.as_bytes()).unwrap();
                }
            });
        }
    });
    let got = std::fs::read_to_string(&path).unwrap();
    assert!(got == a || got == b, "the file holds a mix of two saves");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_leftover_temp_file_is_never_reused_or_overwritten() {
    let pid = std::process::id();
    let plant = |dir: &std::path::Path, upto: u32| {
        for n in 0..upto {
            std::fs::write(dir.join(format!("f.json.{pid}.{n}.tmp")), b"leftover").unwrap();
        }
    };
    // Every planted leftover must still be there and unchanged afterwards:
    // the old code took the first name it met, wrote over it and renamed it.
    let check = |dir: &std::path::Path, upto: u32| {
        for n in 0..upto {
            let left = dir.join(format!("f.json.{pid}.{n}.tmp"));
            assert_eq!(std::fs::read(&left).unwrap(), b"leftover", "{left:?}");
        }
    };

    // A crashed run left temp files under the names this process would pick
    // next (the counter is small here: only a few other saves ran).
    let dir = tempfile::tempdir().unwrap();
    plant(dir.path(), 400);
    let path = dir.path().join("f.json");
    write_atomic(&path, b"new").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    check(dir.path(), 400);

    // Past about a thousand names taken, it gives up with an error instead
    // of looping, and still touches none of them.
    let dir = tempfile::tempdir().unwrap();
    plant(dir.path(), 5000);
    let path = dir.path().join("f.json");
    let err = write_atomic(&path, b"new").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(!path.exists());
    check(dir.path(), 5000);
}
