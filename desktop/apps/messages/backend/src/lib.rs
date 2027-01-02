//! The Messages app's backend: a Matrix client on matrix-sdk, with
//! end-to-end encryption kept on (SPEC-0035's first slice).
//!
//! - **Signing in.** The page sends only the server and the user name. The
//!   password is asked in the desktop's own field ([`AppCtx::ask_secret`]),
//!   never in the page, and is dropped once the server has answered. Only
//!   the session and the store's passphrase are kept, in the keyring
//!   ([`keyring`]); the folder holds no token ([`folder`]).
//! - **Chats.** Joined chats and invites, the last 50 messages of one, and
//!   sending the person's own words. In an encrypted chat matrix-sdk encrypts
//!   for every device; decrypted messages stay in the app's folder, in a
//!   store encrypted with the passphrase.
//! - **The assistant.** Each chat has a switch, off until the person turns
//!   it on. The page marks a chat that is off as secure for PAP, so the
//!   assistant can't read it or type into it. No assistant tool reads chats
//!   yet.
//!
//! matrix-sdk runs on the app's own small tokio runtime; each call is a task
//! there, and the host awaits it.

pub mod folder;
pub mod keyring;
mod matrix;

use std::path::PathBuf;
use std::sync::Arc;

use plutos_app::{App, AppCtx, Call, SecretAsk};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

pub use crate::folder::Folder;
pub use crate::keyring::{Keyring, MemoryKeyring};
use crate::matrix::Core;
pub use crate::matrix::{NO_SUCH_CHAT, NOT_SIGNED_IN, SIGNED_IN_ALREADY, WRONG_PASSWORD};

/// The longest message the page may send, in characters.
pub const MAX_TEXT: usize = 16_000;
/// The longest room id taken.
pub const MAX_ROOM: usize = 255;

/// What the Messages page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum MessagesCall {
    /// Signed in or not, and as whom (a [`MessagesStateReply`]).
    MessagesState,
    /// Signs in to the Matrix server `server` (a name such as `matrix.org`)
    /// as `user`. The password is asked in the desktop's own field.
    MessagesSignIn { server: String, user: String },
    /// Logs out, then removes this computer's session, keys and messages.
    MessagesSignOut,
    /// Joined chats and invites (a `Vec<MessagesRoom>`).
    MessagesRooms,
    /// One chat's last messages (a [`MessagesChatReply`]).
    MessagesRead { room: String },
    /// Sends the person's words to a chat.
    MessagesSend { room: String, text: String },
    /// Accepts an invite.
    MessagesJoin { room: String },
    /// Turns the assistant's reading of one chat on or off.
    MessagesSetAssistant { room: String, on: bool },
    /// Answers with the change count once it is past `after`, or after
    /// 20 seconds; the page then reads again.
    MessagesChanges {
        #[ts(type = "number")]
        after: u64,
    },
}

impl Call for MessagesCall {
    fn namespace(&self) -> &'static str {
        "messages"
    }

    fn check(&self) -> Result<(), String> {
        let room_ok = |r: &str| r.starts_with('!') && r.len() <= MAX_ROOM;
        match self {
            MessagesCall::MessagesSignIn { server, user }
                if server.len() > folder::MAX_SERVER || user.chars().count() > folder::MAX_USER =>
            {
                Err("sign-in fields too long".into())
            }
            MessagesCall::MessagesRead { room }
            | MessagesCall::MessagesJoin { room }
            | MessagesCall::MessagesSetAssistant { room, .. }
                if !room_ok(room) =>
            {
                Err("not a room id".into())
            }
            MessagesCall::MessagesSend { room, text } => {
                if !room_ok(room) {
                    Err("not a room id".into())
                } else if text.trim().is_empty() || text.chars().count() > MAX_TEXT {
                    Err("text empty or too long".into())
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }
}

/// Who is signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MessagesAccount {
    /// The full Matrix id, `@rosa:matrix.org`.
    pub user: String,
    /// The server as the person typed it.
    pub server: String,
}

/// The reply to `MessagesState`, `MessagesSignIn` and `MessagesSignOut`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MessagesStateReply {
    /// Null when nobody is signed in.
    pub account: Option<MessagesAccount>,
}

/// One chat in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MessagesRoom {
    /// The room id, `!abc:matrix.org`.
    pub room: String,
    pub name: String,
    pub encrypted: bool,
    /// An invite, not yet joined.
    pub invited: bool,
    /// How many people have joined.
    pub people: u32,
    /// The last message's words, when this run has seen one.
    pub last: Option<String>,
    /// When it was sent, in milliseconds since 1970.
    #[ts(type = "number | null")]
    pub ts: Option<u64>,
    /// Whether the assistant may read this chat. Off unless turned on.
    pub assistant: bool,
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MessagesItem {
    /// The event id.
    pub id: String,
    /// The sender's name in this chat.
    pub sender: String,
    /// Sent by the person signed in.
    pub mine: bool,
    /// The words; null when it can't be decrypted on this computer yet.
    pub text: Option<String>,
    /// When it was sent, in milliseconds since 1970.
    #[ts(type = "number")]
    pub ts: u64,
    /// It came end-to-end encrypted.
    pub encrypted: bool,
}

