use pikko_snapup::*;
use std::collections::BTreeSet;

const DAY: u64 = 86_400;

fn snap(id: &str, kind: SnapKind, created: u64, kernel: &str) -> Snap {
    Snap {
        id: id.into(),
        kind,
        created_unix: created,
        kernel: kernel.into(),
        dpkg_status_sha: format!("sha-{id}"),
        summary: format!("summary {id}"),
        etc_names_sha: String::new(),
    }
}

#[test]
fn stale_when_dpkg_status_changes() {
    let s = snap("a", SnapKind::Update, 1, "6.8");
    assert!(!is_stale(&s, "sha-a"));
    assert!(is_stale(&s, "sha-other"));
}

#[test]
fn never_deletes_referenced_snapshot_or_kernel() {
    let snaps: Vec<Snap> = (0..6)
        .map(|i| {
            snap(
                &format!("u{i}"),
                SnapKind::Update,
                100 + i,
                &format!("k{i}"),
            )
        })
        .collect();
    // u0 is the oldest (would be deleted) but LastGood references it; boot entry kernel k1 too.
    let ids: BTreeSet<String> = ["u0".to_string()].into();
    let kernels: BTreeSet<String> = ["k1".to_string(), "k-orphan".to_string()].into();
    let r = retain_with(&snaps, 1000, &kernels, &ids);
    assert!(r.keep.contains(&"u0".to_string()));
    assert!(!r.delete.contains(&"u0".to_string()));
    assert!(
        r.keep_kernels.contains("k0"),
        "kernel of a kept snapshot stays"
    );
    assert!(r.keep_kernels.contains("k1") && r.keep_kernels.contains("k-orphan"));
    assert!(r.delete.contains(&"u1".to_string()));
    for s in &snaps {
        assert!(r.keep.contains(&s.id) ^ r.delete.contains(&s.id));
    }
    assert!(!r.keep_kernels.contains("k2"));
}

#[test]
fn keeps_last_three_updates_and_major_for_30_days() {
    let now = 100 * DAY;
    let snaps = vec![
        snap("u1", SnapKind::Update, now - 5 * DAY, "k"),
        snap("u2", SnapKind::Update, now - 4 * DAY, "k"),
        snap("u3", SnapKind::Update, now - 3 * DAY, "k"),
        snap("u4", SnapKind::Update, now - 2 * DAY, "k"),
        snap("m_new", SnapKind::Major, now - 30 * DAY, "k"),
        snap("m_old", SnapKind::Major, now - 30 * DAY - 1, "k"),
    ];
    let r = retain(&snaps, now, &BTreeSet::new());
    assert_eq!(r.delete, vec!["u1".to_string(), "m_old".to_string()]);
    for k in ["u2", "u3", "u4", "m_new"] {
        assert!(r.keep.contains(&k.to_string()), "{k}");
    }
}

#[test]
fn pre_convert_snapshot_is_never_deleted() {
    let snaps = vec![snap("pc", SnapKind::PreConvert, 1, "k")];
    let r = retain(&snaps, 1000 * DAY, &BTreeSet::new());
    assert_eq!(r.keep, vec!["pc".to_string()]);
}

#[test]
fn history_is_newest_first() {
    let snaps = vec![
        snap("a", SnapKind::Update, 10, "k1"),
        snap("b", SnapKind::Major, 30, "k2"),
        snap("c", SnapKind::Update, 20, "k1"),
    ];
    let h = history(&snaps);
    assert_eq!(
        h.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["b", "c", "a"]
    );
    assert_eq!(h[0].summary, "summary b");
}

#[test]
fn words_for_each_outcome_are_exact() {
    assert_eq!(
        words_for(&Outcome::DidNotFinish),
        "Last night's update didn't finish. You're on the previous version. I'll try again tonight."
    );
    assert_eq!(
        words_for(&Outcome::FellBack { id: "x".into() }),
        "Your computer is on the previous version because the new one didn't start. I'll try again tonight."
    );
    assert_eq!(words_for(&Outcome::None), "");
    assert!(!words_for(&Outcome::Applied { id: "x".into() }).is_empty());
}

#[test]
fn status_json_round_trips() {
    let st = UpdateStatus::new(
        Safety::FullSnapshots,
        Some(snap("p", SnapKind::Update, 5, "k")),
        "sha-other",
        Outcome::FellBack { id: "p".into() },
        Some(42),
        42,
    );
    assert!(st.stale);
    assert_eq!(st.words, WORDS_FELL_BACK);
    let j = serde_json::to_string(&st).unwrap();
    let back: UpdateStatus = serde_json::from_str(&j).unwrap();
    assert_eq!(back, st);
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("snapup/status.json");
    st.save(&p).unwrap();
    assert_eq!(UpdateStatus::load(&p).unwrap(), st);
    assert!(UpdateStatus::load(&d.path().join("missing.json")).is_none());
}

#[test]
fn safety_follows_the_enabled_marker() {
    let d = tempfile::tempdir().unwrap();
    let m = d.path().join("enabled");
    assert_eq!(Safety::detect(&m), Safety::PikkoPackagesOnly);
    std::fs::write(&m, "").unwrap();
    assert_eq!(Safety::detect(&m), Safety::FullSnapshots);
    assert_eq!(STATUS_PATH, "/var/lib/pikko/snapup/status.json");
    assert_eq!(ENABLED_MARKER, "/var/lib/pikko/snapup/enabled");
}

#[test]
fn security_pause_warning_after_14_days() {
    let now = 1000 * DAY;
    assert!(!warn_security_pause(Some(now - 14 * DAY), now));
    assert!(warn_security_pause(Some(now - 14 * DAY - 1), now));
    assert!(
        !warn_security_pause(None, now),
        "never updated yet: nothing to warn about"
    );
    let st = |last| UpdateStatus::new(Safety::FullSnapshots, None, "", Outcome::None, last, now);
    assert!(st(Some(now - 20 * DAY)).warn_security_pause);
    assert!(!st(Some(now - DAY)).warn_security_pause);
}

#[test]
fn slot_machine_tries_twice_then_falls_back() {
    let p = Slot::Prepared { id: "r".into() };
    let BootStep::Try(s1) = on_boot(&p) else {
        panic!()
    };
    assert_eq!(
        s1,
        Slot::Pending {
            id: "r".into(),
            tries: 1
        }
    );
    let BootStep::Try(s2) = on_boot(&s1) else {
        panic!()
    };
    assert_eq!(
        s2,
        Slot::Pending {
            id: "r".into(),
            tries: 2
        }
    );
    assert_eq!(on_boot(&s2), BootStep::FallBack { failed: "r".into() });
    assert_eq!(confirm(&s1), Slot::LastGood { id: "r".into() });
    assert_eq!(on_boot(&Slot::Running), BootStep::Try(Slot::Running));
}
