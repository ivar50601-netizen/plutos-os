//! Weather, on replies that are made up, in the shape that the source documents.

use std::collections::{BTreeSet, HashSet};

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use chrono_tz::Tz;
use pikko_apps_core::clock::cities;
use pikko_weather::forecast::{Cover, Day, Fall, Forecast, Strength, coordinates, point, zone};
use pikko_weather::kept::{Kept, MAX_PLACES, NO_SUCH_PLACE, TOO_MANY_PLACES};
use pikko_weather::last::{Last, Refusal, Reply, Trouble, hear};
use pikko_weather::met;
use pikko_weather::units::Units;
use serde_json::{Value, json};

const CITIES: &str = include_str!("../../../../apps-core/data/cities.tsv");
const COORDINATES: &str = include_str!("../data/city_coordinates.tsv");
const OSLO: u32 = 3143244;
const LONDON: u32 = 2643743;
const MUMBAI: u32 = 1275339;
const NEW_YORK: u32 = 5128581;

fn at(time: &str) -> DateTime<Utc> {
    time.parse().unwrap()
}

fn series(steps: Vec<Value>) -> Value {
    let units = json!({"air_temperature": "celsius", "precipitation_amount": "mm",
        "relative_humidity": "%", "wind_from_direction": "degrees", "wind_speed": "m/s"});
    json!({
        "type": "Feature",
        "geometry": {"type": "Point", "coordinates": [10.75, 59.91, 3]},
        "properties": {
            "meta": {"updated_at": "2026-12-20T11:20:00Z", "units": units},
            "timeseries": steps,
        },
    })
}

fn read(reply: &Value) -> Result<Forecast, String> {
    met::read(reply.to_string().as_bytes())
}

/// Ten days: every hour for `hourly`, then every six. A tenth of a millimetre falls in every hour.
fn ten_days(from: DateTime<Utc>, hourly: i64) -> Value {
    let step = |hour: i64, length: i64| {
        let time = from + TimeDelta::hours(hour);
        let mut data = json!({
            "instant": {"details": {"air_temperature": hour % 24, "wind_speed": 3.0}},
            "next_12_hours": {"summary": {"symbol_code": "fair_night"}, "details": {}},
        });
        data[format!("next_{length}_hours")] = json!({
            "summary": {"symbol_code": "clearsky_day"},
            "details": {"precipitation_amount": length as f64 / 10.0},
        });
        json!({"time": time, "data": data})
    };
    let hours = (0..hourly).map(|h| step(h, 1));
    let rest = (hourly..240).step_by(6).map(|h| step(h, 6));
    let mut steps: Vec<Value> = hours.chain(rest).collect();
    steps.push(json!({
        "time": from + TimeDelta::hours(240),
        "data": {"instant": {"details": {"air_temperature": 0.0}}},
    }));
    series(steps)
}

#[test]
fn reads_a_reply_as_it_is_documented() {
    let forecast = read(&series(vec![
        json!({"time": "2026-12-20T12:00:00Z", "data": {
            "instant": {"details": {"air_temperature": -2.6, "relative_humidity": 81.4,
                "wind_from_direction": 224.9, "wind_speed": 3.4, "cloud_area_fraction": 12.0}},
            "next_1_hours": {"summary": {"symbol_code": "lightsnow"},
                "details": {"precipitation_amount": 0.4, "probability_of_precipitation": 70.0}},
            "next_6_hours": {"summary": {"symbol_code": "snow"},
                "details": {"precipitation_amount": 3.1}},
            "next_12_hours": {"summary": {"symbol_code": "fair_night"}, "details": {}}}}),
        json!({"time": "2026-12-20T13:00:00Z", "data": {
            "instant": {"details": {"air_temperature": -3.0}},
            "next_6_hours": {"summary": {"symbol_code": "partlycloudy_polartwilight"},
                "details": {"precipitation_amount": 0.0, "air_temperature_max": -1.0,
                    "air_temperature_min": -6.2}}}}),
        json!({"time": "2026-12-20T19:00:00Z", "data": {
            "instant": {"details": {"air_temperature": -4.0}}}}),
    ]))
    .unwrap();
    let [first, second, last] = forecast.steps.as_slice() else {
        panic!("{forecast:?}")
    };
    assert_eq!(first.at, at("2026-12-20T12:00:00Z"));
    assert_eq!((first.temperature, first.humidity), (-2.6, Some(81.4)));
    assert_eq!((first.wind, first.wind_from), (Some(3.4), Some(224.9)));
    let next = first.next.as_ref().unwrap();
    assert_eq!((next.hours, next.rain, next.low), (1, Some(0.4), None));
    assert_eq!(next.sky.unwrap().words(), "Light snow");
    assert_eq!(first.later.unwrap().words(), "Mostly clear");

    let next = second.next.as_ref().unwrap();
    assert_eq!((next.hours, next.rain), (6, Some(0.0)));
    assert_eq!((next.low, next.high), (Some(-6.2), Some(-1.0)));
    assert!(next.sky.unwrap().night);
    assert_eq!((&last.next, last.later), (&None, None));
}

