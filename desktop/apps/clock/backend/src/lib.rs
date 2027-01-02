//! Clock's backend. The alarms and timers are `pikko-ringer`'s, which makes them ring whether there
//! is a window or not: this shows what it says and passes on what a person does. The stopwatch and
//! the cities are the window's own, in `~/.local/state/pikko/apps/clock.json`.
//!
//! Every window gets the whole view again after each change, whoever made it, and at each full
//! minute. What the ringer says comes from one thread, in the order it was said, so what is shown
//! never goes back in time. Only the reply to a call that needs the ringer waits for it: without
//! one the stopwatch and the world clock go on. The file is written on a thread of its own as
//! well ([`Saver`]), so a busy disk holds up no window either.
//!
//! [`ClockCore`] has no toolkit in it, so its tests need no display. The app itself
//! ([`ClockApp`], with the `host` feature) follows the desktop's settings and keeps time with
//! GLib.
//!
//! `pikko-app clock --alarm <id>` shows that alarm, ready to change ([`parse_launch`]).

// Without the `host` feature there is no app: what only it uses (the saver, the looks at the
// clock) is left for the tests.
#![cfg_attr(not(feature = "host"), allow(dead_code))]

#[cfg(feature = "host")]
mod app;
mod view;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use std::{fs, io, mem, thread};

use chrono::{DateTime, NaiveDate, Offset, TimeZone, Timelike, Utc};
use pikko_apps_core::clock::cities::{self, City};
use pikko_apps_core::clock::keeper::AlarmEdit;
use pikko_apps_core::clock::kept::Kept;
use pikko_apps_core::clock::phrases::{Asked, Half, NotClear, understand_in};
use pikko_apps_core::clock::{Now, instant, words, world};
use pikko_apps_core::private;
use pikko_ringer::client::{NO_ANSWER, Told};
use pikko_ringer::service::{AlarmState, State, TimerState};
use serde_json::{Value, json};

#[cfg(feature = "host")]
pub use app::ClockApp;

/// Clock, as the registry makes it for `pikko-app clock`.
#[cfg(feature = "host")]
pub fn new() -> ClockApp {
    app::at_home()
}
pub use view::*;

const FILE: &str = "clock.json";
/// All the laps and all the cities are under 4 KB.
const MAX_FILE_BYTES: u64 = 64 * 1024;

const MINUTE_MS: u64 = 60_000;
/// How often it looks whether the clock shows something else than it should by now.
const LOOK_MS: u64 = 1000;
/// Looks that are further apart than this: the computer slept in between.
const SLEPT_MS: u64 = 3000;

/// What Clock's windows show.
pub struct ClockCore {
    kept: Kept,
    /// The cities that are kept, and what each is called. The list of all cities is long, so it is
    /// looked through only when they change.
    cities: Vec<(City, String)>,
    ringer: ClockRinger,
    /// What the ringer said last, and when.
    said: Option<(State, Now)>,
}

impl ClockCore {
    /// As `file` keeps it. `now` is in the name of a file that can't be used and is set aside.
    pub fn open(file: &Path, now: DateTime<Utc>) -> ClockCore {
        let kept = read_kept(file, now);
        ClockCore {
            cities: named(kept.cities()),
            kept,
            ringer: ClockRinger::Asked,
            said: None,
        }
    }

    /// Everything that is shown now. `ahead`: how far the clock in a time zone is ahead of UTC at
    /// that moment, in seconds; `None` when this system has no rules for it.
    pub fn view<Z: TimeZone>(
        &self,
        now: &Now,
        h12: bool,
        zone: &Z,
        ahead: impl Fn(&str, DateTime<Utc>) -> Option<i32>,
    ) -> ClockView {
        let local = now.wall.with_timezone(zone);
        let here = local.offset().fix().local_minus_utc();
        let (sentence, warn) = match (self.ringer, &self.said) {
            (ClockRinger::Gone, _) => (NO_ANSWER, true),
            (ClockRinger::Here, Some((s, _))) => (s.sentence.text.as_str(), s.sentence.warn),
            _ => ("", false),
        };
        let (mut alarms, mut timers) = (Vec::new(), Vec::new());
        if let Some((state, at)) = &self.said {
            let since = now.up_ms.saturating_sub(at.up_ms);
            alarms.extend(state.alarms.iter().map(|a| alarm(a, now.wall, zone)));
            timers.extend(state.timers.iter().map(|t| timer(t, since)));
        }
        let watch = &self.kept.stopwatch;
        let cities = self.cities.iter().map(|(city, name)| {
            let there = world::there(now.wall, here, ahead(city.zone, now.wall), h12);
            ClockCity {
                id: city.id,
                name: name.clone(),
                time: there.time,
                apart: there.apart,
            }
        });
        ClockView {
            time: words::time_of(now.wall, h12, zone),
            date: words::full_date(local.date_naive()),
            h12,
            ringer: self.ringer,
            sentence: sentence.to_owned(),
            warn,
            alarms,
            timers,
            stopwatch: ClockWatch {
                runs: watch.runs(),
                elapsed_ms: watch.elapsed_ms(now),
                laps: watch.laps().to_vec(),
            },
            cities: cities.collect(),
        }
    }

