//! The host's side of a framework app: one in its own folder
//! (`desktop/apps/<name>`), whose backend decodes and answers its own calls.
//!
//! A page's message is routed first (`plutos_app::route`): the host's own
//! calls, `app_*` and `pap_*`, are decoded by the bridge with only `App` and
//! `Pap` allowed and answered as for every app; a call in a namespace the app
//! owns goes to its backend; anything else is refused. The apps on the old
//! path may not use a framework app's namespaces. Those rules are in
//! `pikko_app_bridge::framework`, which has no GLib, so their tests run on
//! every pull request.
//!
//! The separate `pikko-browser` and `pikko-camera` programs don't link the
//! registry: they decode with the bridge alone, which knows no framework
//! app's calls, so they refuse one as an unknown call ("I didn't understand
//! that request.").

use std::rc::Rc;

use async_trait::async_trait;
use pikko_app_bridge::framework::{self, Framed, route_framework};
use pikko_app_bridge::{AppCall, AppEnvelope, AppId, Reply};
use pikko_web_host::view::{self, refused_with};
use plutos_app::registry::Entry;
use plutos_app::{CallError, Host};
use serde_json::{Value, json};

use crate::backend::{AppBackend, AppCtx};
use crate::window::{AppEnv, AppWindow, WindowHandle, shared_call};

/// A framework app's backend as the window sees it: every policy the
/// default. Its calls never come here; its own backend
/// (`AppEnv::framework`) answers them.
pub struct FrameworkBackend;

#[async_trait(?Send)]
impl AppBackend for FrameworkBackend {
    async fn handle(&self, _call: AppCall, _ctx: &AppCtx) -> Result<Value, String> {
        Err(CallError::NotAllowed(String::new()).words())
    }
}

/// [`pikko_app_bridge::framework::decode_legacy`] with the registry's apps.
pub fn decode_legacy(app: AppId, raw: &str) -> Result<AppEnvelope, CallError> {
    framework::decode_legacy(pikko_apps_registry::APPS, app, raw)
}

/// A window's page, as a framework app sends it events.
struct PageHost(WindowHandle);

impl Host for PageHost {
    fn emit(&self, event: &str, data: Value) {
        self.0
            .emit(&json!({ "event": event, "data": data }).to_string());
    }
}

/// One message from a page of `win`, as the framework app `entry`. A refused
/// message is counted and replies `{err}`.
pub async fn handle(env: &Rc<AppEnv>, win: &Rc<AppWindow>, entry: &Entry, raw: &str) -> Reply {
    let framed = match route_framework(entry, raw) {
        Ok(f) => f,
        Err(e) => {
            gtk4::glib::g_debug!("pikko-app", "refused: {e}");
            return refused_with(view::id_of(raw), e.words());
        }
    };
    match framed {
        Framed::Shared(AppEnvelope { id, body, tab }) => shared_call(env, win, id, body, tab).await,
        Framed::Own { id, ns, body } => {
            // Only this process's own app has a backend here.
            let Some(app) = env
                .framework
                .as_deref()
                .filter(|_| env.app.app_id() == entry.id)
            else {
                return refused_with(id, CallError::NotAllowed(ns.to_owned()).words());
            };
            let ctx = plutos_app::AppCtx::new(win.id, Rc::new(PageHost(win.handle())));
            match app.call(ns, &body, &ctx) {
                Ok(running) => match running.await {
                    Ok(value) => Reply::ok(id, value),
                    Err(message) => Reply::err(id, message),
                },
                Err(e) => {
                    gtk4::glib::g_debug!("pikko-app", "refused: {e}");
                    refused_with(id, e.words())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rules are tested with the bridge, on every pull request. Here:
    /// the host hands them the registry's own apps.
    #[test]
    fn the_registrys_namespaces_are_kept_from_the_old_path() {
        let mut seen = 0;
        for ns in pikko_apps_registry::APPS.iter().flat_map(|e| e.owns) {
            let raw = format!(r#"{{"id":4,"body":{{"call":"{ns}_anything"}}}}"#);
            assert!(
                matches!(
                    decode_legacy(AppId::Calculator, &raw),
                    Err(CallError::NotAllowed(_))
                ),
                "{ns}"
            );
            seen += 1;
        }
        assert!(seen > 0);
    }
}
