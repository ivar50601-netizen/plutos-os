//! Where the person is, and where their calendars are kept.

use chrono_tz::Tz;
use std::path::{Path, PathBuf};

/// The person's time zone, by the same rules as chrono's `Local`: `TZ`, else the system's.
pub fn zone() -> Tz {
    std::env::var("TZ")
        .ok()
        .and_then(|name| name.trim_start_matches(':').parse().ok())
        .or_else(|| iana_time_zone::get_timezone().ok()?.parse().ok())
        .unwrap_or(Tz::UTC)
}

/// `data_home`: `$XDG_DATA_HOME`.
pub fn folder(data_home: Option<&str>, home: &Path) -> PathBuf {
    let data = match data_home {
        Some(dir) if Path::new(dir).is_absolute() => PathBuf::from(dir),
        _ => home.join(".local/share"),
    };
    data.join("pikko/calendar")
}
