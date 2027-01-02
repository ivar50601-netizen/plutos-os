//! Suggestions for repeated jobs (plutos-os #94, slice 1): the counter, the
//! rules and their day edges, the offers in the event stream, the answers,
//! and a job filling one made app's data folder.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pikko_agent::genapp::{Capability, Files, Manifest, Store};
use pikko_agent::ipc::{
    JobSchedule, JobSpec, OfferChoice, OfferKind, OfferView, Request, Response, Scope, Settled,
    Weekday,
};
use pikko_agent::model::{ChatClient, ModelChooser, ModelError, Msg, Reply, SpendTracker};
use pikko_agent::repeats::{
    self, DEVICE_ONLY_NOTE, MAX_RESULTS, MAX_SEEN, RESULTS_KEY, Repeats, RunFacts,
};
use pikko_agent::secrets::MemoryStore;
use pikko_agent::service::Service;
use pikko_agent::standing::{Clock, JobManager};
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

/// A clock whose offset changes at `switch` (summer time), from `before`
/// to `after`.
struct TestClock {
    now: AtomicI64,
    before: i64,
    after: i64,
    switch: i64,
}

impl TestClock {
    fn fixed(now: i64, off: i64) -> Arc<TestClock> {
        TestClock::summer(now, off, off, i64::MAX)
    }
    fn summer(now: i64, before: i64, after: i64, switch: i64) -> Arc<TestClock> {
        Arc::new(TestClock {
            now: AtomicI64::new(now),
            before,
            after,
            switch,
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
    fn utc_offset(&self, t: i64) -> i64 {
        if t < self.switch {
            self.before
        } else {
            self.after
        }
    }
}

const IST: i64 = 5 * 3600 + 1800;

struct Words;

#[async_trait]
impl ChatClient for Words {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text("Three bills, 412 in all.".into()))
    }
}

/// `apps.make` as the store would answer: it asks first, then names the app.
struct FakeMake(Arc<Mutex<Vec<Value>>>);

#[async_trait]
impl Tool for FakeMake {
    fn name(&self) -> &'static str {
        "apps.make"
    }
    fn action(&self) -> &'static str {
        "apps.make"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    /// A made app is taken back in Apps (as the store's own undo does).
    fn own_undo(&self) -> bool {
        true
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: "apps.make".into(),
            summary: "Make an app".into(),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        self.0.lock().unwrap().push(args.clone());
        Ok(Outcome::Done {
            message: "I made it.".into(),
            result: Some(json!({"id": "bills", "name": "Bills", "version": 1})),
        })
    }
}

struct Rig {
    svc: Arc<Service>,
    clock: Arc<TestClock>,
    made: Arc<Mutex<Vec<Value>>>,
    store: Arc<Store>,
    _tmp: tempfile::TempDir,
}

fn rig_with(clock: Arc<TestClock>, repeats: Option<Arc<Repeats>>) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let made = Arc::new(Mutex::new(Vec::new()));
    let mut reg = Registry::new();
    reg.register(Box::new(FakeMake(made.clone())));
    let store = Arc::new(Store::new(tmp.path().join("apps")));
    let svc = Service::new(
        Executor::new(
            Policy::defaults(),
            reg,
            Box::new(FallbackUndo::new(tmp.path().join("staging"))),
        ),
        ModelChooser::new(
            Arc::new(Words),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(pikko_agent::lock::NeverLocked),
    )
    .with_made_apps(store.clone())
    .with_jobs(JobManager::with_clock(clock.clone()))
    .with_repeats(repeats.unwrap_or_else(|| Repeats::in_memory(clock.clone())));
    Rig {
        svc: Arc::new(svc),
        clock,
        made,
        store,
        _tmp: tmp,
    }
}

fn rig() -> Rig {
    rig_with(TestClock::fixed(at(2026, 12, 1, 9, 0, IST), IST), None)
}

fn spec(name: &str, schedule: JobSchedule) -> JobSpec {
    JobSpec {
        name: name.into(),
        what: "Add up the three bills.".into(),
        schedule,
        looks_at: vec![Scope::Documents],
        does: "Adds them up".into(),
        asks_first: vec![],
        never: vec![],
        grant: None,
    }
}

fn job(r: &Rig, name: &str, schedule: JobSchedule) -> Uuid {
    match r.svc.jobs.create(spec(name, schedule)) {
        Response::Jobs(list) => list.iter().find(|j| j.spec.name == name).unwrap().id,
        other => panic!("{other:?}"),
    }
}

