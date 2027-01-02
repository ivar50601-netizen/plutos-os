//! Pikko Settings' backend: one Rust module per page behind small port
//! traits ([`ports`]), so the logic runs against fakes in unit tests and
//! against the real system in `pikko-app settings`.
//!
//! This crate links GIO (D-Bus, gsettings) but never GTK, WebKit or the
//! layer-shell: the host (`pikko-app`) owns every window, and this crate only
//! answers the page's calls. The host's `AppBackend` lives in the `pikko-app`
//! binary, which cannot be a dependency of a library, so the host wraps
//! [`SettingsBackend`] in a thin adapter.

pub mod backend;
pub mod ports;
pub mod shellport;

use std::rc::Rc;

use pikko_app_bridge::{AppCall, PrefValue};
use pikko_ipc::Request;
use serde_json::Value;

pub use backend::EventSink;
pub use backend::ai::{AgentPort, Ai};
pub use backend::appearance::Appearance;
pub use backend::apps::{Apps, MimePort, PermPort};
pub use backend::displays::Displays;
pub use backend::language::Language;
pub use backend::net::{Net, NmPort, ProxyStore};
pub use backend::notifications::{Notifications, RulesStore};
pub use backend::phone::{LinkPort, Phone};
pub use backend::power::{Power, PowerPort};
pub use backend::prefs::{GSettingsStore, MemStore, PrefStore, Prefs};
pub use backend::sound::{Sound, SoundPort};
pub use ports::ShellPort;

/// The system as Settings sees it, one port per kind of thing. Later tasks
/// add fields.
#[derive(Clone)]
pub struct Ports {
    pub shell: Rc<dyn ShellPort>,
    pub prefs: Rc<dyn PrefStore>,
    pub nm: Rc<dyn NmPort>,
    pub proxy: Rc<dyn ProxyStore>,
    pub sound: Rc<dyn SoundPort>,
    pub power: Rc<dyn PowerPort>,
}

impl Ports {
    /// The real system.
    pub fn production() -> Ports {
        Ports {
            shell: Rc::new(shellport::ZbusShell::new()),
            prefs: Rc::new(GSettingsStore::new()),
            nm: Rc::new(backend::net_sys::ZbusNm::new()),
            proxy: Rc::new(backend::net_sys::GProxy::new()),
            sound: Rc::new(backend::sound_sys::PipeWire::new()),
            power: Rc::new(backend::power_sys::SystemPower::new()),
        }
    }
}

const PREFS_FAILED: &str = "I couldn't read that setting.";

pub struct SettingsBackend {
    ports: Ports,
    prefs: Prefs,
    net: Net,
    bluetooth: backend::bluetooth::Bluetooth,
    displays: Displays,
    sound: Sound,
    power: Power,
    appearance: Appearance,
    access: backend::access::Access,
    ai: Ai,
    pap: backend::pap::PapRights,
    phone: Phone,
    notifications: Notifications,
    input: backend::input::Input,
    apps: Apps,
    language: Language,
    time: backend::time::Time,
    about: backend::about::About,
    accounts: backend::accounts::Accounts,
    developers: backend::developers::Developers,
    print: backend::print::Print,
    storage: backend::storage::Storage,
    security: backend::security::Security,
    updates: backend::updates::Updates,
    update_channels: backend::update_channel::UpdateChannels,
}

