//! Calendar: events, how they repeat, and what is on in a stretch of time. The store keeps one
//! `.ics` file per calendar (agent mode design, section 1.5); reading and writing them is in
//! [`crate::ical`].
//!
//! Nothing here reads the clock: the time and the person's time zone are passed in, as Clock
//! does. Times inside an event are wall-clock times in the event's own zone, so a weekly 9:00
//! meeting stays at 9:00 when the clocks change.

pub mod edit;
pub mod here;
pub mod opening;
pub mod reminders;
pub mod words;

use crate::drafts::{sync_dir, write_atomic};
use chrono::{
    DateTime, Datelike, Days, LocalResult, Months, NaiveDate, NaiveDateTime, NaiveTime, Offset,
    TimeDelta, TimeZone, Utc, Weekday,
};
use chrono_tz::Tz;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

const BIN_DAYS: i64 = 30;
/// A repeat is followed for at most this many steps (days, weeks, months or years) at a time, so
/// a rule that never matches can't run forever.
const MAX_STEPS: i64 = 100_000;
/// The most occurrences one query returns.
pub const MAX_OCCURRENCES: usize = 10_000;
/// How many repeats that are still on may have begun before the days asked for.
const MAX_BEFORE: usize = 50;
/// How many last starts of rules with a number of times are remembered (see [`count_end`]);
/// past that, the memory starts again.
const MAX_ENDS: usize = 2 * MAX_IMPORT;
/// The most events one file may add.
pub const MAX_IMPORT: usize = 10_000;
/// As a file can write them.
pub const YEARS: std::ops::RangeInclusive<i32> = 1..=9999;
/// In bytes. The page has to be able to name every event.
const MAX_UID: usize = 1_000;
/// Reminders further ahead than this (four weeks) aren't kept.
pub const MAX_REMINDER_MINUTES: i64 = 4 * 7 * 24 * 60;
pub const MAX_TITLE: usize = 500;

/// Where a time is on the clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Zone {
    Utc,
    /// An IANA name, such as `Europe/Berlin`.
    Named(String),
    /// The person's own zone, whatever it is when they look.
    Floating,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    /// Whole days; `end` is the day after the last one, as in iCalendar.
    AllDay { start: NaiveDate, end: NaiveDate },
    Timed {
        start: NaiveDateTime,
        end: NaiveDateTime,
        zone: Zone,
    },
}

impl When {
    /// The start in the event's own zone; midnight for a whole day.
    pub fn start_local(&self) -> NaiveDateTime {
        match self {
            When::AllDay { start, .. } => start.and_time(NaiveTime::MIN),
            When::Timed { start, .. } => *start,
        }
    }

    fn length(&self) -> TimeDelta {
        match self {
            When::AllDay { start, end } => *end - *start,
            When::Timed { start, end, .. } => *end - *start,
        }
    }

