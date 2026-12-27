//! The file tools of agent mode, through the executor: what they accept, what
//! they refuse, that every change is journaled under its run, and that Undo by
//! change id and by journal line both work.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pikko_agent::journal::{Journal, RUN, RunCtx};
use pikko_agent::tier::Tier;
use pikko_agent::tool::{Outcome, Registry, ToolCall};
use pikko_agent::tools::files_write::{self, Grant};
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy, Submit};
use serde_json::{Value, json};
use uuid::Uuid;

struct Env {
    _dir: tempfile::TempDir,
    home: PathBuf,
    journal: Arc<Journal>,
    exec: Executor,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let home = base.join("home");
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::create_dir_all(home.join("Documents")).unwrap();
    fs::create_dir_all(home.join(".ssh")).unwrap();
    let journal = Arc::new(
        Journal::open(base.join("journal"))
            .unwrap()
            .with_home(home.clone()),
    );
    let mut reg = Registry::new();
    files_write::register(
        &mut reg,
        journal.clone(),
        Grant::for_home(&home, journal.dir()),
    );
    let undo = FallbackUndo::new(base.join("staging")).with_journal(journal.clone());
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo));
    Env {
        _dir: dir,
        home,
        journal,
        exec,
    }
}

impl Env {
    fn p(&self, rel: &str) -> String {
        self.home.join(rel).to_string_lossy().into_owned()
    }
    fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }
    /// Submits, approves when asked, and returns what the tool said.
    async fn run(&self, tool: &str, args: Value) -> Result<(Outcome, Option<Uuid>), String> {
        match self
            .exec
            .submit(
                ToolCall {
                    tool: tool.into(),
                    args,
                },
                false,
            )
            .await
        {
            Submit::NeedsApproval { id, .. } => {
                self.exec.approve(id).await.map_err(|e| e.to_string())
            }
            Submit::Done { outcome, change_id } => Ok((outcome, change_id)),
            Submit::Refused(m) => Err(m),
        }
    }
    async fn refused(&self, tool: &str, args: Value) -> String {
        match self
            .exec
            .submit(
                ToolCall {
                    tool: tool.into(),
                    args,
                },
                false,
            )
            .await
        {
            Submit::Refused(m) => m,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

fn message(o: &Outcome) -> String {
    match o {
        Outcome::Done { message, .. } | Outcome::Refused { message } => message.clone(),
    }
}

#[tokio::test]
async fn every_file_change_asks_first_even_when_asked_directly() {
    let e = env();
    e.file("Downloads/a.pdf", b"A");
    for (tool, args) in [
        (
            "files.create",
            json!({"folder": e.p("Documents"), "name": "n.txt", "text": "hi"}),
        ),
        (
            "files.move",
            json!({"moves": [{"from": e.p("Downloads/a.pdf"), "to_folder": e.p("Documents")}]}),
        ),
        (
            "files.rename",
            json!({"file": e.p("Downloads/a.pdf"), "new_name": "b.pdf"}),
        ),
        ("files.trash", json!({"paths": [e.p("Downloads/a.pdf")]})),
    ] {
        let r = e
            .exec
            .submit(
                ToolCall {
                    tool: tool.into(),
                    args,
                },
                false,
            )
            .await;
        assert!(matches!(r, Submit::NeedsApproval { .. }), "{tool}: {r:?}");
    }
    // Nothing changed yet.
    assert!(e.home.join("Downloads/a.pdf").exists());
}

#[tokio::test]
async fn trash_always_asks_whatever_the_settings_say() {
    let e = env();
    // The person may not relax it.
    let _ = e.exec.set_tier("files.delete", Tier::JustDoesIt);
    let f = e.file("Downloads/x.txt", b"x");
    let r = e
        .exec
        .submit(
            ToolCall {
                tool: "files.trash".into(),
                args: json!({"paths": [f.to_string_lossy()]}),
            },
            false,
        )
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }));
    assert!(f.exists());
}

