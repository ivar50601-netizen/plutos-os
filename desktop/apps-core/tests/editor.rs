use pikko_apps_core::editor::*;
use std::collections::BTreeSet;
use std::fs;
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

fn save(path: &Path, bytes: &[u8], was: Option<Stamp>) -> Result<Stamp, SaveError> {
    pikko_apps_core::editor::save(path, bytes, was, || Ok(()))
}

#[test]
fn text_is_kept_exactly_and_saved_back_the_same() {
    // Direction marks and a tab: Viewer would clean the marks, the editor must not.
    let src = "\u{200F}שלום\tworld\u{202B}x\u{202C}\n";
    let o = open(src.as_bytes()).unwrap();
    assert_eq!(o.text, src);
    assert!(!o.lossy && !o.format.unusual());
    assert_eq!(encode(&o.text, &o.format).unwrap(), src.as_bytes());
}

#[test]
fn windows_line_endings_come_back() {
    let o = open(b"one\r\ntwo\r\n").unwrap();
    assert_eq!(o.text, "one\ntwo\n");
    assert_eq!(o.format.line_ending, LineEnding::CrLf);
    assert!(!o.format.mixed_endings);
    assert_eq!(
        encode("one\ntwo\nthree", &o.format).unwrap(),
        b"one\r\ntwo\r\nthree"
    );
    // Text that already has \r\n is not doubled.
    assert_eq!(encode("a\r\nb", &o.format).unwrap(), b"a\r\nb");

    let m = open(b"a\r\nb\nc\n").unwrap();
    assert!(m.format.mixed_endings);
    assert_eq!(m.format.line_ending, LineEnding::Lf);
    assert_eq!(encode(&m.text, &m.format).unwrap(), b"a\nb\nc\n");
    // A tie goes to Unix endings.
    let t = open(b"a\r\nb\n").unwrap();
    assert_eq!(t.format.line_ending, LineEnding::Lf);
}

#[test]
fn old_mac_line_endings_and_stray_carriage_returns() {
    let mac = b"one\rtwo\r";
    let o = open(mac).unwrap();
    assert_eq!(o.text, "one\ntwo\n");
    assert_eq!(o.format.line_ending, LineEnding::Cr);
    assert!(!o.format.mixed_endings);
    assert_eq!(encode(&o.text, &o.format).unwrap(), mac);

    // Among other line endings a lone \r is text, and stays.
    for stray in [&b"a\rb\n"[..], b"a\rb\r\nc\r\n"] {
        let o = open(stray).unwrap();
        assert!(o.text.contains('\r') && !o.format.mixed_endings);
        assert_eq!(encode(&o.text, &o.format).unwrap(), stray);
    }
    // This one would be saved shorter, so it is said.
    assert!(open(b"a\r\r\nb\r\n").unwrap().format.mixed_endings);
}

#[test]
fn byte_order_marks_and_utf16_round_trip() {
    let bom8 = b"\xEF\xBB\xBFhi\n";
    let o = open(bom8).unwrap();
    assert_eq!(o.text, "hi\n");
    assert_eq!(encode(&o.text, &o.format).unwrap(), bom8);

    let mut le = vec![0xFF, 0xFE];
    for u in "héllo €\r\n".encode_utf16() {
        le.extend_from_slice(&u.to_le_bytes());
    }
    let o = open(&le).unwrap();
    assert_eq!(o.text, "héllo €\n");
    assert_eq!(o.format.encoding(), "UTF-16LE");
    assert!(o.format.unusual());
    assert_eq!(encode(&o.text, &o.format).unwrap(), le);

    let mut be = vec![0xFE, 0xFF];
    for u in "😀".encode_utf16() {
        be.extend_from_slice(&u.to_be_bytes());
    }
    let o = open(&be).unwrap();
    assert_eq!(encode(&o.text, &o.format).unwrap(), be);
}

#[test]
fn a_legacy_encoding_round_trips_and_refuses_what_it_cannot_hold() {
    // "café crème" in windows-1252, long enough for the guess.
    let src = "Le café et la crème brûlée sont très appréciés à Noël.\n".repeat(20);
    let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(&src);
    let o = open(&bytes).unwrap();
    assert_eq!(o.format.encoding(), "windows-1252");
    assert!(o.format.unusual());
    assert_eq!(o.text, src);
    assert_eq!(encode(&o.text, &o.format).unwrap(), bytes.as_ref());

    let more = format!("{}first\nsecond 中\n", o.text);
    let e = encode(&more, &o.format).unwrap_err();
    assert_eq!(
        e,
        Unmappable {
            ch: '中', line: 22
        }
    );
    let utf8 = o.format.as_utf8();
    assert!(!utf8.unusual());
    assert_eq!(encode(&more, &utf8).unwrap(), more.as_bytes());
}

