//! Standing jobs on the nights the clocks change: a daily job runs once a
//! day on the wall clock, including the night an hour is repeated, and a
//! job set inside the hour that is skipped is not lost.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use pikko_agent::ipc::{JobSchedule, JobSpec, Response, Scope};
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

/// The instants a daily job at `hh:mm` should run in [from, to]: the first
/// time the wall clock reaches that time on each local date (so the first of
/// a repeated hour, and the moment the clocks jump over a skipped one).
fn expected(z: &Zone, hh: i64, mm: i64, from: i64, to: i64) -> Vec<i64> {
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

/// Every minute from `from` to `to`, when the job runs.
fn runs(z: &Arc<Zone>, hh: i64, mm: i64, from: i64, to: i64) -> Vec<i64> {
    z.now.store(from, SeqCst);
    let m = JobManager::with_clock(z.clone());
    assert!(matches!(
        m.create(spec(&format!("{hh:02}:{mm:02}"))),
        Response::Jobs(_)
    ));
    let mut out = Vec::new();
    let mut t = from;
    while t <= to {
        z.now.store(t, SeqCst);
        for d in m.take_due() {
            if d.spec.name == "J" {
                out.push(t);
                m.finish(d.id, "Done.", false);
            } else {
                m.finish(d.id, "Done.", false);
            }
        }
        t += 60;
    }
    out
}

fn check(z: Arc<Zone>, hh: i64, mm: i64, around: i64) {
    let from = around - 86400; // a day before the change
    let to = around + 3 * 86400;
    let want = expected(&z, hh, mm, from, to);
    assert!(want.len() >= 3, "{want:?}");
    let got = runs(&z, hh, mm, from, to);
    assert_eq!(got, want, "{hh:02}:{mm:02}");
}

#[test]
fn london_job_in_the_repeated_hour_runs_once_that_night() {
    let z = london();
    let back = z.back;
    // 01:30 happens twice: 00:30 UTC and 01:30 UTC. Only the first runs.
    let want = expected(&z, 1, 30, back - 86400, back + 3 * 86400);
    assert!(want.contains(&(back - 1800)), "{want:?}");
    assert!(!want.contains(&(back + 1800)));
    check(z, 1, 30, back);
}

#[test]
fn new_york_job_in_the_repeated_hour_runs_once_that_night() {
    let z = new_york();
    let back = z.back;
    check(z, 1, 30, back);
}

#[test]
fn a_job_in_the_skipped_hour_is_not_lost() {
    let z = london();
    let fwd = z.fwd;
    // 01:30 doesn't exist on the night the clocks go forward: it runs when they jump.
    let want = expected(&z, 1, 30, fwd - 86400, fwd + 3 * 86400);
    assert!(want.contains(&fwd), "{want:?}");
    check(z, 1, 30, fwd);
    let z = new_york();
    let fwd = z.fwd;
    check(z, 2, 30, fwd);
}

#[test]
fn an_eight_oclock_job_is_unchanged_on_both_nights() {
    for z in [london(), new_york()] {
        let (fwd, back) = (z.fwd, z.back);
        check(z.clone(), 8, 0, fwd);
        check(z, 8, 0, back);
    }
}

#[test]
fn midnight_and_late_evening_jobs_are_unchanged_too() {
    for z in [london(), new_york()] {
        let (fwd, back) = (z.fwd, z.back);
        for (h, m) in [(0, 30), (23, 30), (12, 0)] {
            check(z.clone(), h, m, fwd);
            check(z.clone(), h, m, back);
        }
    }
}

/// Chile 2026 (the clocks go forward at midnight local, 6 September) and
/// Lord Howe Island (forward by half an hour, 4 October 02:00 local).
fn santiago() -> Arc<Zone> {
    Arc::new(Zone {
        now: AtomicI64::new(0),
        fwd: at(2026, 9, 6, 0, 0, -4 * 3600),
        back: at(2027, 4, 4, 0, 0, -3 * 3600),
        winter: -4 * 3600,
        summer: -3 * 3600,
    })
}

fn lord_howe() -> Arc<Zone> {
    Arc::new(Zone {
        now: AtomicI64::new(0),
        fwd: at(2026, 10, 4, 2, 0, 10 * 3600 + 1800),
        back: at(2027, 4, 4, 2, 0, 11 * 3600),
        winter: 10 * 3600 + 1800,
        summer: 11 * 3600,
    })
}

/// A job made a few minutes before the clocks jump over its time still runs,
/// once, as they jump.
#[test]
fn a_job_made_just_before_the_jump_over_its_time_runs_at_the_jump() {
    let cases: [(&str, Arc<Zone>, i64, i64); 5] = [
        ("London", london(), 1, 30),
        ("New York", new_york(), 2, 30),
        ("Santiago", santiago(), 0, 30),
        ("Lord Howe 02:00", lord_howe(), 2, 0),
        ("Lord Howe 02:15", lord_howe(), 2, 15),
    ];
    for (name, z, h, m) in cases {
        let fwd = z.fwd;
        for minutes_before in [1, 15, 29] {
            let got = runs(&z, h, m, fwd - minutes_before * 60, fwd + 3 * 3600);
            assert_eq!(got, vec![fwd], "{name} made {minutes_before} min before");
        }
    }
}
