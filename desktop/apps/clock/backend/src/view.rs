//! Clock's page: what it asks ([`ClockCall`]), shows ([`ClockView`]), hears ([`ClockEvent`]) and
//! gets back.
//!
//! The alarms and timers are the ringer's and come in its words, so Clock, the desktop and the
//! assistant always say the same. The stopwatch and the cities are the window's own. The page
//! keeps none of it: it shows the last view it got, and only counts on from it.

use plutos_app::Call;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The longest typed sentence, or beginning of a city's name, in characters.
pub const MAX_CLOCK_TEXT: usize = 200;
/// The longest name of an alarm or a timer, in characters.
pub const MAX_CLOCK_NAME: usize = 60;
/// The longest timer, in seconds.
pub const MAX_CLOCK_TIMER_S: u32 = 24 * 60 * 60;
/// Every day of the week, as bits.
pub const MAX_CLOCK_DAYS: u8 = 0b111_1111;

/// Clock's calls, all in the namespace `clock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum ClockCall {
    /// The page begins. The reply is everything it shows (a [`ClockView`]), and from now on it
    /// gets the event `clock` after every change and at each full minute.
    ClockState,
    /// "Try again": ask the ringer once more, which also starts it.
    ClockTryAgain,
    /// Do what this sentence asks for (a [`ClockSaidReply`]). One that isn't clear is refused in
    /// words, and nothing is set. An hour that could be in either half of the day is asked about
    /// in the reply; the same sentence with `half` is the answer.
    ClockSay {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        half: Option<ClockHalf>,
    },
    /// A new alarm, or with `id` a changed one (a [`ClockMadeReply`]). `days`: bit 0 is Monday;
    /// 0 is once.
    ClockSetAlarm {
        id: Option<u32>,
        hour: u8,
        minute: u8,
        days: u8,
        name: String,
        on: bool,
    },
    ClockSwitchAlarm {
        id: u32,
        on: bool,
    },
    ClockDeleteAlarm {
        id: u32,
    },
    /// A timer starts (a [`ClockMadeReply`]).
    ClockStartTimer {
        seconds: u32,
        name: String,
    },
    ClockPauseTimer {
        id: u32,
    },
    ClockResumeTimer {
        id: u32,
    },
    ClockStopTimer {
        id: u32,
    },
    /// Undo, for the alarm or timer that was deleted or stopped last.
    ClockPutBack {
        id: u32,
    },
    /// "Hear it": the chime, once.
    ClockHear,
    ClockStopwatch {
        press: ClockPress,
    },
    /// The cities this may be the beginning of (a [`ClockFoundReply`]).
    ClockFindCity {
        text: String,
    },
    /// A city joins the list, at the end or, for Undo, at this place.
    ClockAddCity {
        id: u32,
        at: Option<u8>,
    },
    ClockRemoveCity {
        id: u32,
    },
}

impl Call for ClockCall {
    fn namespace(&self) -> &'static str {
        "clock"
    }

    /// A time that exists, the seven days of the week, and short texts. The ringer checks them
    /// again.
    fn check(&self) -> Result<(), String> {
        let long = |text: &str, most: usize| text.chars().count() > most;
        match self {
            ClockCall::ClockSay { text, .. } | ClockCall::ClockFindCity { text }
                if long(text, MAX_CLOCK_TEXT) =>
            {
                Err("text too long".into())
            }
            ClockCall::ClockSetAlarm { name, .. } | ClockCall::ClockStartTimer { name, .. }
                if long(name, MAX_CLOCK_NAME) =>
            {
                Err("name too long".into())
            }
            ClockCall::ClockSetAlarm {
                hour, minute, days, ..
            } if *hour > 23 || *minute > 59 || *days > MAX_CLOCK_DAYS => Err("no such time".into()),
            ClockCall::ClockStartTimer { seconds, .. }
                if !(1..=MAX_CLOCK_TIMER_S).contains(seconds) =>
            {
                Err("no such timer".into())
            }
            _ => Ok(()),
        }
    }
}

