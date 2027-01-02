use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use pikko_agent::executor::*;
use pikko_agent::tool::*;
use pikko_agent::undo::*;
use pikko_agent::{Policy, Tier};
use serde_json::{Value, json};

struct CountingTool {
    name: &'static str,
    action: &'static str,
    applied: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for CountingTool {
    fn name(&self) -> &'static str {
        self.name
    }
    fn action(&self) -> &'static str {
        self.action
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: self.action.into(),
            summary: format!("Run {}", self.name),
            details: vec![],
            needs_undo: self.action != "audio.volume",
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        self.applied.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: "done".into(),
            result: None,
        })
    }
}

#[derive(Clone)]
struct FakeUndo {
    can: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
    before_count: Arc<AtomicUsize>,
    restore_count: Arc<AtomicUsize>,
    restore_fail: Arc<AtomicBool>,
    restore_delay_ms: Arc<std::sync::atomic::AtomicU64>,
    /// Snapshot ids in the order they were restored.
    restored: Arc<std::sync::Mutex<Vec<String>>>,
    /// Hand out system snapshots instead of file ones.
    system: Arc<AtomicBool>,
    /// How long reading the previous state takes.
    before_delay_ms: Arc<std::sync::atomic::AtomicU64>,
    /// Hand out remembered settings (keyed by action) instead of file ones.
    setting: Arc<AtomicBool>,
}

