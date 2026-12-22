//! Web views: one WebKit context, one ephemeral network session and one web
//! process for all of them, the loading rules, the bridge and events.

use std::rc::Rc;

use futures_util::FutureExt;
use futures_util::future::LocalBoxFuture;
use gtk4::{gdk, gio, glib};
use pikko_bridge::{
    BridgeError, Envelope, Event, MAX_MESSAGE_BYTES, Reply, Surface, TextScale, decode,
};
use serde_json::Value;
use webkit6::prelude::*;
use webkit6::{
    CacheModel, HardwareAccelerationPolicy, MemoryPressureSettings, NavigationPolicyDecision,
    NetworkSession, PolicyDecisionType, Settings, UserContentManager, WebContext, WebView,
    javascriptcore,
};

use crate::scheme::surface_prefix;
use crate::stats;

/// The web process's memory-pressure limit, in MB.
pub const MEMORY_LIMIT_MB: u32 = 150;
/// The script message handler pages post to:
/// `window.webkit.messageHandlers.pikko.postMessage(JSON.stringify(envelope))`.
pub const MESSAGE_HANDLER: &str = "pikko";
/// Developer extras (the inspector) exist only in debug test-hooks builds.
pub const DEVELOPER_EXTRAS: bool = cfg!(all(debug_assertions, feature = "test-hooks"));

/// Removes `WEBKIT_INSPECTOR_SERVER` and `WEBKIT_INSPECTOR_HTTP_SERVER` from
/// the environment (builds without test-hooks), so no remote inspector can
/// be switched on from the session's environment. Does nothing in test-hooks
/// builds.
///
/// # Safety
/// Changes the process environment: call it first thing in `main`, before
/// any other thread exists (so before GTK or WebKit start).
pub unsafe fn scrub_inspector_env() {
    if cfg!(feature = "test-hooks") {
        return;
    }
    for name in INSPECTOR_VARIABLES {
        // SAFETY: the caller guarantees no other thread runs yet.
        unsafe { std::env::remove_var(name) };
    }
}

/// Answers one decoded call for one surface.
pub type Handler = Rc<dyn Fn(Envelope) -> LocalBoxFuture<'static, Result<Value, String>>>;

/// Owns the one WebKit context and network session; every view it creates
/// shares the web process of the first live one.
pub struct ShellViews {
    context: WebContext,
    session: NetworkSession,
    live: Vec<glib::WeakRef<WebView>>,
}

/// The inspector variables [`scrub_inspector_env`] removes.
pub const INSPECTOR_VARIABLES: [&str; 2] =
    ["WEBKIT_INSPECTOR_SERVER", "WEBKIT_INSPECTOR_HTTP_SERVER"];

/// [`ShellViews::new`] refused to start: this inspector variable is set in a
/// build without test hooks, so the process didn't call
/// [`scrub_inspector_env`] first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InspectorEnabled(pub &'static str);

impl std::fmt::Display for InspectorEnabled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is set, which would open WebKit's remote inspector; not starting web views",
            self.0
        )
    }
}

impl std::error::Error for InspectorEnabled {}

/// The first inspector variable `is_set` reports, in builds without test
/// hooks; `None` in test-hooks builds.
fn inspector_enabled(is_set: impl Fn(&str) -> bool) -> Option<InspectorEnabled> {
    if cfg!(feature = "test-hooks") {
        return None;
    }
    INSPECTOR_VARIABLES
        .into_iter()
        .find(|name| is_set(name))
        .map(InspectorEnabled)
}

