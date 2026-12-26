//! The locked-down way an app module asks agentd for a tool.
//!
//! A page never picks a tool or passes arguments: the module builds `args`
//! itself from typed calls (the `*_args` functions here), turning host tokens
//! into paths with [`crate::tokens::resolve_path`], so `docs.create`'s `files`
//! never come from the page. [`Invoker::call`] refuses, before anything is
//! written to the socket, a tool that is not on the app's own list **or** not
//! in `pikko_ipc::INVOCABLE`. Photos, Music, Camera and made apps have no
//! `Invoker` at all.

use pikko_appsrc::AppRef;
use pikko_ipc::{INVOCABLE, Request, Response, Where};
use pikko_shell_core::agent::{AgentClient, AgentDown};
use serde_json::{Value, json};

use crate::approval::NeedsApproval;
use crate::tokens::{PathCtx, resolve_path};

/// Store: install, update, remove, and remove a made app.
pub const STORE_TOOLS: &[&str] = &[
    "apps.install",
    "apps.update",
    "apps.uninstall",
    "apps.remove_made",
];
/// Docs, Sheets and Slides: make a document, rewrite a selection.
pub const DOCS_TOOLS: &[&str] = &["docs.create", "docs.rewrite"];

/// What agentd's answer to `Invoke` means to a module.
#[derive(Debug, Clone, PartialEq)]
pub enum InvokeReply {
    Done {
        result: Option<Value>,
        place: Option<Where>,
    },
    /// Hand it to [`crate::approval::present`]; the outcome arrives later.
    NeedsApproval(NeedsApproval),
    /// agentd said no (or reported an error); the words are plain.
    Refused(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvokeError {
    /// Not on this app's list, or not invocable at all. Nothing was sent.
    NotAllowed(String),
    /// agentd isn't running.
    Down,
    /// agentd answered something unexpected.
    Unreadable,
}

impl InvokeError {
    pub fn words(&self) -> &'static str {
        match self {
            InvokeError::NotAllowed(_) => "This app can't do that.",
            InvokeError::Down => "Plutos's assistant isn't running.",
            InvokeError::Unreadable => "I couldn't understand Plutos's assistant's answer.",
        }
    }
}

impl std::fmt::Display for InvokeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.words())
    }
}

impl std::error::Error for InvokeError {}

pub struct Invoker {
    agent: AgentClient,
    allowed: &'static [&'static str],
}

impl Invoker {
    /// An invoker for one of the fixed lists above.
    pub fn new(agent: AgentClient, allowed: &'static [&'static str]) -> Invoker {
        Invoker { agent, allowed }
    }

    pub fn store(agent: AgentClient) -> Invoker {
        Invoker::new(agent, STORE_TOOLS)
    }

    /// For Docs, Sheets and Slides.
    pub fn docs(agent: AgentClient) -> Invoker {
        Invoker::new(agent, DOCS_TOOLS)
    }

    /// Whether this invoker would send `tool`.
    pub fn permits(&self, tool: &str) -> bool {
        self.allowed.contains(&tool) && INVOCABLE.contains(&tool)
    }

    pub async fn call(&self, tool: &str, args: Value) -> Result<InvokeReply, InvokeError> {
        if !self.permits(tool) {
            return Err(InvokeError::NotAllowed(tool.to_owned()));
        }
        let reply = self
            .agent
            .call(Request::Invoke {
                tool: tool.to_owned(),
                args,
            })
            .await
            .map_err(|AgentDown| InvokeError::Down)?;
        reply_of(reply)
    }
}

/// agentd's reply as the module sees it.
pub fn reply_of(r: Response) -> Result<InvokeReply, InvokeError> {
    match r {
        Response::Done { result, place, .. } => Ok(InvokeReply::Done { result, place }),
        r @ Response::NeedsApproval { .. } => Ok(InvokeReply::NeedsApproval(
            NeedsApproval::from_response(&r).expect("a NeedsApproval"),
        )),
        Response::Refused { message, .. } | Response::Error { message } => {
            Ok(InvokeReply::Refused(message))
        }
        _ => Err(InvokeError::Unreadable),
    }
}

// ----------------------------------------------------------------- arguments

/// What kind of document a tool works on (`docs.*` `kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Doc,
    Sheet,
    Deck,
}

impl DocKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DocKind::Doc => "doc",
            DocKind::Sheet => "sheet",
            DocKind::Deck => "deck",
        }
    }
}

pub const MAX_PROMPT_CHARS: usize = 4000;
pub const MAX_FILES: usize = 5;
pub const MAX_SELECTION_BYTES: usize = 20 * 1024;
pub const MAX_INSTRUCTION_CHARS: usize = 1000;

/// Plain words for an argument the module could not build.
pub type ArgsError = String;

/// `docs.create { kind, prompt, files }`; each of `file_tokens` is a host
/// token resolved here to a canonical path inside the window's roots.
pub fn docs_create_args(
    ctx: &impl PathCtx,
    kind: DocKind,
    prompt: &str,
    file_tokens: &[String],
) -> Result<Value, ArgsError> {
    let chars = prompt.chars().count();
    if chars == 0 || chars > MAX_PROMPT_CHARS || prompt.trim().is_empty() {
        return Err("Describe what you want in 1 to 4000 characters.".into());
    }
    if file_tokens.len() > MAX_FILES {
        return Err("Pick up to 5 files.".into());
    }
    let files = file_tokens
        .iter()
        .map(|t| {
            resolve_path(ctx, t).and_then(|p| {
                p.into_os_string()
                    .into_string()
                    .map_err(|_| "That file's name can't be used.".to_string())
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "kind": kind.as_str(), "prompt": prompt, "files": files }))
}

/// `docs.rewrite { kind, selection, instruction }`: only text the person
/// selected and typed; never a path.
pub fn docs_rewrite_args(
    kind: DocKind,
    selection: &str,
    instruction: &str,
) -> Result<Value, ArgsError> {
    if selection.is_empty() || selection.len() > MAX_SELECTION_BYTES {
        return Err("Select up to about 20 KB of text to rewrite.".into());
    }
    let chars = instruction.chars().count();
    if chars == 0 || chars > MAX_INSTRUCTION_CHARS || instruction.trim().is_empty() {
        return Err("Say what to change in 1 to 1000 characters.".into());
    }
    Ok(json!({ "kind": kind.as_str(), "selection": selection, "instruction": instruction }))
}

/// `apps.install`, `apps.update` and `apps.uninstall` take `{ source, id }`; `AppRef::parse`
/// has already passed.
pub fn app_ref_args(app: &AppRef) -> Value {
    json!({ "source": app.source, "id": app.id })
}

/// `apps.remove_made { id }` for an id of the made-apps store
/// (`^[a-z0-9-]{3,40}$`, so it can never be a path).
pub fn remove_made_args(id: &str) -> Result<Value, ArgsError> {
    let ok = (3..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !ok {
        return Err("That isn't an app I made.".into());
    }
    Ok(json!({ "id": id }))
}
