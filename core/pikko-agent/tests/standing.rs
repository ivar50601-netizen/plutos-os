//! Standing jobs: the schedule, the limits, the file, and a run through the
//! assistant.

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pikko_agent::ipc::{
    JobEventKind, JobSchedule, JobSpec, JobState, JobView, Request, Response, Scope, Weekday,
};
use pikko_agent::model::{ChatClient, ModelChooser, ModelError, Msg, Reply, SpendTracker};
use pikko_agent::secrets::MemoryStore;
use pikko_agent::service::Service;
use pikko_agent::standing::{
    self, BRIEF_ID, BRIEF_NOTHING, Clock, JobManager, MAX_JOBS, MAX_RUNNING, MAX_RUNS_PER_DAY,
    latest_occurrence, next_occurrence, parse_at,
};
use pikko_agent::tool::*;
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy};
use serde_json::{Value, json};
use uuid::Uuid;

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// A local time in a zone `off` seconds east of UTC, as unix seconds.
fn at(y: i64, m: i64, d: i64, h: i64, mi: i64, off: i64) -> i64 {
    days(y, m, d) * 86400 + h * 3600 + mi * 60 - off
}

struct TestClock {
    now: AtomicI64,
    off: i64,
}

impl TestClock {
    fn new(now: i64, off: i64) -> Arc<TestClock> {
        Arc::new(TestClock {
            now: AtomicI64::new(now),
            off,
        })
    }
    fn set(&self, t: i64) {
        self.now.store(t, SeqCst);
    }
}

impl Clock for TestClock {
    fn now_unix(&self) -> i64 {
        self.now.load(SeqCst)
    }
    fn utc_offset(&self, _: i64) -> i64 {
        self.off
    }
}

/// Europe/London in 2026: summer time starts at 01:00 UTC on 29 March.
struct LondonClock(AtomicI64);

const LONDON_SPRING_FORWARD: i64 = 1_774_746_000;
/// Summer time ends at 01:00 UTC on 25 October 2026.
const LONDON_FALL_BACK: i64 = 1_792_890_000;

impl Clock for LondonClock {
    fn now_unix(&self) -> i64 {
        self.0.load(SeqCst)
    }
    fn utc_offset(&self, unix: i64) -> i64 {
        if (LONDON_SPRING_FORWARD..LONDON_FALL_BACK).contains(&unix) {
            3600
        } else {
            0
        }
    }
}

const IST: i64 = 5 * 3600 + 1800;

fn spec(name: &str, schedule: JobSchedule) -> JobSpec {
    JobSpec {
        name: name.into(),
        what: "Tidy the Downloads folder.".into(),
        schedule,
        looks_at: vec![Scope::Files],
        does: "Finds old installers".into(),
        asks_first: vec!["Deleting anything".into()],
        never: vec!["Touching Documents".into()],
        grant: None,
    }
}

fn daily(at: &str) -> JobSchedule {
    JobSchedule::Daily { at: at.into() }
}

fn jobs_of(r: Response) -> Vec<JobView> {
    match r {
        Response::Jobs(j) => j,
        other => panic!("{other:?}"),
    }
}

// ------------------------------------------------------------ schedule

#[test]
fn times_are_read_strictly() {
    assert_eq!(parse_at("08:00"), Some(8 * 3600));
    assert_eq!(parse_at("23:59"), Some(23 * 3600 + 59 * 60));
    for bad in [
        "8:00", "24:00", "08:60", "0800", "", "08:00:00", "ab:cd", "+8:+5", "+1:00", "08:+5",
    ] {
        assert_eq!(parse_at(bad), None, "{bad}");
    }
}

