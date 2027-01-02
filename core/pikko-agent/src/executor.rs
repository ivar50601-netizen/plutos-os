//! The one place actions run: policy, approval, snapshot, apply, history.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use uuid::Uuid;

use async_trait::async_trait;

use crate::computer::pap::undo::{CANT_UNDO_THIS, Cover, ScreenChanges, ScreenStep};
use crate::events::EventHub;
use crate::ipc::{ChangeKind, ChangeWhat, Response, Settled};
use crate::journal::{RUN, RunCtx, current_run};
use crate::tier::{Policy, PolicyError, Tier, stricter};
use crate::tool::{ActionPlan, Outcome, Registry, ToolCall, ToolContext};
use crate::tools::storage::STAGING_KEEP_DAYS;
use crate::undo::{Snapshot, SnapshotKind, TASK_ACTION, UndoError, UndoStore};

/// The most a settled approval's `result` may weigh on the wire; bigger ones
/// are dropped whole rather than cut mid-JSON.
const RESULT_LIMIT: usize = 4096;

pub(crate) const UNKNOWN_TOOL: &str = "I don't know how to do that.";

#[derive(Debug, Clone)]
pub enum Submit {
    /// Ran straight away. `change_id` is set when the change can be put back.
    Done {
        outcome: Outcome,
        change_id: Option<Uuid>,
    },
    NeedsApproval {
        id: Uuid,
        plan: ActionPlan,
    },
    Refused(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error("That request isn't waiting any more, so nothing was changed.")]
    UnknownApproval,
    #[error("That request ran out of time, so nothing was changed. Please ask again.")]
    Expired,
    #[error("I couldn't save a way to undo this first, so nothing was changed.")]
    UndoUnavailable(String),
    #[error("That action isn't allowed any more, so nothing was changed.")]
    NotAllowed,
    #[error("{0}")]
    Tool(String),
    #[error("There's nothing to put back.")]
    NothingToUndo,
    #[error("I couldn't put that back: {0}")]
    UndoFailed(String),
    #[error("That was already put back.")]
    AlreadyUndone,
    #[error("That change can't be put back any more.")]
    UnknownChange,
    #[error("I'm already putting that back.")]
    UndoInProgress,
    #[error(
        "That change can't be put back on its own, because newer system changes were made after it. Put those back first."
    )]
    NewerSystemChanges,
    /// Putting it back would replace changes made after the task (by the
    /// person or another app): a question, answered with approve (`id`).
    #[error("{question}")]
    UndoNeedsYes { id: Uuid, question: String },
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub at: SystemTime,
    pub summary: String,
    pub snapshot: Option<Snapshot>,
    /// Names this change, so Undo can target it. Every recorded change has one;
    /// entries rebuilt from disk get a fresh one at load.
    pub change_id: Uuid,
    pub kind: ChangeKind,
    /// The run (a standing job's run, or an ask) that made this change, when
    /// it was made for one. Every change made for a run carries it.
    pub run: Option<Uuid>,
    /// Who asked, when it was a phone (its name). `None` for the person at the computer.
    pub by: Option<String>,
    /// A step on screen (Task 17a): what puts it back when its app can't
    /// (the task's file copy).
    pub fallback: Option<Snapshot>,
    /// What it was, when more is known than `kind` says (`Screen` for a
    /// step the agent took on screen).
    pub what: Option<ChangeWhat>,
}

impl HistoryEntry {
    /// The change id a client may use to put this back, if it can be.
    pub fn undo_id(&self) -> Option<Uuid> {
        self.snapshot.as_ref().map(|_| self.change_id)
    }
}

/// How long a change that runs without asking waits to read the previous value.
const SETTING_READ_TIMEOUT: Duration = Duration::from_secs(1);

/// Settings that just change a value which can be read back first. Only these
/// get a restore point before a change that runs without asking.
fn is_simple_setting(action: &str) -> bool {
    action.starts_with("display.") || action.starts_with("audio.")
}

/// How many files a task copy would put back were changed after the task.
async fn changed_since(copy: &Snapshot) -> usize {
    let copy = copy.clone();
    // A check that couldn't run counts as a change: a question, never a
    // silent overwrite.
    tokio::task::spawn_blocking(move || crate::undo::task_changed_since(&copy))
        .await
        .unwrap_or(1)
}

/// True while a system restore point is being restored.
fn system_restore_running(history: &[HistoryEntry], restoring: &HashSet<String>) -> bool {
    history
        .iter()
        .filter_map(|h| h.snapshot.as_ref())
        .any(|s| matches!(s.kind, SnapshotKind::System) && restoring.contains(&s.id))
}

/// True when `snap` is a remembered setting and a restore point of the same
/// setting is being restored right now.
fn same_setting_restoring(
    history: &[HistoryEntry],
    restoring: &HashSet<String>,
    snap: &Snapshot,
) -> bool {
    let SnapshotKind::Setting { key, .. } = &snap.kind else {
        return false;
    };
    history.iter().filter_map(|h| h.snapshot.as_ref()).any(|s| {
        restoring.contains(&s.id)
            && matches!(&s.kind, SnapshotKind::Setting { key: k, .. } if k == key)
    })
}

/// What a change touched: its restore point says so when there is one;
/// otherwise the action does (files moved by cleanup, settings, or else the system).
fn change_kind(action: &str, snapshot: Option<&Snapshot>) -> ChangeKind {
    match snapshot.map(|s| &s.kind) {
        Some(
            SnapshotKind::Files { .. }
            | SnapshotKind::Created { .. }
            | SnapshotKind::Journal { .. }
            | SnapshotKind::MadeApp { .. }
            | SnapshotKind::AppToken { .. }
            | SnapshotKind::TaskFiles { .. },
        ) => ChangeKind::Files,
        Some(SnapshotKind::Setting { .. }) => ChangeKind::Setting,
        Some(SnapshotKind::System | SnapshotKind::SourceApp { .. }) => ChangeKind::System,
        None if action == "storage.delete" => ChangeKind::Files,
        None if action.starts_with("display.") || action.starts_with("audio.") => {
            ChangeKind::Setting
        }
        None => ChangeKind::System,
    }
}

/// A restore point claimed in `restoring`. The claim goes when this value
/// does, even if the undo that made it is dropped half way (a client hanging
/// up, a timeout, a `select!`), so nothing is ever left blocked.
struct Claim<'a> {
    restoring: &'a Mutex<HashSet<String>>,
    id: String,
}