fn drain(rx: &mut tokio::sync::broadcast::Receiver<Response>) -> Vec<Response> {
    let mut v = Vec::new();
    while let Ok(r) = rx.try_recv() {
        v.push(r);
    }
    v
}

/// Runs job `id` once at `t` (the brief too, if it is due) and returns the
/// events.
async fn run_at(r: &Rig, id: Uuid, t: i64) -> Vec<Response> {
    r.clock.set(t);
    r.svc.jobs.run_now(id);
    let mut rx = r.svc.events.subscribe();
    for due in r.svc.jobs.take_due() {
        r.svc.run_job(due).await;
    }
    drain(&mut rx)
}

fn offers(v: &[Response]) -> Vec<OfferView> {
    v.iter()
        .filter_map(|r| match r {
            Response::Offer(o) => Some(o.clone()),
            _ => None,
        })
        .collect()
}

fn on(r: &Rig) {
    r.svc.repeats.set_on(true);
}

// ------------------------------------------------------------ the switch

#[tokio::test]
async fn off_by_default_nothing_is_counted_or_offered() {
    let r = rig();
    let id = job(&r, "Bills", JobSchedule::Manual);
    for d in 1..=5 {
        let ev = run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await;
        assert!(offers(&ev).is_empty(), "day {d}");
    }
    match r.svc.handle(Request::Repeats).await {
        Response::Repeats(v) => {
            assert!(!v.on);
            assert!(v.noticed.is_empty(), "{v:?}");
        }
        other => panic!("{other:?}"),
    }
    // Turned on later, the days before don't count.
    on(&r);
    let ev = run_at(&r, id, at(2026, 12, 6, 9, 0, IST)).await;
    assert!(offers(&ev).is_empty());
}

#[tokio::test]
async fn the_switch_is_a_feature_and_answers_with_the_view() {
    let r = rig();
    match r.svc.handle(Request::Status).await {
        Response::Status(s) => assert!(s.features.iter().any(|f| f == "repeat_offers")),
        other => panic!("{other:?}"),
    }
    match r.svc.handle(Request::RepeatsSet { on: true }).await {
        Response::Repeats(v) => assert!(v.on),
        other => panic!("{other:?}"),
    }
    match r.svc.handle(Request::RepeatsSet { on: false }).await {
        Response::Repeats(v) => assert!(!v.on),
        other => panic!("{other:?}"),
    }
}

// ------------------------------------------------------------ the ladder

#[tokio::test]
async fn a_job_run_by_hand_on_three_days_is_offered_a_schedule_right_after_its_result() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    // Twice on the first day is still one day.
    assert!(offers(&run_at(&r, id, at(2026, 12, 1, 9, 0, IST)).await).is_empty());
    assert!(offers(&run_at(&r, id, at(2026, 12, 1, 9, 30, IST)).await).is_empty());
    assert!(offers(&run_at(&r, id, at(2026, 12, 2, 9, 0, IST)).await).is_empty());
    let ev = run_at(&r, id, at(2026, 12, 3, 9, 15, IST)).await;
    let o = offers(&ev);
    assert_eq!(o.len(), 1, "{ev:?}");
    assert_eq!(o[0].kind, OfferKind::Schedule);
    assert_eq!(o[0].job, id);
    assert!(o[0].text.contains("\u{201c}Bills\u{201d}"), "{}", o[0].text);
    assert!(o[0].text.contains("3 days"), "{}", o[0].text);
    assert!(o[0].text.contains("every day at 09:00"), "{}", o[0].text);
    // Right after the run's result.
    let result = ev
        .iter()
        .position(|e| {
            matches!(e, Response::JobEvent { kind, id: j, .. }
                if *kind == pikko_agent::ipc::JobEventKind::Result && *j == id)
        })
        .expect("a result");
    let offer = ev
        .iter()
        .position(|e| matches!(e, Response::Offer(_)))
        .unwrap();
    assert_eq!(offer, result + 1, "{ev:?}");
    // The offer's words hold no result.
    assert!(!o[0].text.contains("412"));
}