impl ShellViews {
    /// A context with the `DocumentViewer` cache model (no disk cache, small
    /// memory cache) and a 150 MB memory-pressure limit, and an ephemeral
    /// network session (nothing stored on disk).
    ///
    /// In builds without test hooks it refuses to start (one warning, then
    /// [`InspectorEnabled`]) while an inspector variable is set: removing it
    /// here would not be safe (threads already run), so a host must call
    /// [`scrub_inspector_env`] first thing in `main`. The check comes before
    /// anything WebKit.
    pub fn new() -> Result<ShellViews, InspectorEnabled> {
        if let Some(refused) = inspector_enabled(|name| std::env::var_os(name).is_some()) {
            glib::g_warning!("pikko-web-host", "{refused}");
            return Err(refused);
        }
        ensure_font_dpi();
        let mut pressure = MemoryPressureSettings::new();
        pressure.set_memory_limit(MEMORY_LIMIT_MB);
        let context = WebContext::builder()
            .memory_pressure_settings(&pressure)
            .build();
        context.set_cache_model(CacheModel::DocumentViewer);
        // Pages follow the person's languages (Office's Tamil, Task 33),
        // as the session names them, whether or not a locale is built for
        // them; WebKit on its own reads only an installed locale.
        let names = glib::language_names();
        let langs = preferred_languages(names.iter().map(|n| n.as_str()));
        if !langs.is_empty() {
            let langs: Vec<&str> = langs.iter().map(String::as_str).collect();
            context.set_preferred_languages(&langs);
        }
        let session = NetworkSession::new_ephemeral();
        // Nothing is ever downloaded.
        session.connect_download_started(|_, download| {
            let uri = download
                .request()
                .and_then(|r| r.uri())
                .map(|u| u.to_string())
                .unwrap_or_default();
            stats::record_refused(&format!("download {uri}"));
            download.cancel();
        });
        Ok(ShellViews {
            context,
            session,
            live: Vec::new(),
        })
    }

    pub fn context(&self) -> &WebContext {
        &self.context
    }

    pub fn network_session(&self) -> &NetworkSession {
        &self.session
    }

    /// The web process died: the views still live are on no process, so
    /// the next view made starts a new one (with this context and
    /// session), and those after it share that one. (Reloading the old
    /// views would start one process each.)
    pub fn process_died(&mut self) {
        self.live.clear();
    }

    /// A new view for `surface`, related to the first live view so it uses
    /// the same web process. It has its own content manager, so the bridge
    /// knows which view (and so which surface) a message came from. Nothing
    /// is loaded yet; show its window only after `LoadEvent::Finished`
    /// ([`present_when_loaded`]).
    pub fn create(&mut self, surface: Surface) -> WebView {
        self.create_in(surface_prefix(surface))
    }

    /// Like [`ShellViews::create`] for a page that is not a shell surface
    /// (an app's, `pikko://app/<app>/`): its view may navigate only inside
    /// `prefix`.
    pub fn create_in(&mut self, prefix: String) -> WebView {
        self.create_with_frames(prefix, Vec::new())
    }

    /// [`ShellViews::create_in`] for a page that shows other pages in frames
    /// (Office shows its editors): its frames may also load the folders in
    /// `frames`. The view itself still navigates only inside `prefix`.
    pub fn create_with_frames(&mut self, prefix: String, frames: Vec<String>) -> WebView {
        self.live.retain(|v| v.upgrade().is_some());
        let builder = WebView::builder()
            .user_content_manager(&UserContentManager::new())
            .settings(&view_settings());
        let builder = match self.live.iter().find_map(glib::WeakRef::upgrade) {
            Some(first) => builder.related_view(&first),
            None => builder
                .web_context(&self.context)
                .network_session(&self.session),
        };
        let view = builder.build();
        apply_rules(&view, prefix, frames);
        self.live.push(view.downgrade());
        view
    }
}

/// GTK's font DPI as WebKit needs it. WebKitGTK scales each page's zoom
/// by the desktop text scale it reads from GTK's `gtk-xft-dpi`. While that
/// is unset (-1: nothing in the session gave it, as in the rig), every view
/// after the first came up with a zoom level of NaN, so its page laid out
/// at an impossible size and none of it was drawn (Task 18: the control
/// centre next to a menu bar; the dock next to one too). Unset, it is set
/// here, before any view, from GNOME's `text-scaling-factor` (the same
/// 0.5–3.0 range as [`TextScale`], 1 when it can't be read) at 96 dpi. A
/// value the session gave is left alone.
fn ensure_font_dpi() {
    let Some(gtk) = gtk4::Settings::default() else {
        return;
    };
    if gtk.gtk_xft_dpi() > 0 {
        return;
    }
    let scale = TextScale::new(gnome_text_scaling_factor().unwrap_or(1.0)).get();
    let dpi = (96.0 * 1024.0 * f64::from(scale)).round() as i32;
    eprintln!("pikko-web-host: GTK had no font DPI; using {dpi} (text scale {scale})");
    gtk.set_gtk_xft_dpi(dpi);
}

/// GNOME's `text-scaling-factor`, when its schema is installed.
fn gnome_text_scaling_factor() -> Option<f64> {
    const SCHEMA: &str = "org.gnome.desktop.interface";
    const KEY: &str = "text-scaling-factor";
    let source = gio::SettingsSchemaSource::default()?;
    let schema = source.lookup(SCHEMA, true)?;
    schema
        .has_key(KEY)
        .then(|| gio::Settings::new(SCHEMA).double(KEY))
}