impl<'a> Claim<'a> {
    /// Call with the `restoring` lock held, as `held`.
    fn take(restoring: &'a Mutex<HashSet<String>>, held: &mut HashSet<String>, id: &str) -> Self {
        held.insert(id.to_string());
        Claim {
            restoring,
            id: id.to_string(),
        }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.restoring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// What is waiting for a yes. Approvals belong to the executor, never to the
/// connection that raised them: an app's `Invoke` on one connection can be
/// answered with `Approve` or `Decline` on another (the shell's).
struct Pending {
    call: ToolCall,
    /// The stricter action this call raised itself to, if any.
    raised: Option<&'static str>,
    plan: ActionPlan,
    /// What exactly the yes is for, when the plan's words can't name it.
    pin: Option<String>,
    created: Instant,
    /// The run this call was proposed for, so the change lands in its review
    /// whenever the person answers.
    run: Option<RunCtx>,
    /// The phone that asked for it, if one did.
    asked_by: Option<String>,
}

/// Runs `fut` as part of `run`, if there is one.
async fn in_run<T>(run: &Option<RunCtx>, fut: impl std::future::Future<Output = T>) -> T {
    match run {
        Some(r) => RUN.scope(r.clone(), fut).await,
        None => fut.await,
    }
}

pub struct Executor {
    /// Shared with the computer service, whose sessions judge by it.
    policy: Arc<Mutex<Policy>>,
    registry: Registry,
    undo: Arc<dyn UndoStore>,
    pending: Mutex<HashMap<Uuid, Pending>>,
    history: Arc<Mutex<Vec<HistoryEntry>>>,
    /// Each running or finished task's file copy (Task 17a), as it is now.
    tasks: Arc<Mutex<HashMap<String, Snapshot>>>,
    /// Shared with the computer sessions' side, which starts a new task
    /// copy once one was put back.
    undone: Arc<Mutex<HashSet<String>>>,
    /// Undos waiting on a yes because files changed after the task: the
    /// question's id, the change it puts back, and when it was asked.
    undo_questions: Mutex<HashMap<Uuid, (Uuid, Instant)>>,
    /// Restore points that can never be used again.
    unrecoverable: Arc<Mutex<HashSet<String>>>,
    /// Restore points being restored right now, so two undos can't pick the same one.
    restoring: Arc<Mutex<HashSet<String>>>,
    ttl: Duration,
    /// The time source for expiry; tests replace it.
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
    /// Where changes made and put back are announced.
    events: Arc<EventHub>,
    /// Where the undo store reaches apps' own undo (Task 17a), if it can.
    app_undo: Option<Arc<crate::undo::AppUndoSlot>>,
    /// Where changes to settings are kept so they survive a restart, and a
    /// lock so two saves never run at once.
    settings_log: Option<(crate::settings_log::SettingsLog, Mutex<()>)>,
}

/// How many changes History keeps in memory before it starts letting go of
/// the ones that no longer matter. agentd runs for weeks and every volume or
/// brightness step is a change.
pub const MAX_HISTORY: usize = 500;
/// The most changes History ever holds, even when they all can still be put
/// back (a restore point on disk can outlive this; it is only unlisted).
pub const HARD_MAX_HISTORY: usize = 5000;

/// The state that says which history entries still matter.
#[derive(Clone)]
struct Keep {
    undone: Arc<Mutex<HashSet<String>>>,
    unrecoverable: Arc<Mutex<HashSet<String>>>,
    restoring: Arc<Mutex<HashSet<String>>>,
    tasks: Arc<Mutex<HashMap<String, Snapshot>>>,
}

impl Keep {
    /// Adds `entry` and, past [`MAX_HISTORY`], drops the oldest entries that
    /// can be let go: ones already put back, ones that can never be put back,
    /// ones with no restore point, and plain setting steps (volume,
    /// brightness). Files that were set aside stay listed, and so does
    /// anything being put back right now. Past [`HARD_MAX_HISTORY`] the
    /// oldest go whatever they are, still never one being put back.
    /// Undo only looks at changes newer than the one it puts back, so
    /// dropping old ones never weakens those checks.
    /// Call with the history lock held, and take the locks here in the same
    /// order as everywhere else: history, undone, unrecoverable, restoring.
    fn push(&self, history: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
        history.push(entry);
        self.trim(history);
    }

    fn trim(&self, history: &mut Vec<HistoryEntry>) {
        if history.len() <= MAX_HISTORY {
            return;
        }
        let undone = self.undone.lock().unwrap();
        let unusable = self.unrecoverable.lock().unwrap();
        let restoring = self.restoring.lock().unwrap();
        let ids = |h: &HistoryEntry| -> Vec<String> {
            [&h.snapshot, &h.fallback]
                .into_iter()
                .flatten()
                .map(|s| s.id.clone())
                .collect()
        };
        let busy = |h: &HistoryEntry| ids(h).iter().any(|id| restoring.contains(id));
        let dead = |h: &HistoryEntry| match &h.snapshot {
            None => true,
            Some(s) => {
                undone.contains(&s.id)
                    || unusable.contains(&s.id)
                    || matches!(s.kind, SnapshotKind::Setting { .. })
            }
        };
        let before = history.len();
        let mut i = 0;
        while history.len() > MAX_HISTORY && i < history.len() {
            if dead(&history[i]) && !busy(&history[i]) {
                history.remove(i);
            } else {
                i += 1;
            }
        }
        let mut i = 0;
        while history.len() > HARD_MAX_HISTORY && i < history.len() {
            if busy(&history[i]) {
                i += 1;
            } else {
                history.remove(i);
            }
        }
        if history.len() == before {
            return;
        }
        // Forget the ids of entries that are gone, so these sets don't grow
        // for as long as agentd runs. A task's file copy keeps its id.
        drop((undone, unusable, restoring));
        let mut live: HashSet<String> = history.iter().flat_map(ids).collect();
        live.extend(self.tasks.lock().unwrap().keys().cloned());
        self.undone.lock().unwrap().retain(|id| live.contains(id));
        self.unrecoverable
            .lock()
            .unwrap()
            .retain(|id| live.contains(id));
    }
}

impl Executor {
    fn keep(&self) -> Keep {
        Keep {
            undone: self.undone.clone(),
            unrecoverable: self.unrecoverable.clone(),
            restoring: self.restoring.clone(),
            tasks: self.tasks.clone(),
        }
    }

    /// The tiers, as `set_tier` keeps them, for the computer service.
    pub fn policy_handle(&self) -> Arc<Mutex<Policy>> {
        self.policy.clone()
    }

    pub fn new(policy: Policy, registry: Registry, undo: Box<dyn UndoStore>) -> Self {
        Executor {
            policy: Arc::new(Mutex::new(policy)),
            registry,
            undo: Arc::from(undo),
            pending: Mutex::new(HashMap::new()),
            history: Arc::new(Mutex::new(Vec::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            undone: Arc::new(Mutex::new(HashSet::new())),
            undo_questions: Mutex::new(HashMap::new()),
            unrecoverable: Arc::new(Mutex::new(HashSet::new())),
            restoring: Arc::new(Mutex::new(HashSet::new())),
            ttl: Duration::from_secs(10 * 60),
            clock: Arc::new(Instant::now),
            events: Arc::new(EventHub::new()),
            app_undo: None,
            settings_log: None,
        }
    }

    /// The slot this executor's undo store sends app tokens through; the
    /// service fills it with the computer service.
    pub fn with_app_undo(mut self, slot: Arc<crate::undo::AppUndoSlot>) -> Self {
        self.app_undo = Some(slot);
        self
    }

    /// Keeps changes to settings (volume, brightness, text size) in `log`, so
    /// History and Undo for them still work after agentd restarts.
    pub fn with_settings_log(mut self, log: crate::settings_log::SettingsLog) -> Self {
        self.settings_log = Some((log, Mutex::new(())));
        self
    }

    /// Brings back the saved setting changes. Returns what to tell the person
    /// when the saved list was damaged (it is kept aside and a new one starts).
    pub fn load_settings_history(&self) -> Option<String> {
        let (log, _) = self.settings_log.as_ref()?;
        let (entries, notice) = log.load();
        self.load_history(entries);
        notice
    }

    /// Writes the setting changes that can still be put back (newest 200).
    /// A failure never stops the change itself; it is logged in plain words.
    fn persist_settings(&self) {
        let Some((log, lock)) = &self.settings_log else {
            return;
        };
        let _one_at_a_time = lock.lock().unwrap();
        let entries: Vec<(String, SystemTime, Snapshot)> = {
            let history = self.history.lock().unwrap();
            let undone = self.undone.lock().unwrap();
            let unusable = self.unrecoverable.lock().unwrap();
            history
                .iter()
                .filter_map(|h| {
                    let s = h.snapshot.as_ref()?;
                    (matches!(s.kind, SnapshotKind::Setting { .. })
                        && !undone.contains(&s.id)
                        && !unusable.contains(&s.id))
                    .then(|| (h.summary.clone(), h.at, s.clone()))
                })
                .collect()
        };
        if log.save(&entries).is_err() {
            eprintln!(
                "I couldn't save the list of setting changes, so Undo for them won't survive a restart."
            );
        }
    }

    pub fn app_undo_slot(&self) -> Option<Arc<crate::undo::AppUndoSlot>> {
        self.app_undo.clone()
    }

    /// Where this executor announces changes. A `Service` publishes its own
    /// events here too (see `Service::new`).
    pub fn events(&self) -> Arc<EventHub> {
        self.events.clone()
    }

    /// True while damaged settings make every action ask first.
    pub fn is_safe_mode(&self) -> bool {
        self.policy.lock().unwrap().is_safe_mode()
    }

    pub fn with_approval_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Replaces the time source used for approval expiry (for tests).
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> Instant + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    fn now(&self) -> Instant {
        (self.clock)()
    }

    fn settled(
        &self,
        id: Uuid,
        how: Settled,
        message: String,
        result: Option<Value>,
        change_id: Option<Uuid>,
    ) {
        self.events.publish(Response::ApprovalSettled {
            id,
            how,
            message,
            result,
            change_id,
        });
        // Whoever else is looking at this question (a phone) can put it away.
        self.events.publish(Response::QuestionClosed { id, how });
    }

    pub fn tool_schemas(&self) -> Vec<Value> {
        self.registry.schemas()
    }

    /// Adds undo history rebuilt from disk after a restart (oldest first).
    pub fn load_history(&self, entries: Vec<(String, std::time::SystemTime, Snapshot)>) {
        let mut history = self.history.lock().unwrap();
        let mut loaded: Vec<HistoryEntry> = entries
            .into_iter()
            .map(|(summary, at, snap)| HistoryEntry {
                at,
                summary,
                kind: change_kind("", Some(&snap)),
                snapshot: Some(snap),
                change_id: Uuid::new_v4(),
                run: None,
                by: None,
                fallback: None,
                what: None,
            })
            .collect();
        loaded.append(&mut history);
        loaded.sort_by_key(|h| h.at);
        *history = loaded;
        self.keep().trim(&mut history);
    }

    /// After something was permanently removed, restore points whose files are
    /// gone are marked as unusable.
    fn mark_gone_snapshots(&self) {
        let gone: Vec<String> = self
            .history
            .lock()
            .unwrap()
            .iter()
            .filter_map(|h| h.snapshot.as_ref())
            .filter(|s| crate::undo::files_gone(s))
            .map(|s| s.id.clone())
            .collect();
        self.unrecoverable.lock().unwrap().extend(gone);
    }

    /// Approvals still waiting for an answer (expired ones don't count).
    pub fn pending_count(&self) -> usize {
        self.purge_expired();
        self.pending.lock().unwrap().len()
    }

    /// Drops approvals that ran out of time and tells subscribers. The daemon
    /// calls this on a timer so an app learns even when nothing else happens.
    pub fn sweep_expired(&self) {
        self.purge_expired();
    }

    fn purge_expired(&self) {
        let (ttl, now) = (self.ttl, self.now());
        // Undo questions nobody answered in time are dropped too.
        self.undo_questions
            .lock()
            .unwrap()
            .retain(|_, (_, asked)| now.saturating_duration_since(*asked) <= ttl);
        let gone: Vec<Uuid> = {
            let mut pending = self.pending.lock().unwrap();
            let ids: Vec<Uuid> = pending
                .iter()
                .filter(|(_, p)| now.saturating_duration_since(p.created) > ttl)
                .map(|(id, _)| *id)
                .collect();
            for id in &ids {
                pending.remove(id);
            }
            ids
        };
        for id in gone {
            self.settled(
                id,
                Settled::Expired,
                ExecError::Expired.to_string(),
                None,
                None,
            );
        }
    }

    /// True when a tool with this name is registered.
    /// The tool call waiting for a yes under this id, if it is still waiting.
    pub fn pending_call(&self, id: Uuid) -> Option<ToolCall> {
        self.pending
            .lock()
            .unwrap()
            .get(&id)
            .map(|p| p.call.clone())
    }

    /// Every approval waiting, oldest first, as the person is asked them.
    pub fn pending_questions(&self) -> Vec<crate::ipc::PendingQuestion> {
        self.purge_expired();
        let pending = self.pending.lock().unwrap();
        let mut all: Vec<_> = pending.iter().collect();
        all.sort_by_key(|(_, p)| p.created);
        all.into_iter()
            .map(|(id, p)| crate::ipc::PendingQuestion {
                id: *id,
                summary: p.plan.summary.clone(),
                details: p.plan.details.clone(),
                approve_label: p.plan.approve_label.clone(),
                place: None,
            })
            .collect()
    }

    /// The question waiting under this id, as the person is asked it.
    pub fn pending_question(&self, id: Uuid) -> Option<crate::ipc::PendingQuestion> {
        self.purge_expired();
        self.pending
            .lock()
            .unwrap()
            .get(&id)
            .map(|p| crate::ipc::PendingQuestion {
                id,
                summary: p.plan.summary.clone(),
                details: p.plan.details.clone(),
                approve_label: p.plan.approve_label.clone(),
                place: None,
            })
    }

    pub fn has_tool(&self, tool: &str) -> bool {
        self.registry.get(tool).is_some()
    }

    /// False for a tool that a model isn't offered and can't run.
    pub fn for_model(&self, tool: &str) -> bool {
        self.registry.get(tool).is_none_or(|t| t.for_model())
    }

    pub fn reads_untrusted(&self, tool: &str) -> bool {
        self.registry
            .get(tool)
            .map(|t| t.reads_untrusted())
            .unwrap_or(false)
    }

    pub fn tiers(&self) -> Vec<(String, Tier)> {
        self.policy.lock().unwrap().listing()
    }

    pub fn set_tier(&self, action: &str, tier: Tier) -> Result<String, PolicyError> {
        let names = self.registry.actions();
        let actions: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut p = self.policy.lock().unwrap();
        p.set_known(action, tier, &actions)?;
        Ok(p.to_toml())
    }

    pub fn clear_safe_mode(&self) -> String {
        let mut p = self.policy.lock().unwrap();
        p.clear_safe_mode();
        p.to_toml()
    }

    pub async fn submit(&self, call: ToolCall, tainted: bool) -> Submit {
        self.submit_with(call, tainted, &ToolContext::default())
            .await
    }

    /// Like [`submit`](Self::submit), telling the tool what it may need to know
    /// about this call (see [`ToolContext`]).
    pub async fn submit_with(&self, call: ToolCall, tainted: bool, ctx: &ToolContext) -> Submit {
        self.purge_expired();
        let Some(tool) = self.registry.get(&call.tool) else {
            return Submit::Refused(UNKNOWN_TOOL.into());
        };
        let raised = tool.raise_action(&call.args, ctx);
        let mut tier = {
            let policy = self.policy.lock().unwrap();
            let base = policy.tier_for(tool.action());
            raised.map_or(base, |r| stricter(base, policy.tier_for(r)))
        };
        let policy_tier = tier;
        // A run with a grant (agent mode): inside the grant, a change the
        // journal can put back runs without asking, because the review is the
        // answer. Everything else falls through to the asks below.
        let granted = crate::grant::active();
        let mut grant_facts = None;
        if let Some(active) = &granted {
            let raised_action = raised.unwrap_or(tool.action());
            let place = match tool.grant_paths(&call.args) {
                Some(paths) => active.place_of_all(&paths),
                None => crate::grant::Place::Outside,
            };
            let facts = crate::grant::CallFacts {
                // A call that raised itself (to `files.startup`, `online.send`)
                // is judged as the stricter action, inside a grant too.
                action: raised_action,
                tier: policy_tier,
                read_only: tool.read_only(),
                irreversible: tool.irreversible(),
                journaled: crate::undo::is_journal_action(tool.action())
                    && self.undo.can_undo(tool.action()),
                in_grant: place == crate::grant::Place::Inside,
                app_allowed: active.allows_tool(&call.tool),
                safe_mode: self.is_safe_mode(),
                tainted,
                never_target: place == crate::grant::Place::Never
                    || crate::grant::never_action(raised_action),
            };
            if let crate::grant::Decision::Refuse(m) = crate::grant::run_or_ask(&facts) {
                return Submit::Refused(m.into());
            }
            grant_facts = Some(facts);
        }
        match tier {
            Tier::UserOnly => {
                return Submit::Refused("That's something only you can do, so I won't.".into());
            }
            Tier::Off => {
                return Submit::Refused("That's turned off in your settings.".into());
            }
            // Anything proposed after reading untrusted content needs a yes.
            Tier::JustDoesIt if tainted => tier = Tier::AsksFirst,
            _ => {}
        }
        let run = current_run();
        let (plan, pin) = match tool.plan_pinned(&call.args).await {
            Ok(p) => p,
            Err(e) => return Submit::Refused(e.to_string()),
        };
        // A read-only tool changes nothing: no yes, no snapshot, no change record.
        if tool.read_only() {
            return match in_run(&run, tool.apply_pinned(&plan, &call.args, pin.as_deref())).await {
                Ok(outcome) => Submit::Done {
                    outcome,
                    change_id: None,
                },
                Err(e) => Submit::Refused(e.to_string()),
            };
        }
        if grant_facts
            .as_ref()
            .is_some_and(|f| crate::grant::run_or_ask(f) == crate::grant::Decision::Run)
        {
            let pending = Pending {
                call,
                raised,
                plan,
                pin,
                created: self.now(),
                run,
                asked_by: crate::asker::current(),
            };
            return match self.run_approved(pending).await {
                Ok((outcome, change_id)) => Submit::Done { outcome, change_id },
                Err(e) => Submit::Refused(e.to_string()),
            };
        }
        // Whatever the policy says, a change that needs an undo path is never silent.
        if tier == Tier::JustDoesIt && (plan.needs_undo || tool.irreversible()) {
            tier = Tier::AsksFirst;
        }
        if tier == Tier::JustDoesIt {
            // A simple setting remembers its previous value first when it can,
            // so it can be put back. If that can't be read the change still
            // happens, just without an undo.
            let snapshot = if is_simple_setting(tool.action()) && self.undo.can_undo(tool.action())
            {
                // Only a short wait: a quick change is never held up for long.
                tokio::time::timeout(SETTING_READ_TIMEOUT, self.undo.before(&plan))
                    .await
                    .ok()
                    .and_then(Result::ok)
            } else {
                None
            };
            return match in_run(&run, tool.apply_pinned(&plan, &call.args, pin.as_deref())).await {
                Ok(Outcome::Refused { message }) => Submit::Done {
                    outcome: Outcome::Refused { message },
                    change_id: None,
                },
                Ok(outcome) if tool.changes_nothing(&plan) => Submit::Done {
                    outcome,
                    change_id: None,
                },
                Ok(outcome) => {
                    let snapshot = self.snapshot_after(&plan, &outcome, snapshot).await;
                    let change_id = self.record(&plan, snapshot, &run);
                    Submit::Done { outcome, change_id }
                }
                Err(e) => Submit::Refused(e.to_string()),
            };
        }
        if !tool.irreversible() && !tool.own_undo() && !self.undo.can_undo(tool.action()) {
            return Submit::Refused(
                "I can't do that because it can't be undone on this computer, and I only make changes you can take back."
                    .into(),
            );
        }
        let id = Uuid::new_v4();
        self.pending.lock().unwrap().insert(
            id,
            Pending {
                call,
                raised,
                plan: plan.clone(),
                pin,
                created: self.now(),
                run,
                asked_by: crate::asker::current(),
            },
        );
        // Only the short sentence: the details can name files, and events
        // never carry those (`QuestionDetails` asks for them).
        self.events.publish(Response::Question {
            id,
            summary: plan.summary.clone(),
            approve_label: plan.approve_label.clone(),
            place: None,
            expires_in_secs: self.ttl.as_secs(),
        });
        Submit::NeedsApproval { id, plan }
    }

    /// Runs an approved request. Returns what happened and, when the change can
    /// be put back, its change id. How it ended is also published to
    /// subscribers (never for an id that isn't waiting).
    pub async fn approve(&self, id: Uuid) -> Result<(Outcome, Option<Uuid>), ExecError> {
        // Remove first so a second approve can never run it again.
        let pending = self
            .pending
            .lock()
            .unwrap()
            .remove(&id)
            .ok_or(ExecError::UnknownApproval)?;
        let res = if self.now().saturating_duration_since(pending.created) > self.ttl {
            Err(ExecError::Expired)
        } else {
            // Whoever approves is who it is recorded under; with no remote
            // approver it stays with whoever asked.
            let who = crate::asker::current().or_else(|| pending.asked_by.clone());
            crate::asker::scope(who, self.run_approved(pending)).await
        };
        match &res {
            Ok((Outcome::Done { message, result }, change_id)) => {
                let result = result
                    .clone()
                    .filter(|v| serde_json::to_vec(v).is_ok_and(|b| b.len() <= RESULT_LIMIT));
                self.settled(id, Settled::Approved, message.clone(), result, *change_id);
            }
            Ok((Outcome::Refused { message }, change_id)) => {
                self.settled(id, Settled::Failed, message.clone(), None, *change_id)
            }
            Err(ExecError::Expired) => self.settled(
                id,
                Settled::Expired,
                ExecError::Expired.to_string(),
                None,
                None,
            ),
            Err(e) => self.settled(id, Settled::Failed, e.to_string(), None, None),
        }
        res
    }

    async fn run_approved(&self, pending: Pending) -> Result<(Outcome, Option<Uuid>), ExecError> {
        let tool = self
            .registry
            .get(&pending.call.tool)
            .ok_or(ExecError::UnknownApproval)?;
        let tier = {
            let policy = self.policy.lock().unwrap();
            let base = policy.tier_for(tool.action());
            pending
                .raised
                .map_or(base, |r| stricter(base, policy.tier_for(r)))
        };
        if matches!(tier, Tier::Off | Tier::UserOnly) {
            return Err(ExecError::NotAllowed);
        }
        if tool.irreversible() || tool.own_undo() {
            // No undo exists for this one; its summary already said so. Or it
            // has one of its own.
            let outcome = in_run(
                &pending.run,
                tool.apply_pinned(&pending.plan, &pending.call.args, pending.pin.as_deref()),
            )
            .await
            .map_err(|e| ExecError::Tool(e.to_string()))?;
            // Nothing was changed, so there is no change to list.
            if matches!(outcome, Outcome::Refused { .. }) {
                return Ok((outcome, None));
            }
            let change_id = self.record(&pending.plan, None, &pending.run);
            self.mark_gone_snapshots();
            return Ok((outcome, change_id));
        }
        let snapshot = self.undo.before(&pending.plan).await.map_err(|e| match e {
            crate::undo::UndoError::PartiallyChanged(m) => ExecError::Tool(m),
            other => ExecError::UndoUnavailable(other.to_string()),
        })?;
        match in_run(
            &pending.run,
            tool.apply_pinned(&pending.plan, &pending.call.args, pending.pin.as_deref()),
        )
        .await
        {
            Ok(Outcome::Refused { message }) if matches!(snapshot.kind, SnapshotKind::System) => {
                // A system snapshot rolls back everything since it was taken, so it
                // is never applied on its own. Keep it for the user to decide.
                let change_id = self.record(&pending.plan, Some(snapshot), &pending.run);
                Ok((
                    Outcome::Refused {
                        message: format!(
                            "{message} This was only partly done. Running `pikko undo` can put things back the way they were."
                        ),
                    },
                    change_id,
                ))
            }
            Ok(Outcome::Refused { message }) => {
                // The tool changed its mind: nothing happened, so undo the snapshot work.
                match self.undo.restore(&snapshot).await {
                    Ok(()) => Ok((Outcome::Refused { message }, None)),
                    Err(r) => Err(ExecError::Tool(format!(
                        "{message} I also couldn't put things back the way they were: {r}"
                    ))),
                }
            }
            Ok(outcome) if tool.changes_nothing(&pending.plan) => Ok((outcome, None)),
            Ok(outcome) => {
                let snapshot = self
                    .snapshot_after(&pending.plan, &outcome, Some(snapshot))
                    .await;
                let change_id = self.record(&pending.plan, snapshot, &pending.run);
                Ok((outcome, change_id))
            }
            Err(e) => {
                // Put things back as they were; the change didn't finish.
                match self.undo.restore(&snapshot).await {
                    Ok(()) => Err(ExecError::Tool(e.to_string())),
                    Err(r) => Err(ExecError::Tool(format!(
                        "{e} I also couldn't put things back the way they were: {r}"
                    ))),
                }
            }
        }
    }

    /// Declines every approval a job is waiting on (all jobs when `job` is
    /// `None`, else that job's) and returns how many. Questions the person
    /// asked themselves stay.
    pub fn decline_job_approvals(&self, job: Option<Uuid>) -> usize {
        let ids: Vec<Uuid> = {
            let mut pending = self.pending.lock().unwrap();
            let ids: Vec<Uuid> = pending
                .iter()
                .filter(|(_, p)| {
                    p.run
                        .as_ref()
                        .and_then(|r| r.job)
                        .is_some_and(|j| job.is_none_or(|want| want == j))
                })
                .map(|(id, _)| *id)
                .collect();
            for id in &ids {
                pending.remove(id);
            }
            ids
        };
        for id in &ids {
            self.settled(
                *id,
                Settled::Declined,
                "You stopped the job, so nothing was changed.".into(),
                None,
                None,
            );
        }
        ids.len()
    }

    /// Says no to a waiting request. False when nothing was waiting under
    /// `id` (never was, or already answered).
    pub async fn decline(&self, id: Uuid) -> bool {
        let was_waiting = self.pending.lock().unwrap().remove(&id).is_some();
        if was_waiting {
            self.settled(
                id,
                Settled::Declined,
                "You said no, so nothing was changed.".into(),
                None,
                None,
            );
        }
        was_waiting
    }

    pub async fn undo_last(&self) -> Result<String, ExecError> {
        // Choose and claim the entry under the locks, so a second undo that
        // arrives meanwhile moves on to the next one.
        let (change_id, summary, snapshot, fallback, claim) = {
            let history = self.history.lock().unwrap();
            let undone = self.undone.lock().unwrap();
            let unusable = self.unrecoverable.lock().unwrap();
            let mut restoring = self.restoring.lock().unwrap();
            // A system rollback changes everything after it, so nothing else is
            // chosen while one runs (and snapper never runs twice at once).
            if system_restore_running(&history, &restoring) {
                return Err(ExecError::UndoInProgress);
            }
            let (change_id, summary, snapshot, fallback) = history
                .iter()
                .rev()
                .find_map(|h| {
                    h.snapshot
                        .as_ref()
                        .filter(|s| {
                            !undone.contains(&s.id)
                                && !unusable.contains(&s.id)
                                && !restoring.contains(&s.id)
                        })
                        .map(|s| {
                            (
                                h.change_id,
                                h.summary.clone(),
                                s.clone(),
                                h.fallback.clone(),
                            )
                        })
                })
                .ok_or(ExecError::NothingToUndo)?;
            // Never reach past a restore in progress to an older value of the
            // same setting.
            if same_setting_restoring(&history, &restoring, &snapshot) {
                return Err(ExecError::UndoInProgress);
            }
            let claim = Claim::take(&self.restoring, &mut restoring, &snapshot.id);
            (change_id, summary, snapshot, fallback, claim)
        };
        self.restore_claimed(change_id, summary, snapshot, fallback, claim, false)
            .await
    }

    /// Puts back exactly the change with this id, never another one. An id
    /// that is unknown, already put back, or can't be used any more is refused
    /// in plain words and nothing is changed.
    pub async fn undo_change(&self, change_id: Uuid) -> Result<String, ExecError> {
        self.undo_change_with(change_id, false).await
    }

    /// The person said yes to an undo's question (`id`, from
    /// [`ExecError::UndoNeedsYes`]): it is put back now, over the later
    /// changes. `None` when `id` is no undo question.
    pub async fn approve_undo(&self, id: Uuid) -> Option<Result<String, ExecError>> {
        let (change_id, asked) = self.undo_questions.lock().unwrap().remove(&id)?;
        if self.now().saturating_duration_since(asked) > self.ttl {
            return Some(Err(ExecError::Expired));
        }
        Some(self.undo_change_with(change_id, true).await)
    }

    /// The person said no to an undo's question. False when `id` is no
    /// undo question.
    pub fn decline_undo(&self, id: Uuid) -> bool {
        self.undo_questions.lock().unwrap().remove(&id).is_some()
    }

    async fn undo_change_with(&self, change_id: Uuid, anyway: bool) -> Result<String, ExecError> {
        let (summary, snapshot, fallback, claim) = {
            let history = self.history.lock().unwrap();
            let undone = self.undone.lock().unwrap();
            let unusable = self.unrecoverable.lock().unwrap();
            let mut restoring = self.restoring.lock().unwrap();
            let pos = history
                .iter()
                .position(|h| h.change_id == change_id)
                .ok_or(ExecError::UnknownChange)?;
            let entry = &history[pos];
            let snapshot = entry.snapshot.as_ref().ok_or(ExecError::UnknownChange)?;
            if undone.contains(&snapshot.id) {
                return Err(ExecError::AlreadyUndone);
            }
            if restoring.contains(&snapshot.id) {
                return Err(ExecError::UndoInProgress);
            }
            if unusable.contains(&snapshot.id) {
                return Err(ExecError::UnknownChange);
            }
            // A system restore point rolls back everything made after it, so an
            // older one is only used once the newer system changes are put back.
            if matches!(snapshot.kind, SnapshotKind::System)
                && system_restore_running(&history, &restoring)
            {
                return Err(ExecError::UndoInProgress);
            }
            // One setting is only ever restored once at a time.
            if same_setting_restoring(&history, &restoring, snapshot) {
                return Err(ExecError::UndoInProgress);
            }
            if matches!(snapshot.kind, SnapshotKind::System) {
                let newer = history[pos + 1..]
                    .iter()
                    .filter_map(|h| h.snapshot.as_ref())
                    .any(|s| {
                        matches!(s.kind, SnapshotKind::System)
                            && !undone.contains(&s.id)
                            && !unusable.contains(&s.id)
                    });
                if newer {
                    return Err(ExecError::NewerSystemChanges);
                }
            }
            let claim = Claim::take(&self.restoring, &mut restoring, &snapshot.id);
            (
                entry.summary.clone(),
                snapshot.clone(),
                entry.fallback.clone(),
                claim,
            )
        };
        self.restore_claimed(change_id, summary, snapshot, fallback, claim, anyway)
            .await
    }

    /// The question an undo asks before putting a task's files back over
    /// `n` that changed after the task.
    fn ask_undo(&self, change_id: Uuid, summary: &str, n: usize, first: Option<&str>) -> ExecError {
        self.purge_expired();
        let id = Uuid::new_v4();
        self.undo_questions
            .lock()
            .unwrap()
            .insert(id, (change_id, self.now()));
        // Who changed them isn't known (the person, another app, or an
        // agent step with no copy): only that they changed after it.
        let files = if n == 1 {
            "1 of those files".to_string()
        } else {
            format!("{n} of those files")
        };
        let app = first.map_or(String::new(), |why| {
            format!("The app couldn't take it back itself ({why}). ")
        });
        ExecError::UndoNeedsYes {
            id,
            question: format!(
                "{app}To put back \"{summary}\" I'd put every file the task changed back as it was before the task began, but {files} changed since the agent's step. Those later changes would go to the safe folder, kept for {STAGING_KEEP_DAYS} days. Put it back anyway?"
            ),
        }
    }

    /// When an app couldn't take its change back (`first` says why), puts
    /// back the task's file copy `fb` instead. Never says it worked when
    /// it didn't.
    async fn restore_fallback(&self, first: &UndoError, fb: &Snapshot) -> Result<(), UndoError> {
        let first = first.to_string();
        let first = first.trim_end_matches('.');
        let claim = {
            let undone = self.undone.lock().unwrap();
            let unusable = self.unrecoverable.lock().unwrap();
            let mut restoring = self.restoring.lock().unwrap();
            let busy = if undone.contains(&fb.id) {
                Some("the files from before the task were already put back")
            } else if unusable.contains(&fb.id) {
                Some("the copy of the files from before the task can't be used any more")
            } else if restoring.contains(&fb.id) {
                Some("I'm already putting the files from before the task back")
            } else {
                None
            };
            if let Some(why) = busy {
                return Err(UndoError::Failed(format!("{first}, and {why}.")));
            }
            Claim::take(&self.restoring, &mut restoring, &fb.id)
        };
        let r = self.undo.restore(fb).await;
        if let Err(UndoError::Unrecoverable(_)) = &r {
            self.unrecoverable.lock().unwrap().insert(fb.id.clone());
        }
        drop(claim);
        r.map_err(|e| {
            UndoError::Failed(format!(
                "{first}. I also couldn't put the files back as they were before the task: {e}"
            ))
        })
    }

    /// Restores a restore point already claimed in `restoring`, records how it
    /// went, then lets go of the claim (also if this is dropped half way).
    async fn restore_claimed(
        &self,
        change_id: Uuid,
        summary: String,
        snapshot: Snapshot,
        fallback: Option<Snapshot>,
        claim: Claim<'_>,
        anyway: bool,
    ) -> Result<String, ExecError> {
        // A task's file copy puts back the whole task: never over later
        // changes without a yes.
        if !anyway && matches!(snapshot.kind, SnapshotKind::TaskFiles { .. }) {
            let n = changed_since(&snapshot).await;
            if n > 0 {
                drop(claim);
                return Err(self.ask_undo(change_id, &summary, n, None));
            }
        }
        let mut result = self.undo.restore(&snapshot).await;
        let mut message = format!("Put back: {summary}");
        // An app that can't take its change back (closed, restarted, or it
        // said no): the task's file copy instead (Task 17a). Not when it
        // wasn't asked yet ("not now": a screen session is running).
        let mut task_copy: Option<String> = None;
        if let (Err(first), Some(fb), SnapshotKind::AppToken { .. }) =
            (&result, &fallback, &snapshot.kind)
            && !matches!(first, UndoError::NotNow(_))
        {
            let why = first.to_string();
            let why = why.trim_end_matches('.');
            if !anyway {
                let n = changed_since(fb).await;
                if n > 0 {
                    drop(claim);
                    return Err(self.ask_undo(change_id, &summary, n, Some(why)));
                }
            }
            result = self.restore_fallback(first, fb).await;
            if result.is_ok() {
                task_copy = Some(fb.id.clone());
                message = format!(
                    "Put back: {summary}. The app couldn't take it back itself ({why}), so I put every file the task changed back as it was before the task began: the task's other steps are undone too. Anything I replaced is in the safe folder for {STAGING_KEEP_DAYS} days."
                );
            }
        }
        if result.is_ok() && matches!(snapshot.kind, SnapshotKind::TaskFiles { .. }) {
            task_copy = Some(snapshot.id.clone());
            message = format!(
                "Put back: {summary}. I put every file the task changed back as it was before the task began: the task's other steps are undone too. Anything I replaced is in the safe folder for {STAGING_KEEP_DAYS} days."
            );
        }
        // Record the outcome before letting go of the claim.
        let outcome = match result {
            Ok(()) => {
                // Each change put back by this, announced once it is recorded.
                let mut put_back = Vec::new();
                {
                    let history = self.history.lock().unwrap();
                    let mut undone = self.undone.lock().unwrap();
                    undone.insert(snapshot.id.clone());
                    let pos = history
                        .iter()
                        .position(|h| h.snapshot.as_ref().is_some_and(|s| s.id == snapshot.id));
                    if let Some(pos) = pos {
                        put_back.push((history[pos].change_id, message.clone()));
                    }
                    // A task's file copy puts back every step of the task:
                    // those it was the undo of, and those whose app token
                    // it was the fallback for (their files are reverted).
                    if let Some(copy) = &task_copy {
                        undone.insert(copy.clone());
                        for h in history.iter() {
                            let Some(s) = h.snapshot.as_ref() else {
                                continue;
                            };
                            let shares =
                                &s.id == copy || h.fallback.as_ref().is_some_and(|f| &f.id == copy);
                            if !shares || Some(h.change_id) == pos.map(|p| history[p].change_id) {
                                continue;
                            }
                            if undone.insert(s.id.clone()) || &s.id == copy {
                                put_back.push((h.change_id, format!("Put back: {}", h.summary)));
                            }
                        }
                    }
                    // A setting is put back to its value from before this change,
                    // which is also from before every newer change to the same
                    // setting: those are put back too, and are never restored
                    // afterwards to a value in between.
                    if let SnapshotKind::Setting { key, .. } = &snapshot.kind
                        && let Some(pos) = pos
                    {
                        for h in &history[pos + 1..] {
                            let Some(s) = h.snapshot.as_ref() else {
                                continue;
                            };
                            if matches!(&s.kind, SnapshotKind::Setting { key: k, .. } if k == key)
                                && undone.insert(s.id.clone())
                            {
                                put_back.push((h.change_id, format!("Put back: {}", h.summary)));
                            }
                        }
                    }
                }
                if matches!(snapshot.kind, SnapshotKind::Setting { .. }) {
                    self.persist_settings();
                }
                for (change_id, summary) in put_back {
                    self.events.publish(Response::Changed {
                        change_id: Some(change_id),
                        summary,
                    });
                }
                Ok(())
            }
            Err(e) => {
                if matches!(e, crate::undo::UndoError::Unrecoverable(_)) {
                    self.unrecoverable
                        .lock()
                        .unwrap()
                        .insert(snapshot.id.clone());
                }
                Err(ExecError::UndoFailed(e.to_string()))
            }
        };
        drop(claim);
        outcome?;
        Ok(message)
    }

    /// Where computer-control sessions keep their changes (Task 17a): the
    /// task's file copy, taken through this executor's undo store, and the
    /// history `undo_change` puts back from.
    pub fn screen_changes(&self) -> Arc<dyn ScreenChanges> {
        Arc::new(ExecutorScreen {
            undo: self.undo.clone(),
            history: self.history.clone(),
            tasks: self.tasks.clone(),
            undone: self.undone.clone(),
            keep: self.keep(),
            events: self.events.clone(),
        })
    }

    pub fn history(&self) -> Vec<HistoryEntry> {
        self.history.lock().unwrap().clone()
    }

    /// The history, each entry with whether it can still be put back.
    pub fn history_with_state(&self) -> Vec<(HistoryEntry, bool)> {
        let history = self.history.lock().unwrap();
        let undone = self.undone.lock().unwrap();
        let unusable = self.unrecoverable.lock().unwrap();
        history
            .iter()
            .map(|h| {
                let undoable = h
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| !undone.contains(&s.id) && !unusable.contains(&s.id));
                (h.clone(), undoable)
            })
            .collect()
    }

    /// Adds a change to the history. Returns its change id when it can be put back.
    /// The restore point to keep once a change has run. A change that made
    /// new files gets one naming them; a placeholder that names nothing is dropped.
    async fn snapshot_after(
        &self,
        plan: &ActionPlan,
        outcome: &Outcome,
        before: Option<Snapshot>,
    ) -> Option<Snapshot> {
        if before.is_none() && !self.undo.can_undo(&plan.action) {
            return None;
        }
        if let Some(s) = self.undo.after(plan, outcome).await {
            return Some(s);
        }
        before.filter(|s| match &s.kind {
            SnapshotKind::Created { created } => !created.is_empty(),
            SnapshotKind::Journal { entries, .. } => !entries.is_empty(),
            _ => true,
        })
    }

    fn record(
        &self,
        plan: &ActionPlan,
        snapshot: Option<Snapshot>,
        run: &Option<RunCtx>,
    ) -> Option<Uuid> {
        // A text size step that found the text already at its limit changed
        // nothing; keeping it would make the next Undo "put back" nothing.
        if plan.action == crate::tools::display::TEXT_ACTION && plan.details.is_empty() {
            return None;
        }
        let from_snapshot = match &snapshot {
            Some(Snapshot {
                kind: SnapshotKind::Journal { run, .. },
                ..
            }) => Some(*run),
            _ => None,
        };
        let run = run.as_ref().map(|r| r.run).or(from_snapshot);
        let entry = HistoryEntry {
            run,
            at: SystemTime::now(),
            summary: plan.summary.clone(),
            kind: change_kind(&plan.action, snapshot.as_ref()),
            snapshot,
            change_id: Uuid::new_v4(),
            by: crate::asker::current(),
            fallback: None,
            what: None,
        };
        let undo_id = entry.undo_id();
        let summary = entry.summary.clone();
        let is_setting = matches!(
            entry.snapshot.as_ref().map(|s| &s.kind),
            Some(SnapshotKind::Setting { .. })
        );
        self.keep().push(&mut self.history.lock().unwrap(), entry);
        if is_setting {
            self.persist_settings();
        }
        // The summary is the plan's short fixed sentence, never its details
        // (which can hold file names).
        self.events.publish(Response::Changed {
            change_id: undo_id,
            summary,
        });
        undo_id
    }
}

/// The executor's side of a computer-control session (Task 17a).
struct ExecutorScreen {
    undo: Arc<dyn UndoStore>,
    history: Arc<Mutex<Vec<HistoryEntry>>>,
    tasks: Arc<Mutex<HashMap<String, Snapshot>>>,
    undone: Arc<Mutex<HashSet<String>>>,
    keep: Keep,
    events: Arc<EventHub>,
}

impl ExecutorScreen {
    /// Keeps `now` as the task copy, in the list and in every history
    /// entry that puts back from it.
    fn keep_task(&self, now: &Snapshot) {
        self.tasks
            .lock()
            .unwrap()
            .insert(now.id.clone(), now.clone());
        for h in self.history.lock().unwrap().iter_mut() {
            for s in [&mut h.snapshot, &mut h.fallback].into_iter().flatten() {
                if s.id == now.id {
                    *s = now.clone();
                }
            }
        }
    }
}

#[async_trait]
impl ScreenChanges for ExecutorScreen {
    async fn cover(
        &self,
        task: Option<&str>,
        documents: &[String],
        targets: &[String],
        goal: &str,
    ) -> Cover {
        // A copy already put back is never added to: a new one starts.
        let known = task
            .filter(|id| !self.undone.lock().unwrap().contains(*id))
            .and_then(|id| self.tasks.lock().unwrap().get(id).cloned());
        let snap = match known {
            Some(s) => s,
            None => {
                let plan = ActionPlan {
                    action: TASK_ACTION.into(),
                    summary: format!("Files before: {goal}"),
                    details: Vec::new(),
                    needs_undo: true,
                    approve_label: None,
                };
                match self.undo.before(&plan).await {
                    Ok(s) => s,
                    Err(e) => {
                        return Cover {
                            task: None,
                            limited: (!documents.is_empty() || !targets.is_empty())
                                .then(|| e.to_string()),
                        };
                    }
                }
            }
        };
        let (now, why) = self.undo.extend(&snap, documents, targets).await;
        self.keep_task(&now);
        Cover {
            task: Some(now.id),
            limited: why.map(|e| e.to_string()),
        }
    }

    async fn record(&self, step: ScreenStep) -> Option<Uuid> {
        // The copy is its undo only when every file it may change is in
        // it; otherwise it has its token, or no undo at all.
        let copy = step
            .task
            .as_ref()
            .filter(|_| step.covered)
            .and_then(|id| self.tasks.lock().unwrap().get(id).cloned());
        // How its files are right after it, for undo to tell later changes.
        let copy = match copy {
            Some(mut c) => {
                let files = step.files.clone();
                match tokio::task::spawn_blocking(move || {
                    crate::undo::note_task_step(&mut c, &files);
                    c
                })
                .await
                {
                    Ok(c) => {
                        self.keep_task(&c);
                        Some(c)
                    }
                    Err(_) => None,
                }
            }
            None => None,
        };
        let (snapshot, fallback) = match step.token {
            Some(t) => (
                Some(Snapshot {
                    id: Uuid::new_v4().simple().to_string(),
                    label: format!("Before: {}", step.label),
                    created: SystemTime::now(),
                    kind: SnapshotKind::AppToken {
                        app: t.app,
                        namespace: t.namespace,
                        window_key: t.window_key,
                        tab: t.tab,
                        token: t.token,
                        label: step.label.clone(),
                    },
                }),
                copy,
            ),
            None => (copy, None),
        };
        // One that can't be put back says so where the person looks.
        let summary = match &snapshot {
            Some(_) => step.label,
            None => format!("{}. {CANT_UNDO_THIS}", step.label),
        };
        let entry = HistoryEntry {
            at: SystemTime::now(),
            summary,
            kind: ChangeKind::Files,
            snapshot,
            change_id: step.change_id,
            run: current_run().map(|r| r.run),
            by: crate::asker::current(),
            fallback,
            what: Some(ChangeWhat::Screen),
        };
        let undo_id = entry.undo_id();
        self.keep.push(&mut self.history.lock().unwrap(), entry);
        // Events never carry file names: the app's words alone.
        self.events.publish(Response::Changed {
            change_id: undo_id,
            summary: step.app_label,
        });
        undo_id
    }
}