#[tokio::test]
async fn the_same_weekday_each_time_is_offered_a_weekly_schedule() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    // Sundays 6, 13 and 20 December 2026, around six in the evening.
    run_at(&r, id, at(2026, 12, 6, 18, 5, IST)).await;
    run_at(&r, id, at(2026, 12, 13, 18, 40, IST)).await;
    let o = offers(&run_at(&r, id, at(2026, 12, 20, 18, 10, IST)).await);
    assert_eq!(o.len(), 1);
    assert!(o[0].text.contains("every Sunday at 18:00"), "{}", o[0].text);
    // Make puts it on that schedule.
    let reply = r
        .svc
        .handle(Request::OfferAnswer {
            id: o[0].id,
            answer: OfferChoice::Make,
        })
        .await;
    assert!(matches!(reply, Response::Done { .. }), "{reply:?}");
    let listed = r.svc.jobs.list();
    let j = listed.iter().find(|j| j.id == id).unwrap();
    assert_eq!(
        j.spec.schedule,
        JobSchedule::Weekly {
            day: Weekday::Sun,
            at: "18:00".into()
        }
    );
    // Each offer is answered once.
    let again = r
        .svc
        .handle(Request::OfferAnswer {
            id: o[0].id,
            answer: OfferChoice::Make,
        })
        .await;
    assert!(matches!(again, Response::Refused { .. }), "{again:?}");
}

#[tokio::test]
async fn three_days_must_fall_within_twenty_eight() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    run_at(&r, id, at(2026, 12, 1, 9, 0, IST)).await;
    run_at(&r, id, at(2026, 12, 10, 9, 0, IST)).await;
    // 29 December is day 29 from the 1st: the 1st is out of the window.
    assert!(offers(&run_at(&r, id, at(2026, 12, 29, 9, 0, IST)).await).is_empty());
    // 6 January: the 10th, 29th and 6th are within 28 days.
    assert_eq!(
        offers(&run_at(&r, id, at(2027, 1, 6, 9, 0, IST)).await).len(),
        1
    );
}

#[tokio::test]
async fn days_are_local_days_across_midnight() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    // 23:59 and 00:01 local are two days; in UTC they are the same day.
    run_at(&r, id, at(2026, 12, 1, 23, 59, IST)).await;
    run_at(&r, id, at(2026, 12, 2, 0, 1, IST)).await;
    assert_eq!(
        offers(&run_at(&r, id, at(2026, 12, 2, 23, 0, IST)).await).len(),
        0,
        "only two local days so far"
    );
    assert_eq!(
        offers(&run_at(&r, id, at(2026, 12, 3, 0, 30, IST)).await).len(),
        1
    );
}

#[tokio::test]
async fn summer_time_starting_gives_one_day_per_calendar_day() {
    // Clocks go forward at 01:00 UTC on Sunday 28 March 2027 (UTC to UTC+1).
    let switch = at(2027, 3, 28, 1, 0, 0);
    let clock = TestClock::summer(at(2027, 3, 27, 0, 30, 0), 0, 3600, switch);
    let r = rig_with(clock, None);
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    // Saturday 00:30 local, then Sunday 00:30 local (still UTC), then
    // Sunday 23:30 local (UTC+1, so 22:30 UTC): Sunday is one day.
    run_at(&r, id, at(2027, 3, 27, 0, 30, 0)).await;
    run_at(&r, id, at(2027, 3, 28, 0, 30, 0)).await;
    let ev = run_at(&r, id, at(2027, 3, 28, 23, 30, 3600)).await;
    assert!(offers(&ev).is_empty(), "two days, not three");
    // Monday 00:15 local is 23:15 UTC on Sunday, but a new local day.
    let ev = run_at(&r, id, at(2027, 3, 29, 0, 15, 3600)).await;
    let o = offers(&ev);
    assert_eq!(o.len(), 1, "{ev:?}");
    assert!(o[0].text.contains("at 00:00"), "{}", o[0].text);
}

#[tokio::test]
async fn summer_time_ending_gives_one_day_for_the_long_day() {
    // Clocks go back at 01:00 UTC on Sunday 31 October 2027 (UTC+1 to UTC).
    let switch = at(2027, 10, 31, 1, 0, 0);
    let clock = TestClock::summer(at(2027, 10, 30, 12, 0, 3600), 3600, 0, switch);
    let r = rig_with(clock, None);
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    run_at(&r, id, at(2027, 10, 30, 12, 0, 3600)).await;
    // Sunday 00:30 local (UTC+1) and Sunday 23:30 local (UTC) are one day.
    run_at(&r, id, at(2027, 10, 31, 0, 30, 3600)).await;
    assert!(offers(&run_at(&r, id, at(2027, 10, 31, 23, 30, 0)).await).is_empty());
    assert_eq!(
        offers(&run_at(&r, id, at(2027, 11, 1, 8, 0, 0)).await).len(),
        1
    );
}