#[test]
fn a_reply_that_makes_no_sense_is_no_forecast() {
    for body in [
        "",
        "<html>Busy</html>",
        "{}",
        "[]",
        r#"{"properties": null}"#,
    ] {
        assert!(met::read(body.as_bytes()).is_err(), "{body}");
    }
    assert!(read(&series(Vec::new())).is_err());
    let good = ten_days(at("2026-12-20T00:00:00Z"), 48);
    assert!(read(&good).is_ok());
    for (what, unit) in [
        ("air_temperature", "fahrenheit"),
        ("precipitation_amount", "inches"),
        ("wind_speed", "knots"),
    ] {
        let mut odd = good.clone();
        odd["properties"]["meta"]["units"][what] = unit.into();
        assert!(read(&odd).unwrap_err().contains(what));
    }
}

#[test]
fn what_weather_cannot_be_is_left_out() {
    let one = |details: Value| {
        let next = json!({"summary": {"symbol_code": "frogs_day"},
            "details": {"precipitation_amount": -1.0, "air_temperature_max": 400.0}});
        let data = json!({"instant": {"details": details}, "next_1_hours": next});
        read(&series(vec![
            json!({"time": "2026-12-20T12:00:00Z", "data": data}),
        ]))
    };
    let odd = json!({"air_temperature": 5.0, "wind_speed": -3.0, "wind_from_direction": 720.0,
        "relative_humidity": 500.0});
    let step = one(odd).unwrap().steps.remove(0);
    assert_eq!(
        (step.wind, step.wind_from, step.humidity),
        (None, None, None)
    );
    let next = step.next.unwrap();
    assert_eq!((next.sky, next.rain, next.high), (None, None, None));

    assert!(one(json!({"air_temperature": 999.0})).is_err());
    assert!(one(json!({"wind_speed": 3.0})).is_err());
}

#[test]
fn every_sky_the_source_knows_has_its_own_words() {
    let mut codes: Vec<String> = ["clearsky", "fair", "partlycloudy", "cloudy", "fog"]
        .map(str::to_owned)
        .into();
    for strength in ["light", "", "heavy"] {
        for fall in ["rain", "sleet", "snow"] {
            for end in ["", "andthunder", "showers", "showersandthunder"] {
                let odd = strength == "light" && fall != "rain" && end == "showersandthunder";
                let s = if odd { "s" } else { "" };
                codes.push(format!("{strength}{s}{fall}{end}"));
            }
        }
    }
    assert_eq!(codes.len(), 41);
    let words: HashSet<String> = codes
        .iter()
        .map(|c| met::sky(c).expect(c).words())
        .collect();
    assert_eq!(words.len(), codes.len());

    let sky = met::sky("lightssnowshowersandthunder_night").unwrap();
    assert_eq!(sky.words(), "Light snow showers and thunder");
    assert_eq!(sky.fall, Some((Fall::Snow, Strength::Light)));
    assert!(sky.night && sky.showers && sky.thunder);
    assert_eq!(met::sky("clearsky_day").unwrap().words(), "Sunny");
    assert_eq!(met::sky("clearsky_night").unwrap().words(), "Clear");
    assert_eq!(met::sky("fog").unwrap().cover, Cover::Fog);
    for odd in ["", "rainy", "lightfog", "heavy", "andthunder", "_day"] {
        assert_eq!(met::sky(odd), None, "{odd}");
    }
}