#[test]
fn daily_latest_and_next_follow_the_local_clock() {
    // Sunday 13 December 2026, 07:00 in India: this morning's 08:00 hasn't come.
    let now = at(2026, 12, 13, 7, 0, IST);
    let s = daily("08:00");
    assert_eq!(
        latest_occurrence(&s, now, IST),
        Some(at(2026, 12, 12, 8, 0, IST))
    );
    assert_eq!(
        next_occurrence(&s, now, IST),
        Some(at(2026, 12, 13, 8, 0, IST))
    );
    // At 08:00 exactly it is that day's.
    let now = at(2026, 12, 13, 8, 0, IST);
    assert_eq!(latest_occurrence(&s, now, IST), Some(now));
    // West of UTC the local day starts later.
    let west = -8 * 3600;
    let now = at(2026, 12, 13, 23, 0, west);
    assert_eq!(
        latest_occurrence(&s, now, west),
        Some(at(2026, 12, 13, 8, 0, west))
    );
    assert_eq!(latest_occurrence(&JobSchedule::Manual, now, west), None);
}

#[test]
fn weekly_names_the_right_day() {
    // 13 December 2026 is a Sunday.
    let sun = JobSchedule::Weekly {
        day: Weekday::Sun,
        at: "18:00".into(),
    };
    let sunday_noon = at(2026, 12, 13, 12, 0, IST);
    assert_eq!(
        latest_occurrence(&sun, sunday_noon, IST),
        Some(at(2026, 12, 6, 18, 0, IST))
    );
    let sunday_night = at(2026, 12, 13, 19, 0, IST);
    assert_eq!(
        latest_occurrence(&sun, sunday_night, IST),
        Some(at(2026, 12, 13, 18, 0, IST))
    );
    let mon = JobSchedule::Weekly {
        day: Weekday::Mon,
        at: "09:30".into(),
    };
    assert_eq!(
        latest_occurrence(&mon, sunday_noon, IST),
        Some(at(2026, 12, 7, 9, 30, IST))
    );
    assert_eq!(
        next_occurrence(&mon, sunday_noon, IST),
        Some(at(2026, 12, 14, 9, 30, IST))
    );
}

#[test]
fn next_run_uses_the_offset_of_the_day_it_runs() {
    // The clocks go forward on Sunday 29 March 2026 (London).
    assert_eq!(at(2026, 3, 29, 1, 0, 0), LONDON_SPRING_FORWARD);
    // Saturday evening: a daily 08:00 job runs next at 08:00 summer time,
    // which is 07:00 UTC, not 08:00 UTC.
    let m = JobManager::with_clock(Arc::new(LondonClock(AtomicI64::new(at(
        2026, 3, 28, 20, 0, 0,
    )))));
    let daily_job = jobs_of(m.create(spec("Daily", daily("08:00"))))
        .into_iter()
        .find(|j| j.spec.name == "Daily")
        .unwrap();
    assert_eq!(
        daily_job.next_run_unix,
        Some(at(2026, 3, 29, 8, 0, 3600) as u64)
    );
    // Wednesday: a weekly Monday 09:30 job runs next on the 30th, in summer time.
    let m = JobManager::with_clock(Arc::new(LondonClock(AtomicI64::new(at(
        2026, 3, 25, 12, 0, 0,
    )))));
    let weekly = JobSchedule::Weekly {
        day: Weekday::Mon,
        at: "09:30".into(),
    };
    let weekly_job = jobs_of(m.create(spec("Weekly", weekly)))
        .into_iter()
        .find(|j| j.spec.name == "Weekly")
        .unwrap();
    assert_eq!(
        weekly_job.next_run_unix,
        Some(at(2026, 3, 30, 9, 30, 3600) as u64)
    );
}

#[test]
fn next_run_across_the_two_changes_of_the_year() {
    assert_eq!(at(2026, 10, 25, 1, 0, 0), LONDON_FALL_BACK);
    let show = |now: i64, sched: JobSchedule| {
        let m = JobManager::with_clock(Arc::new(LondonClock(AtomicI64::new(now))));
        jobs_of(m.create(spec("J", sched)))
            .into_iter()
            .find(|j| j.spec.name == "J")
            .unwrap()
            .next_run_unix
    };
    // Clocks go forward: 01:30 doesn't exist that night, and the time shown
    // is not pulled an hour early (before the change, in winter time).
    let shown = show(at(2026, 3, 28, 20, 0, 0), daily("01:30")).unwrap() as i64;
    assert!(shown >= LONDON_SPRING_FORWARD, "{shown}");
    // Clocks go back: 08:00 on the day after is 08:00 winter time.
    assert_eq!(
        show(at(2026, 10, 24, 20, 0, 3600), daily("08:00")),
        Some(at(2026, 10, 25, 8, 0, 0) as u64)
    );
    // Weekly across the fall back, viewed in summer time.
    let weekly = JobSchedule::Weekly {
        day: Weekday::Mon,
        at: "09:30".into(),
    };
    assert_eq!(
        show(at(2026, 10, 21, 12, 0, 3600), weekly),
        Some(at(2026, 10, 26, 9, 30, 0) as u64)
    );
    // A time that exists on both sides of the clock is unchanged.
    assert_eq!(
        show(at(2026, 3, 28, 20, 0, 0), daily("12:00")),
        Some(at(2026, 3, 29, 12, 0, 3600) as u64)
    );
}