impl SettingsBackend {
    pub fn new(ports: Ports) -> SettingsBackend {
        let prefs = Prefs::new(ports.prefs.clone());
        let net = Net::new(ports.nm.clone(), ports.proxy.clone());
        let bluetooth = backend::bluetooth::Bluetooth::new();
        let displays = Displays::new(ports.shell.clone(), backend::displays::displays_file());
        let sound = Sound::new(ports.sound.clone());
        let power = Power::new(ports.power.clone());
        let appearance = Appearance::production();
        let access = backend::access::Access::production();
        let ai = Ai::production(ports.sound.clone());
        let pap = backend::pap::PapRights::production();
        let phone = Phone::production();
        let notifications = Notifications::production();
        let input = backend::input::Input::production();
        let apps = Apps::production();
        let language = Language::production();
        let time = backend::time::Time::production();
        let about = backend::about::About::production();
        let accounts = backend::accounts::Accounts::production();
        let developers = backend::developers::Developers::production();
        let print = backend::print::Print::new();
        let storage = backend::storage::Storage::production(ports.shell.clone());
        let security = backend::security::Security::production();
        let updates = backend::updates::Updates::production();
        let update_channels = backend::update_channel::UpdateChannels::production();
        SettingsBackend {
            ports,
            prefs,
            net,
            bluetooth,
            displays,
            sound,
            power,
            appearance,
            access,
            ai,
            pap,
            phone,
            notifications,
            input,
            apps,
            language,
            time,
            about,
            accounts,
            developers,
            print,
            storage,
            security,
            updates,
            update_channels,
        }
    }

    /// Where this backend's events (`Pref`) go: the current window's page.
    /// The host sets it before it passes a call on.
    pub fn set_sink(&self, sink: Rc<dyn EventSink>) {
        self.net.set_sink(sink.clone());
        self.bluetooth.set_sink(sink.clone());
        self.displays.set_sink(sink.clone());
        self.sound.set_sink(sink.clone());
        self.prefs.set_sink(sink);
    }

    /// Turns the hotspot on with the password the host's own secret window
    /// got. The page's `NetHotspotSet` never carries it.
    pub async fn hotspot_on(&self, ssid: &str, password: &str) -> Result<Value, String> {
        self.net.hotspot_on(ssid, password).await
    }

    /// Checks a hotspot's name before the host asks for its password.
    pub fn hotspot_check(&self, ssid: &str) -> Result<(), String> {
        self.net.hotspot_check(ssid)
    }

    /// The Settings page is closing: the microphone test must not go on.
    pub fn stop_mic(&self) {
        self.sound.stop_mic();
        // Discovery must not outlive the page either.
        self.bluetooth.stop_scan();
    }

    pub fn appearance(&self) -> &Appearance {
        &self.appearance
    }

    /// Keeps a copy of the picture the host's own chooser returned
    /// (`WallpaperPickPhoto`); replies with the photo's name.
    pub async fn wallpaper_keep(&self, src: std::path::PathBuf) -> Result<Value, String> {
        let name = self.appearance.add_photo(src).await?;
        Ok(Value::String(name))
    }

    /// A theme pack for the host to save (`ThemeExport`).
    pub fn theme_export_json(&self) -> Result<String, String> {
        self.appearance.export_theme(&self.prefs)
    }

    /// Applies a theme pack's text the host read (`ThemeImport`).
    pub fn theme_import_json(&self, json: &str) -> Result<Value, String> {
        let name = self.appearance.import_theme(json, &self.prefs)?;
        Ok(Value::String(name))
    }

    /// The Accounts page's backend. The two calls that need one of the
    /// host's own windows (`AccountsPickPicture`, `AccountsChangePassword`)
    /// are answered by the host with [`backend::accounts::Accounts::set_picture`]
    /// and [`backend::accounts::change_password`].
    pub fn accounts(&self) -> &backend::accounts::Accounts {
        &self.accounts
    }

    pub fn ai(&self) -> &Ai {
        &self.ai
    }

