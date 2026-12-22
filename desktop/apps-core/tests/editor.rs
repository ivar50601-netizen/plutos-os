use pikko_apps_core::editor::*;
use std::fs;
use std::ops::Range;
use std::os::unix::fs::{PermissionsExt, symlink};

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
