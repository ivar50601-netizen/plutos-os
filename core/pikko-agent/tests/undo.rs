use std::fs;
use std::sync::Arc;

use pikko_agent::tool::ActionPlan;
use pikko_agent::undo::*;

fn plan(action: &str, summary: &str, details: Vec<String>) -> ActionPlan {
    ActionPlan {
        action: action.into(),
        summary: summary.into(),
        details,
        needs_undo: true,
        approve_label: None,
    }
}

#[tokio::test]
async fn fallback_stages_and_restores_files() {
    let tmp = tempfile::tempdir().unwrap();
    let downloads = tmp.path().join("Downloads");
    fs::create_dir_all(&downloads).unwrap();
    let file = downloads.join("a.zip");
    fs::write(&file, b"zip-bytes").unwrap();

    let store = FallbackUndo::new(tmp.path().join("staging"));
    let snap = store
        .before(&plan(
            "storage.delete",
            "Free up space",
            vec![file.display().to_string()],
        ))
        .await
        .unwrap();
    assert!(!file.exists(), "file should have moved into staging");
    match &snap.kind {
        SnapshotKind::Files { staged } => {
            assert_eq!(staged.len(), 1);
            assert!(staged[0].1.exists());
        }
        other => panic!("unexpected kind {other:?}"),
    }
    store.restore(&snap).await.unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"zip-bytes");
}

#[tokio::test]
async fn fallback_refuses_paths_with_dotdot() {
    let tmp = tempfile::tempdir().unwrap();
    let store = FallbackUndo::new(tmp.path().join("staging"));
    let bad = format!("{}/x/../y", tmp.path().display());
    assert!(
        store
            .before(&plan("storage.delete", "x", vec![bad]))
            .await
            .is_err()
    );
}

#[test]
fn fallback_cannot_undo_app_install() {
    let store = FallbackUndo::new("/tmp/none".into());
    assert!(!store.can_undo("apps.install"));
    assert!(store.can_undo("storage.delete"));
    assert!(store.can_undo("display.brightness"));
    assert!(store.can_undo("audio.volume"));
}

#[tokio::test]
async fn fallback_remembers_previous_setting() {
    let runner = FakeRunner::new("Volume: 0.35");
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(pikko_agent::platform::Platform::Linux)
        .with_runner(Arc::new(runner.clone()));
    let snap = store
        .before(&plan("audio.volume", "Set volume", vec![]))
        .await
        .unwrap();
    match &snap.kind {
        SnapshotKind::Setting { key, previous } => {
            assert_eq!(key, "audio.volume");
            assert_eq!(previous, "35");
        }
        other => panic!("unexpected kind {other:?}"),
    }
    store.restore(&snap).await.unwrap();
    let calls = runner.calls();
    assert_eq!(
        calls[calls.len() - 2],
        vec!["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "0.35"]
    );
    assert_eq!(
        calls.last().unwrap(),
        &vec!["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "0"]
    );
}

#[tokio::test]
async fn snapper_uses_fixed_argv() {
    let runner = FakeRunner::new("42");
    let snapper = BtrfsSnapper {
        runner: Arc::new(runner.clone()),
    };
    let snap = snapper
        .before(&plan("storage.delete", "Free up space", vec![]))
        .await
        .unwrap();
    assert_eq!(
        runner.calls()[0],
        vec![
            "snapper",
            "create",
            "--print-number",
            "--description",
            "Before: Free up space"
        ]
    );
    snapper.restore(&snap).await.unwrap();
    assert_eq!(runner.calls()[1], vec!["snapper", "undochange", "42..0"]);
}

fn staged_pairs(snap: &Snapshot) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
    match &snap.kind {
        SnapshotKind::Files { staged } => staged.clone(),
        other => panic!("unexpected kind {other:?}"),
    }
}

#[tokio::test]
async fn failure_midway_puts_everything_back() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.zip");
    let c = tmp.path().join("c.zip");
    fs::write(&a, b"a").unwrap();
    fs::write(&c, b"c").unwrap();
    let missing = tmp.path().join("gone.zip");
    let store = FallbackUndo::new(tmp.path().join("staging"));
    let details = [&a, &missing, &c]
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let err = store
        .before(&plan("storage.delete", "Free up space", details))
        .await
        .unwrap_err();
    assert_eq!(
        fs::read(&a).unwrap(),
        b"a",
        "first item must be back where it was"
    );
    assert_eq!(fs::read(&c).unwrap(), b"c");
    assert!(err.to_string().contains("nothing was changed"), "{err}");
}

