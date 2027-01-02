//! `.ics` files for Calendar (RFC 5545): events, their repeats, exceptions and reminders.
//!
//! Reading is lenient, as with `.vcf` files: lines Calendar doesn't use are kept and written
//! back, a repeat it can't follow is kept as written, and an event that can't be read is
//! skipped and counted, never the whole file.

use crate::calendar::{Event, Freq, Line, Repeat, Rule, Until, When, YEARS, Zone, to_utc};
use chrono::{
    DateTime, Datelike, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone, Utc,
    Weekday,
};
use chrono_tz::Tz;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Parts inside parts inside an event: real files have two or three.
const MAX_DEPTH: usize = 20;
/// Every step of a rule with a number of times has to be counted.
const MAX_COUNT: u32 = 10_000;
/// As many as Calendar's form takes.
const MAX_REMINDERS: usize = 50;

/// What [`read`] found.
#[derive(Debug, Default)]
pub struct Read {
    /// `X-WR-CALNAME`, the calendar's name.
    pub name: Option<String>,
    /// `X-PLUTOS-FROM`: for an event in the bin, the calendar it was in.
    pub from: Option<String>,
    pub events: Vec<Event>,
    pub skipped: usize,
}

/// One calendar as a file.
pub fn write(name: &str, events: &[Event]) -> String {
    write_with(&[("X-WR-CALNAME", name)], events)
}

/// A deleted event, with the calendar it came from.
pub fn write_deleted(from: Uuid, event: &Event) -> String {
    write_with(
        &[("X-PLUTOS-FROM", &from.to_string())],
        std::slice::from_ref(event),
    )
}

/// The events in `bytes`. Events without a creation time get `now`.
pub fn read(bytes: &[u8], now: i64) -> Read {
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes));
    let mut out = Read::default();
    let mut stack: Vec<String> = Vec::new();
    let mut event: Vec<Prop> = Vec::new();
    // The lines of a part inside an event: an alarm, or something Calendar keeps as it is.
    let mut inner: Vec<Prop> = Vec::new();
    let mut alarms: Vec<Vec<Prop>> = Vec::new();
    let mut kept: Vec<Line> = Vec::new();
    let mut parsed: Vec<Parsed> = Vec::new();
    for line in unfold(&text) {
        let Some(p) = Prop::parse(line) else {
            continue;
        };
        let depth_in_event = stack.iter().position(|s| s == "VEVENT");
        if p.name == "BEGIN" {
            let what = p.value().to_ascii_uppercase();
            if what == "VEVENT" && depth_in_event.is_none() {
                event.clear();
                inner.clear();
                alarms.clear();
                kept.clear();
            } else if depth_in_event.is_some() {
                inner.push(p);
            }
            if stack.len() < MAX_DEPTH {
                stack.push(what);
            }
            continue;
        }
        if p.name == "END" {
            let what = p.value().to_ascii_uppercase();
            let Some(pos) = stack.iter().rposition(|s| *s == what) else {
                continue;
            };
            // Parts left open inside are closed with this one.
            stack.truncate(pos);
            if what == "VEVENT" && depth_in_event == Some(pos) {
                match to_event(std::mem::take(&mut event), &alarms, &kept, now) {
                    Some(ev) => parsed.push(ev),
                    None => out.skipped += 1,
                }
            } else if depth_in_event.is_some_and(|d| pos == d + 1) {
                inner.push(p);
                let part = std::mem::take(&mut inner);
                if what == "VALARM" {
                    alarms.push(part);
                } else {
                    kept.extend(part.iter().map(Prop::line));
                }
            } else if depth_in_event.is_some() {
                inner.push(p);
            }
            continue;
        }
        match (stack.last().map(String::as_str), depth_in_event) {
            (Some("VEVENT"), Some(_)) => event.push(p),
            (_, Some(_)) => inner.push(p),
            (Some("VCALENDAR"), None) => match p.name.as_str() {
                "X-WR-CALNAME" => out.name = Some(unescape(p.value())),
                "X-PLUTOS-FROM" => out.from = Some(p.value().to_string()),
                _ => {}
            },
            _ => {}
        }
    }
    if stack.iter().any(|s| s == "VEVENT") {
        // The file stopped inside an event.
        out.skipped += 1;
    }
    out.events = with_exceptions(parsed);
    out
}