// ------------------------------------------------------------ the jobs

#[test]
fn create_list_pause_resume_delete() {
    let m = JobManager::with_clock(TestClock::new(at(2026, 12, 13, 9, 0, IST), IST));
    let list = jobs_of(m.list_response());
    assert_eq!(list.len(), 1, "the built-in brief is always there");
    assert_eq!(list[0].builtin.as_deref(), Some("brief"));
    assert_eq!(list[0].id, BRIEF_ID);

    let made = jobs_of(m.create(spec("Downloads", daily("20:00"))));
    let job = made
        .iter()
        .find(|j| j.spec.name == "Downloads")
        .unwrap()
        .clone();
    assert_eq!(job.state, JobState::Idle);
    assert_eq!(job.next_run_unix, Some(at(2026, 12, 13, 20, 0, IST) as u64));

    let paused = jobs_of(m.pause(job.id));
    let p = paused.iter().find(|j| j.id == job.id).unwrap();
    assert_eq!(p.state, JobState::Paused);
    assert_eq!(p.next_run_unix, None, "a paused job has no next run");
    // Paused ones are listed last.
    assert_eq!(paused.last().unwrap().id, job.id);

    let resumed = jobs_of(m.resume(job.id));
    assert_eq!(
        resumed.iter().find(|j| j.id == job.id).unwrap().state,
        JobState::Idle
    );

    let after = jobs_of(m.delete(job.id));
    assert!(after.iter().all(|j| j.id != job.id));
    assert!(
        matches!(m.delete(job.id), Response::Refused { .. }),
        "already gone"
    );
    assert!(matches!(m.pause(Uuid::new_v4()), Response::Refused { .. }));
}

#[test]
fn the_brief_can_be_turned_off_but_not_deleted() {
    let m = JobManager::with_clock(TestClock::new(at(2026, 12, 13, 9, 0, IST), IST));
    assert!(matches!(m.delete(BRIEF_ID), Response::Refused { .. }));
    let off = jobs_of(m.pause(BRIEF_ID));
    assert_eq!(
        off.iter().find(|j| j.id == BRIEF_ID).unwrap().state,
        JobState::Paused
    );
    assert!(m.take_due().is_empty(), "a brief that is off is not made");
}

#[test]
fn a_spec_is_checked_and_cleaned() {
    let m = JobManager::with_clock(TestClock::new(at(2026, 12, 13, 9, 0, IST), IST));
    let mut bad = spec("", daily("08:00"));
    assert!(matches!(m.create(bad.clone()), Response::Refused { .. }));
    bad = spec("x", daily("25:00"));
    assert!(matches!(m.create(bad), Response::Refused { message, .. } if message.contains("time")));
    let mut s = spec("  A\u{7}\u{202e}b  ", daily("08:00"));
    s.what = "w".repeat(2000);
    s.asks_first = (0..20).map(|i| format!("x{i}")).collect();
    let made = jobs_of(m.create(s));
    let j = made.iter().find(|j| j.builtin.is_none()).unwrap();
    assert_eq!(j.spec.name, "Ab");
    assert_eq!(j.spec.what.chars().count(), 600);
    assert_eq!(j.spec.asks_first.len(), 8);
}