#[test]
fn now_and_the_next_hours_move_on_with_the_clock() {
    let start = at("2026-12-20T06:00:00Z");
    let forecast = read(&ten_days(start, 48)).unwrap();
    let time = |time: &str| forecast.now(at(time)).map(|s| (s.at - start).num_hours());
    assert_eq!(time("2026-12-20T05:59:59Z"), None);
    assert_eq!(time("2026-12-20T06:00:00Z"), Some(0));
    assert_eq!(time("2026-12-20T07:59:59Z"), Some(1));
    // Once a step is six hours long, it holds for all of them.
    assert_eq!(time("2026-12-22T11:59:00Z"), Some(48));
    assert_eq!(time("2026-12-30T06:59:59Z"), Some(240));
    assert_eq!(time("2026-12-30T07:00:00Z"), None);

    let hours = |time: &str| -> Vec<i64> {
        let hours = forecast.hours(at(time));
        hours.iter().map(|s| (s.at - start).num_hours()).collect()
    };
    assert_eq!(hours("2026-12-20T07:30:00Z"), (2..=25).collect::<Vec<_>>());
    assert_eq!(hours("2026-12-22T07:30:00Z"), [54, 60, 66, 72]);
    // The last step says nothing of the time after it.
    assert!(hours("2026-12-30T01:00:00Z").is_empty());
    assert!(hours("2027-01-20T00:00:00Z").is_empty());
}

fn days(forecast: &Forecast, now: &str, zone: &str) -> Vec<Day> {
    forecast.days(at(now), &zone.parse::<Tz>().unwrap())
}

#[test]
fn days_are_the_days_of_the_place() {
    let forecast = read(&ten_days(at("2026-12-20T06:00:00Z"), 48)).unwrap();
    // It is 6:00, 11:30, 1:00 and 20:00 there. Each hour counts once, also where the steps turn
    // from one hour into six, which go to the day they are mostly in.
    for (zone, hours) in [
        ("Etc/UTC", vec![18, 24, 24, 24, 24, 24, 24, 24, 24, 24]),
        ("Asia/Kolkata", vec![12, 24, 24, 24, 24, 24, 24, 24, 24, 24]),
        (
            "America/New_York",
            vec![23, 24, 25, 24, 24, 24, 24, 24, 24, 24],
        ),
        (
            "Pacific/Kiritimati",
            vec![4, 24, 26, 24, 24, 24, 24, 24, 24, 24, 18],
        ),
    ] {
        let days = days(&forecast, "2026-12-20T06:00:00Z", zone);
        let rain: Vec<i64> = days
            .iter()
            .map(|d| (d.rain.unwrap() * 10.0).round() as i64)
            .collect();
        assert_eq!(rain, hours, "{zone}");
        for (day, date) in days.iter().zip(20..) {
            assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 12, date).unwrap());
        }
    }

    let days = days(&forecast, "2026-12-20T20:30:00Z", "Etc/UTC");
    assert!((days[0].rain.unwrap() - 0.35).abs() < 0.001);
    assert_eq!((days[0].low, days[0].high), (14.0, 17.0));
    assert_eq!((days[1].low, days[1].high), (0.0, 23.0));
    assert_eq!(days[1].wind, Some(3.0));
    // The half day from the morning on, in daylight as some of its hours are.
    assert_eq!(days[1].sky.unwrap().words(), "Mostly sunny");
}

#[test]
fn the_rest_of_today_has_the_sky_of_today() {
    let mut reply = ten_days(at("2026-12-20T00:00:00Z"), 48);
    // It rains for the first of the hours that are left.
    reply["properties"]["timeseries"][20]["data"]["next_1_hours"]["summary"]["symbol_code"] =
        "rain".into();
    let forecast = read(&reply).unwrap();
    let sky = |now: &str| days(&forecast, now, "Etc/UTC")[0].sky.unwrap().words();
    assert_eq!(sky("2026-12-20T11:30:00Z"), "Mostly sunny");
    // Half a day from here goes on into tomorrow.
    assert_eq!(sky("2026-12-20T12:30:00Z"), "Sunny");
    assert_eq!(sky("2026-12-20T20:10:00Z"), "Sunny");
}

#[test]
fn what_is_over_belongs_to_no_day() {
    let forecast = read(&ten_days(at("2026-12-20T02:00:00Z"), 48)).unwrap();
    // These six hours began yesterday at 20:00.
    let days = days(&forecast, "2026-12-23T00:30:00Z", "Etc/UTC");
    assert_eq!(days[0].date.to_string(), "2026-12-23");
    assert!(
        (days[0].rain.unwrap() - 2.55).abs() < 0.001,
        "{:?}",
        days[0]
    );
    assert_eq!(days[1].date.to_string(), "2026-12-24");
}