/// An event as read, with what makes it a changed repeat of another.
struct Parsed {
    event: Event,
    recurrence_id: Option<Stamp>,
    cancelled: bool,
}

/// A changed repeat (`RECURRENCE-ID`) becomes an event of its own, and the event it repeats
/// leaves that time out. A cancelled one only leaves it out.
fn with_exceptions(parsed: Vec<Parsed>) -> Vec<Event> {
    let mut masters: Vec<Event> = Vec::new();
    let mut changed: Vec<Parsed> = Vec::new();
    for p in parsed {
        if p.recurrence_id.is_some() {
            changed.push(p);
        } else if !p.cancelled {
            masters.push(p.event);
        }
    }
    let mut by_uid: HashMap<String, usize> = HashMap::new();
    for (i, e) in masters.iter().enumerate() {
        by_uid.entry(e.uid.clone()).or_insert(i);
    }
    let mut out = masters;
    let mut taken_out: HashSet<(usize, NaiveDateTime)> = by_uid
        .values()
        .flat_map(|i| out[*i].except.iter().map(|at| (*i, *at)))
        .collect();
    for p in changed {
        let id = p.recurrence_id.expect("only changed repeats");
        // The repeat it changes, in the form and zone of the event it repeats: the changed
        // one may be written in another zone.
        let master = by_uid.get(&p.event.uid);
        let at = instance_at(&id, master.map_or(&p.event.when, |i| &out[*i].when));
        if let Some(i) = master
            && taken_out.insert((*i, at))
        {
            out[*i].except.push(at);
        }
        if !p.cancelled {
            let mut ev = p.event;
            ev.uid = format!("{}#{}", ev.uid, at.format("%Y%m%dT%H%M%S"));
            ev.repeat = Repeat::Never;
            ev.except.clear();
            out.push(ev);
        }
    }
    out
}

/// Joins folded lines: one that starts with a space or a tab goes on the one before it.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split('\n').flat_map(|l| l.split('\r')) {
        if raw.is_empty() {
            continue;
        }
        if raw.starts_with([' ', '\t'])
            && let Some(last) = out.last_mut()
        {
            last.push_str(&raw[1..]);
        } else {
            out.push(raw.to_string());
        }
    }
    out
}

/// Where `sep` first is in `s` outside double quotes.
fn outside_quotes(s: &str, sep: char) -> Option<usize> {
    let at = s.find(sep)?;
    if !s[..at].contains('"') {
        return Some(at);
    }
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            return Some(i);
        }
    }
    None
}

/// One content line: `NAME[;param...]:value`.
#[derive(Debug, Clone)]
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    /// The line as it was.
    raw: String,
    /// Where the value starts in `raw`.
    value_at: usize,
}

impl Prop {
    fn parse(line: String) -> Option<Prop> {
        let colon = outside_quotes(&line, ':')?;
        let mut head = &line[..colon];
        let mut parts: Vec<&str> = Vec::new();
        while let Some(at) = outside_quotes(head, ';') {
            parts.push(&head[..at]);
            head = &head[at + 1..];
        }
        parts.push(head);
        let name = parts[0].trim().to_ascii_uppercase();
        if name.is_empty() {
            return None;
        }
        let params = parts[1..]
            .iter()
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| {
                (
                    k.trim().to_ascii_uppercase(),
                    v.trim().trim_matches('"').to_string(),
                )
            })
            .collect();
        Some(Prop {
            name,
            params,
            value_at: colon + 1,
            raw: line,
        })
    }

    fn value(&self) -> &str {
        &self.raw[self.value_at..]
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn line(&self) -> Line {
        Line(self.raw.clone())
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            c => out.push(c),
        }
    }
    out
}

