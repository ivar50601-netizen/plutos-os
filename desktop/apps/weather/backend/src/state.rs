//! What Weather knows and says. It asks nothing of the desktop or the network.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset, NaiveDate, Offset, TimeDelta, TimeZone, Utc};
use pikko_apps_core::clock::cities::{self, City};
use pikko_apps_core::clock::{words, world};
use pikko_apps_core::private;

use crate::forecast::{self, Cover, Day, Fall, Sky, Step, point};
use crate::kept::Kept;
use crate::last::{self, Fault, Last, Reply, Rest, Trouble};
use crate::met;
use crate::page::{
    WeatherDay, WeatherHour, WeatherIcon, WeatherNow, WeatherPlace, WeatherSky, WeatherSource,
    WeatherTrouble, WeatherUnits, WeatherView,
};
use crate::units::Units;

pub const FILE: &str = "weather.json";
const MAX_KEPT_BYTES: u64 = 16 * 1024;
const MAX_LAST_BYTES: u64 = 1024 * 1024;
/// In metres per second. Less wind than this can't be felt.
const CALM: f64 = 0.3;

pub struct WeatherCore {
    /// The forecasts are beside it, in `weather/`.
    pub file: PathBuf,
    pub kept: Kept,
    places: Vec<WeatherPlace>,
    /// By their places. Those of removed ones stay, for Undo.
    last: HashMap<u32, Last>,
    /// Of the place that was asked for last.
    pub trouble: Option<(u32, Trouble)>,
    rest: Option<Rest>,
    /// Whether the log says that the source is about to end.
    told: bool,
}

impl WeatherCore {
    pub fn open(file: PathBuf, now: DateTime<Utc>) -> WeatherCore {
        let kept = read_kept(&file, now);
        let mut core = WeatherCore {
            file,
            kept: Kept::default(),
            places: Vec::new(),
            last: HashMap::new(),
            trouble: None,
            rest: None,
            told: false,
        };
        core.rest = private::read(&core.rest_file(), MAX_KEPT_BYTES)
            .ok()
            .flatten()
            .and_then(|json| Rest::read(&json));
        let last = core.unread(&kept).and_then(read_last);
        core.take(kept, last);
        core
    }

    /// The place that `kept` shows, and its file, if that wasn't read before.
    pub fn unread(&self, kept: &Kept) -> Option<(u32, PathBuf)> {
        let id = kept.shown().filter(|id| !self.last.contains_key(id))?;
        Some((id, self.last_file(id)))
    }

    pub fn take(&mut self, kept: Kept, last: Option<(u32, Last)>) {
        if kept.places() != self.kept.places() {
            let cities = kept.places().iter().filter_map(|id| cities::city(*id));
            self.places = cities.map(|city| place(&city)).collect();
        }
        self.kept = kept;
        if let Some((id, last)) = last {
            self.last.entry(id).or_insert(last);
        }
    }

    pub fn last_file(&self, id: u32) -> PathBuf {
        self.file
            .with_file_name("weather")
            .join(format!("{id}.json"))
    }

    pub fn rest_file(&self) -> PathBuf {
        self.file.with_file_name("weather").join("rest.json")
    }

    /// The network came back.
    pub fn back(&mut self) {
        if let Some(rest) = &mut self.rest
            && rest.why == Trouble::Offline
        {
            rest.until = DateTime::<Utc>::MIN_UTC;
        }
    }

    /// The place that needs a newer forecast, when the source may be asked for one.
    pub fn due(&mut self, now: DateTime<Utc>, again: bool) -> Option<u32> {
        let id = self.kept.shown()?;
        if self.last.get(&id).is_some_and(|last| !last.is_due(now)) {
            return None;
        }
        match &self.rest {
            Some(rest) if rest.holds(now) && !(again && rest.why.can_try_again()) => {
                self.trouble = Some((id, rest.why));
                None
            }
            _ => Some(id),
        }
    }

