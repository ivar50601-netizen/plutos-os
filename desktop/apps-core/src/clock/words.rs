//! What alarms and timers are called, and the sentences about them. Clock, the assistant, the
//! desktop and the lock screen all get them from `pikko-ringer`, so they always say the same.

use chrono::{DateTime, Datelike, Months, NaiveDate, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

use super::keeper::{Missed, What, Why, day_for};
use super::phrases::Asked;
use super::{Alarm, Days, Now, Timer};

pub(crate) const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// "7:00" or "15:20"; with `h12` "7:00 AM" or "3:20 PM".
pub fn time(hour: u8, minute: u8, h12: bool) -> String {
    if !h12 {
        return format!("{hour}:{minute:02}");
    }
    let half = if hour < 12 { "AM" } else { "PM" };
    let hour = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour}:{minute:02} {half}")
}

/// [`time`] for a moment, as the clock on the wall shows it.
pub fn time_of<Z: TimeZone>(at: DateTime<Utc>, h12: bool, zone: &Z) -> String {
    let local = at.with_timezone(zone);
    // An hour is under 24 and a minute under 60.
    time(local.hour() as u8, local.minute() as u8, h12)
}

fn count(n: u64, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// How long from now, rounded up to whole minutes: "1 minute", "9 hours 12 minutes", "2 days 3
/// hours".
pub fn span(ms: u64) -> String {
    let minutes = ms.div_ceil(60_000).max(1);
    let (days, hours, rest) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    let parts = if days > 0 {
        [(days, "day"), (hours, "hour")]
    } else {
        [(hours, "hour"), (rest, "minute")]
    };
    join(parts.map(|(n, unit)| (n > 0).then(|| count(n, unit))))
}

/// How a timer is called by its length: "10 minute", "1 hour 30 minute", "45 second".
pub fn length(seconds: u32) -> String {
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    join(
        [(hours, "hour"), (minutes, "minute"), (rest, "second")]
            .map(|(n, unit)| (n > 0).then(|| format!("{n} {unit}"))),
    )
}

fn join<const N: usize>(parts: [Option<String>; N]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// When an alarm rings, as its row says it: "Weekdays", "Tomorrow", "Snoozed until 7:10".
pub fn when<Z: TimeZone>(a: &Alarm, now: &Now, h12: bool, zone: &Z) -> String {
    if let Some(until) = a.snoozed.filter(|m| m.left_ms(now) > 0) {
        let until = time_of(until.on_the_wall(now), h12, zone);
        return format!("Snoozed until {until}");
    }
    // One that rang this morning is off, and "Today" would sound as if it were still to come.
    let over = !a.on && a.once_at(zone).is_some_and(|t| t <= now.wall);
    let today = now.wall.with_timezone(zone).date_naive();
    days(a.days, a.date.filter(|_| !over), today)
}

/// When a timer is ready: "Ready at 15:20", or "Paused".
pub fn ready<Z: TimeZone>(t: &Timer, now: &Now, h12: bool, zone: &Z) -> String {
    match t.ends {
        Some(m) => format!("Ready at {}", time_of(m.on_the_wall(now), h12, zone)),
        None => "Paused".to_owned(),
    }
}

/// On which days: "Every day", "Monday and Thursday", "Friday 25 December". `date`: the day of a
/// one-time alarm.
pub fn days(days: Days, date: Option<NaiveDate>, today: NaiveDate) -> String {
    if days.is_once() {
        return date.map_or_else(|| "Once".to_owned(), |d| one_day(d, today));
    }
    let names: Vec<&str> = (0..)
        .zip(DAY_NAMES)
        .filter_map(|(i, name)| days.has(i).then_some(name))
        .collect();
    match (days, names.as_slice()) {
        (Days::EVERY, _) => "Every day".to_owned(),
        (Days::WEEKDAYS, _) => "Weekdays".to_owned(),
        (_, [one]) => format!("Every {one}"),
        (_, [first @ .., last]) => format!("{} and {last}", first.join(", ")),
        (_, []) => String::new(),
    }
}

/// A day in full: "Thursday 17 December".
pub fn full_date(day: NaiveDate) -> String {
    let name = DAY_NAMES[day.weekday().num_days_from_monday() as usize];
    format!("{name} {}", day.format("%-d %B"))
}

/// A day, seen from `today`.
pub fn one_day(day: NaiveDate, today: NaiveDate) -> String {
    match (day - today).num_days() {
        // One that has rung, and is kept to be switched on again.
        ..0 => "Once".to_owned(),
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        // From a year on, the day and the month alone would mean an earlier one.
        _ if today + Months::new(12) <= day => format!("{} {}", full_date(day), day.year()),
        _ => full_date(day),
    }
}

/// A city's clock, seen from here: "Tomorrow, 5 hours 30 minutes ahead of you". `here` and
/// `there`: how far each clock is ahead of UTC, in seconds. `days`: how many days further the
/// calendar is there.
pub fn apart(here: i32, there: i32, days: i64) -> String {
    let minutes = (i64::from(there) - i64::from(here)) / 60;
    let way = match minutes {
        0 => return "The same time as you".to_owned(),
        1.. => "ahead of you",
        _ => "behind you",
    };
    let by = minutes.unsigned_abs();
    let by = join(
        [(by / 60, "hour"), (by % 60, "minute")].map(|(n, unit)| (n > 0).then(|| count(n, unit))),
    );
    let day = match days {
        0 => "",
        1 => "Tomorrow, ",
        -1 => "Yesterday, ",
        // Where the first and the last clocks on Earth are more than a day apart.
        2.. => "The day after tomorrow, ",
        _ => "The day before yesterday, ",
    };
    format!("{day}{by} {way}")
}

/// What a sentence asks for, without the name in it: enough to say what would be done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub alarm: bool,
    /// "7:00", or "10 minute timer".
    pub title: String,
    /// "Weekdays" or "Tomorrow". Empty for a timer.
    pub when: String,
}

/// [`Reading`] of what was understood, as the row of the new alarm or timer will say it.
pub fn reading<Z: TimeZone>(asked: &Asked, now: &Now, h12: bool, zone: &Z) -> Reading {
    match asked {
        Asked::Alarm(a) => {
            let once = a.days.is_once();
            let date = once
                .then(|| day_for(a.hour, a.minute, a.date, now.wall, zone).or(a.date))
                .flatten();
            Reading {
                alarm: true,
                title: time(a.hour, a.minute, h12),
                when: days(a.days, date, now.wall.with_timezone(zone).date_naive()),
            }
        }
        Asked::Timer { seconds, .. } => Reading {
            alarm: false,
            title: label(&What::Timer { length_s: *seconds }),
            when: String::new(),
        },
    }
}

/// What rings, without its name: all that the lock screen is ever told.
pub fn label(what: &What) -> String {
    match what {
        What::Alarm { .. } => "Alarm".to_owned(),
        What::Timer { length_s } => format!("{} timer", length(*length_s)),
        What::File => "Clock".to_owned(),
    }
}

/// The quiet card's sentence. Without a name, since the lock screen shows it too.
pub fn missed<Z: TimeZone>(m: &Missed, h12: bool, zone: &Z) -> String {
    match (&m.what, m.why) {
        (What::Alarm { hour, minute }, Why::NoAnswer) => {
            format!("You missed the {} alarm.", time(*hour, *minute, h12))
        }
        (What::Alarm { hour, minute }, Why::Moved) => format!(
            "Your {} alarm didn't ring. The clock was moved past it.",
            time(*hour, *minute, h12)
        ),
        (What::Alarm { hour, minute }, _) => format!(
            "Your {} alarm didn't ring. The computer was asleep or off.",
            time(*hour, *minute, h12)
        ),
        (What::Timer { .. }, _) => format!(
            "Your {} ended at {}.",
            label(&m.what),
            time_of(m.due, h12, zone)
        ),
        (What::File, _) => "Your alarms couldn't be read. Please set them again.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Moment;
    use crate::clock::keeper::Source;
    use crate::clock::phrases::understand;
    use chrono_tz::Asia::Kolkata;
    use uuid::Uuid;

    #[test]
    fn times_in_24_and_12_hours() {
        for (hour, minute, h24, h12) in [
            (7, 0, "7:00", "7:00 AM"),
            (15, 20, "15:20", "3:20 PM"),
            (0, 5, "0:05", "12:05 AM"),
            (12, 0, "12:00", "12:00 PM"),
            (23, 59, "23:59", "11:59 PM"),
        ] {
            assert_eq!(time(hour, minute, false), h24);
            assert_eq!(time(hour, minute, true), h12);
        }
    }

    #[test]
    fn how_long_from_now() {
        for (ms, words) in [
            (0, "1 minute"),
            (60_000, "1 minute"),
            (60_001, "2 minutes"),
            (45 * 60_000, "45 minutes"),
            (60 * 60_000, "1 hour"),
            ((9 * 60 + 12) * 60_000, "9 hours 12 minutes"),
            (61 * 60_000, "1 hour 1 minute"),
            (24 * 60 * 60_000, "1 day"),
            ((2 * 24 + 3) * 60 * 60_000 + 59 * 60_000, "2 days 3 hours"),
        ] {
            assert_eq!(span(ms), words, "{ms}");
        }
    }

    #[test]
    fn a_timer_is_called_by_its_length() {
        for (seconds, words) in [
            (45, "45 second timer"),
            (60, "1 minute timer"),
            (600, "10 minute timer"),
            (90, "1 minute 30 second timer"),
            (5400, "1 hour 30 minute timer"),
            (86_400, "24 hour timer"),
        ] {
            assert_eq!(label(&What::Timer { length_s: seconds }), words);
        }
        assert_eq!(label(&What::Alarm { hour: 7, minute: 0 }), "Alarm");
    }

    #[test]
    fn on_which_days() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).expect("a date");
        let today = d(2026, 12, 17);
        for (bits, words) in [
            (0b111_1111, "Every day"),
            (0b001_1111, "Weekdays"),
            (0b110_0000, "Saturday and Sunday"),
            (0b010_0000, "Every Saturday"),
            (0b000_1001, "Monday and Thursday"),
            (0b001_0101, "Monday, Wednesday and Friday"),
            (
                0b011_1111,
                "Monday, Tuesday, Wednesday, Thursday, Friday and Saturday",
            ),
        ] {
            assert_eq!(days(Days(bits), None, today), words);
        }
        for (date, words) in [
            (Some(d(2026, 12, 17)), "Today"),
            (Some(d(2026, 12, 18)), "Tomorrow"),
            (Some(d(2026, 12, 19)), "Saturday 19 December"),
            (Some(d(2027, 1, 1)), "Friday 1 January"),
            (Some(d(2027, 12, 16)), "Thursday 16 December"),
            (Some(d(2027, 12, 17)), "Friday 17 December 2027"),
            // It rang, and is switched off.
            (Some(d(2026, 12, 16)), "Once"),
            (None, "Once"),
        ] {
            assert_eq!(days(Days::ONCE, date, today), words);
        }
        assert_eq!(full_date(today), "Thursday 17 December");
        assert_eq!(full_date(d(2027, 8, 1)), "Sunday 1 August");
    }

    #[test]
    fn when_an_alarm_rings() {
        // 21:48 on Thursday 17 December in Kolkata.
        let now = Now {
            wall: Utc.with_ymd_and_hms(2026, 12, 17, 16, 18, 0).unwrap(),
            boot: Uuid::from_u128(1),
            up_ms: 60_000,
        };
        let alarm = |hour, days, day, on| Alarm {
            id: 1,
            hour,
            minute: 0,
            days,
            date: day,
            name: String::new(),
            on,
            done: !on,
            after: now.wall,
            snoozed: None,
        };
        let (today, tomorrow) = (
            NaiveDate::from_ymd_opt(2026, 12, 17),
            NaiveDate::from_ymd_opt(2026, 12, 18),
        );
        for (a, words) in [
            (alarm(7, Days::WEEKDAYS, None, true), "Weekdays"),
            (alarm(7, Days::WEEKDAYS, None, false), "Weekdays"),
            (alarm(7, Days::ONCE, tomorrow, true), "Tomorrow"),
            (alarm(7, Days::ONCE, tomorrow, false), "Tomorrow"),
            (alarm(22, Days::ONCE, today, true), "Today"),
            // It rang this morning.
            (alarm(7, Days::ONCE, today, false), "Once"),
            // It rings right now.
            (alarm(21, Days::ONCE, today, true), "Today"),
        ] {
            assert_eq!(when(&a, &now, false, &Kolkata), words, "{a:?}");
        }
        let mut snoozed = alarm(21, Days::ONCE, today, true);
        snoozed.snoozed = Some(Moment::after(&now, 10 * 60_000));
        assert_eq!(when(&snoozed, &now, false, &Kolkata), "Snoozed until 21:58");
        assert_eq!(
            when(&snoozed, &now, true, &Kolkata),
            "Snoozed until 9:58 PM"
        );
        // The snooze is over and it rings again.
        snoozed.snoozed = Some(Moment::after(&now, 0));
        assert_eq!(when(&snoozed, &now, false, &Kolkata), "Today");
    }

    #[test]
    fn what_a_sentence_asks_for() {
        // 21:48 on Thursday 17 December in Kolkata.
        let now = Now {
            wall: Utc.with_ymd_and_hms(2026, 12, 17, 16, 18, 0).unwrap(),
            boot: Uuid::from_u128(1),
            up_ms: 60_000,
        };
        let read = |said: &str, h12| {
            let asked = understand(said, h12, now.wall, &Kolkata).expect(said);
            reading(&asked, &now, h12, &Kolkata)
        };
        for (said, alarm, title, when) in [
            ("wake me at 7 for Dr Rao", true, "7:00", "Tomorrow"),
            ("alarm at 22:15 for Dr Rao", true, "22:15", "Today"),
            ("Dr Rao every weekday at 7", true, "7:00", "Weekdays"),
            ("alarm at 8 on friday", true, "8:00", "Tomorrow"),
            (
                "alarm at 8 on 24 december",
                true,
                "8:00",
                "Thursday 24 December",
            ),
            ("10 minutes for Dr Rao", false, "10 minute timer", ""),
            ("1 hour 30 minutes", false, "1 hour 30 minute timer", ""),
        ] {
            let wanted = Reading {
                alarm,
                title: title.to_owned(),
                when: when.to_owned(),
            };
            assert_eq!(read(said, false), wanted, "{said}");
        }
        assert_eq!(read("wake me at 7", true).title, "7:00 AM");
        // A day that has passed is for the keeper to refuse.
        assert_eq!(read("alarm at 8 on 1 may 2020", false).when, "Once");
    }

    #[test]
    fn when_a_timer_is_ready() {
        let now = Now {
            wall: Utc.with_ymd_and_hms(2026, 12, 17, 16, 18, 18).unwrap(),
            boot: Uuid::from_u128(1),
            up_ms: 60_000,
        };
        let mut t = Timer {
            id: 1,
            name: String::new(),
            length_s: 600,
            ends: Some(Moment::after(&now, (7 * 60 + 42) * 1000)),
            left_ms: 0,
        };
        assert_eq!(ready(&t, &now, false, &Kolkata), "Ready at 21:56");
        assert_eq!(ready(&t, &now, true, &Kolkata), "Ready at 9:56 PM");
        t.ends = None;
        assert_eq!(ready(&t, &now, false, &Kolkata), "Paused");
    }

    #[test]
    fn a_city_seen_from_here() {
        const HOUR: i32 = 3600;
        let kolkata = 5 * HOUR + HOUR / 2;
        for (here, there, days, words) in [
            (kolkata, 0, 0, "5 hours 30 minutes behind you"),
            (kolkata, -5 * HOUR, 0, "10 hours 30 minutes behind you"),
            (
                kolkata,
                11 * HOUR,
                1,
                "Tomorrow, 5 hours 30 minutes ahead of you",
            ),
            (kolkata, kolkata, 0, "The same time as you"),
            (kolkata, kolkata + HOUR / 4, 0, "15 minutes ahead of you"),
            (0, HOUR, 0, "1 hour ahead of you"),
            (HOUR, -8 * HOUR, -1, "Yesterday, 9 hours behind you"),
            (
                -11 * HOUR,
                14 * HOUR,
                2,
                "The day after tomorrow, 25 hours ahead of you",
            ),
            (
                14 * HOUR,
                -11 * HOUR,
                -2,
                "The day before yesterday, 25 hours behind you",
            ),
        ] {
            assert_eq!(apart(here, there, days), words);
        }
    }

    #[test]
    fn what_was_missed() {
        let miss = |what, why| Missed {
            id: 1,
            source: Source::Alarm(1),
            what,
            // 15:20 in Kolkata.
            due: Utc.with_ymd_and_hms(2026, 12, 17, 9, 50, 0).unwrap(),
            why,
        };
        let alarm = What::Alarm { hour: 7, minute: 0 };
        let timer = What::Timer { length_s: 600 };
        for (m, h24, h12) in [
            (
                miss(alarm, Why::NoAnswer),
                "You missed the 7:00 alarm.",
                "You missed the 7:00 AM alarm.",
            ),
            (
                miss(alarm, Why::Off),
                "Your 7:00 alarm didn't ring. The computer was asleep or off.",
                "Your 7:00 AM alarm didn't ring. The computer was asleep or off.",
            ),
            (
                miss(alarm, Why::Moved),
                "Your 7:00 alarm didn't ring. The clock was moved past it.",
                "Your 7:00 AM alarm didn't ring. The clock was moved past it.",
            ),
            (
                miss(timer, Why::NoAnswer),
                "Your 10 minute timer ended at 15:20.",
                "Your 10 minute timer ended at 3:20 PM.",
            ),
            (
                miss(What::File, Why::Lost),
                "Your alarms couldn't be read. Please set them again.",
                "Your alarms couldn't be read. Please set them again.",
            ),
        ] {
            assert_eq!(missed(&m, false, &Kolkata), h24);
            assert_eq!(missed(&m, true, &Kolkata), h12);
        }
    }
}