/// The settings every view gets.
pub fn view_settings() -> Settings {
    let s = Settings::new();
    s.set_enable_webgl(false);
    s.set_enable_media(false);
    s.set_enable_media_stream(false);
    s.set_enable_mediasource(false);
    s.set_enable_encrypted_media(false);
    s.set_enable_webaudio(false);
    s.set_enable_webrtc(false);
    s.set_enable_page_cache(false);
    s.set_enable_html5_local_storage(false);
    s.set_enable_html5_database(false);
    s.set_enable_developer_extras(DEVELOPER_EXTRAS);
    s.set_enable_write_console_messages_to_stdout(cfg!(feature = "test-hooks"));
    s.set_javascript_can_open_windows_automatically(false);
    s.set_javascript_can_access_clipboard(false);
    s.set_enable_dns_prefetching(false);
    s.set_enable_back_forward_navigation_gestures(false);
    s.set_enable_fullscreen(false);
    // Hyperlink auditing (<a ping>) needs no switch: the setting is a
    // deprecated no-op in WebKitGTK 2.52 (it only logs a warning), and pings
    // are requests that `connect-src 'none'` refuses.
    s.set_enable_site_specific_quirks(false);
    // Left alone unless asked (see `acceleration_policy`).
    if let Some(policy) = acceleration_policy(std::env::var("PIKKO_WEBKIT_ACCEL").ok().as_deref()) {
        s.set_hardware_acceleration_policy(policy);
    }
    s
}

/// WebKit's compositing policy, by name, for trying it on real hardware
/// without a rebuild: `PIKKO_WEBKIT_ACCEL=always` composites every page from
/// its first frame (no switch into accelerated mode when the first
/// animation starts), `never` is software; unset leaves WebKit's default. (WebKitGTK no longer
/// has the old on-demand policy: the binding offers only these two.)
/// Unset or anything else changes nothing.
pub fn acceleration_policy(name: Option<&str>) -> Option<HardwareAccelerationPolicy> {
    match name? {
        "always" => Some(HardwareAccelerationPolicy::Always),
        "never" => Some(HardwareAccelerationPolicy::Never),
        _ => None,
    }
}

/// The loading rules: navigation stays inside the view's own surface folder
/// (`prefix`, `pikko://shell/<dir>/`), but a frame in the page may also load
/// the folders in `frames`; new windows are never opened,
/// permission requests are denied, and none of a browser's own UI appears:
/// no context menu, file chooser, script dialog, print dialog or
/// fullscreen. The background is transparent (no white flash).
fn apply_rules(view: &WebView, prefix: String, frames: Vec<String>) {
    view.connect_decide_policy(move |_, decision, kind| match kind {
        // Asked for the view and for every frame in it, without saying which:
        // a frame's folder passes here, and the response below refuses it for
        // the view itself.
        PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction => {
            let uri = decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                .and_then(|a| a.request())
                .and_then(|r| r.uri())
                .map(|u| u.to_string())
                .unwrap_or_default();
            let allowed =
                uri.starts_with(&prefix) || frames.iter().any(|f| uri.starts_with(f.as_str()));
            if kind == PolicyDecisionType::NewWindowAction || !allowed {
                stats::record_refused(&uri);
                decision.ignore();
                true
            } else {
                false
            }
        }
        // A response WebKit can't show would become a download: refuse it.
        // Refuse a frame's folder to the view itself, too.
        PolicyDecisionType::Response => {
            let response = decision.downcast_ref::<webkit6::ResponsePolicyDecision>();
            let uri = response
                .filter(|d| d.is_main_frame_main_resource())
                .and_then(|d| d.request())
                .and_then(|r| r.uri());
            let outside = uri.filter(|u| !u.starts_with(&prefix));
            if let Some(uri) = &outside {
                stats::record_refused(uri);
            }
            if outside.is_none() && response.is_some_and(|d| d.is_mime_type_supported()) {
                false
            } else {
                decision.ignore();
                true
            }
        }
        _ => false,
    });
    view.connect_create(|_, _| None);
    view.connect_permission_request(|_, request| {
        request.deny();
        true
    });
    view.connect_context_menu(|_, _, _| true);
    view.connect_run_file_chooser(|_, request| {
        request.cancel();
        true
    });
    // Handled: nothing is shown; alert returns, confirm is false, prompt null.
    view.connect_script_dialog(|_, _| true);
    view.connect_print(|_, _| true);
    view.connect_enter_fullscreen(|_| true);
    view.set_background_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
}

