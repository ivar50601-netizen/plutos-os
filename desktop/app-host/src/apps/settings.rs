//! Settings, on the host: a thin adapter from `AppBackend` to the
//! `pikko-settings` library (which has no GTK and so cannot name the host's
//! types). Every page's calls are answered there; this file only passes them
//! through, and holds the one thing a page may not do for itself, the native
//! secret dialog, for the calls that need it.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::io::Read;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::StreamExt;
use gtk4::glib;
use pikko_app_bridge::{AiEvent, AppCall, SettingsEvent};
use pikko_ipc::{Request, Response};
use pikko_settings::{AgentPort, Ai, Appearance, EventSink, LinkPort, Ports, SettingsBackend};
use pikko_shell_core::agent::{AgentClient, AgentSignal};
use pikko_web_host::scheme::Dynamic;
use serde_json::Value;

use crate::backend::{AppBackend, AppCtx};
use crate::pam_change::PamChanger;
use crate::pick::{self, PickKind};
use crate::secret_dialog;
use crate::window::WindowHandle;

/// The window's page, as the library's events see it: every event goes out
/// through the host's tagged emit.
struct PageSink(WindowHandle);

impl EventSink for PageSink {
    fn emit(&self, tag: &str, json: &str) {
        self.0.emit_tagged(tag, json);
    }
}

/// The four bundled wallpapers, small, shown on the Appearance page.
const BUNDLED: [(&str, &[u8]); 4] = [
    (
        "sunrise",
        include_bytes!("../../../session/data/wallpapers/thumbs/sunrise.jpg"),
    ),
    (
        "dawn",
        include_bytes!("../../../session/data/wallpapers/thumbs/dawn.jpg"),
    ),
    (
        "night",
        include_bytes!("../../../session/data/wallpapers/thumbs/night.jpg"),
    ),
    (
        "monsoon",
        include_bytes!("../../../session/data/wallpapers/thumbs/monsoon.jpg"),
    ),
];

/// A theme pack is at most 16 KB; one byte more is read so a larger file is
/// seen to be larger.
const MAX_PACK_READ: u64 = 16 * 1024 + 1;
/// Thumbnails kept in memory for the page's photo list.
const MAX_THUMBS: usize = 24;

/// agentd for the AI & privacy page: the shell's client, run on this app's
/// own runtime (the client needs one; the window's main loop is GLib's).
struct HostAgent {
    client: AgentClient,
    rt: tokio::runtime::Handle,
}

#[async_trait(?Send)]
impl AgentPort for HostAgent {
    async fn call(&self, req: Request) -> Result<Response, String> {
        let client = self.client.clone();
        self.rt
            .spawn(async move { client.call(req).await })
            .await
            .map_err(|_| AGENT_FAILED.to_owned())?
            .map_err(|e| e.to_string())
    }
}

/// The phone link service, for the "Control from your phone" card: its local
/// control socket, beside agentd's, on this app's own runtime.
struct HostLink {
    client: pikko_shell_core::phonelink::LinkClient,
    rt: tokio::runtime::Handle,
}

#[async_trait(?Send)]
impl LinkPort for HostLink {
    async fn call(&self, cmd: Value) -> Result<Value, String> {
        let client = self.client.clone();
        self.rt
            .spawn(async move { client.call(cmd).await })
            .await
            .map_err(|_| pikko_shell_core::phonelink::NOT_RUNNING.to_owned())?
    }

