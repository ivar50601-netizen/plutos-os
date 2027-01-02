//! Standing jobs: things the person asked the assistant to keep doing, on a
//! daily or weekly clock.
//!
//! [`JobManager`] holds the jobs and their state, keeps them in a file, and
//! says which are due ([`JobManager::take_due`]). It never runs anything:
//! [`spawn_scheduler`] wakes it, and [`Service::run_job`] runs one job through
//! the same path an ask uses, with the job's scope and every call treated as
//! untrusted-input, so nothing that changes anything runs without the
//! person's OK. A run reports with `Response::JobEvent`; a question is the
//! executor's own approval.
//!
//! Limits: [`MAX_JOBS`], [`MAX_RUNNING`], [`MAX_RUNS_PER_DAY`],
//! [`MIN_GAP_SECS`], [`RUN_TIMEOUT`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pikko_ipc::{JobEventKind, JobSchedule, JobSpec, JobState, JobView, Response, Scope, Weekday};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::service::Service;

/// Most jobs, the built-in brief included.
pub const MAX_JOBS: usize = 20;
/// Most runs working at the same time; the rest wait their turn.
pub const MAX_RUNNING: usize = 2;
/// Most runs of one job in one local day.
pub const MAX_RUNS_PER_DAY: u32 = 24;
/// Least time between two runs of one job (not for "run now").
pub const MIN_GAP_SECS: i64 = 300;
/// A run that takes longer is stopped and reported.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(600);
/// How far back a missed daily run is still made up (a laptop that was off).
pub const CATCH_UP_DAILY_SECS: i64 = 18 * 3600;
/// The same for a weekly run.
pub const CATCH_UP_WEEKLY_SECS: i64 = 3 * 86400;
/// How often the scheduler looks.
pub const TICK: Duration = Duration::from_secs(30);

const NAME_MAX: usize = 60;
const WHAT_MAX: usize = 600;
const LIST_MAX: usize = 8;
const ITEM_MAX: usize = 120;

/// The built-in morning brief's id (fixed, so every install agrees).
pub const BRIEF_ID: Uuid = Uuid::from_u128(0x504c_5554_4f53_0000_0000_0000_0000_0001);
const BRIEF: &str = "brief";

/// The brief says this when there is nothing to say.
pub const BRIEF_NOTHING: &str = "Nothing is waiting and no jobs are running. Have a good day.";
const BRIEF_SOME: &str = "Here is where things are.";
const NO_CALENDAR: &str = "Your calendar isn't connected, so I can't see deadlines yet.";

/// The time, and the person's offset from UTC at that time (seconds east).
pub trait Clock: Send + Sync {
    fn now_unix(&self) -> i64;
    fn utc_offset(&self, unix: i64) -> i64;
}

/// The real clock, with the offset of the computer's time zone.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn utc_offset(&self, unix: i64) -> i64 {
        let t = unix as libc::time_t;
        // SAFETY: `tm` is plain data, zeroed; localtime_r fills it or
        // returns null, and keeps no reference to either pointer.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() {
                0
            } else {
                #[allow(clippy::unnecessary_cast)] // i32 on some targets
                {
                    tm.tm_gmtoff as i64
                }
            }
        }
    }
}

/// "08:00" as seconds into the day.
pub fn parse_at(at: &str) -> Option<i64> {
    let (h, m) = at.split_once(':')?;
    let two_digits = |t: &str| t.len() == 2 && t.bytes().all(|b| b.is_ascii_digit());
    if !two_digits(h) || !two_digits(m) {
        return None;
    }
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 3600 + m * 60)
}

fn weekday_index(d: Weekday) -> i64 {
    match d {
        Weekday::Mon => 0,
        Weekday::Tue => 1,
        Weekday::Wed => 2,
        Weekday::Thu => 3,
        Weekday::Fri => 4,
        Weekday::Sat => 5,
        Weekday::Sun => 6,
    }
}

/// The latest time (unix) at or before `now` that `sched` names, with the
/// local clock `offset` seconds east of UTC. `None` for a manual job.
pub fn latest_occurrence(sched: &JobSchedule, now: i64, offset: i64) -> Option<i64> {
    let local = now + offset;
    let day = local.div_euclid(86400);
    match sched {
        JobSchedule::Manual => None,
        JobSchedule::Daily { at } => {
            let at = parse_at(at)?;
            let mut t = day * 86400 + at;
            if t > local {
                t -= 86400;
            }
            Some(t - offset)
        }
        JobSchedule::Weekly { day: want, at } => {
            let at = parse_at(at)?;
            // 1 January 1970 was a Thursday; Monday is 0.
            let dow = (day + 3).rem_euclid(7);
            let back = (dow - weekday_index(*want)).rem_euclid(7);
            let mut t = (day - back) * 86400 + at;
            if t > local {
                t -= 7 * 86400;
            }
            Some(t - offset)
        }
    }
}

