use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use pikko_agent::platform::Platform;
use pikko_agent::tools::storage::{StorageCleanup, StorageEmptyStaging, human_size, purge_staging};
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Outcome, Policy, Registry, Submit, Tool, ToolCall};
use serde_json::json;

fn age(path: &Path, days: u64) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
        .unwrap();
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    staging: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap().join("home");
    fs::create_dir_all(&home).unwrap();
    let staging = tmp.path().canonicalize().unwrap().join("staging");
    Env {
        _tmp: tmp,
        home,
        staging,
    }
}

#[tokio::test]
async fn plans_only_old_installers_and_cache() {
    let e = env();
    write(&e.home.join("Downloads/old.deb"), b"old");
    age(&e.home.join("Downloads/old.deb"), 40);
    write(&e.home.join("Downloads/new.deb"), b"new");
    age(&e.home.join("Downloads/new.deb"), 5);
    write(&e.home.join("Downloads/notes.txt"), b"notes");
    age(&e.home.join("Downloads/notes.txt"), 400);
    write(&e.home.join("Documents/report.pdf"), b"report");
    age(&e.home.join("Documents/report.pdf"), 400);
    write(&e.home.join(".cache/thumbs/a.bin"), &[0u8; 2000]);
    write(&e.home.join(".local/share/Trash/files/junk.iso"), b"junk");

    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    let d = plan.details.join("\n");
    assert!(d.contains("old.deb"));
    assert!(d.contains(".cache/thumbs"));
    assert!(d.contains("junk.iso"));
    assert!(!d.contains("new.deb"));
    assert!(!d.contains("notes.txt"));
    assert!(!d.contains("report.pdf"));
    assert!(plan.summary.starts_with("Moves "), "{}", plan.summary);
    assert!(
        plan.summary.contains(
            "to a recoverable area; the space is freed after 7 days or when you empty it now."
        ),
        "{}",
        plan.summary
    );
    assert_eq!(plan.details.len(), 3);
    assert_eq!(plan.action, "storage.delete");
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_out_of_downloads_is_ignored() {
    let e = env();
    fs::create_dir_all(e.home.join("Downloads")).unwrap();
    std::os::unix::fs::symlink("/etc", e.home.join("Downloads/link")).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", e.home.join("Downloads/hosts.iso")).unwrap();
    write(&e.home.join("Downloads/old.iso"), b"x");
    age(&e.home.join("Downloads/old.iso"), 60);
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    let d = plan.details.join("\n");
    assert!(d.contains("old.iso"));
    assert!(!d.contains("link"));
    assert!(!d.contains("hosts"));
}

#[cfg(unix)]
#[tokio::test]
async fn cache_symlink_to_elsewhere_is_ignored() {
    let e = env();
    write(&e.home.join("Documents/keep.txt"), b"keep");
    fs::create_dir_all(e.home.join(".cache")).unwrap();
    std::os::unix::fs::symlink(e.home.join("Documents"), e.home.join(".cache/docs")).unwrap();
    write(&e.home.join(".cache/real/a"), b"a");
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.details.len(), 1);
    assert!(plan.details[0].ends_with(".cache/real"));
}

#[tokio::test]
async fn nothing_to_clean_is_said_plainly() {
    let e = env();
    fs::create_dir_all(&e.home).unwrap();
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let err = tool.plan(&json!({})).await.unwrap_err();
    assert!(err.to_string().contains("nothing"));
}

#[tokio::test]
async fn dotdot_paths_rejected() {
    let e = env();
    write(&e.home.join("Documents/report.pdf"), b"report");
    fs::create_dir_all(e.home.join("Downloads")).unwrap();
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let mut plan = pikko_agent::ActionPlan {
        action: "storage.delete".into(),
        summary: "Free up 1 B (1 item)".into(),
        details: vec![],
        needs_undo: true,
        approve_label: None,
    };
    plan.details = vec![format!(
        "{}/Downloads/../Documents/report.pdf",
        e.home.display()
    )];
    let out = tool.apply(&plan, &json!({})).await.unwrap();
    assert!(matches!(out, Outcome::Refused { .. }));
    assert!(e.home.join("Documents/report.pdf").exists());

    plan.details = vec!["/etc/hosts".into()];
    assert!(matches!(
        tool.apply(&plan, &json!({})).await.unwrap(),
        Outcome::Refused { .. }
    ));
}