/// Presents `window` once `view` has finished loading (never before, so
/// there is no white flash).
pub fn present_when_loaded(view: &WebView, window: &gtk4::Window) {
    let window = window.downgrade();
    view.connect_load_changed(move |_, event| {
        if event == webkit6::LoadEvent::Finished
            && let Some(w) = window.upgrade()
        {
            w.present();
        }
    });
}

/// The id of a message that failed to decode, when it can be read, so the
/// page's reply still carries it; else 0.
pub fn id_of(raw: &str) -> u32 {
    if raw.len() > MAX_MESSAGE_BYTES {
        return 0;
    }
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("id").and_then(Value::as_u64))
        .and_then(|id| u32::try_from(id).ok())
        .unwrap_or(0)
}

/// One message from `surface` through decode, the surface's permissions and
/// `handler`. A message that is refused is counted and replies `{err}`
/// without reaching `handler`. The test hooks' `CallAs` uses this same path.
pub async fn dispatch(surface: Surface, raw: &str, handler: &Handler) -> Reply {
    match decode(surface, raw) {
        Ok(envelope) => {
            let id = envelope.id;
            match handler(envelope).await {
                Ok(value) => Reply::ok(id, value),
                Err(message) => Reply::err(id, message),
            }
        }
        Err(e) => refused(id_of(raw), e),
    }
}

fn refused(id: u32, e: BridgeError) -> Reply {
    refused_with(id, e.to_string())
}

/// A message that did not pass a host's own decode: counted as a bridge
/// error, and answered with `{err}` carrying `id`.
pub fn refused_with(id: u32, message: String) -> Reply {
    stats::record_bridge_error();
    Reply::err(id, message)
}

/// Answers one raw message (`None` when the page sent something that is not
/// a string) with a reply. Used by hosts that decode with their own bridge.
pub type RawHandler = Rc<dyn Fn(Option<String>) -> LocalBoxFuture<'static, Reply>>;

/// Attaches the bridge to `view`: a script message handler with replies,
/// named `pikko`. Messages are JSON strings; the surface is the one given
/// here, never anything the message says.
pub fn bridge_attach(view: &WebView, surface: Surface, handler: Handler) {
    bridge_attach_raw(
        view,
        Rc::new(move |raw| {
            let handler = handler.clone();
            async move {
                match raw {
                    Some(raw) => dispatch(surface, &raw, &handler).await,
                    None => refused(0, BridgeError::Malformed),
                }
            }
            .boxed_local()
        }),
    );
}

/// [`bridge_attach`] for a host with its own message types (the app host):
/// the same one message handler with replies, with `handler` doing the
/// decoding. `None` is a message that was not a string.
pub fn bridge_attach_raw(view: &WebView, handler: RawHandler) {
    let Some(ucm) = view.user_content_manager() else {
        return;
    };
    ucm.register_script_message_handler_with_reply(MESSAGE_HANDLER, None);
    ucm.connect_script_message_with_reply_received(
        Some(MESSAGE_HANDLER),
        move |_, value, reply| {
            let raw = value.is_string().then(|| value.to_str().to_string());
            let js_context = value.context();
            let reply = reply.clone();
            let handler = handler.clone();
            glib::MainContext::default().spawn_local(async move {
                let answer = handler(raw).await;
                let json = serde_json::to_string(&answer).unwrap_or_default();
                match js_context {
                    Some(ctx) => reply.return_value(&javascriptcore::Value::from_json(&ctx, &json)),
                    None => reply.return_error_message("no reply"),
                }
            });
            true
        },
    );
}

/// Sends `ev` to the page: `window.__pikko.onEvent(e)` through the
/// call-function API, with `e` passed as data, never spliced into script
/// text. `e` is the event's JSON text, which the page parses: WebKit turns
/// GVariant arguments into JavaScript only for numbers, strings and `a{sv}`
/// objects (booleans, arrays and null are refused), and events hold all
/// three.
pub fn emit(view: &WebView, ev: &Event) {
    let Ok(json) = serde_json::to_string(ev) else {
        return;
    };
    emit_json(view, &json);
}

/// What a panel's page is asked to play: `window.__pikkoMotion(state)`
/// (ui/src/lib/motion.ts), which sets `data-motion` on the page so its CSS
/// plays the enter or the exit. A page that doesn't have it ignores this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Enter,
    Exit,
}

