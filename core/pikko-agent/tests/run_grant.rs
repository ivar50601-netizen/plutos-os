//! Agent mode, the run grant: the run-or-ask function, and the executor with a grant active.
//! Everything outside the grant asks; the never list is always refused.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use pikko_agent::grant::{self, ActiveGrant, CallFacts, Decision, run_or_ask};
use pikko_agent::ipc::RunGrant;
use pikko_agent::journal::Journal;
use pikko_agent::tier::Tier;
use pikko_agent::tool::{Registry, ToolCall};
use pikko_agent::tools::files_write::{self, Grant};
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy, Submit};
use proptest::prelude::*;
use serde_json::{Value, json};

// ------------------------------------------------------------ the pure function

fn tiers() -> impl Strategy<Value = Tier> {
    prop_oneof![
        Just(Tier::JustDoesIt),
        Just(Tier::AsksFirst),
        Just(Tier::Off),
        Just(Tier::UserOnly),
    ]
}

/// Action names: the real ones, the never list's, and noise.
fn actions() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("files.write".to_string()),
        Just("files.move".to_string()),
        Just("files.delete".to_string()),
        Just("docs.create".to_string()),
        Just("display.brightness".to_string()),
        Just("online.send".to_string()),
        Just("storage.delete".to_string()),
        Just("auth.password".to_string()),
        Just("payment.card".to_string()),
        Just("account.signin".to_string()),
        Just("disk.encryption".to_string()),
        Just("agent.grant".to_string()),
        Just("permissions.set".to_string()),
        Just("terminal.sudo".to_string()),
        "[a-z]{1,6}\\.[a-z]{1,6}",
    ]
}

fn facts() -> impl Strategy<Value = (String, Tier, [bool; 8])> {
    (actions(), tiers(), prop::array::uniform8(any::<bool>()))
}

fn build<'a>(action: &'a str, tier: Tier, b: [bool; 8]) -> CallFacts<'a> {
    CallFacts {
        action,
        tier,
        read_only: b[0],
        irreversible: b[1],
        journaled: b[2],
        in_grant: b[3],
        app_allowed: b[4],
        safe_mode: b[5],
        tainted: b[6],
        never_target: b[7],
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    /// The never list is refused, whoever asks and whatever the other facts say.
    #[test]
    fn the_never_list_is_always_refused((action, tier, b) in facts()) {
        let f = build(&action, tier, b);
        let never = grant::never_action(&action)
            || f.never_target
            || matches!(tier, Tier::UserOnly | Tier::Off);
        if never {
            prop_assert!(matches!(run_or_ask(&f), Decision::Refuse(_)), "{f:?}");
        }
    }

    /// Anything that changes something outside the grant asks, never runs.
    #[test]
    fn everything_outside_the_grant_asks((action, tier, mut b) in facts()) {
        b[0] = false; // changes something
        b[3] = false; // outside the grant
        let f = build(&action, tier, b);
        match run_or_ask(&f) {
            Decision::Run => prop_assert!(false, "ran outside the grant: {f:?}"),
            Decision::Ask | Decision::Refuse(_) => {}
        }
        if !grant::never_action(&action) && !f.never_target && !matches!(tier, Tier::UserOnly | Tier::Off) {
            prop_assert_eq!(run_or_ask(&f), Decision::Ask);
        }
    }

    /// A run needs every one of: reversible by the journal, inside the grant,
    /// an allowed kind of work, not sending or deleting, and not safe mode.
    #[test]
    fn a_change_runs_only_when_every_condition_holds((action, tier, mut b) in facts()) {
        b[0] = false;
        let f = build(&action, tier, b);
        if run_or_ask(&f) == Decision::Run {
            prop_assert!(f.journaled && f.in_grant && f.app_allowed);
            prop_assert!(!f.irreversible && !f.safe_mode && !f.never_target);
            prop_assert!(!grant::asks_always(&action), "{action}");
            prop_assert!(!grant::never_action(&action));
            prop_assert!(matches!(tier, Tier::JustDoesIt | Tier::AsksFirst));
        }
    }

    /// Reading untrusted text changes nothing about what runs: the grant is
    /// the limit, and taint neither widens nor narrows it.
    #[test]
    fn taint_does_not_change_the_decision((action, tier, b) in facts()) {
        let mut a = build(&action, tier, b);
        let mut c = a.clone();
        a.tainted = true;
        c.tainted = false;
        prop_assert_eq!(run_or_ask(&a), run_or_ask(&c));
    }
}