/// The reply to `MessagesRead`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MessagesChatReply {
    pub room: String,
    pub name: String,
    pub encrypted: bool,
    pub invited: bool,
    pub people: u32,
    pub assistant: bool,
    /// Oldest first; at most the last 50.
    pub items: Vec<MessagesItem>,
}

const SOMETHING_WRONG: &str = "Something went wrong. Try again.";

/// The Messages app: one Matrix account on this computer.
pub struct Messages {
    core: Arc<Core>,
    rt: tokio::runtime::Runtime,
    allow_http: bool,
}

impl Drop for Messages {
    fn drop(&mut self) {
        let _in_rt = self.rt.enter();
        self.core.close();
    }
}

impl Messages {
    /// The app with its folder at `dir` and its secrets in `keyring`.
    /// `allow_http`: a server may be a plain `http://` address (test builds
    /// only).
    pub fn new(dir: PathBuf, keyring: Arc<dyn Keyring>, allow_http: bool) -> Messages {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("messages")
            .enable_all()
            .build()
            .expect("the Messages app's runtime starts");
        Messages {
            core: Arc::new(Core::new(Folder::new(dir), keyring)),
            rt,
            allow_http,
        }
    }

    /// Runs `f` on the app's runtime and waits for it here.
    async fn on_rt<T, F>(&self, f: impl FnOnce(Arc<Core>) -> F) -> Result<T, String>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        self.rt
            .spawn(f(Arc::clone(&self.core)))
            .await
            .unwrap_or_else(|_| Err(SOMETHING_WRONG.to_owned()))
    }

    async fn sign_in(&self, server: String, user: String, ctx: &AppCtx) -> Result<Value, String> {
        let parsed = folder::parse_server(&server, self.allow_http)?;
        let user = folder::parse_user(&user)?;
        // Refused before the prompt opens, so nobody types a password for
        // nothing.
        let state = self.on_rt(|c| async move { Ok(c.state().await) }).await?;
        if state.account.is_some() {
            return Err(SIGNED_IN_ALREADY.into());
        }
        let shown = if user.starts_with('@') {
            user.clone()
        } else {
            format!("@{user}:{}", server.trim().trim_start_matches("http://"))
        };
        let ask = SecretAsk {
            title: format!("Password for {shown}"),
            field_label: "Password".into(),
            accept: "Sign in".into(),
        };
        let Some(password) = ctx.ask_secret(ask).await else {
            // Cancelled: nothing changes.
            return Ok(to_value(state));
        };
        let typed = server.trim().to_owned();
        self.on_rt(move |c| async move { c.sign_in(parsed, typed, user, password).await })
            .await
            .map(to_value)
    }
}

fn to_value<T: Serialize>(v: T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

impl App for Messages {
    type Call = MessagesCall;

    async fn handle(&self, call: MessagesCall, ctx: &AppCtx) -> Result<Value, String> {
        match call {
            MessagesCall::MessagesState => self
                .on_rt(|c| async move { Ok(c.state().await) })
                .await
                .map(to_value),
            MessagesCall::MessagesSignIn { server, user } => self.sign_in(server, user, ctx).await,
            MessagesCall::MessagesSignOut => self
                .on_rt(|c| async move { c.sign_out().await })
                .await
                .map(to_value),
            MessagesCall::MessagesRooms => self
                .on_rt(|c| async move { c.rooms().await })
                .await
                .map(to_value),
            MessagesCall::MessagesRead { room } => self
                .on_rt(|c| async move { c.read(&room).await })
                .await
                .map(to_value),
            MessagesCall::MessagesSend { room, text } => self
                .on_rt(|c| async move { c.send(&room, text).await })
                .await
                .map(|()| Value::Null),
            MessagesCall::MessagesJoin { room } => self
                .on_rt(|c| async move { c.join(&room).await })
                .await
                .map(|()| Value::Null),
            MessagesCall::MessagesSetAssistant { room, on } => self
                .on_rt(|c| async move { c.set_assistant(&room, on).await })
                .await
                .map(|()| Value::Null),
            MessagesCall::MessagesChanges { after } => self
                .on_rt(|c| async move { Ok(c.changes(after).await) })
                .await
                .map(to_value),
        }
    }
}

/// The person's data folder for Messages: `$XDG_DATA_HOME/pikko/messages`,
/// or `~/.local/share/pikko/messages`.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    base.join("pikko/messages")
}

/// The Messages app the app host runs: the person's folder and the
/// computer's keyring.
#[cfg(feature = "host")]
pub fn new() -> impl App {
    Messages::new(
        data_dir(),
        Arc::new(keyring::SecretServiceKeyring),
        cfg!(feature = "test-hooks"),
    )
}
