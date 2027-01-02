//! Events: a new version of an app, told in its maker's own words, and our own
//! collections. Nothing here is made up or asked for: the versions, dates and
//! notes are in the catalogue on this computer.

use pikko_appsrc::details::{Block, BlockKind};
use pikko_appsrc::{Details, Release};
use serde::Deserialize;

const DAY: i64 = 86_400;
/// How many days a version is news.
const DAYS_MAX: i64 = 30;
const WEEK: i64 = 7;

/// A group of apps that belong together, chosen by us. The file ships empty
/// until there is a real one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Collection {
    pub title: String,
    pub line: String,
    /// Flathub ids.
    pub apps: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shipped {
    collections: Vec<Collection>,
}

pub fn collections() -> Vec<Collection> {
    serde_json::from_str::<Shipped>(include_str!("collections.json"))
        .map(|s| s.collections)
        .unwrap_or_default()
}

/// An app's newest version, with its day and what its maker says is new.
pub struct Event<'a> {
    pub app: &'a Details,
    pub release: &'a Release,
    pub date_unix: i64,
    /// In the last 7 days.
    pub week: bool,
    pub line: &'a str,
}

/// The first point of the notes. Without points, the first line that isn't
/// only the start of a list ("Changes:").
fn line(notes: &[Block]) -> Option<&str> {
    let item = notes.iter().find(|b| b.kind == BlockKind::Item);
    let said = || {
        let mut text = notes.iter().filter(|b| b.kind == BlockKind::Text);
        text.find(|b| !b.text.ends_with(':'))
    };
    item.or_else(said).map(|b| b.text.as_str())
}

/// The app's newest version, if it is news. A version without a date, with one
/// still to come, or without notes is left out, and no older one takes its
/// place: that isn't what people would get.
fn event(app: &Details, now: i64) -> Option<Event<'_>> {
    let release = app.releases.first()?;
    let date_unix = release.date_unix?;
    let days = now.div_euclid(DAY) - date_unix.div_euclid(DAY);
    if date_unix > now || days > DAYS_MAX {
        return None;
    }
    Some(Event {
        app,
        release,
        date_unix,
        week: days <= WEEK,
        line: line(&release.notes)?,
    })
}

/// The newest first; those of one day stay in the order given.
pub fn events<'a>(apps: impl Iterator<Item = &'a Details>, now: i64) -> Vec<Event<'a>> {
    let mut all: Vec<Event> = apps.filter_map(|d| event(d, now)).collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.date_unix.div_euclid(DAY)));
    all
}
