//! Which of Calendar's reminders are to be shown now, each of them once.

use super::words::{clock, day};
use super::{CalendarStore, Due, Event, Occurrence, Span, reminders_due, reminders_over};
use chrono::{DateTime, TimeDelta, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io;
use std::path::Path;
use uuid::Uuid;

/// One that was missed longer ago than this isn't shown any more.
const MISSED: TimeDelta = TimeDelta::days(30);
/// The next one is looked for this far ahead.
const AHEAD: TimeDelta = TimeDelta::days(60);
/// The most that two time zones are apart.
const ZONES: TimeDelta = TimeDelta::hours(26);
const MAX_SHOWN: usize = 50_000;
/// The most of one event that are shown together.
const MAX_OF_ONE: usize = 50;
/// More than this many events are shown as one list.
const EACH: usize = 3;
/// The desktop shows eight lines.
const LINES: usize = 6;
const MAX_TITLE: usize = 80;

/// The events with a reminder, without what a reminder doesn't show.
pub fn events(root: &Path) -> io::Result<Vec<(Uuid, Event)>> {
    let mut out = Vec::new();
    for calendar in CalendarStore::to_read(root).calendars()? {
        for mut event in calendar.events {
            if !event.reminders.is_empty() {
                event.notes = String::new();
                event.extras = Vec::new();
                out.push((calendar.id, event));
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Shown {
    /// Which event, and which of its repeats.
    of: String,
    before: i64,
    at: DateTime<Utc>,
}

/// What was shown so far, as it is kept on the disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// Every reminder until then was shown.
    checked: DateTime<Utc>,
    /// The person's time zone then.
    zone: String,
    /// The clock can be set back, and a whole day starts again in another time zone.
    shown: Vec<Shown>,
}

fn of(due: &Due) -> String {
    let o = &due.occurrence;
    format!("{} {} {}", o.calendar, o.instance, o.uid)
}

impl Seen {
    pub fn new(now: DateTime<Utc>, zone: &Tz) -> Seen {
        Seen {
            checked: now,
            zone: zone.name().to_string(),
            shown: Vec::new(),
        }
    }

    /// Those whose time has come and that weren't shown, the earliest first. For an event that
    /// hasn't started this is so however long ago its time was: it may be new, or have moved.
    pub fn due(&self, events: &[(Uuid, Event)], now: DateTime<Utc>, zone: &Tz) -> Vec<Due> {
        let mut after = self.checked.min(now);
        let mut over = HashSet::new();
        if let Some(old) = self.zone.parse::<Tz>().ok().filter(|old| old != zone) {
            // Over in this zone, and still to come in the old one: that one was missed on the way.
            over = reminders_due(events, after - ZONES * 2, after, &old)
                .iter()
                .map(|due| (of(due), due.minutes_before))
                .collect();
            after -= ZONES;
        }
        let shown: HashSet<(&str, i64)> = self
            .shown
            .iter()
            .map(|s| (s.of.as_str(), s.before))
            .collect();
        let mut due: Vec<Due> = Vec::new();
        for event in events {
            let one = std::slice::from_ref(event);
            let mut its = reminders_due(one, after.max(now - MISSED), now, zone);
            its.drain(..its.len().saturating_sub(MAX_OF_ONE));
            due.append(&mut its);
        }
        due.retain(|due| {
            let (of, before) = (of(due), due.minutes_before);
            !shown.contains(&(of.as_str(), before)) && !over.contains(&(of, before))
        });
        // With more than can be kept, the oldest would come again and again.
        if self.shown.len() < MAX_SHOWN {
            let heard: HashSet<String> = shown
                .iter()
                .map(|(of, _)| (*of).to_string())
                .chain(due.iter().map(of))
                .collect();
            let late = reminders_over(events, now, zone).into_iter();
            due.extend(late.filter(|due| !heard.contains(&of(due))));
        }
        due.sort_by_key(|due| due.at);
        due
    }

    pub fn mark(&mut self, shown: &[Due]) {
        self.shown.extend(shown.iter().map(|due| Shown {
            of: of(due),
            before: due.minutes_before,
            at: due.at,
        }));
    }

    /// Everything that was due by `now` is shown.
    pub fn done(&mut self, now: DateTime<Utc>, zone: &Tz) {
        self.checked = now;
        self.zone = zone.name().to_string();
        self.shown.retain(|s| s.at > now - MISSED - ZONES);
        let extra = self.shown.len().saturating_sub(MAX_SHOWN);
        self.shown.drain(..extra);
    }

    /// When there is something to show again, or to look again if there is nothing for long.
    pub fn next(&self, events: &[(Uuid, Event)], now: DateTime<Utc>, zone: &Tz) -> DateTime<Utc> {
        if !self.due(events, now, zone).is_empty() {
            return now;
        }
        let shown: HashSet<(&str, i64)> = self
            .shown
            .iter()
            .map(|s| (s.of.as_str(), s.before))
            .collect();
        // One event at a time: a file can have very many reminders.
        let first = |event: &(Uuid, Event)| {
            reminders_due(std::slice::from_ref(event), now, now + AHEAD, zone)
                .iter()
                .find(|due| !shown.contains(&(of(due).as_str(), due.minutes_before)))
                .map(|due| due.at)
        };
        events.iter().filter_map(first).min().unwrap_or(now + AHEAD)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// The reminders it shows.
    pub of: Vec<Due>,
}

/// What `due` says: a notice for each event, or one for all of them when there are many. An event
/// with several is there once, with the last of them.
pub fn notices(due: Vec<Due>, now: DateTime<Utc>, zone: &Tz, h12: bool) -> Vec<Notice> {
    let mut each: Vec<Notice> = Vec::new();
    for due in due {
        let o = &due.occurrence;
        let same = |n: &Notice| {
            n.of.iter()
                .any(|d| (d.occurrence.calendar, &d.occurrence.uid) == (o.calendar, &o.uid))
        };
        let mut of = match each.iter().position(same) {
            Some(i) => each.remove(i).of,
            None => Vec::new(),
        };
        let title = title(o);
        let body = capital(&starts(o, now, zone, h12));
        of.push(due);
        each.push(Notice { title, body, of });
    }
    if each.len() <= EACH {
        return each;
    }
    let start = |n: &Notice| n.of.last().map(|d| d.occurrence.starts(zone));
    each.sort_by_key(|n| start(n).map(|at| (at - now).abs()));
    let mut lines: Vec<String> = each
        .iter()
        .take(LINES)
        .filter_map(|n| {
            let o = &n.of.last()?.occurrence;
            Some(format!("{}: {}", n.title, starts(o, now, zone, h12)))
        })
        .collect();
    if each.len() > LINES {
        lines.push(format!("And {} more.", each.len() - LINES));
    }
    vec![Notice {
        title: format!("{} reminders", each.len()),
        body: lines.join("\n"),
        of: each.into_iter().flat_map(|n| n.of).collect(),
    }]
}

/// On one line, and not too long for a list.
fn title(o: &Occurrence) -> String {
    let title = o.title.split_whitespace().collect::<Vec<_>>().join(" ");
    match title.char_indices().nth(MAX_TITLE) {
        _ if title.is_empty() => "No title".to_string(),
        Some((cut, _)) => format!("{}…", title[..cut].trim_end()),
        None => title,
    }
}

/// "starts at 14:30", "started yesterday at 14:30"; only the day for a whole one.
fn starts(o: &Occurrence, now: DateTime<Utc>, zone: &Tz, h12: bool) -> String {
    let start = o.starts(zone);
    let today = now.with_timezone(zone).date_naive();
    let local = start.with_timezone(zone);
    let date = local.date_naive();
    let near = match (date - today).num_days() {
        -1 => Some("yesterday"),
        0 => Some("today"),
        1 => Some("tomorrow"),
        _ => None,
    };
    if let Span::AllDay { .. } = o.span {
        return near.map_or_else(|| day(date, today), str::to_string);
    }
    let time = clock((local.hour() * 60 + local.minute()) as u16, h12);
    // The one that shows when it starts is a moment late.
    let verb = if now - start < TimeDelta::minutes(1) {
        "starts"
    } else {
        "started"
    };
    match near {
        Some("today") => format!("{verb} at {time}"),
        Some(near) => format!("{verb} {near} at {time}"),
        None => format!("{verb} on {} at {time}", day(date, today)),
    }
}

fn capital(words: &str) -> String {
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}