    /// All that goes out: the address, with where the city is, and the time of the last forecast.
    pub fn ask(&self, id: u32, server: &str) -> Option<(String, Option<String>)> {
        let since = self.last.get(&id).and_then(|last| last.changed.clone());
        let address = met::address(server, forecast::coordinates(id)?);
        Some((address, since))
    }

    /// Whether there is something to save: a forecast, or that none is newer.
    pub fn hear(
        &mut self,
        id: u32,
        got: Result<Reply, Fault>,
        now: DateTime<Utc>,
        spread: TimeDelta,
    ) -> bool {
        if got.as_ref().is_ok_and(|reply| reply.status == 203) && !self.told {
            self.told = true;
            eprintln!("pikko-app: Weather's source says 203: this version of it is about to end");
        }
        let heard = got.map(|reply| last::hear(&reply, self.last.get(&id), now, spread));
        let failed = match heard {
            Ok(Ok(last)) => {
                self.last.insert(id, last);
                (self.trouble, self.rest) = (None, None);
                return true;
            }
            Ok(Err(refusal)) => {
                eprintln!("pikko-app: Weather got no forecast: {}", refusal.why);
                (refusal.time, Trouble::Busy)
            }
            Err(fault) => fault.rest(),
        };
        self.trouble = Some((id, failed.1));
        self.rest = Some(Rest::new(failed, self.rest.as_ref(), now, spread));
        false
    }

    /// How long the source is left alone, as its file has it, when that counts after a restart.
    pub fn rest_to_save(&self) -> Option<(PathBuf, Vec<u8>)> {
        let rest = self.rest.as_ref().filter(|rest| rest.is_kept())?;
        Some((self.rest_file(), serde_json::to_vec(rest).ok()?))
    }

    /// A place's forecast as its file has it, while the place is kept.
    pub fn to_save(&self, id: u32) -> Option<(PathBuf, Vec<u8>)> {
        let last = self
            .last
            .get(&id)
            .filter(|_| self.kept.places().contains(&id))?;
        Some((self.last_file(id), serde_json::to_vec(last).ok()?))
    }

    pub fn view<Z: TimeZone>(&self, now: DateTime<Utc>, h12: bool, here: &Z) -> WeatherView {
        let shown = self.kept.shown();
        let trouble = self.trouble.filter(|(id, _)| Some(*id) == shown);
        let units = self.kept.units();
        let mut view = WeatherView {
            places: self.places.clone(),
            shown,
            units: to_page(units),
            now: None,
            hours: Vec::new(),
            days: Vec::new(),
            updated: None,
            zone: None,
            stale: None,
            trouble: trouble.map(|(_, why)| WeatherTrouble {
                words: why.words(),
                again: why.can_try_again(),
                settings: why == Trouble::DeviceOnly,
            }),
            next_ms: 0,
            source: WeatherSource {
                name: met::NAME.to_owned(),
                credit: met::CREDIT.to_owned(),
                licence: met::LICENCE.to_owned(),
            },
        };
        let last = shown.and_then(|id| self.last.get(&id));
        let zone = shown
            .and_then(cities::city)
            .map(|city| (forecast::zone(&city), city.name));
        // In seconds. Hours are over at the full hour, and days by the clock of the place.
        let left = |clock: i64| 3600 - clock.rem_euclid(3600);
        let mut next = vec![left(now.timestamp())];
        if let (Some(last), Some((zone, name))) = (last, &zone) {
            let forecast = &last.forecast;
            view.now = forecast.now(now).map(|s| current(s, units, h12, zone));
            let hours = forecast.hours(now).into_iter();
            view.hours = hours.map(|s| hour(s, units, h12, zone)).collect();
            let today = now.with_timezone(zone).date_naive();
            let days = forecast.days(now, zone);
            view.days = days.iter().map(|d| day(d, today, units)).collect();
            view.updated = Some(updated(last.checked, now, h12, here));
            view.stale = view.now.is_none().then(|| stale(last, now).to_owned());
            let ahead = |offset: FixedOffset| offset.local_minus_utc();
            let there = ahead(now.with_timezone(zone).offset().fix());
            let here = ahead(now.with_timezone(here).offset().fix());
            if there != here {
                let apart = words::apart(here, there, 0);
                view.zone = Some(format!("The times below are those in {name}: {apart}."));
            }
            next.push(left(now.timestamp() + i64::from(there)));
            next.push((last.until - now).num_seconds() + 1);
        }
        if let Some(rest) = self.rest.as_ref().filter(|rest| rest.holds(now)) {
            next.push((rest.until - now).num_seconds() + 1);
        }
        let next = next.into_iter().filter(|s| *s > 0).min();
        view.next_ms = next.and_then(|s| u32::try_from(s * 1000).ok()).unwrap_or(0);
        view
    }
}

