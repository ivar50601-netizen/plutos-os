//! Settings' AI & privacy page. The assistant itself is agentd (Pikko's
//! assistant): this module is the page's way to talk to it, through
//! [`AgentPort`] (a fake in unit tests, agentd's socket in the host).
//!
//! Rules this module keeps:
//! - The cloud key is never read, kept or shown. The host's own window takes
//!   it and [`Ai::set_key`] hands it straight to agentd; the reply is only
//!   `{ saved }` and no error text ever holds it.
//! - A folder reaches agentd only from the host's chooser ([`Ai::add_folder`]
//!   takes a path the person picked); the page names a folder by its place in
//!   the list.
//! - agentd's refusals are shown in its own words.
//! - The never-show list is `~/.config/pikko/never-show.toml`, the file the
//!   assistant's screen helper reads. Only installed apps (or ones already in
//!   the file) can be added, and the built-in entries always stay: they are
//!   never written, never removed, and the helper adds them again whatever
//!   the file holds.
//! - The camera and microphone lists come from `pw-dump`, running streams
//!   only, with cleaned app names.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use async_trait::async_trait;
use pikko_app_bridge::{
    AiAppChoice, AiCloudLogItem, AiFeed, AiFormality, AiKeyReply, AiNeverShowReply, AiNotesCloud,
    AiNoticed, AiOverviewReply, AiPrefChoice, AiPrefsView, AiPrivacyReply, AiRepeatsReply,
    AiSpendView, AiStatusView, AiTier, AiTierChoice, AiTierView, AiTone,
};
use pikko_ipc::{
    AiPref, Formality, NotesCloud, PrefsView, Request, Response, SecretString, Tier, Tone,
};
use pikko_syscore::text::clean_label;
use serde_json::Value;

use super::sound::SoundPort;

/// The feature agentd lists when the on-device model is there.
pub const LOCAL_MODEL_FEATURE: &str = "local_model";

pub const EMPTY_KEY: &str = "That key is empty.";
const BAD_REPLY: &str = "I couldn't understand Plutos's assistant's answer.";
const ASSISTANT_FAILED: &str = "Plutos's assistant couldn't do that.";
const BAD_FOLDER: &str = "That isn't a folder I can use.";
const NO_FOLDER: &str = "That folder isn't in the list any more.";
const BAD_NAME: &str = "That name isn't allowed.";
const BAD_LIMIT: &str = "Choose a limit between $1 and $1,000.";
const BAD_ACTION: &str = "That isn't one of the assistant's actions.";
const NOT_AN_APP: &str = "That isn't an app on this computer.";
const LIST_BROKEN: &str = "The never-show list isn't written correctly.";
const LIST_UNREADABLE: &str = "I couldn't read the never-show list.";
const LIST_NOT_SAVED: &str = "I couldn't save the never-show list.";

/// Longest model or assistant name, in characters.
const NAME_MAX: usize = 100;
const ASSISTANT_NAME_MAX: usize = 40;
const ACTION_MAX: usize = 100;
/// The longest of agentd's own words shown.
const MESSAGE_MAX: usize = 300;
const LOG_MAX: usize = 50;
const IN_USE_MAX: usize = 20;
const APP_NAME_MAX: usize = 40;
/// The most noticed jobs, and jobs that fill an app, shown.
const REPEATS_MAX: usize = 50;
/// The never-show file is small; more than this is not read.
const MAX_LIST_FILE: u64 = 64 * 1024;
const MAX_NEVER_SHOW: usize = 200;
const MAX_INSTALLED: usize = 1000;

