//! The allow-list: what a phone may ask agentd for, and nothing else.
//!
//! A phone's message is untrusted JSON. [`vet`] turns it into one fresh
//! agentd request built from the few fields it understands, or into a plain
//! refusal. It never forwards the phone's own JSON, so a field the phone
//! invents (or a request type added to agentd tomorrow) has no way through.

use pikko_agent::ipc::Request;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::store::{PushPlatform, PushToken};

/// The request types a phone may use, exactly. (`Ask`, `Do`, `Stop`, `Status`,
/// `Pending`, `Approve`, `Decline`, `History`, `Subscribe`, `Snapshot`.)
pub const ALLOWED: [&str; 10] = [
    "ask",
    "do",
    "stop",
    "status",
    "pending",
    "approve",
    "decline",
    "history",
    "subscribe",
    "snapshot",
];

/// Messages a phone sends about itself (protocol 3). The link keeps what they
/// say; they never reach agentd, and any level may send them.
pub const LINK_ONLY: [&str; 2] = ["push_token", "presence"];

/// The longest push address kept (Google's; Apple's are at most 200). The
/// push service checks tokens the same way and refuses a request over 1 KB.
pub const MAX_PUSH_TOKEN_CHARS: usize = 512;

pub const BAD_PUSH_TOKEN: &str = "That notification address isn't one I can use.";
pub const BAD_PRESENCE: &str = "That message doesn't say whether the app is in front.";

/// The longest task a phone may send.
pub const MAX_ASK_CHARS: usize = 4000;
/// The longest screen goal a phone may send.
pub const MAX_GOAL_CHARS: usize = 1000;

/// What a paired phone is allowed to do. (Remote hands is a later level.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Look only: status, progress, History, the picture.
    ViewOnly,
    /// And send a task, answer questions, stop a session.
    ViewAndApprove,
}

impl Level {
    /// The request types this level may use.
    pub fn allows(self, kind: &str) -> bool {
        match self {
            Level::ViewOnly => matches!(
                kind,
                "status" | "pending" | "history" | "subscribe" | "snapshot"
            ),
            Level::ViewAndApprove => ALLOWED.contains(&kind),
        }
    }
}

/// A phone's request, checked.
#[derive(Debug, Clone, PartialEq)]
pub enum Vetted {
    /// Goes to agentd as it is (already built by us).
    Send(Request),
    /// An `approve` or `decline` for this question: the caller checks that it
    /// is open and was shown to this phone before it sends anything.
    Answer {
        id: Uuid,
        yes: bool,
        /// The phone's signature over this answer (base64); `link` checks it.
        sig: String,
    },
    /// Start sending events to this phone.
    Subscribe,
    /// The phone's push address now (`None`: it has none, for instance the
    /// person turned notifications off). Kept in its record, never sent on.
    PushToken(Option<PushToken>),
    /// The app came to the front (`true`) or went to the back. Kept in memory
    /// only, to decide whether a push is needed.
    Presence { visible: bool },
}

/// Why a request was turned away, in plain words for the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl Refusal {
    fn new(s: &str) -> Self {
        Refusal(s.into())
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub const NOT_FOR_PHONES: &str = "That isn't something a phone can do.";
pub const NOT_AT_THIS_LEVEL: &str = "This phone can only look, not change anything.";

fn text_field(req: &Value, field: &str, max: usize) -> Result<String, Refusal> {
    let t = req
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal::new("That request is missing its text."))?;
    if t.trim().is_empty() {
        return Err(Refusal::new("That request is empty."));
    }
    if t.chars().count() > max {
        return Err(Refusal::new("That request is too long."));
    }
    Ok(t.to_string())
}

fn sig_field(req: &Value) -> Result<String, Refusal> {
    let s = req
        .get("sig")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.chars().count() <= crate::approval::MAX_SIG_CHARS)
        .ok_or_else(|| Refusal::new(crate::approval::COULD_NOT_CHECK))?;
    Ok(s.to_string())
}

fn id_field(req: &Value) -> Result<Uuid, Refusal> {
    req.get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| Refusal::new("That question isn't one I know."))
}