#[test]
fn refuses_binary_and_big_files_and_marks_bad_bytes() {
    assert_eq!(open(b"PK\x03\x04\0\0").unwrap_err(), OpenError::Binary);
    let big = vec![b'a'; MAX_EDIT as usize + 1];
    assert_eq!(open(&big).unwrap_err(), OpenError::TooBig);
    assert!(open(&big[..MAX_EDIT as usize]).is_ok());
    let o = open(b"\xEF\xBB\xBFok \xFF\n").unwrap();
    assert!(o.lossy);
    assert!(open(b"").unwrap().text.is_empty());
}

#[test]
fn save_refuses_a_file_changed_since_it_was_opened() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.txt");
    fs::write(&p, "one\n").unwrap();
    let o = open(&fs::read(&p).unwrap()).unwrap();

    fs::write(&p, "changed by someone else\n").unwrap();
    assert!(matches!(
        save(&p, b"mine\n", Some(o.stamp)),
        Err(SaveError::ChangedOnDisk)
    ));
    assert_eq!(fs::read_to_string(&p).unwrap(), "changed by someone else\n");

    fs::remove_file(&p).unwrap();
    assert!(matches!(
        save(&p, b"mine\n", Some(o.stamp)),
        Err(SaveError::ChangedOnDisk)
    ));
    assert!(!p.exists());

    fs::write(&p, "one\n").unwrap();
    let s = save(&p, b"two\n", Some(o.stamp)).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "two\n");
    // The new stamp is what the next save checks against.
    assert!(matches!(
        save(&p, b"three\n", Some(o.stamp)),
        Err(SaveError::ChangedOnDisk)
    ));
    save(&p, b"three\n", Some(s)).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "three\n");
    // Nothing left beside it.
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_new_file_must_not_exist_yet() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("new.txt");
    let s = save(&p, b"hello", None).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"hello");
    assert!(matches!(
        save(&p, b"again", None),
        Err(SaveError::ChangedOnDisk)
    ));
    save(&p, b"again", Some(s)).unwrap();
}

#[test]
fn save_keeps_permissions_and_writes_through_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("run.sh");
    fs::write(&real, "echo hi\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o750)).unwrap();
    let link = dir.path().join("link.sh");
    symlink(&real, &link).unwrap();

    let o = open(&fs::read(&link).unwrap()).unwrap();
    save(&link, b"echo bye\n", Some(o.stamp)).unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "echo bye\n");
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o750
    );
}

#[test]
fn save_keeps_a_files_hard_links() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    fs::write(&a, "one\n").unwrap();
    fs::hard_link(&a, &b).unwrap();

    let o = open(&fs::read(&a).unwrap()).unwrap();
    let kept = AtomicBool::new(false);
    pikko_apps_core::editor::save(&a, b"two\n", Some(o.stamp), || {
        kept.store(true, Relaxed);
        Ok(())
    })
    .unwrap();
    assert!(
        kept.load(Relaxed),
        "written over only once the text is safe"
    );
    assert_eq!(fs::read_to_string(&b).unwrap(), "two\n");
    let (ma, mb) = (fs::metadata(&a).unwrap(), fs::metadata(&b).unwrap());
    assert_eq!((ma.dev(), ma.ino()), (mb.dev(), mb.ino()));
    assert_eq!(ma.nlink(), 2);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

fn opts(match_case: bool, whole_word: bool) -> FindOptions {
    FindOptions {
        match_case,
        whole_word,
    }
}

#[test]
fn find_by_case_and_whole_word() {
    let t = "Cat cat catalog CAT_x cat.";
    assert_eq!(find_all(t, "cat", opts(true, false)), [4..7, 8..11, 22..25]);
    assert_eq!(find_all(t, "cat", opts(false, false)).len(), 5);
    assert_eq!(find_all(t, "cat", opts(false, true)), [0..3, 4..7, 22..25]);
    assert_eq!(find_all(t, "", opts(false, false)), []);
    assert_eq!(find_all("aaaa", "aa", opts(true, false)), [0..2, 2..4]);
}

