//! What the host sends to surfaces: replies to calls, and events.
//! Text in here is shown by the UI as text nodes only, never as markup.

use pikko_ipc::Where;
use pikko_syscore::canned::CannedAsk;

use crate::call::{AiPlaces, PowerAction, Side};
use crate::home::{
    HomeAssistantMode, HomeClockRow, HomeFile, HomeJob, HomeJobEventKind, HomeOfferKind,
};
use crate::teach::{TeachMark, TeachRect};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// The answer to one envelope, with its id. `err` is null on success; on
/// failure `ok` is null and `err` says why in plain words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct Reply {
    pub id: u32,
    #[ts(type = "unknown")]
    pub ok: Option<serde_json::Value>,
    pub err: Option<String>,
}

impl Reply {
    pub fn ok(id: u32, value: serde_json::Value) -> Self {
        Reply {
            id,
            ok: Some(value),
            err: None,
        }
    }

    pub fn err(id: u32, message: impl Into<String>) -> Self {
        Reply {
            id,
            ok: None,
            err: Some(message.into()),
        }
    }
}

/// Which AI indicator state to draw. The UI switches on it exhaustively
/// for the colour; the label always comes with it (see [`IndicatorView`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum IndicatorKind {
    /// Dim sky.
    Device,
    /// Half green, half red.
    DeviceAndCloud,
    /// Pulsing sky.
    WorkingDevice,
    /// Pulsing red (held 3 s after it ends).
    UsingCloud,
    /// Grey, before agentd names the route.
    Thinking,
    /// Hollow: agentd is down or too old.
    Off,
}

impl IndicatorKind {
    /// The exact words shown (and read out) for this state.
    pub fn label(&self) -> &'static str {
        match self {
            IndicatorKind::Device => "AI on device",
            IndicatorKind::DeviceAndCloud => "AI: device + cloud",
            IndicatorKind::WorkingDevice => "Working on this device",
            IndicatorKind::UsingCloud => "Using the cloud",
            IndicatorKind::Thinking => "Thinking…",
            IndicatorKind::Off => "Assistant off",
        }
    }

    /// This state as the `Indicator` event carries it.
    pub fn view(&self) -> IndicatorView {
        IndicatorView::of(*self)
    }
}

/// The AI indicator as agentd last reported it (kind for the colour, label as
/// shown). Built only from a kind, so the label always matches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct IndicatorView {
    kind: IndicatorKind,
    label: String,
}

impl IndicatorView {
    pub fn of(kind: IndicatorKind) -> Self {
        IndicatorView {
            kind,
            label: kind.label().to_owned(),
        }
    }

    pub fn kind(&self) -> IndicatorKind {
        self.kind
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

impl From<IndicatorKind> for IndicatorView {
    fn from(kind: IndicatorKind) -> Self {
        IndicatorView::of(kind)
    }
}

/// The text scale sent to surfaces: always a number from 0.5 to 3.0 (GNOME's
/// `text-scaling-factor` range). NaN becomes 1.0; JSON can't carry NaN, and
/// serde_json would send `null`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(from = "f32", into = "f32")]
pub struct TextScale(f32);

impl TextScale {
    pub const MIN: f32 = 0.5;
    pub const MAX: f32 = 3.0;

    pub fn new(scale: f64) -> Self {
        if scale.is_nan() {
            return TextScale(1.0);
        }
        TextScale(scale.clamp(f64::from(Self::MIN), f64::from(Self::MAX)) as f32)
    }

    pub fn get(&self) -> f32 {
        self.0
    }
}

impl From<f32> for TextScale {
    fn from(scale: f32) -> Self {
        TextScale::new(f64::from(scale))
    }
}

impl From<TextScale> for f32 {
    fn from(scale: TextScale) -> Self {
        scale.0
    }
}

/// The button text on an approval card when agentd gives none.
pub const DEFAULT_APPROVE_LABEL: &str = "Go ahead";

fn default_approve_label() -> String {
    DEFAULT_APPROVE_LABEL.to_owned()
}

/// `pikko_ipc::Where` as TypeScript sees it. pikko-ipc stays free of ts-rs,
/// so the bridge declares the type for TypeScript; a test checks it lists
/// exactly the strings serde writes for `Where`. Rust code uses `Where`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS)]
#[ts(
    export,
    export_to = "../../ui/src/gen/",
    rename = "Where",
    rename_all = "snake_case"
)]
pub enum WhereTs {
    Device,
    Cloud,
}

impl From<Where> for WhereTs {
    fn from(w: Where) -> Self {
        match w {
            Where::Device => WhereTs::Device,
            Where::Cloud => WhereTs::Cloud,
        }
    }
}

