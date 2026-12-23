//! What Weather's page may ask, and what it shows, in words that are ready to be read.

use plutos_app::Call;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The longest beginning of a place's name, in characters.
pub const MAX_TEXT: usize = 200;

/// The reply to each, up to `WeatherFind`, is a [`WeatherView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum WeatherCall {
    /// What is known already.
    WeatherView,
    /// Asks for a newer forecast, if it may be asked for. `again`: the person wants it.
    WeatherRefresh {
        again: bool,
    },
    /// Adds a city at the end or, for Undo, at this place, and shows it.
    WeatherAdd {
        id: u32,
        at: Option<u8>,
    },
    WeatherRemove {
        id: u32,
    },
    WeatherShow {
        id: u32,
    },
    WeatherSetUnits {
        units: WeatherUnits,
    },
    /// The cities this may be the beginning of (a [`WeatherFoundReply`]).
    WeatherFind {
        text: String,
    },
    /// Opens a web page, or Settings.
    WeatherOpen {
        what: WeatherSite,
    },
}

impl Call for WeatherCall {
    fn namespace(&self) -> &'static str {
        "weather"
    }

    fn check(&self) -> Result<(), String> {
        match self {
            WeatherCall::WeatherFind { text } if text.chars().count() > MAX_TEXT => {
                Err("text too long".into())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherView {
    /// In the order they were added.
    pub places: Vec<WeatherPlace>,
    /// The one of them whose weather this is.
    pub shown: Option<u32>,
    pub units: WeatherUnits,
    pub now: Option<WeatherNow>,
    pub hours: Vec<WeatherHour>,
    pub days: Vec<WeatherDay>,
    /// "Updated today at 14:05". None as long as there was no forecast.
    pub updated: Option<String>,
    /// Whose time these are in, when that isn't the person's.
    pub zone: Option<String>,
    /// Why the forecast says nothing of now.
    pub stale: Option<String>,
    pub trouble: Option<WeatherTrouble>,
    /// How long until there is something else to show.
    pub next_ms: u32,
    pub source: WeatherSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherPlace {
    pub id: u32,
    pub name: String,
    pub country: String,
    /// The name, and the country when a bigger city has the same one: "London, Canada".
    pub called: String,
}

/// The reply to `WeatherFind`: the likeliest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherFoundReply {
    pub places: Vec<WeatherPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherNow {
    pub temperature: String,
    pub sky: Option<WeatherSky>,
    /// "0.4 mm until 15:00".
    pub rain: Option<String>,
    /// "12 km/h from the south-west".
    pub wind: Option<String>,
    pub humidity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherHour {
    pub time: String,
    pub sky: Option<WeatherSky>,
    pub temperature: String,
    /// None when it stays dry.
    pub rain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherDay {
    /// "Rest of today", "Tomorrow", "Friday 25 December".
    pub day: String,
    pub sky: Option<WeatherSky>,
    pub low: String,
    pub high: String,
    pub rain: Option<String>,
    pub wind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherSky {
    pub icon: WeatherIcon,
    pub words: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum WeatherIcon {
    Sun,
    Moon,
    SunCloud,
    MoonCloud,
    Cloud,
    Fog,
    Rain,
    Sleet,
    Snow,
    Thunder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum WeatherUnits {
    /// These three with °C and millimetres.
    Kmh,
    Ms,
    Mph,
    /// With miles per hour and inches.
    Fahrenheit,
}

/// Why there is no newer forecast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherTrouble {
    pub words: String,
    /// There is "Try again".
    pub again: bool,
    /// There is "Open Settings".
    pub settings: bool,
}

/// Where the forecast comes from, and what its licence asks to be shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct WeatherSource {
    pub name: String,
    pub credit: String,
    pub licence: String,
}

/// What `WeatherOpen` opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum WeatherSite {
    Source,
    Licence,
    Settings,
}
