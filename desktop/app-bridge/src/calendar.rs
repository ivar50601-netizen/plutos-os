//! Calendar's page: what it shows, sends and hears. A day is "2026-12-23" and a time is minutes
//! since midnight, both on the person's own clock.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A month's grid.
pub const MAX_CALENDAR_DAYS: u8 = 42;
/// The longest of each, in characters.
pub const MAX_CALENDAR_TITLE: usize = 500;
pub const MAX_CALENDAR_PLACE: usize = 1_000;
pub const MAX_CALENDAR_NOTES: usize = 12_000;
pub const MAX_CALENDAR_ID: usize = 2_000;
pub const MAX_CALENDAR_REMINDERS: usize = 50;
pub const MAX_CALENDAR_ZONE: usize = 100;

/// The reply to `CalendarView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarView {
    pub today: String,
    pub now: u16,
    /// Times are shown with AM and PM.
    pub h12: bool,
    /// The time zone of all days and times here: "Asia/Kolkata".
    pub zone: String,
    /// By their start.
    pub events: Vec<CalendarItem>,
}

/// One time an event is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarItem {
    /// Which event, and which of its repeats.
    pub id: String,
    pub title: String,
    pub all_day: bool,
    /// The first and the last day it is on.
    pub first: String,
    pub last: String,
    /// On the first day.
    pub start: u16,
    /// On the last day: 1440 for its midnight.
    pub end: u16,
    /// "14:30", or nothing for a whole day.
    pub time: String,
    /// "14:30 to 15:00", or "All day".
    pub when: String,
}

/// The reply to `CalendarEvent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarDetails {
    /// "Thursday 17 December, 14:30 to 15:00".
    pub when: String,
    /// The same on a 12-hour clock: "Thursday 17 December, 2:30 PM to 3:00 PM". The page shows
    /// the one for the clock it has now, so details that stay open follow a switch.
    pub when_h12: String,
    /// "Every week, until 17 December 2027". Nothing for one that doesn't repeat.
    pub repeats: String,
    /// It repeats in a way that can't be shown: it can be deleted, but not changed.
    pub fixed: bool,
    /// All of it, from its first time.
    pub event: CalendarDraft,
    /// This time alone, for one that repeats.
    pub once: Option<CalendarDraft>,
}

/// An event as its form has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarDraft {
    pub title: String,
    pub all_day: bool,
    pub first: String,
    pub last: String,
    pub start: u16,
    pub end: u16,
    pub place: String,
    pub notes: String,
    pub repeat: CalendarRepeat,
    /// The last day it may repeat on.
    pub until: Option<String>,
    /// Minutes before the start.
    pub reminders: Vec<u32>,
    /// The time zone its days and times are in.
    pub zone: String,
}

/// The open form as typed so far, for `CalendarKeep`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarForm {
    /// Nothing for a new event.
    pub id: Option<String>,
    pub once: bool,
    pub draft: CalendarDraft,
}

/// The reply to `CalendarKept`: the form that was open when Calendar was closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarKept {
    pub id: Option<String>,
    pub once: bool,
    pub draft: CalendarDraft,
    /// How it repeats, in words.
    pub repeats: String,
    /// The event as it is saved.
    pub was: Option<CalendarDraft>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum CalendarRepeat {
    Never,
    Daily,
    Weekdays,
    Weekly,
    TwoWeeks,
    Monthly,
    Yearly,
    /// Its own way, which the form can keep but not make.
    Other,
}

/// The reply to `CalendarSave`: where the event is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarSaved {
    pub id: String,
    pub day: String,
}

/// The reply to `CalendarImport` and `CalendarOpened`: what Add would add. Nothing is added
/// until the page sends `CalendarAdd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarPreview {
    /// "Add 12 events to your calendar? 1 event couldn't be read."
    pub message: String,
    /// The first of the events Add would add.
    pub events: Vec<CalendarPreviewItem>,
    /// How many more Add would add than are listed.
    pub more: u32,
    /// How many Add would add: none, and there is no Add.
    pub adds: u32,
}

/// One event of a [`CalendarPreview`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarPreviewItem {
    pub title: String,
    /// "Thursday 24 December, 17:30 to 19:30"
    pub when: String,
    /// The same on a 12-hour clock: "Thursday 24 December, 5:30 PM to 7:30 PM". The page shows
    /// the one for the clock it has now, so a preview that stays open follows a switch.
    pub when_h12: String,
}

/// The reply to `CalendarAdd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalendarImported {
    /// "Added 12 events. 1 event couldn't be read."
    pub message: String,
    pub added: u32,
    /// A day with one of the new events: the next one, else the last.
    pub day: Option<String>,
}

/// What the host tells the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum CalendarNews {
    /// The time zone, or how times are shown, changed.
    CalendarChanged,
    /// Files were opened with Calendar: `CalendarOpened` takes them.
    CalendarOpened,
}
