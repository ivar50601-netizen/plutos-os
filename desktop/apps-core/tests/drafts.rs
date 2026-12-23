use pikko_apps_core::drafts::*;
use pikko_apps_core::notes::NotesStore;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use tempfile::tempdir;

#[test]
fn live_owner_is_not_orphan() {
    let d = tempdir().unwrap();
    DraftStore::new(d.path(), "notes", 10, 77)
        .write("a", "text", 1)
        .unwrap();
    let got = scan_orphans(d.path(), &|pid, start| pid == 10 && start == 77);
    assert!(got.is_empty());
}

#[test]
fn dead_owner_is_orphan() {
    let d = tempdir().unwrap();
    DraftStore::new(d.path(), "notes", 10, 77)
        .write("a", "text", 1)
        .unwrap();
    let got = scan_orphans(d.path(), &|_, _| false);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (
            got[0].app.as_str(),
            got[0].doc.as_str(),
            got[0].text.as_str()
        ),
        ("notes", "a", "text")
    );
    assert_eq!((got[0].pid, got[0].pid_start, got[0].saved_at), (10, 77, 1));
}

#[test]
fn pid_reuse_is_not_alive() {
    let d = tempdir().unwrap();
    DraftStore::new(d.path(), "notes", 10, 77)
        .write("a", "t", 1)
        .unwrap();
    // Same pid is running, but it started at a different moment: a different process.
    let got = scan_orphans(d.path(), &|pid, start| pid == 10 && start == 78);
    assert_eq!(got.len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn pid_alive_reads_proc_start_time() {
    let me = std::process::id();
    let start = current_pid_start();
    assert!(start > 0);
    assert!(pid_alive(me, start));
    assert!(!pid_alive(me, start + 1));
}

#[test]
fn pid_alive_for_self_and_for_gone_process() {
    assert!(pid_alive(std::process::id(), current_pid_start()));
    let mut c = Command::new("sleep").arg("30").spawn().unwrap();
    let pid = c.id();
    let start = pid_start_of(pid).unwrap_or(0);
    c.kill().unwrap();
    c.wait().unwrap();
    assert!(!pid_alive(pid, start));
}

#[test]
fn cap_50_files_per_app() {
    let d = tempdir().unwrap();
    let s = DraftStore::new(d.path(), "notes", 1, 1);
    for i in 0..60 {
        s.write(&format!("doc{i}"), "x", i).unwrap();
    }
    let n = std::fs::read_dir(d.path().join("notes")).unwrap().count();
    assert_eq!(n, 50);
    // The newest survive, and rewriting an existing doc never evicts.
    let kept = scan_orphans(d.path(), &|_, _| false);
    assert!(kept.iter().any(|x| x.doc == "doc59"));
    assert!(!kept.iter().any(|x| x.doc == "doc0"));
    s.write("doc59", "y", 100).unwrap();
    assert_eq!(
        std::fs::read_dir(d.path().join("notes")).unwrap().count(),
        50
    );
}

#[test]
fn big_text_is_cut_at_the_cap_and_bad_doc_names_refused() {
    let d = tempdir().unwrap();
    let s = DraftStore::new(d.path(), "notes", 1, 1);
    s.write("a", &"é".repeat(600_000), 1).unwrap();
    let got = scan_orphans(d.path(), &|_, _| false);
    assert!(got[0].text.len() <= MAX_DRAFT_BYTES);
    assert!(got[0].text.len() >= MAX_DRAFT_BYTES - 1);
    assert!(s.write("../evil", "x", 1).is_err());
    assert!(s.write("", "x", 1).is_err());
    s.clear("a").unwrap();
    s.clear("a").unwrap(); // clearing a missing draft is fine
    assert!(scan_orphans(d.path(), &|_, _| false).is_empty());
}

#[test]
fn a_store_may_keep_longer_text() {
    let d = tempdir().unwrap();
    let long = "é".repeat(600_000);
    let s = DraftStore::new(d.path(), "editor", 1, 1).up_to(usize::MAX);
    s.write("a", &long, 1).unwrap();
    assert!(scan_orphans(d.path(), &|_, _| false)[0].text == long);
}

#[test]
fn kill_between_draft_and_commit_recovers_once() {
    let state = tempdir().unwrap();
    let notes_dir = tempdir().unwrap();
    let store = NotesStore::open(notes_dir.path()).unwrap();
    let n = store.new_note(10).unwrap();

    let mut child = Command::new(example_bin("draft_writer"))
        .arg(state.path())
        .arg(notes_dir.path())
        .arg(n.id.to_string())
        .arg("typed before the kill")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "DRAFT_WRITTEN");
    child.kill().unwrap(); // SIGKILL
    child.wait().unwrap();

    // Nothing was committed.
    assert_eq!(store.get(n.id).unwrap().body, "");

    let orphans = scan_orphans(state.path(), &pid_alive);
    assert_eq!(orphans.len(), 1);
    assert_eq!(orphans[0].text, "typed before the kill");
    let pending = pikko_apps_core::notes::pending_recoveries(&store, orphans.clone());
    assert_eq!(pending.len(), 1);

    store.recover(&orphans[0]).unwrap();
    DraftStore::new(state.path(), "notes", 1, 1)
        .clear(&orphans[0].doc)
        .unwrap();
    assert_eq!(store.get(n.id).unwrap().body, "typed before the kill");
    assert!(scan_orphans(state.path(), &pid_alive).is_empty());
}

/// `cargo test --test drafts` does not build examples, so build the helper here (once) and
/// ask cargo where it put it (`--message-format=json`), rather than guessing a path under
/// `target/`: the layout of build outputs differs between cargo versions.
fn example_bin(name: &str) -> std::path::PathBuf {
    static BUILT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let mut p = std::env::current_exe().unwrap();
            p.pop(); // deps
            let profile_dir = p.parent().unwrap().to_path_buf(); // debug or release
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let mut cmd = Command::new(cargo);
            cmd.args(["build", "--example", name, "-p", "pikko-apps-core"])
                .args(["--message-format=json-render-diagnostics"])
                .arg("--manifest-path")
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
                .arg("--target-dir")
                .arg(profile_dir.parent().unwrap())
                .stdout(Stdio::piped());
            if profile_dir.file_name().is_some_and(|n| n == "release") {
                cmd.arg("--release");
            }
            let out = cmd.output().expect("run cargo build --example");
            assert!(out.status.success(), "building example {name} failed");
            let exe = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == name)
                .filter(|m| {
                    m["target"]["kind"]
                        .as_array()
                        .is_some_and(|k| k.iter().any(|k| k == "example"))
                })
                .find_map(|m| m["executable"].as_str().map(std::path::PathBuf::from))
                .unwrap_or_else(|| panic!("cargo reported no executable for example {name}"));
            assert!(
                exe.exists(),
                "example missing after build: {}",
                exe.display()
            );
            exe
        })
        .clone()
}

#[test]
fn only_the_person_can_read_a_draft() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempdir().unwrap();
    let s = DraftStore::new(d.path(), "notes", 1, 1);
    let mode = |p: &str| {
        let meta = std::fs::metadata(d.path().join(p)).unwrap();
        meta.permissions().mode() & 0o777
    };
    s.write("a", "text", 1).unwrap();
    assert_eq!((mode("notes"), mode("notes/a.json")), (0o700, 0o600));
    // Made before drafts were private.
    let open = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(d.path().join("notes"), open).unwrap();
    s.write("b", "text", 1).unwrap();
    assert_eq!((mode("notes"), mode("notes/b.json")), (0o700, 0o600));
}