#[tokio::test]
async fn restore_is_idempotent_and_names_what_failed() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.zip");
    let b = tmp.path().join("b.zip");
    fs::write(&a, b"a").unwrap();
    fs::write(&b, b"b").unwrap();
    let store = FallbackUndo::new(tmp.path().join("staging"));
    let details = [&a, &b].iter().map(|p| p.display().to_string()).collect();
    let snap = store
        .before(&plan("storage.delete", "x", details))
        .await
        .unwrap();
    assert_eq!(staged_pairs(&snap).len(), 2);

    // Something new now sits where b used to be.
    fs::write(&b, b"new").unwrap();
    let err = store.restore(&snap).await.unwrap_err().to_string();
    assert!(err.contains("b.zip"), "{err}");
    assert!(!err.contains("a.zip"), "{err}");
    assert_eq!(
        fs::read(&a).unwrap(),
        b"a",
        "the other item is still put back"
    );

    // Clear the way and try again: item a is already back, b now comes back.
    fs::remove_file(&b).unwrap();
    store.restore(&snap).await.unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"b");
    // And once more, for good measure.
    store.restore(&snap).await.unwrap();
}

#[tokio::test]
async fn files_outside_the_allowed_roots_are_never_staged() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("Downloads");
    let outside = tmp.path().canonicalize().unwrap().join("Documents");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("report.pdf"), b"r").unwrap();
    fs::write(root.join("ok.iso"), b"o").unwrap();
    let store = FallbackUndo::new(tmp.path().join("staging")).with_file_roots(vec![root.clone()]);

    let bad = outside.join("report.pdf").display().to_string();
    assert!(
        store
            .before(&plan("storage.delete", "x", vec![bad]))
            .await
            .is_err()
    );
    assert!(outside.join("report.pdf").exists());

    // The root itself is not allowed either.
    assert!(
        store
            .before(&plan(
                "storage.delete",
                "x",
                vec![root.display().to_string()]
            ))
            .await
            .is_err()
    );

    let good = root.join("ok.iso").display().to_string();
    assert!(
        store
            .before(&plan("storage.delete", "x", vec![good]))
            .await
            .is_ok()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_parents_and_special_files_are_refused_or_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("Downloads");
    let elsewhere = base.join("Elsewhere");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("secret.txt"), b"s").unwrap();
    // Downloads/link -> Elsewhere, so Downloads/link/secret.txt is really outside.
    std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
    let store = FallbackUndo::new(base.join("staging")).with_file_roots(vec![root.clone()]);
    let via_link = root.join("link/secret.txt").display().to_string();
    assert!(
        store
            .before(&plan("storage.delete", "x", vec![via_link]))
            .await
            .is_err()
    );
    assert!(elsewhere.join("secret.txt").exists());

    // A FIFO is skipped, not staged.
    let fifo = root.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success());
    let snap = store
        .before(&plan(
            "storage.delete",
            "x",
            vec![fifo.display().to_string()],
        ))
        .await
        .unwrap();
    assert!(staged_pairs(&snap).is_empty());
    assert!(fifo.exists());
}

