//! `clock.*`: alarms and timers. `pikko-ringer` keeps them; see [`crate::clock`].
//!
//! The model is offered `clock.set`, `clock.stop` and `clock.cancel`. The rest is only for the
//! fixed phrases: it never asks for the list, so it never gets one. Apps and other agents can ask
//! for none of them (they aren't in `INVOCABLE`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::clock::{Clock, One, RingerError, TurnOff, which_one};
use crate::ipc::{ClockKind, ClockRow};
use crate::tool::{ActionPlan, Outcome, Registry, Tool, ToolError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Set,
    Stop,
    Cancel,
    Snooze,
    TurnOff,
    List,
}

const ALL: [Does; 6] = [
    Does::Set,
    Does::Stop,
    Does::Cancel,
    Does::Snooze,
    Does::TurnOff,
    Does::List,
];

struct ClockTool {
    does: Does,
    clock: Arc<Clock>,
}

pub fn register(reg: &mut Registry, clock: &Arc<Clock>) {
    for does in ALL {
        reg.register(Box::new(ClockTool {
            does,
            clock: clock.clone(),
        }));
    }
}

fn args<T: for<'a> Deserialize<'a>>(args: &Value) -> Result<T, ToolError> {
    T::deserialize(args)
        .map_err(|_| ToolError::BadArgs("I need to know which alarm or timer you mean.".into()))
}

#[derive(Deserialize)]
struct Sentence {
    sentence: String,
}

#[derive(Deserialize)]
struct Cancel {
    what: ClockKind,
    which: String,
}

#[derive(Deserialize)]
struct Kind {
    what: Option<ClockKind>,
}

#[derive(Deserialize)]
struct List {
    what: Option<ClockKind>,
    /// Only these, to ask which one is meant.
    these: Option<Vec<One>>,
}

fn words(e: RingerError) -> ToolError {
    ToolError::Failed(e.to_string())
}

/// "Turn off the 7:00 alarm", "Stop the 10 minute timer".
fn turn_off(one: &One, stop_only: bool) -> String {
    let verb = match one.kind {
        ClockKind::Alarm if !stop_only => "Turn off",
        _ => "Stop",
    };
    format!("{verb} {}", one.called())
}

impl ClockTool {
    /// The one alarm or timer a model means. It is never guessed: without a match, or with several,
    /// the person is asked to say it themselves.
    async fn meant(&self, c: &Cancel) -> Result<One, ToolError> {
        let kind = match c.what {
            ClockKind::Alarm => "alarm",
            ClockKind::Timer => "timer",
        };
        let mut found: Vec<ClockRow> = self.clock.find(c.what, &c.which).await.map_err(words)?;
        if found.len() > 1 {
            return Err(ToolError::Failed(which_one(found).words()));
        }
        let row = found.pop().ok_or_else(|| {
            ToolError::Failed(format!(
                "I couldn't find that {kind}. Ask me “what {kind}s do I have” to see them."
            ))
        })?;
        Ok(One::of(&row))
    }
}

impl ClockTool {
    fn tool_name(&self) -> &'static str {
        match self.does {
            Does::Set => "clock.set",
            Does::Stop => "clock.stop",
            Does::Cancel => "clock.cancel",
            Does::Snooze => "clock.snooze",
            Does::TurnOff => "clock.turn_off",
            Does::List => "clock.list",
        }
    }
}

#[async_trait]
impl Tool for ClockTool {
    fn name(&self) -> &'static str {
        self.tool_name()
    }
    fn action(&self) -> &'static str {
        self.tool_name()
    }
    fn for_model(&self) -> bool {
        matches!(self.does, Does::Set | Does::Stop | Does::Cancel)
    }
    fn read_only(&self) -> bool {
        self.does == Does::List
    }
    fn own_undo(&self) -> bool {
        true
    }
    fn description(&self) -> &'static str {
        match self.does {
            Does::Set => {
                "Set an alarm, a timer or a reminder that rings. Pass one short English sentence, such as \"wake me at 7:30 every weekday\", \"set an alarm for 18:00 tomorrow called dentist\" or \"set a timer for 10 minutes for rice\"."
            }
            Does::Stop => "Stop the alarm or timer that is ringing now. Not for music.",
            Does::Cancel => {
                "Switch off an alarm, or stop a running timer. `which` is its time, its length or its name, in the person's own words. You can't see what is set: if you don't know which one they mean, ask them, and if they want to see their alarms, tell them to ask \"what alarms do I have\"."
            }
            Does::Snooze | Does::TurnOff | Does::List => "",
        }
    }
    fn schema(&self) -> Value {
        let what = json!({ "type": "string", "enum": ["alarm", "timer"] });
        match self.does {
            Does::Set => json!({
                "type": "object",
                "properties": { "sentence": { "type": "string" } },
                "required": ["sentence"],
                "additionalProperties": false
            }),
            Does::Cancel => json!({
                "type": "object",
                "properties": { "what": what, "which": { "type": "string" } },
                "required": ["what", "which"],
                "additionalProperties": false
            }),
            _ => json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        }
    }

    async fn plan(&self, given: &Value) -> Result<ActionPlan, ToolError> {
        let summary = match self.does {
            Does::Set => {
                let said: Sentence = args(given)?;
                let r = self.clock.read(&said.sentence).await.map_err(words)?;
                match (r.alarm, r.when.as_str()) {
                    (true, "") => format!("Set an alarm for {}", r.title),
                    (true, when) => format!("Set an alarm for {}, {when}", r.title),
                    (false, _) => format!("Start a {}", r.title),
                }
            }
            Does::Stop => {
                let kind: Kind = args(given)?;
                let stops = self.clock.stops(kind.what).await.map_err(words)?;
                format!("Stop {stops}")
            }
            Does::Cancel => turn_off(&self.meant(&args(given)?).await?, false),
            Does::Snooze => "Snooze the alarm".to_owned(),
            Does::TurnOff => {
                let t: TurnOff = args(given)?;
                turn_off(&t.one, t.stop_only)
            }
            Does::List => "Look at the alarms and timers".to_owned(),
        };
        Ok(ActionPlan {
            action: self.action().into(),
            summary,
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }

    async fn apply(&self, _plan: &ActionPlan, given: &Value) -> Result<Outcome, ToolError> {
        let answer = match self.does {
            Does::Set => {
                let said: Sentence = args(given)?;
                self.clock.set(&said.sentence).await
            }
            Does::Stop => {
                let kind: Kind = args(given)?;
                self.clock.stop(kind.what).await
            }
            Does::Cancel => {
                let one = self.meant(&args(given)?).await?;
                self.clock.turn_off(&one, false).await
            }
            Does::Snooze => self.clock.snooze().await,
            Does::TurnOff => {
                let t: TurnOff = args(given)?;
                self.clock.turn_off(&t.one, t.stop_only).await
            }
            Does::List => {
                let list: List = args(given)?;
                self.clock.list(list.what, list.these.as_deref()).await
            }
        };
        let answer = answer.map_err(words)?;
        Ok(Outcome::Done {
            message: answer.words(),
            result: (!answer.rows.is_empty()).then(|| json!(answer)),
        })
    }
}