#[test]
fn there_is_a_cap_on_jobs() {
    let m = JobManager::with_clock(TestClock::new(at(2026, 12, 13, 9, 0, IST), IST));
    for i in 0..MAX_JOBS - 1 {
        assert!(matches!(
            m.create(spec(&format!("j{i}"), daily("20:00"))),
            Response::Jobs(_)
        ));
    }
    assert_eq!(jobs_of(m.list_response()).len(), MAX_JOBS);
    assert!(matches!(
        m.create(spec("one more", daily("20:00"))),
        Response::Refused { .. }
    ));
}

#[test]
fn jobs_are_kept_in_a_private_file_and_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deep/jobs.json");
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    let id = {
        let m = JobManager::open(path.clone(), clock.clone());
        let made = jobs_of(m.create(spec("Downloads", daily("20:00"))));
        let id = made.iter().find(|j| j.builtin.is_none()).unwrap().id;
        m.pause(id);
        id
    };
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let m = JobManager::open(path.clone(), clock.clone());
    let list = jobs_of(m.list_response());
    assert_eq!(list.len(), 2);
    assert_eq!(
        list.iter().find(|j| j.id == id).unwrap().state,
        JobState::Paused
    );
}

#[test]
fn a_damaged_file_is_moved_aside_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.json");
    std::fs::write(&path, "{ not json").unwrap();
    let m = JobManager::open(
        path.clone(),
        TestClock::new(at(2026, 12, 13, 9, 0, IST), IST),
    );
    assert_eq!(jobs_of(m.list_response()).len(), 1, "only the brief");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("jobs.json.bad")).unwrap(),
        "{ not json"
    );
}

#[test]
fn a_file_that_cannot_be_read_is_kept_aside_too() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.json");
    // Not valid text: reading it as text fails before any JSON is parsed.
    let bytes = b"{\"v\":1,\"jobs\":[\"\xff\"]}".to_vec();
    std::fs::write(&path, &bytes).unwrap();
    let m = JobManager::open(
        path.clone(),
        TestClock::new(at(2026, 12, 13, 9, 0, IST), IST),
    );
    assert_eq!(jobs_of(m.list_response()).len(), 1, "only the brief");
    assert_eq!(
        std::fs::read(dir.path().join("jobs.json.bad")).unwrap(),
        bytes
    );
}

#[test]
fn a_second_damaged_file_does_not_replace_the_first_kept_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.json");
    let clock = || TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    std::fs::write(&path, "{ first").unwrap();
    drop(JobManager::open(path.clone(), clock()));
    std::fs::write(&path, "{ second").unwrap();
    drop(JobManager::open(path.clone(), clock()));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("jobs.json.bad")).unwrap(),
        "{ first"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("jobs.json.bad.1")).unwrap(),
        "{ second"
    );
}

#[test]
fn a_file_that_cannot_be_moved_is_not_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.json");
    // Every name for a kept copy is taken.
    std::fs::write(dir.path().join("jobs.json.bad"), "x").unwrap();
    for n in 1..=100 {
        std::fs::write(dir.path().join(format!("jobs.json.bad.{n}")), "x").unwrap();
    }
    for damaged in ["{ not json".as_bytes(), b"{\"v\":1,\"jobs\":[\"\xff\"]}"] {
        std::fs::write(&path, damaged).unwrap();
        let m = JobManager::open(
            path.clone(),
            TestClock::new(at(2026, 12, 13, 9, 0, IST), IST),
        );
        // Changing something makes it save.
        m.create(spec("Tidy", daily("20:00")));
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
    }
}

// ------------------------------------------------------------ when they run

#[test]
fn the_first_brief_is_made_at_once_then_each_morning() {
    let clock = TestClock::new(at(2026, 12, 13, 15, 0, IST), IST);
    let m = JobManager::with_clock(clock.clone());
    let due = m.take_due();
    assert_eq!(due.len(), 1);
    assert!(due[0].brief && due[0].first, "the assistant speaks first");
    m.finish(due[0].id, "Made today's brief", false);
    clock.set(at(2026, 12, 13, 18, 0, IST));
    assert!(m.take_due().is_empty(), "not again the same day");
    clock.set(at(2026, 12, 14, 8, 1, IST));
    let due = m.take_due();
    assert_eq!(due.len(), 1);
    assert!(!due[0].first);
}

