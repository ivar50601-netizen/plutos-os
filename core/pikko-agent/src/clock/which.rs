//! Which alarm or timer somebody means: "7:00", "7 am", "10 minute", "rice", "tomorrow".

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use super::State;
use crate::ipc::{ClockKind, ClockRow};

/// Every one that `which` can mean. One that has exactly this time, length or name comes before
/// one that only fits, and one that is on before one that is off.
pub fn meant(
    state: &State,
    names: &HashMap<u32, String>,
    what: ClockKind,
    which: &str,
) -> Vec<ClockRow> {
    let which = which.trim().to_lowercase();
    let name = |r: &ClockRow| names.get(&r.id).map(|n| n.to_lowercase());
    let title = |r: &ClockRow| r.title.to_lowercase();
    let (times, length) = (times(&which), seconds(&which));
    let wanted = words(&which);

    let is_title = |r: &ClockRow| title(r).trim_end_matches(" timer") == which;
    let is_name = |r: &ClockRow| name(r).is_some_and(|n| n == which);
    let fits = |r: &ClockRow| {
        let timed = match r.kind {
            ClockKind::Alarm => state
                .alarms
                .iter()
                .any(|a| a.id == r.id && times.contains(&(a.hour, a.minute))),
            ClockKind::Timer => state
                .timers
                .iter()
                .any(|t| t.id == r.id && length == Some(t.length_s)),
        };
        let about = format!("{} {} {}", title(r), r.when, name(r).unwrap_or_default());
        let about = words(&about.to_lowercase());
        timed || !wanted.is_empty() && wanted.iter().all(|w| about.contains(w))
    };

    let rows: Vec<ClockRow> = state.rows().filter(|r| r.kind == what).collect();
    let all = |fits: &dyn Fn(&ClockRow) -> bool| -> Vec<ClockRow> {
        rows.iter().filter(|r| fits(r)).cloned().collect()
    };
    let found = [all(&is_title), all(&is_name), all(&fits)]
        .into_iter()
        .find(|found| !found.is_empty())
        .unwrap_or_default();
    let on: Vec<ClockRow> = found.iter().filter(|r| r.on).cloned().collect();
    if on.is_empty() { found } else { on }
}

/// The words that tell one from another, "weekdays" like "weekday".
fn words(said: &str) -> Vec<String> {
    const SAY_NOTHING: [&str; 19] = [
        "the", "my", "a", "an", "at", "for", "on", "in", "of", "it", "that", "one", "called",
        "named", "alarm", "timer", "hour", "minute", "second",
    ];
    said.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .map(|w| w.trim_end_matches("'s").trim_end_matches("’s"))
        .map(|w| {
            if w.len() > 3 {
                w.trim_end_matches('s')
            } else {
                w
            }
        })
        .filter(|w| !w.is_empty() && !SAY_NOTHING.contains(w))
        .map(str::to_owned)
        .collect()
}

/// The times of the day that `said` can be: "7" is in the morning or in the evening.
fn times(said: &str) -> Vec<(u8, u8)> {
    static TIME: OnceLock<Regex> = OnceLock::new();
    let time = TIME.get_or_init(|| {
        Regex::new(r"^(\d{1,2})(?:[:.](\d{2}))?(?: ?([ap])\.?m\.?| o'?clock)?$").unwrap()
    });
    match said {
        "noon" | "midday" => return vec![(12, 0)],
        "midnight" => return vec![(0, 0)],
        _ => {}
    }
    let Some(c) = time.captures(said) else {
        return Vec::new();
    };
    let number = |i: usize| c.get(i).map_or(Ok(0), |m| m.as_str().parse::<u8>());
    let (Ok(hour), Ok(minute)) = (number(1), number(2)) else {
        return Vec::new();
    };
    if hour > 23 || minute > 59 {
        return Vec::new();
    }
    let (morning, evening) = ((hour % 12, minute), (hour % 12 + 12, minute));
    match c.get(3).map(|m| m.as_str()) {
        // "19:30", and "07:30" where the clock has 24 hours.
        _ if hour == 0 || hour > 12 => vec![(hour, minute)],
        Some("a") => vec![morning],
        Some(_) => vec![evening],
        None if c[1].starts_with('0') => vec![morning],
        None => vec![morning, evening],
    }
}