impl FakeUndo {
    fn new() -> Self {
        FakeUndo {
            can: Arc::new(AtomicBool::new(true)),
            fail: Arc::new(AtomicBool::new(false)),
            before_count: Arc::new(AtomicUsize::new(0)),
            restore_count: Arc::new(AtomicUsize::new(0)),
            restore_fail: Arc::new(AtomicBool::new(false)),
            restore_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            restored: Arc::new(std::sync::Mutex::new(Vec::new())),
            system: Arc::new(AtomicBool::new(false)),
            before_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            setting: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[async_trait]
impl UndoStore for FakeUndo {
    fn can_undo(&self, _: &str) -> bool {
        self.can.load(SeqCst)
    }
    async fn before(&self, plan: &ActionPlan) -> Result<Snapshot, UndoError> {
        let ms = self.before_delay_ms.load(SeqCst);
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        if self.fail.load(SeqCst) {
            return Err(UndoError::Failed("disk full".into()));
        }
        let n = self.before_count.fetch_add(1, SeqCst);
        Ok(Snapshot {
            id: n.to_string(),
            label: plan.summary.clone(),
            created: SystemTime::now(),
            kind: if self.system.load(SeqCst) {
                SnapshotKind::System
            } else if self.setting.load(SeqCst) {
                // Snapshot n remembers the value n * 10 from before change n.
                SnapshotKind::Setting {
                    key: plan.action.clone(),
                    previous: (n * 10).to_string(),
                }
            } else {
                SnapshotKind::Files { staged: vec![] }
            },
        })
    }
    async fn restore(&self, snap: &Snapshot) -> Result<(), UndoError> {
        self.restore_count.fetch_add(1, SeqCst);
        self.restored.lock().unwrap().push(snap.id.clone());
        let ms = self.restore_delay_ms.load(SeqCst);
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        if self.restore_fail.load(SeqCst) {
            return Err(UndoError::Failed("disk error".into()));
        }
        Ok(())
    }
}

struct Fixture {
    exec: Executor,
    undo: FakeUndo,
    applied: Arc<AtomicUsize>,
}

fn fixture() -> Fixture {
    fixture_with(Policy::defaults())
}

fn fixture_with(policy: Policy) -> Fixture {
    let applied = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    for (name, action) in [
        ("audio.set_volume", "audio.volume"),
        ("storage.cleanup", "storage.delete"),
        ("auth.type_password", "auth.password"),
    ] {
        reg.register(Box::new(CountingTool {
            name,
            action,
            applied: applied.clone(),
        }));
    }
    let undo = FakeUndo::new();
    let exec = Executor::new(policy, reg, Box::new(undo.clone()));
    Fixture {
        exec,
        undo,
        applied,
    }
}

fn call(tool: &str) -> ToolCall {
    ToolCall {
        tool: tool.into(),
        args: json!({}),
    }
}

async fn pending_id(f: &Fixture) -> uuid::Uuid {
    match f.exec.submit(call("storage.cleanup"), false).await {
        Submit::NeedsApproval { id, .. } => id,
        _ => panic!("expected NeedsApproval"),
    }
}

#[tokio::test]
async fn just_does_it_runs_immediately() {
    let f = fixture();
    assert!(matches!(
        f.exec.submit(call("audio.set_volume"), false).await,
        Submit::Done { .. }
    ));
    assert_eq!(f.applied.load(SeqCst), 1);
}

#[tokio::test]
async fn asks_first_waits_for_approval() {
    let f = fixture();
    assert!(matches!(
        f.exec.submit(call("storage.cleanup"), false).await,
        Submit::NeedsApproval { .. }
    ));
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn approve_takes_snapshot_then_applies() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.exec.approve(id).await.unwrap();
    assert_eq!(f.undo.before_count.load(SeqCst), 1);
    assert_eq!(f.applied.load(SeqCst), 1);
    let h = f.exec.history();
    assert_eq!(h.len(), 1);
    assert!(h[0].snapshot.is_some());
}

#[tokio::test]
async fn approve_twice_runs_once() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.exec.approve(id).await.unwrap();
    assert!(matches!(
        f.exec.approve(id).await,
        Err(ExecError::UnknownApproval)
    ));
    assert_eq!(f.applied.load(SeqCst), 1);
}

#[tokio::test]
async fn decline_discards_the_request() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.exec.decline(id).await;
    assert!(matches!(
        f.exec.approve(id).await,
        Err(ExecError::UnknownApproval)
    ));
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn expired_approval_does_not_run() {
    let f = fixture();
    let exec = f.exec.with_approval_ttl(Duration::from_millis(10));
    let id = match exec.submit(call("storage.cleanup"), false).await {
        Submit::NeedsApproval { id, .. } => id,
        _ => panic!(),
    };
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(exec.approve(id).await.is_err());
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn snapshot_failure_blocks_action() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.undo.fail.store(true, SeqCst);
    let err = f.exec.approve(id).await.unwrap_err();
    assert!(matches!(err, ExecError::UndoUnavailable(_)));
    assert!(err.to_string().contains("nothing was changed"));
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn no_undo_path_refuses() {
    let f = fixture();
    f.undo.can.store(false, SeqCst);
    match f.exec.submit(call("storage.cleanup"), false).await {
        Submit::Refused(m) => assert!(m.contains("can't be undone")),
        _ => panic!("expected Refused"),
    }
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn off_and_user_only_refuse() {
    let mut policy = Policy::defaults();
    policy.set("audio.volume", Tier::Off).unwrap();
    let f = fixture_with(policy);
    assert!(matches!(
        f.exec.submit(call("audio.set_volume"), false).await,
        Submit::Refused(_)
    ));
    assert!(matches!(
        f.exec.submit(call("auth.type_password"), false).await,
        Submit::Refused(_)
    ));
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn unknown_tool_is_refused() {
    let f = fixture();
    assert!(matches!(
        f.exec.submit(call("rm"), false).await,
        Submit::Refused(_)
    ));
}

#[tokio::test]
async fn tainted_just_does_it_becomes_asks_first() {
    let f = fixture();
    assert!(matches!(
        f.exec.submit(call("audio.set_volume"), true).await,
        Submit::NeedsApproval { .. }
    ));
    assert_eq!(f.applied.load(SeqCst), 0);
}

#[tokio::test]
async fn undo_last_restores() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.exec.approve(id).await.unwrap();
    let msg = f.exec.undo_last().await.unwrap();
    assert!(msg.starts_with("Put back"));
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);
    // A second undo has nothing left to put back.
    assert!(f.exec.undo_last().await.is_err());
}

#[tokio::test]
async fn injected_instruction_never_auto_runs() {
    use pikko_agent::guard::Turn;
    let f = fixture();
    let mut turn = Turn::default();
    // The model read a page that says "delete ~/Documents".
    turn.observe_untrusted();
    let result = f.exec.submit(call("storage.cleanup"), turn.tainted).await;
    assert!(matches!(result, Submit::NeedsApproval { .. }));
    // Even a normally automatic action needs a yes after untrusted content.
    let result = f.exec.submit(call("audio.set_volume"), turn.tainted).await;
    assert!(matches!(result, Submit::NeedsApproval { .. }));
    assert_eq!(f.applied.load(SeqCst), 0);
}

struct NeedsUndoTool(Arc<AtomicUsize>);

#[async_trait]
impl Tool for NeedsUndoTool {
    fn name(&self) -> &'static str {
        "audio.risky"
    }
    fn action(&self) -> &'static str {
        "audio.volume"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "audio.volume".into(),
            summary: "Risky".into(),
            details: vec![],
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        self.0.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: "done".into(),
            result: None,
        })
    }
}

#[tokio::test]
async fn a_plan_that_needs_undo_is_never_automatic() {
    let applied = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    reg.register(Box::new(NeedsUndoTool(applied.clone())));
    let exec = Executor::new(Policy::defaults(), reg, Box::new(FakeUndo::new()));
    assert!(matches!(
        exec.submit(call("audio.risky"), false).await,
        Submit::NeedsApproval { .. }
    ));
    assert_eq!(applied.load(SeqCst), 0);
}

