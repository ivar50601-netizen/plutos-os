mod common;
use common::*;
use pikko_music_core::Library;
use std::sync::atomic::AtomicBool;

#[test]
fn tags_with_control_chars_and_huge_values_are_cleaned() {
    let dir = tempfile::tempdir().unwrap();
    let huge = "A".repeat(5000);
    let dirty = "Ti\u{0007}tle\u{001b}[31m\u{0000}x\n";
    write_mp3(
        dir.path(),
        "a.mp3",
        &[
            ("TIT2", dirty),
            ("TPE1", &huge),
            ("TCON", "Rock"),
            ("TBPM", "128"),
            ("TYER", "1999"),
        ],
    );
    let lib = Library::open_in_memory().unwrap();
    let rep = scan(&lib, dir.path());
    assert_eq!(rep.added, 1);
    let t = &lib.tracks("", 0, 10)[0];
    assert_eq!(t.title, "Title[31m");
    assert!(t.title.chars().all(|c| !c.is_control()));
    assert_eq!(t.artist.chars().count(), 200);
    assert_eq!(t.genre, "Rock");
    assert_eq!(t.bpm, Some(128));
    assert_eq!(t.year, Some(1999));
    assert!(t.duration_s <= 1);
}

#[test]
fn unreadable_tags_fall_back_to_file_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("My Song.mp3"), b"not audio at all").unwrap();
    std::fs::write(dir.path().join("notes.txt"), b"ignored").unwrap();
    let lib = Library::open_in_memory().unwrap();
    let rep = scan(&lib, dir.path());
    assert_eq!(rep.added, 1);
    let all = lib.tracks("", 0, 10);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].title, "My Song");
    assert_eq!(all[0].rel_path, "My Song.mp3");
}

#[test]
fn scan_never_modifies_files() {
    let dir = tempfile::tempdir().unwrap();
    write_mp3(dir.path(), "a.mp3", &[("TIT2", "One")]);
    std::fs::write(dir.path().join("b.flac"), b"junk").unwrap();
    let before: Vec<_> = ["a.mp3", "b.flac"]
        .iter()
        .map(|n| {
            let p = dir.path().join(n);
            (
                std::fs::read(&p).unwrap(),
                std::fs::metadata(&p).unwrap().modified().unwrap(),
            )
        })
        .collect();
    let lib = Library::open_in_memory().unwrap();
    scan(&lib, dir.path());
    scan(&lib, dir.path());
    let after: Vec<_> = ["a.mp3", "b.flac"]
        .iter()
        .map(|n| {
            let p = dir.path().join(n);
            (
                std::fs::read(&p).unwrap(),
                std::fs::metadata(&p).unwrap().modified().unwrap(),
            )
        })
        .collect();
    assert_eq!(before, after);
}

#[test]
fn scan_does_not_follow_symlinks_and_drops_removed_files() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_mp3(outside.path(), "secret.mp3", &[("TIT2", "Outside")]);
    write_mp3(dir.path(), "a.mp3", &[("TIT2", "Inside")]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.mp3"), dir.path().join("l.mp3"))
            .unwrap();
    }
    let lib = Library::open_in_memory().unwrap();
    let rep = scan(&lib, dir.path());
    assert_eq!(rep.added, 1);
    assert_eq!(lib.tracks("Outside", 0, 10).len(), 0);
    std::fs::remove_file(dir.path().join("a.mp3")).unwrap();
    let rep = scan(&lib, dir.path());
    assert_eq!(rep.removed, 1);
    assert!(lib.tracks("", 0, 10).is_empty());
}

#[test]
fn cancel_stops_scan() {
    let dir = tempfile::tempdir().unwrap();
    write_mp3(dir.path(), "a.mp3", &[("TIT2", "One")]);
    let lib = Library::open_in_memory().unwrap();
    let rep = lib.scan(dir.path(), &AtomicBool::new(true), &mut |_| {});
    assert!(rep.cancelled);
    assert_eq!(rep.added, 0);
}

#[test]
fn tamil_titles_search_and_sort() {
    let lib = Library::open_in_memory().unwrap();
    for (i, t) in ["தமிழ் பாடல்", "Zebra", "10 Things", "apple", "அம்மா", "Apple"]
        .iter()
        .enumerate()
    {
        lib.insert_track(&track(&format!("{i}.mp3"), t), "")
            .unwrap();
    }
    let titles = |q: &str| {
        lib.tracks(q, 0, 50)
            .into_iter()
            .map(|t| t.title)
            .collect::<Vec<_>>()
    };
    let all = titles("");
    assert_eq!(
        all,
        ["10 Things", "apple", "Apple", "Zebra", "அம்மா", "தமிழ் பாடல்"]
    );
    assert_eq!(all, titles(""), "stable across calls");
    assert_eq!(titles("அம்"), ["அம்மா"]);
    assert_eq!(titles("APPLE").len(), 2);
    assert_eq!(titles("100%").len(), 0, "LIKE wildcards are escaped");
    assert_eq!(lib.tracks("", 2, 2).len(), 2);
}

#[test]
fn search_ignores_case_beyond_a_to_z() {
    let lib = Library::open_in_memory().unwrap();
    for (i, t) in ["Été", "Песня", "Summer", "ÖL"].iter().enumerate() {
        lib.insert_track(&track(&format!("{i}.mp3"), t), "")
            .unwrap();
    }
    let titles = |q: &str| {
        lib.tracks(q, 0, 50)
            .into_iter()
            .map(|t| t.title)
            .collect::<Vec<_>>()
    };
    assert_eq!(titles("été"), ["Été"]);
    assert_eq!(titles("ÉTÉ"), ["Été"]);
    assert_eq!(titles("песня"), ["Песня"]);
    assert_eq!(titles("ПЕС"), ["Песня"]);
    assert_eq!(titles("summer"), ["Summer"]);
    assert_eq!(titles("öl"), ["ÖL"]);
    // Accents still count: "ete" is another word.
    assert!(titles("ete").is_empty());
    assert_eq!(titles("50%_").len(), 0, "LIKE's wildcards mean nothing");
}

#[test]
fn count_says_how_many_match_beyond_a_page() {
    let lib = Library::open_in_memory().unwrap();
    for i in 0..150 {
        lib.insert_track(&track(&format!("{i}.mp3"), &format!("Song {i:03}")), "")
            .unwrap();
    }
    lib.insert_track(&track("x.mp3", "Été"), "").unwrap();
    assert_eq!(lib.tracks("", 0, 100).len(), 100);
    assert_eq!(lib.count(""), 151);
    assert_eq!(lib.count("song 1"), 50);
    assert_eq!(lib.count("ÉTÉ"), 1);
    assert_eq!(lib.count("nothing like it"), 0);
}

#[test]
fn record_play_changes_on_repeat() {
    use pikko_music_core::{Mix, build_mix};
    let lib = Library::open_in_memory().unwrap();
    let a = lib.insert_track(&track("a.mp3", "A"), "").unwrap();
    let b = lib.insert_track(&track("b.mp3", "B"), "").unwrap();
    assert!(build_mix(&lib, Mix::OnRepeat, 10).is_empty());
    lib.record_play(b);
    lib.record_play(a);
    lib.record_play(a);
    let ids: Vec<_> = build_mix(&lib, Mix::OnRepeat, 10)
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, [a, b]);
    assert_eq!(lib.track(a).unwrap().plays, 2);
}