/// Outlook names zones the Windows way. The common ones, as IANA names.
const WINDOWS_ZONES: &[(&str, &str)] = &[
    ("UTC", "UTC"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Romance Standard Time", "Europe/Paris"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("India Standard Time", "Asia/Kolkata"),
    ("Nepal Standard Time", "Asia/Kathmandu"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Mountain Standard Time", "America/Denver"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("Central Standard Time", "America/Chicago"),
    ("Eastern Standard Time", "America/New_York"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("Canada Central Standard Time", "America/Regina"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Argentina Standard Time", "America/Buenos_Aires"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
];

/// A `TZID` as a zone Calendar knows: an IANA name (some writers put a prefix such as
/// `/mozilla.org/20050126_1/` before it), a Windows name, or else the name as it is, for a time
/// that follows the person.
fn zone_named(tzid: &str) -> Zone {
    let t = tzid.trim();
    if t.eq_ignore_ascii_case("UTC") || t.eq_ignore_ascii_case("Etc/UTC") || t == "Z" {
        return Zone::Utc;
    }
    if t.parse::<Tz>().is_ok() {
        return Zone::Named(t.to_string());
    }
    // `/mozilla.org/20050126_1/Europe/Berlin`: the last two parts.
    let parts: Vec<&str> = t.trim_matches('/').split('/').collect();
    for n in [3, 2] {
        if parts.len() >= n {
            let tail = parts[parts.len() - n..].join("/");
            if tail.parse::<Tz>().is_ok() {
                return Zone::Named(tail);
            }
        }
    }
    match WINDOWS_ZONES
        .iter()
        .find(|(w, _)| w.eq_ignore_ascii_case(t))
    {
        Some((_, "UTC")) => Zone::Utc,
        Some((_, iana)) => Zone::Named(iana.to_string()),
        None => Zone::Named(t.to_string()),
    }
}

/// A date or a date and time, as written.
#[derive(Debug, Clone, PartialEq)]
enum Stamp {
    Date(NaiveDate),
    Time(NaiveDateTime, Zone),
}

/// `20261224` and `20261224T090000`, as nearly every file writes them. Anything else, and any
/// that isn't a real day or time, is `None` here and left to chrono's own slower reading.
fn plain_day(b: &[u8]) -> Option<NaiveDate> {
    let [y1, y2, y3, y4, m1, m2, d1, d2] = *b else {
        return None;
    };
    NaiveDate::from_ymd_opt(
        number(&[y1, y2, y3, y4])? as i32,
        number(&[m1, m2])?,
        number(&[d1, d2])?,
    )
}

fn plain_time(b: &[u8]) -> Option<NaiveDateTime> {
    let (day, rest) = b.split_at_checked(8)?;
    let [b'T', h1, h2, m1, m2, s1, s2] = *rest else {
        return None;
    };
    plain_day(day)?.and_hms_opt(number(&[h1, h2])?, number(&[m1, m2])?, number(&[s1, s2])?)
}

fn number(digits: &[u8]) -> Option<u32> {
    digits.iter().try_fold(0, |n, d| {
        d.is_ascii_digit().then(|| n * 10 + u32::from(d - b'0'))
    })
}

fn parse_stamp(value: &str, tzid: Option<&str>, date_only: bool) -> Option<Stamp> {
    let v = value.trim();
    if date_only || (v.len() == 8 && !v.contains('T')) {
        let day =
            plain_day(v.as_bytes()).or_else(|| NaiveDate::parse_from_str(v, "%Y%m%d").ok())?;
        return YEARS.contains(&day.year()).then_some(Stamp::Date(day));
    }
    let utc = v.strip_suffix(['Z', 'z']);
    let local = utc.unwrap_or(v);
    let t = plain_time(local.as_bytes())
        .or_else(|| NaiveDateTime::parse_from_str(local, "%Y%m%dT%H%M%S").ok())?;
    if !YEARS.contains(&t.year()) {
        return None;
    }
    if utc.is_some() {
        return Some(Stamp::Time(t, Zone::Utc));
    }
    Some(Stamp::Time(
        t,
        tzid.map(zone_named).unwrap_or(Zone::Floating),
    ))
}

fn stamp_of(p: &Prop) -> Option<Stamp> {
    parse_stamp(
        p.value(),
        p.param("TZID"),
        p.param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE")),
    )
}

/// `stamp` as a wall-clock time in `zone`. Times in another named zone (or UTC) are moved;
/// floating times can't be, so they stay as written.
fn local_in(stamp: &Stamp, zone: &Zone) -> NaiveDateTime {
    let known = |zone: &Zone| -> Option<Tz> {
        match zone {
            Zone::Utc => Some(Tz::UTC),
            Zone::Named(name) => name.parse().ok(),
            Zone::Floating => None,
        }
    };
    match stamp {
        Stamp::Date(d) => d.and_time(NaiveTime::MIN),
        Stamp::Time(t, z) => match (known(z), known(zone)) {
            (Some(from), Some(to)) if from != to => {
                to_utc(&from, *t).with_timezone(&to).naive_local()
            }
            _ => *t,
        },
    }
}

/// `stamp` as a start of an event that is `when`: the day, for an all-day event; else the
/// wall-clock time in its zone, with a date alone at the event's own time of day.
fn instance_at(stamp: &Stamp, when: &When) -> NaiveDateTime {
    match (when, stamp) {
        (When::AllDay { .. }, _) => local_in(stamp, &Zone::Floating)
            .date()
            .and_time(NaiveTime::MIN),
        (When::Timed { start, .. }, Stamp::Date(d)) => d.and_time(start.time()),
        (When::Timed { zone, .. }, _) => local_in(stamp, zone),
    }
}

/// `[+-]P[nW][nD][T[nH][nM][nS]]`.
fn parse_duration(s: &str) -> Option<TimeDelta> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let s = s.strip_prefix(['P', 'p'])?;
    let (mut total, mut num, mut in_time, mut any) =
        (TimeDelta::zero(), String::new(), false, false);
    for c in s.chars() {
        match c.to_ascii_uppercase() {
            'T' => in_time = true,
            d if d.is_ascii_digit() => num.push(d),
            unit => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                any = true;
                let part = match (unit, in_time) {
                    ('W', false) => TimeDelta::try_weeks(n),
                    ('D', false) => TimeDelta::try_days(n),
                    ('H', true) => TimeDelta::try_hours(n),
                    ('M', true) => TimeDelta::try_minutes(n),
                    ('S', true) => TimeDelta::try_seconds(n),
                    _ => None,
                };
                total = total.checked_add(&part?)?;
            }
        }
    }
    (any && num.is_empty()).then_some(if neg { -total } else { total })
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn weekday_code(w: Weekday) -> &'static str {
    ["MO", "TU", "WE", "TH", "FR", "SA", "SU"][w.num_days_from_monday() as usize]
}

/// The rule, if Calendar can follow it exactly.
fn parse_rule(value: &str) -> Option<Rule> {
    let mut rule = Rule::every(Freq::Daily);
    let mut freq = None;
    let mut wkst_monday = true;
    for part in value.trim().split(';').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=')?;
        let v = v.trim().to_ascii_uppercase();
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match v.as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => return None,
                })
            }
            "INTERVAL" => rule.interval = v.parse().ok().filter(|n| *n >= 1)?,
            "COUNT" => rule.count = Some(v.parse().ok().filter(|n| (1..=MAX_COUNT).contains(n))?),
            "UNTIL" => {
                rule.until = Some(match parse_stamp(&v, None, false)? {
                    Stamp::Date(d) => Until::Date(d),
                    Stamp::Time(t, Zone::Utc) => Until::Utc(Utc.from_utc_datetime(&t)),
                    // Without a zone: the event's own wall-clock time.
                    Stamp::Time(t, _) => Until::Local(t),
                })
            }
            "BYDAY" => {
                for d in v.split(',') {
                    let d = d.trim();
                    if !d.is_ascii() {
                        return None;
                    }
                    let (num, day) = d.split_at(d.len().checked_sub(2)?);
                    let which = if num.is_empty() {
                        None
                    } else {
                        let n: i8 = num.trim_start_matches('+').parse().ok()?;
                        if n == 0 || !(-5..=5).contains(&n) {
                            return None;
                        }
                        Some(n)
                    };
                    let day = (which, weekday(day)?);
                    if !rule.by_day.contains(&day) {
                        rule.by_day.push(day);
                    }
                }
            }
            "BYMONTHDAY" => {
                for d in v.split(',') {
                    let n: i8 = d.trim().parse().ok()?;
                    if n == 0 || !(-31..=31).contains(&n) {
                        return None;
                    }
                    if !rule.by_month_day.contains(&n) {
                        rule.by_month_day.push(n);
                    }
                }
            }
            "BYMONTH" => {
                let m: u32 = v.parse().ok()?;
                if !(1..=12).contains(&m) {
                    return None;
                }
                rule.by_month = Some(m);
            }
            "WKST" => wkst_monday = v == "MO",
            _ => return None,
        }
    }
    rule.freq = freq?;
    let ordinals = rule.by_day.iter().any(|(w, _)| w.is_some());
    let ok = match rule.freq {
        Freq::Daily => !ordinals && rule.by_month_day.is_empty() && rule.by_month.is_none(),
        // The week starts on Monday here; another start only matters every other week or so.
        Freq::Weekly => {
            !ordinals
                && rule.by_month_day.is_empty()
                && rule.by_month.is_none()
                && (wkst_monday || rule.interval == 1 || rule.by_day.len() <= 1)
        }
        Freq::Monthly => rule.by_month.is_none(),
        // Without BYMONTH, these pick days in every month (or week) of the year; Calendar only
        // looks in the month of the start.
        Freq::Yearly => {
            rule.by_month.is_some() || (rule.by_day.is_empty() && rule.by_month_day.is_empty())
        }
    };
    let one_way_to_pick = rule.by_day.is_empty() || rule.by_month_day.is_empty();
    let one_end = rule.count.is_none() || rule.until.is_none();
    (ok && one_way_to_pick && one_end).then_some(rule)
}