#[tokio::test]
async fn apply_then_undo_restores_everything() {
    let e = env();
    write(&e.home.join("Downloads/old.deb"), b"deb-bytes");
    age(&e.home.join("Downloads/old.deb"), 40);
    write(&e.home.join(".cache/thumbs/a.bin"), b"thumb-bytes");
    write(
        &e.home.join(".local/share/Trash/files/junk.iso"),
        b"trash-bytes",
    );

    let mut reg = Registry::new();
    reg.register(Box::new(
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux),
    ));
    let exec = Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(e.staging.clone())),
    );
    let id = match exec
        .submit(
            ToolCall {
                tool: "storage.cleanup".into(),
                args: json!({}),
            },
            false,
        )
        .await
    {
        Submit::NeedsApproval { id, plan } => {
            assert!(plan.summary.starts_with("Moves "));
            id
        }
        other => panic!("{other:?}"),
    };
    exec.approve(id).await.unwrap();
    assert!(!e.home.join("Downloads/old.deb").exists());
    assert!(!e.home.join(".cache/thumbs").exists());
    assert!(!e.home.join(".local/share/Trash/files/junk.iso").exists());

    let msg = exec.undo_last().await.unwrap();
    assert!(msg.starts_with("Put back"));
    assert_eq!(
        fs::read(e.home.join("Downloads/old.deb")).unwrap(),
        b"deb-bytes"
    );
    assert_eq!(
        fs::read(e.home.join(".cache/thumbs/a.bin")).unwrap(),
        b"thumb-bytes"
    );
    assert_eq!(
        fs::read(e.home.join(".local/share/Trash/files/junk.iso")).unwrap(),
        b"trash-bytes"
    );
}

#[tokio::test]
async fn apply_stages_instead_of_deleting_when_snapshots_do_the_undo() {
    // With a store that only takes a system snapshot, the tool itself still
    // moves files into staging and never deletes them.
    let e = env();
    write(&e.home.join("Downloads/old.deb"), b"deb-bytes");
    age(&e.home.join("Downloads/old.deb"), 40);
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    let out = tool.apply(&plan, &json!({})).await.unwrap();
    assert!(matches!(out, Outcome::Done { .. }));
    assert!(!e.home.join("Downloads/old.deb").exists());
    let found = walk(&e.staging)
        .into_iter()
        .any(|p| fs::read(&p).ok().as_deref() == Some(b"deb-bytes"));
    assert!(found, "file should be kept in staging");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p))
            } else {
                out.push(p)
            }
        }
    }
    out
}

#[test]
fn human_size_formats() {
    assert_eq!(human_size(11_800_000_000), "11.8 GB");
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(1_500), "1.5 KB");
    assert_eq!(human_size(2_000_000), "2.0 MB");
    // A value that rounds up to 1000 belongs to the next unit.
    assert_eq!(human_size(999), "999 B");
    assert_eq!(human_size(999_949), "999.9 KB");
    assert_eq!(human_size(999_950), "1.0 MB");
    assert_eq!(human_size(999_950_000), "1.0 GB");
    assert_eq!(human_size(999_950_000_000), "1.0 TB");
}

