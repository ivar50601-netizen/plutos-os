//! An event as its form has it, in days and minutes on the person's own clock, and what a change
//! in the form does to the event.

use super::{
    Event, Freq, Repeat, Rule, Span, Until, When, Zone, own_zone, period, span_at, starts, to_utc,
    zone_of,
};
use chrono::{
    DateTime, Datelike, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Utc,
    Weekday,
};
use chrono_tz::Tz;
use uuid::Uuid;

const DAY: u16 = 24 * 60;
const WORKDAYS: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];

/// When something is on, as the clock on the wall shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wall {
    pub all_day: bool,
    /// The first and the last day.
    pub first: NaiveDate,
    pub last: NaiveDate,
    /// Minutes since midnight, on the first day and on the last: 1440 for the last one's midnight.
    pub start: u16,
    pub end: u16,
}

pub fn wall(span: &Span, person: &Tz) -> Wall {
    let here = |t: &DateTime<Utc>| {
        let t = t.with_timezone(person);
        (t.date_naive(), (t.hour() * 60 + t.minute()) as u16)
    };
    match span {
        Span::AllDay { start, end } => Wall {
            all_day: true,
            first: *start,
            last: *end - Days::new(1),
            start: 0,
            end: DAY,
        },
        Span::Timed { start, end } => {
            let ((first, start), (last, end)) = (here(start), here(end));
            let midnight = end == 0 && last > first;
            Wall {
                all_day: false,
                first,
                last: if midnight { last - Days::new(1) } else { last },
                start,
                end: if midnight { DAY } else { end },
            }
        }
    }
}

/// The ways to repeat that the form has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Never,
    Daily,
    Weekdays,
    Weekly,
    TwoWeeks,
    Monthly,
    Yearly,
    /// The event's own way, which the form can keep but not make.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub wall: Wall,
    pub place: String,
    pub notes: String,
    pub repeat: Choice,
    /// The last day it may repeat on.
    pub until: Option<NaiveDate>,
    /// Minutes before the start.
    pub reminders: Vec<i64>,
}

/// Why the form can't be kept as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It repeats in a way that can't be shown.
    Fixed,
    NotAWeekday,
    NotOneOfItsDays,
    StopsTooSoon,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::Fixed => {
                "This event repeats in a way Calendar can't show yet, so it can't be changed here."
            }
            Refused::NotAWeekday => {
                "It repeats on weekdays, so it has to start on one. Choose a day from Monday to Friday."
            }
            Refused::NotOneOfItsDays => {
                "It doesn't repeat on the day it starts. Choose one of its days, or another way to repeat."
            }
            Refused::StopsTooSoon => "It stops repeating before it starts. Choose a later day.",
        })
    }
}

fn choice(event: &Event) -> Choice {
    let rule = match &event.repeat {
        Repeat::Never => return Choice::Never,
        Repeat::Unsupported(_) => return Choice::Other,
        Repeat::Rule(rule) => rule,
    };
    let start = event.when.start_local();
    let days: Vec<Weekday> = rule.by_day.iter().map(|(_, day)| *day).collect();
    let workdays = days.len() == 5 && WORKDAYS.iter().all(|day| days.contains(day));
    let own_day = days.is_empty() || days == [start.weekday()];
    let own_date = days.is_empty()
        && (rule.by_month_day.is_empty() || rule.by_month_day == [start.day() as i8]);
    match (rule.freq, rule.interval) {
        _ if rule.count.is_some() => Choice::Other,
        (Freq::Daily, 1) if days.is_empty() => Choice::Daily,
        (Freq::Daily | Freq::Weekly, 1) if workdays => Choice::Weekdays,
        (Freq::Weekly, 1) if own_day => Choice::Weekly,
        (Freq::Weekly, 2) if own_day => Choice::TwoWeeks,
        (Freq::Monthly, 1) if own_date => Choice::Monthly,
        (Freq::Yearly, 1) if own_date && rule.by_month.is_none_or(|m| m == start.month()) => {
            Choice::Yearly
        }
        _ => Choice::Other,
    }
}

fn rule_of(choice: Choice, until: Option<Until>) -> Repeat {
    let (freq, interval) = match choice {
        Choice::Never | Choice::Other => return Repeat::Never,
        Choice::Daily => (Freq::Daily, 1),
        Choice::Weekdays | Choice::Weekly => (Freq::Weekly, 1),
        Choice::TwoWeeks => (Freq::Weekly, 2),
        Choice::Monthly => (Freq::Monthly, 1),
        Choice::Yearly => (Freq::Yearly, 1),
    };
    let mut rule = Rule::every(freq);
    rule.interval = interval;
    rule.until = until;
    if choice == Choice::Weekdays {
        rule.by_day = WORKDAYS.map(|day| (None, day)).to_vec();
    }
    Repeat::Rule(rule)
}

/// The last day that `until` still allows, for an event that starts at `time`.
fn last_day(until: &Until, time: NaiveTime, zone: &Tz) -> NaiveDate {
    let at = match until {
        Until::Date(day) => return *day,
        Until::Local(at) => *at,
        Until::Utc(at) => at.with_timezone(zone).naive_local(),
    };
    if at.time() < time {
        at.date() - Days::new(1)
    } else {
        at.date()
    }
}