/// Checks one phone request (`req`, the object under `"req"` in its message)
/// against the allow-list and the phone's stored `level`.
pub fn vet(level: Level, req: &Value) -> Result<Vetted, Refusal> {
    let kind = req
        .as_object()
        .and_then(|o| o.get("type"))
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal::new(NOT_FOR_PHONES))?;
    // The link's own messages: the same at every level, never sent on.
    match kind {
        "push_token" => return push_token(req),
        "presence" => {
            return match req.get("visible").and_then(Value::as_bool) {
                Some(visible) => Ok(Vetted::Presence { visible }),
                None => Err(Refusal::new(BAD_PRESENCE)),
            };
        }
        _ => {}
    }
    // Exact text only: no case folding, no trimming, no look-alike letters.
    if !ALLOWED.contains(&kind) {
        return Err(Refusal::new(NOT_FOR_PHONES));
    }
    if !level.allows(kind) {
        return Err(Refusal::new(NOT_AT_THIS_LEVEL));
    }
    Ok(match kind {
        // Plain text only: no streaming and no structured replies.
        "ask" => Vetted::Send(Request::Ask {
            text: text_field(req, "text", MAX_ASK_CHARS)?,
            stream: false,
            accept: Vec::new(),
        }),
        // A phone can never override the "your screen is being shared" stop.
        "do" => Vetted::Send(Request::Do {
            goal: text_field(req, "goal", MAX_GOAL_CHARS)?,
            allow_while_shared: false,
            // Show-me is started at the computer, by the person who does the steps.
            show_me: false,
        }),
        "stop" => Vetted::Send(Request::Stop),
        "status" => Vetted::Send(Request::Status),
        "pending" => Vetted::Send(Request::Pending),
        "history" => Vetted::Send(Request::History),
        "snapshot" => Vetted::Send(Request::Snapshot),
        "subscribe" => Vetted::Subscribe,
        "approve" => Vetted::Answer {
            id: id_field(req)?,
            yes: true,
            sig: sig_field(req)?,
        },
        "decline" => Vetted::Answer {
            id: id_field(req)?,
            yes: false,
            sig: sig_field(req)?,
        },
        _ => return Err(Refusal::new(NOT_FOR_PHONES)),
    })
}

/// `{"type":"push_token","platform":"apns"|"fcm","token":"..."}`, or
/// `"token": null` to forget it. The token is an opaque string from Apple or
/// Google, checked the way the push service checks it (so a kept token can
/// always be sent): Apple's are 64 to 200 hex digits, Google's 32 to 512 of
/// `A-Z a-z 0-9 - _ :`.
fn push_token(req: &Value) -> Result<Vetted, Refusal> {
    let bad = || Refusal::new(BAD_PUSH_TOKEN);
    let token = match req.get("token") {
        Some(Value::Null) => return Ok(Vetted::PushToken(None)),
        Some(Value::String(t)) => t,
        _ => return Err(bad()),
    };
    let platform = match req.get("platform").and_then(Value::as_str) {
        Some("apns") => PushPlatform::Apns,
        Some("fcm") => PushPlatform::Fcm,
        _ => return Err(bad()),
    };
    let fits = match platform {
        PushPlatform::Apns => {
            (64..=200).contains(&token.len())
                && token.len().is_multiple_of(2)
                && token.bytes().all(|b| b.is_ascii_hexdigit())
        }
        PushPlatform::Fcm => {
            (32..=MAX_PUSH_TOKEN_CHARS).contains(&token.len())
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
        }
    };
    if !fits {
        return Err(bad());
    }
    Ok(Vetted::PushToken(Some(PushToken {
        platform,
        token: token.clone(),
    })))
}

/// True for the agentd request variants a phone's allow-list can ever
/// produce. The match has no wildcard: a request type added to agentd later
/// does not compile here until someone decides, and the answer is "no".
pub fn is_phone_request(r: &Request) -> bool {
    match r {
        Request::Ask { .. }
        | Request::Do { .. }
        | Request::Stop
        | Request::Status
        | Request::Pending
        | Request::Approve { .. }
        | Request::Decline { .. }
        | Request::History
        | Request::Subscribe
        | Request::Snapshot => true,
        // A kept yes (an app's rights, saved) is given at the computer.
        Request::ApproveAlways { .. }
        | Request::PapStopReading { .. }
        | Request::Undo { .. }
        | Request::Tiers
        | Request::SetTier { .. }
        | Request::ClearSafeMode
        | Request::EmptyStaging
        | Request::SetDeviceOnly { .. }
        | Request::SetCloudKey { .. }
        | Request::Invoke { .. }
        | Request::SetJobModel { .. }
        | Request::MadeApps
        | Request::SummarisePage { .. }
        | Request::SuggestCommand { .. }
        | Request::SetCloudCap { .. }
        | Request::GetPrefs
        | Request::SetPref { .. }
        | Request::Spend
        | Request::GroupWindows { .. }
        | Request::Look { .. }
        | Request::QuestionDetails { .. }
        // What the assistant holds is answered at the computer, or by `pending`'s own list.
        | Request::PendingApprovals
        // The tree dump is a tool at the computer; the screen's text never goes to a phone.
        | Request::PapDump { .. }
        | Request::OnBehalf { .. }
        // Standing jobs are managed at the computer, not from a phone (yet).
        | Request::JobCreate { .. }
        | Request::JobList
        | Request::JobPause { .. }
        | Request::JobResume { .. }
        | Request::JobDelete { .. }
        | Request::JobRunNow { .. }
        // Reviews are read and settled at the computer, not from a phone (yet).
        | Request::ReviewOpen { .. }
        | Request::ReviewUndo { .. }
        | Request::ReviewAccept { .. }
        // Stop all jobs from a phone comes with the phone's own review work.
        | Request::StopAll
        // What Plutos noticed stays at the computer and never reaches a phone.
        | Request::OfferAnswer { .. }
        | Request::Repeats
        | Request::RepeatsSet { .. }
        | Request::RepeatsClear
        // Connectors (and their tokens) are added and removed at the computer.
        | Request::ConnectorList
        | Request::ConnectorAdd { .. }
        | Request::ConnectorRemove { .. }
        | Request::ConnectorAllowChanges { .. }
        | Request::ConnectorRefresh { .. } => false,
    }
}