#[test]
fn a_day_is_as_long_as_its_clock_says() {
    // Clocks go an hour ahead in Berlin on this Sunday.
    let forecast = read(&ten_days(at("2026-03-28T00:00:00Z"), 54)).unwrap();
    let days = days(&forecast, "2026-03-28T00:00:00Z", "Europe/Berlin");
    assert_eq!(days[1].date.to_string(), "2026-03-29");
    assert!((days[1].rain.unwrap() - 2.3).abs() < 0.01, "{:?}", days[1]);
}

#[test]
fn a_day_without_daylight_is_clear_and_not_sunny() {
    let mut reply = ten_days(at("2026-12-20T00:00:00Z"), 48);
    for step in reply["properties"]["timeseries"].as_array_mut().unwrap() {
        for next in ["next_1_hours", "next_6_hours", "next_12_hours"] {
            if let Some(period) = step["data"].get_mut(next) {
                period["summary"]["symbol_code"] = "clearsky_polartwilight".into();
            }
        }
    }
    let days = days(
        &read(&reply).unwrap(),
        "2026-12-20T00:00:00Z",
        "Arctic/Longyearbyen",
    );
    assert_eq!(days[2].sky.unwrap().words(), "Clear");
}

#[test]
fn units_are_the_ones_of_the_country() {
    let countries: BTreeSet<&str> = CITIES
        .lines()
        .map(|l| l.split('\t').nth(2).unwrap().rsplit(", ").next().unwrap())
        .collect();
    let with = |units| countries.iter().filter(|c| Units::of(c) == units).count();
    // As many as are named: a name that isn't in the list would never be met.
    assert_eq!(with(Units::Fahrenheit), 6);
    assert_eq!(with(Units::Mph), 1);
    assert_eq!(with(Units::Ms), 9);
    assert_eq!(Units::of("India"), Units::Kmh);
}

#[test]
fn numbers_are_said_in_the_units() {
    assert_eq!(Units::Kmh.temperature(20.6), "21°");
    assert_eq!(Units::Ms.temperature(-0.4), "0°");
    assert_eq!(Units::Mph.temperature(-3.2), "\u{2212}3°");
    assert_eq!(Units::Fahrenheit.temperature(-20.0), "\u{2212}4°");
    assert_eq!(Units::Fahrenheit.temperature(21.0), "70°");
    let wind = |units: Units| units.wind(10.0);
    assert_eq!(wind(Units::Kmh), "36 km/h");
    assert_eq!(wind(Units::Ms), "10 m/s");
    assert_eq!(wind(Units::Mph), "22 mph");
    assert_eq!(wind(Units::Fahrenheit), "22 mph");
    let rain = |units: Units, mm| units.rain(mm);
    assert_eq!(rain(Units::Kmh, 0.04), None);
    assert_eq!(rain(Units::Kmh, 0.4).as_deref(), Some("0.4 mm"));
    assert_eq!(rain(Units::Ms, 12.4).as_deref(), Some("12 mm"));
    assert_eq!(rain(Units::Fahrenheit, 0.1).as_deref(), Some("0.01 in"));
    assert_eq!(rain(Units::Fahrenheit, 12.7).as_deref(), Some("0.50 in"));
    for (degrees, wanted) in [
        (0.0, "north"),
        (22.4, "north"),
        (22.6, "north-east"),
        (180.0, "south"),
        (224.9, "south-west"),
        (359.0, "north"),
        (360.0, "north"),
    ] {
        assert_eq!(point(degrees), wanted, "{degrees}");
    }
}

#[test]
fn the_time_in_every_city_is_known() {
    let zones: BTreeSet<&str> = CITIES
        .lines()
        .map(|l| l.split('\t').nth(3).unwrap())
        .collect();
    assert!(zones.len() > 200);
    for zone in zones {
        assert!(zone.parse::<Tz>().is_ok(), "{zone}");
    }
    let mumbai = cities::city(MUMBAI).unwrap();
    assert_eq!(zone(&mumbai), Tz::Asia__Kolkata);
}