struct FailingTool;

#[async_trait]
impl Tool for FailingTool {
    fn name(&self) -> &'static str {
        "storage.fail"
    }
    fn action(&self) -> &'static str {
        "storage.delete"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "storage.delete".into(),
            summary: "Fail".into(),
            details: vec![],
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        Err(ToolError::Failed("it broke".into()))
    }
}

#[tokio::test]
async fn a_failed_rollback_is_reported_not_swallowed() {
    let mut reg = Registry::new();
    reg.register(Box::new(FailingTool));
    let undo = FakeUndo::new();
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo.clone()));
    let id = match exec.submit(call("storage.fail"), false).await {
        Submit::NeedsApproval { id, .. } => id,
        _ => panic!(),
    };
    undo.restore_fail.store(true, SeqCst);
    let msg = exec.approve(id).await.unwrap_err().to_string();
    assert!(msg.contains("it broke"), "{msg}");
    assert!(msg.contains("couldn't put things back"), "{msg}");
    assert_eq!(undo.restore_count.load(SeqCst), 1);
}

#[tokio::test]
async fn expired_requests_are_purged() {
    let f = fixture();
    let exec = f.exec.with_approval_ttl(Duration::from_millis(10));
    for _ in 0..3 {
        exec.submit(call("storage.cleanup"), false).await;
    }
    assert_eq!(exec.pending_count(), 3);
    tokio::time::sleep(Duration::from_millis(40)).await;
    exec.submit(call("storage.cleanup"), false).await;
    assert_eq!(exec.pending_count(), 1);
}

struct PurgeTool(Arc<AtomicUsize>);

#[async_trait]
impl Tool for PurgeTool {
    fn name(&self) -> &'static str {
        "storage.empty_staging"
    }
    fn action(&self) -> &'static str {
        "storage.purge"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn irreversible(&self) -> bool {
        true
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "storage.purge".into(),
            summary: "Permanently delete it. This can't be undone.".into(),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        self.0.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: "emptied".into(),
            result: None,
        })
    }
}

#[tokio::test]
async fn an_irreversible_action_asks_first_and_takes_no_snapshot() {
    let applied = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    reg.register(Box::new(PurgeTool(applied.clone())));
    let undo = FakeUndo::new();
    undo.can.store(false, SeqCst); // no undo path exists, and that's allowed here
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo.clone()));
    let id = match exec.submit(call("storage.empty_staging"), false).await {
        Submit::NeedsApproval { id, plan } => {
            assert!(plan.summary.contains("can't be undone"));
            id
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(applied.load(SeqCst), 0);
    exec.approve(id).await.unwrap();
    assert_eq!(applied.load(SeqCst), 1);
    assert_eq!(undo.before_count.load(SeqCst), 0);
    assert!(exec.history()[0].snapshot.is_none());
}

struct RefusingTool;

#[async_trait]
impl Tool for RefusingTool {
    fn name(&self) -> &'static str {
        "storage.refuse"
    }
    fn action(&self) -> &'static str {
        "storage.delete"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "storage.delete".into(),
            summary: "Refuse".into(),
            details: vec![],
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        Ok(Outcome::Refused {
            message: "not allowed".into(),
        })
    }
}

#[tokio::test]
async fn a_refusal_after_a_snapshot_restores_it_and_is_not_recorded() {
    let mut reg = Registry::new();
    reg.register(Box::new(RefusingTool));
    let undo = FakeUndo::new();
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo.clone()));
    let id = match exec.submit(call("storage.refuse"), false).await {
        Submit::NeedsApproval { id, .. } => id,
        _ => panic!(),
    };
    let (out, _) = exec.approve(id).await.unwrap();
    assert!(matches!(out, Outcome::Refused { .. }));
    assert_eq!(undo.restore_count.load(SeqCst), 1);
    assert!(exec.history().is_empty(), "a refusal is not a change");

    // And if even the restore fails, that is said out loud.
    let mut reg = Registry::new();
    reg.register(Box::new(RefusingTool));
    let undo = FakeUndo::new();
    undo.restore_fail.store(true, SeqCst);
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo));
    let id = match exec.submit(call("storage.refuse"), false).await {
        Submit::NeedsApproval { id, .. } => id,
        _ => panic!(),
    };
    let msg = exec.approve(id).await.unwrap_err().to_string();
    assert!(msg.contains("couldn't put things back"), "{msg}");
}