/// The assistant's card under the dock or in the command bar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum AgentCard {
    Working {
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
    },
    Done {
        message: String,
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
        /// Set when the change can be undone (shows Undo).
        change_id: Option<Uuid>,
    },
    /// Asks-first: shows agentd's exact lists; one approve per click.
    NeedsApproval {
        id: Uuid,
        summary: String,
        details: Vec<String>,
        not_run: Vec<String>,
        #[serde(default = "default_approve_label")]
        approve_label: String,
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
        /// A third answer that is kept (an app's first-use question).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        always_label: Option<String>,
        /// The decline button's words, when not "Not now".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        decline_label: Option<String>,
        /// What a risky screen step would press, as on screen now (PNG, base64).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        picture: Option<String>,
    },
    Refused {
        message: String,
    },
    Error {
        message: String,
    },
    /// agentd isn't running (shows Start it), or is in safe mode.
    AssistantOff {
        safe_mode: Option<String>,
    },
    /// agentd is too old for what was asked (for example undo by id).
    AssistantTooOld,
}

/// One menu of an app, as the menu bar shows it (the shape of
/// `pikko_apps_core::appmenu::MenuGroup`, after the shell checked it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct MenuGroup {
    pub label: String,
    pub items: Vec<MenuItem>,
}

/// One item of a [`MenuGroup`]. `id` is what is sent back to activate it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct MenuItem {
    pub id: String,
    pub label: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub separator: bool,
}

/// Whether the player in the bar is playing or paused (a stopped player
/// has no item).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum MediaState {
    Playing,
    Paused,
}

/// The player the bar's music-note item stands for (MPRIS). Every text is
/// outside text, already made plain and short by the host; the page shows
/// it as text nodes only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct MediaView {
    pub title: String,
    pub artist: String,
    /// The player's name as the desktop shows it ("Plutos Music").
    pub app: String,
    /// The player's icon as a host-served picture
    /// (`bgicon/<n>.png`), when the host could draw one.
    pub icon: Option<String>,
    pub state: MediaState,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
    /// "Open <app>" works (the player can be raised, or has an app entry).
    pub can_open: bool,
}

/// One tray icon an app keeps in the bar (StatusNotifierItem). `id` is the
/// host's own handle for it (never the app's bus name or path); the texts
/// are outside text, made plain and short by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct TrayView {
    pub id: String,
    pub title: String,
    pub tooltip: String,
    /// A host-served picture (`bgicon/<n>.png`), when the item had a usable
    /// icon; else the bar draws the title's first letter.
    pub icon: Option<String>,
    /// The item asks for attention (a small dot).
    pub attention: bool,
    /// The item publishes a menu the bar can show.
    pub has_menu: bool,
}

/// Everything apps keep running in the background, for the menu bar: the
/// player (at most one) and the tray icons, in a stable order. Later phases
/// add more kinds (privacy dots, a connected phone) as more fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct BackgroundView {
    pub media: Option<MediaView>,
    pub tray: Vec<TrayView>,
}

/// What a button of the player's popover does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum MediaAction {
    Previous,
    PlayPause,
    Next,
    /// "Open <app>".
    Open,
}

/// One row of a tray item's menu (dbusmenu), flattened: a submenu is a
/// `heading` row followed by its rows one `depth` deeper. `id` is the
/// dbusmenu's own number for it, valid only for the menu it came in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct TrayMenuRow {
    pub id: i32,
    pub label: String,
    pub separator: bool,
    pub enabled: bool,
    /// A toggle: its state; `None` for a plain item.
    pub checked: Option<bool>,
    /// A submenu's name (not clickable); its rows follow.
    pub heading: bool,
    pub depth: u8,
}

/// The Wi-Fi network in use, for the menu bar. `ssid` is outside text (any
/// bytes a network names itself with), already made plain and short by the
/// host; the UI still shows it as a text node only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct WifiView {
    pub ssid: String,
    /// Signal strength, 0 to 100.
    pub strength: u8,
}

/// The keyboard layouts for the menu bar's indicator. `names` are the short
/// names ("EN", "TA", "AR") and `labels` the full ones ("English", "Tamil"),
/// one for each layout, made by the host from the layout ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct KeyboardLayoutView {
    pub names: Vec<String>,
    pub labels: Vec<String>,
    /// The layout that types now: an index into `names`.
    pub current: u32,
}

/// One Wi-Fi network in range, for the control centre's list. `token` is
/// the host's name for it, valid for this surface's latest list only;
/// `ssid` is outside text, made plain and short by the host (shown as a
/// text node only, never sent to agentd).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct WifiNet {
    pub token: String,
    pub ssid: String,
    /// Signal strength, 0 to 100.
    pub strength: u8,
    /// It needs a password (or another secret) to join.
    pub secure: bool,
    /// The shell's computer is connected to it now.
    pub active: bool,
}

/// One sound output (a PipeWire sink), for the control centre. `node` is
/// PipeWire's id for it, valid as long as it is in the host's latest list;
/// `name` is outside text (what the device calls itself), made plain and
/// short by the host and shown as a text node only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct SoundOutput {
    pub node: u32,
    pub name: String,
    /// The output in use now.
    pub default: bool,
}

/// A group in "What the AI does without asking", as on the Control board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum TierKind {
    JustDoesIt,
    AsksFirst,
    /// Never done by the assistant.
    OnlyYou,
}

/// One group of the read-only tier summary (the reply to `agent_tiers`):
/// its words as shown ("Just does it") and the kinds of action in it, in
/// plain words. Edited in Settings, never here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct TierGroup {
    pub kind: TierKind,
    pub label: String,
    pub actions: Vec<String>,
}

