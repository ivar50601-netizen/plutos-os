//! What Calendar says about an event.

use super::edit::{Choice, Wall, draft};
use super::{CalendarError, Event, Freq, Imported, Repeat, Rule};
use crate::clock::words::{DAY_NAMES, full_date, time};
use chrono::{Datelike, NaiveDate};
use chrono_tz::Tz;

/// "Thursday 17 December", with the year when it isn't `today`'s.
pub fn day(day: NaiveDate, today: NaiveDate) -> String {
    if day.year() == today.year() {
        full_date(day)
    } else {
        format!("{} {}", full_date(day), day.year())
    }
}

/// `minute` since midnight: "14:30".
pub fn clock(minute: u16, h12: bool) -> String {
    time((minute / 60 % 24) as u8, (minute % 60) as u8, h12)
}

/// On its own day: "14:30 to 15:00", "All day", "22:00 to Friday 18 December, 2:00".
pub fn times(wall: &Wall, h12: bool, today: NaiveDate) -> String {
    let [start, end] = [wall.start, wall.end].map(|minute| clock(minute, h12));
    let last = day(wall.last, today);
    match (wall.all_day, wall.first == wall.last) {
        (true, true) => "All day".to_string(),
        (true, false) => format!("All day, until {last}"),
        (false, true) if wall.start == wall.end => start,
        (false, true) => format!("{start} to {end}"),
        (false, false) => format!("{start} to {last}, {end}"),
    }
}

/// With its day: "Thursday 17 December, 14:30 to 15:00".
pub fn when(wall: &Wall, h12: bool, today: NaiveDate) -> String {
    let first = day(wall.first, today);
    match (wall.all_day, wall.first == wall.last) {
        (true, true) => format!("{first}, all day"),
        (true, false) => format!("{first} to {}, all day", day(wall.last, today)),
        _ => format!("{first}, {}", times(wall, h12, today)),
    }
}

/// How it repeats: "Every week, until Friday 17 December 2027". Nothing when it doesn't, or not in
/// a way that can be shown.
pub fn repeats(event: &Event, person: &Tz, today: NaiveDate) -> String {
    let Repeat::Rule(rule) = &event.repeat else {
        return String::new();
    };
    let draft = draft(event, person);
    let every = match draft.repeat {
        Choice::Weekdays => "Every weekday".to_string(),
        Choice::Weekly => "Every week".to_string(),
        Choice::TwoWeeks => "Every 2 weeks".to_string(),
        Choice::Yearly => "Every year".to_string(),
        _ => in_full(rule, event.when.start_local().day()),
    };
    match (rule.count, draft.until) {
        (Some(1), _) => format!("{every}, 1 time"),
        (Some(n), _) => format!("{every}, {n} times"),
        (None, Some(last)) => format!("{every}, until {}", day(last, today)),
        (None, None) => every,
    }
}

fn in_full(rule: &Rule, start_day: u32) -> String {
    let unit = match rule.freq {
        Freq::Daily => "day",
        Freq::Weekly => "week",
        Freq::Monthly => "month",
        Freq::Yearly => "year",
    };
    let every = match rule.interval {
        1 => format!("Every {unit}"),
        n => format!("Every {n} {unit}s"),
    };
    let mut by_day = rule.by_day.clone();
    by_day.sort_by_key(|(which, day)| (*which, day.num_days_from_monday()));
    let mut days: Vec<String> = by_day
        .iter()
        .map(|(which, day)| {
            let name = DAY_NAMES[day.num_days_from_monday() as usize];
            match which {
                Some(n) => format!("the {} {name}", nth(*n)),
                None => name.to_string(),
            }
        })
        .chain(rule.by_month_day.iter().map(|d| match d {
            1.. => format!("the {}", ordinal(*d as u32)),
            -1 => "the last day".to_string(),
            _ => format!("the {} day", nth(*d)),
        }))
        .collect();
    if days.is_empty() && rule.freq == Freq::Monthly {
        days.push(format!("the {}", ordinal(start_day)));
    }
    let month = rule
        .by_month
        .and_then(|m| NaiveDate::from_ymd_opt(2000, m, 1))
        .map(|d| d.format("%B").to_string());
    match (days.is_empty(), month) {
        (true, None) => every,
        (true, Some(month)) => format!("{every} in {month}"),
        (false, None) => format!("{every} on {}", and(&days)),
        (false, Some(month)) => format!("{every} on {} of {month}", and(&days)),
    }
}