#[tokio::test]
async fn a_scheduled_job_is_offered_an_app_and_the_brief_never_anything() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Daily { at: "09:00".into() });
    let mut all = Vec::new();
    for d in 1..=3 {
        all.extend(run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await);
    }
    let o = offers(&all);
    assert_eq!(o.len(), 1, "{all:?}");
    assert_eq!(o[0].kind, OfferKind::App);
    assert_eq!(o[0].make_label, "Make it");
    assert!(
        o.iter().all(|o| o.job == id),
        "the brief ran too, never offered"
    );
}

#[tokio::test]
async fn with_this_device_only_no_app_is_offered_and_settings_says_why() {
    let r = rig();
    on(&r);
    r.svc.chooser.set_device_only(true);
    let id = job(&r, "Bills", JobSchedule::Daily { at: "09:00".into() });
    let mut all = Vec::new();
    for d in 1..=4 {
        all.extend(run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await);
    }
    assert!(offers(&all).is_empty());
    match r.svc.handle(Request::Repeats).await {
        Response::Repeats(v) => {
            assert_eq!(v.note, DEVICE_ONLY_NOTE);
            assert_eq!(v.noticed.len(), 1);
            assert_eq!(v.noticed[0].name, "Bills");
            assert_eq!(v.noticed[0].days, 4);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn at_most_one_offer_a_week() {
    let r = rig();
    on(&r);
    let a = job(&r, "Bills", JobSchedule::Manual);
    let b = job(&r, "Budget", JobSchedule::Manual);
    let mut got = Vec::new();
    for d in 1..=3 {
        got.extend(offers(&run_at(&r, a, at(2026, 12, d, 9, 0, IST)).await));
        got.extend(offers(&run_at(&r, b, at(2026, 12, d, 10, 0, IST)).await));
    }
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].job, a);
    // Six days later: still quiet. Seven: the other job's turn.
    assert!(offers(&run_at(&r, b, at(2026, 12, 9, 9, 0, IST)).await).is_empty());
    let o = offers(&run_at(&r, b, at(2026, 12, 10, 9, 0, IST)).await);
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].job, b);
}

// ------------------------------------------------------------ answers

#[tokio::test]
async fn not_now_quiets_that_job_for_four_weeks() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Manual);
    let mut o = Vec::new();
    for d in 1..=3 {
        o.extend(offers(&run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await));
    }
    let reply = r
        .svc
        .handle(Request::OfferAnswer {
            id: o[0].id,
            answer: OfferChoice::NotNow,
        })
        .await;
    assert!(matches!(reply, Response::Done { .. }));
    for d in [10, 17, 24, 30] {
        let ev = run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await;
        assert!(offers(&ev).is_empty(), "day {d}");
    }
    // 4 weeks after the 3rd is the 31st.
    assert_eq!(
        offers(&run_at(&r, id, at(2026, 12, 31, 9, 0, IST)).await).len(),
        1
    );
}

#[tokio::test]
async fn dont_suggest_again_is_kept_after_a_restart_until_clear() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pikko/repeats.json");
    let clock = TestClock::fixed(at(2026, 12, 1, 9, 0, IST), IST);
    let job_id = Uuid::new_v4();
    let schedule = JobSchedule::Manual;
    let facts = RunFacts {
        job: job_id,
        name: "Bills",
        schedule: &schedule,
        brief: false,
    };
    let first = Repeats::open(path.clone(), clock.clone());
    first.set_on(true);
    let mut offer = None;
    for d in 1..=3 {
        clock.set(at(2026, 12, d, 9, 0, IST));
        offer = offer.or(first.after_run(&facts, true));
    }
    let offer = offer.expect("an offer");
    first.answer(offer.id, OfferChoice::Never).unwrap();
    drop(first);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // The file holds the job's id and days, never its name or words.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("Bills"), "{text}");
    let again = Repeats::open(path.clone(), clock.clone());
    assert!(again.is_on());
    for d in 10..=20 {
        clock.set(at(2026, 12, d, 9, 0, IST));
        assert!(again.after_run(&facts, true).is_none(), "day {d}");
    }
    again.clear();
    assert!(again.is_on(), "Clear keeps the switch");
    let mut after = None;
    for d in 21..=23 {
        clock.set(at(2026, 12, d, 9, 0, IST));
        after = after.or(again.after_run(&facts, true));
    }
    assert!(after.is_some());
}