    /// The end is before the start (an empty event, start equal to end, is fine for times;
    /// an all-day event has at least one day).
    pub fn is_backwards(&self) -> bool {
        match self {
            When::AllDay { start, end } => end <= start,
            When::Timed { start, end, .. } => end < start,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Until {
    Date(NaiveDate),
    /// In the event's own zone.
    Local(NaiveDateTime),
    Utc(DateTime<Utc>),
}

/// The part of RFC 5545's RRULE that Calendar follows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<Until>,
    /// A weekday, with which one in the month or year: `Some(2)` is the second, `Some(-1)` the
    /// last. Monthly and yearly rules only; daily and weekly ones take bare days.
    pub by_day: Vec<(Option<i8>, Weekday)>,
    pub by_month_day: Vec<i8>,
    /// Yearly rules only.
    pub by_month: Option<u32>,
}

impl Rule {
    pub fn every(freq: Freq) -> Rule {
        Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_month: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repeat {
    Never,
    Rule(Rule),
    /// A rule Calendar can't follow, kept as written (`FREQ=...`). The event shows once.
    Unsupported(String),
}

/// A line of the file that Calendar doesn't use, kept so that saving gives it back. Folded
/// lines are joined; it's written folded again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The iCalendar UID. Unique in a calendar.
    pub uid: String,
    pub title: String,
    pub when: When,
    pub location: String,
    pub notes: String,
    pub repeat: Repeat,
    /// Start times of repeats that were taken out, in the event's own zone.
    pub except: Vec<NaiveDateTime>,
    /// Minutes before the start. `0` is at the start.
    pub reminders: Vec<i64>,
    /// Unix seconds.
    pub created: i64,
    pub updated: i64,
    /// Lines and parts (alarms Calendar can't show, attendees, ...) kept as they were.
    pub extras: Vec<Line>,
}

impl Event {
    pub fn new(title: &str, when: When, now: i64) -> Event {
        Event {
            uid: format!("{}@plutos", Uuid::new_v4()),
            title: title.to_string(),
            when,
            location: String::new(),
            notes: String::new(),
            repeat: Repeat::Never,
            except: Vec::new(),
            reminders: Vec::new(),
            created: now,
            updated: now,
            extras: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    AllDay {
        start: NaiveDate,
        end: NaiveDate,
    },
    Timed {
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    },
}

/// One time an event is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    pub calendar: Uuid,
    pub uid: String,
    pub title: String,
    pub span: Span,
    /// The start in the event's own zone: which repeat this is.
    pub instance: NaiveDateTime,
    pub repeats: bool,
    /// The event repeats in a way Calendar can't follow; this is its first time only.
    pub repeat_unknown: bool,
}

impl Occurrence {
    /// When it starts, for sorting and reminders. All-day events start at midnight in `zone`.
    pub fn starts(&self, zone: &Tz) -> DateTime<Utc> {
        match &self.span {
            Span::AllDay { start, .. } => to_utc(zone, start.and_time(NaiveTime::MIN)),
            Span::Timed { start, .. } => *start,
        }
    }

    fn ends(&self, zone: &Tz) -> DateTime<Utc> {
        match &self.span {
            Span::AllDay { end, .. } => to_utc(zone, end.and_time(NaiveTime::MIN)),
            Span::Timed { end, .. } => *end,
        }
    }
}

/// A wall-clock time in `zone` as an instant. A time the clocks skipped (spring forward) is
/// read with the offset from before the change, as RFC 5545 says, so 02:30 on the night the
/// clocks go from 02:00 to 03:00 is 03:30; a time they passed twice (fall back) is the first.
pub fn to_utc<Z: TimeZone>(zone: &Z, t: NaiveDateTime) -> DateTime<Utc> {
    match zone.from_local_datetime(&t) {
        LocalResult::Single(d) | LocalResult::Ambiguous(d, _) => d.with_timezone(&Utc),
        LocalResult::None => {
            let before = (1..=6).find_map(|h| {
                zone.offset_from_local_datetime(&(t - TimeDelta::hours(h)))
                    .single()
            });
            let offset = before.map_or(0, |o| o.fix().local_minus_utc() as i64);
            Utc.from_utc_datetime(&(t - TimeDelta::seconds(offset)))
        }
    }
}

/// A named zone, if it's one chrono-tz knows; else the person's.
fn zone_of(zone: &Zone, person: &Tz) -> Tz {
    match zone {
        Zone::Utc => Tz::UTC,
        Zone::Named(name) => name.parse().unwrap_or(*person),
        Zone::Floating => *person,
    }
}

fn days_in_month(y: i32, m: u32) -> u32 {
    (29..=31)
        .rev()
        .find(|d| NaiveDate::from_ymd_opt(y, m, *d).is_some())
        .unwrap_or(28)
}

/// The days of month `m` of year `y` that `rule` picks, in order. With nothing to pick by, the
/// day of the month the event started on (and none, when the month is too short).
fn days_in(rule: &Rule, y: i32, m: u32, start_day: u32) -> Vec<u32> {
    let dim = days_in_month(y, m);
    let mut out: Vec<u32> = Vec::new();
    for &d in &rule.by_month_day {
        let day = if d > 0 {
            d as i64
        } else {
            dim as i64 + d as i64 + 1
        };
        if (1..=dim as i64).contains(&day) {
            out.push(day as u32);
        }
    }
    for &(which, wd) in &rule.by_day {
        let all: Vec<u32> = (1..=dim)
            .filter(|&d| NaiveDate::from_ymd_opt(y, m, d).is_some_and(|date| date.weekday() == wd))
            .collect();
        match which {
            None => out.extend(all),
            Some(n) if n > 0 => out.extend(all.get(n as usize - 1)),
            Some(n) => out.extend(
                all.len()
                    .checked_sub(n.unsigned_abs() as usize)
                    .map(|i| all[i]),
            ),
        }
    }
    if rule.by_month_day.is_empty() && rule.by_day.is_empty() && start_day <= dim {
        out.push(start_day);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The first day of period `k` of `rule`, and the starts in it, for an event that first starts at
/// `first`. Nothing when it is further away than a date can say.
fn period(rule: &Rule, first: NaiveDateTime, k: i64) -> Option<(NaiveDate, Vec<NaiveDateTime>)> {
    WALKED.with(|n| n.set(n.get() + 1));
    let step = k.checked_mul(rule.interval.into())?;
    let (date, time) = (first.date(), first.time());
    let days = |n: i64| Some(Days::new(n.try_into().ok()?));
    let (begins, on): (NaiveDate, Vec<NaiveDate>) = match rule.freq {
        Freq::Daily => {
            let day = date.checked_add_days(days(step)?)?;
            let ok =
                rule.by_day.is_empty() || rule.by_day.iter().any(|(_, wd)| *wd == day.weekday());
            (day, if ok { vec![day] } else { vec![] })
        }
        Freq::Weekly => {
            let first_day = date.weekday().num_days_from_monday();
            let week = date
                .checked_sub_days(Days::new(first_day.into()))?
                .checked_add_days(days(step.checked_mul(7)?)?)?;
            let mut on: Vec<u32> = if rule.by_day.is_empty() {
                vec![first_day]
            } else {
                rule.by_day
                    .iter()
                    .map(|(_, wd)| wd.num_days_from_monday())
                    .collect()
            };
            on.sort_unstable();
            on.dedup();
            let on = on.into_iter();
            let on = on.filter_map(|d| week.checked_add_days(Days::new(d.into())));
            (week, on.collect())
        }
        Freq::Monthly => {
            let month = date
                .with_day(1)?
                .checked_add_months(Months::new(step.try_into().ok()?))?;
            let on = days_in(rule, month.year(), month.month(), date.day()).into_iter();
            (month, on.filter_map(|d| month.with_day(d)).collect())
        }
        Freq::Yearly => {
            let y = i64::from(date.year()).checked_add(step)?.try_into().ok()?;
            let m = rule.by_month.unwrap_or(date.month());
            let month = NaiveDate::from_ymd_opt(y, m, 1)?;
            let on = days_in(rule, y, m, date.day()).into_iter();
            (month, on.filter_map(|d| month.with_day(d)).collect())
        }
    };
    Some((begins, on.into_iter().map(|d| d.and_time(time)).collect()))
}

/// A period of `rule` that ends before `from`, [`MAX_BEFORE`] of them or more before it.
fn skipped(rule: &Rule, first: NaiveDateTime, from: NaiveDateTime) -> i64 {
    // With a number of times, each has to be counted.
    if rule.count.is_some() || from <= first {
        return 0;
    }
    let days = (from - first).num_days();
    let months = i64::from(from.year() - first.year()) * 12 + i64::from(from.month())
        - i64::from(first.month());
    let periods = match rule.freq {
        Freq::Daily => days,
        Freq::Weekly => days / 7,
        Freq::Monthly => months,
        Freq::Yearly => months / 12,
    };
    (periods / i64::from(rule.interval.max(1)) - MAX_BEFORE as i64 - 1).max(0)
}

thread_local! {
    static WALKED: Cell<u64> = const { Cell::new(0) };
}

/// How many periods of repeat rules this thread has walked: what the queries cost. For tests.
#[doc(hidden)]
pub fn periods_walked() -> u64 {
    WALKED.with(Cell::get)
}

/// The first start, the rule and the name of the zone it is followed in.
type EndKey = (NaiveDateTime, Rule, &'static str);

fn count_ends() -> &'static Mutex<HashMap<EndKey, NaiveDateTime>> {
    static ENDS: OnceLock<Mutex<HashMap<EndKey, NaiveDateTime>>> = OnceLock::new();
    ENDS.get_or_init(Mutex::default)
}

/// The last start of `rule` (which has a number of times) for an event that first starts at
/// `first`. Finding it means walking every start from the first, so it is found once and
/// remembered: a view or a reminder's wake far from the first start doesn't walk it again.
fn count_end(rule: &Rule, first: NaiveDateTime, zone: Tz) -> NaiveDateTime {
    let key = (first, rule.clone(), zone.name());
    let known = count_ends()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .copied();
    if let Some(end) = known {
        return end;
    }
    let end = walk(rule, first, first, NaiveDateTime::MAX, zone)
        .last()
        .copied()
        .unwrap_or(first);
    let mut all = count_ends().lock().unwrap_or_else(|e| e.into_inner());
    if all.len() >= MAX_ENDS {
        all.clear();
    }
    all.insert(key, end);
    end
}

/// The starts of `event`, in its own zone, up to and including `last`, before the excepted
/// ones are taken out: its first one, then those from `from` on and some before it. The first
/// start always counts, as RFC 5545 says, and so does every excepted one towards COUNT.
fn starts(
    event: &Event,
    from: NaiveDateTime,
    last: NaiveDateTime,
    person: &Tz,
) -> Vec<NaiveDateTime> {
    let first = event.when.start_local();
    if first > last {
        return vec![];
    }
    let Repeat::Rule(rule) = &event.repeat else {
        return vec![first];
    };
    let zone = own_zone(event, person);
    if rule.count.is_none() || from <= first {
        return walk(rule, first, from, last, zone);
    }
    // A number of times is the same as an end at the last of them, which lets the walk start
    // near `from` instead of at the first start.
    let end = count_end(rule, first, zone);
    let ended = Rule {
        count: None,
        until: Some(Until::Local(end)),
        ..rule.clone()
    };
    walk(&ended, first, from, last, zone)
}

/// [`starts`] for a repeat by `rule`.
fn walk(
    rule: &Rule,
    first: NaiveDateTime,
    from: NaiveDateTime,
    last: NaiveDateTime,
    zone: Tz,
) -> Vec<NaiveDateTime> {
    let within_until = |t: NaiveDateTime| match &rule.until {
        None => true,
        Some(Until::Date(d)) => t.date() <= *d,
        Some(Until::Local(u)) => t <= *u,
        Some(Until::Utc(u)) => to_utc(&zone, t) <= *u,
    };
    let mut out = vec![first];
    let limit = rule.count.map(|c| c as usize).unwrap_or(usize::MAX);
    let mut empty = 0;
    let begin = skipped(rule, first, from);
    'periods: for k in begin..begin + MAX_STEPS {
        let Some((begins, on)) = period(rule, first, k) else {
            break;
        };
        // A day of the week that seven steps didn't reach is never reached.
        empty = if on.is_empty() { empty + 1 } else { 0 };
        if begins > last.date() || (rule.freq == Freq::Daily && empty == 7) {
            break;
        }
        for t in on {
            if t <= first {
                continue;
            }
            if out.len() >= limit || !within_until(t) || t > last {
                break 'periods;
            }
            out.push(t);
            if out.len() > MAX_OCCURRENCES * 10 {
                break 'periods;
            }
        }
    }
    out
}

/// The zone the event's own times are in.
fn own_zone(event: &Event, person: &Tz) -> Tz {
    match &event.when {
        When::Timed { zone, .. } => zone_of(zone, person),
        When::AllDay { .. } => *person,
    }
}

/// When the repeat of `event` that starts at `start`, in its own zone, is on.
pub fn span_at(event: &Event, start: NaiveDateTime, person: &Tz) -> Span {
    let length = event.when.length();
    match &event.when {
        When::AllDay { .. } => Span::AllDay {
            start: start.date(),
            end: start.date() + length,
        },
        When::Timed { .. } => {
            let zone = own_zone(event, person);
            let begins = to_utc(&zone, start);
            // A start the clocks skipped is moved forward; its end goes with it, so it keeps
            // its length and doesn't end before it starts.
            let skipped = matches!(zone.from_local_datetime(&start), LocalResult::None);
            Span::Timed {
                start: begins,
                end: if skipped {
                    begins + length
                } else {
                    to_utc(&zone, start + length)
                },
            }
        }
    }
}

/// Every time `event` (in calendar `calendar`) is on that overlaps `from..to`, in order.
pub fn occurrences_of(
    calendar: Uuid,
    event: &Event,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    person: &Tz,
) -> Vec<Occurrence> {
    // A day either side covers any offset between the zones.
    let [first, last] = [from, to].map(|t| t.with_timezone(&own_zone(event, person)).naive_local());
    let (first, last) = (first - TimeDelta::days(1), last + TimeDelta::days(1));
    let repeats = matches!(event.repeat, Repeat::Rule(_));
    let except: HashSet<&NaiveDateTime> = event.except.iter().collect();
    let all = starts(event, first, last, person);
    let before = all.partition_point(|start| *start < first);
    let mut out = Vec::new();
    for start in all.into_iter().skip(before.saturating_sub(MAX_BEFORE)) {
        if except.contains(&start) {
            continue;
        }
        let o = Occurrence {
            calendar,
            uid: event.uid.clone(),
            title: event.title.clone(),
            span: span_at(event, start, person),
            instance: start,
            repeats,
            repeat_unknown: matches!(event.repeat, Repeat::Unsupported(_)),
        };
        // Overlaps: starts before the end of the range, and ends after its start (an event
        // with no length counts when it starts inside).
        let (s, e) = (o.starts(person), o.ends(person));
        if s < to && (e > from || (s == e && s >= from)) {
            out.push(o);
        }
    }
    out
}

/// A reminder to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub at: DateTime<Utc>,
    pub minutes_before: i64,
    pub occurrence: Occurrence,
}

/// Reminders that fall after `after` and up to `until`, in order. The caller keeps `after`
/// (the last time it looked) on disk, so reminders missed while the computer was off show
/// when it's back.
pub fn reminders_due(
    events: &[(Uuid, Event)],
    after: DateTime<Utc>,
    until: DateTime<Utc>,
    person: &Tz,
) -> Vec<Due> {
    let mut out = Vec::new();
    for (cal, ev) in events {
        if ev.reminders.is_empty() {
            continue;
        }
        let lead = ev.reminders.iter().copied().max().unwrap_or(0).max(0);
        let to = until + TimeDelta::minutes(lead) + TimeDelta::seconds(1);
        for o in occurrences_of(*cal, ev, after, to, person) {
            let start = o.starts(person);
            for &m in &ev.reminders {
                let at = start - TimeDelta::minutes(m);
                if at > after && at <= until {
                    out.push(Due {
                        at,
                        minutes_before: m,
                        occurrence: o.clone(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then(a.occurrence.uid.cmp(&b.occurrence.uid))
    });
    out
}

/// The last reminder whose time is over, for the next time each event is on.
pub fn reminders_over(events: &[(Uuid, Event)], now: DateTime<Utc>, person: &Tz) -> Vec<Due> {
    let next = |(cal, ev): &(Uuid, Event)| {
        let lead = ev.reminders.iter().copied().max()?.max(0);
        let to = now + TimeDelta::minutes(lead) + TimeDelta::seconds(1);
        let occurrence = occurrences_of(*cal, ev, now, to, person)
            .into_iter()
            .filter(|o| o.starts(person) > now)
            .min_by_key(|o| o.starts(person))?;
        let start = occurrence.starts(person);
        let over = |m: &i64| start - TimeDelta::minutes(*m) <= now;
        let minutes_before = ev.reminders.iter().copied().filter(over).min()?;
        Some(Due {
            at: start - TimeDelta::minutes(minutes_before),
            minutes_before,
            occurrence,
        })
    };
    events.iter().filter_map(next).collect()
}

#[derive(Debug)]
pub enum CalendarError {
    /// The end is before the start.
    Backwards,
    TitleTooLong,
    ReminderTooEarly,
    /// Not in [`YEARS`].
    TooFar,
    /// A UID no page could name it by.
    BadUid,
    /// More than [`MAX_IMPORT`] events in one file.
    TooMany,
    /// No event with this UID in this calendar, or already one when adding.
    NoSuchEvent,
    AlreadyThere,
    NoSuchCalendar,
    Io(io::Error),
}

impl From<io::Error> for CalendarError {
    fn from(e: io::Error) -> Self {
        CalendarError::Io(e)
    }
}

impl std::fmt::Display for CalendarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalendarError::Backwards => write!(f, "The end is before the start."),
            CalendarError::TitleTooLong => write!(f, "The title is too long."),
            CalendarError::ReminderTooEarly => {
                write!(f, "A reminder can be at most four weeks before.")
            }
            CalendarError::TooFar => {
                write!(
                    f,
                    "Calendar can't keep that day. Choose one before the year 9999."
                )
            }
            CalendarError::BadUid => write!(f, "That event has no name Calendar can use."),
            CalendarError::TooMany => write!(f, "There are too many events for Calendar."),
            CalendarError::NoSuchEvent => write!(f, "That event isn't there any more."),
            CalendarError::AlreadyThere => write!(f, "That event is there already."),
            CalendarError::NoSuchCalendar => write!(f, "That calendar isn't there any more."),
            CalendarError::Io(e) => write!(f, "Could not save the calendar: {e}"),
        }
    }
}

impl std::error::Error for CalendarError {}

fn check(e: &Event) -> Result<(), CalendarError> {
    if e.when.is_backwards() {
        return Err(CalendarError::Backwards);
    }
    let (first, last) = match &e.when {
        When::AllDay { start, end } => (*start, *end),
        When::Timed { start, end, .. } => (start.date(), end.date()),
    };
    if !YEARS.contains(&first.year()) || !YEARS.contains(&last.year()) {
        return Err(CalendarError::TooFar);
    }
    if e.uid.len() > MAX_UID {
        return Err(CalendarError::BadUid);
    }
    if e.title.chars().count() > MAX_TITLE {
        return Err(CalendarError::TitleTooLong);
    }
    if e.reminders
        .iter()
        .any(|&m| !(0..=MAX_REMINDER_MINUTES).contains(&m))
    {
        return Err(CalendarError::ReminderTooEarly);
    }
    Ok(())
}

/// A calendar file's name and events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calendar {
    pub id: Uuid,
    pub name: String,
    pub events: Vec<Event>,
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    /// Events the calendar has already.
    pub already: usize,
    /// Events the calendar has with other details, left as they are there.
    pub different: usize,
    /// Events that couldn't be read.
    pub skipped: usize,
    /// Those of the added ones that are in a time zone nobody knows.
    pub no_zone: usize,
    /// Those of the added ones with a reminder Calendar can't show.
    pub no_reminder: usize,
}

/// `event` as it is read again once it was saved.
fn once_saved(event: &Event) -> Option<Event> {
    let mut read = crate::ical::read(
        crate::ical::write("", std::slice::from_ref(event)).as_bytes(),
        event.created,
    );
    let saved = read.events.pop()?;
    (read.events.is_empty() && read.skipped == 0 && saved.uid == event.uid).then_some(saved)
}

/// Whether both say the same, whenever they were made.
fn same(a: &Event, b: &Event) -> bool {
    let bare = |e: &Event| Event {
        created: 0,
        updated: 0,
        extras: Vec::new(),
        ..e.clone()
    };
    bare(a) == bare(b)
}

fn no_zone(event: &Event) -> bool {
    matches!(&event.when, When::Timed { zone: Zone::Named(name), .. } if name.parse::<Tz>().is_err())
}

/// `<root>/calendars/<id>.ics`, one per calendar, and `<root>/deleted/` for the bin.
pub struct CalendarStore {
    root: PathBuf,
}

impl CalendarStore {
    /// Opens the store, making a "Personal" calendar when there's none.
    pub fn open(root: &Path) -> io::Result<CalendarStore> {
        fs::create_dir_all(root.join("calendars"))?;
        fs::create_dir_all(root.join("deleted"))?;
        let s = CalendarStore {
            root: root.to_path_buf(),
        };
        if s.ids()?.is_empty() {
            s.add_calendar("Personal")?;
        }
        Ok(s)
    }

    /// Only to read what is there: makes nothing.
    pub fn to_read(root: &Path) -> CalendarStore {
        CalendarStore {
            root: root.to_path_buf(),
        }
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.root.join("calendars").join(format!("{id}.ics"))
    }

    fn ids(&self) -> io::Result<Vec<Uuid>> {
        let mut out = Vec::new();
        for e in fs::read_dir(self.root.join("calendars"))?.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "ics")
                && let Some(id) = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<Uuid>().ok())
            {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Every calendar, by name.
    pub fn calendars(&self) -> io::Result<Vec<Calendar>> {
        let mut out = Vec::new();
        for id in self.ids()? {
            out.push(self.calendar(id)?);
        }
        out.sort_by_cached_key(|c| (c.name.to_lowercase(), c.id));
        Ok(out)
    }

    pub fn calendar(&self, id: Uuid) -> io::Result<Calendar> {
        let bytes = fs::read(self.path(id))?;
        let read = crate::ical::read(&bytes, 0);
        Ok(Calendar {
            id,
            name: read.name.unwrap_or_default(),
            events: read.events,
        })
    }

    fn write(&self, c: &Calendar) -> io::Result<()> {
        write_atomic(
            &self.path(c.id),
            crate::ical::write(&c.name, &c.events).as_bytes(),
        )
    }

    pub fn add_calendar(&self, name: &str) -> io::Result<Uuid> {
        let c = Calendar {
            id: Uuid::new_v4(),
            name: name.to_string(),
            events: Vec::new(),
        };
        self.write(&c)?;
        Ok(c.id)
    }

    pub fn rename_calendar(&self, id: Uuid, name: &str) -> Result<(), CalendarError> {
        let mut c = self.existing(id)?;
        c.name = name.to_string();
        Ok(self.write(&c)?)
    }

    fn existing(&self, id: Uuid) -> Result<Calendar, CalendarError> {
        self.calendar(id).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => CalendarError::NoSuchCalendar,
            _ => CalendarError::Io(e),
        })
    }

    pub fn add(&self, calendar: Uuid, event: &Event) -> Result<(), CalendarError> {
        check(event)?;
        let mut c = self.existing(calendar)?;
        if c.events.iter().any(|e| e.uid == event.uid) {
            return Err(CalendarError::AlreadyThere);
        }
        c.events.push(event.clone());
        Ok(self.write(&c)?)
    }

    /// Replaces the event with the same UID.
    pub fn change(&self, calendar: Uuid, event: &Event) -> Result<(), CalendarError> {
        check(event)?;
        let mut c = self.existing(calendar)?;
        let slot = c
            .events
            .iter_mut()
            .find(|e| e.uid == event.uid)
            .ok_or(CalendarError::NoSuchEvent)?;
        *slot = event.clone();
        Ok(self.write(&c)?)
    }

    /// Takes one repeat out of an event, and puts `instead` in its place if there is one.
    pub fn take_out(
        &self,
        calendar: Uuid,
        uid: &str,
        repeat: NaiveDateTime,
        instead: Option<&Event>,
    ) -> Result<(), CalendarError> {
        let mut c = self.existing(calendar)?;
        let event = c
            .events
            .iter_mut()
            .find(|e| e.uid == uid)
            .ok_or(CalendarError::NoSuchEvent)?;
        if !event.except.contains(&repeat) {
            event.except.push(repeat);
        }
        if let Some(new) = instead {
            check(new)?;
            c.events.push(new.clone());
        }
        Ok(self.write(&c)?)
    }

    /// Takes out the events an import just added, but for those that were changed since: how many
    /// these are. They aren't kept in the bin: the file has them.
    pub fn undo_import(&self, calendar: Uuid, added: &[Event]) -> Result<usize, CalendarError> {
        let mut c = self.existing(calendar)?;
        let added: HashMap<&str, &Event> = added.iter().map(|e| (e.uid.as_str(), e)).collect();
        let mut changed = 0;
        c.events.retain(|e| match added.get(e.uid.as_str()) {
            None => true,
            Some(was) if *was == e => false,
            Some(_) => {
                changed += 1;
                true
            }
        });
        self.write(&c)?;
        Ok(changed)
    }

    /// Takes the event out and keeps it in the bin for 30 days, with the calendar it was in.
    pub fn delete(&self, calendar: Uuid, uid: &str) -> Result<(), CalendarError> {
        let mut c = self.existing(calendar)?;
        let i = c
            .events
            .iter()
            .position(|e| e.uid == uid)
            .ok_or(CalendarError::NoSuchEvent)?;
        let event = c.events.remove(i);
        let bin = self
            .root
            .join("deleted")
            .join(format!("{}.ics", Uuid::new_v4()));
        write_atomic(
            &bin,
            crate::ical::write_deleted(calendar, &event).as_bytes(),
        )?;
        self.write(&c)?;
        sync_dir(&self.root.join("deleted"))?;
        Ok(())
    }

    /// Puts a deleted event back in the calendar it came from, or in the first calendar when
    /// that one is gone. Returns the calendar.
    pub fn restore(&self, uid: &str) -> Result<Uuid, CalendarError> {
        for e in fs::read_dir(self.root.join("deleted"))?.flatten() {
            let Ok(bytes) = fs::read(e.path()) else {
                continue;
            };
            let read = crate::ical::read(&bytes, 0);
            let from = read.from.and_then(|f| f.parse::<Uuid>().ok());
            let Some(event) = read.events.into_iter().find(|ev| ev.uid == uid) else {
                continue;
            };
            let target = match from {
                Some(id) if self.path(id).exists() => id,
                _ => *self.ids()?.first().ok_or(CalendarError::NoSuchCalendar)?,
            };
            self.add(target, &event)?;
            fs::remove_file(e.path())?;
            sync_dir(&self.root.join("deleted"))?;
            return Ok(target);
        }
        Err(CalendarError::NoSuchEvent)
    }

    /// Removes bin entries deleted more than 30 days before `now`. Returns how many.
    pub fn purge_deleted(&self, now: i64) -> usize {
        let Ok(rd) = fs::read_dir(self.root.join("deleted")) else {
            return 0;
        };
        let mut n = 0;
        for e in rd.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .is_some_and(|d| now - d.as_secs() as i64 > BIN_DAYS * 86_400);
            if old && fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        n
    }

    /// Adds the events of an `.ics` file to `calendar`. Events it has already (by UID) are left
    /// as they are, so importing the same file twice adds nothing.
    pub fn import_ics(
        &self,
        calendar: Uuid,
        bytes: &[u8],
        now: i64,
    ) -> Result<Imported, CalendarError> {
        let (c, done, _) = self.plan_import(calendar, bytes, now)?;
        self.write(&c)?;
        Ok(done)
    }

    /// What [`import_ics`](Self::import_ics) would do, and the events it would add, in the
    /// file's order. Nothing is written.
    pub fn preview_ics(
        &self,
        calendar: Uuid,
        bytes: &[u8],
        now: i64,
    ) -> Result<(Imported, Vec<Event>), CalendarError> {
        let (mut c, done, new) = self.plan_import(calendar, bytes, now)?;
        Ok((done, c.events.split_off(new)))
    }

    /// `calendar` with the file's new events at its end (from the index returned), and what
    /// an import does.
    fn plan_import(
        &self,
        calendar: Uuid,
        bytes: &[u8],
        now: i64,
    ) -> Result<(Calendar, Imported, usize), CalendarError> {
        let read = crate::ical::read(bytes, now);
        if read.events.len() + read.skipped > MAX_IMPORT {
            return Err(CalendarError::TooMany);
        }
        let mut c = self.existing(calendar)?;
        let new = c.events.len();
        let mut there: HashMap<String, usize> = HashMap::new();
        for (i, e) in c.events.iter().enumerate() {
            there.entry(e.uid.clone()).or_insert(i);
        }
        let mut done = Imported {
            skipped: read.skipped,
            ..Imported::default()
        };
        for ev in read.events {
            let Some(ev) = once_saved(&ev).filter(|ev| check(ev).is_ok()) else {
                done.skipped += 1;
                continue;
            };
            if let Some(i) = there.get(&ev.uid) {
                if same(&c.events[*i], &ev) {
                    done.already += 1;
                } else {
                    done.different += 1;
                }
                continue;
            }
            done.added += 1;
            done.no_zone += usize::from(no_zone(&ev));
            done.no_reminder += usize::from(crate::ical::has_other_alarm(&ev));
            there.insert(ev.uid.clone(), c.events.len());
            c.events.push(ev);
        }
        Ok((c, done, new))
    }

    pub fn export_ics(&self, calendar: Uuid) -> Result<String, CalendarError> {
        let c = self.existing(calendar)?;
        Ok(crate::ical::write(&c.name, &c.events))
    }

    /// Everything on in `from..to`, in every calendar, by start time.
    pub fn occurrences(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        person: &Tz,
    ) -> io::Result<Vec<Occurrence>> {
        let mut out = Vec::new();
        for c in self.calendars()? {
            for ev in &c.events {
                out.extend(occurrences_of(c.id, ev, from, to, person));
            }
        }
        out.sort_by(|a, b| {
            a.starts(person)
                .cmp(&b.starts(person))
                .then_with(|| a.title.cmp(&b.title))
        });
        out.truncate(MAX_OCCURRENCES);
        Ok(out)
    }

    /// See [`reminders_due`].
    pub fn reminders_due(
        &self,
        after: DateTime<Utc>,
        until: DateTime<Utc>,
        person: &Tz,
    ) -> io::Result<Vec<Due>> {
        let mut all = Vec::new();
        for c in self.calendars()? {
            all.extend(c.events.into_iter().map(|e| (c.id, e)));
        }
        Ok(reminders_due(&all, after, until, person))
    }
}