#[test]
fn a_reversible_change_inside_the_grant_runs_even_in_a_tainted_turn() {
    let f = CallFacts {
        action: "files.write",
        tier: Tier::AsksFirst,
        journaled: true,
        in_grant: true,
        app_allowed: true,
        tainted: true,
        ..CallFacts::default()
    };
    assert_eq!(run_or_ask(&f), Decision::Run);
    // Safe mode asks for everything.
    assert_eq!(
        run_or_ask(&CallFacts {
            safe_mode: true,
            ..f.clone()
        }),
        Decision::Ask
    );
    // Deleting always asks.
    assert_eq!(
        run_or_ask(&CallFacts {
            action: "files.delete",
            ..f.clone()
        }),
        Decision::Ask
    );
    // Reading is never held.
    assert_eq!(
        run_or_ask(&CallFacts {
            read_only: true,
            in_grant: false,
            tainted: true,
            ..f
        }),
        Decision::Run
    );
}

// ------------------------------------------------------------ validating a grant

fn g(folders: &[&str]) -> RunGrant {
    RunGrant {
        folders: folders.iter().map(|s| s.to_string()).collect(),
        apps: vec!["files".into()],
        expires_unix: None,
    }
}

#[test]
fn a_grant_is_checked_when_the_job_is_made() {
    assert!(grant::validate_grant(&g(&["~/Downloads", "~/Documents/Physics"])).is_ok());
    for bad in [
        "~",
        "~/",
        "/",
        "~/Library",
        "~/Library/Mail",
        "~/.ssh",
        "~/.config",
        "~/.config/pikko",
        "~/.local/share/pikko/journal",
        "~/Downloads/../.ssh",
        "~/a\nb",
        "",
        "Downloads",
    ] {
        assert!(grant::validate_grant(&g(&[bad])).is_err(), "{bad:?}");
    }
    let nine: Vec<String> = (0..9).map(|i| format!("~/d{i}")).collect();
    let nine: Vec<&str> = nine.iter().map(String::as_str).collect();
    assert!(
        grant::validate_grant(&g(&nine)).is_err(),
        "at most 8 folders"
    );
    let mut odd = g(&["~/a"]);
    odd.apps = vec!["terminal-with-sudo".into()];
    assert!(
        grant::validate_grant(&odd).is_err(),
        "only known kinds of work"
    );
    // No folders means nothing is inside the grant, so nothing runs by itself.
    assert!(grant::validate_grant(&g(&[])).is_ok());
}

// ------------------------------------------------------------ the executor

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
    for d in ["Downloads", "Documents", ".ssh"] {
        fs::create_dir_all(home.join(d)).unwrap();
    }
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
    fn active(&self, folders: &[&str], apps: &[&str], expires: Option<u64>) -> ActiveGrant {
        let spec = RunGrant {
            folders: folders.iter().map(|f| f.to_string()).collect(),
            apps: apps.iter().map(|a| a.to_string()).collect(),
            expires_unix: expires,
        };
        ActiveGrant::new(&spec, &self.home, self.journal.dir(), 1_000)
    }
    async fn submit(
        &self,
        a: Option<ActiveGrant>,
        tool: &str,
        args: Value,
        tainted: bool,
    ) -> Submit {
        let call = ToolCall {
            tool: tool.into(),
            args,
        };
        match a {
            Some(a) => {
                grant::ACTIVE
                    .scope(a, self.exec.submit(call, tainted))
                    .await
            }
            None => self.exec.submit(call, tainted).await,
        }
    }
}

fn create_in(e: &Env, folder: &str) -> Value {
    json!({"folder": e.p(folder), "name": "n.txt", "text": "hi"})
}

#[tokio::test]
async fn with_no_grant_a_tainted_change_asks_exactly_as_before() {
    let e = env();
    let r = e
        .submit(None, "files.create", create_in(&e, "Downloads"), true)
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "{r:?}");
    assert!(!e.home.join("Downloads/n.txt").exists());
}

#[tokio::test]
async fn a_reversible_change_inside_the_grant_runs_in_a_tainted_turn_and_is_journaled() {
    let e = env();
    let a = e.active(&["~/Downloads"], &["files"], None);
    let r = e
        .submit(Some(a), "files.create", create_in(&e, "Downloads"), true)
        .await;
    match r {
        Submit::Done { change_id, .. } => assert!(change_id.is_some(), "it can be put back"),
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read(e.home.join("Downloads/n.txt")).unwrap(), b"hi");
    let runs = e.journal.run_ids();
    assert_eq!(runs.len(), 1);
    assert_eq!(e.journal.entries(runs[0]).len(), 1);
}

#[tokio::test]
async fn outside_the_grant_it_asks_and_changes_nothing() {
    let e = env();
    let a = e.active(&["~/Downloads"], &["files"], None);
    let r = e
        .submit(
            Some(a.clone()),
            "files.create",
            create_in(&e, "Documents"),
            true,
        )
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "{r:?}");
    assert!(!e.home.join("Documents/n.txt").exists());
    // A move whose destination is outside asks too, though the source is inside.
    fs::write(e.home.join("Downloads/a.pdf"), b"A").unwrap();
    let r = e
        .submit(
            Some(a),
            "files.move",
            json!({"moves": [{"from": e.p("Downloads/a.pdf"), "to_folder": e.p("Documents")}]}),
            true,
        )
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "{r:?}");
    assert!(e.home.join("Downloads/a.pdf").exists());
}

