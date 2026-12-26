//! The fixed registry of typed tools the assistant may use.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub tool: String,
    pub args: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionPlan {
    pub action: String,
    /// Plain words, shown to the user.
    pub summary: String,
    pub details: Vec<String>,
    pub needs_undo: bool,
    /// The words on the approve button, when something clearer than the default fits.
    #[serde(default)]
    pub approve_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    /// `result` is what the tool produced for whoever asked (an app that used
    /// `Invoke`); it is `None` for tools that only change something.
    Done {
        message: String,
        #[serde(default)]
        result: Option<Value>,
    },
    Refused {
        message: String,
    },
}

/// What a tool may know about this call when it decides how careful to be.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolContext {
    /// True when work done for this call would be sent to the cloud.
    pub will_use_cloud: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("{0}")]
    BadArgs(String),
    #[error("{0}")]
    Failed(String),
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// The permission action this tool falls under, such as `display.brightness`.
    fn action(&self) -> &'static str;
    /// JSON schema of the arguments (the `parameters` object).
    fn schema(&self) -> Value;
    /// True if the tool returns text from outside (web pages, files, email).
    /// Everything proposed after it in the same request needs the user's OK.
    fn reads_untrusted(&self) -> bool {
        false
    }
    /// True for the rare action that can't be taken back. It always asks first,
    /// takes no snapshot, and must say so plainly in its summary.
    fn irreversible(&self) -> bool {
        false
    }
    /// True for a tool that only reads: it never changes anything, so it is
    /// never held for a yes, takes no snapshot and leaves no change record.
    fn read_only(&self) -> bool {
        false
    }
    /// True when what it changes is taken back in its own place (an alarm is
    /// switched off in Clock). It takes no snapshot, also when it asks first.
    fn own_undo(&self) -> bool {
        false
    }
    /// False for a tool that only the fixed phrases use. A model isn't
    /// offered it and can't run it.
    fn for_model(&self) -> bool {
        true
    }
    /// One plain sentence describing the tool to the model.
    fn description(&self) -> &'static str {
        ""
    }
    /// A stricter action this one call falls under, if any (for example a
    /// tool that normally just runs raises itself to `online.send` when this
    /// call would send text to the cloud). The executor uses the stricter tier
    /// of [`action`](Self::action) and this one.
    fn raise_action(&self, _args: &Value, _ctx: &ToolContext) -> Option<&'static str> {
        None
    }
    /// The places this call would change, as the model gave them, when the
    /// tool can say. A run with a grant only runs a change by itself when
    /// every one of them is inside the grant; `None` (the default) means the
    /// tool cannot say where it works, so the call asks.
    fn grant_paths(&self, _args: &Value) -> Option<Vec<String>> {
        None
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError>;
    async fn apply(&self, plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError>;
    /// [`plan`](Self::plan), with the exact thing the yes is for when the
    /// words can't name it (one version of an app). The executor keeps it with
    /// the question and gives it to [`apply_pinned`](Self::apply_pinned) and to
    /// nobody else; it never comes from the caller.
    async fn plan_pinned(&self, args: &Value) -> Result<(ActionPlan, Option<String>), ToolError> {
        Ok((self.plan(args).await?, None))
    }
    async fn apply_pinned(
        &self,
        plan: &ActionPlan,
        args: &Value,
        _pin: Option<&str>,
    ) -> Result<Outcome, ToolError> {
        self.apply(plan, args).await
    }
}

#[derive(Default)]
pub struct Registry {
    tools: Vec<Box<dyn Tool>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        assert!(
            !tool.name().contains("__"),
            "tool names must not contain \"__\": {}",
            tool.name()
        );
        self.tools.push(tool);
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }

    /// The action names of the registered tools, for checking permission names.
    pub fn actions(&self) -> Vec<&'static str> {
        self.tools.iter().map(|t| t.action()).collect()
    }

    /// Tool definitions in OpenAI tool-call format, for a model.
    pub fn schemas(&self) -> Vec<Value> {
        self.tools
            .iter()
            .filter(|t| t.for_model())
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": wire_name(t.name()),
                        "description": t.description(),
                        "parameters": t.schema(),
                    }
                })
            })
            .collect()
    }
}

/// Tool name as sent to the model. OpenAI-compatible APIs (OpenRouter included)
/// only accept `^[a-zA-Z0-9_-]{1,64}$`, so the dots in our names become `__`.
pub fn wire_name(name: &str) -> String {
    name.replace('.', "__")
}

/// Inverse of [`wire_name`]: the name a model sends back, mapped to our tool name.
pub fn from_wire_name(name: &str) -> String {
    name.replace("__", ".")
}
