//! Suggestions for jobs the person repeats (plutos-os #94, slice 1).
//!
//! When the person has turned it on, agentd counts, on this computer, the
//! days each standing job's run ended with a result. A job run on
//! [`REPEAT_DAYS`] different days within [`WINDOW_DAYS`] is a repeat, and is
//! offered one step up, once (the ladder): a job run by hand is offered a
//! schedule, and a job on a schedule is offered a small app that keeps its
//! results on one page. At most one offer comes in [`OFFER_GAP_DAYS`].
//!
//! What is kept (`repeats.json`, mode 0600): the switch, the job's id and the
//! local day of each counted run, at most [`MAX_SEEN`] of them and none older
//! than [`KEEP_DAYS`], the "not now" and "don't suggest" lists, and which job
//! fills which made app. Never the person's words, never a result, and
//! nothing here is sent to a model, the cloud log or a phone. Off counts
//! nothing, and turning it off forgets what was counted.
//!
//! An offer's words are a fixed template and the job's own name. A job fills
//! a made app only after the person said yes twice (the offer's Make, then
//! `apps.make`'s own question), and then agentd itself, never a tool the
//! model can call, writes the job's results under [`RESULTS_KEY`] in that one
//! app's `data/` folder, with the made-app runtime's rules.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use pikko_ipc::{
    JobFeed, JobSchedule, NoticedJob, OfferChoice, OfferKind, OfferView, RepeatsView, Response,
    Settled, Weekday,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::standing::Clock;

/// A repeat is the same job on this many different days…
pub const REPEAT_DAYS: usize = 3;
/// …within this many days, today included.
pub const WINDOW_DAYS: i64 = 28;
/// Counted days older than this are forgotten.
pub const KEEP_DAYS: i64 = 56;
/// The most counted days kept; the oldest go first.
pub const MAX_SEEN: usize = 500;
/// At most one offer in this many days, of any kind.
pub const OFFER_GAP_DAYS: i64 = 7;
/// "Not now" keeps a job quiet this long.
pub const NOT_NOW_DAYS: i64 = 28;
/// The key, in a made app's data, that a job fills.
pub const RESULTS_KEY: &str = "job-results";
/// The most results kept there; the oldest go first.
pub const MAX_RESULTS: usize = 30;
/// The longest result kept there, in characters.
pub const RESULT_MAX_CHARS: usize = 2000;
/// The made-app runtime's limits on one value and on the keys of one app.
const MAX_VALUE_BYTES: usize = 256 * 1024;
const MAX_KEYS: usize = 200;
/// The longest app name `apps.make` takes.
const APP_NAME_MAX: usize = 60;

const NOT_OPEN: &str = "That suggestion isn't open any more.";
/// Settings says this while "This device only" is on.
pub const DEVICE_ONLY_NOTE: &str =
    "With This device only on, I can't make apps, so I only suggest putting jobs on a schedule.";

/// The local day number of `unix`, with the clock `offset` seconds east of
/// UTC at that moment. A summer-time change moves the offset, not the day.
pub fn local_day(unix: i64, offset: i64) -> i64 {
    (unix + offset).div_euclid(86400)
}

/// The local hour (0 to 23) of `unix`.
pub fn local_hour(unix: i64, offset: i64) -> i64 {
    (unix + offset).rem_euclid(86400) / 3600
}

/// The different days of `days` within the [`WINDOW_DAYS`] that end on
/// `today` (today included), oldest first.
pub fn days_in_window(days: &[i64], today: i64) -> Vec<i64> {
    let mut v: Vec<i64> = days
        .iter()
        .copied()
        .filter(|d| *d <= today && today - *d < WINDOW_DAYS)
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// True when `days` hold a repeat on `today`.
pub fn is_repeat(days: &[i64], today: i64) -> bool {
    days_in_window(days, today).len() >= REPEAT_DAYS
}

/// True when an offer may come on `today`: none in the last [`OFFER_GAP_DAYS`].
pub fn gap_ok(last_offer_day: Option<i64>, today: i64) -> bool {
    last_offer_day.is_none_or(|d| today - d >= OFFER_GAP_DAYS)
}

/// The weekday of a day number (1 January 1970 was a Thursday).
pub fn weekday_of(day: i64) -> Weekday {
    const DAYS: [Weekday; 7] = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
        Weekday::Sun,
    ];
    DAYS[(day + 3).rem_euclid(7) as usize]
}

