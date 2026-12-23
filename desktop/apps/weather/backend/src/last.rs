//! The last forecast of a place, and when its source may be asked again.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use crate::forecast::Forecast;
use crate::met;

const VERSION: u32 = 1;

/// A reply holds this long at least, and at most, whatever it says.
const LEAST: TimeDelta = TimeDelta::minutes(10);
const MOST: TimeDelta = TimeDelta::days(1);
/// For a reply that doesn't say.
const UNSAID: TimeDelta = TimeDelta::hours(1);

/// How long the source is left alone the first time it doesn't answer, is in trouble, and turns us
/// down. Each further time in a row it is twice as long.
const NO_ANSWER: TimeDelta = TimeDelta::minutes(1);
const IN_TROUBLE: TimeDelta = TimeDelta::minutes(10);
const REFUSED: TimeDelta = TimeDelta::hours(1);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Last {
    version: u32,
    pub forecast: Forecast,
    /// When the source last gave this forecast, or said that there is no newer one.
    pub checked: DateTime<Utc>,
    /// It isn't asked again before this.
    pub until: DateTime<Utc>,
    /// The reply's `Last-Modified`, to be handed back as it came.
    pub changed: Option<String>,
}

impl Last {
    /// None when it isn't ours, or another Plutos wrote it: it is asked for anew.
    pub fn read(json: &[u8]) -> Option<Last> {
        let last: Last = serde_json::from_slice(json).ok()?;
        (last.version == VERSION).then_some(last)
    }

    /// Whether the source may be asked for a newer one. A clock that was set back doesn't stop it.
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        now >= self.until || now + LEAST < self.checked
    }
}

/// What counts of a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub date: Option<String>,
    pub expires: Option<String>,
    pub changed: Option<String>,
    pub body: Vec<u8>,
}

/// Why there was no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Offline,
    NoAnswer,
    /// It answered with what can't be a forecast.
    NoUse,
}

/// The first time that the source is left alone after a reply without a forecast, and why, for the
/// log.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub time: TimeDelta,
    pub why: String,
}

/// The source is left alone for a while.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rest {
    version: u32,
    since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub why: Trouble,
    /// How many times in a row there was no forecast.
    times: u32,
}

impl Rest {
    /// `first`: how long, were it the first time.
    pub fn new(
        (first, why): (TimeDelta, Trouble),
        before: Option<&Rest>,
        now: DateTime<Utc>,
        spread: TimeDelta,
    ) -> Rest {
        let times = before.map_or(0, |rest| rest.times).saturating_add(1);
        let most = match why {
            Trouble::Busy => MOST,
            _ => TimeDelta::hours(1),
        };
        let long = (first * (1 << (times - 1).min(12))).min(most);
        Rest {
            version: VERSION,
            since: now,
            until: now + long + spread,
            why,
            times,
        }
    }

    pub fn read(json: &[u8]) -> Option<Rest> {
        let rest: Rest = serde_json::from_slice(json).ok()?;
        (rest.version == VERSION).then_some(rest)
    }

    /// A clock that was set back since doesn't make it longer.
    pub fn holds(&self, now: DateTime<Utc>) -> bool {
        now < self.until && self.since <= now + LEAST
    }

    /// Only that the source turned us down counts after a restart.
    pub fn is_kept(&self) -> bool {
        self.why == Trouble::Busy
    }
}

impl Fault {
    pub fn rest(self) -> (TimeDelta, Trouble) {
        match self {
            Fault::Offline => (NO_ANSWER, Trouble::Offline),
            Fault::NoAnswer => (NO_ANSWER, Trouble::NoAnswer),
            Fault::NoUse => (REFUSED, Trouble::Busy),
        }
    }
}

/// What a reply means for a place with this `before`. `spread` keeps computers from asking all at
/// once.
pub fn hear(
    reply: &Reply,
    before: Option<&Last>,
    now: DateTime<Utc>,
    spread: TimeDelta,
) -> Result<Last, Refusal> {
    let until = now + holds(reply) + spread;
    match (reply.status, before) {
        (200 | 203, _) => {
            let forecast = met::read(&reply.body).map_err(|why| Refusal { time: REFUSED, why })?;
            Ok(Last {
                version: VERSION,
                forecast,
                checked: now,
                until,
                changed: reply.changed.clone(),
            })
        }
        (304, Some(before)) => Ok(Last {
            checked: now,
            until,
            ..before.clone()
        }),
        (status, _) => Err(Refusal {
            time: if status >= 500 { IN_TROUBLE } else { REFUSED },
            why: format!("the answer was {status}"),
        }),
    }
}

/// Counted from the reply's own time: this computer's clock may be wrong.
fn holds(reply: &Reply) -> TimeDelta {
    let read = |time: &Option<String>| DateTime::parse_from_rfc2822(time.as_deref()?).ok();
    match (read(&reply.expires), read(&reply.date)) {
        (Some(until), Some(sent)) => (until - sent).clamp(LEAST, MOST),
        _ => UNSAID,
    }
}

/// Why there is no newer forecast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    DeviceOnly,
    /// Whether "This device only" is on can't be told, so it counts as on.
    CantTell,
    Offline,
    NoAnswer,
    /// It answered with something else, and is left alone for a while.
    Busy,
    /// There is a newer one, but only until Weather is closed.
    NotSaved,
}

impl Trouble {
    pub fn words(self) -> String {
        let source = met::NAME;
        match self {
            Trouble::DeviceOnly => {
                "This device only is on, so Weather doesn't ask for a forecast. \
                 You can turn it off in Settings, under AI & privacy."
                    .to_owned()
            }
            Trouble::CantTell => "Weather couldn't check if This device only is on, so it didn't \
                 ask for a forecast. Try again in a moment."
                .to_owned(),
            Trouble::Offline => {
                "You're offline. The next forecast comes when you're connected again.".to_owned()
            }
            Trouble::NoAnswer => format!("{source} didn't answer. Try again in a moment."),
            Trouble::Busy => {
                format!("{source} has no forecast to give right now. Weather asks again later.")
            }
            Trouble::NotSaved => "Weather couldn't save this forecast, so it won't be here when \
                 you're offline. The disk may be full."
                .to_owned(),
        }
    }

    /// Whether asking again now can help.
    pub fn can_try_again(self) -> bool {
        matches!(
            self,
            Trouble::CantTell | Trouble::Offline | Trouble::NoAnswer
        )
    }
}