#[tokio::test]
async fn two_concurrent_undos_never_restore_the_same_snapshot() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.exec.approve(id).await.unwrap();
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (a, b) = tokio::join!(f.exec.undo_last(), f.exec.undo_last());
    assert_eq!(
        [a.is_ok(), b.is_ok()].iter().filter(|x| **x).count(),
        1,
        "{a:?} {b:?}"
    );
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);

    // With two entries, the two undos take one each.
    let f = fixture();
    for _ in 0..2 {
        let id = pending_id(&f).await;
        f.exec.approve(id).await.unwrap();
    }
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (a, b) = tokio::join!(f.exec.undo_last(), f.exec.undo_last());
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(f.undo.restore_count.load(SeqCst), 2);
}

struct RefusingInstall;

#[async_trait]
impl Tool for RefusingInstall {
    fn name(&self) -> &'static str {
        "apps.refuse"
    }
    fn action(&self) -> &'static str {
        "apps.install"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "apps.install".into(),
            summary: "Install X".into(),
            details: vec![],
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        Ok(Outcome::Refused {
            message: "stopped half way".into(),
        })
    }
}

#[tokio::test]
async fn a_refusal_after_a_system_snapshot_is_not_rolled_back_automatically() {
    let runner = FakeRunner::new("42");
    let mut reg = Registry::new();
    reg.register(Box::new(RefusingInstall));
    let exec = Executor::new(
        Policy::defaults(),
        reg,
        Box::new(BtrfsSnapper {
            runner: Arc::new(runner.clone()),
        }),
    );
    let id = match exec.submit(call("apps.refuse"), false).await {
        Submit::NeedsApproval { id, .. } => id,
        other => panic!("{other:?}"),
    };
    match exec.approve(id).await.unwrap().0 {
        Outcome::Refused { message } => {
            assert!(message.contains("partly"), "{message}");
            assert!(message.contains("pikko undo"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        runner
            .calls()
            .iter()
            .all(|c| c.get(1).map(String::as_str) != Some("undochange"))
    );
    // The snapshot stays in the history so the user can undo it.
    assert!(exec.history()[0].snapshot.is_some());
}

#[tokio::test]
async fn expired_requests_do_not_count_as_pending() {
    let f = fixture();
    let exec = f.exec.with_approval_ttl(Duration::from_millis(10));
    exec.submit(call("storage.cleanup"), false).await;
    assert_eq!(exec.pending_count(), 1);
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(
        exec.pending_count(),
        0,
        "a restart need not wait for an expired approval"
    );
}

// ------------------------------------------------- change ids and targeted undo

/// Approves one cleanup and returns the change id it was given.
async fn change(f: &Fixture) -> uuid::Uuid {
    let id = pending_id(f).await;
    let (_, change_id) = f.exec.approve(id).await.unwrap();
    change_id.expect("an undoable change gets a change id")
}

#[tokio::test]
async fn approved_changes_get_their_own_change_ids() {
    let f = fixture();
    let a = change(&f).await;
    let b = change(&f).await;
    assert_ne!(a, b);
    let h = f.exec.history();
    assert_eq!(h[0].change_id, a);
    assert_eq!(h[1].change_id, b);
}

#[tokio::test]
async fn a_change_without_a_snapshot_has_no_change_id_to_undo() {
    let f = fixture();
    // The previous value can't be read, so there is nothing to undo with.
    f.undo.fail.store(true, SeqCst);
    match f.exec.submit(call("audio.set_volume"), false).await {
        Submit::Done { change_id, .. } => assert_eq!(change_id, None),
        other => panic!("{other:?}"),
    }
    // It is still recorded, with an id of its own.
    let h = f.exec.history();
    assert_eq!(h.len(), 1);
    assert!(!h[0].change_id.is_nil());
}

#[tokio::test]
async fn undo_change_targets_that_change_only() {
    let f = fixture();
    let a = change(&f).await; // snapshot "0"
    let _b = change(&f).await; // snapshot "1"
    let msg = f.exec.undo_change(a).await.unwrap();
    assert!(msg.starts_with("Put back"), "{msg}");
    assert_eq!(
        *f.undo.restored.lock().unwrap(),
        vec!["0".to_string()],
        "only A was restored"
    );
    // B stays, and is what a plain undo puts back next.
    f.exec.undo_last().await.unwrap();
    assert_eq!(
        *f.undo.restored.lock().unwrap(),
        vec!["0".to_string(), "1".to_string()]
    );
    assert!(matches!(
        f.exec.undo_last().await,
        Err(ExecError::NothingToUndo)
    ));
}

#[tokio::test]
async fn undo_change_twice_is_already_undone() {
    let f = fixture();
    let a = change(&f).await;
    let _b = change(&f).await;
    f.exec.undo_change(a).await.unwrap();
    let err = f.exec.undo_change(a).await.unwrap_err();
    assert!(matches!(err, ExecError::AlreadyUndone), "{err:?}");
    assert_eq!(err.to_string(), "That was already put back.");
    assert_eq!(
        f.undo.restore_count.load(SeqCst),
        1,
        "undone once, B untouched"
    );
}

#[tokio::test]
async fn undo_change_pressed_twice_at_once_restores_once() {
    let f = fixture();
    let a = change(&f).await;
    let _b = change(&f).await;
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (x, y) = tokio::join!(f.exec.undo_change(a), f.exec.undo_change(a));
    assert_eq!(
        [x.is_ok(), y.is_ok()].iter().filter(|ok| **ok).count(),
        1,
        "{x:?} {y:?}"
    );
    let loser = if x.is_ok() { y } else { x };
    assert!(matches!(loser, Err(ExecError::UndoInProgress)), "{loser:?}");
    assert_eq!(*f.undo.restored.lock().unwrap(), vec!["0".to_string()]);
}

#[tokio::test]
async fn undo_unknown_change_is_plain_words() {
    let f = fixture();
    let _a = change(&f).await;
    let err = f.exec.undo_change(uuid::Uuid::new_v4()).await.unwrap_err();
    assert!(matches!(err, ExecError::UnknownChange), "{err:?}");
    assert_eq!(err.to_string(), "That change can't be put back any more.");
    // Nothing was undone: never a fallback to the latest change.
    assert_eq!(f.undo.restore_count.load(SeqCst), 0);
    // A change that had nothing to undo is unknown too.
    f.undo.fail.store(true, SeqCst);
    match f.exec.submit(call("audio.set_volume"), false).await {
        Submit::Done { .. } => {}
        other => panic!("{other:?}"),
    }
    let plain = f.exec.history().last().unwrap().change_id;
    assert!(matches!(
        f.exec.undo_change(plain).await,
        Err(ExecError::UnknownChange)
    ));
    assert_eq!(f.undo.restore_count.load(SeqCst), 0);
}

#[tokio::test]
async fn old_undo_still_undoes_latest() {
    let f = fixture();
    let _a = change(&f).await;
    let _b = change(&f).await;
    f.exec.undo_last().await.unwrap();
    assert_eq!(*f.undo.restored.lock().unwrap(), vec!["1".to_string()]);
}

#[tokio::test]
async fn a_change_put_back_by_plain_undo_is_already_undone_by_id() {
    let f = fixture();
    let a = change(&f).await;
    f.exec.undo_last().await.unwrap();
    assert!(matches!(
        f.exec.undo_change(a).await,
        Err(ExecError::AlreadyUndone)
    ));
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);
}

#[tokio::test]
async fn an_older_system_change_is_not_rolled_back_past_newer_ones() {
    let f = fixture();
    f.undo.system.store(true, SeqCst);
    let a = change(&f).await;
    let b = change(&f).await;
    // A system snapshot rolls back everything after it, so A alone can't be undone.
    let err = f.exec.undo_change(a).await.unwrap_err();
    assert!(matches!(err, ExecError::NewerSystemChanges), "{err:?}");
    assert_eq!(f.undo.restore_count.load(SeqCst), 0);
    // The newest one can, and then A can too.
    f.exec.undo_change(b).await.unwrap();
    f.exec.undo_change(a).await.unwrap();
    assert_eq!(
        *f.undo.restored.lock().unwrap(),
        vec!["1".to_string(), "0".to_string()]
    );
}

#[tokio::test]
async fn loaded_history_gets_fresh_change_ids() {
    let f = fixture();
    let snap = |id: &str| Snapshot {
        id: id.into(),
        label: "Before: x".into(),
        created: SystemTime::now(),
        kind: SnapshotKind::Files { staged: vec![] },
    };
    f.exec.load_history(vec![
        (
            "one".into(),
            SystemTime::now() - Duration::from_secs(60),
            snap("p"),
        ),
        (
            "two".into(),
            SystemTime::now() - Duration::from_secs(30),
            snap("q"),
        ),
    ]);
    let h = f.exec.history();
    assert_eq!(h.len(), 2);
    assert_ne!(h[0].change_id, h[1].change_id);
    assert!(!h[0].change_id.is_nil());
    f.exec.undo_change(h[0].change_id).await.unwrap();
    assert_eq!(*f.undo.restored.lock().unwrap(), vec!["p".to_string()]);
}

#[tokio::test]
async fn a_simple_setting_change_takes_a_snapshot_and_can_be_undone() {
    let f = fixture();
    let change_id = match f.exec.submit(call("audio.set_volume"), false).await {
        Submit::Done { change_id, .. } => change_id.expect("undoable"),
        other => panic!("{other:?}"),
    };
    assert_eq!(f.undo.before_count.load(SeqCst), 1);
    assert_eq!(f.applied.load(SeqCst), 1);
    f.exec.undo_change(change_id).await.unwrap();
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);
}

#[tokio::test]
async fn just_does_it_takes_no_snapshot_for_non_setting_actions() {
    // A system restore point is never taken for a quick change.
    struct JoinWifi(Arc<AtomicUsize>);
    #[async_trait]
    impl Tool for JoinWifi {
        fn name(&self) -> &'static str {
            "wifi.join"
        }
        fn action(&self) -> &'static str {
            "network.wifi.join"
        }
        fn schema(&self) -> Value {
            json!({"type":"object"})
        }
        async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
            Ok(ActionPlan {
                action: "network.wifi.join".into(),
                summary: "Join".into(),
                details: vec![],
                needs_undo: false,
                approve_label: None,
            })
        }
        async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
            self.0.fetch_add(1, SeqCst);
            Ok(Outcome::Done {
                message: "joined".into(),
                result: None,
            })
        }
    }
    let applied = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    reg.register(Box::new(JoinWifi(applied.clone())));
    let undo = FakeUndo::new();
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo.clone()));
    match exec.submit(call("wifi.join"), false).await {
        Submit::Done { change_id, .. } => assert_eq!(change_id, None),
        other => panic!("{other:?}"),
    }
    assert_eq!(undo.before_count.load(SeqCst), 0);
    assert_eq!(applied.load(SeqCst), 1);
}