#[test]
fn a_damaged_file_is_moved_aside_and_starts_off() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("repeats.json");
    std::fs::write(&path, "{ not json").unwrap();
    let r = Repeats::open(path.clone(), TestClock::fixed(0, 0));
    assert!(!r.is_on());
    assert!(path.with_extension("json.bad").exists());
}

#[test]
fn turning_it_off_forgets_what_was_counted() {
    let clock = TestClock::fixed(at(2026, 12, 1, 9, 0, IST), IST);
    let rep = Repeats::in_memory(clock.clone());
    rep.set_on(true);
    let job = Uuid::new_v4();
    let schedule = JobSchedule::Manual;
    let facts = RunFacts {
        job,
        name: "Bills",
        schedule: &schedule,
        brief: false,
    };
    for d in 1..=2 {
        clock.set(at(2026, 12, d, 9, 0, IST));
        rep.after_run(&facts, true);
    }
    rep.set_on(false);
    rep.set_on(true);
    clock.set(at(2026, 12, 3, 9, 0, IST));
    assert!(
        rep.after_run(&facts, true).is_none(),
        "the two days were forgotten"
    );
    let v = rep.view(&|_| Some("Bills".into()), "");
    assert_eq!(v.noticed[0].days, 1);
}

#[test]
fn the_counter_keeps_at_most_500_days_and_none_past_eight_weeks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("repeats.json");
    let clock = TestClock::fixed(at(2026, 12, 1, 9, 0, IST), IST);
    let rep = Repeats::open(path.clone(), clock.clone());
    rep.set_on(true);
    let schedule = JobSchedule::Daily { at: "09:00".into() };
    // 30 jobs a day for 30 days: 900 runs.
    let jobs: Vec<Uuid> = (0..30).map(|_| Uuid::new_v4()).collect();
    for d in 0..30 {
        clock.set(at(2026, 12, 1, 9, 0, IST) + d * 86400);
        for j in &jobs {
            rep.after_run(
                &RunFacts {
                    job: *j,
                    name: "x",
                    schedule: &schedule,
                    brief: false,
                },
                false,
            );
        }
    }
    let seen = |p: &std::path::Path| -> Vec<i64> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        v["seen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["day"].as_i64().unwrap())
            .collect()
    };
    assert_eq!(seen(&path).len(), MAX_SEEN);
    // Twelve weeks on, one more run: everything older than 8 weeks is gone.
    clock.set(at(2026, 12, 1, 9, 0, IST) + 90 * 86400);
    rep.after_run(
        &RunFacts {
            job: jobs[0],
            name: "x",
            schedule: &schedule,
            brief: false,
        },
        false,
    );
    assert_eq!(seen(&path).len(), 1);
}

// ------------------------------------------------------------ the app

fn make_app(store: &Store, id: &str, caps: Vec<Capability>) {
    store
        .create(
            &Manifest {
                id: id.into(),
                name: "Bills".into(),
                version: 1,
                entry: "index.html".into(),
                capabilities: caps,
                icon_letter: 'B',
            },
            &Files {
                index_html: "<html><body>bills</body></html>".into(),
                app_css: "body { margin: 0 }".into(),
                app_js: "document.title = 'bills';".into(),
            },
        )
        .unwrap();
}

fn results(store: &Store, id: &str) -> Vec<Value> {
    let p = store
        .app_dir(id)
        .unwrap()
        .join("data")
        .join(format!("{RESULTS_KEY}.json"));
    match std::fs::read_to_string(p) {
        Ok(t) => serde_json::from_str::<Value>(&t)
            .unwrap()
            .as_array()
            .unwrap()
            .clone(),
        Err(_) => Vec::new(),
    }
}

