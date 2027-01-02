use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{int_arg, run_argv, tool_error};
use crate::platform::Platform;
use crate::tool::{ActionPlan, Outcome, Registry, Tool, ToolError};
use crate::undo::CommandRunner;

const ACTION: &str = "audio.volume";
const ALREADY_LOUDEST: &str = "Your volume is already as loud as it goes";
/// The one detail line of a plan that changes nothing: a flag the tool reads
/// back in `changes_nothing`, not text it matches.
const NO_CHANGE: &str = "no change";

pub fn register(reg: &mut Registry, platform: Platform, runner: Arc<dyn CommandRunner>) {
    reg.register(Box::new(SetVolume {
        platform,
        runner: runner.clone(),
    }));
    reg.register(Box::new(AdjustVolume {
        platform,
        runner: runner.clone(),
    }));
    reg.register(Box::new(Mute { platform, runner }));
}

fn plan_for(summary: String) -> ActionPlan {
    ActionPlan {
        action: ACTION.into(),
        summary,
        details: vec![],
        needs_undo: false,
        approve_label: None,
    }
}

fn volume_plan(percent: i64) -> ActionPlan {
    plan_for(format!("Set volume to {percent}%"))
}

async fn apply_percent(
    platform: Platform,
    runner: &Arc<dyn CommandRunner>,
    plan: &ActionPlan,
) -> Result<Outcome, ToolError> {
    if plan.details.first().map(String::as_str) == Some(NO_CHANGE) {
        return Ok(Outcome::Done {
            message: "It's already as loud as it goes.".into(),
            result: None,
        });
    }
    let p: u32 = plan
        .summary
        .rsplit(' ')
        .next()
        .and_then(|s| s.trim_end_matches('%').parse().ok())
        .ok_or_else(|| ToolError::Failed("I lost track of the volume".into()))?;
    run_argv(runner, platform.volume_set(p))
        .await
        .map_err(|e| tool_error(platform, e, None))?;
    Ok(Outcome::Done {
        message: plan.summary.clone(),
        result: None,
    })
}

struct SetVolume {
    platform: Platform,
    runner: Arc<dyn CommandRunner>,
}

#[async_trait]
impl Tool for SetVolume {
    fn name(&self) -> &'static str {
        "audio.set_volume"
    }
    fn action(&self) -> &'static str {
        ACTION
    }
    fn description(&self) -> &'static str {
        "Set the sound volume to a percentage."
    }
    fn schema(&self) -> Value {
        json!({"type":"object","properties":{"percent":{"type":"integer","minimum":0,"maximum":100}},"required":["percent"]})
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let p = int_arg(args, "percent", "how loud you want the sound")?;
        Ok(volume_plan(p.clamp(0, 100)))
    }
    async fn apply(&self, plan: &ActionPlan, _args: &Value) -> Result<Outcome, ToolError> {
        apply_percent(self.platform, &self.runner, plan).await
    }
}

struct AdjustVolume {
    platform: Platform,
    runner: Arc<dyn CommandRunner>,
}

#[async_trait]
impl Tool for AdjustVolume {
    fn name(&self) -> &'static str {
        "audio.adjust_volume"
    }
    fn action(&self) -> &'static str {
        ACTION
    }
    fn description(&self) -> &'static str {
        "Make the sound louder or quieter by a number of percentage points."
    }
    fn schema(&self) -> Value {
        json!({"type":"object","properties":{"delta":{"type":"integer","minimum":-100,"maximum":100}},"required":["delta"]})
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let delta = int_arg(
            args,
            "delta",
            "how much louder or quieter you want the sound",
        )?;
        let out = run_argv(&self.runner, self.platform.volume_get())
            .await
            .map_err(|e| {
                tool_error(
                    self.platform,
                    e,
                    Some("I couldn't read the current volume."),
                )
            })?;
        let current: i64 = self
            .platform
            .parse_volume(&out)
            .map(|(p, _)| i64::from(p))
            .ok_or_else(|| ToolError::Failed("I couldn't read the current volume.".into()))?;
        let delta = delta.clamp(-100, 100);
        // Linux lets the sound go past 100%: asking for more never lowers it,
        // and asking for less steps down from where it is.
        if delta > 0 && current >= 100 {
            let mut plan = plan_for(format!("{ALREADY_LOUDEST} ({current}%)"));
            plan.details = vec![NO_CHANGE.into()];
            return Ok(plan);
        }
        let target = if delta > 0 {
            (current + delta).min(100)
        } else {
            (current + delta).max(0)
        };
        Ok(volume_plan(target))
    }
    fn changes_nothing(&self, plan: &ActionPlan) -> bool {
        plan.details.first().map(String::as_str) == Some(NO_CHANGE)
    }
    async fn apply(&self, plan: &ActionPlan, _args: &Value) -> Result<Outcome, ToolError> {
        apply_percent(self.platform, &self.runner, plan).await
    }
}

struct Mute {
    platform: Platform,
    runner: Arc<dyn CommandRunner>,
}

#[async_trait]
impl Tool for Mute {
    fn name(&self) -> &'static str {
        "audio.mute"
    }
    fn action(&self) -> &'static str {
        ACTION
    }
    fn description(&self) -> &'static str {
        "Mute or unmute the sound."
    }
    fn schema(&self) -> Value {
        json!({"type":"object","properties":{"on":{"type":"boolean"}},"required":["on"]})
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let on = args.get("on").and_then(Value::as_bool).ok_or_else(|| {
            ToolError::BadArgs("I need to know whether to mute or unmute.".into())
        })?;
        Ok(plan_for(
            if on {
                "Mute the sound"
            } else {
                "Turn the sound back on"
            }
            .into(),
        ))
    }
    async fn apply(&self, plan: &ActionPlan, _args: &Value) -> Result<Outcome, ToolError> {
        let on = plan.summary == "Mute the sound";
        run_argv(&self.runner, self.platform.mute_set(on))
            .await
            .map_err(|e| tool_error(self.platform, e, None))?;
        Ok(Outcome::Done {
            message: plan.summary.clone(),
            result: None,
        })
    }
}