/// What `file` keeps. One that can't be used is set aside and never deleted.
fn read_kept(file: &Path, now: DateTime<Utc>) -> Kept {
    let kept = match private::read(file, MAX_KEPT_BYTES) {
        Ok(None) => return Kept::default(),
        Ok(Some(json)) => Kept::read(&json),
        Err(e) => Err(e.to_string()),
    };
    kept.unwrap_or_else(|why| {
        let aside = file.with_file_name(format!("{FILE}.broken-{}", now.timestamp()));
        let moved = fs::rename(file, aside);
        eprintln!("pikko-app: Weather begins anew: {why}; set aside: {moved:?}");
        Kept::default()
    })
}

pub fn read_last((id, file): (u32, PathBuf)) -> Option<(u32, Last)> {
    let json = private::read(&file, MAX_LAST_BYTES).ok()??;
    Some((id, Last::read(&json)?))
}

pub fn place(city: &City) -> WeatherPlace {
    WeatherPlace {
        id: city.id,
        name: city.name.to_owned(),
        country: city.country.to_owned(),
        called: world::called(city),
    }
}

fn current<Z: TimeZone>(step: &Step, units: Units, h12: bool, zone: &Z) -> WeatherNow {
    let next = step.next.as_ref();
    WeatherNow {
        temperature: units.temperature(step.temperature),
        sky: next.and_then(|n| n.sky).map(sky),
        rain: next.and_then(|n| {
            let amount = units.rain(n.rain?).unwrap_or_else(|| "None".to_owned());
            let until = step.at + TimeDelta::hours(n.hours.into());
            Some(format!(
                "{amount} until {}",
                words::time_of(until, h12, zone)
            ))
        }),
        wind: step.wind.map(|speed| match step.wind_from {
            _ if speed < CALM => "Calm".to_owned(),
            Some(from) => format!("{} from the {}", units.wind(speed), point(from)),
            None => units.wind(speed),
        }),
        humidity: step.humidity.map(|h| format!("{h:.0}%")),
    }
}

fn hour<Z: TimeZone>(step: &Step, units: Units, h12: bool, zone: &Z) -> WeatherHour {
    let next = step.next.as_ref();
    WeatherHour {
        time: words::time_of(step.at, h12, zone),
        sky: next.and_then(|n| n.sky).map(sky),
        temperature: units.temperature(step.temperature),
        rain: next.and_then(|n| units.rain(n.rain?)),
    }
}

fn day(day: &Day, today: NaiveDate, units: Units) -> WeatherDay {
    WeatherDay {
        day: if day.date == today {
            "Rest of today".to_owned()
        } else {
            words::one_day(day.date, today)
        },
        sky: day.sky.map(sky),
        low: units.temperature(day.low),
        high: units.temperature(day.high),
        rain: day.rain.map(|rain| {
            let dry = || units.no_rain().to_owned();
            units.rain(rain).unwrap_or_else(dry)
        }),
        wind: day.wind.map(|w| units.wind(w)),
    }
}

