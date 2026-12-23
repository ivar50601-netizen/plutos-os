//! What a forecast is and what of it is shown. Only [`crate::met`] knows where it comes from.

use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use pikko_apps_core::clock::cities::City;
use serde::{Deserialize, Serialize};

static COORDINATES: &str = include_str!("../data/city_coordinates.tsv");

const HOURS: usize = 24;
/// The low and high of less than this would be wrong for the day.
const WHOLE_DAY: TimeDelta = TimeDelta::hours(18);
/// A day's picture is the sky from this hour on.
const MORNING: u32 = 8;

/// A city's latitude and longitude, rounded to two decimals in the list itself.
pub fn coordinates(city: u32) -> Option<(&'static str, &'static str)> {
    COORDINATES.lines().find_map(|line| {
        let (id, place) = line.split_once('\t')?;
        (id.parse::<u32>().ok()? == city).then(|| place.split_once('\t'))?
    })
}

/// The time zone of a city. All of them are known, which a test sees to.
pub fn zone(city: &City) -> Tz {
    city.zone.parse().unwrap_or(Tz::UTC)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Forecast {
    /// By their time.
    pub steps: Vec<Step>,
}

/// The weather at one moment, and in the time after it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub at: DateTime<Utc>,
    /// In degrees Celsius.
    pub temperature: f64,
    /// In metres per second.
    pub wind: Option<f64>,
    /// Where the wind comes from, in degrees: 0 is north, 90 east.
    pub wind_from: Option<f64>,
    /// In percent.
    pub humidity: Option<f64>,
    pub next: Option<Next>,
    /// The sky of about half a day from here.
    pub later: Option<Sky>,
}