/// UNTIL in the form RFC 5545 (3.3.10) asks for: a date for an all-day event, UTC for a time in
/// a zone, and a wall-clock time for a floating one (a UTC one there can't be moved, so it stays).
fn until_text(u: &Until, when: &When) -> String {
    let date = |d: NaiveDate| d.format("%Y%m%d").to_string();
    let local = |t: NaiveDateTime| t.format("%Y%m%dT%H%M%S").to_string();
    let utc = |t: DateTime<Utc>| {
        if t.year() > *YEARS.end() {
            return "99991231T235959Z".to_string();
        }
        t.format("%Y%m%dT%H%M%SZ").to_string()
    };
    // A date counts to its end.
    let last = |d: NaiveDate| d.and_hms_opt(23, 59, 59).expect("a time of day");
    let zone: Option<Tz> = match when {
        When::AllDay { .. } => {
            return match u {
                Until::Date(d) => date(*d),
                Until::Local(t) => date(t.date()),
                Until::Utc(t) => date(t.date_naive()),
            };
        }
        When::Timed {
            zone: Zone::Utc, ..
        } => Some(Tz::UTC),
        When::Timed {
            zone: Zone::Named(n),
            ..
        } => n.parse().ok(),
        When::Timed {
            zone: Zone::Floating,
            ..
        } => None,
    };
    match (u, zone) {
        (Until::Utc(t), _) => utc(*t),
        (Until::Local(t), Some(z)) => utc(to_utc(&z, *t)),
        (Until::Local(t), None) => local(*t),
        (Until::Date(d), Some(z)) => utc(to_utc(&z, last(*d))),
        (Until::Date(d), None) => local(last(*d)),
    }
}