fn sky(sky: Sky) -> WeatherSky {
    let icon = match (sky.fall, sky.cover) {
        _ if sky.thunder => WeatherIcon::Thunder,
        (Some((Fall::Rain, _)), _) => WeatherIcon::Rain,
        (Some((Fall::Sleet, _)), _) => WeatherIcon::Sleet,
        (Some((Fall::Snow, _)), _) => WeatherIcon::Snow,
        (None, Cover::Clear) if sky.night => WeatherIcon::Moon,
        (None, Cover::Clear) => WeatherIcon::Sun,
        (None, Cover::Fair | Cover::Partly) if sky.night => WeatherIcon::MoonCloud,
        (None, Cover::Fair | Cover::Partly) => WeatherIcon::SunCloud,
        (None, Cover::Cloudy) => WeatherIcon::Cloud,
        (None, Cover::Fog) => WeatherIcon::Fog,
    };
    WeatherSky {
        icon,
        words: sky.words(),
    }
}

fn updated<Z: TimeZone>(at: DateTime<Utc>, now: DateTime<Utc>, h12: bool, here: &Z) -> String {
    let date = |time: DateTime<Utc>| time.with_timezone(here).date_naive();
    let day = match (date(now) - date(at)).num_days() {
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        _ => words::full_date(date(at)),
    };
    format!("Updated {day} at {}", words::time_of(at, h12, here))
}

/// Why a forecast has nothing for now.
fn stale(last: &Last, now: DateTime<Utc>) -> &'static str {
    let steps = &last.forecast.steps;
    let early = steps.first().is_some_and(|step| now < step.at);
    // It was over when it came.
    let late = last.forecast.now(last.checked).is_none();
    if early || late {
        "This forecast is for another time. Check this computer's date and time."
    } else {
        "That forecast is too old to show."
    }
}

fn to_page(units: Units) -> WeatherUnits {
    match units {
        Units::Kmh => WeatherUnits::Kmh,
        Units::Ms => WeatherUnits::Ms,
        Units::Mph => WeatherUnits::Mph,
        Units::Fahrenheit => WeatherUnits::Fahrenheit,
    }
}

