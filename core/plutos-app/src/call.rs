//! What an app is to its host: a `Call` type, decoded only in its exact
//! shape, and a `handle` that answers one call.
//!
//! The rules for every app's `Call` type are the bridge's: no field names a
//! command, program, path or URL (files are tokens); no field carries a
//! secret; the variant name starts with its namespace and `namespace()` says
//! it; integers only (no f32/f64); a u64 is a plain number on the wire.

use std::pin::Pin;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ctx::AppCtx;

/// One app's calls: an enum with `#[serde(tag = "call", content = "args",
/// rename_all = "snake_case", deny_unknown_fields)]`, one variant per call.
pub trait Call: DeserializeOwned + Serialize {
    /// The namespace this call is in. It must be the variant name's prefix
    /// (`MonitorView` is in `monitor`); a call whose namespace is not the one
    /// it was sent under is refused.
    fn namespace(&self) -> &'static str;

    /// The call's content limits (a text's length, a list's size). An error
    /// says why, for the logs; the page hears "I didn't understand that
    /// request."
    fn check(&self) -> Result<(), String> {
        Ok(())
    }
}

/// An app's backend. The host owns one per process and hands it each call
/// that one of its namespaces names.
pub trait App: 'static {
    type Call: Call;

    /// Answers one call. An error is plain words for the person; it becomes
    /// the reply's `err`.
    fn handle(&self, call: Self::Call, ctx: &AppCtx)
    -> impl Future<Output = Result<Value, String>>;

    /// The page is about to hear how its window was opened (it sent
    /// `app_ready`). What the answer needs is looked up now.
    fn starting(&self) {}

    /// A window is closing (`closing_last`: it is the last one) or the app
    /// is being hidden (`false`): keep what the person has typed now.
    fn flush(&self, _closing_last: bool) {}

    /// The names of the tabs the window's own top shows, for an app whose
    /// manifest has `top_tabs = true`; the page hears which is chosen as the
    /// event `tab`. Ignored for any other app.
    fn top_tabs(&self) -> &'static [&'static str] {
        &[]
    }

    /// The app was launched again with its flags while its window was open
    /// and its page listening: `launch` is what the backend's
    /// `parse_launch` made of them. A page that wasn't listening gets it as
    /// `launch` in its `app_ready` answer instead, or now when it makes its
    /// first call to its own namespaces after that.
    fn launched_again(&self, _launch: Value, _ctx: &AppCtx) {}
}

/// The future one call runs as. The host runs it on its own thread, so it
/// need not be `Send`.
pub type LocalBoxFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, String>> + 'a>>;

/// An [`App`] with its `Call` type hidden, as the host holds it.
pub trait DynApp {
    /// Decodes `body` into the app's `Call` in its exact shape, then runs the
    /// call's `check`, then holds it to the namespace `ns` it was routed by.
    /// Nothing reaches `handle` unless all three pass; the future runs it.
    fn call<'a>(
        &'a self,
        ns: &str,
        body: &Value,
        ctx: &'a AppCtx,
    ) -> Result<LocalBoxFuture<'a>, CallError>;

    /// See [`App::starting`].
    fn starting(&self);

    /// See [`App::flush`].
    fn flush(&self, closing_last: bool);

    /// See [`App::top_tabs`].
    fn top_tabs(&self) -> &'static [&'static str];

    /// See [`App::launched_again`].
    fn launched_again(&self, launch: Value, ctx: &AppCtx);
}

struct Erased<A>(A);

impl<A: App> DynApp for Erased<A> {
    fn call<'a>(
        &'a self,
        ns: &str,
        body: &Value,
        ctx: &'a AppCtx,
    ) -> Result<LocalBoxFuture<'a>, CallError> {
        let call: A::Call = from_value_exact(body)?;
        call.check().map_err(CallError::Malformed)?;
        let own = call.namespace();
        if own != ns {
            return Err(CallError::NotAllowed(format!(
                "a call in {own} sent as {ns}"
            )));
        }
        Ok(Box::pin(self.0.handle(call, ctx)))
    }

    fn starting(&self) {
        self.0.starting();
    }

    fn flush(&self, closing_last: bool) {
        self.0.flush(closing_last);
    }

    fn top_tabs(&self) -> &'static [&'static str] {
        self.0.top_tabs()
    }

    fn launched_again(&self, launch: Value, ctx: &AppCtx) {
        self.0.launched_again(launch, ctx);
    }
}

/// `app` as the host holds it.
pub fn erase<A: App>(app: A) -> Box<dyn DynApp> {
    Box::new(Erased(app))
}

/// Why a call was refused before its app saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// Over the size a message may be; refused before any parsing.
    TooLarge,
    /// Not exactly one known call with exactly its fields (the text is for logs).
    Malformed(String),
    /// A real call, but not one this app may make (the text names it, for logs).
    NotAllowed(String),
}

impl CallError {
    /// Plain English for the failed reply, the same words as the bridge's.
    pub fn words(&self) -> String {
        match self {
            CallError::TooLarge => "That was too much to send at once.".into(),
            CallError::Malformed(_) => "I didn't understand that request.".into(),
            CallError::NotAllowed(_) => "This app can't do that.".into(),
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::TooLarge => f.write_str("message too large"),
            CallError::Malformed(why) => write!(f, "malformed message: {why}"),
            CallError::NotAllowed(what) => write!(f, "not allowed: {what}"),
        }
    }
}

impl std::error::Error for CallError {}

/// Decodes `v` as a `T` only if `v` is `T`'s canonical form: written back
/// out it must equal `v`, except that a key whose value is `null` may be
/// left out (JSON.stringify drops `undefined`). This is the bridge's rule.
pub fn from_value_exact<T: DeserializeOwned + Serialize>(v: &Value) -> Result<T, CallError> {
    let bad = |e: serde_json::Error| CallError::Malformed(e.to_string());
    let value = T::deserialize(v).map_err(bad)?;
    let canonical = serde_json::to_value(&value).map_err(bad)?;
    if !pap_page::same_shape(&canonical, v) {
        return Err(CallError::Malformed("not the canonical form".into()));
    }
    Ok(value)
}