/// How long "10 minute", "an hour" or "1 hour 30 minutes" is.
fn seconds(said: &str) -> Option<u32> {
    if matches!(said, "half an hour" | "half hour" | "half-hour") {
        return Some(30 * 60);
    }
    let mut all = 0_u32;
    let mut number: Option<u32> = None;
    // "Two and a half hours": the half waits for its unit.
    let mut half = false;
    // "An hour and a half": the half belongs to the unit before it.
    let mut last_unit: Option<u32> = None;
    let mut words = said.split([' ', '-']).peekable();
    while let Some(word) = words.next() {
        let unit = match word {
            "and" => continue,
            "a" | "an" if words.peek() == Some(&"half") => continue,
            "half" => {
                match (number, last_unit) {
                    (Some(_), _) => half = true,
                    (None, Some(unit)) => all = all.checked_add(unit / 2)?,
                    (None, None) => return None,
                }
                continue;
            }
            "hour" | "hours" | "hr" | "hrs" | "h" => 3600,
            "minute" | "minutes" | "min" | "mins" | "m" => 60,
            "second" | "seconds" | "sec" | "secs" | "s" => 1,
            // "Forty five" is one number.
            n => {
                number = Some(number.unwrap_or(0).checked_add(a_number(n)?)?);
                continue;
            }
        };
        let count = number.take()?;
        all = all.checked_add(count.checked_mul(unit)?)?;
        if half {
            all = all.checked_add(unit / 2)?;
            half = false;
        }
        last_unit = Some(unit);
    }
    (number.is_none() && !half && all > 0).then_some(all)
}