/// The built-in never-show apps, as the assistant's screen helper has them
/// (`NeverShow::default` in pikko-agent). Shown by name, and never written to
/// the file: the helper adds them again whatever the file holds.
pub const DEFAULT_IDS: [&str; 30] = [
    "com.1password.1password",
    "com.bitwarden.desktop",
    "org.keepassxc.KeePassXC",
    "com.apple.keychainaccess",
    "com.apple.Passwords",
    "org.gnome.seahorse.Application",
    "org.gnome.World.Secrets",
    "org.pikkoos.shell.bar",
    // Plutos Browser's private windows and fill choice (Task 45e).
    "org.pikkoos.Browser.Private",
    "org.pikkoos.Browser.Fill",
    // The ids these apps' Linux packages use, beside the names.
    "com.onepassword.OnePassword",
    "org.gnome.Seahorse",
    "org.kde.kwalletmanager",
    "org.kde.kwalletmanager5",
    "keepass",
    "KeePass2",
    // Other password managers and code apps, as Flathub names them.
    "me.proton.Pass",
    "io.enpass.Enpass",
    "com.nordpass.NordPass",
    "com.artemchep.keyguard",
    "com.onekeepass.OneKeePass",
    "com.rabbit_company.passky",
    "org.pwsafe.pwsafe",
    "app.drey.KeyRack",
    "me.proton.Authenticator",
    "com.belmoussaoui.Authenticator",
    "io.ente.auth",
    "com.yubico.yubioath",
    "com.github.paolostivanin.OTPClient",
    "org.kde.keysmith",
];
pub const DEFAULT_NAMES: [&str; 27] = [
    "1Password",
    "Bitwarden",
    "KeePassXC",
    "Keychain Access",
    "Passwords",
    "Passwords and Keys",
    "Secrets",
    "KeePass Password Safe",
    "KWalletManager",
    "Proton Pass",
    "Enpass",
    "NordPass",
    "Keeper Password Manager",
    "Dashlane",
    "LastPass",
    "Keyguard",
    "OneKeePass",
    "Passky",
    "Password Safe",
    "Key Rack",
    "Authenticator",
    "Proton Authenticator",
    "Ente Auth",
    "Yubico Authenticator",
    "Authy",
    "OTPClient",
    "Keysmith",
];

/// agentd, as the AI page uses it. Errors are plain words (agentd not
/// running, or the connection failed).
#[async_trait(?Send)]
pub trait AgentPort {
    async fn call(&self, req: Request) -> Result<Response, String>;
}

/// The installed apps, as `(id without ".desktop", name)`.
pub type InstalledApps = Rc<dyn Fn() -> Vec<(String, String)>>;

/// `~/.config/pikko/never-show.toml`.
pub fn never_show_file() -> PathBuf {
    gio::glib::user_config_dir()
        .join("pikko")
        .join("never-show.toml")
}

/// The apps with a launcher in the application menu, from GIO.
pub fn installed_apps() -> Vec<(String, String)> {
    use gio::prelude::AppInfoExt;
    let mut out: Vec<(String, String)> = gio::AppInfo::all()
        .into_iter()
        .filter(|a| a.should_show())
        .filter_map(|a| {
            let id = a.id()?;
            let id = id.as_str().strip_suffix(".desktop").unwrap_or(id.as_str());
            let name = clean_label(a.name().as_str(), APP_NAME_MAX);
            (!id.is_empty() && !name.trim().is_empty()).then(|| (id.to_owned(), name))
        })
        .collect();
    out.sort_by_key(|(id, name)| (name.to_lowercase(), id.clone()));
    out.dedup_by(|a, b| a.0 == b.0);
    out.truncate(MAX_INSTALLED);
    out
}

pub struct Ai {
    sound: Rc<dyn SoundPort>,
    never_show: PathBuf,
    installed: InstalledApps,
}

/// What agentd said that was not what was asked: its own words when it
/// refused or failed.
fn reply_error(r: Response) -> String {
    match r {
        Response::Refused { message, .. } | Response::Error { message } => {
            let m = clean_label(&message, MESSAGE_MAX);
            if m.trim().is_empty() {
                ASSISTANT_FAILED.to_owned()
            } else {
                m
            }
        }
        _ => BAD_REPLY.to_owned(),
    }
}