fn rule_text(r: &Rule, when: &When) -> String {
    let mut parts = vec![format!(
        "FREQ={}",
        match r.freq {
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
        }
    )];
    if r.interval > 1 {
        parts.push(format!("INTERVAL={}", r.interval));
    }
    if let Some(c) = r.count {
        parts.push(format!("COUNT={c}"));
    }
    if let Some(u) = &r.until {
        parts.push(format!("UNTIL={}", until_text(u, when)));
    }
    if let Some(m) = r.by_month {
        parts.push(format!("BYMONTH={m}"));
    }
    if !r.by_month_day.is_empty() {
        let days: Vec<String> = r.by_month_day.iter().map(|d| d.to_string()).collect();
        parts.push(format!("BYMONTHDAY={}", days.join(",")));
    }
    if !r.by_day.is_empty() {
        let days: Vec<String> = r
            .by_day
            .iter()
            .map(|(n, w)| match n {
                Some(n) => format!("{n}{}", weekday_code(*w)),
                None => weekday_code(*w).to_string(),
            })
            .collect();
        parts.push(format!("BYDAY={}", days.join(",")));
    }
    parts.join(";")
}

/// Minutes before the start, for an alarm that shows at a time relative to the start.
fn reminder_of(alarm: &[Prop]) -> Option<i64> {
    let trigger = alarm.iter().find(|p| p.name == "TRIGGER")?;
    let related_end = trigger
        .param("RELATED")
        .is_some_and(|r| r.eq_ignore_ascii_case("END"));
    let absolute = trigger
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"));
    if related_end || absolute {
        return None;
    }
    let before = -parse_duration(trigger.value())?;
    let minutes = before.num_minutes();
    // After the start, or not on a whole minute: kept as it was.
    (before >= TimeDelta::zero()
        && before == TimeDelta::minutes(minutes)
        && minutes <= crate::calendar::MAX_REMINDER_MINUTES)
        .then_some(minutes)
}