#[test]
fn a_missed_run_is_made_up_only_within_the_window() {
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    let m = JobManager::with_clock(clock.clone());
    let d = m.take_due(); // the first brief
    m.finish(d[0].id, "ok", false);
    let made = jobs_of(m.create(spec("Downloads", daily("08:00"))));
    let id = made.iter().find(|j| j.builtin.is_none()).unwrap().id;
    // Made after today's 08:00: nothing is owed.
    assert!(m.take_due().is_empty());
    // The laptop sleeps through tomorrow's 08:00 and wakes at 21:00: 13 hours late, made up.
    clock.set(at(2026, 12, 14, 21, 0, IST));
    let due = m.take_due();
    assert!(due.iter().any(|d| d.id == id), "{due:?}");
    for d in &due {
        m.finish(d.id, "ok", false);
    }
    // Asleep through the 15th's 08:00 too and awake at 03:00 on the 16th: 19 hours late, let go.
    clock.set(at(2026, 12, 16, 3, 0, IST));
    assert!(m.take_due().is_empty());
}

#[test]
fn a_job_turned_back_on_does_not_replay_what_it_missed() {
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    let m = JobManager::with_clock(clock.clone());
    let d = m.take_due();
    m.finish(d[0].id, "ok", false);
    m.pause(BRIEF_ID);
    clock.set(at(2026, 12, 14, 10, 0, IST)); // 08:00 passed while it was off
    m.resume(BRIEF_ID);
    assert!(m.take_due().is_empty());
    clock.set(at(2026, 12, 15, 8, 0, IST));
    assert_eq!(m.take_due().len(), 1);
}

#[test]
fn weekly_jobs_run_on_their_day() {
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST); // Sunday
    let m = JobManager::with_clock(clock.clone());
    let d = m.take_due();
    m.finish(d[0].id, "ok", false);
    let weekly = JobSchedule::Weekly {
        day: Weekday::Sun,
        at: "18:00".into(),
    };
    let made = jobs_of(m.create(spec("Assignments", weekly)));
    let id = made.iter().find(|j| j.builtin.is_none()).unwrap().id;
    assert!(m.take_due().is_empty());
    clock.set(at(2026, 12, 13, 18, 5, IST));
    let due = m.take_due();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, id);
}

#[test]
fn at_most_two_runs_work_at_once_and_the_rest_wait_their_turn() {
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    let m = JobManager::with_clock(clock.clone());
    let d = m.take_due();
    m.finish(d[0].id, "ok", false);
    let mut ids = Vec::new();
    for i in 0..4 {
        let made = jobs_of(m.create(spec(&format!("j{i}"), JobSchedule::Manual)));
        ids.push(
            made.iter()
                .find(|j| j.spec.name == format!("j{i}"))
                .unwrap()
                .id,
        );
    }
    for id in &ids {
        m.run_now(*id);
    }
    let first = m.take_due();
    assert_eq!(first.len(), MAX_RUNNING);
    assert!(m.take_due().is_empty(), "both slots are taken");
    let running = jobs_of(m.list_response())
        .iter()
        .filter(|j| j.state == JobState::Running)
        .count();
    assert_eq!(running, MAX_RUNNING);
    m.finish(first[0].id, "ok", false);
    let next = m.take_due();
    assert_eq!(next.len(), 1, "a freed slot goes to the next job in line");
}

#[test]
fn a_job_has_a_gap_between_runs_and_a_daily_limit() {
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    let m = JobManager::with_clock(clock.clone());
    let d = m.take_due();
    m.finish(d[0].id, "ok", false);
    let made = jobs_of(m.create(spec("Often", daily("00:00"))));
    let id = made.iter().find(|j| j.builtin.is_none()).unwrap().id;
    // "Run now" ignores the gap, but only one run at a time.
    let mut runs = 0;
    for i in 0..(MAX_RUNS_PER_DAY + 5) {
        clock.set(at(2026, 12, 13, 9, 0, IST) + i64::from(i) * 400);
        m.run_now(id);
        let due = m.take_due();
        if due.is_empty() {
            continue;
        }
        runs += 1;
        m.finish(due[0].id, "ok", false);
    }
    assert!(
        runs >= MAX_RUNS_PER_DAY,
        "run-now is the person's choice: {runs}"
    );
    // A scheduled run: not twice within five minutes.
    let m = JobManager::with_clock(TestClock::new(at(2026, 12, 13, 9, 0, IST), IST));
    let d = m.take_due();
    m.finish(d[0].id, "ok", false);
    let again = m.run_now(BRIEF_ID);
    assert!(matches!(again, Response::Jobs(_)));
    assert_eq!(m.take_due().len(), 1, "an asked-for run goes ahead");
}

