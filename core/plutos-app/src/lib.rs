//! The Plutos app contract. An app is a folder: a manifest (`app.toml`), a
//! backend crate that implements [`App`], and a page. This crate holds what
//! the host and every backend share:
//!
//! - [`Call`] and [`App`]: an app's own calls and how it answers them;
//! - [`AppCtx`]: the window a call came from, its events, and the desktop's
//!   own password prompt ([`SecretAsk`], [`Secret`]);
//! - [`route()`]: which calls the host answers and which go to the app;
//! - [`manifest::Manifest`] and [`rights::check`]: what an app asks for, and
//!   whether the hand-written table gives it;
//! - [`registry::Entry`]: one app in the generated registry;
//! - [`testing::Harness`]: a backend run without a window.

pub mod call;
pub mod ctx;
pub mod manifest;
pub mod registry;
pub mod rights;
pub mod route;
pub mod testing;

pub use call::{App, Call, CallError, DynApp, LocalBoxFuture, erase, from_value_exact};
pub use ctx::{AppCtx, Host, Secret, SecretAsk, SecretFuture};
pub use route::{MAX_CALL_BYTES, Routed, SHARED_PREFIXES, Target, owner_prefix, route};