/// Whether `event` has a reminder that Calendar keeps but can't show. (Apple's Calendar writes one
/// with `ACTION:NONE` in every event that has none.)
pub fn has_other_alarm(event: &Event) -> bool {
    let mut alarm = false;
    for Line(line) in &event.extras {
        let line = line.to_ascii_uppercase();
        match line.as_str() {
            "BEGIN:VALARM" => alarm = true,
            "ACTION:NONE" => alarm = false,
            "END:VALARM" if alarm => return true,
            _ => {}
        }
    }
    false
}

fn to_event(props: Vec<Prop>, alarms: &[Vec<Prop>], kept: &[Line], now: i64) -> Option<Parsed> {
    let get = |name: &str| props.iter().find(|p| p.name == name);
    let start = stamp_of(get("DTSTART")?)?;
    let when = match &start {
        Stamp::Date(d) => {
            let end = match (get("DTEND").and_then(stamp_of), get("DURATION")) {
                (Some(Stamp::Date(e)), _) => e,
                (_, Some(dur)) => {
                    let days = parse_duration(dur.value())?.num_days().max(1);
                    d.checked_add_days(Days::new(days as u64))?
                }
                _ => d.succ_opt()?,
            };
            When::AllDay { start: *d, end }
        }
        Stamp::Time(t, z) => {
            let end = match (get("DTEND").and_then(stamp_of), get("DURATION")) {
                (Some(e), _) => local_in(&e, z),
                (_, Some(dur)) => t.checked_add_signed(parse_duration(dur.value())?)?,
                _ => *t,
            };
            When::Timed {
                start: *t,
                end,
                zone: z.clone(),
            }
        }
    };
    let last = match &when {
        When::AllDay { end, .. } => end.year(),
        When::Timed { end, .. } => end.year(),
    };
    if when.is_backwards() || !YEARS.contains(&last) {
        return None;
    }
    let text = |name: &str| get(name).map(|p| unescape(p.value())).unwrap_or_default();
    let unix = |name: &str| {
        get(name).and_then(stamp_of).and_then(|s| match s {
            Stamp::Time(t, Zone::Utc) => Some(t.and_utc().timestamp()),
            _ => None,
        })
    };
    // With another rule or more dates in the extras, one rule alone doesn't say when it is on.
    let more = |p: &Prop| matches!(p.name.as_str(), "RDATE" | "EXRULE");
    let alone = !props.iter().any(more) && props.iter().filter(|p| p.name == "RRULE").count() < 2;
    let repeat = match get("RRULE").map(|r| r.value().trim()) {
        None if alone => Repeat::Never,
        None => Repeat::Unsupported(String::new()),
        Some(r) => match parse_rule(r).filter(|_| alone) {
            Some(rule) => Repeat::Rule(rule),
            None => Repeat::Unsupported(r.to_string()),
        },
    };
    let mut taken_out = HashSet::new();
    let mut except = Vec::new();
    for p in props.iter().filter(|p| p.name == "EXDATE") {
        for v in p.value().split(',') {
            let date_only = p
                .param("VALUE")
                .is_some_and(|v| v.eq_ignore_ascii_case("DATE"));
            if let Some(s) = parse_stamp(v, p.param("TZID"), date_only) {
                // A date alone takes out the repeat on that day.
                let at = instance_at(&s, &when);
                if YEARS.contains(&at.year()) && taken_out.insert(at) {
                    except.push(at);
                }
            }
        }
    }
    let used = [
        "UID",
        "DTSTART",
        "DTEND",
        "DURATION",
        "SUMMARY",
        "LOCATION",
        "DESCRIPTION",
        "RRULE",
        "EXDATE",
        "CREATED",
        "LAST-MODIFIED",
        "DTSTAMP",
        "RECURRENCE-ID",
    ];
    let mut extras: Vec<Line> = props
        .iter()
        .filter(|p| !used.contains(&p.name.as_str()))
        .chain(props.iter().filter(|p| p.name == "RRULE").skip(1))
        .map(Prop::line)
        .collect();
    let mut reminders = Vec::new();
    for alarm in alarms {
        match reminder_of(alarm) {
            Some(m) if reminders.contains(&m) => {}
            Some(m) if reminders.len() < MAX_REMINDERS => reminders.push(m),
            _ => extras.extend(alarm.iter().map(Prop::line)),
        }
    }
    extras.extend(kept.iter().cloned());
    let created = unix("CREATED").or(unix("DTSTAMP")).unwrap_or(now);
    let updated = unix("LAST-MODIFIED").unwrap_or(created);
    let recurrence_id = get("RECURRENCE-ID").and_then(stamp_of);
    let cancelled =
        get("STATUS").is_some_and(|s| s.value().trim().eq_ignore_ascii_case("CANCELLED"));
    let uid = get("UID")
        .map(|p| p.value().trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("{}@plutos", Uuid::new_v4()));
    Some(Parsed {
        event: Event {
            uid,
            title: text("SUMMARY"),
            when,
            location: text("LOCATION"),
            notes: text("DESCRIPTION"),
            repeat,
            except,
            reminders,
            created,
            updated,
            extras,
        },
        recurrence_id,
        cancelled,
    })
}