/// The connection in use, for the menu bar (NetworkManager's primary one).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum NetworkKind {
    /// No connection at all.
    #[default]
    Offline,
    Wifi,
    /// Ethernet.
    Cable,
    /// Anything else in use (mobile broadband, Bluetooth, a bridge, a VPN…).
    Other,
    /// Connected, but the network wants a sign-in first (a captive page).
    Portal,
    /// Connected, but without internet.
    Limited,
    /// Not connected yet: NetworkManager is joining a network (Wi-Fi with
    /// its name when known).
    Connecting,
}

/// The battery, for the menu bar (none on a computer without one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct BatteryView {
    /// 0 to 100.
    pub percent: u8,
    pub charging: bool,
}

/// One app in the dock: a pinned app (running or not) or a running app
/// that isn't pinned. `name` and `detail` are outside text, made plain and
/// short by the host; the UI shows them as text nodes only, and neither is
/// ever sent to agentd.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct DockApp {
    /// The `.desktop` id (for `AppsLaunch`); `None` for windows no
    /// installed app matches.
    pub desktop_id: Option<String>,
    /// The installed app's name (or the window's app id's last part).
    pub name: String,
    /// The real app id and title of its windows, for hover only.
    pub detail: Option<String>,
    /// Its open windows' ids, in the order they were first seen (empty:
    /// not running).
    pub windows: Vec<u32>,
    /// The one of them that has the keyboard, if any (a click minimises it).
    pub active_window: Option<u32>,
    /// The app is on the never-show list: the dock shows it, and leaves it
    /// out of what the assistant reads (its PAP tree). Left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub never_show: Option<bool>,
}

/// One of a notification's buttons: `action` is the app's name for it (sent
/// back with `NotifyAction`), `label` its words, made plain by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct NotificationAction {
    pub action: String,
    pub label: String,
}

/// A notification as a banner or the history panel shows it. `app`,
/// `summary`, `body` and the labels are outside text, made plain and short
/// by the host (the body keeps at most 8 lines); the UI shows them as text
/// nodes only, and none of it is ever sent to agentd. `clickable`: a click
/// on the notification itself is its app's `default` action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct NotificationView {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<NotificationAction>,
    pub clickable: bool,
}

/// One app's notifications in the history panel, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct AppGroup {
    pub app: String,
    pub notifications: Vec<NotificationView>,
}

/// What the on-screen display shows the level of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum OsdKind {
    Volume,
    /// The sound is muted (the level is what it comes back to).
    Muted,
    Brightness,
}

/// A group of the command bar's results, in the order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum ResultKind {
    Apps,
    Files,
    /// The control centre's settings (opening one opens the panel).
    Settings,
    /// Lock, Sleep, Log out, Restart, Shut down, Empty Bin.
    Commands,
    /// The calculator's answer (opening it copies it).
    Calculator,
}

/// An app a result may be opened with, from the host's own list for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct OpenWithApp {
    pub desktop_id: String,
    pub name: String,
}

/// One result. `token` is the host's name for it, valid for the latest
/// results only; `title` and `detail` are outside text (app and file
/// names, folders), made plain and short by the host and shown as text
/// nodes only. `copyable`: its path may be copied; `pinnable`: it may be
/// pinned to the dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct ResultItem {
    pub token: String,
    pub title: String,
    pub detail: String,
    pub open_with: Vec<OpenWithApp>,
    pub copyable: bool,
    pub pinnable: bool,
}

/// One group of results (at most eight).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct ResultGroup {
    pub kind: ResultKind,
    pub items: Vec<ResultItem>,
}

/// What a clipboard item holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum ClipKind {
    Text,
    /// A PNG image. Only its size is described (`detail`); the image
    /// itself never goes to the page, as data or as a link to a file.
    Image,
}

/// One clipboard item, for the command bar's Clipboard mode. `id` is the
/// host's counter for it, valid while it is in the history. `title` (one
/// line), `body` (the start of the text, line breaks kept) and `detail`
/// are made plain and short by the host and shown as text nodes only. The
/// clipboard's contents never go to agentd, a log or the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct ClipView {
    pub id: u32,
    pub kind: ClipKind,
    pub title: String,
    pub body: String,
    pub detail: String,
    pub pinned: bool,
}

/// One snippet: its short name and the text it pastes (the user's own
/// words, shown as text nodes only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct SnippetView {
    pub id: u32,
    pub short: String,
    pub text: String,
}

/// One app the looking dot lists: its id, which "Stop reading" names, and
/// its name as shown (plain text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct PapReadingView {
    pub app_id: String,
    pub name: String,
    /// For a browser, the site of the page read (`mail.example.com`, as
    /// people read it), so the dot names it (Task 44a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub site: Option<String>,
}