#[test]
fn a_city_is_all_that_is_told_of_a_place() {
    assert_eq!(coordinates(OSLO), Some(("59.91", "10.75")));
    assert_eq!(coordinates(MUMBAI), Some(("19.07", "72.88")));
    assert_eq!(coordinates(7), None);
    let id = |line: &'static str| line.split('\t').next().unwrap();
    assert!(CITIES.lines().map(id).eq(COORDINATES.lines().map(id)));
    for line in COORDINATES.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        for (degrees, most) in [(parts[1], 90.0), (parts[2], 180.0)] {
            assert!(degrees.parse::<f64>().unwrap().abs() <= most, "{line}");
            assert_eq!(degrees.split('.').nth(1).unwrap().len(), 2, "{line}");
        }
    }
    assert_eq!(
        met::address("https://weather.example", coordinates(OSLO).unwrap()),
        "https://weather.example/weatherapi/locationforecast/2.0/complete?lat=59.91&lon=10.75"
    );
    assert!(met::SERVER.starts_with("https://"));
}

const SENT: &str = "Sun, 20 Dec 2026 12:00:00 GMT";
const CHANGED: &str = "Sun, 20 Dec 2026 11:20:00 GMT";

fn reply(status: u16, expires: Option<&str>, body: &[u8]) -> Reply {
    Reply {
        status,
        date: Some(SENT.to_owned()),
        expires: expires.map(str::to_owned),
        changed: Some(CHANGED.to_owned()),
        body: body.to_vec(),
    }
}

#[test]
fn it_asks_no_sooner_than_the_source_allows() {
    let body = ten_days(at("2026-12-20T12:00:00Z"), 48).to_string();
    // This computer's clock is two years behind; what counts is how long the reply holds.
    let now = at("2024-12-20T09:00:00Z");
    let until = |expires, spread: i64| {
        let spread = TimeDelta::seconds(spread);
        let last = hear(&reply(200, expires, body.as_bytes()), None, now, spread).unwrap();
        assert_eq!(
            (last.checked, last.changed.as_deref()),
            (now, Some(CHANGED))
        );
        assert!(!last.is_due(last.until - TimeDelta::seconds(1)));
        assert!(last.is_due(last.until));
        // The clock was set back since.
        assert!(last.is_due(now - TimeDelta::hours(3)));
        (last.until - now).num_seconds()
    };
    assert_eq!(until(Some("Sun, 20 Dec 2026 12:31:00 GMT"), 0), 31 * 60);
    assert_eq!(
        until(Some("Sun, 20 Dec 2026 12:31:00 GMT"), 90),
        31 * 60 + 90
    );
    assert_eq!(until(Some("Sun, 20 Dec 2026 12:00:01 GMT"), 0), 10 * 60);
    assert_eq!(until(Some("Sat, 19 Dec 2026 12:00:00 GMT"), 0), 10 * 60);
    assert_eq!(until(Some("Fri, 20 Dec 2047 12:00:00 GMT"), 0), 24 * 3600);
    assert_eq!(until(Some("soon"), 0), 3600);
    assert_eq!(until(None, 0), 3600);
}

#[test]
fn a_reply_without_a_forecast_keeps_the_last_one() {
    let body = ten_days(at("2026-12-20T12:00:00Z"), 48).to_string();
    let now = at("2026-12-20T12:00:00Z");
    let soon = Some("Sun, 20 Dec 2026 12:30:00 GMT");
    let last = hear(
        &reply(200, soon, body.as_bytes()),
        None,
        now,
        TimeDelta::zero(),
    )
    .unwrap();

    let later = now + TimeDelta::hours(1);
    let mut same = reply(304, soon, b"");
    same.changed = None;
    let again = hear(&same, Some(&last), later, TimeDelta::zero()).unwrap();
    assert_eq!(again.forecast, last.forecast);
    assert_eq!(
        (again.checked, again.until),
        (later, later + TimeDelta::minutes(30))
    );
    assert_eq!(again.changed.as_deref(), Some(CHANGED));

    let rest = |status, body: &[u8], before: Option<&Last>| -> Refusal {
        hear(&reply(status, soon, body), before, later, TimeDelta::zero()).unwrap_err()
    };
    for status in [500, 502, 503, 504] {
        let rest = rest(status, body.as_bytes(), Some(&last));
        assert_eq!(rest.time, TimeDelta::minutes(10));
        assert!(rest.why.contains(&status.to_string()));
    }
    for status in [400, 403, 404, 422, 429, 301] {
        let rest = rest(status, body.as_bytes(), Some(&last));
        assert_eq!(rest.time, TimeDelta::hours(1), "{status}");
    }
    assert_eq!(rest(200, b"<html>", Some(&last)).time, TimeDelta::hours(1));
    assert_eq!(rest(304, b"", None).time, TimeDelta::hours(1));

    let json = serde_json::to_vec(&last).unwrap();
    assert_eq!(Last::read(&json), Some(last));
    let newer = String::from_utf8(json)
        .unwrap()
        .replace("\"version\":1", "\"version\":2");
    assert_eq!(Last::read(newer.as_bytes()), None);
    assert_eq!(Last::read(b"{"), None);
}