/// Writes `NAME;params:value` and folds it at 75 bytes, never inside a character.
fn line(out: &mut String, text: &str) {
    if text.len() <= 75 {
        out.push_str(text);
        out.push_str("\r\n");
        return;
    }
    let mut width = 0;
    for ch in text.chars() {
        let len = ch.len_utf8();
        if width + len > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += len;
    }
    out.push_str("\r\n");
}

fn unix_text(t: i64) -> String {
    DateTime::<Utc>::from_timestamp(t, 0)
        .unwrap_or_default()
        .format("%Y%m%dT%H%M%SZ")
        .to_string()
}

/// `NAME;...:value` for a time in the event's own form.
fn time_line(name: &str, t: NaiveDateTime, zone: &Zone, all_day: bool) -> String {
    if all_day {
        return format!("{name};VALUE=DATE:{}", t.date().format("%Y%m%d"));
    }
    let v = t.format("%Y%m%dT%H%M%S");
    match zone {
        Zone::Utc => format!("{name}:{v}Z"),
        Zone::Named(z) if z.contains([':', ';', ',']) => format!("{name};TZID=\"{z}\":{v}"),
        Zone::Named(z) => format!("{name};TZID={z}:{v}"),
        Zone::Floating => format!("{name}:{v}"),
    }
}