/// A request agentd answers with `Done`: success, or agentd's words.
async fn done(agent: &dyn AgentPort, req: Request) -> Result<(), String> {
    match agent.call(req).await? {
        Response::Done { .. } => Ok(()),
        other => Err(reply_error(other)),
    }
}

fn tier_view(t: Tier) -> AiTier {
    match t {
        Tier::JustDoesIt => AiTier::JustDoesIt,
        Tier::AsksFirst => AiTier::AsksFirst,
        Tier::Off => AiTier::Off,
        Tier::UserOnly => AiTier::UserOnly,
    }
}

fn tier_of(c: AiTierChoice) -> Tier {
    match c {
        AiTierChoice::JustDoesIt => Tier::JustDoesIt,
        AiTierChoice::AsksFirst => Tier::AsksFirst,
        AiTierChoice::Off => Tier::Off,
    }
}

fn prefs_view(p: PrefsView) -> AiPrefsView {
    AiPrefsView {
        cloud_model: clean_label(&p.cloud_model, NAME_MAX),
        tone: match p.tone {
            Tone::Brief => AiTone::Brief,
            Tone::Chatty => AiTone::Chatty,
        },
        formality: match p.formality {
            Formality::Friendly => AiFormality::Friendly,
            Formality::Formal => AiFormality::Formal,
        },
        assistant_name: clean_label(&p.assistant_name, ASSISTANT_NAME_MAX),
        window_sort: p.window_sort,
        show_me_how: p.show_me_how,
        notes_cloud: match p.notes_cloud {
            NotesCloud::Ask => AiNotesCloud::Ask,
            NotesCloud::Allow => AiNotesCloud::Allow,
            NotesCloud::Never => AiNotesCloud::Never,
        },
        cloud_folders: p.cloud_folders,
    }
}

