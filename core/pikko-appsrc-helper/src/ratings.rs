//! Star ratings, from the Open Desktop Ratings Service that GNOME runs.
//!
//! Its one list of every app is fetched whole, so the service never learns
//! which app is being looked at. Only the counts are used: no review text.
//! An app's rating is the one under exactly its own id. Ids that only look
//! alike are never joined.

use crate::web::{Answer, Ask, RATINGS, Web};
use pikko_appsrc::{Source, SourceError};
use serde_json::{Value, json};

const URL: &str = "https://odrs.gnome.org/1.0/reviews/api/ratings";
/// The service's own copies are days old; asking daily would bring nothing new.
const FRESH_SECS: i64 = 3 * 86_400;
/// With fewer ratings than this no average is shown: at 30 it is right to
/// about a quarter of a star. The Charts page says this number too.
pub const RATINGS_MIN: u64 = 30;
/// A count above this is nonsense, and could overflow a sum.
const COUNT_MAX: u64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rating {
    pub average: f64,
    pub count: u64,
}

impl Rating {
    pub fn json(&self) -> Value {
        json!({"average": self.average, "count": self.count})
    }
}

/// The five counts of one app, or none when any of them is wrong. Its `total`
/// isn't used, and neither is `star0`, which is no rating.
fn counted(v: &Value) -> Option<Rating> {
    let (mut sum, mut count) = (0, 0);
    for stars in 1..=5u64 {
        let n = v[format!("star{stars}").as_str()].as_u64()?;
        if n > COUNT_MAX {
            return None;
        }
        sum += stars * n;
        count += n;
    }
    (count > 0).then(|| Rating {
        average: sum as f64 / count as f64,
        count,
    })
}

/// Every app's star counts.
pub struct Ratings(Answer);

impl Ratings {
    pub fn load(web: &Web) -> Result<Ratings, SourceError> {
        web.json(&Ask {
            source: Source::Flatpak,
            url: URL,
            key: "ratings",
            fresh: &|_, age| age < FRESH_SECS,
            good: &|v| {
                v.as_object()
                    .is_some_and(|m| m.values().any(|a| counted(a).is_some()))
            },
            limits: RATINGS,
        })
        .map(Ratings)
    }

    /// It is an old copy, as the service didn't answer.
    pub fn old(&self) -> bool {
        self.0.old
    }

    pub fn of(&self, id: &str) -> Option<Rating> {
        counted(self.0.value.get(id)?).filter(|r| r.count >= RATINGS_MIN)
    }
}
