//! What a call is handled with: which window sent it, a way to tell the
//! page something later, and a way to ask the person for a secret.

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{Ordering, compiler_fence};

use serde_json::Value;

/// What the desktop's own password prompt shows. Plain text, never markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretAsk {
    /// The prompt's title ("Password for @rosa:matrix.org").
    pub title: String,
    /// What the field is for: its placeholder and accessible name.
    pub field_label: String,
    /// The words on the button that accepts ("Sign in").
    pub accept: String,
}

/// A secret the person typed in the desktop's own field. It has no `Debug`,
/// `Display`, `Clone` or `Serialize`, so it can't be printed, copied or sent
/// anywhere by accident, and its memory is zeroed when it is dropped.
pub struct Secret {
    bytes: Vec<u8>,
}

impl Secret {
    pub fn new(text: &str) -> Secret {
        Secret {
            bytes: text.as_bytes().to_vec(),
        }
    }

    /// The text, for the call that uses it and nothing else.
    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for b in self.bytes.iter_mut() {
            // SAFETY: `b` is a valid, aligned, exclusive reference. A volatile
            // write is never optimised away, though the memory is freed next.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        compiler_fence(Ordering::SeqCst);
    }
}

/// The answer to [`Host::ask_secret`]: `None` when the person cancelled, or
/// when the host has no prompt.
pub type SecretFuture = Pin<Box<dyn Future<Output = Option<Secret>>>>;

/// The host side of a window, as an app sees it.
pub trait Host {
    /// Sends `{"event": event, "data": data}` to the window's page.
    fn emit(&self, event: &str, data: Value);

    /// Asks the person for a secret in the desktop's own field, above the
    /// window, never in the page: no call carries a secret, so a page never
    /// has one to send. A host without a prompt answers `None`.
    fn ask_secret(&self, _ask: SecretAsk) -> SecretFuture {
        Box::pin(async { None })
    }

    /// Whether the window still has its page: one that was closed, crashed
    /// or put away with a hidden app hears nothing.
    fn is_open(&self) -> bool {
        true
    }
}

/// One call's context.
#[derive(Clone)]
pub struct AppCtx {
    win_id: u32,
    host: Rc<dyn Host>,
}

impl AppCtx {
    pub fn new(win_id: u32, host: Rc<dyn Host>) -> Self {
        AppCtx { win_id, host }
    }

    /// The window's number, never reused in this process (an app may keep
    /// one small session per window under it).
    pub fn win_id(&self) -> u32 {
        self.win_id
    }

    /// Tells this window's page `event`, with `data`.
    pub fn emit(&self, event: &str, data: Value) {
        self.host.emit(event, data);
    }

    /// Asks the person for a secret in the desktop's own field (see
    /// [`Host::ask_secret`]). `None`: cancelled.
    pub fn ask_secret(&self, ask: SecretAsk) -> SecretFuture {
        self.host.ask_secret(ask)
    }

    /// Whether this window's page is still there to hear an event. An app
    /// that keeps a window's context to tell it things later drops it once
    /// this is false.
    pub fn is_open(&self) -> bool {
        self.host.is_open()
    }
}