#[tokio::test]
async fn a_move_runs_in_its_run_and_both_undos_work() {
    let e = env();
    let a = e.file("Downloads/a.pdf", b"A");
    let run = Uuid::new_v4();
    let ctx = RunCtx {
        run,
        job: None,
        label: "Tidy".into(),
    };
    let args = json!({"moves": [{"from": e.p("Downloads/a.pdf"), "to_folder": e.p("Documents")}]});
    // The call is proposed inside the run (as a job's call is) ...
    let submitted = RUN
        .scope(ctx, async {
            e.exec
                .submit(
                    ToolCall {
                        tool: "files.move".into(),
                        args,
                    },
                    true,
                )
                .await
        })
        .await;
    let Submit::NeedsApproval { id, .. } = submitted else {
        panic!("tainted asks")
    };
    // ... and answered later, outside it: the change still lands in the run.
    let (out, change_id) = e.exec.approve(id).await.unwrap();
    assert_eq!(message(&out), "Moved 1 thing.");
    assert!(!a.exists() && e.home.join("Documents/a.pdf").exists());
    assert_eq!(e.journal.change_count(run), 1);
    let hist = e.exec.history();
    assert_eq!(
        hist.last().unwrap().run,
        Some(run),
        "a run id on the change"
    );

    // Undo by the executor's change id goes through the journal.
    e.exec.undo_change(change_id.unwrap()).await.unwrap();
    assert!(a.exists());
    assert_eq!(
        e.journal.review(run).unwrap().lines[0].state,
        pikko_agent::ipc::LineState::Undone
    );
}

#[tokio::test]
async fn a_second_undo_of_a_line_the_journal_already_put_back_is_harmless() {
    let e = env();
    let a = e.file("Downloads/a.pdf", b"A");
    let (_, change_id) = e
        .run(
            "files.move",
            json!({"moves": [{"from": e.p("Downloads/a.pdf"), "to_folder": e.p("Documents")}]}),
        )
        .await
        .unwrap();
    let run = e
        .exec
        .history()
        .last()
        .unwrap()
        .run
        .expect("an ask is a run too");
    let line = e.journal.entries(run)[0].id;
    e.journal.undo_line(run, line, false, None).unwrap();
    assert!(a.exists());
    // The History entry's Undo now finds nothing left to do.
    assert!(e.exec.undo_change(change_id.unwrap()).await.is_ok());
    assert!(a.exists());
}

#[tokio::test]
async fn a_name_that_is_taken_gets_a_number_never_an_overwrite() {
    let e = env();
    e.file("Downloads/a.pdf", b"NEW");
    e.file("Documents/a.pdf", b"OLD");
    e.run(
        "files.move",
        json!({"moves": [{"from": e.p("Downloads/a.pdf"), "to_folder": e.p("Documents")}]}),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(e.home.join("Documents/a.pdf")).unwrap(), b"OLD");
    assert_eq!(
        fs::read(e.home.join("Documents/a (2).pdf")).unwrap(),
        b"NEW"
    );
}

#[tokio::test]
async fn create_makes_folders_and_files_and_copies() {
    let e = env();
    let src = e.file("Downloads/t.txt", b"template");
    e.run(
        "files.create",
        json!({"folder": e.p("Documents"), "name": "Physics", "kind": "folder"}),
    )
    .await
    .unwrap();
    assert!(e.home.join("Documents/Physics").is_dir());
    e.run("files.create", json!({"folder": e.p("Documents/Physics"), "name": "Lab.txt", "copy_from": src.to_string_lossy()}))
        .await
        .unwrap();
    assert_eq!(
        fs::read(e.home.join("Documents/Physics/Lab.txt")).unwrap(),
        b"template"
    );
    let (out, _) = e
        .run(
            "files.create",
            json!({"folder": e.p("Documents/Physics"), "name": "Lab.txt", "text": "mine"}),
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Done { .. }));
    assert_eq!(
        fs::read(e.home.join("Documents/Physics/Lab (2).txt")).unwrap(),
        b"mine"
    );
}

#[tokio::test]
async fn trash_moves_into_the_journal_and_never_deletes() {
    let e = env();
    let f = e.file("Downloads/old.iso", b"ISO");
    let (out, change_id) = e
        .run("files.trash", json!({"paths": [f.to_string_lossy()]}))
        .await
        .unwrap();
    assert!(message(&out).starts_with("Moved 1 file"));
    assert!(!f.exists());
    let held: Vec<_> = walk(e.journal.dir().join("trash"));
    assert_eq!(held.len(), 1);
    assert_eq!(fs::read(&held[0]).unwrap(), b"ISO");
    e.exec.undo_change(change_id.unwrap()).await.unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"ISO");
}