#[tokio::test]
async fn undoing_a_mute_really_unmutes_and_a_muted_start_stays_muted() {
    let runner = FakeRunner::new("Volume: 0.35");
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(pikko_agent::platform::Platform::Linux)
        .with_runner(Arc::new(runner.clone()));
    let snap = store
        .before(&plan("audio.volume", "Mute the sound", vec![]))
        .await
        .unwrap();
    store.restore(&snap).await.unwrap();
    assert_eq!(
        runner.calls().last().unwrap(),
        &vec!["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "0"]
    );

    let runner = FakeRunner::new("Volume: 0.20 [MUTED]");
    let store = FallbackUndo::new("/tmp/none".into())
        .with_platform(pikko_agent::platform::Platform::Linux)
        .with_runner(Arc::new(runner.clone()));
    let snap = store
        .before(&plan("audio.volume", "Set volume", vec![]))
        .await
        .unwrap();
    store.restore(&snap).await.unwrap();
    let calls = runner.calls();
    assert_eq!(
        calls[calls.len() - 2],
        vec!["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "0.20"]
    );
    assert_eq!(
        calls.last().unwrap(),
        &vec!["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "1"]
    );
}

fn routed(runner: &FakeRunner, tmp: &std::path::Path) -> RoutedUndo {
    RoutedUndo::new(
        Box::new(BtrfsSnapper {
            runner: Arc::new(runner.clone()),
        }),
        Box::new(
            FallbackUndo::new(tmp.join("staging"))
                .with_platform(pikko_agent::platform::Platform::Linux)
                .with_runner(Arc::new(runner.clone())),
        ),
    )
}

#[tokio::test]
async fn files_and_settings_never_go_through_snapper() {
    let tmp = tempfile::tempdir().unwrap();
    let runner = FakeRunner::new("42");
    let store = routed(&runner, tmp.path());
    let f = tmp.path().join("a.iso");
    fs::write(&f, b"a").unwrap();

    let snap = store
        .before(&plan(
            "storage.delete",
            "Free up",
            vec![f.display().to_string()],
        ))
        .await
        .unwrap();
    assert!(matches!(snap.kind, SnapshotKind::Files { .. }));
    assert!(!f.exists());
    store.restore(&snap).await.unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"a");
    assert!(
        runner.calls().iter().all(|c| c[0] != "snapper"),
        "{:?}",
        runner.calls()
    );
}

#[tokio::test]
async fn system_actions_use_snapper() {
    let tmp = tempfile::tempdir().unwrap();
    let runner = FakeRunner::new("42");
    let store = routed(&runner, tmp.path());
    assert!(store.can_undo("system.update"));
    assert!(store.can_undo("storage.delete"));
    assert!(!store.can_undo("online.send"));
    // Installing or removing an app is taken back through its source, not a
    // system snapshot (and with no sources set up, not at all).
    assert!(!store.can_undo("apps.install"));
    let snap = store
        .before(&plan("system.update", "Update the system", vec![]))
        .await
        .unwrap();
    store.restore(&snap).await.unwrap();
    assert_eq!(runner.calls()[0][0], "snapper");
    assert_eq!(runner.calls()[1], vec!["snapper", "undochange", "42..0"]);
}

#[tokio::test]
async fn snapper_refuses_to_claim_it_restored_files() {
    let runner = FakeRunner::new("42");
    let snapper = BtrfsSnapper {
        runner: Arc::new(runner.clone()),
    };
    let snap = Snapshot {
        id: "x".into(),
        label: "x".into(),
        created: std::time::SystemTime::now(),
        kind: SnapshotKind::Files { staged: vec![] },
    };
    assert!(snapper.restore(&snap).await.is_err());
    assert!(runner.calls().is_empty());
}

#[tokio::test]
async fn allowed_folders_are_worked_out_on_each_call() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap().join("home");
    fs::create_dir_all(&home).unwrap();
    let h = home.clone();
    let store =
        FallbackUndo::new(tmp.path().join("staging")).with_file_roots_fn(Arc::new(move || {
            pikko_agent::tools::storage::cleanup_roots_for(
                pikko_agent::platform::Platform::Linux,
                &h,
            )
        }));
    // The cache folder appears only after the store was created.
    let cache = home.join(".cache");
    fs::create_dir_all(cache.join("thumbs")).unwrap();
    fs::write(cache.join("thumbs/a"), b"a").unwrap();
    let cached = cache.join("thumbs").display().to_string();
    assert!(
        store
            .before(&plan("storage.delete", "x", vec![cached]))
            .await
            .is_ok()
    );
}

#[cfg(unix)]
#[test]
fn cross_disk_copies_keep_modes_and_times() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, SystemTime};
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir_all(src.join("inner")).unwrap();
    fs::write(src.join("inner/f.txt"), b"data").unwrap();
    let long_ago = SystemTime::now() - Duration::from_secs(400 * 86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(src.join("inner/f.txt"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    fs::set_permissions(src.join("inner/f.txt"), fs::Permissions::from_mode(0o640)).unwrap();
    fs::set_permissions(src.join("inner"), fs::Permissions::from_mode(0o750)).unwrap();
    fs::File::open(src.join("inner"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o700)).unwrap();

    let dst = tmp.path().join("dst");
    pikko_agent::undo::copy_tree(&src, &dst).unwrap();
    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dst), 0o700);
    assert_eq!(mode(&dst.join("inner")), 0o750);
    assert_eq!(mode(&dst.join("inner/f.txt")), 0o640);
    let when = |p: &std::path::Path| fs::metadata(p).unwrap().modified().unwrap();
    let close = |a: SystemTime, b: SystemTime| {
        a.duration_since(b)
            .or_else(|e| Ok::<_, ()>(e.duration()))
            .unwrap()
            < Duration::from_secs(2)
    };
    assert!(close(when(&dst.join("inner/f.txt")), long_ago));
    assert!(close(when(&dst.join("inner")), long_ago));
}

