//! The next run a standing job shows is the run that will really happen, minute by minute, on and
//! around the nights the clocks change. A job runs at the first moment the clock reads its time
//! (the first of an hour that happens twice), and a time the clocks skip runs once, as they jump.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use pikko_agent::ipc::{JobSchedule, JobSpec, JobView, Response, Scope};
use pikko_agent::standing::{Clock, JobManager};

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

/// A zone with summer time from `fwd` (unix) up to `back`.
struct Zone {
    now: AtomicI64,
    fwd: i64,
    back: i64,
    winter: i64,
    summer: i64,
}

impl Zone {
    fn offset_at(&self, t: i64) -> i64 {
        if (self.fwd..self.back).contains(&t) {
            self.summer
        } else {
            self.winter
        }
    }
}

impl Clock for Zone {
    fn now_unix(&self) -> i64 {
        self.now.load(SeqCst)
    }
    fn utc_offset(&self, unix: i64) -> i64 {
        self.offset_at(unix)
    }
}

/// Europe/London 2026: clocks go forward 29 March 01:00 UTC, back 25 October 01:00 UTC.
fn london() -> Arc<Zone> {
    Arc::new(Zone {
        now: AtomicI64::new(0),
        fwd: at(2026, 3, 29, 1, 0, 0),
        back: at(2026, 10, 25, 1, 0, 0),
        winter: 0,
        summer: 3600,
    })
}

/// America/New_York 2026: forward 8 March 02:00 local, back 1 November 02:00 local.
fn new_york() -> Arc<Zone> {
    Arc::new(Zone {
        now: AtomicI64::new(0),
        fwd: at(2026, 3, 8, 2, 0, -5 * 3600),
        back: at(2026, 11, 1, 2, 0, -4 * 3600),
        winter: -5 * 3600,
        summer: -4 * 3600,
    })
}

fn spec(at: &str) -> JobSpec {
    JobSpec {
        name: "J".into(),
        what: "Tidy the Downloads folder.".into(),
        schedule: JobSchedule::Daily { at: at.into() },
        looks_at: vec![Scope::Files],
        does: "Finds old installers".into(),
        asks_first: vec!["Deleting anything".into()],
        never: vec!["Touching Documents".into()],
        grant: None,
    }
}

/// The instants a daily job at `hh:mm` runs in (from, to]: the first time the wall clock reaches
/// that time on each local date, and the moment the clocks jump over a time they skip. This is what
/// `take_due` does, minute by minute.
fn runs(z: &Zone, hh: i64, mm: i64, from: i64, to: i64) -> Vec<i64> {
    let local = |t: i64| t + z.offset_at(t);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut t = from + 60;
    while t <= to {
        let d = local(t).div_euclid(86400);
        let target = d * 86400 + hh * 3600 + mm * 60;
        if local(t) >= target && local(t - 60) < target && seen.insert(d) {
            out.push(t);
        }
        t += 60;
    }
    out
}

fn shown(m: &JobManager) -> Option<u64> {
    let all: Vec<JobView> = match m.list_response() {
        Response::Jobs(j) => j,
        other => panic!("{other:?}"),
    };
    all.into_iter()
        .find(|j| j.spec.name == "J")
        .unwrap()
        .next_run_unix
}

/// Every minute from a day before the change to two days after it: the time shown is the first
/// run after that minute.
fn check(z: Arc<Zone>, hh: i64, mm: i64, around: i64) {
    let (from, to) = (around - 86400, around + 2 * 86400);
    // The oracle looks a further day ahead, so the last minutes have an answer too.
    let want = runs(&z, hh, mm, from - 86400, to + 86400);
    assert!(want.len() >= 3, "{want:?}");
    z.now.store(from, SeqCst);
    let m = JobManager::with_clock(z.clone());
    assert!(matches!(
        m.create(spec(&format!("{hh:02}:{mm:02}"))),
        Response::Jobs(_)
    ));
    let mut t = from;
    while t <= to {
        z.now.store(t, SeqCst);
        let next = want.iter().copied().find(|&r| r > t).map(|r| r as u64);
        assert_eq!(
            shown(&m),
            next,
            "{hh:02}:{mm:02}, at {t} (local {})",
            t + z.offset_at(t)
        );
        t += 60;
    }
}

#[test]
fn the_time_shown_is_the_run_that_happens_when_clocks_go_back() {
    // 01:30 and 01:59 happen twice that night: only the first runs, so in the second pass the
    // next run is the following night's.
    for (hh, mm) in [(1, 30), (1, 59)] {
        let z = london();
        let back = z.back;
        check(z, hh, mm, back);
        let z = new_york();
        let back = z.back;
        check(z, hh, mm, back);
    }
}

#[test]
fn the_time_shown_is_the_jump_when_clocks_go_forward_over_it() {
    // London 01:30 and 01:59 don't exist on the night they go forward, and New York 02:30 doesn't:
    // the job runs as the clocks jump, and that is what is shown all day before.
    for (hh, mm) in [(1, 30), (1, 59)] {
        let z = london();
        let fwd = z.fwd;
        check(z, hh, mm, fwd);
    }
    let z = new_york();
    let fwd = z.fwd;
    check(z, 2, 30, fwd);
}

#[test]
fn an_eight_oclock_job_shows_the_same_time_on_both_nights() {
    for z in [london(), new_york()] {
        let (fwd, back) = (z.fwd, z.back);
        check(z.clone(), 8, 0, fwd);
        check(z, 8, 0, back);
    }
}