/// One app window, for the command bar's Windows mode. `title` and `app`
/// are outside text, made plain and short by the host, shown as text
/// nodes only and never sent to agentd.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct WindowView {
    pub id: u32,
    pub title: String,
    pub app: String,
    /// It has the keyboard.
    pub active: bool,
    pub minimised: bool,
    pub maximised: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum Event {
    Indicator {
        state: IndicatorView,
    },
    /// The answer to the user's own ask (or the work on it).
    AgentCard(AgentCard),
    /// The standing jobs, whole (sent when the home is ready and on every
    /// change).
    HomeJobs {
        jobs: Vec<HomeJob>,
    },
    /// A job's run reports. `run` is one run's id; the page drops a run it
    /// already has. `approval` is with `question`: the id of the approval
    /// card that comes as `agent_card_pushed`.
    HomeJobEvent {
        id: Uuid,
        run: Uuid,
        kind: HomeJobEventKind,
        text: String,
        lines: Vec<String>,
        step: Option<u32>,
        of: Option<u32>,
        approval: Option<Uuid>,
    },
    /// A suggestion for a job the person repeats, right after the run that
    /// made the repeat. `text` and `make_label` are agentd's fixed words with
    /// the job's name; the page shows them as text only. Answered with
    /// `home_offer_answer`.
    HomeOffer {
        id: Uuid,
        job: Uuid,
        kind: HomeOfferKind,
        text: String,
        make_label: String,
    },
    /// Files found by an ask (the answer to `home_ask`).
    HomeFiles {
        message: String,
        files: Vec<HomeFile>,
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
    },
    /// The alarms and timers an ask is about (the answer to `home_ask`).
    /// `message` is what to say with them, perhaps nothing.
    HomeClock {
        message: String,
        rows: Vec<HomeClockRow>,
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
    },
    /// How the assistant runs, for the composer, and whether the computer is
    /// online.
    HomeAssistant {
        mode: HomeAssistantMode,
        /// The name the person gave the assistant.
        name: String,
        /// The connected provider's name, made from the configured model id
        /// (empty when none is connected).
        provider: String,
        /// The person's first name, for the greeting (empty when unknown).
        person: String,
        cloud_configured: bool,
        online: bool,
    },

    /// The conversation is full width (`panel: false`) or a side panel next
    /// to an app the person opened from a card.
    HomeLayout {
        panel: bool,
    },
    /// The host gave the home the keyboard (a Super tap, Ask Plutos,
    /// Super+D) and brought it up over open windows (`held`): the page is
    /// plain white and says what is open (`open`: the apps' names, each
    /// once). `held: false` when it goes back under them.
    HomeHeld {
        held: bool,
        open: Vec<String>,
    },
    /// The bundled wallpaper behind the home (`None`: a picture of the
    /// person's own), so the words on it can be read.
    HomeWallpaper {
        name: Option<String>,
    },
    /// Whether this is the live session from the install medium
    /// (`boot=casper`), where the home offers "Install Plutos OS".
    HomeInstall {
        available: bool,
    },
    /// How many of the home's questions wait for an answer while windows
    /// cover the home (the menu bar's mark; 0: no mark). Pressing the mark
    /// opens `shell_open` `question`.
    HomeQuestions {
        waiting: u32,
    },
    /// The menu bar's mark was pressed: the home shows its oldest question
    /// waiting for an answer and puts the focus on it.
    HomeShowQuestion,
    /// How many jobs are running, and how many wait for the person (the
    /// menu bar's "3 jobs running", the home's heading).
    JobsRunning {
        running: u32,
        waiting: u32,
        /// Agent mode only: the menu bar's jobs item opens a menu with "Stop
        /// all jobs". Left out when agent mode is off, so the event is
        /// exactly what it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        stoppable: Option<bool>,
    },
    /// A card of agentd's own: an approval it asks for by itself (computer
    /// control), safe mode, or an agentd too old. The dock queues these, so
    /// they never replace the answer to the user's ask, nor it them.
    AgentCardPushed(AgentCard),
    /// The answer to an ask from the command bar's AI chat that the dock
    /// must show: an approval (approvals are answered on the dock only).
    /// The dock queues it like agentd's own cards, so it never replaces the
    /// card shown, nor is replaced by a later answer.
    AgentCardQueued(AgentCard),
    /// Approval `id` closed (answered anywhere, expired, or its session
    /// ended): the dock drops its picture (Task 36).
    AgentCardClosed {
        id: Uuid,
    },
    A11y {
        high_contrast: bool,
        reduce_motion: bool,
        #[ts(inline)]
        text_scale: TextScale,
    },
    /// Everything the menu bar shows besides the indicator. `front_app` is
    /// the name of the app in front (`None`: the desktop); `front_detail`
    /// its real app id and window title, for hover only. Both are outside
    /// text, made plain and short by the host, and never sent to agentd.
    /// `network`: the kind of connection in use; `wifi` names the access
    /// point when it is Wi-Fi and the access point is known.
    MenuBar {
        front_app: Option<String>,
        front_detail: Option<String>,
        /// The app in front is on the never-show list: the bar shows its
        /// name, and leaves it out of what the assistant reads (its PAP
        /// tree). Left out otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        front_never_show: Option<bool>,
        clock: String,
        wifi: Option<WifiView>,
        network: NetworkKind,
        battery: Option<BatteryView>,
        /// Plutos is looking at the screen (computer control): the bar
        /// shows a small dot labelled "Plutos is looking at your screen".
        looking: bool,
    },
    /// The menus of the app in front, when it has published some (the
    /// menu bar shows them next to its name). `app_id` is one of the five
    /// built-in apps' ids; `groups` have passed the shell's validation.
    /// Sent with no groups when no app in front has a menu. All text is
    /// shown as text nodes only.
    AppMenu {
        app_id: String,
        groups: Vec<MenuGroup>,
    },
    /// The wallpaper was drawn again: glass slices
    /// (`pikko://shell/glass/<output>/<region>.png`) are new. `version`
    /// only grows; surfaces load their slice with `?v=<version>`.
    Glass {
        version: u32,
    },
    /// The dock's apps: pinned ones in the user's order, then running
    /// apps that aren't pinned, in the order their windows first opened.
    Dock {
        pinned: Vec<DockApp>,
        running: Vec<DockApp>,
    },
    /// Put the keyboard in the ask bar (a Super tap, the menu bar's "Ask to
    /// change"), showing `placeholder` until the user types.
    AskBarFocus {
        placeholder: String,
    },
    /// Settings asked (through `org.pikkoos.Shell1.CannedAsk`, never through
    /// a bridge call) for one of the fixed asks. Sent to the dock only; the
    /// dock puts the kind's fixed text in the ask bar as if typed and sends
    /// exactly one `agent_ask`. An unknown kind never becomes an event.
    DockCannedAsk {
        kind: CannedAsk,
    },
    /// The host took back the keyboard it gave the dock (Esc, a second
    /// Super tap): the page stops holding it.
    KeyboardReleased,
    /// Whether the dock hides itself (Settings, Appearance: "Automatically
    /// hide and show the dock"). Sent to the dock once it is ready and
    /// again on each change. While it is on the host reserves no room for
    /// the dock and the page keeps it out of sight, taking pointer events
    /// only on a thin strip at the bottom edge until the pointer rests there.
    DockAutohide {
        on: bool,
    },
    /// Whether the session shows a dock (#425): the command bar's Pin to
    /// dock and the apps grid's pin switches are offered only then. The
    /// conversation home takes the dock's place, so beside it this is
    /// false. Sent to the command bar and the apps grid once each is ready,
    /// and again on a change.
    DockShown {
        on: bool,
    },
    /// What the lock screen's password check is doing or came to. It never
    /// says why a password was wrong, and never carries the text.
    LockAuth {
        state: LockAuthState,
    },
    /// Caps Lock changed (the lock page shows a plain warning).
    LockCaps {
        on: bool,
    },
    /// What the lock page shows besides the password: the clock, the "While
    /// you slept" cards and, when the shell holds notifications back, one
    /// count sentence (`held`). Never any notification text.
    LockView {
        time: String,
        date: String,
        cards: Vec<SleptCardView>,
        held: Option<String>,
    },
    /// The answer to an ask made on the lock page.
    LockReply(LockCard),
    /// Everything the greeter page shows: the people, who is picked, what
    /// the password check is doing, notices, the menu-bar-style status, the
    /// greeter's own accessibility switches and the "Forgot password?" steps.
    /// Never any password or why one was wrong.
    Greeter(GreeterState),
    /// Everything the first-run page shows. Never the key.
    FirstRun(FirstRunView),
    /// The dock's first-run chip ("Try: make the text bigger") and a pointer
    /// at the ask bar; `None` clears it.
    TourHint {
        chip: Option<String>,
    },
    /// The host gave this surface the keyboard (Super+M: the menu bar;
    /// Super+D: the dock): the page puts it on its first control, and gives
    /// it back (`surface_release_keyboard`) on Esc, a click elsewhere or
    /// once something is chosen. The host takes it back itself on Esc or a
    /// second press (`keyboard_released`).
    KeyboardFocus,
    /// Ctrl+Alt+Esc: open the Force quit dialog (the menu bar's; the
    /// keyboard has just been given to it, as for `KeyboardFocus`). `id` is
    /// the app to pick in it, when the system monitor asked for one.
    ForceQuitOpen {
        id: Option<String>,
    },
    /// Who is using the camera and the microphone now, for the menu bar's
    /// privacy dots (the shell reads PipeWire; these are app names, plain
    /// text, at most six each, and nothing else about what is captured).
    /// Both lists empty means no dot. Sent to the menu bar when its page is
    /// ready and on every change.
    Privacy {
        camera: Vec<String>,
        microphone: Vec<String>,
        /// The names above that are on the never-show list: the dots show
        /// them, and the assistant's PAP tree calls each "an app". Left out
        /// when there are none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        never_show: Option<Vec<String>>,
    },
    /// The phones connected now through the phone link, for the menu bar's
    /// phone dot: their names, plain text, at most six, and nothing else.
    /// Empty means no dot. Sent to the menu bar when its page is ready and on
    /// every change.
    Phone {
        names: Vec<String>,
    },
    /// The apps being read now, for the menu bar's looking dot (Task 25):
    /// every app whose tree the compositor says is read (a screen session, a
    /// local dump, off-screen windows too), and what else Plutos's screen
    /// session reads. It shows while this isn't empty, and its card offers
    /// "Stop reading <App>" for each (`ShellStopReading`). Names are
    /// outside text, made plain and short by the host; at most 16. Sent to
    /// the menu bar when its page is ready and on every change.
    PapReading {
        apps: Vec<PapReadingView>,
        /// More apps are read than `apps` names. Left out otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        more: Option<bool>,
        /// A screen session (a job) is running. Left out otherwise: the
        /// apps are read for something else, such as a local dump.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        job: Option<bool>,
    },
    /// Wi-Fi on or off, and the networks in range (strongest first, the
    /// one in use at the top). Joined with `NetWifiConnect` by token.
    Wifi {
        enabled: bool,
        networks: Vec<WifiNet>,
        /// This computer has a Wi-Fi adapter.
        available: bool,
        /// A key or switch on the computer has Wi-Fi off; it can't be
        /// turned on from here.
        switched_off: bool,
    },
    /// What the control centre shows besides Wi-Fi. `None` where there is
    /// no such thing: no Bluetooth adapter, no backlight (the brightness
    /// slider is hidden), no sound output known, agentd not running (the
    /// "Where the AI may run" choice can't be changed). `opened` is set
    /// when the panel has just been opened: the page fetches its pull-only
    /// lists (Wi-Fi, the tier summary) again.
    Control {
        opened: bool,
        bluetooth: Option<bool>,
        focus: bool,
        night_light: bool,
        brightness: Option<u8>,
        volume: Option<u8>,
        outputs: Vec<SoundOutput>,
        device_only: Option<bool>,
    },
    /// The notification banners on screen, oldest first (at most 3; none:
    /// the banners surface closes).
    Banners(Vec<NotificationView>),
    /// Every notification in memory, grouped by app: the app with the
    /// newest one first.
    History(Vec<AppGroup>),
    /// A volume or brightness key changed `kind` to `percent` (0 to 100).
    Osd {
        kind: OsdKind,
        percent: u8,
    },
    /// The computer-control bar: what to show. `kind` is `working`,
    /// `paused` or `needs_you` (the bar is freed on `hidden`, which is
    /// never sent). `text` is the line that names the state ("Pikko is
    /// using your computer", or what Pikko needs you for), `step` what it
    /// is doing now. Both are plain, short text from outside.
    CcBar {
        kind: String,
        text: String,
        step: String,
    },
    /// The teach layer's marks (PAP Task 31), in the surface's own points,
    /// replacing any drawn before; an empty list clears them. Each screen's
    /// layer gets the marks that touch it, and `keep_clear`: Plutos's own
    /// surfaces on that screen (cards, the bar, banners), which no note may
    /// cover where the page actually draws it.
    TeachMarks {
        marks: Vec<TeachMark>,
        keep_clear: Vec<TeachRect>,
    },
    /// The command bar's results, replacing any shown before (their tokens
    /// stop working). `query_id` grows with each search; 0 means the bar
    /// was closed: the field empties (and the menu closes) so it opens
    /// empty, and nothing typed after it opens is ever cleared.
    Results {
        query_id: u32,
        groups: Vec<ResultGroup>,
    },
    /// The command bar's Clipboard mode: the items that match what is
    /// typed, pinned ones first, then newest first. Sent again when the
    /// history changes while that mode is shown.
    Clip {
        items: Vec<ClipView>,
    },
    /// The command bar's Snippets mode: the snippets that match.
    Snippets {
        items: Vec<SnippetView>,
    },
    /// The command bar's Windows mode: the app windows that match, in the
    /// order they opened. Sent again when windows change while that mode
    /// is shown. `place` is true when the compositor can place windows
    /// (Pikko's own: halves, thirds, centre, next screen); the bar hides
    /// those actions otherwise.
    Windows {
        windows: Vec<WindowView>,
        place: bool,
    },
    /// The first-plug card's monitor (sent when the card's page is ready,
    /// and again after each change it makes).
    FirstPlug(FirstPlugView),
    /// The menu bar's "Present" item: `available` while two screens or
    /// more extend the desktop (or while presenting); `on` while
    /// presenting (the item turns it off: "Stop presenting").
    Present {
        available: bool,
        on: bool,
    },
    /// What apps keep running in the background (now playing, tray
    /// icons). Sent when a menu bar's page is ready and on every change.
    Background(BackgroundView),
    /// The menu bar's keyboard layout indicator: the person's layouts in
    /// the order Settings shows them, and which one types now. The bar shows
    /// the indicator only when there is more than one.
    KeyboardLayout(KeyboardLayoutView),
    /// The unplug toast's words ("3 windows moved to the laptop screen"),
    /// made by the host; a monitor's model in them is outside text, made
    /// plain and short. The toast has Dismiss only.
    Toast {
        text: String,
    },
    /// What the wallpaper picker shows: the bundled wallpapers by name, in
    /// order, and every screen plugged in now with the one it shows. Sent
    /// when the picker opens (`opened`: the keyboard starts again on the
    /// first screen's wallpaper, even when the picker was only hidden) and
    /// whenever the choice or the screens change.
    Wallpaper {
        opened: bool,
        choices: Vec<String>,
        screens: Vec<WallpaperScreen>,
    },
    /// What the shut-down dialog shows (sent when its page is ready and
    /// whenever it changes, such as an app closing meanwhile).
    Power(PowerView),
    /// What the overview shows: the spaces with their windows, the
    /// timeline of what the assistant did today (oldest first, ending with
    /// "Now"), a note when sorting fell back ("I couldn't sort just now, so
    /// I grouped by app."), whether the assistant has an on-device model
    /// (the button then reads "Sort my windows into spaces") and whether a
    /// sort can be undone. Sent when the page is ready and after any change.
    Overview {
        spaces: Vec<SpaceTile>,
        timeline: Vec<TimelineEntry>,
        note: Option<String>,
        local_model: bool,
        can_undo_sort: bool,
    },
    /// What the Apps grid shows: the sections (built-in apps; made and web
    /// apps, empty until agentd phase 2), whether making an app is ready
    /// (`can_make`; not yet, so the box says so) and whether "Get more
    /// apps" shows (`store`: the App Store is installed). Sent when the page
    /// is ready and after a pin changes.
    AppsGrid {
        builtin: Vec<AppGridItem>,
        made: Vec<AppGridItem>,
        web: Vec<AppGridItem>,
        can_make: bool,
        store: bool,
    },
    /// What the screenshot bar shows: `recording` (the Record button is
    /// Stop), `window` (Window mode is offered: only once the shell knows
    /// window geometry). Sent when the page is ready and when a recording
    /// starts or ends.
    ShotBar {
        recording: bool,
        window: bool,
    },
    /// PAP: whether anyone observes the page's tree now (the same JSON an
    /// app page gets). A page learns only this, never who observes or what
    /// was read. Only the surfaces that publish a tree get it.
    PapObserved {
        on: bool,
    },
    /// PAP: the page opens again (`pap_open`) and sends a fresh snapshot
    /// (the host dropped a change it never finished, or the surface moved).
    PapResync,
    /// What rings now and what was missed, whole, whenever that changes: for
    /// the ringing card and the lock screen.
    Ringing(RingingView),
}