fn walk(p: PathBuf) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = fs::read_dir(&p) {
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                out.extend(walk(path));
            } else {
                out.push(path);
            }
        }
    }
    out
}

#[tokio::test]
async fn paths_are_checked_before_anything_is_asked() {
    let e = env();
    let a = e.file("Downloads/a.pdf", b"A");
    let key = e.file(".ssh/id", b"KEY");
    let docs = e.p("Documents");
    let cases: Vec<(&str, Value)> = vec![
        // dot-dot
        (
            "files.move",
            json!({"moves": [{"from": format!("{}/../Downloads/a.pdf", docs), "to_folder": docs}]}),
        ),
        // relative
        (
            "files.move",
            json!({"moves": [{"from": "a.pdf", "to_folder": docs}]}),
        ),
        // outside the grant
        ("files.trash", json!({"paths": ["/etc/hosts"]})),
        (
            "files.move",
            json!({"moves": [{"from": a.to_string_lossy(), "to_folder": "/tmp"}]}),
        ),
        // protected places
        ("files.trash", json!({"paths": [key.to_string_lossy()]})),
        (
            "files.create",
            json!({"folder": e.p(".ssh"), "name": "x", "text": "y"}),
        ),
        // the home folder itself
        ("files.trash", json!({"paths": [e.home.to_string_lossy()]})),
        // the journal
        (
            "files.trash",
            json!({"paths": [e.journal.dir().to_string_lossy()]}),
        ),
        (
            "files.create",
            json!({"folder": e.journal.dir().to_string_lossy(), "name": "x"}),
        ),
        // names
        ("files.create", json!({"folder": docs, "name": "../x"})),
        ("files.create", json!({"folder": docs, "name": "a/b"})),
        ("files.create", json!({"folder": docs, "name": ""})),
        // a key the schema does not name
        (
            "files.create",
            json!({"folder": docs, "name": "x", "mode": "0777"}),
        ),
        // both text and a source
        (
            "files.create",
            json!({"folder": docs, "name": "x", "text": "t", "copy_from": a.to_string_lossy()}),
        ),
        // too many
        (
            "files.trash",
            json!({"paths": (0..101).map(|i| format!("{docs}/f{i}")).collect::<Vec<_>>()}),
        ),
        ("files.move", json!({"moves": []})),
    ];
    for (tool, args) in cases {
        let m = e.refused(tool, args.clone()).await;
        assert!(!m.is_empty(), "{tool} {args}");
    }
    assert!(a.exists() && key.exists());
}

#[tokio::test]
async fn links_are_never_followed_or_moved() {
    let e = env();
    let target = e.file("Documents/real.txt", b"R");
    let link = e.home.join("Downloads/link.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let m = e
        .refused("files.trash", json!({"paths": [link.to_string_lossy()]}))
        .await;
    assert!(m.contains("link"), "{m}");
    // A link in the middle of a path that leads out of the grant.
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), b"S").unwrap();
    let dirlink = e.home.join("Downloads/out");
    std::os::unix::fs::symlink(outside.path(), &dirlink).unwrap();
    let m = e
        .refused(
            "files.trash",
            json!({"paths": [dirlink.join("secret.txt").to_string_lossy()]}),
        )
        .await;
    assert!(m.contains("outside"), "{m}");
    let m = e
        .refused(
            "files.create",
            json!({"folder": dirlink.to_string_lossy(), "name": "x"}),
        )
        .await;
    assert!(m.contains("outside"), "{m}");
    assert!(outside.path().join("secret.txt").exists());
}