/// "first", "last", "second last".
fn nth(n: i8) -> String {
    let word = match n.unsigned_abs() {
        1 => "first".to_string(),
        2 => "second".to_string(),
        3 => "third".to_string(),
        4 => "fourth".to_string(),
        5 => "fifth".to_string(),
        n => ordinal(n.into()),
    };
    match n {
        -1 => "last".to_string(),
        ..-1 => format!("{word} last"),
        _ => word,
    }
}

/// "1st", "12th", "23rd".
fn ordinal(n: u32) -> String {
    let end = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// "Monday, Tuesday and Friday".
pub fn and(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn events(n: usize) -> String {
    match n {
        1 => "1 event".to_string(),
        n => format!("{n} events"),
    }
}

/// What came of an import.
pub fn imported(done: &Imported) -> String {
    let first = match (done.added, done.already) {
        (0, 0) if done.skipped + done.different == 0 => {
            "There are no events in that file.".to_string()
        }
        (0, 0) if done.different > 0 => "Nothing was added.".to_string(),
        (0, 0) => String::new(),
        (0, 1) => "Nothing new: that event was here already.".to_string(),
        (0, n) => format!("Nothing new: those {n} events were here already."),
        (n, 0) => format!("Added {}.", events(n)),
        (n, 1) => format!("Added {}. 1 more was here already.", events(n)),
        (n, more) => format!("Added {}. {more} more were here already.", events(n)),
    };
    with_rest(
        first,
        done,
        [
            "1 event is here already with other details, and wasn't changed.",
            "{n} events are here already with other details, and weren't changed.",
        ],
    )
}

/// What an import would do, said before anything is added.
pub fn to_add(done: &Imported) -> String {
    let first = match (done.added, done.already) {
        (0, 0) if done.skipped + done.different == 0 => {
            "There are no events in that file.".to_string()
        }
        (0, 0) if done.different > 0 => "There is nothing to add.".to_string(),
        (0, 0) => String::new(),
        (0, 1) => "Nothing new: that event is here already.".to_string(),
        (0, n) => format!("Nothing new: those {n} events are here already."),
        (n, 0) => format!("Add {} to your calendar?", events(n)),
        (n, 1) => format!(
            "Add {} to your calendar? 1 more is here already.",
            events(n)
        ),
        (n, more) => format!(
            "Add {} to your calendar? {more} more are here already.",
            events(n)
        ),
    };
    with_rest(
        first,
        done,
        [
            "1 event is here already with other details, and won't be changed.",
            "{n} events are here already with other details, and won't be changed.",
        ],
    )
}

fn with_rest(first: String, done: &Imported, different: [&str; 2]) -> String {
    let said = |n: usize, one: &str, many: &str| match n {
        0 => String::new(),
        1 => one.to_string(),
        n => many.replace("{n}", &n.to_string()),
    };
    let rest = [
        said(done.different, different[0], different[1]),
        said(
            done.skipped,
            "1 event couldn't be read.",
            "{n} events couldn't be read.",
        ),
        said(
            done.no_zone,
            "The time zone of 1 event isn't known, so it is at your own time.",
            "The time zone of {n} events isn't known, so they are at your own time.",
        ),
        said(
            done.no_reminder,
            "1 event has a reminder Calendar can't show.",
            "{n} events have a reminder Calendar can't show.",
        ),
    ];
    let all: Vec<String> = [first].into_iter().chain(rest).collect();
    let all = all.iter().map(String::as_str).filter(|s| !s.is_empty());
    all.collect::<Vec<_>>().join(" ")
}

/// What Calendar says when it couldn't save.
pub fn unsaved(e: CalendarError) -> String {
    match e {
        CalendarError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
            "There is no room left on this computer, so nothing was saved. Delete something, then try again."
                .to_owned()
        }
        CalendarError::Io(e) => {
            format!("Calendar couldn't save that, so nothing has changed: {e}. Try again.")
        }
        e => e.to_string(),
    }
}

/// What an Undo of an import left there. Nothing when it left nothing.
pub fn left(changed: usize) -> Option<String> {
    match changed {
        0 => None,
        1 => Some("1 event that you changed since then was left.".to_string()),
        n => Some(format!("{n} events that you changed since then were left.")),
    }
}
