//! Which of a page's messages reach whom, for the apps in their own folders
//! (`desktop/apps/<name>`, the framework apps) and for the apps on the old
//! path. The app host calls these before anything else reads a message.
//!
//! It is here and not in the host so that nothing in it needs GLib: the
//! tests of this boundary run with this crate's, on every pull request.

use plutos_app::registry::Entry;
use plutos_app::{CallError, Target, owner_prefix, route};
use serde_json::Value;

use crate::call::{AppEnvelope, AppId};
use crate::decode::{AppError, decode, decode_shared, max_message_bytes};

/// A framework app's message, checked.
#[derive(Debug)]
pub enum Framed {
    /// One of the host's own calls, decoded by the bridge.
    Shared(AppEnvelope),
    /// A call for the app's backend, in its namespace `ns`; `body` is
    /// `{"call": …, "args": …}`.
    Own {
        id: u32,
        ns: &'static str,
        body: Value,
    },
}

/// Routes and checks one raw message from a page of the framework app
/// `entry`.
pub fn route_framework(entry: &Entry, raw: &str) -> Result<Framed, CallError> {
    let routed = route(raw, entry.owns)?;
    match routed.target {
        Target::Shared => decode_shared(raw, entry.pap)
            .map(Framed::Shared)
            .map_err(from_bridge),
        Target::Own { ns, body } => Ok(Framed::Own {
            id: routed.id,
            ns,
            body,
        }),
    }
}

/// Decodes one raw message from a page of the built-in app `app`, on the old
/// path; `apps` are the framework apps (the generated registry's). Its size
/// is held to the bridge's cap first, before anything reads it; then a call
/// in a namespace a framework app owns is refused: the old path never
/// answers one, whatever it still decodes.
pub fn decode_legacy(apps: &[Entry], app: AppId, raw: &str) -> Result<AppEnvelope, CallError> {
    if raw.len() > max_message_bytes(app) {
        return Err(CallError::TooLarge);
    }
    if let Some(call) = framework_call(apps, raw) {
        return Err(CallError::NotAllowed(call));
    }
    decode(app, raw).map_err(from_bridge)
}

/// The call `raw` names, when a framework app owns its namespace. Only a
/// message that mentions one of those namespaces is read for it.
fn framework_call(apps: &[Entry], raw: &str) -> Option<String> {
    let mentioned = apps
        .iter()
        .flat_map(|e| e.owns)
        .any(|ns| raw.contains(&format!("\"{ns}_")));
    if !mentioned {
        return None;
    }
    let v: Value = serde_json::from_str(raw).ok()?;
    let call = v.get("body")?.get("call")?.as_str()?;
    apps.iter()
        .any(|e| owner_prefix(call, e.owns).is_some())
        .then(|| call.to_owned())
}

/// The bridge's refusal in the framework's words (they are the same words).
fn from_bridge(e: AppError) -> CallError {
    match e {
        AppError::TooLarge => CallError::TooLarge,
        AppError::Malformed(why) => CallError::Malformed(why),
        AppError::NotAllowed(ns) => CallError::NotAllowed(format!("{ns:?}")),
    }
}