fn a_number(word: &str) -> Option<u32> {
    const UP_TO_TWELVE: [&str; 12] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
        "twelve",
    ];
    let place = UP_TO_TWELVE.iter().position(|w| *w == word);
    Some(match word {
        "a" | "an" => 1,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        _ => match place {
            Some(i) => i as u32 + 1,
            None => word.parse().ok()?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{AlarmState, Sentence, TimerState};

    fn alarm(id: u32, hour: u8, minute: u8, when: &str, on: bool) -> AlarmState {
        AlarmState {
            id,
            hour,
            minute,
            time: format!("{hour}:{minute:02}"),
            when: when.into(),
            on,
        }
    }

    fn timer(id: u32, label: &str, length_s: u32) -> TimerState {
        TimerState {
            id,
            label: label.into(),
            when: "Ready at 15:20".into(),
            length_s,
        }
    }

    fn found(what: ClockKind, which: &str) -> Vec<u32> {
        let state = State {
            sentence: Sentence::default(),
            alarms: vec![
                alarm(1, 7, 0, "Weekdays", true),
                alarm(2, 8, 0, "Tomorrow", false),
                alarm(3, 9, 30, "Every Monday", true),
                alarm(4, 19, 0, "Every day", true),
                alarm(5, 20, 0, "Tomorrow", true),
            ],
            timers: vec![
                timer(6, "10 minute timer", 600),
                timer(7, "1 hour 30 minute timer", 5400),
                timer(8, "10 minute timer", 600),
            ],
        };
        let names = [
            (1, "Yoga"),
            (3, "Yoga class"),
            (4, "Dr Rao's pills"),
            (6, "Rice"),
        ];
        let names = names.map(|(id, n)| (id, n.to_owned())).into();
        let rows = meant(&state, &names, what, which);
        assert!(rows.iter().all(|r| r.name.is_none()));
        rows.iter().map(|r| r.id).collect()
    }

    #[test]
    fn an_alarm_is_found_by_its_time_its_day_or_its_name() {
        for (which, ids) in [
            ("7:00", &[1][..]),
            ("07:00", &[1]),
            ("7 am", &[1]),
            ("7:00 a.m.", &[1]),
            ("7pm", &[4]),
            ("19:00", &[4]),
            ("19", &[4]),
            // Morning or evening, and one that is off isn't meant.
            ("7", &[1, 4]),
            ("8", &[5]),
            ("8 am", &[2]),
            ("8:00", &[2]),
            ("9:30", &[3]),
            ("yoga", &[1]),
            ("yoga class", &[3]),
            ("class", &[3]),
            ("Dr Rao", &[4]),
            ("weekday", &[1]),
            ("monday", &[3]),
            ("tomorrow's", &[5]),
            ("7:00 yoga", &[1]),
            ("my yoga class", &[3]),
        ] {
            assert_eq!(found(ClockKind::Alarm, which), ids, "{which}");
        }
    }

    #[test]
    fn a_timer_is_found_by_its_length_or_its_name() {
        for (which, ids) in [
            ("rice", &[6][..]),
            ("10 minute", &[6, 8]),
            ("ten-minute", &[6, 8]),
            ("10 min", &[6, 8]),
            ("90 minutes", &[7]),
            ("an hour and thirty minutes", &[7]),
            ("10 minute rice", &[6]),
        ] {
            assert_eq!(found(ClockKind::Timer, which), ids, "{which}");
        }
    }

    #[test]
    fn every_number_word_to_ninety_nine_is_a_length() {
        let words = [
            "one",
            "two",
            "three",
            "four",
            "five",
            "six",
            "seven",
            "eight",
            "nine",
            "ten",
            "eleven",
            "twelve",
            "thirteen",
            "fourteen",
            "fifteen",
            "sixteen",
            "seventeen",
            "eighteen",
            "nineteen",
        ];
        for (i, w) in words.iter().enumerate() {
            assert_eq!(
                seconds(&format!("{w} minute")),
                Some(60 * (i as u32 + 1)),
                "{w}"
            );
        }
        let tens = [
            ("twenty", 20),
            ("thirty", 30),
            ("forty", 40),
            ("fifty", 50),
            ("sixty", 60),
            ("seventy", 70),
            ("eighty", 80),
            ("ninety", 90),
        ];
        for (w, n) in tens {
            assert_eq!(seconds(&format!("{w} minute")), Some(60 * n), "{w}");
            assert_eq!(
                seconds(&format!("{w}-five minute")),
                Some(60 * (n + 5)),
                "{w}-five"
            );
        }
    }

    #[test]
    fn a_half_is_read_after_an_hour_or_a_number() {
        for (said, want) in [
            ("an hour and a half", Some(5400)),
            ("one hour and a half", Some(5400)),
            ("two and a half hours", Some(9000)),
            ("two and a half minutes", Some(150)),
            ("half an hour", Some(1800)),
            ("an hour and a half and ten minutes", Some(6000)),
            ("a half", None),
            ("half", None),
            ("two and a half", None),
        ] {
            assert_eq!(seconds(said), want, "{said}");
        }
    }

    #[test]
    fn a_timer_with_a_big_number_word_or_a_half_is_found() {
        for (which, ids) in [("eighteen minute", &[9][..]), ("an hour and a half", &[7])] {
            let state = State {
                sentence: Sentence::default(),
                alarms: vec![],
                timers: vec![
                    timer(7, "1 hour 30 minute timer", 5400),
                    timer(9, "18 minute timer", 1080),
                ],
            };
            let rows = meant(&state, &HashMap::new(), ClockKind::Timer, which);
            let got: Vec<u32> = rows.iter().map(|r| r.id).collect();
            assert_eq!(got, ids, "{which}");
        }
    }

    #[test]
    fn what_fits_none_means_none() {
        for which in [
            "",
            "it",
            "the alarm",
            "my",
            "one",
            "dentist",
            "6:00",
            "25:00",
            "7:60",
            "10",
            "yoga and dentist",
        ] {
            assert!(found(ClockKind::Alarm, which).is_empty(), "{which}");
        }
        for which in [
            "",
            "timer",
            "it",
            "5 minute",
            "minutes",
            "99999999999 minutes",
            "4294967295 minutes",
            "4294967295 seconds and 5 seconds",
        ] {
            assert!(found(ClockKind::Timer, which).is_empty(), "{which}");
        }
    }
}
