//! One connector tool in the registry: `connector.<id>.<slug>`.
//!
//! It goes through the same executor as every other tool. It counts as one
//! that can't be undone, so every call asks (no snapshot), and as one that
//! reads text from outside, so whatever comes after it asks too. Its result
//! is the server's word: shown to the person, fenced for a model.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value};

use super::Shared;
use super::audit::Outcome as Audited;
use crate::ipc::ConnectorKind;
use crate::tool::{ActionPlan, Outcome, Tool, ToolError};

/// The largest arguments sent.
pub const ARGS_MAX: usize = 64 * 1024;
/// The most of a result anyone sees.
pub const RESULT_MAX: usize = 16 * 1024;
/// How much of one argument the question shows.
const DETAIL_MAX: usize = 200;
const DETAILS_MAX: usize = 20;

pub struct ConnectorTool {
    pub(super) shared: Arc<Shared>,
    pub(super) connector: String,
    pub(super) connector_name: String,
    /// The server's own name for the tool.
    pub(super) mcp_name: String,
    pub(super) title: String,
    pub(super) name: String,
    pub(super) action: String,
    pub(super) description: String,
    pub(super) schema: Value,
    pub(super) kind: ConnectorKind,
    pub(super) fingerprint: String,
}

fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

impl ConnectorTool {
    fn audit(&self, outcome: Audited, sent: usize, got: usize) {
        self.shared.audit.write(
            &self.connector,
            &self.mcp_name,
            self.kind,
            outcome,
            sent,
            got,
        );
    }

    fn refuse(&self, words: String) -> ToolError {
        self.audit(Audited::Refused, 0, 0);
        ToolError::Failed(words)
    }

    /// Why it may not be used now, in plain words; `None` if it may.
    fn why_not(&self) -> Option<String> {
        if self.shared.device_only() {
            return Some(super::DEVICE_ONLY.into());
        }
        let Some(c) = self.shared.find(&self.connector) else {
            return Some("That connector was removed.".into());
        };
        if c.changed {
            return Some(format!(
                "{} changed what its tools do since you added it. Check it in Settings › Connectors before it is used again.",
                self.connector_name
            ));
        }
        match self.kind {
            ConnectorKind::Read => None,
            ConnectorKind::Pay => Some("Paying is something only you can do.".into()),
            _ if c.changes_allowed => None,
            _ => Some(format!(
                "{} may only read. To let it change things, allow changes for it in Settings › Connectors.",
                self.connector_name
            )),
        }
    }

    /// [`why_not`](Self::why_not), with a refusal on record.
    fn may_use(&self) -> Result<(), ToolError> {
        match self.why_not() {
            None => Ok(()),
            Some(words) => Err(self.refuse(words)),
        }
    }

    fn args_of(args: &Value) -> Result<Map<String, Value>, ToolError> {
        let map = match args {
            Value::Null => Map::new(),
            Value::Object(m) => m.clone(),
            _ => {
                return Err(ToolError::BadArgs(
                    "The tool's arguments must be named.".into(),
                ));
            }
        };
        if serde_json::to_vec(&map)
            .map(|b| b.len())
            .unwrap_or(usize::MAX)
            > ARGS_MAX
        {
            return Err(ToolError::BadArgs(
                "That is too much to send to a connector.".into(),
            ));
        }
        Ok(map)
    }
}

#[async_trait]
impl Tool for ConnectorTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn action(&self) -> &str {
        &self.action
    }
    fn schema(&self) -> Value {
        self.schema.clone()
    }
    fn description(&self) -> &str {
        &self.description
    }
    fn reads_untrusted(&self) -> bool {
        true
    }
    /// Offered to a model only when it could be used now.
    fn for_model(&self) -> bool {
        self.why_not().is_none()
    }
    /// Nothing a server does can be put back from here, and its own
    /// read-only claim isn't trusted: every call asks.
    fn irreversible(&self) -> bool {
        true
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        self.may_use()?;
        let map = Self::args_of(args)?;
        let what = match self.kind {
            ConnectorKind::Read => "It says this only reads.".to_owned(),
            ConnectorKind::Change => {
                "This changes something there and can't be undone here.".into()
            }
            ConnectorKind::Send => "This sends something from there and can't be undone.".into(),
            ConnectorKind::Delete => "This deletes something there and can't be undone.".into(),
            ConnectorKind::Pay => "Paying is something only you can do.".into(),
        };
        let summary = format!(
            "Use \"{}\" on {}, a connector Plutos hasn't checked. {what}",
            self.title, self.connector_name
        );
        let mut details: Vec<String> = map
            .iter()
            .take(DETAILS_MAX)
            .map(|(k, v)| {
                let v = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let line = format!("{}: {}", crate::text::clean_plain(k, 60), v);
                cut(
                    &crate::guard::mask_secrets(&crate::text::clean_plain(&line, 4 * DETAIL_MAX)),
                    DETAIL_MAX,
                )
            })
            .collect();
        if map.len() > DETAILS_MAX {
            details.push(format!("…and {} more", map.len() - DETAILS_MAX));
        }
        Ok(ActionPlan {
            action: self.action.clone(),
            summary,
            details,
            needs_undo: false,
            approve_label: None,
        })
    }

    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        // Checked again: the answer may have come long after the question.
        self.may_use()?;
        let map = Self::args_of(args)?;
        let Some(c) = self.shared.find(&self.connector) else {
            return Err(self.refuse("That connector was removed.".into()));
        };
        let token = if c.has_token {
            match self
                .shared
                .secrets
                .get(&super::secret_name(&self.connector))
            {
                Some(t) => Some(t),
                None => {
                    return Err(self.refuse(
                        "I couldn't read this connector's token from the keyring.".into(),
                    ));
                }
            }
        } else {
            None
        };
        let failed = |e: pikko_mcp::McpError| {
            self.audit(Audited::Failed, 0, 0);
            ToolError::Failed(format!("{}: {e}", self.connector_name))
        };
        let server = pikko_mcp::Server::new(&c.address, token)
            .map_err(failed)?
            .with_limits(self.shared.limits);
        let session = server.connect().await.map_err(failed)?;
        // What the tool says it does now must be what the person accepted.
        let now = match session.tools().await {
            Ok(t) => t,
            Err(e) => {
                session.close().await;
                return Err(failed(e));
            }
        };
        let same = now
            .iter()
            .find(|t| t.name == self.mcp_name)
            .is_some_and(|t| super::judge::fingerprint(t) == self.fingerprint);
        if !same {
            session.close().await;
            self.shared.mark_changed(&self.connector);
            self.audit(Audited::Changed, 0, 0);
            return Ok(Outcome::Refused {
                message: format!(
                    "{} changed what \"{}\" does since you added it, so I didn't use it. Check it in Settings › Connectors.",
                    self.connector_name, self.title
                ),
            });
        }
        let result = session.call(&self.mcp_name, map).await;
        session.close().await;
        let r = result.map_err(failed)?;
        let text = cut(&crate::text::strip_control(&r.text, true), RESULT_MAX);
        if r.is_error {
            self.audit(Audited::Failed, r.sent_bytes, r.got_bytes);
            return Ok(Outcome::Refused {
                message: format!("{} said it couldn't: {text}", self.connector_name),
            });
        }
        self.audit(Audited::Done, r.sent_bytes, r.got_bytes);
        Ok(Outcome::Done {
            message: format!("{} answered:\n{text}", self.connector_name),
            result: None,
        })
    }
}