/// `day` and all of it, in the form that an event at `when` keeps.
fn until_end(day: NaiveDate, when: &When, person: &Tz) -> Until {
    let end = day.and_hms_opt(23, 59, 59).expect("a time of day");
    match when {
        When::AllDay { .. } => Until::Date(day),
        When::Timed {
            zone: Zone::Floating,
            ..
        } => Until::Local(end),
        When::Timed { zone, .. } => Until::Utc(to_utc(&zone_of(zone, person), end)),
    }
}

/// Whether one of `event`'s repeats starts at `start`, in its own zone.
pub fn is_on(event: &Event, start: NaiveDateTime, person: &Tz) -> bool {
    !event.except.contains(&start) && starts(event, start, start, person).last() == Some(&start)
}

/// The whole event, from its first time.
pub fn draft(event: &Event, person: &Tz) -> Draft {
    let start = event.when.start_local();
    let until = match &event.repeat {
        Repeat::Rule(rule) => rule.until.as_ref(),
        _ => None,
    };
    Draft {
        title: event.title.clone(),
        wall: wall(&span_at(event, start, person), person),
        place: event.location.clone(),
        notes: event.notes.clone(),
        repeat: choice(event),
        until: until.map(|u| last_day(u, start.time(), &own_zone(event, person))),
        reminders: event.reminders.clone(),
    }
}

/// The zone a new event is kept in.
fn home(person: &Tz) -> Zone {
    match person {
        Tz::UTC => Zone::Utc,
        zone => Zone::Named(zone.name().to_string()),
    }
}

fn when(wall: &Wall, zone: Zone, person: &Tz) -> When {
    if wall.all_day {
        return When::AllDay {
            start: wall.first,
            end: wall.last + Days::new(1),
        };
    }
    let own = zone_of(&zone, person);
    let there = |day: NaiveDate, minute: u16| {
        let here = day.and_time(NaiveTime::MIN) + TimeDelta::minutes(minute.into());
        if own == *person {
            here
        } else {
            to_utc(person, here).with_timezone(&own).naive_local()
        }
    };
    When::Timed {
        start: there(wall.first, wall.start),
        end: there(wall.last, wall.end),
        zone,
    }
}

pub fn new_event(draft: &Draft, person: &Tz, now: i64) -> Result<Event, Refused> {
    let event = Event::new("", when(&draft.wall, home(person), person), now);
    changed(&event, draft, person, now)
}

/// The repeat of `event` that starts at `start`, as an event of its own.
pub fn alone(event: &Event, start: NaiveDateTime, now: i64) -> Event {
    let mut one = event.clone();
    one.uid = format!("{}@plutos", Uuid::new_v4());
    one.repeat = Repeat::Never;
    one.except.clear();
    one.created = now;
    let length = event.when.length();
    one.when = match &event.when {
        When::AllDay { .. } => When::AllDay {
            start: start.date(),
            end: start.date() + length,
        },
        When::Timed { zone, .. } => When::Timed {
            start,
            end: start + length,
            zone: zone.clone(),
        },
    };
    one
}

/// Where the repeat that started at `start` is, now that `event` is `new`: the first one when it
/// went.
pub fn followed(event: &Event, new: &Event, start: NaiveDateTime, person: &Tz) -> NaiveDateTime {
    let (was, first) = (event.when.start_local(), new.when.start_local());
    let there = (start.date() + (first.date() - was.date())).and_time(first.time());
    if is_on(new, there, person) {
        there
    } else {
        first
    }
}

/// `event` with what the form says. What the form didn't change stays exactly as it was, and a
/// time stays in the event's own zone.
pub fn changed(event: &Event, to: &Draft, person: &Tz, now: i64) -> Result<Event, Refused> {
    if matches!(event.repeat, Repeat::Unsupported(_)) {
        return Err(Refused::Fixed);
    }
    let was = draft(event, person);
    let mut new = event.clone();
    new.title = to.title.trim().to_string();
    new.location = to.place.trim().to_string();
    new.notes = to.notes.clone();
    new.reminders = to.reminders.clone();
    new.updated = now;
    if (to.wall, to.repeat, to.until) == (was.wall, was.repeat, was.until) {
        return Ok(new);
    }
    if to.wall != was.wall {
        let zone = match &event.when {
            When::Timed { zone, .. } => zone.clone(),
            When::AllDay { .. } => home(person),
        };
        new.when = when(&to.wall, zone, person);
        let start = new.when.start_local();
        let days = start.date() - event.when.start_local().date();
        // The repeats that were taken out stay out.
        for at in &mut new.except {
            *at = (at.date() + days).and_time(start.time());
        }
    }
    let until = to.until.map(|day| until_end(day, &new.when, person));
    new.repeat = match (to.repeat, &event.repeat) {
        (Choice::Other, Repeat::Rule(rule)) => Repeat::Rule(Rule {
            // A rule has only one of the two.
            count: rule.count.filter(|_| until.is_none()),
            until,
            ..rule.clone()
        }),
        (choice, _) => rule_of(choice, until),
    };
    let start = new.when.start_local();
    match &new.repeat {
        Repeat::Rule(_) if to.until.is_some_and(|day| day < start.date()) => {
            Err(Refused::StopsTooSoon)
        }
        Repeat::Rule(rule)
            if !period(rule, start, 0).is_some_and(|(_, on)| on.contains(&start)) =>
        {
            Err(match to.repeat {
                Choice::Weekdays => Refused::NotAWeekday,
                _ => Refused::NotOneOfItsDays,
            })
        }
        Repeat::Rule(_) => Ok(new),
        _ => {
            new.except.clear();
            Ok(new)
        }
    }
}