pub fn from_page(units: WeatherUnits) -> Units {
    match units {
        WeatherUnits::Kmh => Units::Kmh,
        WeatherUnits::Ms => Units::Ms,
        WeatherUnits::Mph => Units::Mph,
        WeatherUnits::Fahrenheit => Units::Fahrenheit,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const OSLO: u32 = 3143244;
    const MUMBAI: u32 = 1275339;

    /// Two days from the full hour of `now` on, each hour like the others.
    fn forecast(now: DateTime<Utc>) -> Reply {
        let from = now.timestamp().div_euclid(3600) * 3600;
        let step = |hour: i64| {
            json!({
                "time": DateTime::from_timestamp(from + hour * 3600, 0).unwrap(),
                "data": {
                    "instant": {"details": {"air_temperature": -2.6, "wind_speed": 3.4,
                        "wind_from_direction": 225.0, "relative_humidity": 81.4}},
                    "next_1_hours": {"summary": {"symbol_code": "lightsnow"},
                        "details": {"precipitation_amount": 0.4}},
                },
            })
        };
        let steps: Vec<Value> = (0..48).map(step).collect();
        let body = json!({"properties": {"meta": {"units": {}}, "timeseries": steps}});
        Reply {
            status: 200,
            date: Some("Sun, 20 Dec 2026 12:00:00 GMT".into()),
            expires: Some("Sun, 20 Dec 2026 12:30:00 GMT".into()),
            changed: Some("Sun, 20 Dec 2026 11:20:00 GMT".into()),
            body: body.to_string().into_bytes(),
        }
    }

    /// Oslo or Mumbai alone, at `now`.
    fn core(dir: &Path, id: u32, now: DateTime<Utc>) -> WeatherCore {
        let mut core = WeatherCore::open(dir.join(FILE), now);
        let mut kept = Kept::default();
        kept.add(id, None).unwrap();
        core.take(kept, None);
        core
    }

    #[test]
    fn a_source_in_trouble_is_left_alone() {
        let now: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path(), OSLO, now);
        let zero = TimeDelta::zero();
        let minutes = |m| now + TimeDelta::minutes(m);

        let busy = |status| Reply {
            status,
            ..forecast(now)
        };
        for (got, rest) in [
            (Ok(busy(503)), 10),
            (Ok(busy(429)), 60),
            (Ok(busy(403)), 60),
            (Err(Fault::NoUse), 60),
        ] {
            core.hear(OSLO, got, now, zero);
            let view = core.view(now, false, &Utc);
            assert_eq!(view.trouble.unwrap().words, Trouble::Busy.words());
            assert_eq!(core.due(minutes(rest - 1), true), None);
            assert_eq!(core.due(minutes(rest), false), Some(OSLO));
            // The clock went back since.
            assert_eq!(core.due(minutes(-120), false), Some(OSLO));
            core.hear(OSLO, Ok(forecast(minutes(-300))), minutes(-300), zero);
        }
        core.hear(OSLO, Ok(forecast(now)), now, zero);
        assert_eq!(core.view(now, false, &Utc).trouble, None);
        assert_eq!(core.due(minutes(29), true), None);
        assert_eq!(core.due(minutes(30), false), Some(OSLO));
    }

    #[test]
    fn a_failure_is_not_tried_again_on_the_hour() {
        let now: DateTime<Utc> = "2026-12-20T11:59:30Z".parse().unwrap();
        let after = |s| now + TimeDelta::seconds(s);
        let spread = TimeDelta::seconds(100);
        for fault in [Fault::Offline, Fault::NoAnswer] {
            let dir = tempfile::tempdir().unwrap();
            let mut core = core(dir.path(), OSLO, now);
            core.hear(OSLO, Err(fault), now, spread);
            // The hours are drawn anew at 12:00, and nothing is asked.
            assert_eq!(core.view(now, false, &Utc).next_ms, 30_000);
            assert_eq!(core.due(after(30), false), None, "{fault:?}");
            assert_eq!(core.view(after(31), false, &Utc).next_ms, 130_000);
            assert_eq!(core.due(after(159), false), None);
            assert_eq!(core.due(after(160), false), Some(OSLO));
            assert_eq!(core.due(after(1), true), Some(OSLO));

            // Each further one takes longer, up to an hour.
            core.hear(OSLO, Err(fault), now, spread);
            assert_eq!(core.due(after(219), false), None);
            assert_eq!(core.due(after(220), false), Some(OSLO));
            for _ in 0..40 {
                core.hear(OSLO, Err(fault), now, spread);
            }
            assert_eq!(core.due(after(3699), false), None);
            assert_eq!(core.due(after(3700), false), Some(OSLO));
            core.hear(OSLO, Ok(forecast(now)), now, spread);
            let later = after(7200);
            core.hear(OSLO, Err(fault), later, spread);
            assert_eq!(core.due(later + TimeDelta::seconds(160), false), Some(OSLO));
        }
    }

    #[test]
    fn each_refusal_doubles_the_rest_up_to_a_day() {
        let now: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path(), OSLO, now);
        for hours in [1, 2, 4, 8, 16, 24, 24] {
            core.hear(OSLO, Err(Fault::NoUse), now, TimeDelta::zero());
            let until = now + TimeDelta::hours(hours);
            assert_eq!(core.due(until - TimeDelta::seconds(1), true), None);
            assert_eq!(core.due(until, false), Some(OSLO), "{hours}");
        }
    }

    #[test]
    fn rain_that_is_not_told_is_left_out() {
        let now: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path(), OSLO, now);
        let mut reply = forecast(now);
        let body = String::from_utf8(reply.body).unwrap();
        reply.body = body.replace("precipitation_amount", "snow_depth").into();
        core.hear(OSLO, Ok(reply), now, TimeDelta::zero());
        let view = serde_json::to_value(core.view(now, false, &Utc)).unwrap();
        for part in [&view["now"], &view["hours"][0], &view["days"][0]] {
            assert_eq!(part["rain"], Value::Null, "{part}");
        }
        // Dry is something else.
        let body = String::from_utf8(forecast(now).body).unwrap();
        let mut reply = forecast(now);
        reply.body = body
            .replace(
                "\"precipitation_amount\":0.4",
                "\"precipitation_amount\":0.0",
            )
            .into();
        core.hear(OSLO, Ok(reply), now, TimeDelta::zero());
        let view = core.view(now, false, &Utc);
        assert_eq!(view.now.unwrap().rain.as_deref(), Some("None until 14:00"));
    }

    #[test]
    fn a_forecast_that_is_not_for_now_says_why() {
        let now: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path(), OSLO, now);
        core.hear(OSLO, Ok(forecast(now)), now, TimeDelta::zero());
        let stale = |core: &WeatherCore, now| {
            serde_json::to_value(core.view(now, false, &Utc)).unwrap()["stale"].clone()
        };
        let clock = "This forecast is for another time. Check this computer's date and time.";
        assert_eq!(stale(&core, now), Value::Null);
        assert_eq!(
            stale(&core, now + TimeDelta::days(9)),
            "That forecast is too old to show."
        );
        assert_eq!(stale(&core, now - TimeDelta::days(2)), clock);
        // It was over when it came.
        let ahead = now + TimeDelta::days(400);
        core.hear(OSLO, Ok(forecast(now)), ahead, TimeDelta::zero());
        assert_eq!(stale(&core, ahead), clock);
    }

    #[test]
    fn it_says_everything_in_words() {
        let now: DateTime<Utc> = "2026-12-20T18:10:00Z".parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut core = core(dir.path(), MUMBAI, now);
        core.hear(MUMBAI, Ok(forecast(now)), now, TimeDelta::zero());

        let view = core.view(now, false, &Utc);
        let place = &view.places[0];
        assert_eq!((&*place.name, &*place.country), ("Mumbai", "India"));
        // It is 23:40 there.
        assert_eq!(
            view.now.unwrap(),
            WeatherNow {
                temperature: "\u{2212}3°".into(),
                sky: Some(WeatherSky {
                    icon: WeatherIcon::Snow,
                    words: "Light snow".into()
                }),
                rain: Some("0.4 mm until 0:30".into()),
                wind: Some("12 km/h from the south-west".into()),
                humidity: Some("81%".into()),
            }
        );
        let hour = &view.hours[0];
        assert_eq!(
            (&*hour.time, hour.rain.as_deref()),
            ("0:30", Some("0.4 mm"))
        );
        let days: Vec<&str> = view.days.iter().map(|d| d.day.as_str()).collect();
        assert_eq!(days, ["Tomorrow", "Tuesday 22 December"]);
        assert_eq!(
            (view.days[0].rain.as_deref(), &*view.days[0].low),
            (Some("9.5 mm"), "\u{2212}3°")
        );
        assert_eq!(view.updated.unwrap(), "Updated today at 18:10");
        let zone = "The times below are those in Mumbai: 5 hours 30 minutes ahead of you.";
        assert_eq!(view.zone.as_deref(), Some(zone));
        // Midnight there comes before the full hour and the next forecast.
        assert_eq!(view.next_ms, 20 * 60 * 1000);

        let here = FixedOffset::east_opt(330 * 60).unwrap();
        let view = core.view(now + TimeDelta::hours(30), true, &here);
        assert_eq!(view.zone, None);
        assert_eq!(
            view.updated.unwrap(),
            "Updated Sunday 20 December at 11:40 PM"
        );
        assert_eq!(view.hours[0].time, "6:30 AM");
        assert_eq!(view.days[0].day, "Rest of today");

        // All of it is over.
        let view = core.view(now + TimeDelta::days(9), false, &Utc);
        assert_eq!((view.now, view.hours.len(), view.days.len()), (None, 0, 0));
        assert!(view.updated.is_some());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), "{").unwrap();
        let now = DateTime::from_timestamp(7, 0).unwrap();
        let core = WeatherCore::open(dir.path().join(FILE), now);
        assert!(core.places.is_empty());
        let aside = dir.path().join("weather.json.broken-7");
        assert_eq!(fs::read_to_string(aside).unwrap(), "{");
    }
}