    /// The AI & privacy page's calls, answered through agentd. The three that
    /// need one of the host's own windows (`AiSetKey`, `AiAddCloudFolder`,
    /// `AiConnectorAdd`) are answered by the host with [`Ai::set_key`],
    /// [`Ai::add_folder`] and [`backend::connectors::add`].
    pub async fn handle_ai(&self, call: AppCall, agent: &dyn AgentPort) -> Result<Value, String> {
        match call {
            AppCall::AiOverview => self.ai.overview(agent).await,
            AppCall::AiSetTier { action, tier } => self.ai.set_tier(agent, &action, tier).await,
            AppCall::AiSetDeviceOnly { on } => self.ai.set_device_only(agent, on).await,
            AppCall::AiSetPref { pref } => self.ai.set_pref(agent, pref).await,
            AppCall::AiRemoveCloudFolder { index } => self.ai.remove_folder(agent, index).await,
            AppCall::AiNeverShowList => self.ai.never_show_list(),
            AppCall::AiNeverShowSet { apps } => self.ai.never_show_set(&apps),
            AppCall::AiPrivacyDashboard => self.ai.privacy(agent).await,
            AppCall::AiRepeats => self.ai.repeats(agent, Request::Repeats).await,
            AppCall::AiRepeatsSet { on } => {
                self.ai.repeats(agent, Request::RepeatsSet { on }).await
            }
            AppCall::AiRepeatsClear => self.ai.repeats(agent, Request::RepeatsClear).await,
            AppCall::DevInfo => {
                let show = self.ai.show_me_how(agent).await?;
                self.developers.info(show).await
            }
            AppCall::AiConnectorList => backend::connectors::list(agent).await,
            AppCall::AiConnectorRemove { id } => backend::connectors::remove(agent, id).await,
            AppCall::AiConnectorAllowChanges { id, on } => {
                backend::connectors::allow_changes(agent, id, on).await
            }
            AppCall::AiConnectorRefresh { id } => backend::connectors::refresh(agent, id).await,
            AppCall::DevSetSsh { on } => {
                let show = self.ai.show_me_how(agent).await?;
                self.developers.set_ssh(on, show).await
            }
            _ => Err("That isn't in this preview of Plutos yet.".into()),
        }
    }

    /// The "Control from your phone" card's calls, answered through the link
    /// service's control socket.
    pub async fn handle_phone(&self, call: AppCall, link: &dyn LinkPort) -> Result<Value, String> {
        match call {
            AppCall::PhoneInfo => self.phone.info(link).await,
            AppCall::PhoneSetOn { on } => self.phone.set_on(link, on).await,
            AppCall::PhonePairStart => self.phone.pair_start(link).await,
            AppCall::PhonePairCancel => self.phone.pair_cancel(link).await,
            AppCall::PhoneAllow { code } => self.phone.allow(link, &code).await,
            AppCall::PhoneDeny => self.phone.deny(link).await,
            AppCall::PhoneRemove { id } => self.phone.remove(link, &id).await,
            AppCall::PhoneRemoveAll => self.phone.remove_all(link).await,
            _ => Err("That isn't in this preview of Plutos yet.".into()),
        }
    }

    /// `NotifyAlertPreview`: the alert sound chosen now, once, by the same
    /// player as the Sound page's previews (nothing for `off`).
    async fn alert_preview(&self) -> Result<Value, String> {
        use pikko_app_bridge::AlertSound;
        use pikko_syscore::prefs::PrefValue as Sys;
        let which = match self.prefs.get(pikko_syscore::prefs::PrefKey::AlertSound) {
            Ok(Sys::Str(s)) => match s.as_str() {
                "message" => AlertSound::Message,
                "bell" => AlertSound::Bell,
                "complete" => AlertSound::Complete,
                _ => return Ok(Value::Null),
            },
            _ => return Ok(Value::Null),
        };
        self.sound.play_alert(which).await
    }

    pub fn ports(&self) -> &Ports {
        &self.ports
    }