#[test]
fn trouble_says_what_to_do() {
    for (trouble, again) in [
        (Trouble::DeviceOnly, false),
        (Trouble::CantTell, true),
        (Trouble::Offline, true),
        (Trouble::NoAnswer, true),
        (Trouble::Busy, false),
        (Trouble::NotSaved, false),
    ] {
        assert_eq!(trouble.can_try_again(), again, "{trouble:?}");
        assert!(trouble.words().ends_with('.'));
    }
    assert!(Trouble::DeviceOnly.words().contains("This device only"));
}

#[test]
fn places_are_added_shown_and_removed() {
    let mut kept = Kept::default();
    assert_eq!((kept.shown(), kept.units()), (None, Units::Kmh));
    kept.add(NEW_YORK, None).unwrap();
    // The first place says the units, and only the person changes them.
    assert_eq!(kept.units(), Units::Fahrenheit);
    kept.add(LONDON, None).unwrap();
    kept.add(OSLO, None).unwrap();
    assert_eq!(kept.units(), Units::Fahrenheit);
    kept.set_units(Units::Ms);
    assert_eq!(kept.places(), [NEW_YORK, LONDON, OSLO]);
    assert_eq!(kept.shown(), Some(OSLO));

    kept.show(LONDON).unwrap();
    assert_eq!(kept.show(MUMBAI), Err(NO_SUCH_PLACE));
    kept.remove(LONDON);
    assert_eq!(
        (kept.places(), kept.shown()),
        (&[NEW_YORK, OSLO][..], Some(OSLO))
    );
    // Undo puts it back where it was.
    kept.add(LONDON, Some(1)).unwrap();
    assert_eq!((kept.places()[1], kept.shown()), (LONDON, Some(LONDON)));
    kept.remove(OSLO);
    assert_eq!(kept.shown(), Some(LONDON));
    kept.remove(LONDON);
    kept.remove(MUMBAI);
    assert_eq!(kept.shown(), Some(NEW_YORK));

    // One that is there already is only shown.
    kept.add(OSLO, Some(99)).unwrap();
    kept.add(NEW_YORK, None).unwrap();
    assert_eq!(
        (kept.places(), kept.shown()),
        (&[NEW_YORK, OSLO][..], Some(NEW_YORK))
    );
    assert_eq!(kept.add(7, None), Err(NO_SUCH_PLACE));

    let json = serde_json::to_vec(&kept).unwrap();
    assert_eq!(Kept::read(&json), Ok(kept));
}

#[test]
fn there_is_a_most_that_is_kept() {
    let mut kept = Kept::default();
    let ids = CITIES
        .lines()
        .map(|l| l.split('\t').next().unwrap().parse().unwrap());
    let ids: Vec<u32> = ids.take(MAX_PLACES + 1).collect();
    for id in &ids[..MAX_PLACES] {
        kept.add(*id, None).unwrap();
    }
    assert_eq!(kept.add(ids[MAX_PLACES], None), Err(TOO_MANY_PLACES));
    assert!(TOO_MANY_PLACES.contains(&MAX_PLACES.to_string()));
    kept.add(ids[0], None).unwrap();
    assert_eq!(
        (kept.places().len(), kept.shown()),
        (MAX_PLACES, Some(ids[0]))
    );
}

#[test]
fn a_file_that_is_not_ours_is_told_apart() {
    let read = |json: Value| Kept::read(json.to_string().as_bytes());
    let good = json!({"version": 1, "places": [OSLO, 7, LONDON], "shown": 7, "units": "ms"});
    let kept = read(good.clone()).unwrap();
    assert_eq!(
        (kept.places(), kept.shown()),
        (&[OSLO, LONDON][..], Some(OSLO))
    );
    for (what, value) in [
        ("version", json!(2)),
        ("places", json!([OSLO, OSLO])),
        ("places", json!((1..=13).collect::<Vec<u32>>())),
        ("units", json!("cubits")),
        ("more", json!(1)),
    ] {
        let mut odd = good.clone();
        odd[what] = value;
        assert!(read(odd).is_err(), "{what}");
    }
    assert!(Kept::read(b"").is_err());
}