#[cfg(unix)]
#[tokio::test]
async fn special_files_are_never_planned_or_moved() {
    let e = env();
    write(&e.home.join(".local/share/Trash/files/junk.iso"), b"j");
    let fifo = e.home.join(".local/share/Trash/files/pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.details.len(), 1);
    // Even if a plan names it, apply leaves it alone.
    let mut forced = plan.clone();
    forced.details.push(fifo.display().to_string());
    tool.apply(&forced, &json!({})).await.unwrap();
    assert!(fifo.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn apply_rejects_paths_reached_through_a_symlinked_folder() {
    let e = env();
    write(&e.home.join("Documents/keep.iso"), b"k");
    fs::create_dir_all(e.home.join("Downloads")).unwrap();
    std::os::unix::fs::symlink(e.home.join("Documents"), e.home.join("Downloads/docs")).unwrap();
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = pikko_agent::ActionPlan {
        action: "storage.delete".into(),
        summary: "x".into(),
        details: vec![format!("{}/Downloads/docs/keep.iso", e.home.display())],
        needs_undo: true,
        approve_label: None,
    };
    assert!(matches!(
        tool.apply(&plan, &json!({})).await.unwrap(),
        Outcome::Refused { .. }
    ));
    assert!(e.home.join("Documents/keep.iso").exists());
}

fn age_dir(path: &Path, days: u64) {
    let f = fs::File::open(path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
        .unwrap();
}

#[test]
fn purge_removes_only_batches_older_than_seven_days() {
    let e = env();
    write(&e.staging.join("old1/0"), b"x");
    write(&e.staging.join("new1/0"), b"y");
    write(&e.staging.join("cleanup/old2/0"), b"z");
    write(&e.staging.join("cleanup/new2/0"), b"w");
    age_dir(&e.staging.join("old1"), 8);
    age_dir(&e.staging.join("cleanup/old2"), 30);
    age_dir(&e.staging.join("new1"), 2);
    let removed = purge_staging(&e.staging, Duration::from_secs(7 * 86_400)).unwrap();
    assert_eq!(removed, 2);
    assert!(!e.staging.join("old1").exists());
    assert!(!e.staging.join("cleanup/old2").exists());
    assert!(e.staging.join("new1/0").exists());
    assert!(e.staging.join("cleanup/new2/0").exists());
}

#[tokio::test]
async fn empty_staging_says_plainly_that_it_cannot_be_undone() {
    let e = env();
    write(&e.staging.join("batch/0"), &[0u8; 3000]);
    let tool = StorageEmptyStaging::new(e.staging.clone());
    assert!(tool.irreversible());
    assert_eq!(tool.action(), "storage.purge");
    let plan = tool.plan(&json!({})).await.unwrap();
    assert!(
        plan.summary.contains("Permanently delete"),
        "{}",
        plan.summary
    );
    assert!(plan.summary.contains("can't be undone"), "{}", plan.summary);
    assert!(plan.summary.contains("3.0 KB"), "{}", plan.summary);
    tool.apply(&plan, &json!({})).await.unwrap();
    assert!(!e.staging.join("batch").exists());
    assert!(e.staging.exists());
    // Nothing left to empty.
    assert!(tool.plan(&json!({})).await.is_err());
}

#[tokio::test]
async fn empty_staging_lists_its_batches_and_ignores_newer_ones() {
    let e = env();
    write(&e.staging.join("batch1/0"), &[0u8; 2000]);
    write(&e.staging.join("cleanup/batch2/0"), &[0u8; 4000]);
    let tool = StorageEmptyStaging::new(e.staging.clone());
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.details.len(), 2);
    let listing = plan.details.join("\n");
    assert!(
        listing.contains("batch1") && listing.contains("2.0 KB"),
        "{listing}"
    );
    assert!(
        listing.contains("batch2") && listing.contains("4.0 KB"),
        "{listing}"
    );

    // Something is moved aside after the plan was shown.
    write(&e.staging.join("batch3/0"), b"new");
    tool.apply(&plan, &json!({})).await.unwrap();
    assert!(!e.staging.join("batch1").exists());
    assert!(!e.staging.join("cleanup/batch2").exists());
    assert!(
        e.staging.join("batch3/0").exists(),
        "a batch staged after the plan must survive"
    );
}

#[tokio::test]
async fn empty_staging_refuses_paths_that_are_not_batches() {
    let e = env();
    write(&e.staging.join("batch1/0"), b"x");
    write(&e.home.join("Documents/a.txt"), b"keep");
    let tool = StorageEmptyStaging::new(e.staging.clone());
    let mut plan = tool.plan(&json!({})).await.unwrap();
    plan.details = vec![format!("{} (1 B)", e.home.join("Documents").display())];
    assert!(matches!(
        tool.apply(&plan, &json!({})).await.unwrap(),
        Outcome::Refused { .. }
    ));
    assert!(e.home.join("Documents/a.txt").exists());
}

#[tokio::test]
async fn mac_plans_dmg_pkg_caches_and_trash_but_never_preferences() {
    let e = env();
    write(&e.home.join("Downloads/old.dmg"), b"d");
    age(&e.home.join("Downloads/old.dmg"), 40);
    write(&e.home.join("Downloads/old.pkg"), b"p");
    age(&e.home.join("Downloads/old.pkg"), 40);
    write(&e.home.join("Downloads/new.dmg"), b"n");
    write(&e.home.join("Library/Caches/x/blob"), &[0u8; 100]);
    write(
        &e.home.join("Library/Preferences/com.apple.finder.plist"),
        b"prefs",
    );
    write(
        &e.home.join("Library/Application Support/app/data"),
        b"data",
    );
    write(&e.home.join(".Trash/junk.iso"), b"j");
    write(&e.home.join(".cache/linux-only/a"), b"l");

    let tool = StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Mac);
    let plan = tool.plan(&json!({})).await.unwrap();
    let d = plan.details.join("\n");
    assert!(d.contains("old.dmg") && d.contains("old.pkg"), "{d}");
    assert!(d.contains("Library/Caches/x"), "{d}");
    assert!(d.contains(".Trash/junk.iso"), "{d}");
    assert!(!d.contains("new.dmg"), "{d}");
    assert!(
        !d.contains("Preferences") && !d.contains("Application Support"),
        "{d}"
    );
    assert!(!d.contains("linux-only"), "{d}");
    assert_eq!(plan.details.len(), 4);
}

#[cfg(unix)]
#[tokio::test]
async fn mac_symlink_in_the_trash_is_ignored() {
    let e = env();
    write(&e.home.join("Documents/keep.txt"), b"keep");
    fs::create_dir_all(e.home.join(".Trash")).unwrap();
    std::os::unix::fs::symlink(e.home.join("Documents"), e.home.join(".Trash/docs")).unwrap();
    write(&e.home.join(".Trash/real.iso"), b"r");
    let tool = StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Mac);
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.details.len(), 1);
    assert!(plan.details[0].ends_with("real.iso"));
}