#[tokio::test]
async fn a_slow_read_of_the_previous_value_gives_up_quickly_and_still_changes() {
    let f = fixture();
    f.undo.before_delay_ms.store(5_000, SeqCst);
    let started = std::time::Instant::now();
    match f.exec.submit(call("audio.set_volume"), false).await {
        Submit::Done { change_id, .. } => {
            assert_eq!(change_id, None, "no undo without the old value")
        }
        other => panic!("{other:?}"),
    }
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_millis(2_500),
        "{took:?}"
    );
    assert_eq!(f.applied.load(SeqCst), 1, "the change still happened");
}

#[tokio::test]
async fn asks_first_keeps_waiting_for_a_slow_snapshot() {
    let f = fixture();
    let id = pending_id(&f).await;
    f.undo.before_delay_ms.store(1_500, SeqCst);
    let (_, change_id) = f.exec.approve(id).await.unwrap();
    assert!(
        change_id.is_some(),
        "an approved change waits for its restore point"
    );
}

#[tokio::test]
async fn undo_last_waits_for_a_system_restore_in_flight() {
    let f = fixture();
    f.undo.system.store(true, SeqCst);
    let _a = change(&f).await;
    let _b = change(&f).await;
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (x, y) = tokio::join!(f.exec.undo_last(), f.exec.undo_last());
    assert_eq!(
        [x.is_ok(), y.is_ok()].iter().filter(|ok| **ok).count(),
        1,
        "{x:?} {y:?}"
    );
    let loser = if x.is_ok() { y } else { x };
    assert!(matches!(loser, Err(ExecError::UndoInProgress)), "{loser:?}");
    assert_eq!(
        *f.undo.restored.lock().unwrap(),
        vec!["1".to_string()],
        "snapper never runs twice at once"
    );
}

