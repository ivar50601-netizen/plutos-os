//! Settings' AI & privacy page: the replies of the `Ai*` calls and the few
//! types they carry. Nothing here holds a key, a prompt or an answer: the key
//! row only says whether one is saved, and the cloud log holds the time, the
//! model's name and the cost of each call.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How much freedom the assistant has for one kind of action. `UserOnly`
/// actions are shown but never changed from the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiTier {
    JustDoesIt,
    AsksFirst,
    Off,
    UserOnly,
}

/// The three tiers the page offers. There is no "always allow" and no way to
/// move an action to `UserOnly`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiTierChoice {
    JustDoesIt,
    AsksFirst,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiTone {
    Brief,
    Chatty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiFormality {
    Friendly,
    Formal,
}

/// Whether a note may be sent to the cloud when Summarise is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiNotesCloud {
    /// Not chosen yet: Summarise asks first and sends nothing until answered.
    Ask,
    Allow,
    Never,
}

/// One saved choice to change. The spending limit is in whole dollars; the
/// cloud folders have their own calls (a folder is only ever picked in the
/// host's own chooser).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiPrefChoice {
    CloudModel(String),
    SpendCapUsd(u32),
    Tone(AiTone),
    Formality(AiFormality),
    AssistantName(String),
    WindowSort(bool),
    ShowMeHow(bool),
    NotesCloud(AiNotesCloud),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiStatusView {
    pub device_only: bool,
    /// Whether a cloud key is saved. Never the key.
    pub cloud_configured: bool,
    /// Whether the on-device model is there (`local_model` in agentd's
    /// feature list).
    pub local_model: bool,
    /// Why the assistant is in safe mode, when it is.
    pub safe_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiPrefsView {
    pub cloud_model: String,
    pub tone: AiTone,
    pub formality: AiFormality,
    pub assistant_name: String,
    pub window_sort: bool,
    pub show_me_how: bool,
    /// May a note be sent to the cloud for a summary?
    pub notes_cloud: AiNotesCloud,
    /// The folders the assistant may send to the cloud, as saved.
    pub cloud_folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiSpendView {
    /// This month's cloud spend, in whole cents.
    pub month_cents: u32,
    /// The monthly limit, in whole dollars.
    pub cap_usd: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiTierView {
    pub action: String,
    pub tier: AiTier,
}

/// The reply to `AiOverview`: everything the page shows, in one answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiOverviewReply {
    pub status: AiStatusView,
    pub prefs: AiPrefsView,
    pub spend: AiSpendView,
    pub tiers: Vec<AiTierView>,
}

/// The reply to `AiSetKey`: only whether it was saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiKeyReply {
    pub saved: bool,
}

/// One cloud call in the log. Never the prompt or the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiCloudLogItem {
    /// Seconds since the Unix epoch.
    #[ts(type = "number")]
    pub at_unix: i64,
    pub model: String,
    pub cost_cents: u32,
}

/// The reply to `AiPrivacyDashboard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiPrivacyReply {
    pub cloud_log: Vec<AiCloudLogItem>,
    /// Names of the apps using the camera right now.
    pub camera_in_use: Vec<String>,
    /// Names of the apps recording sound right now.
    pub mic_in_use: Vec<String>,
}

/// A job Plutos noticed the person repeats: its name and on how many days in
/// the last 4 weeks it ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiNoticed {
    pub name: String,
    pub days: u32,
}

/// A job that puts its results into a made app, with the person's yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiFeed {
    pub name: String,
    pub app: String,
}

/// The reply to `AiRepeats`, `AiRepeatsSet` and `AiRepeatsClear`:
/// "Suggest small apps for jobs I repeat".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiRepeatsReply {
    pub on: bool,
    /// Why some suggestions can't come now; empty when all can.
    pub note: String,
    pub noticed: Vec<AiNoticed>,
    pub feeds: Vec<AiFeed>,
}

/// An installed app the person may add to the never-show list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiAppChoice {
    pub id: String,
    pub name: String,
}

/// The reply to `AiNeverShowList` and `AiNeverShowSet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiNeverShowReply {
    /// The built-in apps, by name: always hidden, never removable.
    pub defaults: Vec<String>,
    /// The apps the person added.
    pub mine: Vec<AiAppChoice>,
    /// The installed apps that can be added.
    pub installed: Vec<AiAppChoice>,
}

/// One app's five switches in "Apps Plutos can see and use" (the rights of
/// the Plutos Agent Protocol): see its windows, read their text, use it
/// (each risky step still asks first), capture its pixels, draw teaching
/// marks over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiPapSwitches {
    pub see: bool,
    pub see_text: bool,
    pub act: bool,
    pub pixels: bool,
    pub teach: bool,
}

/// One app's row in "Apps Plutos can see and use".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiPapApp {
    /// Its id (the desktop id), as the rights name it.
    pub id: String,
    pub name: String,
    pub rights: AiPapSwitches,
    /// On the never-show list: every switch is off and can't be turned on.
    pub never_shown: bool,
    /// Nothing saved for it, and not one of Plutos's own apps: Plutos asks
    /// the first time it meets the app.
    pub asks_first: bool,
}

/// One site's row in "Apps Plutos can see and use" (Task 44a), listed
/// under the browser it was allowed in. Changed with `AiPapSet`, the site
/// for the app id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiPapSite {
    /// The site as the rights name it (`https://mail.example.com`).
    pub site: String,
    /// The site as people read it (`mail.example.com`).
    pub name: String,
    /// The browser it was allowed in (its app id), if known.
    pub browser: Option<String>,
    pub rights: AiPapSwitches,
    /// On the never-show list: every switch is off and can't be turned on.
    pub never_shown: bool,
}

/// The reply to `AiPapRights` and `AiPapSet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiPapReply {
    pub apps: Vec<AiPapApp>,
    /// The sites saved (Task 44a), in name order.
    pub sites: Vec<AiPapSite>,
    /// The saved list can't be read: these words say so, and nothing can
    /// be changed until it is mended (the rows show the defaults).
    pub damaged: Option<String>,
}

/// What agentd told the page. One event per agentd event; the page lists the
/// overview again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiEvent {
    DeviceOnly { on: bool },
    Changed,
}

/// What a connector's tool does, as Plutos reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AiConnectorKind {
    Read,
    Change,
    Send,
    Delete,
    Pay,
}

/// One tool of a connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiConnectorTool {
    /// The server's own name for it.
    pub name: String,
    pub title: Option<String>,
    pub kind: AiConnectorKind,
    /// The assistant may use it now (it still asks each time).
    pub usable: bool,
    /// Why not, in plain words.
    pub note: Option<String>,
}

/// One connector: a remote MCP server the person added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiConnector {
    pub id: String,
    pub name: String,
    /// Shown to the person; never sent back by the page.
    pub address: String,
    pub has_token: bool,
    pub changes_allowed: bool,
    /// A tool changed what it says it does: every tool is held until the
    /// person accepts it (`AiConnectorRefresh`).
    pub changed: bool,
    pub tools: Vec<AiConnectorTool>,
}

/// The reply to the `AiConnector*` calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AiConnectorsReply {
    pub connectors: Vec<AiConnector>,
    /// "This device only" is on: no connector is used.
    pub device_only: bool,
    /// What just happened, in plain words.
    pub message: Option<String>,
}
