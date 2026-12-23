//! The units a forecast is shown in: four sets, each of which some countries use.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    /// °C, km/h and millimetres.
    #[default]
    Kmh,
    /// °C, m/s and millimetres.
    Ms,
    /// °C, mph and millimetres.
    Mph,
    /// °F, mph and inches.
    Fahrenheit,
}

impl Units {
    /// What people in `country` expect of a forecast, after the Unicode CLDR's unit preferences.
    pub fn of(country: &str) -> Units {
        match country {
            "Bahamas" | "Belize" | "Cayman Islands" | "Palau" | "Puerto Rico" | "United States" => {
                Units::Fahrenheit
            }
            "United Kingdom" => Units::Mph,
            "China" | "Denmark" | "Finland" | "Japan" | "Norway" | "Poland" | "Russia"
            | "South Korea" | "Sweden" => Units::Ms,
            _ => Units::Kmh,
        }
    }

    /// "21°", "−3°".
    pub fn temperature(self, celsius: f64) -> String {
        let t = match self {
            Units::Fahrenheit => celsius * 1.8 + 32.0,
            _ => celsius,
        };
        let t = t.round() as i64;
        let sign = if t < 0 { "\u{2212}" } else { "" };
        format!("{sign}{}°", t.abs())
    }

    /// "12 km/h", from metres per second.
    pub fn wind(self, speed: f64) -> String {
        match self {
            Units::Kmh => format!("{:.0} km/h", speed * 3.6),
            Units::Ms => format!("{speed:.0} m/s"),
            Units::Mph | Units::Fahrenheit => format!("{:.0} mph", speed * 2.236_936),
        }
    }

    /// "0.4 mm" or "0.02 in", from millimetres. None when that is too little to say.
    pub fn rain(self, millimetres: f64) -> Option<String> {
        if millimetres < 0.05 {
            return None;
        }
        Some(match self {
            Units::Fahrenheit => format!("{:.2} in", (millimetres / 25.4).max(0.01)),
            _ if millimetres < 9.95 => format!("{millimetres:.1} mm"),
            _ => format!("{millimetres:.0} mm"),
        })
    }

    pub fn no_rain(self) -> &'static str {
        match self {
            Units::Fahrenheit => "0 in",
            _ => "0 mm",
        }
    }
}