/// What rings, alarms first, and what was missed. The lock screen's copy
/// never has a name in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct RingingView {
    pub rings: Vec<RingView>,
    pub missed: Vec<MissedView>,
}

/// An alarm can be snoozed, a timer can have a minute more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum RingKind {
    Alarm,
    Timer,
}

/// One alarm or timer that rings. `time` is when it was due, `label` what it
/// is called without its name ("Alarm", "10 minute timer"); `name` is the
/// person's own text, shown as a text node only. `alarm` is the number of the
/// alarm that rings, for the assistant: two alarms can have the same time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct RingView {
    pub id: u32,
    pub kind: RingKind,
    pub time: String,
    pub label: String,
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub alarm: Option<u32>,
}

/// One that was missed, as the sentence to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct MissedView {
    pub id: u32,
    pub text: String,
}

/// What an app in the Apps grid is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum AppKind {
    Builtin,
    Made,
    Web,
}

/// One app in the Apps grid. `desktop_id` names it for `AppsLaunch`,
/// `AppsPin` and `AppsRemove`; `name` is outside text, made plain and short
/// by the host and shown as a text node only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct AppGridItem {
    pub desktop_id: String,
    pub name: String,
    pub pinned: bool,
    pub kind: AppKind,
}

/// One space in the overview. `current`: the one being shown now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct SpaceTile {
    pub id: u32,
    pub name: String,
    pub current: bool,
    pub windows: Vec<SpaceWindow>,
}

