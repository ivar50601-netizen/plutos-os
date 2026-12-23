//! The source: MET Norway's Locationforecast 2.0. Its rules: https://api.met.no/doc/TermsOfService

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::forecast::{Cover, Fall, Forecast, Next, Sky, Step, Strength};

pub const NAME: &str = "MET Norway";
pub const SERVER: &str = "https://api.met.no";
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Its licence asks for this, with both links (https://api.met.no/doc/License).
pub const CREDIT: &str = "Based on data from MET Norway";
pub const SITE: &str = "https://www.met.no/en";
pub const LICENCE: &str = "CC BY 4.0";
pub const LICENCE_SITE: &str = "https://creativecommons.org/licenses/by/4.0/";

/// More than ten days of hours.
const MAX_STEPS: usize = 300;

pub fn address(server: &str, (latitude, longitude): (&str, &str)) -> String {
    format!("{server}/weatherapi/locationforecast/2.0/complete?lat={latitude}&lon={longitude}")
}

#[derive(Deserialize)]
struct Reply {
    properties: Properties,
}

#[derive(Deserialize)]
struct Properties {
    meta: Meta,
    timeseries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Meta {
    units: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Entry {
    time: DateTime<Utc>,
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    instant: Period,
    next_1_hours: Option<Period>,
    next_6_hours: Option<Period>,
    next_12_hours: Option<Period>,
}

#[derive(Deserialize)]
struct Period {
    summary: Option<Summary>,
    #[serde(default)]
    details: Details,
}

#[derive(Deserialize)]
struct Summary {
    symbol_code: String,
}

#[derive(Default, Deserialize)]
struct Details {
    air_temperature: Option<f64>,
    air_temperature_min: Option<f64>,
    air_temperature_max: Option<f64>,
    precipitation_amount: Option<f64>,
    relative_humidity: Option<f64>,
    wind_from_direction: Option<f64>,
    wind_speed: Option<f64>,
}

/// The error is for the log.
pub fn read(body: &[u8]) -> Result<Forecast, String> {
    let reply: Reply = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let Properties { meta, timeseries } = reply.properties;
    for (what, unit) in [
        ("air_temperature", "celsius"),
        ("precipitation_amount", "mm"),
        ("wind_speed", "m/s"),
    ] {
        if meta.units.get(what).is_some_and(|u| u != unit) {
            return Err(format!("{what} isn't in {unit}"));
        }
    }
    let mut steps: Vec<Step> = timeseries.into_iter().filter_map(step).collect();
    steps.sort_by_key(|s| s.at);
    steps.dedup_by_key(|s| s.at);
    steps.truncate(MAX_STEPS);
    if steps.iter().all(|s| s.next.is_none()) {
        return Err("there is no forecast in it".to_owned());
    }
    Ok(Forecast { steps })
}

/// None without a temperature: a step like that says nothing.
fn step(Entry { time, data }: Entry) -> Option<Step> {
    let later = data.next_12_hours.as_ref().and_then(sky_of);
    let shortest = data.next_1_hours.map(|p| (1, p));
    let shortest = shortest.or_else(|| data.next_6_hours.map(|p| (6, p)));
    let now = data.instant.details;
    Some(Step {
        at: time,
        temperature: degrees(now.air_temperature)?,
        wind: within(now.wind_speed, 0.0, 150.0),
        wind_from: within(now.wind_from_direction, 0.0, 360.0),
        humidity: within(now.relative_humidity, 0.0, 110.0).map(|h| h.min(100.0)),
        next: shortest.map(|(hours, period)| Next {
            hours,
            sky: sky_of(&period),
            rain: within(period.details.precipitation_amount, 0.0, 2000.0),
            low: degrees(period.details.air_temperature_min),
            high: degrees(period.details.air_temperature_max),
        }),
        later,
    })
}

/// A number that weather can't have is no number.
fn within(value: Option<f64>, least: f64, most: f64) -> Option<f64> {
    value.filter(|v| (least..=most).contains(v))
}

fn degrees(value: Option<f64>) -> Option<f64> {
    within(value, -100.0, 70.0)
}

fn sky_of(period: &Period) -> Option<Sky> {
    sky(&period.summary.as_ref()?.symbol_code)
}

/// From "lightrainshowers_day". None for one we don't know.
pub fn sky(code: &str) -> Option<Sky> {
    let (name, light) = code.split_once('_').unwrap_or((code, "day"));
    let mut sky = Sky {
        cover: Cover::Cloudy,
        night: light != "day",
        fall: None,
        showers: false,
        thunder: false,
    };
    sky.cover = match name {
        "clearsky" => Cover::Clear,
        "fair" => Cover::Fair,
        "partlycloudy" => Cover::Partly,
        "cloudy" => Cover::Cloudy,
        "fog" => Cover::Fog,
        _ => {
            let (name, thunder) = cut_end(name, "andthunder");
            let (name, showers) = cut_end(name, "showers");
            let (strength, name) = match (name.strip_prefix("light"), name.strip_prefix("heavy")) {
                (Some(rest), _) => (Strength::Light, rest),
                (_, Some(rest)) => (Strength::Heavy, rest),
                _ => (Strength::Normal, name),
            };
            let fall = match name {
                "rain" => Fall::Rain,
                // Two of its codes have an s too many: "lightssnowshowersandthunder".
                "sleet" | "ssleet" => Fall::Sleet,
                "snow" | "ssnow" => Fall::Snow,
                _ => return None,
            };
            sky.fall = Some((fall, strength));
            (sky.showers, sky.thunder) = (showers, thunder);
            if showers {
                Cover::Partly
            } else {
                Cover::Cloudy
            }
        }
    };
    Some(sky)
}

fn cut_end<'a>(name: &'a str, end: &str) -> (&'a str, bool) {
    match name.strip_suffix(end) {
        Some(rest) => (rest, true),
        None => (name, false),
    }
}