#[test]
fn cleanup_roots_follow_the_platform() {
    use pikko_agent::tools::storage::cleanup_roots_for;
    let e = env();
    for d in [
        "Downloads",
        "Library/Caches",
        ".Trash",
        "Library/Preferences",
        ".cache",
        ".local/share/Trash/files",
    ] {
        fs::create_dir_all(e.home.join(d)).unwrap();
    }
    let names = |roots: Vec<PathBuf>| -> Vec<String> {
        roots
            .iter()
            .map(|r| r.strip_prefix(&e.home).unwrap().display().to_string())
            .collect()
    };
    assert_eq!(
        names(cleanup_roots_for(Platform::Mac, &e.home)),
        ["Downloads", "Library/Caches", ".Trash"]
    );
    assert_eq!(
        names(cleanup_roots_for(Platform::Linux, &e.home)),
        ["Downloads", ".cache", ".local/share/Trash/files"]
    );
}

#[tokio::test]
async fn cleanup_plan_has_free_up_label() {
    let e = env();
    write(&e.home.join("Downloads/old.deb"), &[0u8; 1500]);
    age(&e.home.join("Downloads/old.deb"), 40);
    write(&e.home.join(".cache/thumbs/a.bin"), &[0u8; 2000]);
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.approve_label.as_deref(), Some("Free up 3.5 KB"));
    assert_eq!(human_size(3500), "3.5 KB");
    // Other plans keep the default button.
    let empty = StorageEmptyStaging::new(e.staging.clone());
    fs::create_dir_all(e.staging.join("cleanup/batch")).unwrap();
    fs::write(e.staging.join("cleanup/batch/0"), b"x").unwrap();
    assert_eq!(empty.plan(&json!({})).await.unwrap().approve_label, None);
}