/// The shortest time after a step that the forecast tells of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Next {
    pub hours: u32,
    pub sky: Option<Sky>,
    /// Rain and melted snow, in millimetres.
    pub rain: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sky {
    pub cover: Cover,
    pub night: bool,
    pub fall: Option<(Fall, Strength)>,
    pub showers: bool,
    pub thunder: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cover {
    Clear,
    Fair,
    Partly,
    Cloudy,
    Fog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fall {
    Rain,
    Sleet,
    Snow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Strength {
    Light,
    Normal,
    Heavy,
}

impl Sky {
    fn is_like(&self, other: &Sky) -> bool {
        let day = |sky: &Sky| Sky {
            night: false,
            ..*sky
        };
        day(self) == day(other)
    }

    fn is_sunlit(&self) -> bool {
        !self.night && matches!(self.cover, Cover::Clear | Cover::Fair | Cover::Partly)
    }

    /// "Mostly sunny", "Light rain showers and thunder".
    pub fn words(&self) -> String {
        let Some((fall, strength)) = self.fall else {
            let words = match (self.cover, self.night) {
                (Cover::Clear, false) => "Sunny",
                (Cover::Clear, true) => "Clear",
                (Cover::Fair, false) => "Mostly sunny",
                (Cover::Fair, true) => "Mostly clear",
                (Cover::Partly, _) => "Partly cloudy",
                (Cover::Cloudy, _) => "Cloudy",
                (Cover::Fog, _) => "Fog",
            };
            return words.to_owned();
        };
        let [plain, after] = match fall {
            Fall::Rain => ["Rain", "rain"],
            Fall::Sleet => ["Sleet", "sleet"],
            Fall::Snow => ["Snow", "snow"],
        };
        let mut words = match strength {
            Strength::Light => format!("Light {after}"),
            Strength::Normal => plain.to_owned(),
            Strength::Heavy => format!("Heavy {after}"),
        };
        if self.showers {
            words += " showers";
        }
        if self.thunder {
            words += " and thunder";
        }
        words
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub low: f64,
    pub high: f64,
    pub sky: Option<Sky>,
    /// None when a part of the day doesn't say.
    pub rain: Option<f64>,
    /// The strongest.
    pub wind: Option<f64>,
}

/// What is left of a step.
struct Part<'a> {
    date: NaiveDate,
    start: DateTime<Utc>,
    long: TimeDelta,
    step: &'a Step,
    next: &'a Next,
}

impl Forecast {
    /// The step that `now` is in; none when the forecast is over.
    fn current(&self, now: DateTime<Utc>) -> Option<usize> {
        let i = self.steps.iter().rposition(|s| s.at <= now)?;
        let step = &self.steps[i];
        let end = match self.steps.get(i + 1) {
            Some(after) => after.at,
            None => step.at + TimeDelta::hours(step.next.as_ref().map_or(1, |n| n.hours.into())),
        };
        (now < end).then_some(i)
    }

    pub fn now(&self, now: DateTime<Utc>) -> Option<&Step> {
        self.current(now).map(|i| &self.steps[i])
    }

    /// The steps after this one, for a day and a night.
    pub fn hours(&self, now: DateTime<Utc>) -> Vec<&Step> {
        let Some(i) = self.current(now) else {
            return Vec::new();
        };
        let until = now + TimeDelta::hours(HOURS as i64);
        let near = self.steps[i + 1..].iter().take_while(|s| s.at <= until);
        near.filter(|s| s.next.is_some()).take(HOURS).collect()
    }

    /// What is left of today, then every whole day, by the clock in `zone`.
    pub fn days<Z: TimeZone>(&self, now: DateTime<Utc>, zone: &Z) -> Vec<Day> {
        let Some(from) = self.current(now) else {
            return Vec::new();
        };
        let mut parts = Vec::new();
        for (i, step) in self.steps.iter().enumerate().skip(from) {
            let Some(next) = &step.next else { continue };
            // Nothing counts twice where a step says more than the time to the one after it.
            let gap = self.steps.get(i + 1).map(|s| (s.at - step.at).num_hours());
            let hours = gap.map_or(next.hours, |h| next.hours.min(h.try_into().unwrap_or(0)));
            let start = step.at.max(now);
            let long = step.at + TimeDelta::hours(hours.into()) - start;
            let middle = start + long / 2;
            parts.push(Part {
                date: middle.with_timezone(zone).date_naive(),
                start,
                long,
                step,
                next,
            });
        }
        let mut days = Vec::new();
        for day in parts.chunk_by(|a, b| a.date == b.date) {
            let whole = day.iter().map(|part| part.long).sum::<TimeDelta>() >= WHOLE_DAY;
            if whole || days.is_empty() {
                days.push(sum_up(day, zone));
            }
        }
        days
    }
}

fn sum_up<Z: TimeZone>(day: &[Part], zone: &Z) -> Day {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut rain, mut wind) = (Some(0.0), None);
    for Part {
        long, step, next, ..
    } in day
    {
        for t in [Some(step.temperature), next.low, next.high]
            .into_iter()
            .flatten()
        {
            low = low.min(t);
            high = high.max(t);
        }
        let share = long.num_seconds() as f64 / 3600.0 / f64::from(next.hours.max(1));
        rain = rain.zip(next.rain).map(|(sum, more)| sum + more * share);
        wind = step.wind.into_iter().chain(wind).reduce(f64::max);
    }
    let far = |step: &Step| step.at.with_timezone(zone).hour().abs_diff(MORNING);
    let morning = day.iter().min_by_key(|part| far(part.step));
    let end = day.last().map(|part| part.start + part.long);
    // Late in the day, half a day from here goes on into tomorrow.
    let later = morning
        .filter(|part| end.is_some_and(|end| end - part.start >= TimeDelta::hours(12)))
        .and_then(|part| part.step.later);
    let mut sky = later.or_else(|| longest(day));
    if let Some(sky) = &mut sky {
        // All of it may be night: in the polar winter, or late today.
        sky.night &= !day
            .iter()
            .filter_map(|part| part.next.sky)
            .any(|s| s.is_sunlit());
    }
    Day {
        date: day[0].date,
        low,
        high,
        sky,
        rain,
        wind,
    }
}

/// The sky that there is most of; the first of two alike.
fn longest(day: &[Part]) -> Option<Sky> {
    let skies = || {
        day.iter()
            .filter_map(|part| Some((part.next.sky?, part.long)))
    };
    let long = |sky: &Sky| -> TimeDelta {
        let alike = skies().filter(|(other, _)| other.is_like(sky));
        alike.map(|(_, long)| long).sum()
    };
    let mut most: Option<(Sky, TimeDelta)> = None;
    for (sky, _) in skies() {
        let long = long(&sky);
        if most.is_none_or(|(_, most)| long > most) {
            most = Some((sky, long));
        }
    }
    most.map(|(sky, _)| sky)
}

/// Where the wind comes from, in words.
pub fn point(degrees: f64) -> &'static str {
    const POINTS: [&str; 8] = [
        "north",
        "north-east",
        "east",
        "south-east",
        "south",
        "south-west",
        "west",
        "north-west",
    ];
    POINTS[(degrees.rem_euclid(360.0) / 45.0).round() as usize % 8]
}