/// The schedule offered for a job run by hand on `days`: weekly when every
/// day is the same weekday, otherwise daily; at `hour`:00.
pub fn offered_schedule(days: &[i64], hour: i64) -> JobSchedule {
    let at = format!("{:02}:00", hour.clamp(0, 23));
    match days.first().map(|d| weekday_of(*d)) {
        Some(w) if days.len() >= 2 && days.iter().all(|d| weekday_of(*d) == w) => {
            JobSchedule::Weekly { day: w, at }
        }
        _ => JobSchedule::Daily { at },
    }
}

fn weekday_name(d: Weekday) -> &'static str {
    match d {
        Weekday::Mon => "Monday",
        Weekday::Tue => "Tuesday",
        Weekday::Wed => "Wednesday",
        Weekday::Thu => "Thursday",
        Weekday::Fri => "Friday",
        Weekday::Sat => "Saturday",
        Weekday::Sun => "Sunday",
    }
}

/// "every day at 18:00", "every Sunday at 18:00".
pub fn schedule_words(s: &JobSchedule) -> String {
    match s {
        JobSchedule::Daily { at } => format!("every day at {at}"),
        JobSchedule::Weekly { day, at } => format!("every {} at {at}", weekday_name(*day)),
        JobSchedule::Manual => "only when you ask".into(),
    }
}