#[tokio::test]
async fn rename_will_not_turn_a_file_into_something_that_runs() {
    let e = env();
    e.file("Downloads/notes.txt", b"n");
    e.file("Downloads/tool.sh", b"#!/bin/sh");
    let m = e
        .refused(
            "files.rename",
            json!({"file": e.p("Downloads/notes.txt"), "new_name": "notes.sh"}),
        )
        .await;
    assert!(m.contains("can run"), "{m}");
    let m = e
        .refused(
            "files.rename",
            json!({"file": e.p("Downloads/tool.sh"), "new_name": "tool.txt"}),
        )
        .await;
    assert!(m.contains("can run"), "{m}");
    // Same kind, new name: fine.
    e.run(
        "files.rename",
        json!({"file": e.p("Downloads/tool.sh"), "new_name": "tool2.sh"}),
    )
    .await
    .unwrap();
    assert!(e.home.join("Downloads/tool2.sh").exists());
    // And a plain rename.
    e.run(
        "files.rename",
        json!({"file": e.p("Downloads/notes.txt"), "new_name": "lab notes.txt"}),
    )
    .await
    .unwrap();
    assert!(e.home.join("Downloads/lab notes.txt").exists());
}

#[tokio::test]
async fn a_folder_with_more_than_1000_entries_is_not_moved() {
    let e = env();
    let big = e.home.join("Downloads/big");
    fs::create_dir_all(&big).unwrap();
    for i in 0..1001 {
        fs::write(big.join(format!("f{i}")), b"").unwrap();
    }
    let m = e
        .refused(
            "files.move",
            json!({"moves": [{"from": big.to_string_lossy(), "to_folder": e.p("Documents")}]}),
        )
        .await;
    assert!(m.contains("too many"), "{m}");
}

#[tokio::test]
async fn a_partly_refused_move_says_how_many_it_left_alone() {
    let e = env();
    e.file("Downloads/a.pdf", b"A");
    // Moving something into its own folder is refused; the other moves.
    e.file("Downloads/b.pdf", b"B");
    let (out, _) = e
        .run(
            "files.move",
            json!({"moves": [
                {"from": e.p("Downloads/a.pdf"), "to_folder": e.p("Downloads")},
                {"from": e.p("Downloads/b.pdf"), "to_folder": e.p("Documents")}
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(message(&out), "Moved 1 thing. I left 1 alone.");
}

#[tokio::test]
async fn the_schemas_forbid_extra_keys_and_bound_their_lists() {
    let e = env();
    let mut reg = Registry::new();
    files_write::register(
        &mut reg,
        e.journal.clone(),
        Grant::for_home(&e.home, e.journal.dir()),
    );
    for s in reg.schemas() {
        let f = &s["function"];
        assert_eq!(
            f["parameters"]["additionalProperties"],
            json!(false),
            "{}",
            f["name"]
        );
    }
    let tools: Vec<String> = reg
        .schemas()
        .iter()
        .map(|s| s["function"]["name"].as_str().unwrap().into())
        .collect();
    assert_eq!(
        tools,
        [
            "files__create",
            "files__move",
            "files__rename",
            "files__trash"
        ]
    );
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[tokio::test]
async fn refusals_for_missing_or_odd_arguments_use_no_field_names() {
    let e = env();
    e.file("Downloads/a.pdf", b"A");
    let cases = [
        ("files.create", json!({"name": "n.txt"})),
        ("files.create", json!({"folder": e.p("Documents")})),
        (
            "files.create",
            json!({"folder": e.p("Documents"), "name": "n.txt", "text": 5}),
        ),
        (
            "files.create",
            json!({"folder": e.p("Documents"), "name": "n.txt", "bogus_key": 1}),
        ),
        (
            "files.move",
            json!({"moves": [{"from": e.p("Downloads/a.pdf")}]}),
        ),
        ("files.rename", json!({"file": e.p("Downloads/a.pdf")})),
        ("files.rename", json!({"new_name": "b.pdf"})),
        ("files.trash", json!({"paths": [7]})),
    ];
    for (tool, args) in cases {
        let r = e
            .exec
            .submit(
                ToolCall {
                    tool: tool.into(),
                    args: args.clone(),
                },
                false,
            )
            .await;
        let Submit::Refused(msg) = r else {
            panic!("{tool} {args}: {r:?}");
        };
        for word in [
            "to_folder",
            "new_name",
            "bogus_key",
            "copy_from",
            "from_",
            "must be",
        ] {
            assert!(!msg.contains(word), "{tool} {args}: {msg}");
        }
        assert!(msg.ends_with('.'), "{tool} {args}: {msg}");
    }
}