#[test]
fn find_ignores_case_beyond_ascii() {
    let t = "ÉCOLE école İstanbul STRASSE";
    let r = find_all(t, "école", opts(false, false));
    assert_eq!(r.len(), 2);
    assert_eq!(&t[r[0].clone()], "ÉCOLE");
    // "İ" lower-cases to "i̇": found by the same letters, never half a character.
    let r = find_all(t, "i̇stanbul", opts(false, false));
    assert_eq!(&t[r[0].clone()], "İstanbul");
    assert_eq!(find_all(t, "i", opts(false, true)), []);
    assert_eq!(
        find_all("日本語のテキスト", "テキ", opts(true, false)),
        [Range { start: 12, end: 18 }]
    );
}

#[test]
fn replace_all_counts() {
    let (out, n) = replace_all("tea, Tea, TEAM", "tea", "coffee", opts(false, true));
    assert_eq!((out.as_str(), n), ("coffee, coffee, TEAM", 2));
    let (out, n) = replace_all("abc", "x", "y", opts(false, false));
    assert_eq!((out.as_str(), n), ("abc", 0));
    let (out, n) = replace_all("aaa", "a", "aa", opts(true, false));
    assert_eq!((out.as_str(), n), ("aaaaaa", 3));
}

/// Every kind of character: one to four bytes, one or two UTF-16 units.
const MIXED: &str = "aé தமிழ் 😀\nשלום\t日本 𝕏.\n";

#[test]
fn splice_counts_as_the_page_does() {
    // It is read in pieces of 4096 bytes: one ends inside a character here.
    let text = format!("a{}", MIXED.repeat(100));
    assert!(!text.is_char_boundary(4096));
    let units: Vec<u16> = text.encode_utf16().collect();
    assert_eq!(utf16_len(&text), units.len());
    let inside = |at: usize| (0xDC00..0xE000).contains(units.get(at).unwrap_or(&0));
    for (at, del) in (0..units.len())
        .step_by(3)
        .flat_map(|at| [(at, 0), (at, 5)])
    {
        let mut got = text.clone();
        let done = splice(&mut got, at, del, "x😀");
        if at + del > units.len() || inside(at) || inside(at + del) {
            assert!(!done && got == text, "{at} {del}");
            continue;
        }
        let mut want = units.clone();
        want.splice(at..at + del, "x😀".encode_utf16());
        assert!(done, "{at} {del}");
        assert_eq!(got, String::from_utf16(&want).unwrap(), "{at} {del}");
    }
    let mut end = "ab".to_owned();
    assert!(splice(&mut end, 2, 0, "c") && !splice(&mut end, 4, 0, "d"));
    assert!(!splice(&mut end, 1, 3, ""));
    assert_eq!(end, "abc");
}

#[test]
fn matches_in_the_pages_units() {
    let text = MIXED.repeat(3);
    let units: Vec<u16> = text.encode_utf16().collect();
    let found = find_all(&text, "𝕏.", opts(true, false));
    let at = in_utf16(&text, &found);
    assert_eq!(at.len(), 6);
    for r in at.chunks(2) {
        assert_eq!(String::from_utf16(&units[r[0]..r[1]]).unwrap(), "𝕏.");
    }
    assert!(in_utf16(&text, &[]).is_empty());
}