/// Like [`latest_occurrence`], for a zone whose offset changes (summer time).
/// The wall-clock time is worked out with the offset of `now`; it is then
/// placed at the first moment that wall-clock time was on the clock. So a
/// time in the hour that happens twice (clocks going back) is the first one,
/// and the second never counts as a new time. A time the clocks skip is the
/// moment they jump, so the job runs then, once, even if it was made a few
/// minutes before.
pub fn latest_occurrence_across_changes(
    sched: &JobSchedule,
    now: i64,
    offset_at: impl Fn(i64) -> i64,
) -> Option<i64> {
    let plain = latest_occurrence(sched, now, offset_at(now))?;
    let wall = plain + offset_at(now);
    let first = [
        offset_at(plain),
        offset_at(plain - 86400),
        offset_at(plain + 86400),
    ]
    .into_iter()
    .map(|o| wall - o)
    .filter(|&t| t <= now && offset_at(t) == wall - t)
    .min();
    if let Some(first) = first {
        return Some(first);
    }
    // No moment reads this time: the clocks skip it, and the job runs as they
    // jump. That is the first moment of the new offset, in the day either side.
    let (a, b) = (plain - 86400, plain + 86400);
    let before = offset_at(a);
    if offset_at(b) == before {
        return Some(plain);
    }
    let (mut lo, mut hi) = (a, b);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if offset_at(mid) == before {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    // A jump still to come has not made this time due yet.
    Some(if hi <= now { hi } else { plain })
}

/// The first time after `now` that `sched` names.
pub fn next_occurrence(sched: &JobSchedule, now: i64, offset: i64) -> Option<i64> {
    let latest = latest_occurrence(sched, now, offset)?;
    let period = match sched {
        JobSchedule::Weekly { .. } => 7 * 86400,
        _ => 86400,
    };
    Some(latest + period)
}

/// Moves a jobs file that can't be used to `jobs.json.bad`, or to the first
/// `jobs.json.bad.<n>` not taken, so an earlier damaged copy is never written
/// over. False when it could not be moved.
fn keep_aside(p: &Path) -> bool {
    let first = p.with_extension("json.bad");
    let mut to = first.clone();
    for n in 1..=100 {
        if !to.exists() {
            return std::fs::rename(p, &to).is_ok();
        }
        let mut name = first.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{n}"));
        to = first.with_file_name(name);
    }
    false
}

/// The first moment the local clock reads `wall` (a local time, as seconds counted on the clock),
/// in a zone whose offset changes (summer time). A time in an hour that happens twice (clocks going
/// back) is its first pass; a time the clocks skip (going forward) is the moment they jump.
fn first_moment_clock_reads(wall: i64, offset_at: &impl Fn(i64) -> i64) -> i64 {
    // The local clock is never more than a day away from UTC, so the moment is in this window,
    // which holds at most one change.
    let (a, b) = (wall - 86400, wall + 86400);
    let (before, after) = (offset_at(a), offset_at(b));
    if before == after {
        return wall - before;
    }
    // The first moment of the new offset.
    let (mut lo, mut hi) = (a, b);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if offset_at(mid) == before {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let change = hi;
    let on_old_clock = wall - before;
    if on_old_clock < change {
        return on_old_clock;
    }
    let on_new_clock = wall - after;
    if on_new_clock >= change {
        on_new_clock
    } else {
        // Skipped: the clock jumps over it.
        change
    }
}

/// Like [`next_occurrence`], but for a zone whose offset changes (summer
/// time). It is the first moment after `now` that a job at that wall-clock
/// time would run: 08:00 stays 08:00 on the wall clock; a time in the hour
/// the clocks repeat counts at its first pass only (so once that has gone,
/// the next run is the next day's); a time the clocks skip is the moment
/// they jump. This is the rule `latest_occurrence_across_changes` gives
/// `take_due`, written as a search forward from `now`; the two are meant
/// to be one function when both are in.
pub fn next_occurrence_across_changes(
    sched: &JobSchedule,
    now: i64,
    offset_at: impl Fn(i64) -> i64,
) -> Option<i64> {
    let off = offset_at(now);
    // The latest time the clock has read, as a wall-clock time.
    let mut wall = latest_occurrence(sched, now, off)? + off;
    let period = match sched {
        JobSchedule::Weekly { .. } => 7 * 86400,
        _ => 86400,
    };
    // The first one whose first moment is still to come.
    for _ in 0..3 {
        wall += period;
        let first = first_moment_clock_reads(wall, &offset_at);
        if first > now {
            return Some(first);
        }
    }
    next_occurrence(sched, now, off)
}

/// What a job's scopes allow, as tool-name prefixes.
pub fn scope_prefixes(scopes: &[Scope]) -> Vec<&'static str> {
    scopes
        .iter()
        .map(|s| match s {
            Scope::Files => "files.",
            Scope::Documents => "docs.",
            Scope::Apps => "apps.",
            Scope::Storage => "storage.",
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    id: Uuid,
    spec: JobSpec,
    #[serde(default)]
    paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builtin: Option<String>,
    created_unix: i64,
    /// When it was last turned back on: runs missed while it was off are
    /// not made up.
    #[serde(default)]
    resumed_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_run_unix: Option<i64>,
    /// The local day number `runs_today` counts for.
    #[serde(default)]
    day: i64,
    #[serde(default)]
    runs_today: u32,
    /// One line about how it ended last time.
    #[serde(default)]
    status: String,
    /// The last run failed (the brief says so once).
    #[serde(default)]
    failed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileForm {
    v: u32,
    jobs: Vec<Stored>,
}

/// Set by "Stop all jobs": the run that holds it stops at its next step.
#[derive(Debug, Default)]
pub struct StopFlag {
    stopped: std::sync::atomic::AtomicBool,
}

impl StopFlag {
    pub fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(std::sync::atomic::Ordering::SeqCst)
    }
}

tokio::task_local! {
    /// The stop flag of the run this task is part of.
    pub static STOP: Arc<StopFlag>;
}

/// True when the run this task is part of has been told to stop.
pub fn stop_requested() -> bool {
    STOP.try_with(|s| s.is_stopped()).unwrap_or(false)
}

struct RunRt {
    stop: Arc<StopFlag>,
    run: Uuid,
    step: u32,
    of: u32,
    status: String,
    started: Instant,
}

#[derive(Default)]
struct Rt {
    running: Option<RunRt>,
    /// The approval this job is waiting on.
    waiting: Option<Uuid>,
    requested: bool,
}

struct Entry {
    stored: Stored,
    rt: Rt,
}

struct Inner {
    jobs: Vec<Entry>,
}

/// One run to start, from [`JobManager::take_due`].
#[derive(Debug, Clone)]
pub struct DueRun {
    pub id: Uuid,
    pub run: Uuid,
    pub spec: JobSpec,
    pub brief: bool,
    /// The brief's first ever run.
    pub first: bool,
    /// Set when the person stops all jobs.
    pub stop: Arc<StopFlag>,
}

pub struct JobManager {
    path: Option<PathBuf>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    wake: Notify,
}

fn brief_spec() -> JobSpec {
    JobSpec {
        name: "Morning brief".into(),
        what: "Tell me what is running, what is waiting for my OK, and what went wrong.".into(),
        schedule: JobSchedule::Daily { at: "08:00".into() },
        looks_at: vec![],
        does: "Writes a short list from what is on this computer. Uses no model.".into(),
        asks_first: vec![],
        never: vec!["Makes anything up".into()],
        grant: None,
    }
}

fn clean(s: &str, max: usize) -> String {
    crate::text::clean_plain(s.trim(), max)
}

fn clean_list(v: &[String]) -> Vec<String> {
    v.iter()
        .map(|s| clean(s, ITEM_MAX))
        .filter(|s| !s.is_empty())
        .take(LIST_MAX)
        .collect()
}

/// A job spec with its text cleaned and its limits checked, or the reason
/// in plain words.
pub fn validate(spec: &JobSpec) -> Result<JobSpec, String> {
    let name = clean(&spec.name, NAME_MAX);
    let what = clean(&spec.what, WHAT_MAX);
    if name.is_empty() {
        return Err("A job needs a name.".into());
    }
    if what.is_empty() {
        return Err("A job needs words that say what to do.".into());
    }
    match &spec.schedule {
        JobSchedule::Daily { at } | JobSchedule::Weekly { at, .. } if parse_at(at).is_none() => {
            return Err("I couldn't read that time. Use hours and minutes, like 18:00.".into());
        }
        _ => {}
    }
    let mut looks_at = spec.looks_at.clone();
    looks_at.dedup();
    Ok(JobSpec {
        name,
        what,
        schedule: spec.schedule.clone(),
        looks_at,
        does: clean(&spec.does, WHAT_MAX),
        asks_first: clean_list(&spec.asks_first),
        never: clean_list(&spec.never),
        grant: match &spec.grant {
            Some(g) => Some(Box::new(crate::grant::validate_grant(g)?)),
            None => None,
        },
    })
}

impl JobManager {
    /// Jobs in memory only, with the real clock (a service's default).
    pub fn in_memory() -> Arc<JobManager> {
        JobManager::build(None, Arc::new(SystemClock))
    }

    /// Jobs kept in `path` (read now), with `clock`.
    pub fn open(path: PathBuf, clock: Arc<dyn Clock>) -> Arc<JobManager> {
        JobManager::build(Some(path), clock)
    }

    /// Jobs in memory only, with `clock` (tests).
    pub fn with_clock(clock: Arc<dyn Clock>) -> Arc<JobManager> {
        JobManager::build(None, clock)
    }

    fn build(mut path: Option<PathBuf>, clock: Arc<dyn Clock>) -> Arc<JobManager> {
        let mut jobs: Vec<Entry> = Vec::new();
        if let Some(p) = &path {
            match std::fs::read_to_string(p) {
                Ok(text) => match serde_json::from_str::<FileForm>(&text) {
                    Ok(f) if f.v == 1 => {
                        jobs = f
                            .jobs
                            .into_iter()
                            .take(MAX_JOBS)
                            .map(|stored| Entry {
                                stored,
                                rt: Rt::default(),
                            })
                            .collect();
                    }
                    _ => {
                        // Never lose what was there: keep it beside, start over.
                        if keep_aside(p) {
                            eprintln!("agentd: standing jobs file was damaged; moved aside");
                        } else {
                            eprintln!(
                                "agentd: standing jobs file was damaged and could not be moved; left as it is"
                            );
                            path = None;
                        }
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    // Not found is a first start; anything else (bad bytes,
                    // a passing read error) must not be written over.
                    eprintln!("agentd: standing jobs file not read: {e}");
                    if !keep_aside(p) {
                        // Could not keep it aside: leave the file alone and
                        // keep this run's jobs in memory only.
                        path = None;
                    }
                }
            }
        }
        if !jobs.iter().any(|e| e.stored.id == BRIEF_ID) {
            jobs.insert(
                0,
                Entry {
                    stored: Stored {
                        id: BRIEF_ID,
                        spec: brief_spec(),
                        paused: false,
                        builtin: Some(BRIEF.into()),
                        created_unix: clock.now_unix(),
                        resumed_unix: 0,
                        last_run_unix: None,
                        day: 0,
                        runs_today: 0,
                        status: String::new(),
                        failed: false,
                    },
                    rt: Rt::default(),
                },
            );
        }
        let m = Arc::new(JobManager {
            path,
            clock,
            inner: Mutex::new(Inner { jobs }),
            wake: Notify::new(),
        });
        m.save();
        m
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let form = FileForm {
            v: 1,
            jobs: self.lock().jobs.iter().map(|e| e.stored.clone()).collect(),
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&form) else {
            return;
        };
        if let Err(e) = write_private(path, &bytes) {
            eprintln!("agentd: standing jobs not saved: {e}");
        }
    }

    /// The time now, from this manager's clock.
    pub fn now(&self) -> i64 {
        self.clock.now_unix()
    }

    fn day_of(&self, now: i64) -> i64 {
        (now + self.clock.utc_offset(now)).div_euclid(86400)
    }

    fn view(&self, e: &Entry, now: i64) -> JobView {
        let s = &e.stored;
        let (state, step, of, status) =
            if e.rt.running.as_ref().is_some_and(|r| r.stop.is_stopped()) {
                // "Stop all jobs" was pressed: the run is on its way out, and the
                // job is paused, so nothing counts it as running any more.
                (JobState::Paused, None, None, "Stopping".into())
            } else if let Some(r) = &e.rt.running {
                (
                    JobState::Running,
                    Some(r.step),
                    Some(r.of),
                    r.status.clone(),
                )
            } else if e.rt.waiting.is_some() {
                (JobState::Waiting, None, None, "Waiting for your OK".into())
            } else if s.paused {
                (JobState::Paused, None, None, s.status.clone())
            } else {
                (JobState::Idle, None, None, s.status.clone())
            };
        let runs_today = if s.day == self.day_of(now) {
            s.runs_today
        } else {
            0
        };
        JobView {
            id: s.id,
            spec: s.spec.clone(),
            builtin: s.builtin.clone(),
            state,
            step,
            of,
            status,
            last_run_unix: s.last_run_unix.map(|t| t.max(0) as u64),
            next_run_unix: (!s.paused)
                .then(|| {
                    next_occurrence_across_changes(&s.spec.schedule, now, |t| {
                        self.clock.utc_offset(t)
                    })
                })
                .flatten()
                .map(|t| t.max(0) as u64),
            runs_today,
        }
    }

    /// Every job: ones needing the person first, then running, idle, paused.
    pub fn list(&self) -> Vec<JobView> {
        let now = self.clock.now_unix();
        let g = self.lock();
        let mut v: Vec<JobView> = g.jobs.iter().map(|e| self.view(e, now)).collect();
        v.sort_by_key(|j| match j.state {
            JobState::Waiting => 0,
            JobState::Running => 1,
            JobState::Idle => 2,
            JobState::Paused => 3,
        });
        v
    }

    /// `Response::Jobs` for the list.
    pub fn list_response(&self) -> Response {
        Response::Jobs(self.list())
    }

    fn with_job<T>(&self, id: Uuid, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut g = self.lock();
        g.jobs.iter_mut().find(|e| e.stored.id == id).map(f)
    }

    /// Makes a job from a confirmed card. Refused past [`MAX_JOBS`].
    pub fn create(&self, spec: JobSpec) -> Response {
        let spec = match validate(&spec) {
            Ok(s) => s,
            Err(message) => return refused(message),
        };
        let now = self.clock.now_unix();
        {
            let mut g = self.lock();
            if g.jobs.len() >= MAX_JOBS {
                return refused(format!(
                    "That is as many standing jobs as I keep ({MAX_JOBS}). Delete one first."
                ));
            }
            g.jobs.push(Entry {
                stored: Stored {
                    id: Uuid::new_v4(),
                    spec,
                    paused: false,
                    builtin: None,
                    created_unix: now,
                    resumed_unix: 0,
                    last_run_unix: None,
                    day: 0,
                    runs_today: 0,
                    status: String::new(),
                    failed: false,
                },
                rt: Rt::default(),
            });
        }
        self.save();
        self.wake.notify_one();
        self.list_response()
    }

    pub fn pause(&self, id: Uuid) -> Response {
        match self.with_job(id, |e| e.stored.paused = true) {
            Some(()) => {
                self.save();
                self.list_response()
            }
            None => no_such_job(),
        }
    }

    pub fn resume(&self, id: Uuid) -> Response {
        let now = self.clock.now_unix();
        match self.with_job(id, |e| {
            e.stored.paused = false;
            // A job that was off for a while does not replay what it missed.
            e.stored.resumed_unix = now;
        }) {
            Some(()) => {
                self.save();
                self.wake.notify_one();
                self.list_response()
            }
            None => no_such_job(),
        }
    }

    /// Deletes a job. The built-in brief can only be paused.
    pub fn delete(&self, id: Uuid) -> Response {
        if id == BRIEF_ID {
            return refused("The morning brief can only be turned off, not deleted.".into());
        }
        {
            let mut g = self.lock();
            let before = g.jobs.len();
            g.jobs.retain(|e| e.stored.id != id);
            if g.jobs.len() == before {
                drop(g);
                return no_such_job();
            }
        }
        self.save();
        self.list_response()
    }

    /// Puts a job on `schedule` (the answer to a suggestion's Make). A run
    /// it missed before now is not made up. The brief keeps its own.
    pub fn set_schedule(&self, id: Uuid, schedule: JobSchedule) -> Response {
        if id == BRIEF_ID {
            return refused("The morning brief keeps its own time.".into());
        }
        match &schedule {
            JobSchedule::Daily { at } | JobSchedule::Weekly { at, .. }
                if parse_at(at).is_none() =>
            {
                return refused(
                    "I couldn't read that time. Use hours and minutes, like 18:00.".into(),
                );
            }
            _ => {}
        }
        let now = self.clock.now_unix();
        match self.with_job(id, |e| {
            e.stored.spec.schedule = schedule;
            e.stored.resumed_unix = now;
        }) {
            Some(()) => {
                self.save();
                self.wake.notify_one();
                self.list_response()
            }
            None => no_such_job(),
        }
    }

    /// A job's name, while it exists.
    pub fn name_of(&self, id: Uuid) -> Option<String> {
        self.lock()
            .jobs
            .iter()
            .find(|e| e.stored.id == id)
            .map(|e| e.stored.spec.name.clone())
    }

    /// Asks for one run now, whatever the schedule says.
    pub fn run_now(&self, id: Uuid) -> Response {
        match self.with_job(id, |e| {
            if e.rt.running.is_some() {
                false
            } else {
                e.rt.requested = true;
                true
            }
        }) {
            Some(true) => {
                self.wake.notify_one();
                self.list_response()
            }
            Some(false) => refused("That job is already running.".into()),
            None => no_such_job(),
        }
    }

    /// The jobs to start now, marked running. At most [`MAX_RUNNING`] run at
    /// once; a due job that has to wait stays due.
    pub fn take_due(&self) -> Vec<DueRun> {
        let now = self.clock.now_unix();
        let day = self.day_of(now);
        let mut out = Vec::new();
        let mut g = self.lock();
        let mut running = g.jobs.iter().filter(|e| e.rt.running.is_some()).count();
        for e in g.jobs.iter_mut() {
            if running >= MAX_RUNNING {
                break;
            }
            if e.rt.running.is_some() {
                continue;
            }
            let s = &mut e.stored;
            if s.day != day {
                s.day = day;
                s.runs_today = 0;
            }
            let brief = s.builtin.as_deref() == Some(BRIEF);
            let first = brief && s.last_run_unix.is_none();
            let requested = e.rt.requested;
            let due = requested
                || (!s.paused && e.rt.waiting.is_none() && {
                    let gap_ok = s.last_run_unix.is_none_or(|t| now - t >= MIN_GAP_SECS);
                    let window = match s.spec.schedule {
                        JobSchedule::Weekly { .. } => CATCH_UP_WEEKLY_SECS,
                        _ => CATCH_UP_DAILY_SECS,
                    };
                    let scheduled =
                        match latest_occurrence_across_changes(&s.spec.schedule, now, |t| {
                            self.clock.utc_offset(t)
                        }) {
                            Some(occ) => {
                                let basis = s
                                    .last_run_unix
                                    .unwrap_or(0)
                                    .max(s.created_unix)
                                    .max(s.resumed_unix);
                                occ > basis && now - occ < window
                            }
                            None => false,
                        };
                    gap_ok && (scheduled || first)
                });
            if !due {
                continue;
            }
            if !requested && s.runs_today >= MAX_RUNS_PER_DAY {
                continue;
            }
            e.rt.requested = false;
            s.runs_today += 1;
            s.last_run_unix = Some(now);
            running += 1;
            let run = Uuid::new_v4();
            let stop = Arc::new(StopFlag::default());
            e.rt.running = Some(RunRt {
                stop: stop.clone(),
                run,
                step: 1,
                of: 3,
                status: "Getting started".into(),
                started: Instant::now(),
            });
            out.push(DueRun {
                id: s.id,
                run,
                spec: s.spec.clone(),
                brief,
                first,
                stop,
            });
        }
        drop(g);
        if !out.is_empty() {
            self.save();
        }
        out
    }

    /// "Stop all jobs": pauses every job's schedule, tells every running run
    /// to stop at its next step, and forgets any approval a job waited on.
    /// Returns how many jobs there are and how many runs were running.
    pub fn stop_all(&self) -> (u32, u32) {
        let (mut jobs, mut runs) = (0, 0);
        {
            let mut g = self.lock();
            for e in g.jobs.iter_mut() {
                jobs += 1;
                e.stored.paused = true;
                e.rt.requested = false;
                e.rt.waiting = None;
                if let Some(r) = &e.rt.running {
                    r.stop.stop();
                    runs += 1;
                }
            }
        }
        self.save();
        (jobs, runs)
    }

    /// A running job's step and a line about it.
    pub fn progress(&self, id: Uuid, step: u32, status: &str) {
        self.with_job(id, |e| {
            if let Some(r) = &mut e.rt.running {
                r.step = step.min(r.of);
                r.status = clean(status, ITEM_MAX);
            }
        });
    }

    /// A run ended: `failed` says how, `status` is the line the rail keeps.
    pub fn finish(&self, id: Uuid, status: &str, failed: bool) {
        self.with_job(id, |e| {
            e.rt.running = None;
            e.stored.status = clean(status, ITEM_MAX);
            e.stored.failed = failed;
        });
        self.save();
    }

    /// A run ended on a question: the job is waiting for `approval`.
    pub fn wait_for(&self, id: Uuid, approval: Uuid) {
        self.with_job(id, |e| {
            e.rt.running = None;
            e.rt.waiting = Some(approval);
            e.stored.status = "Waiting for your OK".into();
        });
    }

    /// Stops runs that have gone on past [`RUN_TIMEOUT`]; their ids.
    pub fn overdue(&self) -> Vec<(Uuid, Uuid)> {
        let g = self.lock();
        g.jobs
            .iter()
            .filter_map(|e| {
                e.rt.running
                    .as_ref()
                    .filter(|r| r.started.elapsed() > RUN_TIMEOUT)
                    .map(|r| (e.stored.id, r.run))
            })
            .collect()
    }

    /// An event from the stream: an approval a job waited on settled. The
    /// job's id, and the words to post.
    pub fn observe(&self, r: &Response) -> Option<(Uuid, String)> {
        let Response::ApprovalSettled { id, message, .. } = r else {
            return None;
        };
        let out = self.with_job_waiting(*id)?;
        self.with_job(out, |e| {
            e.rt.waiting = None;
            e.stored.status = clean(message, ITEM_MAX);
        });
        self.save();
        Some((out, message.clone()))
    }

    fn with_job_waiting(&self, approval: Uuid) -> Option<Uuid> {
        self.lock()
            .jobs
            .iter()
            .find(|e| e.rt.waiting == Some(approval))
            .map(|e| e.stored.id)
    }

    /// Jobs whose last run failed (for the brief), their name and status.
    fn failures(&self) -> Vec<(String, String)> {
        self.lock()
            .jobs
            .iter()
            .filter(|e| e.stored.failed && e.stored.builtin.is_none())
            .map(|e| (e.stored.spec.name.clone(), e.stored.status.clone()))
            .collect()
    }

    /// The brief's bullets, from what is known right now: running jobs,
    /// waiting approvals and failures. Nothing else, and nothing guessed (the
    /// first brief adds, once, that no calendar is connected).
    pub fn brief_lines(&self, pending_approvals: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for j in self.list() {
            if j.builtin.is_some() {
                continue;
            }
            if j.state == JobState::Running {
                let what = if j.status.is_empty() {
                    "working"
                } else {
                    &j.status
                };
                lines.push(format!("{} is running: {what}.", j.spec.name));
            }
        }
        if pending_approvals > 0 {
            lines.push(if pending_approvals == 1 {
                "1 thing needs your OK before I go on.".into()
            } else {
                format!("{pending_approvals} things need your OK before I go on.")
            });
        }
        for (name, why) in self.failures() {
            if why.is_empty() {
                lines.push(format!("{name} didn't finish last time."));
            } else {
                lines.push(format!("{name} didn't finish last time: {why}"));
            }
        }
        lines
    }

    /// Wait for a reason to look again (a job made, a run asked for) or
    /// [`TICK`].
    pub async fn sleep(&self) {
        let _ = tokio::time::timeout(TICK, self.wake.notified()).await;
    }

    /// Wake the scheduler now.
    pub fn poke(&self) {
        self.wake.notify_one();
    }
}

fn refused(message: String) -> Response {
    Response::Refused {
        message,
        place: None,
    }
}

fn no_such_job() -> Response {
    refused("I don't have that job any more.".into())
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::text::write_atomic(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// The words a job's run is given: the job, what it may touch, what to ask
/// first, what never to do. The person's own text; the scope is enforced by
/// agentd, not by these words.
pub fn job_prompt(spec: &JobSpec) -> String {
    let mut t = format!(
        "You are running a standing job for the person, on their computer. Job: {}.\nWhat to do: {}\n",
        spec.name, spec.what
    );
    if !spec.does.is_empty() {
        t.push_str(&format!("It does: {}\n", spec.does));
    }
    if !spec.asks_first.is_empty() {
        t.push_str(&format!(
            "Ask first before: {}.\n",
            spec.asks_first.join("; ")
        ));
    }
    if !spec.never.is_empty() {
        t.push_str(&format!("Never: {}.\n", spec.never.join("; ")));
    }
    t.push_str(
        "Answer in a few short, plain sentences. If you can't do it with the tools you have, say so plainly.",
    );
    t
}

impl Service {
    #[allow(clippy::too_many_arguments)]
    fn publish_job(
        &self,
        id: Uuid,
        run: Uuid,
        kind: JobEventKind,
        text: String,
        lines: Vec<String>,
        step: Option<(u32, u32)>,
        approval: Option<Uuid>,
    ) {
        self.events.publish(Response::JobEvent {
            id,
            run,
            kind,
            text,
            lines,
            step: step.map(|s| s.0),
            of: step.map(|s| s.1),
            approval,
        });
    }

    pub(crate) fn publish_jobs(&self) {
        self.events.publish(self.jobs.list_response());
    }

    /// Runs one due job to its end (or its question) and reports it.
    pub async fn run_job(&self, due: DueRun) {
        let (id, run) = (due.id, due.run);
        self.publish_job(
            id,
            run,
            JobEventKind::Started,
            due.spec.name.clone(),
            vec![],
            Some((1, 3)),
            None,
        );
        self.publish_jobs();
        if due.brief {
            self.jobs.progress(id, 2, "Looking at what is going on");
            let mut lines = self.jobs.brief_lines(self.executor.pending_count());
            let text = if lines.is_empty() {
                BRIEF_NOTHING
            } else {
                BRIEF_SOME
            }
            .to_owned();
            // Said once, on the very first brief: no calendar is connected.
            if due.first {
                lines.push(NO_CALENDAR.into());
            }
            let status = "Made today's brief".to_owned();
            self.jobs.finish(id, &status, false);
            self.publish_job(
                id,
                run,
                JobEventKind::Brief,
                text,
                lines,
                Some((3, 3)),
                None,
            );
            self.publish_jobs();
            return;
        }
        let scope = scope_prefixes(&due.spec.looks_at);
        let prompt = job_prompt(&due.spec);
        let progress = |r: Response| {
            if let Response::Working { place } = r {
                let line = match place {
                    None => "Reading the job",
                    Some(pikko_ipc::Where::Device) => "Working on this computer",
                    Some(pikko_ipc::Where::Cloud) => "Working in the cloud",
                };
                let step = if place.is_some() { 2 } else { 1 };
                self.jobs.progress(id, step, line);
                self.publish_job(
                    id,
                    run,
                    JobEventKind::Progress,
                    line.into(),
                    vec![],
                    Some((step, 3)),
                    None,
                );
            }
        };
        // Every change this run makes (now, or when an approval is answered
        // later) is written to the journal under this run.
        let ctx = crate::journal::RunCtx {
            run,
            job: Some(id),
            label: due.spec.name.clone(),
        };
        // Agent mode: a job with a grant runs what is inside it without
        // asking. With agent mode off (no journal) a grant is ignored.
        let active = match (&self.journal, &due.spec.grant) {
            (Some(j), Some(g)) => j.home().map(|home| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                crate::grant::ActiveGrant::new(g, home, j.dir(), now)
            }),
            _ => None,
        };
        let work = crate::journal::RUN.scope(
            ctx,
            STOP.scope(
                due.stop.clone(),
                self.ask_scoped(&prompt, Default::default(), Some(&scope), &progress),
            ),
        );
        let answer = tokio::time::timeout(RUN_TIMEOUT, async {
            match active {
                Some(a) => crate::grant::ACTIVE.scope(a, work).await,
                None => work.await,
            }
        })
        .await;
        if let Some(j) = &self.journal {
            j.end_run(run);
        }
        if due.stop.is_stopped() {
            // "Stop all jobs": whatever the run was doing is closed into its
            // review, and a question it ended on is not left waiting.
            self.executor.decline_job_approvals(Some(id));
            let why = "You stopped this job. What it already did is in its review.";
            self.jobs.finish(id, "Stopped by you", false);
            self.publish_job(
                id,
                run,
                JobEventKind::Result,
                why.into(),
                vec![],
                None,
                None,
            );
            self.publish_jobs();
            return;
        }
        match answer {
            Err(_) => {
                let why = "It took too long, so I stopped it.";
                self.jobs.finish(id, why, true);
                self.publish_job(
                    id,
                    run,
                    JobEventKind::Failed,
                    why.into(),
                    vec![],
                    None,
                    None,
                );
            }
            Ok(Response::Done { message, .. }) => {
                self.jobs.finish(id, &first_line(&message), false);
                let result = message.clone();
                self.publish_job(
                    id,
                    run,
                    JobEventKind::Result,
                    message,
                    vec![],
                    Some((3, 3)),
                    None,
                );
                self.after_result(id, &due.spec, &result);
            }
            Ok(Response::NeedsApproval {
                id: approval,
                summary,
                details,
                not_run,
                approve_label,
                place,
            }) => {
                self.jobs.wait_for(id, approval);
                // The executor's own question, as a computer-control session
                // asks one: any client may answer it.
                self.events.publish(Response::NeedsApproval {
                    id: approval,
                    summary: summary.clone(),
                    details,
                    not_run,
                    approve_label,
                    place,
                });
                self.publish_job(
                    id,
                    run,
                    JobEventKind::Question,
                    summary,
                    vec![],
                    Some((3, 3)),
                    Some(approval),
                );
            }
            Ok(Response::Refused { message, .. } | Response::Error { message }) => {
                self.jobs.finish(id, &first_line(&message), true);
                self.publish_job(id, run, JobEventKind::Failed, message, vec![], None, None);
            }
            Ok(_) => {
                let why = "I didn't get an answer I could use.";
                self.jobs.finish(id, why, true);
                self.publish_job(
                    id,
                    run,
                    JobEventKind::Failed,
                    why.into(),
                    vec![],
                    None,
                    None,
                );
            }
        }
        self.publish_jobs();
    }

    /// A run ended with `result`: it goes into the made app this job fills
    /// (if the person agreed to one), the run is counted (when suggestions
    /// are on), and an offer, if one is due, comes right after the result.
    fn after_result(&self, id: Uuid, spec: &JobSpec, result: &str) {
        if let (Some(app), Some(store)) = (self.repeats.feed_for(id), &self.made_apps)
            && let Err(e) = crate::repeats::feed_app(store, &app, self.jobs.now(), result)
        {
            eprintln!("agentd: a job's result not put into its app: {}", e.words());
        }
        let facts = crate::repeats::RunFacts {
            job: id,
            name: &spec.name,
            schedule: &spec.schedule,
            brief: id == BRIEF_ID,
        };
        if let Some(offer) = self.repeats.after_run(&facts, self.apps_possible()) {
            self.events.publish(Response::Offer(offer));
        }
    }

    /// The scheduler's one pass: runs that went on too long are stopped,
    /// then due jobs start (not while locked or in safe mode).
    pub fn start_due_jobs(self: &Arc<Self>) {
        for (id, run) in self.jobs.overdue() {
            let why = "It took too long, so I stopped it.";
            self.jobs.finish(id, why, true);
            self.publish_job(
                id,
                run,
                JobEventKind::Failed,
                why.into(),
                vec![],
                None,
                None,
            );
        }
        if self.lock.locked() || self.executor.is_safe_mode() {
            return;
        }
        for due in self.jobs.take_due() {
            let svc = self.clone();
            tokio::spawn(async move { svc.run_job(due).await });
        }
    }
}

fn first_line(s: &str) -> String {
    clean(s.lines().next().unwrap_or_default(), ITEM_MAX)
}

/// Runs the scheduler and the approvals watcher for `service` until the
/// process ends: every [`TICK`] (or when poked) due jobs start, and a job
/// waiting on an approval hears how it ended.
pub fn spawn_scheduler(service: Arc<Service>) {
    let mut rx = service.events.subscribe();
    let watcher = service.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(r) => {
                    // An app made for a suggestion: its job fills it from now on.
                    let _ = watcher.repeats.observe(&r);
                    if let Some((id, message)) = watcher.jobs.observe(&r) {
                        watcher.publish_job(
                            id,
                            Uuid::new_v4(),
                            JobEventKind::Result,
                            message,
                            vec![],
                            None,
                            None,
                        );
                        watcher.publish_jobs();
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
    });
    tokio::spawn(async move {
        loop {
            service.start_due_jobs();
            service.jobs.sleep().await;
        }
    });
}