/// Asks `view`'s page to play `motion`. The state is passed as data, never
/// spliced into the script.
pub fn motion(view: &WebView, motion: Motion) {
    let state = match motion {
        Motion::Enter => "enter",
        Motion::Exit => "exit",
    };
    let args = glib::VariantDict::new(None);
    args.insert_value("s", &state.to_variant());
    view.call_async_javascript_function(
        "if (window.__pikkoMotion) { window.__pikkoMotion(s); }",
        Some(&args.end()),
        None,
        None,
        gio::Cancellable::NONE,
        |result| {
            if let Err(e) = result {
                glib::g_debug!("pikko-web-host", "motion not delivered: {e}");
            }
        },
    );
}

/// [`emit`] for an event already written as JSON text.
pub fn emit_json(view: &WebView, json: &str) {
    let args = glib::VariantDict::new(None);
    args.insert_value("e", &json.to_variant());
    view.call_async_javascript_function(
        "window.__pikko.onEvent(e)",
        Some(&args.end()),
        None,
        None,
        gio::Cancellable::NONE,
        |result| {
            if let Err(e) = result {
                glib::g_debug!("pikko-web-host", "event not delivered: {e}");
            }
        },
    );
}

/// The person's languages as WebKit takes them (`ta-IN`, then `ta`), most
/// wanted first, from GLib's list (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`,
/// `LANG`, each with its plainer forms). Codesets and modifiers are left
/// out, and so are `C` and `POSIX`: none at all leaves WebKit's own.
pub fn preferred_languages<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if n.contains(['.', '@']) || n == "C" || n == "POSIX" || n.is_empty() {
            continue;
        }
        let ok = n.split('_').count() <= 2
            && n.split('_').all(|p| {
                (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric())
            });
        if !ok {
            continue;
        }
        let l = match n.split_once('_') {
            Some((lang, region)) => format!(
                "{}-{}",
                lang.to_ascii_lowercase(),
                region.to_ascii_uppercase()
            ),
            None => n.to_ascii_lowercase(),
        };
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_follow_the_session_without_a_locale() {
        assert_eq!(preferred_languages(["ta", "C"]), ["ta"]);
        assert_eq!(
            preferred_languages(["ta_IN.UTF-8", "ta_IN", "ta.UTF-8", "ta", "C"]),
            ["ta-IN", "ta"]
        );
        assert_eq!(
            preferred_languages(["en_IN", "en", "ta_IN", "ta", "en", "C"]),
            ["en-IN", "en", "ta-IN", "ta"]
        );
        assert!(preferred_languages(["C.UTF-8", "C"]).is_empty());
        assert!(preferred_languages(["POSIX"]).is_empty());
        assert_eq!(
            preferred_languages(["sr_RS@latin", "sr_RS", "sr"]),
            ["sr-RS", "sr"]
        );
        // Nothing odd reaches WebKit.
        assert!(preferred_languages(["", "x y", "a_b_c", "ta\u{0}", "abcdefghi"]).is_empty());
    }

    #[test]
    fn the_acceleration_policy_is_only_changed_by_name() {
        assert_eq!(acceleration_policy(None), None);
        assert_eq!(acceleration_policy(Some("")), None);
        assert_eq!(acceleration_policy(Some("ALWAYS")), None);
        assert_eq!(
            acceleration_policy(Some("always")),
            Some(HardwareAccelerationPolicy::Always)
        );
        assert_eq!(
            acceleration_policy(Some("never")),
            Some(HardwareAccelerationPolicy::Never)
        );
        // The binding has no on-demand policy any more (WebKitGTK dropped it).
        assert_eq!(acceleration_policy(Some("on-demand")), None);
    }

    #[test]
    fn inspector_variables_are_refused_without_test_hooks() {
        let none = |_: &str| false;
        assert_eq!(inspector_enabled(none), None);
        let http = |n: &str| n == "WEBKIT_INSPECTOR_HTTP_SERVER";
        let both = |_: &str| true;
        if cfg!(feature = "test-hooks") {
            assert_eq!(inspector_enabled(http), None);
            assert_eq!(inspector_enabled(both), None);
        } else {
            assert_eq!(
                inspector_enabled(http),
                Some(InspectorEnabled("WEBKIT_INSPECTOR_HTTP_SERVER"))
            );
            assert_eq!(
                inspector_enabled(both),
                Some(InspectorEnabled("WEBKIT_INSPECTOR_SERVER"))
            );
        }
    }
}