    /// One call from the Settings page that the host did not answer itself.
    /// Errors are plain words for the person. Each page's task adds its calls
    /// here, inside its own namespace.
    pub async fn handle(&self, call: AppCall) -> Result<Value, String> {
        match call {
            AppCall::PrefsGet { pref } => {
                let v = self.prefs.get(pref)?;
                serde_json::to_value(PrefValue::from_sys(&v)).map_err(|_| PREFS_FAILED.to_string())
            }
            AppCall::PrefsSet { pref, value } => {
                let value = value.to_sys();
                let scale = match value {
                    pikko_syscore::prefs::PrefValue::Double(d) => Some(d),
                    _ => None,
                };
                self.prefs.set(pref, value).map_err(|e| e.to_string())?;
                // The compositor hears of the few that are its own; the
                // setting is saved either way.
                if backend::access::needs_compositor(pref) {
                    let _ = self.access.apply(pref, scale).await;
                }
                Ok(Value::Null)
            }
            AppCall::AccessInfo => self.access.info().await,
            // The apps' rights: read here, changed only by the shell.
            AppCall::AiPapRights => self.pap.list(),
            AppCall::AiPapSet { app_id, rights } => {
                self.pap.set(self.ports.shell.as_ref(), &app_id, rights)
            }
            AppCall::NetWifiList => self.net.wifi_list().await,
            AppCall::NetWifiSetEnabled { on } => self.net.wifi_set_enabled(on).await,
            AppCall::NetWifiConnect { token } => self.net.wifi_connect(&token).await,
            AppCall::NetWifiForget { token } => self.net.wifi_forget(&token).await,
            AppCall::NetWifiHidden { ssid, security } => {
                self.net.wifi_hidden(&ssid, security).await
            }
            AppCall::NetWiredList => self.net.wired_list().await,
            AppCall::NetHotspotSet { on, .. } => self.net.hotspot_call(on).await,
            AppCall::NetVpnList => self.net.vpn_list().await,
            AppCall::NetVpnSet { token, on } => self.net.vpn_set(&token, on).await,
            AppCall::NetProxyGet => self.net.proxy_get(),
            AppCall::NetProxySet { mode } => self.net.proxy_set(&mode),
            AppCall::NetMeteredSet { token, on } => self.net.metered_set(&token, on).await,
            AppCall::BtList => self.bluetooth.list().await,
            AppCall::BtSetPowered { on } => self.bluetooth.set_powered(on).await,
            AppCall::BtScan { on } => self.bluetooth.scan(on).await,
            AppCall::BtPair { token } => self.bluetooth.pair(&token).await,
            AppCall::BtTrust { token, on } => self.bluetooth.trust(&token, on).await,
            AppCall::BtConnect { token } => self.bluetooth.connect(&token).await,
            AppCall::BtDisconnect { token } => self.bluetooth.disconnect(&token).await,
            AppCall::BtRemove { token } => self.bluetooth.remove(&token).await,
            AppCall::BtAnswer { id, accept, code } => self.bluetooth.answer(id, accept, code),
            AppCall::DisplaysList => self.displays.list(),
            AppCall::DisplaysSetLayout { head, x, y } => self.displays.set_layout(&head, x, y),
            AppCall::DisplaysMakeMain { head } => self.displays.make_main(&head),
            AppCall::DisplaysSetMode { head, mode_id } => self.displays.set_mode(&head, &mode_id),
            AppCall::DisplaysSetScale { head, scale_milli } => {
                self.displays.set_scale(&head, scale_milli)
            }
            AppCall::DisplaysSetUse { head, choice } => self.displays.set_use(&head, choice),
            AppCall::SoundList => self.sound.list().await,
            AppCall::SoundSetVolume { percent } => self.sound.set_volume(percent).await,
            AppCall::SoundSetOutput { node } => self.sound.set_output(node).await,
            AppCall::SoundSetInput { node } => self.sound.set_input(node).await,
            AppCall::SoundSetAppVolume { node, percent } => {
                self.sound.set_app_volume(node, percent).await
            }
            AppCall::SoundMicTest { on } => self.sound.mic_test(on).await,
            AppCall::SoundPlayAlert { which } => self.sound.play_alert(which).await,
            AppCall::PowerInfo => self.power.info().await,
            AppCall::PowerSetProfile { profile } => self.power.set_profile(profile).await,
            AppCall::PowerRestartIntoWindows => self.power.restart_into_windows().await,
            AppCall::NotifyRulesList => self.notifications.list(),
            AppCall::NotifyRuleSet { desktop_id, rule } => {
                self.notifications.set(&desktop_id, rule)
            }
            AppCall::NotifyAlertPreview => self.alert_preview().await,
            AppCall::AppsDefaultsList => self.apps.defaults_list(),
            AppCall::AppsDefaultSet { kind, desktop_id } => {
                self.apps.default_set(kind, &desktop_id)
            }
            AppCall::AppsStartupList => self.apps.startup_list(),
            AppCall::AppsStartupSet { desktop_id, on } => self.apps.startup_set(&desktop_id, on),
            AppCall::AppsPermissions => self.apps.permissions_list().await,
            AppCall::AppsRevoke { app_id, table } => self.apps.revoke(&app_id, table).await,
            AppCall::LangInfo => self.language.info_call(&self.prefs).await,
            AppCall::LangSetLanguage { locale } => {
                self.language.set_language(&self.prefs, &locale).await
            }
            AppCall::LangSetRegion { locale } => {
                self.language.set_region(&self.prefs, &locale).await
            }
            AppCall::LangSetLayouts { sources } => {
                self.language.set_layouts(&self.prefs, &sources).await
            }
            AppCall::LangSetIms { ids } => self.language.set_ims(&self.prefs, &ids).await,
            AppCall::TimeInfo => self.time.info().await,
            AppCall::TimeSetAuto { on } => self.time.set_auto(on).await,
            AppCall::TimeSetZone { zone } => self.time.set_zone(&zone).await,
            AppCall::AboutInfo => self.about.info(),
            AppCall::StorageInfo => self.storage.info(),
            AppCall::StorageFreeUp => self.storage.free_up(),
            AppCall::StorageBinInfo => self.storage.bin_info(),
            AppCall::StorageBinEmptyRequest => self.storage.empty_request(),
            AppCall::StorageBinEmptyConfirm => self.storage.empty_confirm(),
            AppCall::SecurityInfo => self.security.info(),
            AppCall::UpdatesInfo => self.updates.info(),
            AppCall::UpdatesSetMode { mode } => self.updates.set_mode(mode),
            AppCall::UpdatesSetWindow { from_hour, to_hour } => {
                self.updates.set_window(from_hour, to_hour)
            }
            AppCall::UpdatesRollback { id } => self.updates.rollback(&id),
            AppCall::UpdatesChannelInfo => self.update_channels.info().await,
            AppCall::UpdatesSetChannel { channel } => {
                self.update_channels.set_channel(channel).await
            }
            AppCall::UpdatesNow => self.update_channels.update_now().await,
            AppCall::AccountsList => self.accounts.list().await,
            AppCall::AccountsSetName { name } => self.accounts.set_name(&name).await,
            AppCall::PrintList => self.print.list().await,
            AppCall::PrintSetDefault { name } => self.print.set_default(&name).await,
            AppCall::PrintSetA4 { name } => self.print.set_a4(&name).await,
            AppCall::PrintDiscover => self.print.discover().await,
            AppCall::PrintAdd { token } => self.print.add(&token).await,
            AppCall::PrintRemove { name } => self.print.remove(&name).await,
            AppCall::ScanList => self.print.scan_list().await,
            AppCall::ScanToPdf { token } => self.print.scan_to_pdf(&token).await,
            // A fixed ask: the shell takes only the closed list's wire name.
            AppCall::DevAskTools => {
                self.ports
                    .shell
                    .canned_ask(pikko_syscore::canned::CannedAsk::SetUpDevTools)?;
                Ok(Value::Null)
            }
            AppCall::InputShortcuts => self.input.shortcuts().await,
            AppCall::InputSetShortcut { id, key } => self.input.set(id, key).await,
            AppCall::InputResetShortcut { id } => self.input.reset(id).await,
            AppCall::InputResetAll => self.input.reset_all().await,
            AppCall::WallpaperList => {
                serde_json::to_value(self.appearance.list()).map_err(|_| PREFS_FAILED.to_string())
            }
            AppCall::WallpaperRemovePhoto { name } => {
                self.appearance.remove_photo(&name, &self.prefs)?;
                Ok(Value::Null)
            }
            _ => Err("That isn't in this preview of Plutos yet.".into()),
        }
    }
}