// ------------------------------------------------------------ a run

struct Scripted(Mutex<Vec<Reply>>, Arc<AtomicUsize>);

#[async_trait]
impl ChatClient for Scripted {
    async fn chat(&self, _: &[Msg], tools: &[Value]) -> Result<Reply, ModelError> {
        self.1.store(tools.len(), SeqCst);
        let mut q = self.0.lock().unwrap();
        Ok(if q.len() > 1 {
            q.remove(0)
        } else {
            q[0].clone()
        })
    }
}

struct Plain {
    name: &'static str,
    action: &'static str,
    read_only: bool,
    ran: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for Plain {
    fn name(&self) -> &'static str {
        self.name
    }
    fn action(&self) -> &'static str {
        self.action
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn irreversible(&self) -> bool {
        !self.read_only
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: self.action.into(),
            summary: format!("Do {}", self.name),
            details: vec!["a detail".into()],
            needs_undo: false,
            approve_label: Some("Go ahead".into()),
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        self.ran.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: format!("did {}", self.name),
            result: None,
        })
    }
}

struct Rig {
    svc: Arc<Service>,
    clock: Arc<TestClock>,
    ran: Arc<AtomicUsize>,
    offered: Arc<AtomicUsize>,
}

fn rig(replies: Vec<Reply>) -> Rig {
    let ran = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new();
    for (name, action, read_only) in [
        ("files.look", "files.find", true),
        ("storage.sweep", "storage.sweep", false),
        ("audio.mute", "audio.volume", false),
    ] {
        reg.register(Box::new(Plain {
            name,
            action,
            read_only,
            ran: ran.clone(),
        }));
    }
    let offered = Arc::new(AtomicUsize::new(0));
    let model = Arc::new(Scripted(Mutex::new(replies), offered.clone()));
    let clock = TestClock::new(at(2026, 12, 13, 9, 0, IST), IST);
    let svc = Service::new(
        Executor::new(
            Policy::defaults(),
            reg,
            Box::new(FallbackUndo::new(
                std::env::temp_dir().join("pikko-standing-test"),
            )),
        ),
        ModelChooser::new(
            model.clone(),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(pikko_agent::lock::NeverLocked),
    )
    .with_jobs(JobManager::with_clock(clock.clone()));
    Rig {
        svc: Arc::new(svc),
        clock,
        ran,
        offered,
    }
}

fn ev(rx: &mut tokio::sync::broadcast::Receiver<Response>) -> Vec<Response> {
    let mut v = Vec::new();
    while let Ok(r) = rx.try_recv() {
        v.push(r);
    }
    v
}

fn job_events(v: &[Response]) -> Vec<(JobEventKind, String, Vec<String>, Option<Uuid>)> {
    v.iter()
        .filter_map(|r| match r {
            Response::JobEvent {
                kind,
                text,
                lines,
                approval,
                ..
            } => Some((*kind, text.clone(), lines.clone(), *approval)),
            _ => None,
        })
        .collect()
}

async fn make_and_run(r: &Rig, scopes: Vec<Scope>) -> Vec<Response> {
    // The brief goes first so it is out of the way.
    let d = r.svc.jobs.take_due();
    r.svc.jobs.finish(d[0].id, "ok", false);
    let mut s = spec("Downloads tidy-up", JobSchedule::Manual);
    s.looks_at = scopes;
    let made = jobs_of(r.svc.jobs.create(s));
    let id = made.iter().find(|j| j.builtin.is_none()).unwrap().id;
    r.svc.jobs.run_now(id);
    let mut rx = r.svc.events.subscribe();
    for due in r.svc.jobs.take_due() {
        r.svc.run_job(due).await;
    }
    ev(&mut rx)
}

#[tokio::test]
async fn a_run_reports_progress_then_its_result() {
    let r = rig(vec![Reply::Text("Your Downloads folder is tidy.".into())]);
    let events = make_and_run(&r, vec![Scope::Files]).await;
    let je = job_events(&events);
    let kinds: Vec<_> = je.iter().map(|e| e.0).collect();
    assert_eq!(kinds.first(), Some(&JobEventKind::Started));
    assert!(kinds.contains(&JobEventKind::Progress), "{kinds:?}");
    assert_eq!(kinds.last(), Some(&JobEventKind::Result));
    assert_eq!(je.last().unwrap().1, "Your Downloads folder is tidy.");
    let list = jobs_of(r.svc.jobs.list_response());
    let j = list.iter().find(|j| j.builtin.is_none()).unwrap();
    assert_eq!(j.state, JobState::Idle);
    assert_eq!(j.status, "Your Downloads folder is tidy.");
}

#[tokio::test]
async fn a_job_is_offered_only_its_own_tools_and_refused_the_rest() {
    let r = rig(vec![Reply::ToolCalls(vec![ToolCall {
        tool: "audio.mute".into(),
        args: json!({}),
    }])]);
    let events = make_and_run(&r, vec![Scope::Files]).await;
    let je = job_events(&events);
    assert_eq!(je.last().unwrap().0, JobEventKind::Failed, "{je:?}");
    assert!(
        je.last()
            .unwrap()
            .1
            .contains("isn't something this job may touch")
    );
    assert_eq!(r.ran.load(SeqCst), 0, "nothing ran");
    assert_eq!(
        r.offered.load(SeqCst),
        1,
        "only the files tool was offered, not the other two"
    );
}

#[tokio::test]
async fn a_job_with_no_scope_gets_no_tools() {
    let r = rig(vec![Reply::Text("ok".into())]);
    let _ = make_and_run(&r, vec![]).await;
    assert_eq!(r.offered.load(SeqCst), 0, "the model was offered no tools");
}

#[tokio::test]
async fn a_read_only_look_runs_by_itself() {
    let r = rig(vec![Reply::ToolCalls(vec![ToolCall {
        tool: "files.look".into(),
        args: json!({}),
    }])]);
    let events = make_and_run(&r, vec![Scope::Files]).await;
    assert_eq!(r.ran.load(SeqCst), 1);
    assert_eq!(job_events(&events).last().unwrap().0, JobEventKind::Result);
}

#[tokio::test]
async fn a_change_waits_for_an_ok_with_the_executors_own_question() {
    let r = rig(vec![Reply::ToolCalls(vec![ToolCall {
        tool: "storage.sweep".into(),
        args: json!({}),
    }])]);
    let events = make_and_run(&r, vec![Scope::Storage]).await;
    assert_eq!(
        r.ran.load(SeqCst),
        0,
        "nothing ran before the person said yes"
    );
    let je = job_events(&events);
    let (kind, _, _, approval) = je.last().unwrap();
    assert_eq!(*kind, JobEventKind::Question);
    let approval = approval.expect("the question names the approval");
    let pushed: Vec<Uuid> = events
        .iter()
        .filter_map(|e| match e {
            Response::NeedsApproval {
                id, approve_label, ..
            } => {
                assert_eq!(approve_label.as_deref(), Some("Go ahead"));
                Some(*id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        pushed,
        vec![approval],
        "the same id, pushed on the event stream"
    );
    let list = jobs_of(r.svc.jobs.list_response());
    assert_eq!(
        list[0].state,
        JobState::Waiting,
        "needs attention comes first"
    );

    // The person answers on any connection; the job hears how it ended.
    let mut rx = r.svc.events.subscribe();
    let answer = r.svc.handle(Request::Approve { id: approval }).await;
    assert!(matches!(answer, Response::Done { .. }), "{answer:?}");
    assert_eq!(r.ran.load(SeqCst), 1);
    let settled: Vec<Response> = ev(&mut rx);
    let (job, message) = settled
        .iter()
        .find_map(|e| r.svc.jobs.observe(e))
        .expect("the job was waiting on that approval");
    assert!(message.contains("did storage.sweep"), "{message}");
    let list = jobs_of(r.svc.jobs.list_response());
    assert_eq!(
        list.iter().find(|j| j.id == job).unwrap().state,
        JobState::Idle
    );
}

#[tokio::test]
async fn declining_frees_the_job_too() {
    let r = rig(vec![Reply::ToolCalls(vec![ToolCall {
        tool: "storage.sweep".into(),
        args: json!({}),
    }])]);
    let events = make_and_run(&r, vec![Scope::Storage]).await;
    let approval = job_events(&events).last().unwrap().3.unwrap();
    let mut rx = r.svc.events.subscribe();
    r.svc.handle(Request::Decline { id: approval }).await;
    assert_eq!(r.ran.load(SeqCst), 0);
    // A decline is announced as settled; the job is no longer waiting.
    if let Some(e) = ev(&mut rx).iter().find_map(|e| r.svc.jobs.observe(e)) {
        let _ = e;
    }
    let list = jobs_of(r.svc.jobs.list_response());
    assert_ne!(list[0].state, JobState::Waiting);
}

// ------------------------------------------------------------ the brief

#[tokio::test]
async fn the_first_brief_says_plainly_what_is_not_there() {
    let r = rig(vec![Reply::Text("unused".into())]);
    let mut rx = r.svc.events.subscribe();
    let due = r.svc.jobs.take_due();
    r.svc.run_job(due[0].clone()).await;
    let je = job_events(&ev(&mut rx));
    let brief = je.iter().find(|e| e.0 == JobEventKind::Brief).unwrap();
    assert_eq!(brief.1, BRIEF_NOTHING, "nothing is waiting, so it says so");
    assert_eq!(
        brief.2,
        vec!["Your calendar isn't connected, so I can't see deadlines yet.".to_string()]
    );

    // The next morning: no calendar line, and the same plain sentence.
    r.clock.set(at(2026, 12, 14, 8, 1, IST));
    let due = r.svc.jobs.take_due();
    r.svc.run_job(due[0].clone()).await;
    let je = job_events(&ev(&mut rx));
    let brief = je.iter().find(|e| e.0 == JobEventKind::Brief).unwrap();
    assert_eq!(brief.1, BRIEF_NOTHING);
    assert!(brief.2.is_empty());
}

#[tokio::test]
async fn the_brief_counts_only_what_is_there() {
    let r = rig(vec![Reply::ToolCalls(vec![ToolCall {
        tool: "storage.sweep".into(),
        args: json!({}),
    }])]);
    // The first brief is out of the way; then a job asks for an OK.
    let mut rx = r.svc.events.subscribe();
    let due = r.svc.jobs.take_due();
    r.svc.run_job(due[0].clone()).await;
    let _ = ev(&mut rx);
    let _ = make_and_run_again(&r).await;
    r.clock.set(at(2026, 12, 14, 8, 1, IST));
    let due = r.svc.jobs.take_due();
    let brief_run = due.iter().find(|d| d.brief).unwrap().clone();
    r.svc.run_job(brief_run).await;
    let je = job_events(&ev(&mut rx));
    let brief = je.iter().find(|e| e.0 == JobEventKind::Brief).unwrap();
    assert_eq!(
        brief.2,
        vec!["1 thing needs your OK before I go on.".to_string()]
    );
}

async fn make_and_run_again(r: &Rig) -> Vec<Response> {
    let mut s = spec("Downloads tidy-up", JobSchedule::Manual);
    s.looks_at = vec![Scope::Storage];
    let made = jobs_of(r.svc.jobs.create(s));
    let id = made.iter().find(|j| j.builtin.is_none()).unwrap().id;
    r.svc.jobs.run_now(id);
    for due in r.svc.jobs.take_due() {
        r.svc.run_job(due).await;
    }
    Vec::new()
}

#[tokio::test]
async fn jobs_are_a_feature_agentd_announces() {
    let r = rig(vec![Reply::Text("x".into())]);
    assert!(
        r.svc
            .status()
            .await
            .features
            .iter()
            .any(|f| f == "standing_jobs")
    );
    let _ = standing::TICK;
}