#[tokio::test]
async fn make_it_asks_first_and_then_the_job_fills_only_that_app() {
    let r = rig();
    on(&r);
    make_app(&r.store, "other", vec![Capability::Data]);
    let id = job(&r, "Bills", JobSchedule::Daily { at: "09:00".into() });
    let mut o = Vec::new();
    for d in 1..=3 {
        o.extend(offers(&run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await));
    }
    assert_eq!(o[0].kind, OfferKind::App);
    let reply = r
        .svc
        .handle(Request::OfferAnswer {
            id: o[0].id,
            answer: OfferChoice::Make,
        })
        .await;
    let approval = match reply {
        Response::NeedsApproval { id, .. } => id,
        other => panic!("apps.make asks first: {other:?}"),
    };
    assert!(
        r.made.lock().unwrap().is_empty(),
        "nothing made before the yes"
    );
    assert_eq!(r.svc.repeats.feed_for(id), None);
    // The yes: the app is made (here the fake store answer), and the
    // settled event links the job to it.
    make_app(&r.store, "bills", vec![Capability::Data]);
    let mut rx = r.svc.events.subscribe();
    r.svc.handle(Request::Approve { id: approval }).await;
    let ev = drain(&mut rx);
    let settled = ev
        .iter()
        .find(|e| {
            matches!(
                e,
                Response::ApprovalSettled {
                    how: Settled::Approved,
                    ..
                }
            )
        })
        .expect("settled");
    assert_eq!(
        r.svc.repeats.observe(settled),
        Some((id, "bills".to_owned()))
    );
    let asked = r.made.lock().unwrap()[0].clone();
    assert_eq!(asked["name"], "Bills");
    assert!(asked["description"].as_str().unwrap().contains(RESULTS_KEY));
    // The next result goes into that app's data, and nowhere else.
    run_at(&r, id, at(2026, 12, 4, 9, 0, IST)).await;
    let got = results(&r.store, "bills");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["text"], "Three bills, 412 in all.");
    assert_eq!(got[0]["at_unix"], at(2026, 12, 4, 9, 0, IST));
    assert!(results(&r.store, "other").is_empty());
    // Settings lists it, and Clear unlinks it.
    match r.svc.handle(Request::Repeats).await {
        Response::Repeats(v) => {
            assert_eq!(v.feeds.len(), 1);
            assert_eq!(v.feeds[0].app, "bills");
            assert_eq!(v.feeds[0].name, "Bills");
        }
        other => panic!("{other:?}"),
    }
    r.svc.handle(Request::RepeatsClear).await;
    run_at(&r, id, at(2026, 12, 5, 9, 0, IST)).await;
    assert_eq!(results(&r.store, "bills").len(), 1);
}

#[tokio::test]
async fn a_declined_make_links_nothing() {
    let r = rig();
    on(&r);
    let id = job(&r, "Bills", JobSchedule::Daily { at: "09:00".into() });
    let mut o = Vec::new();
    for d in 1..=3 {
        o.extend(offers(&run_at(&r, id, at(2026, 12, d, 9, 0, IST)).await));
    }
    let Response::NeedsApproval { id: approval, .. } = r
        .svc
        .handle(Request::OfferAnswer {
            id: o[0].id,
            answer: OfferChoice::Make,
        })
        .await
    else {
        panic!("asks first")
    };
    let mut rx = r.svc.events.subscribe();
    r.svc.handle(Request::Decline { id: approval }).await;
    for e in drain(&mut rx) {
        assert_eq!(r.svc.repeats.observe(&e), None);
    }
    assert_eq!(r.svc.repeats.feed_for(id), None);
}

#[test]
fn the_feed_keeps_the_newest_thirty_and_never_follows_a_link() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(tmp.path().join("apps"));
    make_app(&store, "bills", vec![Capability::Data]);
    for i in 0..(MAX_RESULTS as i64 + 5) {
        repeats::feed_app(&store, "bills", i, &format!("run {i}")).unwrap();
    }
    let got = results(&store, "bills");
    assert_eq!(got.len(), MAX_RESULTS);
    assert_eq!(got[0]["text"], "run 5");
    // An app that may not keep data, or no app, is refused.
    make_app(&store, "nodata", vec![]);
    assert_eq!(
        repeats::feed_app(&store, "nodata", 1, "x"),
        Err(repeats::FeedError::NoApp)
    );
    assert_eq!(
        repeats::feed_app(&store, "gone", 1, "x"),
        Err(repeats::FeedError::NoApp)
    );
    #[cfg(unix)]
    {
        // A link at the key's file is replaced, not written through.
        let outside = tmp.path().join("outside.json");
        std::fs::write(&outside, "[]").unwrap();
        let data = store.app_dir("bills").unwrap().join("data");
        let key = data.join(format!("{RESULTS_KEY}.json"));
        std::fs::remove_file(&key).unwrap();
        std::os::unix::fs::symlink(&outside, &key).unwrap();
        repeats::feed_app(&store, "bills", 99, "after").unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "[]");
        assert!(std::fs::symlink_metadata(&key).unwrap().is_file());
        // A link at data/ itself is refused.
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::remove_dir_all(&data).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &data).unwrap();
        assert_eq!(
            repeats::feed_app(&store, "bills", 100, "x"),
            Err(repeats::FeedError::Unsafe)
        );
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}