/// A window in a space: an icon (the app's first letter) and title tile.
/// `app` and `title` are outside text, made plain and short by the host,
/// shown as text nodes only and never sent to agentd (a sort sends them to
/// the on-device model only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct SpaceWindow {
    pub id: u32,
    pub app: String,
    pub title: String,
}

/// One item of the "Go back in time" strip. `label` is "11:03" (or "Now");
/// `summary` is agentd's words made plain and short; `change_id` names the
/// change for `agent_undo` (only when `undoable`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct TimelineEntry {
    pub label: String,
    pub summary: String,
    pub change_id: Option<Uuid>,
    pub undoable: bool,
}

/// A first-run screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum FirstRunStep {
    Where,
    Key,
    Model,
    Privacy,
    BringOver,
}

/// Everything the first-run page shows, sent whenever any of it changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct FirstRunView {
    pub step: FirstRunStep,
    /// The screens in this run, in order (Key is missing for device-only,
    /// Bring over when there is no importer).
    pub steps: Vec<FirstRunStep>,
    /// Where `step` is in `steps`.
    pub index: u32,
    pub places: Option<AiPlaces>,
    /// A key is stored in agentd (the key itself is never here).
    pub key_saved: bool,
    pub cap_usd: Option<u32>,
    pub model_note: String,
    pub location: Option<bool>,
    /// The system's time zone, read-only.
    pub time_zone: String,
    pub importer: bool,
    /// Bring things over: what was found and how the copy is going.
    pub bring: BringView,
    pub error: Option<String>,
}