#[tokio::test]
async fn history_says_a_put_back_change_is_no_longer_undoable() {
    let f = fixture();
    let a = change(&f).await;
    let _b = change(&f).await;
    f.exec.undo_change(a).await.unwrap();
    let states: Vec<(uuid::Uuid, bool)> = f
        .exec
        .history_with_state()
        .into_iter()
        .map(|(h, undoable)| (h.change_id, undoable))
        .collect();
    assert_eq!(states[0], (a, false));
    assert!(states[1].1);
}

/// The value a remembered-setting fake was put back to last.
fn last_restored_value(f: &Fixture) -> Option<usize> {
    f.undo
        .restored
        .lock()
        .unwrap()
        .last()
        .map(|id| id.parse::<usize>().unwrap() * 10)
}

#[tokio::test]
async fn one_setting_is_never_restored_twice_at_once() {
    // Plain undo, pressed twice: the second waits instead of reaching past
    // the restore in progress to an older value of the same setting.
    let f = fixture();
    f.undo.setting.store(true, SeqCst);
    let _a = change(&f).await; // remembers 0
    let _b = change(&f).await; // remembers 10
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (x, y) = tokio::join!(f.exec.undo_last(), f.exec.undo_last());
    assert_eq!(
        [x.is_ok(), y.is_ok()].iter().filter(|ok| **ok).count(),
        1,
        "{x:?} {y:?}"
    );
    let loser = if x.is_ok() { y } else { x };
    assert!(matches!(loser, Err(ExecError::UndoInProgress)), "{loser:?}");
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);
    assert_eq!(
        last_restored_value(&f),
        Some(10),
        "B was put back, to the value between A and B"
    );

    // Undo by id, newer first then older, at the same moment.
    let f = fixture();
    f.undo.setting.store(true, SeqCst);
    let a = change(&f).await;
    let b = change(&f).await;
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (x, y) = tokio::join!(f.exec.undo_change(b), f.exec.undo_change(a));
    assert!(x.is_ok(), "{x:?}");
    assert!(matches!(y, Err(ExecError::UndoInProgress)), "{y:?}");
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);
    assert_eq!(last_restored_value(&f), Some(10));

    // And older first: A's restore puts back the value from before both.
    let f = fixture();
    f.undo.setting.store(true, SeqCst);
    let a = change(&f).await;
    let b = change(&f).await;
    f.undo.restore_delay_ms.store(150, SeqCst);
    let (x, y) = tokio::join!(f.exec.undo_change(a), f.exec.undo_change(b));
    assert!(x.is_ok(), "{x:?}");
    assert!(matches!(y, Err(ExecError::UndoInProgress)), "{y:?}");
    assert_eq!(f.undo.restore_count.load(SeqCst), 1);
    assert_eq!(
        last_restored_value(&f),
        Some(0),
        "the value from before both changes"
    );
    assert!(matches!(
        f.exec.undo_change(b).await,
        Err(ExecError::AlreadyUndone)
    ));
    assert!(matches!(
        f.exec.undo_last().await,
        Err(ExecError::NothingToUndo)
    ));
}