#[tokio::test]
async fn large_files_are_compared_correctly_in_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("big.iso");
    let mut data = vec![7u8; 5 * 1024 * 1024];
    fs::write(&f, &data).unwrap();
    let store = FallbackUndo::new(tmp.path().join("staging"));
    let snap = store
        .before(&plan("storage.delete", "x", vec![f.display().to_string()]))
        .await
        .unwrap();
    let staged = staged_pairs(&snap)[0].1.clone();

    // Same size, same bytes: already back, so restoring is fine.
    fs::write(&f, &data).unwrap();
    store.restore(&snap).await.unwrap();
    // Same size, last byte different: a real conflict.
    *data.last_mut().unwrap() = 8;
    fs::write(&f, &data).unwrap();
    assert!(staged.exists());
    assert!(store.restore(&snap).await.is_err());
    // Different size is a conflict too.
    fs::write(&f, b"short").unwrap();
    assert!(store.restore(&snap).await.is_err());
}

#[tokio::test]
async fn a_truncated_manifest_is_skipped_with_a_reason_and_does_not_crash() {
    use pikko_agent::undo::load_file_snapshots_reporting;
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let a = tmp.path().join("a.zip");
    fs::write(&a, b"a").unwrap();
    let store = FallbackUndo::new(staging.clone());
    let good = store
        .before(&plan(
            "storage.delete",
            "Free up",
            vec![a.display().to_string()],
        ))
        .await
        .unwrap();

    // A second batch whose manifest was cut short, plus one with no manifest.
    fs::create_dir_all(staging.join("bad1")).unwrap();
    fs::write(
        staging.join("bad1/manifest.json"),
        "{\"summary\": \"x\", \"created_un",
    )
    .unwrap();
    fs::create_dir_all(staging.join("bad2")).unwrap();

    let (found, skipped) = load_file_snapshots_reporting(&staging);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].2.id, good.id);
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(
        skipped
            .iter()
            .any(|m| m.contains("bad1") && m.contains("unreadable")),
        "{skipped:?}"
    );
    assert!(skipped.iter().any(|m| m.contains("bad2")), "{skipped:?}");
    // The plain loader does not crash either.
    assert_eq!(pikko_agent::undo::load_file_snapshots(&staging).len(), 1);
}