/// Where Bring things over is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum BringState {
    /// Nothing asked yet.
    #[default]
    Idle,
    /// Opening drives and looking.
    Looking,
    /// Looked: `bundles` holds what was found (maybe nothing).
    Found,
    /// Copying, in the background.
    Copying,
    Done,
    /// The copy stopped; `words` says why.
    Stopped,
}

/// One bundle that was found. `token` is the host's for this list only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct BundleChoice {
    pub token: String,
    /// The drive's name, made plain and short.
    pub drive: String,
    /// The Windows account it came from, made plain and short.
    pub windows_user: String,
    /// When it was made, as a date ("3 Feb 2027").
    pub made: String,
}

/// What the Bring things over screen shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct BringView {
    pub state: BringState,
    pub bundles: Vec<BundleChoice>,
    /// Drives that need a password before anyone can look on them.
    pub locked: u32,
    pub done_files: u32,
    pub total_files: u32,
    /// Files placed beside one of the same name, as "name (from Windows)".
    pub renamed: u32,
    /// Things left out (each with its reason in the import's notes).
    pub left_out: u32,
    /// One plain sentence about the copy, or none.
    pub words: Option<String>,
}

/// The password check on the greeter: the same states as the lock screen.
pub type GreeterAuth = LockAuthState;