#[test]
fn a_saved_plan_without_a_label_still_loads() {
    let old = r#"{"action":"storage.delete","summary":"s","details":[],"needs_undo":true}"#;
    let plan: pikko_agent::ActionPlan = serde_json::from_str(old).unwrap();
    assert_eq!(plan.approve_label, None);
}

async fn cleanup_message(e: &Env) -> String {
    let mut reg = Registry::new();
    reg.register(Box::new(
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux),
    ));
    let exec = Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(e.staging.clone())),
    );
    let id = match exec
        .submit(
            ToolCall {
                tool: "storage.cleanup".into(),
                args: json!({}),
            },
            false,
        )
        .await
    {
        Submit::NeedsApproval { id, .. } => id,
        other => panic!("{other:?}"),
    };
    match exec.approve(id).await.unwrap().0 {
        Outcome::Done { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn cleanup_says_one_item_not_one_items() {
    let e = env();
    write(&e.home.join(".cache/thumbs/a.bin"), b"thumb-bytes");
    let msg = cleanup_message(&e).await;
    assert!(msg.starts_with("Cleared 1 item."), "{msg}");
    assert!(msg.contains("It's kept safe"), "{msg}");
}

#[tokio::test]
async fn cleanup_counts_only_what_was_really_moved() {
    // Run the tool alone, so nothing else moves the files first.
    let e = env();
    write(&e.home.join(".cache/one/a.bin"), b"1");
    write(&e.home.join(".cache/two/a.bin"), b"2");
    write(&e.home.join(".cache/three/a.bin"), b"3");
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.details.len(), 3);
    fs::remove_dir_all(e.home.join(".cache/two")).unwrap();
    let Outcome::Done { message, .. } = tool.apply(&plan, &json!({})).await.unwrap() else {
        panic!("not done");
    };
    assert!(message.starts_with("Cleared 2 items."), "{message}");

    // One item, and it was already gone.
    let e = env();
    write(&e.home.join(".cache/one/a.bin"), b"1");
    write(&e.home.join(".cache/two/a.bin"), b"2");
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    fs::remove_dir_all(e.home.join(".cache/two")).unwrap();
    let Outcome::Done { message, .. } = tool.apply(&plan, &json!({})).await.unwrap() else {
        panic!("not done");
    };
    assert!(
        message.starts_with("Cleared 1 item. It's kept safe"),
        "{message}"
    );
}

#[tokio::test]
async fn undo_says_one_item_not_one_items() {
    let e = env();
    write(&e.home.join(".cache/thumbs/a.bin"), b"thumb-bytes");
    let mut reg = Registry::new();
    reg.register(Box::new(
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux),
    ));
    let exec = Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(e.staging.clone())),
    );
    let Submit::NeedsApproval { id, .. } = exec
        .submit(
            ToolCall {
                tool: "storage.cleanup".into(),
                args: json!({}),
            },
            false,
        )
        .await
    else {
        panic!("expected a question");
    };
    exec.approve(id).await.unwrap();
    // The safe copy goes missing, so the one item can't be put back.
    for entry in fs::read_dir(&e.staging).unwrap().flatten() {
        if entry.path().join("manifest.json").exists() {
            fs::remove_file(entry.path().join("0")).ok();
            fs::remove_dir_all(entry.path().join("0")).ok();
        }
    }
    let err = exec.undo_last().await.unwrap_err().to_string();
    assert!(err.contains("put back 1 of 1 item:"), "{err}");
}