fn cents(usd: f64) -> u32 {
    if usd.is_finite() {
        (usd * 100.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// A name with control characters and invisible marks taken out, trimmed.
fn clean_name(s: &str, max: usize) -> Option<String> {
    let c = clean_label(s, max + 1);
    let c = c.trim();
    (!c.is_empty() && c.chars().count() <= max && c.chars().count() == s.trim().chars().count())
        .then(|| c.to_owned())
}

impl Ai {
    pub fn new(sound: Rc<dyn SoundPort>, never_show: PathBuf, installed: InstalledApps) -> Ai {
        Ai {
            sound,
            never_show,
            installed,
        }
    }

    pub fn production(sound: Rc<dyn SoundPort>) -> Ai {
        Ai::new(sound, never_show_file(), Rc::new(installed_apps))
    }

    /// The state, saved choices, spend and tiers, in one reply.
    pub async fn overview(&self, agent: &dyn AgentPort) -> Result<Value, String> {
        let Response::Status(status) = agent.call(Request::Status).await? else {
            return Err(BAD_REPLY.into());
        };
        let prefs = match agent.call(Request::GetPrefs).await? {
            Response::Prefs(p) => p,
            other => return Err(reply_error(other)),
        };
        let spend = match agent.call(Request::Spend).await? {
            Response::Spend(s) => s,
            other => return Err(reply_error(other)),
        };
        let tiers = match agent.call(Request::Tiers).await? {
            Response::Tiers(t) => t,
            other => return Err(reply_error(other)),
        };
        let cap = if spend.cap_usd > 0.0 {
            spend.cap_usd
        } else {
            status.cap_usd_per_month.unwrap_or(0.0)
        };
        let reply = AiOverviewReply {
            status: AiStatusView {
                device_only: status.device_only,
                cloud_configured: status.cloud_configured,
                local_model: status.features.iter().any(|f| f == LOCAL_MODEL_FEATURE),
                safe_mode: status
                    .safe_mode
                    .map(|m| clean_label(&m, MESSAGE_MAX))
                    .filter(|m| !m.trim().is_empty()),
            },
            prefs: prefs_view(prefs),
            spend: AiSpendView {
                month_cents: cents(spend.month_usd),
                cap_usd: cap.round().clamp(0.0, f64::from(u32::MAX)) as u32,
            },
            tiers: tiers
                .into_iter()
                .map(|t| AiTierView {
                    action: clean_label(&t.action, ACTION_MAX),
                    tier: tier_view(t.tier),
                })
                .collect(),
        };
        serde_json::to_value(reply).map_err(|_| BAD_REPLY.to_owned())
    }

    /// Whether "show me how" is on, as agentd has it (the For developers page).
    pub async fn show_me_how(&self, agent: &dyn AgentPort) -> Result<bool, String> {
        match agent.call(Request::GetPrefs).await? {
            Response::Prefs(p) => Ok(p.show_me_how),
            other => Err(reply_error(other)),
        }
    }

    /// Moves an action to one of the three tiers. agentd decides: it refuses
    /// a user-only action, and its words are the answer.
    pub async fn set_tier(
        &self,
        agent: &dyn AgentPort,
        action: &str,
        tier: AiTierChoice,
    ) -> Result<Value, String> {
        if action.trim().is_empty()
            || action.chars().count() > ACTION_MAX
            || action.chars().any(char::is_control)
        {
            return Err(BAD_ACTION.into());
        }
        done(
            agent,
            Request::SetTier {
                action: action.to_owned(),
                tier: tier_of(tier),
            },
        )
        .await?;
        Ok(Value::Null)
    }

    pub async fn set_device_only(&self, agent: &dyn AgentPort, on: bool) -> Result<Value, String> {
        done(agent, Request::SetDeviceOnly { on }).await?;
        Ok(Value::Null)
    }

    /// Sends the key the host's window took straight to agentd. An empty key
    /// is refused before anything is sent. The reply says only whether it was
    /// saved.
    pub async fn set_key(&self, agent: &dyn AgentPort, key: SecretString) -> Result<Value, String> {
        let typed = key.expose();
        let trimmed = typed.trim();
        if trimmed.is_empty() {
            return Err(EMPTY_KEY.into());
        }
        // Spaces or a line break around a pasted key are not part of it.
        let key = if trimmed.len() == typed.len() {
            key
        } else {
            SecretString::new(trimmed)
        };
        done(agent, Request::SetCloudKey { key }).await?;
        serde_json::to_value(AiKeyReply { saved: true }).map_err(|_| BAD_REPLY.to_owned())
    }

    /// The reply for a key window that was cancelled: nothing was stored.
    pub fn key_cancelled() -> Value {
        serde_json::to_value(AiKeyReply { saved: false }).unwrap_or(Value::Null)
    }

    pub async fn set_pref(
        &self,
        agent: &dyn AgentPort,
        pref: AiPrefChoice,
    ) -> Result<Value, String> {
        let req = match pref {
            AiPrefChoice::CloudModel(m) => {
                let m = clean_name(&m, NAME_MAX).ok_or(BAD_NAME)?;
                Request::SetPref {
                    pref: AiPref::CloudModel(m),
                }
            }
            AiPrefChoice::SpendCapUsd(n) => {
                if !(1..=1000).contains(&n) {
                    return Err(BAD_LIMIT.into());
                }
                Request::SetCloudCap { usd_per_month: n }
            }
            AiPrefChoice::Tone(t) => Request::SetPref {
                pref: AiPref::Tone(match t {
                    AiTone::Brief => Tone::Brief,
                    AiTone::Chatty => Tone::Chatty,
                }),
            },
            AiPrefChoice::Formality(f) => Request::SetPref {
                pref: AiPref::Formality(match f {
                    AiFormality::Friendly => Formality::Friendly,
                    AiFormality::Formal => Formality::Formal,
                }),
            },
            AiPrefChoice::AssistantName(n) => {
                let n = clean_name(&n, ASSISTANT_NAME_MAX).ok_or(BAD_NAME)?;
                Request::SetPref {
                    pref: AiPref::AssistantName(n),
                }
            }
            AiPrefChoice::WindowSort(on) => Request::SetPref {
                pref: AiPref::WindowSort(on),
            },
            AiPrefChoice::ShowMeHow(on) => Request::SetPref {
                pref: AiPref::ShowMeHow(on),
            },
            AiPrefChoice::NotesCloud(c) => Request::SetPref {
                pref: AiPref::NotesCloud(match c {
                    AiNotesCloud::Ask => NotesCloud::Ask,
                    AiNotesCloud::Allow => NotesCloud::Allow,
                    AiNotesCloud::Never => NotesCloud::Never,
                }),
            },
        };
        done(agent, req).await?;
        Ok(Value::Null)
    }

    /// Adds the folder the person picked in the host's chooser.
    pub async fn add_folder(&self, agent: &dyn AgentPort, folder: &Path) -> Result<Value, String> {
        if !folder.is_absolute() {
            return Err(BAD_FOLDER.into());
        }
        let real = std::fs::canonicalize(folder).map_err(|_| BAD_FOLDER.to_owned())?;
        if !real.is_dir() {
            return Err(BAD_FOLDER.into());
        }
        let text = real.to_str().ok_or(BAD_FOLDER)?.to_owned();
        done(
            agent,
            Request::SetPref {
                pref: AiPref::CloudFolderAdd(text),
            },
        )
        .await?;
        Ok(Value::Null)
    }

    /// Takes away the folder at `index` of the list agentd has now.
    pub async fn remove_folder(&self, agent: &dyn AgentPort, index: u32) -> Result<Value, String> {
        let prefs = match agent.call(Request::GetPrefs).await? {
            Response::Prefs(p) => p,
            other => return Err(reply_error(other)),
        };
        let folder = prefs
            .cloud_folders
            .get(index as usize)
            .ok_or(NO_FOLDER)?
            .clone();
        done(
            agent,
            Request::SetPref {
                pref: AiPref::CloudFolderRemove(folder),
            },
        )
        .await?;
        Ok(Value::Null)
    }

    /// "Suggest small apps for jobs I repeat": sends `req` (`Repeats`,
    /// `RepeatsSet` or `RepeatsClear`) and gives back the row's state, with
    /// the job and app names as plain short text.
    pub async fn repeats(&self, agent: &dyn AgentPort, req: Request) -> Result<Value, String> {
        let view = match agent.call(req).await? {
            Response::Repeats(v) => v,
            other => return Err(reply_error(other)),
        };
        serde_json::to_value(AiRepeatsReply {
            on: view.on,
            note: clean_label(&view.note, MESSAGE_MAX),
            noticed: view
                .noticed
                .iter()
                .take(REPEATS_MAX)
                .map(|n| AiNoticed {
                    name: clean_label(&n.name, NAME_MAX),
                    days: n.days,
                })
                .collect(),
            feeds: view
                .feeds
                .iter()
                .take(REPEATS_MAX)
                .map(|f| AiFeed {
                    name: clean_label(&f.name, NAME_MAX),
                    app: clean_label(&f.app, NAME_MAX),
                })
                .collect(),
        })
        .map_err(|_| BAD_REPLY.to_owned())
    }

    /// The cloud log, and what is using the camera and the microphone now.
    pub async fn privacy(&self, agent: &dyn AgentPort) -> Result<Value, String> {
        let spend = match agent.call(Request::Spend).await? {
            Response::Spend(s) => s,
            other => return Err(reply_error(other)),
        };
        let cloud_log = spend
            .recent
            .iter()
            .take(LOG_MAX)
            .map(|i| AiCloudLogItem {
                at_unix: i64::try_from(i.at_unix).unwrap_or(0),
                model: clean_label(&i.model, NAME_MAX),
                cost_cents: cents(i.cost_usd),
            })
            .collect();
        // Without PipeWire nothing is in use that Settings can see.
        let dump = self.sound.pw_dump().await.unwrap_or_default();
        let (camera_in_use, mic_in_use) = streams_in_use(&dump);
        serde_json::to_value(AiPrivacyReply {
            cloud_log,
            camera_in_use,
            mic_in_use,
        })
        .map_err(|_| BAD_REPLY.to_owned())
    }

    fn read_table(&self) -> Result<toml::Table, String> {
        use std::io::Read;
        let mut text = String::new();
        match std::fs::File::open(&self.never_show) {
            Ok(f) => {
                f.take(MAX_LIST_FILE)
                    .read_to_string(&mut text)
                    .map_err(|_| LIST_UNREADABLE.to_owned())?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(toml::Table::new()),
            Err(_) => return Err(LIST_UNREADABLE.into()),
        }
        text.parse::<toml::Table>()
            .map_err(|_| LIST_BROKEN.to_owned())
    }

    /// The ids the person added: the file's `bundle_ids` without the
    /// built-in ones.
    fn mine_ids(table: &toml::Table) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for id in strings(table, "bundle_ids") {
            if is_default_id(&id) || out.iter().any(|o| o.eq_ignore_ascii_case(&id)) {
                continue;
            }
            out.push(id);
        }
        out
    }

    pub fn never_show_list(&self) -> Result<Value, String> {
        let table = self.read_table()?;
        self.never_show_reply(&Self::mine_ids(&table))
    }

    fn never_show_reply(&self, mine_ids: &[String]) -> Result<Value, String> {
        let installed = (self.installed)();
        let name_of = |id: &str| {
            installed
                .iter()
                .find(|(i, _)| i.eq_ignore_ascii_case(id))
                .map(|(_, n)| n.clone())
        };
        let mine = mine_ids
            .iter()
            .map(|id| AiAppChoice {
                id: id.clone(),
                name: name_of(id).unwrap_or_else(|| clean_label(id, NAME_MAX)),
            })
            .collect();
        let installed = installed
            .iter()
            .filter(|(id, _)| !is_default_id(id))
            .map(|(id, name)| AiAppChoice {
                id: id.clone(),
                name: name.clone(),
            })
            .collect();
        serde_json::to_value(AiNeverShowReply {
            defaults: DEFAULT_NAMES.iter().map(|s| (*s).to_owned()).collect(),
            mine,
            installed,
        })
        .map_err(|_| BAD_REPLY.to_owned())
    }

    /// Saves the apps to add to the built-in never-show list. Each must be
    /// installed, or already in the file. The rest of the file (names, title
    /// words) is kept as it was.
    pub fn never_show_set(&self, apps: &[String]) -> Result<Value, String> {
        let mut table = self.read_table()?;
        let old = Self::mine_ids(&table);
        let installed = (self.installed)();
        let installed_name = |id: &str| {
            installed
                .iter()
                .find(|(i, _)| i.eq_ignore_ascii_case(id))
                .map(|(_, n)| n.clone())
        };
        let mut chosen: Vec<String> = Vec::new();
        for raw in apps {
            let id = raw.trim();
            let id = id.strip_suffix(".desktop").unwrap_or(id);
            if id.is_empty() || id.chars().count() > 255 || id.chars().any(char::is_control) {
                return Err(NOT_AN_APP.into());
            }
            let known =
                installed_name(id).is_some() || old.iter().any(|o| o.eq_ignore_ascii_case(id));
            if !known {
                return Err(NOT_AN_APP.into());
            }
            // The built-in ones are always there; adding one twice is a no-op.
            if is_default_id(id) || chosen.iter().any(|c| c.eq_ignore_ascii_case(id)) {
                continue;
            }
            chosen.push(id.to_owned());
        }
        if chosen.len() > MAX_NEVER_SHOW {
            return Err(NOT_AN_APP.into());
        }

        // Names: the ones added are refused by name too; the ones taken away
        // are let go.
        let mut names = strings(&table, "app_names");
        for id in old
            .iter()
            .filter(|o| !chosen.iter().any(|c| c.eq_ignore_ascii_case(o)))
        {
            if let Some(n) = installed_name(id) {
                names.retain(|x| !x.eq_ignore_ascii_case(&n));
            }
        }
        for id in &chosen {
            if let Some(n) = installed_name(id)
                && !names.iter().any(|x| x.eq_ignore_ascii_case(&n))
            {
                names.push(n);
            }
        }
        let array = |v: &[String]| {
            toml::Value::Array(v.iter().map(|s| toml::Value::String(s.clone())).collect())
        };
        table.insert("bundle_ids".into(), array(&chosen));
        table.insert("app_names".into(), array(&names));
        let text = toml::to_string(&table).map_err(|_| LIST_NOT_SAVED.to_owned())?;
        write_private(&self.never_show, &text).map_err(|_| LIST_NOT_SAVED.to_owned())?;
        self.never_show_reply(&chosen)
    }
}

fn is_default_id(id: &str) -> bool {
    DEFAULT_IDS.iter().any(|d| d.eq_ignore_ascii_case(id))
}

fn strings(table: &toml::Table, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// A temporary file, then a rename, private to the person.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".never-show.toml.new-{}", std::process::id()));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The apps with a running camera stream and with a running microphone
/// stream in `pw-dump`'s JSON, by cleaned name, each name once, in order.
pub fn streams_in_use(dump: &str) -> (Vec<String>, Vec<String>) {
    let objects: Vec<Value> = serde_json::from_str(dump).unwrap_or_default();
    let mut camera = Vec::new();
    let mut mic = Vec::new();
    for o in &objects {
        if o["type"] != "PipeWire:Interface:Node" || o["info"]["state"] != "running" {
            continue;
        }
        let props = &o["info"]["props"];
        let list = match props["media.class"].as_str() {
            Some("Stream/Input/Video") => &mut camera,
            Some("Stream/Input/Audio") => &mut mic,
            _ => continue,
        };
        let name = [
            "application.name",
            "application.process.binary",
            "node.name",
        ]
        .iter()
        .filter_map(|k| props[*k].as_str())
        .map(|s| clean_label(s, APP_NAME_MAX).trim().to_owned())
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "An app".to_owned());
        if !list.contains(&name) {
            list.push(name);
        }
    }
    for l in [&mut camera, &mut mic] {
        l.sort_by_key(|s| s.to_lowercase());
        l.truncate(IN_USE_MAX);
    }
    (camera, mic)
}

#[cfg(test)]
mod never_show_copies {
    use super::{DEFAULT_IDS, DEFAULT_NAMES};
    use pikko_shell_core::nevershow::{BUILT_IN_IDS, BUILT_IN_NAMES};

    /// pikko-agent's `NeverShow::default()`, the list the helper enforces.
    /// It is in the other Cargo workspace (core/), so it is read as source.
    const AGENT_RULES: &str = include_str!("../../../../../core/pikko-agent/src/computer/rules.rs");

    /// The quoted strings in the `key: [ ... ]` list of `NeverShow::default()`.
    fn agent_list(key: &str) -> Vec<String> {
        let start = AGENT_RULES
            .find("impl Default for NeverShow")
            .expect("NeverShow::default in pikko-agent");
        let body = &AGENT_RULES[start..];
        let open = body.find(&format!("{key}: [")).expect("the list") + key.len() + 3;
        let close = open + body[open..].find(']').expect("the list's end");
        body[open..close]
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with('"'))
            .map(|l| l.trim_end_matches(',').trim_matches('"').to_owned())
            .collect()
    }

    #[test]
    fn the_three_never_show_copies_agree() {
        // Settings', the shell's and the helper's built-in lists: one list.
        assert_eq!(DEFAULT_IDS, BUILT_IN_IDS);
        assert_eq!(DEFAULT_NAMES, BUILT_IN_NAMES);
        assert_eq!(agent_list("bundle_ids"), BUILT_IN_IDS.to_vec());
        assert_eq!(agent_list("app_names"), BUILT_IN_NAMES.to_vec());
        assert!(BUILT_IN_IDS.contains(&"org.pikkoos.Browser.Private"));
        assert!(BUILT_IN_IDS.contains(&"org.pikkoos.Browser.Fill"));
    }
}