    /// Takes in what the ringer told; whether there is anything new to show.
    fn hear(&mut self, told: Told<State>, at: Now) -> bool {
        match told {
            // What it says comes right after this.
            Told::Here => false,
            Told::Says(state) => {
                self.ringer = ClockRinger::Here;
                self.said = Some((state, at));
                true
            }
            Told::Gone => {
                let before = std::mem::replace(&mut self.ringer, ClockRinger::Gone);
                before != ClockRinger::Gone
            }
        }
    }

    /// A one-time alarm whose day is still to come keeps that day when it is changed. The page
    /// doesn't name one, so any other alarm rings the next time the clock shows its time.
    fn with_its_day<Z: TimeZone>(
        &self,
        mut edit: AlarmEdit,
        now: DateTime<Utc>,
        zone: &Z,
    ) -> AlarmEdit {
        let alarms = self.said.iter().flat_map(|(state, _)| &state.alarms);
        edit.date = alarms
            .filter(|a| Some(a.id) == edit.id && a.days.is_once() && edit.days.is_once())
            .find_map(|a| a.date)
            .filter(|day| is_ahead(*day, edit.hour, edit.minute, now, zone));
        edit
    }

    fn press(&mut self, press: ClockPress, now: &Now) -> Result<(), &'static str> {
        let watch = &mut self.kept.stopwatch;
        match press {
            ClockPress::Start => watch.start(now),
            ClockPress::Stop => watch.stop(now),
            ClockPress::Lap => return watch.lap(now),
            ClockPress::Reset => watch.reset(),
        }
        Ok(())
    }

    /// Changes the list of cities.
    fn change_cities(
        &mut self,
        change: impl FnOnce(&mut Kept) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        change(&mut self.kept)?;
        self.cities = named(self.kept.cities());
        Ok(())
    }

    /// The cities go back to the ones in the file. The stopwatch goes on as it is.
    fn cities_back(&mut self, mut on_disk: Kept) {
        on_disk.stopwatch = self.kept.stopwatch.clone();
        self.kept = on_disk;
        self.cities = named(self.kept.cities());
    }
}

/// What `file` keeps. One that can't be used, or that a newer Plutos wrote, is set aside and never
/// deleted.
fn read_kept(file: &Path, now: DateTime<Utc>) -> Kept {
    let kept = match private::read(file, MAX_FILE_BYTES) {
        Ok(None) => return Kept::default(),
        Ok(Some(json)) => Kept::read(&json),
        Err(e) => Err(e.to_string()),
    };
    kept.unwrap_or_else(|why| {
        let aside = aside(file, now);
        let named = aside.display();
        match fs::rename(file, &aside) {
            Ok(()) => eprintln!("pikko-app: Clock begins anew: {why}; kept as {named}"),
            Err(e) => eprintln!("pikko-app: Clock begins anew: {why}; not set aside: {e}"),
        }
        Kept::default()
    })
}

/// Where a file that can't be used is set aside at `now`: beside it, with the time in its name, as
/// the ringer does. Two in one second both stay.
fn aside(file: &Path, now: DateTime<Utc>) -> PathBuf {
    let stamp = format!("{FILE}.broken-{}", now.timestamp());
    let mut aside = file.with_file_name(&stamp);
    for n in 1..100 {
        if fs::symlink_metadata(&aside).is_err() {
            break;
        }
        aside = file.with_file_name(format!("{stamp}-{n}"));
    }
    aside
}

/// Writes Clock's file on a thread of its own, so a slow disk holds up no window. Of what waits to
/// be written only the newest is, as it has everything that came before it.
struct Saver {
    shared: Arc<Shared>,
    /// `None` when it couldn't start: then each is written at once, as it comes.
    thread: Option<thread::JoinHandle<()>>,
}

struct Shared {
    file: PathBuf,
    slot: Mutex<Slot>,
    /// Something was put in the slot or taken out of it.
    turn: Condvar,
}

struct Slot {
    /// What is written next.
    next: Option<Kept>,
    /// Who hears whether `next` was written.
    told: Vec<async_channel::Sender<bool>>,
    /// Something is being written.
    busy: bool,
    /// What the file holds: the last one that was written.
    on_disk: Kept,
    /// Nothing more comes: what is left is written, then the thread ends.
    ends: bool,
}