#[tokio::test]
async fn manifests_are_written_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let a = tmp.path().join("a.zip");
    fs::write(&a, b"a").unwrap();
    let store = FallbackUndo::new(staging.clone());
    let snap = store
        .before(&plan("storage.delete", "x", vec![a.display().to_string()]))
        .await
        .unwrap();
    store.restore(&snap).await.unwrap();
    let dir = staging.join(&snap.id);
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    assert!(
        fs::read_to_string(dir.join("manifest.json"))
            .unwrap()
            .contains("\"restored\": true")
    );
}

/// Records the time limit it is given, and runs nothing.
struct LimitRecorder(std::sync::Mutex<Vec<std::time::Duration>>);

impl CommandRunner for LimitRecorder {
    fn run(&self, _argv: &[&str]) -> Result<String, UndoError> {
        Ok(String::new())
    }
    fn run_with_timeout(
        &self,
        _argv: &[&str],
        timeout: std::time::Duration,
    ) -> Result<String, UndoError> {
        self.0.lock().unwrap().push(timeout);
        Ok(String::new())
    }
}

#[tokio::test]
async fn a_longer_time_limit_reaches_the_runner() {
    // docs.export asks for two minutes; the runner used to stop it at ten seconds.
    let rec = Arc::new(LimitRecorder(Default::default()));
    let runner: Arc<dyn CommandRunner> = rec.clone();
    let limit = std::time::Duration::from_secs(120);
    run_command_with(&runner, &["pikko-export"], limit)
        .await
        .unwrap();
    assert_eq!(*rec.0.lock().unwrap(), vec![limit]);
}

#[tokio::test]
async fn the_system_runner_stops_a_program_at_the_limit_it_is_given() {
    let runner: Arc<dyn CommandRunner> = Arc::new(SystemRunner);
    let started = std::time::Instant::now();
    let err = run_command_with(
        &runner,
        &["sleep", "30"],
        std::time::Duration::from_millis(300),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn the_system_runner_lets_a_program_run_up_to_the_limit_it_is_given() {
    // Longer than a 200 ms limit would allow, shorter than the one given.
    let out = SystemRunner
        .run_with_timeout(
            &["sh", "-c", "sleep 0.5; echo done"],
            std::time::Duration::from_secs(20),
        )
        .unwrap();
    assert_eq!(out, "done");
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_put_back_is_in_plain_words_with_no_system_error() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("Downloads");
    fs::create_dir_all(&folder).unwrap();
    let a = folder.join("a.zip");
    fs::write(&a, b"a").unwrap();
    let store = FallbackUndo::new(tmp.path().join("staging"));
    let snap = store
        .before(&plan("storage.delete", "x", vec![a.display().to_string()]))
        .await
        .unwrap();

    // The folder it came from can't be written to now.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = fs::write(folder.join("probe"), b"x");
    let result = store.restore(&snap).await;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    if probe.is_ok() {
        eprintln!("skipped: permissions don't apply here (running as root?)");
        return;
    }

    let err = result.unwrap_err().to_string();
    assert!(!err.contains("os error"), "{err}");
    assert!(err.contains("not allowed"), "{err}");
}

#[test]
fn every_kind_of_file_error_has_a_plain_sentence() {
    use std::io::Error;
    // Real system errors carry "(os error N)" in their own text; none may
    // reach the person. (EACCES, ENOSPC, ENOENT, EROFS, EIO.)
    for (code, want) in [
        (13, "not allowed"),
        (28, "disk is full"),
        (2, "isn't there"),
        (30, "read-only"),
        (5, "something unexpected"),
    ] {
        let raw = Error::from_raw_os_error(code);
        assert!(
            raw.to_string().contains("os error"),
            "the input must be a system error"
        );
        let text = UndoError::from(raw).to_string();
        assert!(!text.contains("os error"), "{text}");
        assert!(text.contains(want), "{text}");
    }
}

#[test]
fn an_error_this_crate_wrote_keeps_its_own_plain_words() {
    let e = std::io::Error::other("it contains a special file I can't copy");
    let text = UndoError::from(e).to_string();
    assert!(
        text.contains("it contains a special file I can't copy"),
        "{text}"
    );
    assert!(!text.contains("unexpected"), "{text}");
}