#[test]
fn a_draft_knows_where_its_text_belongs() {
    let french = "très déjà vu\r\n".repeat(20);
    let (french, _, _) = encoding_rs::WINDOWS_1252.encode(&french);
    for bytes in [&french[..], b"\xFF\xFEh\0i\0", b"\xEF\xBB\xBFhi \xFF"] {
        let o = open(bytes).unwrap();
        let origin = Origin {
            // A path need not be UTF-8.
            path: Some(b"/home/u/caf\xE9.txt".to_vec()),
            stamp: Some(o.stamp),
            format: o.format,
            lossy: o.lossy,
        };
        let draft = pack(&origin, &o.text).unwrap();
        let (back, text) = unpack(&draft).unwrap();
        assert_eq!((back, text), (origin.clone(), o.text.as_str()));
        assert_eq!(encode(text, &origin.format), encode(&o.text, &o.format));
    }
    for bad in ["", "{}", "{}\ntext", "just text\nand more"] {
        assert!(unpack(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn a_stamp_tells_a_file_that_changed() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.txt");
    fs::write(&p, "one").unwrap();
    let s = stamp(b"one");
    assert!(s.is_still(&p).unwrap());
    for other in ["two", "longer"] {
        fs::write(&p, other).unwrap();
        assert!(!s.is_still(&p).unwrap(), "{other}");
    }
    fs::remove_file(&p).unwrap();
    assert!(s.is_still(&p).is_err());
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn attribute(p: &Path, name: &str) -> Vec<u8> {
    let mut value = vec![0; 1024];
    let n = rustix::fs::getxattr(p, name, &mut value[..]).unwrap();
    value.truncate(n);
    value
}

#[test]
fn a_file_with_the_longest_name_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("n".repeat(255));
    let s = save(&p, b"one", None).unwrap();
    save(&p, b"two", Some(s)).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"two");
}

#[test]
fn a_saved_file_keeps_its_group_attributes_and_access_list() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.txt");
    fs::write(&p, "one").unwrap();
    let was = fs::metadata(&p).unwrap();
    let groups = Command::new("id").arg("-G").output().unwrap().stdout;
    let groups = String::from_utf8(groups).unwrap();
    let mut groups = groups.split_whitespace().map(|g| g.parse().unwrap());
    let group = groups.find(|g| *g != was.gid()).unwrap_or(was.gid());
    chown(&p, None, Some(group)).unwrap();
    // As the access list below makes it on Linux; a Mac keeps that list as a plain attribute.
    fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
    // u::rw-, u:12345:r--, g::---, m::r--, o::---
    let mut access = 2u32.to_le_bytes().to_vec();
    for (tag, rights, id) in [
        (1u16, 6u16, u32::MAX),
        (2, 4, 12345),
        (4, 0, u32::MAX),
        (16, 4, u32::MAX),
        (32, 0, u32::MAX),
    ] {
        access.extend(tag.to_le_bytes());
        access.extend(rights.to_le_bytes());
        access.extend(id.to_le_bytes());
    }
    let list = "system.posix_acl_access";
    for (name, value) in [(list, &access[..]), ("user.note", b"mine")] {
        rustix::fs::setxattr(&p, name, value, rustix::fs::XattrFlags::empty()).unwrap();
    }

    save(&p, b"two", Some(stamp(b"one"))).unwrap();
    let now = fs::metadata(&p).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"two");
    assert_eq!((now.uid(), now.gid()), (was.uid(), group));
    assert_eq!(mode(&p), 0o640);
    assert_eq!(attribute(&p, "user.note"), b"mine");
    assert_eq!(attribute(&p, list), access);
}

#[test]
fn a_file_in_a_folder_that_takes_no_new_file_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.txt");
    fs::write(&p, "a longer text").unwrap();
    let set = |m| fs::set_permissions(dir.path(), fs::Permissions::from_mode(m)).unwrap();
    set(0o555);
    let save = |keep: &dyn Fn() -> std::io::Result<()>| {
        let was = Some(stamp(b"a longer text"));
        pikko_apps_core::editor::save(&p, b"short", was, keep)
    };
    let unkept = save(&|| Err(std::io::ErrorKind::StorageFull.into()));
    assert!(unkept.is_err(), "not without the text safe elsewhere");
    assert_eq!(fs::read(&p).unwrap(), b"a longer text");
    let saved = save(&|| Ok(()));
    set(0o755);
    saved.unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"short");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_save_that_worked_is_no_error_when_the_folder_cannot_be_synced() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.txt");
    fs::write(&p, "one").unwrap();
    let set = |m| fs::set_permissions(dir.path(), fs::Permissions::from_mode(m)).unwrap();
    set(0o300);
    let saved = save(&p, b"two", Some(stamp(b"one")));
    set(0o755);
    saved.unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"two");
}

#[test]
fn nobody_else_can_read_a_private_file_while_it_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.txt");
    fs::write(&p, "one").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    let done = AtomicBool::new(false);
    let seen = std::thread::scope(|s| {
        let watch = s.spawn(|| {
            let mut seen = BTreeSet::new();
            while !done.load(Relaxed) {
                for f in fs::read_dir(dir.path()).unwrap().flatten() {
                    seen.extend(f.metadata().ok().map(|m| m.permissions().mode() & 0o777));
                }
            }
            seen
        });
        let big = vec![b'a'; 20_000_000];
        let saved = save(&p, &big, Some(stamp(b"one")));
        done.store(true, Relaxed);
        saved.unwrap();
        watch.join().unwrap()
    });
    assert_eq!(seen, BTreeSet::from([0o600]));
}