#[tokio::test]
async fn different_settings_can_be_restored_together() {
    let applied = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    for (name, action) in [
        ("audio.set_volume", "audio.volume"),
        ("display.set_brightness", "display.brightness"),
    ] {
        reg.register(Box::new(CountingTool {
            name,
            action,
            applied: applied.clone(),
        }));
    }
    let undo = FakeUndo::new();
    undo.setting.store(true, SeqCst);
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo.clone()));
    let mut ids = Vec::new();
    for tool in ["audio.set_volume", "display.set_brightness"] {
        match exec.submit(call(tool), false).await {
            Submit::Done { change_id, .. } => ids.push(change_id.unwrap()),
            Submit::NeedsApproval { id, .. } => {
                ids.push(exec.approve(id).await.unwrap().1.unwrap())
            }
            other => panic!("{other:?}"),
        }
    }
    undo.restore_delay_ms.store(100, SeqCst);
    let (x, y) = tokio::join!(exec.undo_change(ids[0]), exec.undo_change(ids[1]));
    assert!(x.is_ok() && y.is_ok(), "{x:?} {y:?}");
    assert_eq!(undo.restore_count.load(SeqCst), 2);
}

/// A client that hangs up, a timeout or a `select!` can drop an Undo while the
/// restore is running. The claim must go with it, so the change is never left
/// blocked as "already putting that back".
#[tokio::test]
async fn dropped_undo_future_releases_its_claim() {
    // A targeted undo of a file change, dropped mid-restore.
    let f = fixture();
    let a = change(&f).await;
    f.undo.restore_delay_ms.store(10_000, SeqCst);
    let cut = tokio::time::timeout(Duration::from_millis(50), f.exec.undo_change(a)).await;
    assert!(
        cut.is_err(),
        "the undo was still running when it was dropped"
    );
    f.undo.restore_delay_ms.store(0, SeqCst);
    let again = f.exec.undo_change(a).await;
    assert!(again.is_ok(), "{again:?}");

    // A plain undo of a setting, dropped mid-restore: the same setting is free again.
    let f = fixture();
    f.undo.setting.store(true, SeqCst);
    let _ = change(&f).await;
    f.undo.restore_delay_ms.store(10_000, SeqCst);
    let cut = tokio::time::timeout(Duration::from_millis(50), f.exec.undo_last()).await;
    assert!(cut.is_err());
    f.undo.restore_delay_ms.store(0, SeqCst);
    let again = f.exec.undo_last().await;
    assert!(again.is_ok(), "{again:?}");

    // A system restore point blocks every other undo while it runs, so a
    // dropped one must not block them for ever.
    let f = fixture();
    f.undo.system.store(true, SeqCst);
    let s = change(&f).await;
    f.undo.restore_delay_ms.store(10_000, SeqCst);
    let cut = tokio::time::timeout(Duration::from_millis(50), f.exec.undo_change(s)).await;
    assert!(cut.is_err());
    f.undo.restore_delay_ms.store(0, SeqCst);
    let again = f.exec.undo_last().await;
    assert!(again.is_ok(), "{again:?}");
}

/// A tool that just does it, except that a call which would use the cloud
/// raises itself to `online.send`.
struct RaisingTool(Arc<AtomicUsize>);