    fn start_service(&self) {
        // The unit only runs while the switch file is there. Best effort: the
        // card keeps asking until the service answers.
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "start", "pikko-linkd.service"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

const AGENT_FAILED: &str = "I couldn't reach Plutos's assistant.";

pub struct Settings {
    inner: SettingsBackend,
    runtime: OnceCell<tokio::runtime::Runtime>,
    /// The key window is open (or its answer is on its way to agentd): a
    /// second request waits for the first, so a key is stored once.
    key_busy: Cell<bool>,
    /// The password window is open (or PAM is working): a second request is
    /// refused, so a password is changed once.
    password_busy: Cell<bool>,
    /// The page that gets agentd's events: the window of the latest
    /// `AiOverview`.
    target: Rc<RefCell<Option<crate::window::WindowHandle>>>,
    /// The task that follows agentd's events while the page is open.
    events: RefCell<Option<tokio::task::JoinHandle<()>>>,
}

impl Settings {
    pub fn new() -> Settings {
        Settings {
            inner: SettingsBackend::new(Ports::production()),
            runtime: OnceCell::new(),
            key_busy: Cell::new(false),
            password_busy: Cell::new(false),
            target: Rc::new(RefCell::new(None)),
            events: RefCell::new(None),
        }
    }

    fn rt(&self) -> Result<&tokio::runtime::Runtime, String> {
        if self.runtime.get().is_none() {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("pikko-agent")
                .enable_all()
                .build()
                .map_err(|_| AGENT_FAILED.to_owned())?;
            let _ = self.runtime.set(rt);
        }
        self.runtime.get().ok_or_else(|| AGENT_FAILED.to_owned())
    }

    fn link(&self, ctx: &AppCtx) -> Result<HostLink, String> {
        Ok(HostLink {
            client: pikko_shell_core::phonelink::LinkClient::beside(ctx.agent.socket()),
            rt: self.rt()?.handle().clone(),
        })
    }

    fn agent(&self, ctx: &AppCtx) -> Result<HostAgent, String> {
        Ok(HostAgent {
            client: ctx.agent.clone(),
            rt: self.rt()?.handle().clone(),
        })
    }

    /// Passes agentd's `DeviceOnly` and `Changed` events on to the page, one
    /// `ai` event for each, for as long as the page is open (`flush` stops
    /// it). The window that listens is the one of the latest `AiOverview`.
    fn follow_agent(&self, ctx: &AppCtx) -> Result<(), String> {
        *self.target.borrow_mut() = Some(ctx.window.clone());
        if self.events.borrow().is_some() {
            return Ok(());
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AiEvent>();
        let client = ctx.agent.clone();
        let task = self.rt()?.spawn(async move {
            let mut signals = Box::pin(client.signals());
            while let Some(signal) = signals.next().await {
                let AgentSignal::Event(event) = signal else {
                    continue;
                };
                let event = match event {
                    Response::DeviceOnly { on } => AiEvent::DeviceOnly { on },
                    Response::Changed { .. } => AiEvent::Changed,
                    _ => continue,
                };
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        *self.events.borrow_mut() = Some(task);
        let target = self.target.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(event) = rx.recv().await {
                let Ok(json) = serde_json::to_string(&SettingsEvent::Ai(event)) else {
                    continue;
                };
                if let Some(window) = target.borrow().as_ref() {
                    window.emit_tagged("ai", &json);
                }
            }
        });
        Ok(())
    }

    /// The three password fields are typed in the host's own window and go
    /// straight to PAM, on a thread of their own (a wrong password makes PAM
    /// wait): the page never sees them, and nothing here logs them. Only the
    /// signed-in person's own password. Cancel changes nothing (`null`).
    async fn change_password(&self, ctx: &AppCtx) -> Result<Value, String> {
        if self.password_busy.replace(true) {
            return Err("The password window is already open.".into());
        }
        let result = async {
            let user = self.inner.accounts().my_user_name().await?;
            let Some(parent) = ctx.window.parent() else {
                return Err("I couldn't open the password window.".to_owned());
            };
            let Some(fields) = secret_dialog::ask_password_change(&parent).await else {
                return Ok(Value::Null);
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            let spawned = std::thread::Builder::new()
                .name("pikko-passwd".into())
                .spawn(move || {
                    let reply = pikko_settings::backend::accounts::change_password(
                        &PamChanger::new(&user),
                        fields.current,
                        fields.new,
                        fields.repeat,
                    );
                    let _ = tx.send(reply);
                });
            if spawned.is_err() {
                return Err("I couldn't change the password.".to_owned());
            }
            let reply = rx
                .await
                .map_err(|_| "I couldn't change the password.".to_owned())?;
            serde_json::to_value(reply).map_err(|_| "I couldn't change the password.".to_owned())
        }
        .await;
        self.password_busy.set(false);
        result
    }

    /// The key is typed in the host's own window and goes straight to agentd:
    /// the page never sees it, and nothing here logs it. Cancel stores
    /// nothing.
    async fn set_key(&self, ctx: &AppCtx) -> Result<Value, String> {
        if self.key_busy.replace(true) {
            return Err("The key window is already open.".into());
        }
        let result = async {
            let Some(parent) = ctx.window.parent() else {
                return Err("I couldn't open the key window.".to_owned());
            };
            let Some(key) = secret_dialog::ask(&parent, "Cloud AI key", "Cloud AI key").await
            else {
                return Ok(Ai::key_cancelled());
            };
            let agent = self.agent(ctx)?;
            self.inner.ai().set_key(&agent, key).await
        }
        .await;
        self.key_busy.set(false);
        result
    }

    /// For developers, "Add a server by address": the address and a token
    /// are asked in the host's own window and go straight to agentd. Null
    /// when the person cancelled.
    async fn add_connector(&self, ctx: &AppCtx) -> Result<Value, String> {
        if self.key_busy.replace(true) {
            return Err("The window is already open.".into());
        }
        let result = async {
            let Some(parent) = ctx.window.parent() else {
                return Err("I couldn't open the window.".to_owned());
            };
            let Some(answer) = secret_dialog::ask_connector(&parent).await else {
                return Ok(Value::Null);
            };
            let agent = self.agent(ctx)?;
            pikko_settings::backend::connectors::add(&agent, &answer.address, answer.token).await
        }
        .await;
        self.key_busy.set(false);
        result
    }
}

#[async_trait(?Send)]
impl AppBackend for Settings {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        self.inner.set_sink(Rc::new(PageSink(ctx.window.clone())));
        // The hotspot's password is asked here, in the host's own window,
        // and goes straight into NetworkManager: never through the page.
        if let AppCall::NetHotspotSet { on: true, ssid } = &call {
            self.inner.hotspot_check(ssid)?;
            let Some(parent) = ctx.window.parent() else {
                return Err("I couldn't open the password window.".into());
            };
            // Cancel changes nothing.
            let Some(password) =
                secret_dialog::ask(&parent, "Hotspot password", "Hotspot password").await
            else {
                return Ok(Value::Null);
            };
            return self.inner.hotspot_on(ssid, password.expose()).await;
        }
        match call {
            AppCall::AiSetKey => self.set_key(ctx).await,
            AppCall::AiConnectorAdd => self.add_connector(ctx).await,
            // The picture is chosen in the host's own dialog; the page never
            // names a path.
            AppCall::AccountsPickPicture => {
                let Some(path) = pick::pick_file(PickKind::Image).await else {
                    return Ok(Value::Null);
                };
                self.inner.accounts().set_picture(path).await
            }
            AppCall::AccountsChangePassword => self.change_password(ctx).await,
            // The folder is chosen in the host's own dialog; the page never
            // names a path.
            AppCall::AiAddCloudFolder => {
                let Some(path) = pick::pick_folder().await else {
                    return Ok(Value::Null);
                };
                let agent = self.agent(ctx)?;
                self.inner.ai().add_folder(&agent, &path).await
            }
            AppCall::AiOverview => {
                self.follow_agent(ctx)?;
                self.inner.handle_ai(call, &self.agent(ctx)?).await
            }
            c @ (AppCall::AiSetTier { .. }
            | AppCall::AiSetDeviceOnly { .. }
            | AppCall::AiSetPref { .. }
            | AppCall::AiRemoveCloudFolder { .. }
            | AppCall::AiNeverShowList
            | AppCall::AiNeverShowSet { .. }
            | AppCall::AiPrivacyDashboard
            | AppCall::AiConnectorList
            | AppCall::AiConnectorRemove { .. }
            | AppCall::AiConnectorAllowChanges { .. }
            | AppCall::AiConnectorRefresh { .. }
            | AppCall::AiRepeats
            | AppCall::AiRepeatsSet { .. }
            | AppCall::AiRepeatsClear
            | AppCall::DevInfo
            | AppCall::DevSetSsh { .. }) => self.inner.handle_ai(c, &self.agent(ctx)?).await,
            c @ (AppCall::PhoneInfo
            | AppCall::PhoneSetOn { .. }
            | AppCall::PhonePairStart
            | AppCall::PhonePairCancel
            | AppCall::PhoneAllow { .. }
            | AppCall::PhoneDeny
            | AppCall::PhoneRemove { .. }
            | AppCall::PhoneRemoveAll) => self.inner.handle_phone(c, &self.link(ctx)?).await,
            // The picture, the save place and the theme file are chosen in
            // the host's own dialogs; the page never names a path.
            AppCall::WallpaperPickPhoto => {
                let Some(path) = pick::pick_file(PickKind::Image).await else {
                    return Ok(Value::Null);
                };
                self.inner.wallpaper_keep(path).await
            }
            AppCall::ThemeExport => {
                let json = self.inner.theme_export_json()?;
                let Some(path) = pick::save_file("my-pikko-theme.json").await else {
                    return Ok(Value::Null);
                };
                std::fs::write(&path, json.as_bytes())
                    .map_err(|_| "I couldn't save that file.".to_string())?;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Ok(Value::String(name))
            }
            AppCall::ThemeImport => {
                let Some(path) = pick::pick_file(PickKind::Any).await else {
                    return Ok(Value::Null);
                };
                let mut text = String::new();
                std::fs::File::open(&path)
                    .and_then(|f| f.take(MAX_PACK_READ).read_to_string(&mut text))
                    .map_err(|_| "I couldn't read that file.".to_string())?;
                self.inner.theme_import_json(&text)
            }
            other => self.inner.handle(other).await,
        }
    }

    /// `settings/wallpaper/bundled/<name>.jpg` (the four bundled pictures)
    /// and `settings/wallpaper/photo/<name>` (a small copy of a kept photo; only names
    /// the host issued are served).
    fn dynamic(&self) -> Option<Dynamic> {
        let appearance = Appearance::production();
        let accounts = pikko_settings::backend::accounts::Accounts::production();
        let thumbs: RefCell<HashMap<String, glib::Bytes>> = RefCell::new(HashMap::new());
        Some(Rc::new(move |key| {
            if let Some(file) = key.strip_prefix("settings/wallpaper/bundled/") {
                let name = file.strip_suffix(".jpg")?;
                let (_, data) = BUNDLED.iter().find(|(n, _)| *n == name)?;
                return Some((glib::Bytes::from_static(data), "image/jpeg".to_owned()));
            }
            // The signed-in person's own picture copy, by its made name.
            if let Some(name) = key.strip_prefix("settings/accounts/picture/") {
                let jpeg = accounts.picture_bytes(name)?;
                return Some((glib::Bytes::from_owned(jpeg), "image/jpeg".to_owned()));
            }
            let name = key.strip_prefix("settings/wallpaper/photo/")?;
            if let Some(b) = thumbs.borrow().get(name) {
                return Some((b.clone(), "image/jpeg".to_owned()));
            }
            let jpeg = glib::Bytes::from_owned(appearance.thumbnail(name)?);
            let mut cache = thumbs.borrow_mut();
            if cache.len() >= MAX_THUMBS {
                cache.clear();
            }
            cache.insert(name.to_owned(), jpeg.clone());
            Some((jpeg, "image/jpeg".to_owned()))
        }))
    }

    /// The page is going: the microphone test goes with it.
    fn flush(&self, _closing_last: bool) {
        self.inner.stop_mic();
        // agentd's events are not followed while the page is closed.
        if let Some(task) = self.events.borrow_mut().take() {
            task.abort();
        }
        *self.target.borrow_mut() = None;
    }
}