impl Shared {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_done(&self) -> bool {
        let slot = self.slot();
        slot.next.is_none() && !slot.busy
    }

    /// Until the next turn.
    fn wait<'a>(&self, slot: MutexGuard<'a, Slot>) -> MutexGuard<'a, Slot> {
        self.turn.wait(slot).unwrap_or_else(PoisonError::into_inner)
    }

    /// The thread: writes what comes, until it ends.
    fn run(&self) {
        loop {
            let mut slot = self.slot();
            let (kept, told) = loop {
                if let Some(kept) = slot.next.take() {
                    slot.busy = true;
                    break (kept, mem::take(&mut slot.told));
                }
                if slot.ends {
                    return;
                }
                slot = self.wait(slot);
            };
            drop(slot);
            self.write(kept, told);
        }
    }

    fn write(&self, kept: Kept, told: Vec<async_channel::Sender<bool>>) {
        let json = serde_json::to_vec(&kept).map_err(io::Error::from);
        let written = json.and_then(|json| private::write(&self.file, &json));
        if let Err(e) = &written {
            eprintln!("pikko-app: Clock can't keep {FILE}: {e}");
        }
        let mut slot = self.slot();
        if written.is_ok() {
            slot.on_disk = kept;
        }
        slot.busy = false;
        drop(slot);
        self.turn.notify_all();
        for t in told {
            let _ = t.try_send(written.is_ok());
        }
    }
}