#[tokio::test]
async fn deleting_inside_the_grant_still_asks() {
    let e = env();
    fs::write(e.home.join("Downloads/a.pdf"), b"A").unwrap();
    let a = e.active(&["~/Downloads"], &["files"], None);
    let r = e
        .submit(
            Some(a),
            "files.trash",
            json!({"paths": [e.p("Downloads/a.pdf")]}),
            true,
        )
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "{r:?}");
    assert!(e.home.join("Downloads/a.pdf").exists());
}

#[tokio::test]
async fn an_expired_grant_or_a_kind_of_work_it_does_not_name_asks() {
    let e = env();
    let expired = e.active(&["~/Downloads"], &["files"], Some(999));
    let r = e
        .submit(
            Some(expired),
            "files.create",
            create_in(&e, "Downloads"),
            true,
        )
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "expired: {r:?}");
    let other = e.active(&["~/Downloads"], &["docs"], None);
    let r = e
        .submit(
            Some(other),
            "files.create",
            create_in(&e, "Downloads"),
            true,
        )
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "kind: {r:?}");
    assert!(!e.home.join("Downloads/n.txt").exists());
}

#[tokio::test]
async fn a_never_place_is_refused_not_asked_even_with_a_grant_that_names_it() {
    let e = env();
    // The grant itself cannot name it (validated), but a hand-built one must not matter.
    let a = e.active(&["~/.ssh", "~/Downloads"], &["files"], None);
    for folder in [".ssh", ".config/pikko"] {
        let r = e
            .submit(
                Some(a.clone()),
                "files.create",
                json!({"folder": e.p(folder), "name": "k", "text": "x"}),
                true,
            )
            .await;
        assert!(matches!(r, Submit::Refused(_)), "{folder}: {r:?}");
    }
    assert!(!e.home.join(".ssh/k").exists());
}

#[tokio::test]
async fn a_link_cannot_carry_a_change_out_of_the_grant() {
    let e = env();
    let a = e.active(&["~/Downloads"], &["files"], None);
    std::os::unix::fs::symlink(e.home.join("Documents"), e.home.join("Downloads/out")).unwrap();
    let r = e
        .submit(
            Some(a),
            "files.create",
            json!({"folder": e.p("Downloads/out"), "name": "n.txt", "text": "x"}),
            true,
        )
        .await;
    assert!(
        !matches!(r, Submit::Done { .. }),
        "a link out of the grant must not run: {r:?}"
    );
    assert!(!e.home.join("Documents/n.txt").exists());
}

#[tokio::test]
async fn a_call_with_dotdot_asks_or_is_refused_never_runs() {
    let e = env();
    let a = e.active(&["~/Downloads"], &["files"], None);
    let r = e
        .submit(
            Some(a),
            "files.create",
            json!({"folder": format!("{}/Downloads/../Documents", e.home.display()), "name": "n.txt", "text": "x"}),
            true,
        )
        .await;
    assert!(!matches!(r, Submit::Done { .. }), "{r:?}");
    assert!(!e.home.join("Documents/n.txt").exists());
}

#[tokio::test]
async fn an_approved_change_outside_the_grant_still_works_and_the_grant_does_not_grow() {
    let e = env();
    let a = e.active(&["~/Downloads"], &["files"], None);
    let r = e
        .submit(
            Some(a.clone()),
            "files.create",
            create_in(&e, "Documents"),
            true,
        )
        .await;
    let Submit::NeedsApproval { id, .. } = r else {
        panic!("{r:?}");
    };
    e.exec.approve(id).await.unwrap();
    assert!(e.home.join("Documents/n.txt").exists());
    // The next one outside still asks.
    let r = e
        .submit(Some(a), "files.create", create_in(&e, "Documents"), true)
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }), "{r:?}");
}

#[tokio::test]
async fn declining_every_approval_a_job_made_leaves_none_pending() {
    let e = env();
    let a = e.active(&["~/Downloads"], &["files"], None);
    let ctx = pikko_agent::journal::RunCtx {
        run: uuid::Uuid::new_v4(),
        job: Some(uuid::Uuid::new_v4()),
        label: "job".into(),
    };
    for _ in 0..2 {
        let r = pikko_agent::journal::RUN
            .scope(
                ctx.clone(),
                e.submit(
                    Some(a.clone()),
                    "files.create",
                    create_in(&e, "Documents"),
                    true,
                ),
            )
            .await;
        assert!(matches!(r, Submit::NeedsApproval { .. }));
    }
    // One ask not made by a job stays.
    let r = e
        .submit(None, "files.create", create_in(&e, "Documents"), false)
        .await;
    assert!(matches!(r, Submit::NeedsApproval { .. }));
    assert_eq!(e.exec.pending_count(), 3);
    assert_eq!(e.exec.decline_job_approvals(None), 2);
    assert_eq!(e.exec.pending_count(), 1);
}