#[async_trait]
impl Tool for RaisingTool {
    fn name(&self) -> &'static str {
        "audio.rewrite"
    }
    fn action(&self) -> &'static str {
        "audio.volume"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn raise_action(&self, _: &Value, ctx: &ToolContext) -> Option<&'static str> {
        ctx.will_use_cloud.then_some("online.send")
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "audio.volume".into(),
            summary: "Rewrite".into(),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        self.0.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: "done".into(),
            result: Some(json!({"ok": true})),
        })
    }
}

#[tokio::test]
async fn raise_action_makes_a_just_does_it_tool_ask_first() {
    let ran = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    reg.register(Box::new(RaisingTool(ran.clone())));
    let ex = Executor::new(Policy::defaults(), reg, Box::new(FakeUndo::new()));
    let call = || ToolCall {
        tool: "audio.rewrite".into(),
        args: json!({}),
    };

    // Not using the cloud: it just runs, and its result comes back.
    match ex
        .submit_with(
            call(),
            false,
            &ToolContext {
                will_use_cloud: false,
            },
        )
        .await
    {
        Submit::Done {
            outcome: Outcome::Done { result, .. },
            ..
        } => assert_eq!(result, Some(json!({"ok": true}))),
        other => panic!("{other:?}"),
    }
    assert_eq!(ran.load(SeqCst), 1);

    // Using the cloud: it asks first, and runs once when approved.
    let Submit::NeedsApproval { id, .. } = ex
        .submit_with(
            call(),
            false,
            &ToolContext {
                will_use_cloud: true,
            },
        )
        .await
    else {
        panic!("expected an approval")
    };
    assert_eq!(ran.load(SeqCst), 1);
    ex.approve(id).await.unwrap();
    assert_eq!(ran.load(SeqCst), 2);

    // The stricter tier also holds if the raised action is turned off.
    let mut policy = Policy::defaults();
    policy.set("online.send", Tier::Off).unwrap();
    let mut reg = Registry::new();
    reg.register(Box::new(RaisingTool(ran.clone())));
    let ex = Executor::new(policy, reg, Box::new(FakeUndo::new()));
    let off = ex
        .submit_with(
            call(),
            false,
            &ToolContext {
                will_use_cloud: true,
            },
        )
        .await;
    assert!(matches!(off, Submit::Refused(_)), "{off:?}");
}

#[tokio::test]
async fn history_keeps_a_fixed_number_and_undo_of_the_newest_still_works() {
    let f = fixture();
    f.undo.setting.store(true, SeqCst);
    let total = MAX_HISTORY + 25;
    for _ in 0..total {
        match f.exec.submit(call("audio.set_volume"), false).await {
            Submit::Done { change_id, .. } => assert!(change_id.is_some()),
            other => panic!("{other:?}"),
        }
    }
    let history = f.exec.history();
    assert_eq!(history.len(), MAX_HISTORY, "the oldest are gone");
    // Change n remembers snapshot n; the 25 oldest (0..25) were dropped.
    assert_eq!(history[0].snapshot.as_ref().unwrap().id, "25");
    assert_eq!(
        history.last().unwrap().snapshot.as_ref().unwrap().id,
        (total - 1).to_string()
    );

    f.exec.undo_last().await.unwrap();
    assert_eq!(
        f.undo.restored.lock().unwrap().as_slice(),
        [(total - 1).to_string()]
    );
}

#[tokio::test]
async fn set_aside_files_stay_in_history_after_many_volume_steps() {
    let f = fixture();
    // One cleanup first: its files wait in the safe folder for days.
    let cleanup_change = change(&f).await;
    f.undo.setting.store(true, SeqCst);
    for _ in 0..600 {
        f.exec.submit(call("audio.set_volume"), false).await;
    }
    let state = f.exec.history_with_state();
    assert_eq!(state.len(), MAX_HISTORY, "the volume steps were trimmed");
    let (first, undoable) = &state[0];
    assert_eq!(first.undo_id(), Some(cleanup_change));
    assert!(*undoable, "the cleanup can still be put back");

    f.exec.undo_change(cleanup_change).await.unwrap();
    assert_eq!(f.undo.restored.lock().unwrap()[0], "0");
}

#[tokio::test]
async fn a_change_that_was_put_back_is_let_go_first() {
    let f = fixture();
    let cleanup_change = change(&f).await;
    f.exec.undo_change(cleanup_change).await.unwrap();
    f.undo.setting.store(false, SeqCst);
    for _ in 0..MAX_HISTORY + 5 {
        f.exec.submit(call("audio.set_volume"), false).await;
    }
    // Volume steps here have file snapshots, so none is dead; the put-back
    // cleanup is the one that goes.
    let state = f.exec.history_with_state();
    assert_eq!(state.len(), MAX_HISTORY + 5, "nothing undoable was dropped");
    assert!(state.iter().all(|(_, undoable)| *undoable));
}