impl Saver {
    /// `on_disk`: what the file holds now.
    fn start(file: PathBuf, on_disk: Kept) -> Saver {
        let slot = Slot {
            next: None,
            told: Vec::new(),
            busy: false,
            on_disk,
            ends: false,
        };
        let shared = Arc::new(Shared {
            file,
            slot: Mutex::new(slot),
            turn: Condvar::new(),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name("clock-saver".to_owned())
            .spawn(move || worker.run());
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(e) => {
                eprintln!("pikko-app: Clock writes its file as it goes: {e}");
                None
            }
        };
        Saver { shared, thread }
    }

    /// Writes `kept` soon. What it gives hears whether that was done.
    fn save(&self, kept: Kept) -> async_channel::Receiver<bool> {
        let (tx, rx) = async_channel::bounded(1);
        if self.thread.is_none() {
            self.shared.write(kept, vec![tx]);
            return rx;
        }
        let mut slot = self.shared.slot();
        slot.next = Some(kept);
        slot.told.push(tx);
        drop(slot);
        self.shared.turn.notify_all();
        rx
    }

    /// What the file holds.
    fn on_disk(&self) -> Kept {
        self.shared.slot().on_disk.clone()
    }

    /// The program doesn't end before everything is written, and the window doesn't wait for it.
    #[cfg(feature = "host")]
    fn hold_until_done(&self) {
        use gio::glib;
        use gio::prelude::*;
        if self.shared.is_done() {
            return;
        }
        let Some(app) = gio::Application::default() else {
            return;
        };
        let held = app.hold();
        let shared = self.shared.clone();
        glib::timeout_add_local(Duration::from_millis(20), move || {
            let _held = &held;
            if shared.is_done() {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    #[cfg(test)]
    fn wait(&self) {
        let mut slot = self.shared.slot();
        while slot.next.is_some() || slot.busy {
            slot = self.shared.wait(slot);
        }
    }
}

impl Drop for Saver {
    /// Whatever is left is written first.
    fn drop(&mut self) {
        self.shared.slot().ends = true;
        self.shared.turn.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The cities with these numbers, and what each is called.
fn named(ids: &[u32]) -> Vec<(City, String)> {
    let cities = ids.iter().filter_map(|id| cities::city(*id));
    cities.map(|city| (city, world::called(&city))).collect()
}

/// Whether the clock will show this time on that day, and hasn't yet.
fn is_ahead<Z: TimeZone>(
    day: NaiveDate,
    hour: u8,
    minute: u8,
    now: DateTime<Utc>,
    zone: &Z,
) -> bool {
    instant(day, hour, minute, zone).is_some_and(|t| t > now)
}

fn alarm<Z: TimeZone>(a: &AlarmState, now: DateTime<Utc>, zone: &Z) -> ClockAlarm {
    let today = now.with_timezone(zone).date_naive();
    let day = a
        .date
        .filter(|day| a.days.is_once() && is_ahead(*day, a.hour, a.minute, now, zone));
    ClockAlarm {
        id: a.id,
        hour: a.hour,
        minute: a.minute,
        time: a.time.clone(),
        when: a.when.clone(),
        days: a.days.0,
        date: day.map(|day| words::one_day(day, today)),
        name: a.name.clone(),
        on: a.on,
    }
}

/// `since`: how long ago the ringer said this, in milliseconds.
fn timer(t: &TimerState, since: u64) -> ClockTimer {
    let passed = if t.paused { 0 } else { since };
    ClockTimer {
        id: t.id,
        name: t.name.clone(),
        label: t.label.clone(),
        when: t.when.clone(),
        paused: t.paused,
        length_s: t.length_s,
        left_ms: u32::try_from(t.left_ms.saturating_sub(passed)).unwrap_or(u32::MAX),
    }
}

/// One look at the clock on the wall.
#[derive(Debug, Clone, Copy)]
struct Look {
    date: NaiveDate,
    /// Of the day.
    minute: u32,
    /// How far it is ahead of UTC, in seconds.
    ahead: i32,
    /// How far into the minute it is.
    into_ms: u64,
    /// How long the computer has been on, sleep included.
    up_ms: u64,
}

impl Look {
    fn at<Z: TimeZone>(now: &Now, zone: &Z) -> Look {
        let local = now.wall.with_timezone(zone);
        Look {
            date: local.date_naive(),
            minute: local.hour() * 60 + local.minute(),
            ahead: local.offset().fix().local_minus_utc(),
            into_ms: u64::from(local.second() * 1000 + local.timestamp_subsec_millis()),
            up_ms: now.up_ms,
        }
    }

    /// Whether what was right at `before` isn't any more: another minute, another day, a clock that
    /// was set, another time zone. After a sleep too, because a page's own counting stood still.
    fn is_news_after(&self, before: &Look) -> bool {
        self.date != before.date
            || self.minute != before.minute
            || self.ahead != before.ahead
            || self.up_ms.saturating_sub(before.up_ms) > SLEPT_MS
    }

    /// How long until the next one: never past a full minute.
    fn wait(&self) -> Duration {
        let left = MINUTE_MS.saturating_sub(self.into_ms);
        Duration::from_millis(left.clamp(1, LOOK_MS))
    }
}

/// The question in `refused`, when it is the ringer's question about the half of the day, with the
/// two times `text` can mean. The ringer only asks it on a 12-hour clock.
fn which<Z: TimeZone>(
    text: &str,
    refused: &str,
    now: DateTime<Utc>,
    zone: &Z,
) -> Option<ClockWhich> {
    let question = if refused == NotClear::MorningOrEvening.words() {
        "Morning or evening?"
    } else if refused == NotClear::NoonOrMidnight.words() {
        "Noon or midnight?"
    } else {
        return None;
    };
    let time = |half| match understand_in(text, true, now, zone, Some(half)) {
        Ok(Asked::Alarm(a)) => Some(words::time(a.hour, a.minute, true)),
        _ => None,
    };
    Some(ClockWhich {
        question: question.to_owned(),
        am: time(Half::Am)?,
        pm: time(Half::Pm)?,
    })
}

/// What `pikko-app clock` was launched with, as its page hears it in `launch` of its `app_ready`
/// answer: `{"alarm": <id>}` for `--alarm <id>`, the alarm to show ready to change, and
/// `{"alarm": null}` without. The app host has the flags as given, each once.
pub fn parse_launch(flags: &[(String, String)]) -> Result<Value, String> {
    let mut alarm = None;
    for (flag, value) in flags {
        match flag.as_str() {
            "--alarm" => alarm = Some(alarm_of(value).ok_or("--alarm needs a number")?),
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    Ok(json!({ "alarm": alarm }))
}

/// An alarm's number: digits and nothing else.
fn alarm_of(value: &str) -> Option<u32> {
    if value.bytes().all(|b| b.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}

/// The alarm a second launch asks to show, from what [`parse_launch`] made of its flags.
fn alarm_asked(launch: &Value) -> Option<u32> {
    launch
        .get("alarm")
        .and_then(Value::as_u64)
        .and_then(|id| u32::try_from(id).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, TimeDelta};
    use pikko_apps_core::clock::Days;
    use pikko_apps_core::clock::keeper::Sentence;
    use pikko_ringer::service::NOT_SAVED;
    use std::os::unix::fs::symlink;
    use uuid::Uuid;

    pub(crate) const LONDON: u32 = 2643743;
    const LONDON_CANADA: u32 = 6058560;
    pub(crate) const NEW_YORK: u32 = 5128581;
    const SYDNEY: u32 = 2147714;
    pub(crate) const MUMBAI: u32 = 1275339;

    fn kolkata() -> FixedOffset {
        FixedOffset::east_opt(5 * 3600 + 1800).expect("a zone")
    }

    /// Thursday 17 December 2026 in Kolkata, at this time.
    fn at(hour: u32, minute: u32, second: u32) -> Now {
        let wall = kolkata().with_ymd_and_hms(2026, 12, 17, hour, minute, second);
        Now {
            wall: wall.unwrap().to_utc(),
            boot: Uuid::from_u128(1),
            up_ms: 100_000,
        }
    }

    fn later(now: Now, ms: u64) -> Now {
        Now {
            wall: now.wall + TimeDelta::milliseconds(ms as i64),
            up_ms: now.up_ms + ms,
            ..now
        }
    }

    /// A system without the rules for Mumbai.
    fn pretend(zone: &str, _: DateTime<Utc>) -> Option<i32> {
        match zone {
            "Europe/London" => Some(0),
            "America/New_York" | "America/Toronto" => Some(-5 * 3600),
            "Australia/Sydney" => Some(11 * 3600),
            _ => None,
        }
    }

    struct Clock {
        dir: tempfile::TempDir,
        core: ClockCore,
    }

    impl Clock {
        fn new() -> Clock {
            let dir = tempfile::tempdir().expect("a folder");
            let core = ClockCore::open(&dir.path().join("state").join(FILE), Utc::now());
            Clock { dir, core }
        }

        fn file(&self) -> PathBuf {
            self.dir.path().join("state").join(FILE)
        }

        fn view(&self, now: &Now) -> ClockView {
            self.core.view(now, false, &kolkata(), pretend)
        }

        /// The window is closed and opened again.
        fn again(&mut self) {
            self.again_at(Utc::now());
        }

        fn again_at(&mut self, now: DateTime<Utc>) {
            self.core = ClockCore::open(&self.file(), now);
        }

        /// What the saver does, here and now.
        fn save(&self) {
            let json = serde_json::to_vec(&self.core.kept).expect("json");
            private::write(&self.file(), &json).expect("kept");
        }

        fn add(&mut self, id: u32) -> Result<(), &'static str> {
            self.core.change_cities(|kept| kept.add_city(id, None))?;
            self.save();
            Ok(())
        }
    }

    fn day(d: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2026, 12, d)
    }

    fn an_alarm(id: u32, hour: u8, days: Days, date: Option<NaiveDate>) -> AlarmState {
        AlarmState {
            id,
            hour,
            minute: 0,
            time: words::time(hour, 0, false),
            when: "Whenever".to_owned(),
            days,
            date,
            name: String::new(),
            on: true,
        }
    }

    fn a_timer(id: u32, left_ms: u64, paused: bool) -> TimerState {
        TimerState {
            id,
            name: "Rice".to_owned(),
            label: "10 minute timer".to_owned(),
            when: "Ready at 21:56".to_owned(),
            paused,
            length_s: 600,
            left_ms,
        }
    }

    fn says(alarms: Vec<AlarmState>, timers: Vec<TimerState>) -> Told<State> {
        Told::Says(State {
            sentence: Sentence {
                text: "Next alarm in 9 hours 12 minutes.".to_owned(),
                warn: false,
            },
            alarms,
            timers,
        })
    }

    #[test]
    fn it_begins_with_the_time_and_asks_the_ringer() {
        let clock = Clock::new();
        let now = at(21, 48, 10);
        let view = clock.view(&now);
        assert_eq!(view.time, "21:48");
        assert_eq!(view.date, "Thursday 17 December");
        assert_eq!((view.ringer, view.h12), (ClockRinger::Asked, false));
        assert_eq!((view.sentence.as_str(), view.warn), ("", false));
        assert!(view.alarms.is_empty() && view.timers.is_empty() && view.cities.is_empty());
        let still = ClockWatch {
            runs: false,
            elapsed_ms: 0,
            laps: Vec::new(),
        };
        assert_eq!(view.stopwatch, still);
        let view = clock.core.view(&now, true, &kolkata(), pretend);
        assert_eq!((view.time.as_str(), view.h12), ("9:48 PM", true));
    }

    #[test]
    fn what_the_ringer_says_is_shown_as_it_says_it() {
        let mut clock = Clock::new();
        let now = at(21, 48, 10);
        let alarms = vec![
            an_alarm(1, 7, Days::WEEKDAYS, None),
            an_alarm(2, 8, Days::ONCE, day(18)),
            an_alarm(3, 9, Days::ONCE, day(25)),
            // It rang this morning.
            an_alarm(4, 10, Days::ONCE, day(17)),
        ];
        assert!(
            clock
                .core
                .hear(says(alarms, vec![a_timer(5, 60_000, false)]), now)
        );
        let view = clock.view(&now);
        assert_eq!(view.ringer, ClockRinger::Here);
        assert_eq!(view.sentence, "Next alarm in 9 hours 12 minutes.");
        let first = ClockAlarm {
            id: 1,
            hour: 7,
            minute: 0,
            time: "7:00".to_owned(),
            when: "Whenever".to_owned(),
            days: 0b001_1111,
            date: None,
            name: String::new(),
            on: true,
        };
        assert_eq!(view.alarms[0], first);
        let dates: Vec<_> = view.alarms.iter().map(|a| a.date.as_deref()).collect();
        let christmas = Some("Friday 25 December");
        assert_eq!(dates, [None, Some("Tomorrow"), christmas, None]);
        let timer = ClockTimer {
            id: 5,
            name: "Rice".to_owned(),
            label: "10 minute timer".to_owned(),
            when: "Ready at 21:56".to_owned(),
            paused: false,
            length_s: 600,
            left_ms: 60_000,
        };
        assert_eq!(view.timers, [timer]);
        // After a change it says everything again.
        assert!(clock.core.hear(says(Vec::new(), Vec::new()), now));
        let view = clock.view(&now);
        assert!(view.alarms.is_empty() && view.timers.is_empty());
    }

    #[test]
    fn a_ringer_that_goes_and_comes_back() {
        let mut clock = Clock::new();
        let now = at(21, 48, 10);
        let alarms = vec![an_alarm(1, 7, Days::EVERY, None)];
        assert!(!clock.core.hear(Told::Here, now), "nothing to show yet");
        clock.core.hear(says(alarms.clone(), Vec::new()), now);
        assert!(clock.core.hear(Told::Gone, now));
        assert!(!clock.core.hear(Told::Gone, now), "that was known");
        let view = clock.view(&now);
        assert_eq!(view.ringer, ClockRinger::Gone);
        assert_eq!(
            (view.sentence.as_str(), view.warn),
            ("Alarms aren't working right now.", true)
        );
        assert_eq!(view.alarms.len(), 1, "they are still to be seen");
        // "Try again" doesn't say that it works, nor that there are no alarms.
        clock.core.ringer = ClockRinger::Asked;
        let view = clock.view(&now);
        assert_eq!((view.sentence.as_str(), view.warn), ("", false));
        assert_eq!(view.alarms.len(), 1);
        assert!(clock.core.hear(Told::Gone, now), "no, it doesn't");
        assert!(clock.core.hear(says(alarms, Vec::new()), now));
        assert_eq!(clock.view(&now).ringer, ClockRinger::Here);
    }

    #[test]
    fn timers_run_down_between_two_answers() {
        let mut clock = Clock::new();
        let now = at(21, 48, 10);
        let timers = vec![a_timer(1, 5000, false), a_timer(2, 5000, true)];
        clock.core.hear(says(Vec::new(), timers), now);
        let left = |now: &Now| -> Vec<u32> {
            let view = clock.view(now);
            view.timers.iter().map(|t| t.left_ms).collect()
        };
        assert_eq!(left(&now), [5000, 5000]);
        assert_eq!(left(&later(now, 4999)), [1, 5000]);
        assert_eq!(left(&later(now, 5000)), [0, 5000]);
        // It ended while the computer slept.
        assert_eq!(left(&later(now, 8 * 3_600_000)), [0, 5000]);
        // A clock that is set changes nothing.
        let set = Now {
            wall: now.wall - TimeDelta::hours(3),
            ..later(now, 1000)
        };
        assert_eq!(left(&set), [4000, 5000]);
    }

    #[test]
    fn a_one_time_alarm_keeps_its_day_when_its_time_changes() {
        let mut clock = Clock::new();
        let now = at(21, 48, 10);
        let alarms = vec![
            an_alarm(1, 7, Days::ONCE, day(25)),
            an_alarm(2, 22, Days::ONCE, day(17)),
            an_alarm(3, 7, Days::EVERY, None),
            an_alarm(4, 10, Days::ONCE, day(17)),
        ];
        let edit = |id, hour, days| AlarmEdit {
            id,
            hour,
            minute: 30,
            days,
            date: None,
            name: String::new(),
            on: true,
        };
        let kept = |core: &ClockCore, id, hour, days| {
            core.with_its_day(edit(id, hour, days), now.wall, &kolkata())
                .date
        };
        assert_eq!(kept(&clock.core, Some(1), 8, Days::ONCE), None, "unknown");
        clock.core.hear(says(alarms, Vec::new()), now);
        for (id, hour, days, wanted) in [
            (Some(1), 8, Days::ONCE, day(25)),
            (Some(1), 23, Days::ONCE, day(25)),
            // Today at 23:30 is still to come, today at 21:30 isn't: that is tomorrow's.
            (Some(2), 23, Days::ONCE, day(17)),
            (Some(2), 21, Days::ONCE, None),
            // One that repeats has no day, before the change or after it.
            (Some(1), 8, Days::EVERY, None),
            (Some(3), 8, Days::ONCE, None),
            // This one rang this morning.
            (Some(4), 11, Days::ONCE, None),
            (None, 8, Days::ONCE, None),
            (Some(9), 8, Days::ONCE, None),
        ] {
            assert_eq!(
                kept(&clock.core, id, hour, days),
                wanted,
                "{id:?} to {hour}:30, {days:?}"
            );
        }
    }

    #[test]
    fn a_look_sees_every_change_of_the_clock() {
        let seen = |now: &Now| Look::at(now, &kolkata());
        let start = at(21, 48, 10);
        let before = seen(&start);
        assert!(!seen(&later(start, 1000)).is_news_after(&before));
        assert!(!seen(&later(start, 2500)).is_news_after(&before), "busy");
        assert!(seen(&later(start, 50_000)).is_news_after(&before));
        assert!(
            seen(&later(start, 20_000)).is_news_after(&before),
            "it slept within a minute"
        );
        // The clock is set, by an hour, a day or a minute back.
        for change in [
            TimeDelta::hours(1),
            TimeDelta::days(1),
            TimeDelta::minutes(-1),
        ] {
            let set = Now {
                wall: start.wall + change,
                ..later(start, 1000)
            };
            assert!(seen(&set).is_news_after(&before), "{change}");
        }
        // Another time zone, and the clock is set so that it shows the same: the cities don't.
        let there = FixedOffset::east_opt(3600).expect("a zone");
        let moved = Now {
            wall: start.wall + TimeDelta::minutes(270),
            ..later(start, 1000)
        };
        let look = Look::at(&moved, &there);
        assert_eq!((look.date, look.minute), (before.date, before.minute));
        assert!(look.is_news_after(&before));
        let night = at(23, 59, 59);
        let after = later(night, 1000);
        assert!(seen(&after).is_news_after(&seen(&night)));
        assert_eq!(Clock::new().view(&after).date, "Friday 18 December");
    }

    #[test]
    fn the_next_look_is_at_the_full_minute() {
        let wait = |now: Now| Look::at(&now, &kolkata()).wait().as_millis();
        assert_eq!(wait(at(21, 48, 0)), 1000);
        assert_eq!(wait(at(21, 48, 58)), 1000);
        assert_eq!(wait(at(21, 48, 59)), 1000);
        assert_eq!(wait(later(at(21, 48, 59), 900)), 100);
        assert_eq!(wait(later(at(21, 48, 59), 999)), 1, "never at once again");
    }

    #[test]
    fn the_cities_and_their_clocks() {
        let mut clock = Clock::new();
        let now = at(21, 48, 10);
        for id in [LONDON, NEW_YORK, SYDNEY, MUMBAI, LONDON_CANADA] {
            clock.add(id).expect("a city");
        }
        let rows = |clock: &Clock| -> Vec<(String, String, String)> {
            let view = clock.view(&now);
            let rows = view.cities.into_iter();
            rows.map(|c| (c.name, c.time, c.apart)).collect()
        };
        let row = |name: &str, time: &str, apart: &str| {
            (name.to_owned(), time.to_owned(), apart.to_owned())
        };
        let behind = "10 hours 30 minutes behind you";
        let wanted = [
            row("London", "16:18", "5 hours 30 minutes behind you"),
            row("New York", "11:18", behind),
            row(
                "Sydney",
                "3:18",
                "Tomorrow, 5 hours 30 minutes ahead of you",
            ),
            row("Mumbai", "", "This computer doesn't know the time there."),
            row("London, Canada", "11:18", behind),
        ];
        assert_eq!(rows(&clock), wanted);
        clock.again();
        assert_eq!(rows(&clock), wanted, "the same after a restart");
        // Removed, and Undo.
        let remove = |kept: &mut Kept| {
            kept.remove_city(NEW_YORK);
            Ok(())
        };
        clock.core.change_cities(remove).expect("removed");
        assert_eq!(clock.view(&now).cities.len(), 4);
        let put_back = |kept: &mut Kept| kept.add_city(NEW_YORK, Some(1));
        clock.core.change_cities(put_back).expect("it is back");
        assert_eq!(rows(&clock), wanted);
        assert_eq!(clock.add(1), Err("Clock doesn't know that city."));
    }

    #[test]
    fn the_stopwatch_goes_on_without_its_window() {
        let mut clock = Clock::new();
        let now = at(21, 48, 10);
        clock.core.press(ClockPress::Start, &now).expect("pressed");
        clock
            .core
            .press(ClockPress::Lap, &later(now, 1500))
            .expect("pressed");
        clock.save();
        clock.again();
        let watch = |clock: &Clock, ms| clock.view(&later(now, ms)).stopwatch;
        let running = |elapsed_ms| ClockWatch {
            runs: true,
            elapsed_ms,
            laps: vec![1500],
        };
        assert_eq!(watch(&clock, 90_000), running(90_000));
        let stop = later(now, 100_000);
        clock.core.press(ClockPress::Stop, &stop).expect("pressed");
        let stopped = ClockWatch {
            runs: false,
            ..running(100_000)
        };
        assert_eq!(watch(&clock, 200_000), stopped);
        clock.core.press(ClockPress::Reset, &stop).expect("pressed");
        assert_eq!(watch(&clock, 300_000).elapsed_ms, 0);
    }

    #[test]
    fn a_file_that_cant_be_used_is_set_aside() {
        let mut clock = Clock::new();
        clock.add(LONDON).expect("a city");
        let file = clock.file();
        let good = fs::read_to_string(&file).expect("kept");
        let newer = good.replace("\"version\":1", "\"version\":2");
        assert_ne!(newer, good);
        let long = "x".repeat(70_000);
        // The last two in the same second.
        let bad = [
            ("{\"version\":1", 0),
            ("[]", 1),
            (newer.as_str(), 2),
            (long.as_str(), 2),
        ];
        let start = Utc.with_ymd_and_hms(2026, 12, 17, 16, 18, 0).unwrap();
        for (text, second) in bad {
            fs::write(&file, text).expect("written");
            clock.again_at(start + TimeDelta::seconds(second));
            assert_eq!(clock.core.kept, Kept::default());
            assert!(!file.exists());
        }
        // Each one is there still.
        let stamp = start.timestamp();
        let mut aside: Vec<(String, String)> = fs::read_dir(file.parent().expect("a folder"))
            .expect("a folder")
            .map(|e| e.expect("there"))
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name, fs::read_to_string(e.path()).expect("read"))
            })
            .collect();
        aside.sort();
        let named = |name: String, text: &str| (name, text.to_owned());
        let wanted = [
            named(format!("clock.json.broken-{stamp}"), bad[0].0),
            named(format!("clock.json.broken-{}", stamp + 1), bad[1].0),
            named(format!("clock.json.broken-{}", stamp + 2), bad[2].0),
            named(format!("clock.json.broken-{}-1", stamp + 2), bad[3].0),
        ];
        assert_eq!(aside, wanted);
        // A link isn't followed, and what it leads to isn't touched.
        let other = clock.dir.path().join("other");
        fs::write(&other, &good).expect("written");
        symlink(&other, &file).expect("a link");
        clock.again();
        assert!(clock.view(&at(21, 48, 10)).cities.is_empty());
        clock.add(MUMBAI).expect("a city");
        assert_eq!(fs::read_to_string(&other).expect("there"), good);
        clock.again();
        assert_eq!(clock.core.kept.cities(), [MUMBAI]);
    }

    /// Changes that come quicker than the disk: each one hears that it was kept, and the file has
    /// the last one, also when the program ends right after them.
    #[test]
    fn the_newest_is_written_before_the_end() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join(FILE);
        let saver = Saver::start(file.clone(), Kept::default());
        let mut kept = Kept::default();
        let mut heard = Vec::new();
        for id in [LONDON, NEW_YORK, SYDNEY, MUMBAI] {
            kept.add_city(id, None).expect("a city");
            heard.push(saver.save(kept.clone()));
        }
        kept.stopwatch.start(&at(21, 48, 10));
        let _ = saver.save(kept.clone());
        drop(saver);
        let read = ClockCore::open(&file, Utc::now()).kept;
        assert_eq!(read, kept);
        for news in heard {
            assert_eq!(news.try_recv(), Ok(true));
        }
    }

    #[test]
    fn a_question_about_the_half_of_the_day_comes_with_both_times() {
        let now = Utc.with_ymd_and_hms(2026, 12, 17, 6, 0, 0).unwrap();
        let zone = FixedOffset::east_opt(4 * 3600).unwrap();
        let asked = which(
            "weekdays at 7",
            NotClear::MorningOrEvening.words(),
            now,
            &zone,
        );
        let asked = asked.unwrap();
        assert_eq!(
            (
                asked.question.as_str(),
                asked.am.as_str(),
                asked.pm.as_str()
            ),
            ("Morning or evening?", "7:00 AM", "7:00 PM")
        );
        let noon = which("at 12:30", NotClear::NoonOrMidnight.words(), now, &zone).unwrap();
        assert_eq!(
            (noon.question.as_str(), noon.am.as_str(), noon.pm.as_str()),
            ("Noon or midnight?", "12:30 AM", "12:30 PM")
        );
        // Any other refusal is passed on as it is.
        assert!(which("8 or 9", NotClear::Unknown.words(), now, &zone).is_none());
        assert!(which("at 7", NOT_SAVED, now, &zone).is_none());
    }
}