/// One person on the greeter. `avatar` is a `pikko://` address the host
/// issued (never a path); `display` is outside text, made plain and short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct UserTile {
    pub uid: u32,
    pub display: String,
    pub avatar: Option<String>,
    pub signed_in: bool,
}

/// The greeter's own accessibility switches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct AccessView {
    pub screen_reader: bool,
    pub bigger_text: bool,
    pub high_contrast: bool,
}

/// The greeter's whole state, sent whenever any of it changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct GreeterState {
    pub users: Vec<UserTile>,
    /// The uid whose password is being asked for, if any.
    pub selected: Option<u32>,
    pub auth: GreeterAuth,
    /// One plain sentence (no one can sign in, a crash notice, a refused
    /// power action), or none.
    pub notice: Option<String>,
    pub wifi: Option<WifiView>,
    pub battery: Option<BatteryView>,
    pub access: AccessView,
    /// The "Forgot password?" steps when they are open.
    pub forgot_steps: Option<Vec<String>>,
    /// The keyboard layout name, when known.
    pub layout: Option<String>,
    /// How many keyboard layouts are set up (the page shows the
    /// "Alt+Shift changes the keyboard layout" hint only for two or more).
    pub layout_count: u32,
}

/// What kind of "While you slept" card this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum SleptKind {
    Updates,
    Unfinished,
    Weather,
}

/// One "While you slept" card: the host's own sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct SleptCardView {
    pub kind: SleptKind,
    pub text: String,
}

/// The answer to a lock-screen ask. There is no where-tag (nothing runs in
/// the cloud while locked) and no approval card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum LockCard {
    Working,
    Done { message: String },
    Refused { message: String },
}

/// The lock screen's password check, as the page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum LockAuthState {
    Idle,
    Checking,
    /// `attempts` counts the wrong passwords since the screen was locked.
    Wrong {
        attempts: u32,
    },
    TooManyTries,
    NeedsNewPassword,
    Unavailable,
}

/// The shut-down dialog (design 9.5.3) for `action` (shut down, restart
/// or log out). `ask`: the question asked first ("Shut down now?"), before
/// any app is asked to close. Otherwise: `apps`, the apps still open 10
/// seconds after they were asked to close (at most 8; `more` says how many
/// others); `busy`, what holds the computer up, as "{who} is {why}"
/// (logind's inhibitors). Both are outside text, made plain and short by
/// the host, and shown as text nodes only. `update`: an update is ready to
/// install, so "Update and shut down" (or "Update and restart") is offered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct PowerView {
    pub action: PowerAction,
    pub ask: bool,
    pub apps: Vec<String>,
    pub more: u32,
    pub busy: Vec<String>,
    pub update: bool,
}

/// One item in the Bin. `token` names it for `bin_restore` (the latest
/// list only); `name` and `place` (the folder it came from, from `~`
/// inside home) are outside text, made plain and short by the host;
/// `deleted` says when it was binned; `goes_in_days` is how long until it
/// is deleted for good, only for items binned since Plutos first started
/// (`None`: kept until the Bin is emptied).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct BinItem {
    pub token: String,
    pub name: String,
    pub place: String,
    pub deleted: String,
    pub goes_in_days: Option<u32>,
}

/// One change "Moved by Plutos": agentd's change id (what Put back sends
/// with `agent_undo`), its summary (agentd's words, made plain and short)
/// and when ("Today", "3 days ago").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct MovedItem {
    pub change_id: Uuid,
    pub summary: String,
    pub when: String,
}

/// One screen in the wallpaper picker. `output` is its connector (what
/// `wallpaper_set` names); `label` its name for people (the model, outside
/// text made plain and short by the host, or "laptop screen"); `current`
/// the wallpaper it shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct WallpaperScreen {
    pub output: String,
    pub label: String,
    pub current: String,
}

/// The monitor a first-plug card asks about. `head` is its connector name
/// (what the card's calls name); `label` is its model, outside text made
/// plain and short by the host. `side`: where it is beside the other
/// screens; `main`: it is the main display (the dock's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct FirstPlugView {
    pub head: String,
    pub label: String,
    pub side: Side,
    pub main: bool,
}