fn write_with(header: &[(&str, &str)], events: &[Event]) -> String {
    let mut out = String::new();
    line(&mut out, "BEGIN:VCALENDAR");
    line(&mut out, "VERSION:2.0");
    line(&mut out, "PRODID:-//Plutos//Calendar//EN");
    line(&mut out, "CALSCALE:GREGORIAN");
    for (k, v) in header {
        line(&mut out, &format!("{k}:{}", escape(v)));
    }
    for e in events {
        line(&mut out, "BEGIN:VEVENT");
        line(
            &mut out,
            &format!("UID:{}", e.uid.replace(['\r', '\n'], "")),
        );
        line(&mut out, &format!("DTSTAMP:{}", unix_text(e.updated)));
        line(&mut out, &format!("CREATED:{}", unix_text(e.created)));
        line(&mut out, &format!("LAST-MODIFIED:{}", unix_text(e.updated)));
        let (start, end, zone, all_day) = match &e.when {
            When::AllDay { start, end } => (
                start.and_time(NaiveTime::MIN),
                end.and_time(NaiveTime::MIN),
                Zone::Floating,
                true,
            ),
            When::Timed { start, end, zone } => (*start, *end, zone.clone(), false),
        };
        line(&mut out, &time_line("DTSTART", start, &zone, all_day));
        line(&mut out, &time_line("DTEND", end, &zone, all_day));
        line(&mut out, &format!("SUMMARY:{}", escape(&e.title)));
        if !e.location.is_empty() {
            line(&mut out, &format!("LOCATION:{}", escape(&e.location)));
        }
        if !e.notes.is_empty() {
            line(&mut out, &format!("DESCRIPTION:{}", escape(&e.notes)));
        }
        match &e.repeat {
            Repeat::Never => {}
            Repeat::Unsupported(raw) if raw.is_empty() => {}
            Repeat::Rule(r) => line(&mut out, &format!("RRULE:{}", rule_text(r, &e.when))),
            Repeat::Unsupported(raw) => line(&mut out, &format!("RRULE:{raw}")),
        }
        for x in &e.except {
            line(&mut out, &time_line("EXDATE", *x, &zone, all_day));
        }
        for x in &e.extras {
            line(&mut out, &x.0);
        }
        for m in &e.reminders {
            line(&mut out, "BEGIN:VALARM");
            line(&mut out, "ACTION:DISPLAY");
            line(&mut out, &format!("DESCRIPTION:{}", escape(&e.title)));
            if *m == 0 {
                line(&mut out, "TRIGGER:PT0S");
            } else {
                line(&mut out, &format!("TRIGGER:-PT{m}M"));
            }
            line(&mut out, "END:VALARM");
        }
        line(&mut out, "END:VEVENT");
    }
    line(&mut out, "END:VCALENDAR");
    out
}