#[cfg(unix)]
#[test]
fn one_stuck_batch_does_not_keep_the_others_on_the_disk() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    write(&e.staging.join("cleanup/stuck/dir/file"), b"s");
    write(&e.staging.join("cleanup/zz-old/0"), b"o");
    write(&e.staging.join("cleanup/new/0"), b"n");
    age_dir(&e.staging.join("cleanup/stuck"), 30);
    age_dir(&e.staging.join("cleanup/zz-old"), 30);
    age_dir(&e.staging.join("cleanup/new"), 2);
    // A read-only folder inside the batch, so its file can't be unlinked.
    let locked = e.staging.join("cleanup/stuck/dir");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let restore = || fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    if fs::write(locked.join("probe"), b"x").is_ok() {
        restore();
        eprintln!("skipped: permissions don't apply here (running as root?)");
        return;
    }

    let result = purge_staging(&e.staging, Duration::from_secs(7 * 86_400));
    restore();

    assert!(result.is_err(), "the failure is still reported");
    assert!(
        !e.staging.join("cleanup/zz-old").exists(),
        "the other old batch is gone"
    );
    assert!(
        e.staging.join("cleanup/new/0").exists(),
        "a new batch stays"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_name_that_is_not_valid_text_is_skipped_and_the_rest_is_cleared() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let e = env();
    let bin = e.home.join(".local/share/Trash/files");
    write(&bin.join("good.iso"), b"good");
    // "café.txt" saved in Latin-1: the single byte E9.
    let odd = bin.join(OsStr::from_bytes(b"caf\xe9.txt"));
    if fs::write(&odd, b"odd").is_err() {
        eprintln!("skipped: this file system refuses names that aren't valid text");
        return;
    }
    let tool =
        StorageCleanup::new(e.home.clone(), e.staging.clone()).with_platform(Platform::Linux);
    let plan = tool.plan(&json!({})).await.unwrap();
    assert_eq!(plan.details.len(), 1);
    assert!(plan.details[0].ends_with("good.iso"));
    assert!(
        plan.summary.contains("left 1 item alone"),
        "{}",
        plan.summary
    );

    let mut reg = Registry::new();
    reg.register(Box::new(tool));
    let exec = Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(e.staging.clone())),
    );
    let Submit::NeedsApproval { id, .. } = exec
        .submit(
            ToolCall {
                tool: "storage.cleanup".into(),
                args: json!({}),
            },
            false,
        )
        .await
    else {
        panic!("expected a question");
    };
    assert!(matches!(
        exec.approve(id).await.unwrap().0,
        Outcome::Done { .. }
    ));
    assert!(!bin.join("good.iso").exists());
    assert!(odd.exists(), "the odd file is left where it was");
}

#[cfg(unix)]
async fn run_empty(e: &Env) -> Result<Outcome, pikko_agent::ToolError> {
    let tool = StorageEmptyStaging::new(e.staging.clone());
    let plan = tool.plan(&json!({})).await.unwrap();
    tool.apply(&plan, &json!({})).await
}

#[cfg(unix)]
#[tokio::test]
async fn empty_now_gets_past_a_read_only_folder() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    write(&e.staging.join("cleanup/batch/0/mod/file"), b"m");
    write(&e.staging.join("cleanup/other/0"), b"o");
    fs::set_permissions(
        e.staging.join("cleanup/batch/0/mod"),
        fs::Permissions::from_mode(0o555),
    )
    .unwrap();
    let out = run_empty(&e).await;
    // Whatever happened, leave nothing locked for the temporary folder's cleanup.
    let _ = fs::set_permissions(
        e.staging.join("cleanup/batch/0/mod"),
        fs::Permissions::from_mode(0o755),
    );
    assert!(matches!(out, Ok(Outcome::Done { .. })), "{out:?}");
    assert!(!e.staging.join("cleanup/batch").exists());
    assert!(!e.staging.join("cleanup/other").exists());
}