/// The app an app offer asks `apps.make` for: the job's name, and words
/// from a fixed template (no model writes them).
pub fn app_request(job_name: &str) -> (String, String) {
    let name: String = job_name.chars().take(APP_NAME_MAX).collect();
    let description = format!(
        "A small app called \u{201c}{name}\u{201d} that keeps the results of my standing job \
         \u{201c}{name}\u{201d} on one page. The job puts its results into the app's data under \
         the key \"{RESULTS_KEY}\": a list of {{\"at_unix\": number, \"text\": string}}, newest \
         last. Show the newest result first, with its date, and the earlier ones below it. \
         The app only reads its data; it needs nothing else."
    );
    (name, description)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    job: Uuid,
    day: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Quiet {
    job: Uuid,
    until_day: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Feed {
    job: Uuid,
    app: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct FileForm {
    v: u32,
    #[serde(default)]
    on: bool,
    #[serde(default)]
    seen: Vec<Seen>,
    #[serde(default)]
    last_offer_day: Option<i64>,
    #[serde(default)]
    not_now: Vec<Quiet>,
    #[serde(default)]
    never: Vec<Uuid>,
    #[serde(default)]
    feeds: Vec<Feed>,
}

/// One run that ended with a result, as the counter sees it.
pub struct RunFacts<'a> {
    pub job: Uuid,
    pub name: &'a str,
    pub schedule: &'a JobSchedule,
    /// The built-in morning brief: never counted.
    pub brief: bool,
}

/// An offer the person hasn't answered yet (kept in memory only).
#[derive(Debug, Clone)]
pub struct Open {
    pub job: Uuid,
    pub name: String,
    pub kind: OfferKind,
    /// With a schedule offer: the schedule offered.
    pub schedule: Option<JobSchedule>,
}

#[derive(Default)]
struct Inner {
    form: FileForm,
    open: HashMap<Uuid, Open>,
    /// `apps.make` questions asked for an app offer: approval → job.
    making: HashMap<Uuid, Uuid>,
}

/// The counter, the rules' state and the job → app links.
pub struct Repeats {
    path: Option<PathBuf>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
}

impl Repeats {
    /// Kept in memory only (a service's default, and tests).
    pub fn in_memory(clock: Arc<dyn Clock>) -> Arc<Repeats> {
        Arc::new(Repeats {
            path: None,
            clock,
            inner: Mutex::new(Inner::default()),
        })
    }

    /// Kept in `path` (read now). A damaged file is moved aside and the
    /// feature starts off.
    pub fn open(path: PathBuf, clock: Arc<dyn Clock>) -> Arc<Repeats> {
        let mut form = FileForm::default();
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<FileForm>(&text) {
                Ok(f) if f.v == 1 => form = f,
                _ => {
                    let _ = fs::rename(&path, path.with_extension("json.bad"));
                    eprintln!("agentd: the repeated-jobs file was damaged; moved aside");
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("agentd: the repeated-jobs file not read: {e}"),
        }
        Arc::new(Repeats {
            path: Some(path),
            clock,
            inner: Mutex::new(Inner {
                form,
                ..Inner::default()
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn today(&self) -> (i64, i64) {
        let now = self.clock.now_unix();
        let off = self.clock.utc_offset(now);
        (now, off)
    }

    fn save(&self, g: &Inner) {
        let Some(path) = &self.path else { return };
        let mut form = g.form.clone();
        form.v = 1;
        let Ok(bytes) = serde_json::to_vec_pretty(&form) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Err(e) = write_private(path, &bytes) {
            eprintln!("agentd: the repeated-jobs file not saved: {e}");
        }
    }

    pub fn is_on(&self) -> bool {
        self.lock().form.on
    }

    /// The Settings switch. Turning it off forgets what was counted and any
    /// offer still open; the "don't suggest" list and the jobs that fill an
    /// app stay (the person agreed to those).
    pub fn set_on(&self, on: bool) {
        let mut g = self.lock();
        g.form.on = on;
        if !on {
            g.form.seen.clear();
            g.open.clear();
        }
        self.save(&g);
    }

    /// Settings' Clear: everything noticed, every "not now" and "don't
    /// suggest", and every job → app link. The switch stays.
    pub fn clear(&self) {
        let mut g = self.lock();
        let on = g.form.on;
        g.form = FileForm {
            v: 1,
            on,
            ..FileForm::default()
        };
        g.open.clear();
        g.making.clear();
        self.save(&g);
    }

    /// A run ended with a result: counts it (when on) and says what to offer,
    /// if anything. `apps_possible` is false when no app can be made now
    /// ("This device only", or no made-app store).
    pub fn after_run(&self, run: &RunFacts, apps_possible: bool) -> Option<OfferView> {
        let mut g = self.lock();
        if !g.form.on || run.brief {
            return None;
        }
        let (now, off) = self.today();
        let today = local_day(now, off);
        let f = &mut g.form;
        let seen = Seen {
            job: run.job,
            day: today,
        };
        if !f.seen.contains(&seen) {
            f.seen.push(seen);
        }
        // Forget what is too old, then the oldest past the limit.
        f.seen.retain(|s| today - s.day < KEEP_DAYS);
        if f.seen.len() > MAX_SEEN {
            f.seen.sort_by_key(|s| s.day);
            let extra = f.seen.len() - MAX_SEEN;
            f.seen.drain(..extra);
        }
        f.not_now.retain(|q| q.until_day > today);
        let days: Vec<i64> = f
            .seen
            .iter()
            .filter(|s| s.job == run.job)
            .map(|s| s.day)
            .collect();
        let window = days_in_window(&days, today);
        let quiet = f.never.contains(&run.job) || f.not_now.iter().any(|q| q.job == run.job);
        let fed = f.feeds.iter().any(|x| x.job == run.job);
        let already_open = g.open.values().any(|o| o.job == run.job);
        let offer = if window.len() < REPEAT_DAYS
            || quiet
            || already_open
            || !gap_ok(g.form.last_offer_day, today)
        {
            None
        } else {
            match run.schedule {
                JobSchedule::Manual => {
                    let s = offered_schedule(&window, local_hour(now, off));
                    Some(OfferView {
                        id: Uuid::new_v4(),
                        job: run.job,
                        kind: OfferKind::Schedule,
                        text: format!(
                            "You've run \u{201c}{}\u{201d} on {} days in the last 4 weeks. \
                             Want me to run it {} for you?",
                            run.name,
                            window.len(),
                            schedule_words(&s)
                        ),
                        make_label: "Run it for me".into(),
                    })
                    .map(|o| (o, Some(s)))
                }
                _ if apps_possible && !fed => Some(OfferView {
                    id: Uuid::new_v4(),
                    job: run.job,
                    kind: OfferKind::App,
                    text: format!(
                        "\u{201c}{0}\u{201d} has run on {1} days in the last 4 weeks. Want a \
                         small \u{201c}{0}\u{201d} app that keeps its results on one page? I'll \
                         ask before I make it, and only this job will put its results into it.",
                        run.name,
                        window.len()
                    ),
                    make_label: "Make it".into(),
                })
                .map(|o| (o, None)),
                _ => None,
            }
        };
        let out = offer.map(|(o, schedule)| {
            g.form.last_offer_day = Some(today);
            g.open.insert(
                o.id,
                Open {
                    job: o.job,
                    name: run.name.to_owned(),
                    kind: o.kind,
                    schedule,
                },
            );
            o
        });
        self.save(&g);
        out
    }

    /// The person answered offer `id`. "Not now" and "Don't suggest this
    /// again" are kept here; for Make the caller does the work. Each offer
    /// is answered once.
    pub fn answer(&self, id: Uuid, choice: OfferChoice) -> Result<Open, &'static str> {
        let mut g = self.lock();
        let open = g.open.remove(&id).ok_or(NOT_OPEN)?;
        let (now, off) = self.today();
        let today = local_day(now, off);
        match choice {
            OfferChoice::Make => {}
            OfferChoice::NotNow => g.form.not_now.push(Quiet {
                job: open.job,
                until_day: today + NOT_NOW_DAYS,
            }),
            OfferChoice::Never => {
                if !g.form.never.contains(&open.job) {
                    g.form.never.push(open.job);
                }
            }
        }
        self.save(&g);
        Ok(open)
    }

    /// `apps.make` asked `approval` for an app offer about `job`.
    pub fn making(&self, approval: Uuid, job: Uuid) {
        self.lock().making.insert(approval, job);
    }

    /// `job` fills made app `app` from now on (the person said yes twice).
    pub fn link(&self, job: Uuid, app: &str) {
        let mut g = self.lock();
        g.form.feeds.retain(|f| f.job != job);
        g.form.feeds.push(Feed {
            job,
            app: app.to_owned(),
        });
        self.save(&g);
    }

    /// An event from the stream: when an `apps.make` question asked for an
    /// app offer ends with an app, that job fills it. The job and the app.
    pub fn observe(&self, r: &Response) -> Option<(Uuid, String)> {
        let Response::ApprovalSettled {
            id, how, result, ..
        } = r
        else {
            return None;
        };
        let job = self.lock().making.remove(id)?;
        if *how != Settled::Approved {
            return None;
        }
        let app = made_app_id(result.as_ref())?;
        self.link(job, &app);
        Some((job, app))
    }

    /// The made app `job` fills, if the person agreed to one.
    pub fn feed_for(&self, job: Uuid) -> Option<String> {
        self.lock()
            .form
            .feeds
            .iter()
            .find(|f| f.job == job)
            .map(|f| f.app.clone())
    }

    /// For Settings: the switch, `note`, and what was noticed, named by
    /// `names` (a job that no longer exists is left out).
    pub fn view(&self, names: &dyn Fn(Uuid) -> Option<String>, note: &str) -> RepeatsView {
        let g = self.lock();
        let (now, off) = self.today();
        let today = local_day(now, off);
        let mut jobs: Vec<Uuid> = g.form.seen.iter().map(|s| s.job).collect();
        jobs.sort_unstable();
        jobs.dedup();
        let mut noticed: Vec<NoticedJob> = jobs
            .into_iter()
            .filter_map(|job| {
                let days: Vec<i64> = g
                    .form
                    .seen
                    .iter()
                    .filter(|s| s.job == job)
                    .map(|s| s.day)
                    .collect();
                let n = days_in_window(&days, today).len() as u32;
                if n == 0 {
                    return None;
                }
                Some(NoticedJob {
                    job,
                    name: names(job)?,
                    days: n,
                })
            })
            .collect();
        noticed.sort_by(|a, b| b.days.cmp(&a.days).then_with(|| a.name.cmp(&b.name)));
        let feeds = g
            .form
            .feeds
            .iter()
            .filter_map(|f| {
                Some(JobFeed {
                    job: f.job,
                    name: names(f.job)?,
                    app: f.app.clone(),
                })
            })
            .collect();
        RepeatsView {
            on: g.form.on,
            note: if g.form.on {
                note.to_owned()
            } else {
                String::new()
            },
            noticed,
            feeds,
        }
    }
}

/// The id of the app an `apps.make` result names, when it is a valid one.
pub fn made_app_id(result: Option<&Value>) -> Option<String> {
    let id = result?.get("id")?.as_str()?;
    pikko_genapp::valid_id(id).then(|| id.to_owned())
}

/// Why a result wasn't put into an app, in plain words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedError {
    /// The app is gone, or may not keep data.
    NoApp,
    /// `data/` or the key's file is a link or not a plain file or folder.
    Unsafe,
    TooManyKeys,
    Io,
}

impl FeedError {
    pub fn words(self) -> &'static str {
        match self {
            FeedError::NoApp => "That app is gone or can't keep data.",
            FeedError::Unsafe => "That app's data folder isn't safe to use.",
            FeedError::TooManyKeys => "That app already keeps as many things as it can.",
            FeedError::Io => "I couldn't reach that app's data just now.",
        }
    }
}

/// Puts one result into made app `app`'s data, when it exists and may keep
/// data (`Data`). Only that app's `data/` folder is written.
pub fn feed_app(
    store: &pikko_genapp::Store,
    app: &str,
    at_unix: i64,
    text: &str,
) -> Result<(), FeedError> {
    let current = store.current(app).map_err(|_| FeedError::NoApp)?;
    let manifest = store.manifest(app, current).map_err(|_| FeedError::NoApp)?;
    if !manifest
        .capabilities
        .contains(&pikko_genapp::Capability::Data)
    {
        return Err(FeedError::NoApp);
    }
    let dir = store.app_dir(app).map_err(|_| FeedError::NoApp)?;
    match fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(FeedError::Unsafe),
        Err(_) => return Err(FeedError::NoApp),
    }
    write_result(&dir.join("data"), at_unix, text)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Adds `{at_unix, text}` to the list under [`RESULTS_KEY`] in `data` (a
/// made app's `data/` folder), keeping the newest [`MAX_RESULTS`] within the
/// runtime's 256 KB. A link is never followed: a link at `data/` is refused
/// and one at the key's file is replaced by a real file.
pub fn write_result(data: &Path, at_unix: i64, text: &str) -> Result<(), FeedError> {
    match fs::symlink_metadata(data) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(FeedError::Unsafe),
        Err(_) => return Err(FeedError::Io),
    }
    let file = data.join(format!("{RESULTS_KEY}.json"));
    let mut list: Vec<Value> = match fs::symlink_metadata(&file) {
        Ok(m) if m.is_file() && m.len() <= MAX_VALUE_BYTES as u64 => fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default(),
        Ok(m) if m.is_dir() => return Err(FeedError::Unsafe),
        // A link or an oversized file: started again as a real file.
        Ok(_) => Vec::new(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let keys = fs::read_dir(data)
                .map_err(|_| FeedError::Io)?
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
                .count();
            if keys >= MAX_KEYS {
                return Err(FeedError::TooManyKeys);
            }
            Vec::new()
        }
        Err(_) => return Err(FeedError::Io),
    };
    let text: String = crate::text::clean_plain(text.trim(), RESULT_MAX_CHARS);
    list.push(json!({ "at_unix": at_unix, "text": text }));
    if list.len() > MAX_RESULTS {
        let extra = list.len() - MAX_RESULTS;
        list.drain(..extra);
    }
    let mut bytes = serde_json::to_vec(&list).map_err(|_| FeedError::Io)?;
    while bytes.len() > MAX_VALUE_BYTES && list.len() > 1 {
        list.remove(0);
        bytes = serde_json::to_vec(&list).map_err(|_| FeedError::Io)?;
    }
    let tmp = data.join(format!(
        ".tmp-feed-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        // `rename` replaces a link at `file` itself; it never writes through it.
        fs::rename(&tmp, &file)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(FeedError::Io);
    }
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::text::write_atomic(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_days_in_twenty_eight_is_a_repeat() {
        assert!(!is_repeat(&[10, 11], 11));
        assert!(is_repeat(&[10, 11, 12], 12));
        // Day 0 and day 27 of the window count; day 28 back doesn't.
        assert!(is_repeat(&[0, 13, 27], 27));
        assert!(!is_repeat(&[0, 14, 28], 28));
        // The same day twice is one day.
        assert!(!is_repeat(&[5, 5, 6], 6));
        // Days after today don't count (a clock put back).
        assert!(!is_repeat(&[5, 6, 9], 7));
    }

    #[test]
    fn local_days_follow_the_offset_at_that_moment() {
        // 23:59 and 00:01 local are two days.
        let midnight = 20_000 * 86400;
        assert_eq!(local_day(midnight - 60, 0), 19_999);
        assert_eq!(local_day(midnight + 60, 0), 20_000);
        // An hour east: 23:30 UTC is already the next local day.
        assert_eq!(local_day(midnight - 1800, 3600), 20_000);
        // Before 1970 still counts days properly.
        assert_eq!(local_day(-1, 0), -1);
        assert_eq!(local_hour(midnight - 60, 0), 23);
        assert_eq!(local_hour(midnight - 1800, 3600), 0);
    }

    #[test]
    fn the_week_cap() {
        assert!(gap_ok(None, 3));
        assert!(!gap_ok(Some(10), 16));
        assert!(gap_ok(Some(10), 17));
        assert!(!gap_ok(Some(10), 9));
    }

    #[test]
    fn a_schedule_is_weekly_only_when_every_day_is_the_same_weekday() {
        // Day 4 was Monday 5 January 1970.
        assert_eq!(weekday_of(4), Weekday::Mon);
        assert_eq!(weekday_of(-1), Weekday::Wed);
        assert_eq!(
            offered_schedule(&[4, 11, 18], 18),
            JobSchedule::Weekly {
                day: Weekday::Mon,
                at: "18:00".into()
            }
        );
        assert_eq!(
            offered_schedule(&[4, 5, 11], 7),
            JobSchedule::Daily { at: "07:00".into() }
        );
    }

    #[test]
    fn the_app_request_is_a_fixed_template() {
        let (name, words) = app_request("Holiday budget");
        assert_eq!(name, "Holiday budget");
        assert!(words.contains("\u{201c}Holiday budget\u{201d}"));
        assert!(words.contains(RESULTS_KEY));
        assert!(words.chars().count() < 4000);
        let long = "x".repeat(80);
        assert_eq!(app_request(&long).0.chars().count(), APP_NAME_MAX);
    }
}