/// Everything Clock shows: the reply to `ClockState`, and the event `clock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockView {
    /// The time here: "21:48", or "9:48 PM".
    pub time: String,
    /// "Thursday 17 December".
    pub date: String,
    /// Times are shown with AM and PM.
    pub h12: bool,
    pub ringer: ClockRinger,
    /// The sentence under the time: "Next alarm in 9 hours 12 minutes. Keep the lid open." Empty
    /// until the ringer has answered.
    pub sentence: String,
    /// The sentence is a warning.
    pub warn: bool,
    /// By the time of the day. With a ringer that is gone, what it said last.
    pub alarms: Vec<ClockAlarm>,
    /// In the order they were started.
    pub timers: Vec<ClockTimer>,
    pub stopwatch: ClockWatch,
    /// In the order they were added.
    pub cities: Vec<ClockCity>,
}

/// Whether something can ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum ClockRinger {
    /// It was asked and hasn't answered yet.
    Asked,
    Here,
    /// It doesn't answer: alarms can be seen but not changed, and there is "Try again".
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockAlarm {
    /// No timer has the same one.
    pub id: u32,
    pub hour: u8,
    pub minute: u8,
    /// "7:00", or "7:00 AM".
    pub time: String,
    /// "Weekdays", "Tomorrow" or "Snoozed until 7:10".
    pub when: String,
    /// The days it repeats on: bit 0 is Monday, bit 6 is Sunday. None of them is once.
    pub days: u8,
    /// The day a one-time alarm is for, while that is still to come: "Tomorrow", "Friday 25
    /// December". A change of its time keeps it.
    pub date: Option<String>,
    /// The person's own text, or nothing.
    pub name: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockTimer {
    pub id: u32,
    /// The person's own text, or nothing.
    pub name: String,
    /// "10 minute timer".
    pub label: String,
    /// "Ready at 21:56", or "Paused".
    pub when: String,
    pub paused: bool,
    pub length_s: u32,
    /// What was left when this was sent. Nothing: it rings.
    pub left_ms: u32,
}

/// The stopwatch when this was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockWatch {
    pub runs: bool,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
    /// How long each finished lap took, the first one first. The lap that runs has the rest.
    #[ts(type = "Array<number>")]
    pub laps: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockCity {
    pub id: u32,
    /// "London", with its country when it has a bigger namesake: "London, Canada".
    pub name: String,
    /// The time there.
    pub time: String,
    /// "Tomorrow, 5 hours 30 minutes ahead of you".
    pub apart: String,
}

/// A city to choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockFound {
    pub id: u32,
    pub name: String,
    pub country: String,
}

/// The reply to `ClockFindCity`: at most six, the likeliest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockFoundReply {
    pub cities: Vec<ClockFound>,
}

/// Which half of the day an hour that could be either is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum ClockHalf {
    Am,
    Pm,
}

/// What Clock asks when a typed hour could be in either half of the day: the question, and the
/// two times to choose from as the person reads them ("7:00 AM", "7:00 PM").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockWhich {
    pub question: String,
    pub am: String,
    pub pm: String,
}

/// The reply to `ClockSay`: the alarm or timer it made, or the question to answer first, when
/// nothing was set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockSaidReply {
    pub id: Option<u32>,
    pub which: Option<ClockWhich>,
}

/// The reply to `ClockSetAlarm` and `ClockStartTimer`: the alarm or timer it made or
/// changed. The view with it comes as an event, before or after this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct ClockMadeReply {
    pub id: u32,
}

/// A button of the stopwatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum ClockPress {
    Start,
    Stop,
    Lap,
    Reset,
}

/// What Clock tells its page on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/gen/")]
pub enum ClockEvent {
    /// After every change, whoever made it, and at each full minute.
    Clock(ClockView),
    /// `pikko-app clock --alarm <id>`, with the window open: show this alarm, ready to change.
    OpenAlarm { id: u32 },
}
