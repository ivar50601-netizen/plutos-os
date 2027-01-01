//! What a web surface may ask the host to do.
//!
//! Rules for every call added here (and in later tasks):
//! - no field names a command, program, path or URL; files, apps and
//!   Wi-Fi networks are referred to only by tokens or desktop ids the host
//!   issued (a token is scoped to the surface it was issued to and valid
//!   for that surface's latest list only);
//! - no field carries a secret (passwords and keys are typed into native
//!   fields that never touch web code);
//! - the variant name starts with its namespace, and `namespace()` maps it;
//! - integers only: no f32/f64 in Call (browsers send 10.0 as 10);
//! - no u64 in Call or Event (ts-rs maps it to bigint, which JSON.stringify
//!   cannot send); ids are u32 or host-issued string tokens;
//! - an `Option` field may be sent as `null` or left out (JSON.stringify
//!   drops `undefined`); every other field must be present.
//!
//! One exception: `pap_frame` carries a page's PAP frame as JSON, ids and
//! number values included. The host holds it to the app bridge's PAP rules
//! (`pikko_app_bridge::decode_pap_frame`: its canonical shape, unknown
//! fields refused, PAP's limits) before it goes anywhere.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::event::{MediaAction, RingKind};
use crate::home::{
    HomeClockAct, HomeConflict, HomeJobAct, HomeJobSpec, HomeOfferAnswer, HomeOpenWith,
};
use crate::surface::Namespace;

/// One request from a surface: `{"id": 1, "body": {"call": "...", "args": {...}}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct Envelope {
    /// Chosen by the surface; the reply carries it back.
    pub id: u32,
    pub body: Call,
}

/// A rectangle in surface-local logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum Call {
    /// The page has drawn its first frame and may be shown.
    SurfaceReady,
    /// Where the surface takes clicks; elsewhere clicks go through.
    SurfaceSetInputRects {
        rects: Vec<Rect>,
    },
    /// Where the page shows things computer control must never touch (an
    /// approval card, a banner), in the surface's own pixels, rounded
    /// outward. An empty list says none remain. The host adds the
    /// surface's place on the screen and keeps the result for the guard;
    /// a surface that says nothing, or nonsense, is covered by its input
    /// region instead.
    SurfaceSetProtectedRects {
        rects: Vec<Rect>,
    },
    /// The height the content needs (panels that grow with their content).
    SurfaceRequestHeight {
        px: u32,
    },
    /// The surface asks to be closed (Escape, a Done button).
    SurfaceClose,
    /// The surface gives back the keyboard the host gave it (a Super tap
    /// puts it in the dock's ask bar until Esc or a click elsewhere). A page
    /// can only give the keyboard up, never take it.
    SurfaceReleaseKeyboard,
    /// Where the page wants a native field drawn over it (the password or the
    /// key). The host draws and places the widget; the page never sees what
    /// is typed into it. The rectangle is clamped into the window.
    SurfaceSetNativeSlot {
        slot: NativeSlot,
        rect: Rect,
    },
    /// The page opened (or closed) a menu of its own, such as the command
    /// bar's Actions menu or snippet editor. While one is open the host lets
    /// Esc reach the page to close it; if the page doesn't say it closed
    /// soon after, or Esc comes again within a second, the host closes the
    /// surface itself (a page can never keep the keyboard). Only the
    /// command bar's menus are followed: from any other surface the host
    /// answers with an error.
    SurfaceMenu {
        open: bool,
    },

    /// PAP (see-only): the page (re)starts its tree for the agent. The reply
    /// is `{"on": bool}`, whether anyone observes it now. Only the dock, the
    /// menu bar, the app grid and the home may (`pap_surface_name`).
    PapOpen,
    /// One frame of the page's tree (`PapPageFrame`, the app bridge's type).
    /// The host strips every action from it and places its root at the
    /// surface's screen bounds. There is no call to answer an invoke: the
    /// host refuses them itself.
    PapFrame {
        #[ts(type = "import(\"./apps/PapPageFrame\").PapPageFrame")]
        frame: serde_json::Value,
    },

    /// Ask the assistant. agentd decides whether it runs, asks first or refuses.
    AgentAsk {
        text: String,
    },
    /// One click on an approval card's button: one approve, for this id only.
    AgentApprove {
        id: Uuid,
    },
    /// The third button of a card that offers it ("Always", an app's
    /// first-use question): a yes that is kept. The dock's alone.
    AgentApproveAlways {
        id: Uuid,
    },
    AgentDecline {
        id: Uuid,
    },
    /// Undo one named change. The host sends it to agentd only when agentd
    /// can undo by id (`Status.protocol >= 2`).
    AgentUndo {
        change_id: Uuid,
    },
    /// "Start it" on the "assistant isn't running" card.
    AgentStartAssistant,
    /// The "This device only" switch.
    AgentSetDeviceOnly {
        on: bool,
    },
    AgentTiers,
    AgentHistory,

    /// The saved conversation, as JSON text (the reply). The host swaps each
    /// file's path for a token it keeps; a thread that doesn't read starts
    /// over.
    HomeThreadLoad,
    /// Saves the conversation: the page's JSON text, at most 512 KB. The host
    /// checks its envelope and size, swaps the tokens back, and writes it.
    HomeThreadSave {
        json: String,
    },
    /// "Clear conversation": deletes the saved thread.
    HomeThreadClear,
    /// Asks the assistant from the composer. The answer comes as events
    /// (`agent_card`, `home_files`, `home_clock`), not as the reply.
    HomeAsk {
        text: String,
    },
    /// Opens a file card's file, by a token the host issued; anything else is
    /// refused.
    HomeOpenFile {
        token: String,
        with: HomeOpenWith,
    },
    /// A button on the row of an alarm or a timer. A row can be old and its
    /// number another one's by now, so nothing is turned off that isn't
    /// called `title` any more. The reply is what happened: "opened", "off",
    /// "stopped" (it rang, or it is a timer), or "gone" when there is no such
    /// one any more.
    HomeClockAct {
        id: u32,
        kind: RingKind,
        title: String,
        act: HomeClockAct,
    },
    /// The standing jobs, as `Event::HomeJobs` (also the reply).
    HomeJobs,
    /// "Start job": makes a standing job from the confirmed card.
    HomeJobCreate {
        job: HomeJobSpec,
    },
    /// Pause, resume, delete or run once a job in the rail.
    HomeJobAct {
        id: Uuid,
        act: HomeJobAct,
    },
    /// The answer to a suggestion card (`Event::HomeOffer`). Make on an app
    /// suggestion comes back as an approval card (`apps.make` asks first).
    HomeOfferAnswer {
        id: Uuid,
        answer: HomeOfferAnswer,
    },
    /// Agent mode: a run's review, as `HomeReview`. Also what the card reads
    /// again after a restart.
    ReviewOpen {
        run: Uuid,
    },
    /// Put back one change (`line`) or, with no line, every change the run
    /// made. Replies with the review. A line whose undo reaches later
    /// changes comes back with `ask` and nothing changed until `confirm`.
    ReviewUndo {
        run: Uuid,
        line: Option<Uuid>,
        #[serde(default)]
        confirm: bool,
        #[serde(default)]
        choice: Option<HomeConflict>,
    },
    /// Accept all: the card closes and the 30-day clock starts.
    ReviewAccept {
        run: Uuid,
    },
    /// Put the conversation back to full width (`on: false`) or at the side
    /// of the app that was opened (`on: true`).
    HomeSidePanel {
        on: bool,
    },

    /// Open (or focus) one of the shell's own things. `AskBar` from the menu
    /// bar's "Ask to change": the host names the front app in the ask bar's
    /// placeholder itself; the app's name is never part of the call.
    ShellOpen {
        target: ShellTarget,
    },
    /// An item of the front app's menu was chosen (menu bar only). `item`
    /// is an id from the `AppMenu` event the page was given; the host
    /// passes it to the app that published that menu, and only to it.
    ShellAppMenuActivate {
        item: String,
    },
    /// Agent mode: "Stop all jobs" in the menu bar's jobs menu (menu bar
    /// only). It names no job; agentd pauses every job, stops every run and
    /// declines what jobs wait on, and the reply says how many.
    ShellStopJobs,
    /// The looking dot's "Stop reading <App>" (menu bar only). `app_id` is
    /// one from the `PapReading` event the page was given; the host takes
    /// the app's `see` away for the rest of the screen session (agentd and
    /// the compositor both), and nothing is saved.
    ShellStopReading {
        app_id: String,
    },

    /// A button of the now-playing popover (menu bar only). The host acts
    /// on the player it chose for the bar; the call names no player.
    BackgroundMedia {
        action: MediaAction,
    },
    /// A tray icon was clicked (menu bar only): the app's own Activate.
    /// `id` is one from the `Background` event.
    BackgroundTrayActivate {
        id: String,
    },
    /// A tray icon's menu was asked for (right-click, or its arrow key):
    /// answered with the rows (`TrayMenuRow`), made plain by the host.
    BackgroundTrayMenu {
        id: String,
    },
    /// A row of the menu last sent for that tray icon was chosen: the host
    /// sends the app a "clicked" for it, and only for a row it sent.
    BackgroundTrayChoose {
        id: String,
        row: i32,
    },

    /// Log out, lock, restart, shut down or sleep. The host decides how
    /// (confirmations, apps asked to close); the page only names the action.
    PowerRequest {
        action: PowerAction,
    },
    /// The Pikko menu asks, each time it opens, whether to show **Switch
    /// user** (or **Log out to switch**) and in which words. The host
    /// answers `null` (fewer than two people) or `{ label, closes_apps }`.
    PowerSwitchItem,
    /// The Pikko menu asks, each time it opens, for the person's name for
    /// **Log out {name}…**. The host answers `{ name }`, `name` being plain
    /// text or `null` when it doesn't know one (the menu then says "Log
    /// out…"). Only the menu bar asks.
    PowerUserName,
    /// **Force quit an app…**: the apps running now, as
    /// `{ apps: [{ id, name }] }` (`id` is an opaque handle for
    /// [`Call::PowerForceQuit`]), from the host's own reading of the user
    /// manager's app units. Only the menu bar asks.
    PowerForceQuitList,
    /// "Force quit" on that dialog, after its one confirmation: the host
    /// stops every unit of the app `id` (one of the list's, else refused),
    /// and never the shell, the session, agentd or the greeter.
    PowerForceQuit {
        id: String,
    },
    /// "Shut down anyway" (or "Restart anyway", "Log out anyway") on the
    /// shut-down dialog: once per dialog. The host takes it only from the
    /// dialog it opened for the flow under way.
    PowerConfirm,
    /// Cancel (or Esc) on the shut-down dialog: the flow stops; nothing
    /// more is asked to close.
    PowerCancel,
    /// "Update and shut down" / "Update and restart" on the shut-down
    /// dialog, when an update is ready: PackageKit installs it on the way
    /// (`Offline.Trigger`), then the computer restarts into it. Only the
    /// action the dialog is about is taken.
    PowerUpdateAnd {
        action: PowerAction,
    },
    /// The restart toast's buttons ("Restart to finish updating"): Now
    /// starts the Restart flow (apps asked to close first); Remind me hides
    /// it for 4 hours. Nothing restarts by itself.
    PowerRestartToast {
        choice: ToastChoice,
    },

    /// The apps the dock may open: `[{desktop_id, name}]`, from the host's
    /// own reading of the installed `.desktop` entries.
    AppsList,
    /// Opens an installed app by a desktop id the host listed (anything
    /// else is refused), in a systemd scope of its own.
    AppsLaunch {
        desktop_id: String,
    },
    /// The Apps grid's sections, as an `Event::AppsGrid` (also the reply).
    AppsGridList,
    /// Pins (`on`) or unpins an installed app, by a desktop id the grid
    /// listed (anything else changes nothing): writes `pinned-apps`, which
    /// the dock follows.
    AppsPin {
        desktop_id: String,
        on: bool,
    },
    /// Removes a made or web app (never a built-in one), by the id the grid
    /// listed. The page asks first; made and web apps arrive with agentd
    /// phase 2, until then the host says so.
    AppsRemove {
        id: String,
    },

    /// The screenshot bar's buttons. `Area` has the page show its drag
    /// overlay (the picture is taken by [`Call::CaptureRect`]); `Screen`
    /// saves the main screen as Print does; `Window` is refused until the
    /// shell knows window geometry; `Record` starts a screen recording
    /// (one at a time, no audio) and the bar's button becomes Stop.
    CaptureStart {
        mode: CaptureMode,
    },
    /// The rectangle the user dragged in Area mode, in the screen's own
    /// (logical) pixels from its top-left corner. The host bounds it to the
    /// screen; an empty rectangle saves nothing.
    CaptureRect {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// Stops the screen recording that is running (a no-op when none is).
    CaptureStopRecording,

    /// Acts on one app window, by the id the host reported for it.
    WindowsAct {
        id: u32,
        action: WindowAction,
    },

    /// The lock page asks the host to put the keyboard back in its password
    /// field (after a click on the page). It names no field and carries no text.
    LockFocusPassword,
    /// The lock page's ask box: what the person typed while locked. agentd
    /// limits what it will do then (no cloud, no approval cards); the answer
    /// comes back as `Event::LockReply`.
    LockAsk {
        text: String,
    },

    /// The greeter page picks a person's tile. `uid` must be one the host
    /// listed; anything else is refused. No name or text is sent.
    GreeterSelect {
        uid: u32,
    },
    /// Back from the password step to the list of people (cancels the
    /// half-open sign-in).
    GreeterBack,
    /// Sleep, restart or shut down from the sign-in screen. logind decides;
    /// a refusal comes back as a notice in the greeter's state.
    GreeterPower {
        action: GreeterPowerAction,
    },
    /// One of the greeter's own accessibility switches. Applies to the
    /// greeter only; the person's own settings apply after sign-in.
    GreeterAccess {
        setting: AccessSetting,
        on: bool,
    },
    /// Show or hide the "Forgot password?" steps.
    GreeterForgot {
        open: bool,
    },
    /// Put the keyboard back in the native password field (after a click on
    /// the page). Names no field and carries no text.
    GreeterFocusPassword,

    /// First-run: on to the next screen (on the last one, into the tour).
    FirstRunNext,
    /// First-run: back one screen. Clears the key field.
    FirstRunBack,
    /// First-run: skip this screen (on the last one, into the tour).
    /// Clears the key field.
    FirstRunSkip,
    /// "Where the AI may run" on the first screen.
    FirstRunSetPlaces {
        places: AiPlaces,
    },
    /// The monthly cloud limit in dollars; only 2, 5 and 10 are accepted.
    FirstRunSetCap {
        usd: u32,
    },
    /// Save the key: no arguments. The host reads its own native key field,
    /// clears it and hands the text to agentd; the key never passes through
    /// the page.
    FirstRunSaveKey,
    /// "Use my location for weather": writes only the setting.
    FirstRunLocation {
        on: bool,
    },
    /// Bring things over: look for a bundle from the Windows assistant. The
    /// host opens drives read-only first. Without `ask` no password is asked
    /// for, so only USB drives open; with `ask` (the person's own press) a
    /// drive inside the computer may show the system's password prompt.
    FirstRunImportFind {
        ask: bool,
    },
    /// Bring things over: copy one bundle into the home folder, by a token
    /// from the latest `bring.bundles`. The copy goes on in the background.
    FirstRunImportStart {
        token: String,
    },
    /// The tour is over (a first reply card, or Skip on the chip). Also the
    /// dock's call; the host takes it from the dock and nothing else of
    /// first-run's.
    FirstRunTourDone,
    /// The app windows open now, as an `Event::Windows` (also the reply):
    /// the command bar's Windows mode. Titles stay in the shell.
    WindowsList,

    /// The Wi-Fi networks in range, as an `Event::Wifi` (also the reply).
    /// Each network comes with a token the host issued for this surface;
    /// a new list makes the old tokens invalid.
    NetWifiList,
    /// Turns Wi-Fi on or off (NetworkManager's `WirelessEnabled`).
    NetWifiSetEnabled {
        on: bool,
    },
    /// Joins the network the token names (one from this surface's latest
    /// list). The call never carries a password: when the network needs
    /// one, NetworkManager asks the shell, whose native prompt (above the
    /// web view, outside web code) hands it straight back.
    NetWifiConnect {
        ap_token: String,
    },

    /// Bluetooth on or off (BlueZ's `Adapter1.Powered`). The control
    /// centre's own switches and sliders are the user acting directly:
    /// none of them goes to agentd.
    BtSetPowered {
        on: bool,
    },
    /// The volume of the sound output in use, 0 to 100 (more is taken as 100).
    SoundSetVolume {
        percent: u8,
    },
    /// Makes `node` the sound output in use. Only an id from the host's
    /// latest list of outputs (the `control` event) is accepted.
    SoundSetOutput {
        node: u32,
    },
    /// The screen's brightness, 0 to 100 (more is taken as 100).
    DisplaySetBrightness {
        percent: u8,
    },
    /// Night light on or off (a warmer screen, at the temperature set in
    /// Pikko's settings).
    DisplayNightLight {
        on: bool,
    },
    /// Focus on or off (notifications held).
    FocusSet {
        on: bool,
    },

    /// Dismisses one notification (a banner's close button, or one in the
    /// history panel), by the id the host gave it.
    NotifyDismiss {
        id: u32,
    },
    /// Picks one of a notification's actions: a button's `action` as the
    /// host listed it, or `default` for a click on the notification itself.
    /// The host sends it back to the app only if that notification has it.
    NotifyAction {
        id: u32,
        action: String,
    },
    /// The history panel's "Clear all".
    NotifyClearAll,
    /// "Send a report" on a crash notice, by the notification's id. The
    /// host builds the report link itself (scrubbed, from the crash it
    /// kept for that notice) and opens it in the default browser; a page
    /// never supplies or sees a URL.
    CrashReport {
        id: u32,
    },

    /// The command bar's search field: what was typed and the mode it is
    /// in. The host answers with `Event::Results` (also the reply); typed
    /// text never leaves the shell (only AI chat mode talks to agentd).
    SearchQuery {
        text: String,
        mode: SearchMode,
    },
    /// Opens the result `token` names (one from the latest results): an
    /// app starts, a file opens in its default app, a setting opens the
    /// control centre, a command runs, an answer is copied.
    SearchOpen {
        token: String,
    },
    /// One of the Actions menu's entries for the result `token` names.
    SearchAction {
        token: String,
        action: ResultAction,
    },

    /// The clipboard history (newest first, pinned ones on top), as an
    /// `Event::Clip` (also the reply). Its contents stay in the shell:
    /// never sent to agentd, logged or put on the network.
    ClipList,
    /// Pins (or unpins) one item of the latest list, by the id the host
    /// gave it. Pinned text is kept across sessions; nothing else is.
    ClipPin {
        id: u32,
        on: bool,
    },
    /// Puts one item of the latest list back on the clipboard. The call
    /// names the item only; its contents never come from the page.
    ClipCopy {
        id: u32,
    },

    /// The user's snippets, as an `Event::Snippets` (also the reply).
    SnippetList,
    /// Saves a snippet the user typed: a new one (`id` null or left out)
    /// or one of the latest list. The reply is its id.
    SnippetSave {
        id: Option<u32>,
        short: String,
        text: String,
    },
    SnippetDelete {
        id: u32,
    },
    /// "Paste": the snippet goes to the clipboard (typing into apps needs
    /// the input-method design, which comes later).
    SnippetCopy {
        id: u32,
    },

    /// The computer-control bar's Pause button: queues one `pause` for the
    /// helper (a second press before the helper takes it adds nothing).
    CcPause,
    /// The bar's Resume button (also on `needs_you`).
    CcResume,
    /// The bar's Stop button, or Esc while paused.
    CcStop,
    /// The first-plug card's answer for the monitor `head` (its connector
    /// name, as the card was given it): extend, mirror or use only the
    /// monitor. The host takes only a head plugged in now, and remembers
    /// the choice for that set of screens.
    DisplaysChoose {
        head: String,
        choice: PlugChoice,
    },
    /// "Make monitor the main display": the dock (and the desktop icons)
    /// move to `head`.
    DisplaysMakeMain {
        head: String,
    },
    /// "Monitor is on the left/right": `head` goes to that side of the
    /// other screens.
    DisplaysSide {
        head: String,
        side: Side,
    },

    /// The menu bar's "Present" item (while two screens extend the
    /// desktop): on, the screen the bar is on (else the first other one)
    /// extends and notifications are held; off, they show again. The host
    /// knows which bar asked; the call names no screen.
    PresentSet {
        on: bool,
    },

    /// The menu bar's keyboard layout picker: switch to layout number
    /// `index` of the person's list (the order Settings shows). The host
    /// refuses a number past the end of the list.
    KeyboardLayoutSet {
        index: u32,
    },

    /// The wallpaper picker's choice: `name` is one of the bundled
    /// wallpapers (the host refuses any other), for the screen `output`
    /// names (a connector plugged in now), or, with no screen named, the
    /// default for every screen (those plugged in now drop a choice of
    /// their own). Never a file: own photos come with Settings.
    WallpaperSet {
        name: String,
        output: Option<String>,
    },

    /// The overview's spaces and the windows in them, as an
    /// `Event::Overview` (also the reply). Window titles stay in the shell.
    SpacesList,
    /// Go to the space `id` names (one the latest list showed): its windows
    /// come back and the other spaces' windows are minimised. Nothing is
    /// closed.
    SpacesGo {
        id: u32,
    },
    /// Moves one open window to another space (both ids from the latest
    /// list; anything else changes nothing).
    SpacesMove {
        window: u32,
        to: u32,
    },
    /// Renames a space; the host cleans and shortens the name.
    SpacesRename {
        id: u32,
        name: String,
    },
    /// "Group my windows by app" (or "Sort my windows into spaces" when the
    /// assistant has an on-device model): makes spaces from the groups.
    /// Only with the on-device model are titles and app names sent anywhere
    /// (to it, never the cloud); the call carries nothing.
    SpacesSort,
    /// Puts the spaces back as they were before the last sort.
    SpacesUndoSort,
    /// What the assistant did today, oldest first, as an `Event::Overview`
    /// (also the reply).
    TimelineList,
    /// "Put back" on the overview's own question: the same as `agent_undo`
    /// for a change the latest timeline listed, once.
    TimelineRestore {
        change_id: Uuid,
    },

    /// Answers an alarm or a timer that rings. `id` is from the latest
    /// `Event::Ringing`; one that has stopped meanwhile changes nothing.
    RingerAnswer {
        id: u32,
        answer: RingAnswer,
    },
    /// OK on the quiet card, for the missed ones it showed.
    RingerDismiss {
        ids: Vec<u32>,
    },
}

/// What [`Call::RingerAnswer`] may say: a closed list. `Snooze` is for an
/// alarm only, `AddMinute` for a timer only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum RingAnswer {
    Stop,
    Snooze,
    AddMinute,
}

/// What [`Call::GreeterPower`] may ask for: a closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum GreeterPowerAction {
    Sleep,
    Restart,
    ShutDown,
}

/// The greeter's accessibility switches: a closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum AccessSetting {
    ScreenReader,
    BiggerText,
    HighContrast,
}

/// Where the AI may run, as first-run asks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum AiPlaces {
    DeviceOnly,
    DeviceAndCloud,
}

/// The native fields a page may ask the host to place over it: a closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum NativeSlot {
    Password,
    Key,
}

/// The first-plug card's three answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum PlugChoice {
    /// The monitor is a screen of its own, beside the main display.
    Extend,
    /// The monitor shows the main display.
    Mirror,
    /// The monitor is the only screen; the others are turned off.
    OnlyMonitor,
}

/// Which side of the other screens a monitor is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum Side {
    Left,
    Right,
}

/// The command bar's modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum SearchMode {
    /// Apps, files, settings, commands and the calculator.
    All,
    Clipboard,
    Snippets,
    Windows,
}

/// What [`Call::SearchAction`] does to a result. `OpenWith` names an app
/// from the list the host gave with that result, never any other.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum ResultAction {
    Open,
    OpenWith {
        desktop_id: String,
    },
    /// The file's path, as text, to the clipboard.
    CopyPath,
    PinToDock,
}

/// What [`Call::WindowsAct`] may do to a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum WindowAction {
    /// Raise and focus it (brought back first if minimised).
    Activate,
    Minimise,
    Maximise,
    Close,
    /// Place it (Pikko's compositor only; the host hides these from the
    /// command bar on a stock one): left half of its screen.
    SnapLeftHalf,
    SnapRightHalf,
    ThirdLeft,
    ThirdMiddle,
    ThirdRight,
    /// Centre it at its current size.
    Centre,
    /// Move it to the screen on the right (wrapping round to the leftmost).
    NextScreen,
}

impl WindowAction {
    /// The placement actions: the ones that need Pikko's compositor.
    pub fn is_place(self) -> bool {
        !matches!(
            self,
            WindowAction::Activate
                | WindowAction::Minimise
                | WindowAction::Maximise
                | WindowAction::Close
        )
    }
}

/// What [`Call::CaptureStart`] may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum CaptureMode {
    Area,
    Window,
    Screen,
    Record,
}

/// What [`Call::ShellOpen`] may open: a closed list, nothing free-form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum ShellTarget {
    AskBar,
    ControlCentre,
    Notifications,
    CommandBar,
    About,
    BinWindow,
    WallpaperPicker,
    Overview,
    /// The whole Apps grid (the launchpad): the command bar's "Apps", the
    /// home's All apps.
    AppsGrid,
    /// The Apps grid as a panel at the left of the screen, over the windows
    /// (the dock's All apps): the same surface, opened its other way.
    AppsSide,
    /// The Settings app (the Pikko menu's **Settings…**).
    Settings,
    /// The App store (the Pikko menu's **App store**).
    AppStore,
    /// The question the home asks while windows cover it (the menu bar's
    /// mark): the home's side panel opens with it in sight.
    Question,
}

/// What [`Call::PowerRequest`] may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum PowerAction {
    LogOut,
    Restart,
    ShutDown,
    Lock,
    Sleep,
    /// Switch user (fast switching): the lock first, then a second sign-in
    /// screen on the next VT. Never asks an app to close.
    SwitchUser,
}

/// The restart toast's answers (design 9.5.2). "Tonight at 1 AM" is not
/// here: it waits for scheduling (sub-project 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/")]
pub enum ToastChoice {
    Now,
    RemindMe,
}

impl Call {
    pub fn namespace(&self) -> Namespace {
        match self {
            Call::SurfaceReady
            | Call::SurfaceSetInputRects { .. }
            | Call::SurfaceSetProtectedRects { .. }
            | Call::SurfaceRequestHeight { .. }
            | Call::SurfaceClose
            | Call::SurfaceReleaseKeyboard
            | Call::SurfaceSetNativeSlot { .. }
            | Call::SurfaceMenu { .. } => Namespace::Surface,
            Call::PapOpen | Call::PapFrame { .. } => Namespace::Pap,
            Call::AgentAsk { .. }
            | Call::AgentApprove { .. }
            | Call::AgentApproveAlways { .. }
            | Call::AgentDecline { .. }
            | Call::AgentUndo { .. }
            | Call::AgentStartAssistant
            | Call::AgentSetDeviceOnly { .. }
            | Call::AgentTiers
            | Call::AgentHistory => Namespace::Agent,
            Call::HomeThreadLoad
            | Call::HomeThreadSave { .. }
            | Call::HomeThreadClear
            | Call::HomeAsk { .. }
            | Call::HomeOpenFile { .. }
            | Call::HomeClockAct { .. }
            | Call::HomeJobs
            | Call::HomeJobCreate { .. }
            | Call::HomeJobAct { .. }
            | Call::HomeOfferAnswer { .. }
            | Call::ReviewOpen { .. }
            | Call::ReviewUndo { .. }
            | Call::ReviewAccept { .. }
            | Call::HomeSidePanel { .. } => Namespace::Home,
            Call::ShellOpen { .. }
            | Call::ShellAppMenuActivate { .. }
            | Call::ShellStopJobs
            | Call::ShellStopReading { .. } => Namespace::Shell,
            Call::BackgroundMedia { .. }
            | Call::BackgroundTrayActivate { .. }
            | Call::BackgroundTrayMenu { .. }
            | Call::BackgroundTrayChoose { .. } => Namespace::Background,
            Call::PowerRequest { .. }
            | Call::PowerSwitchItem
            | Call::PowerUserName
            | Call::PowerForceQuitList
            | Call::PowerForceQuit { .. }
            | Call::PowerConfirm
            | Call::PowerCancel
            | Call::PowerUpdateAnd { .. }
            | Call::PowerRestartToast { .. } => Namespace::Power,
            Call::AppsList
            | Call::AppsLaunch { .. }
            | Call::AppsGridList
            | Call::AppsPin { .. }
            | Call::AppsRemove { .. } => Namespace::Apps,
            Call::CaptureStart { .. } | Call::CaptureRect { .. } | Call::CaptureStopRecording => {
                Namespace::Capture
            }
            Call::WindowsAct { .. } | Call::WindowsList => Namespace::Windows,
            Call::LockFocusPassword | Call::LockAsk { .. } => Namespace::Lock,
            Call::GreeterSelect { .. }
            | Call::GreeterBack
            | Call::GreeterPower { .. }
            | Call::GreeterAccess { .. }
            | Call::GreeterForgot { .. }
            | Call::GreeterFocusPassword => Namespace::Greeter,
            Call::FirstRunNext
            | Call::FirstRunBack
            | Call::FirstRunSkip
            | Call::FirstRunSetPlaces { .. }
            | Call::FirstRunSetCap { .. }
            | Call::FirstRunSaveKey
            | Call::FirstRunLocation { .. }
            | Call::FirstRunImportFind { .. }
            | Call::FirstRunImportStart { .. }
            | Call::FirstRunTourDone => Namespace::FirstRun,
            Call::NetWifiList | Call::NetWifiSetEnabled { .. } | Call::NetWifiConnect { .. } => {
                Namespace::Net
            }
            Call::BtSetPowered { .. } => Namespace::Bt,
            Call::SoundSetVolume { .. } | Call::SoundSetOutput { .. } => Namespace::Sound,
            Call::DisplaySetBrightness { .. } | Call::DisplayNightLight { .. } => {
                Namespace::Display
            }
            Call::FocusSet { .. } => Namespace::Focus,
            Call::NotifyDismiss { .. } | Call::NotifyAction { .. } | Call::NotifyClearAll => {
                Namespace::Notify
            }
            Call::CrashReport { .. } => Namespace::Crash,
            Call::SearchQuery { .. } | Call::SearchOpen { .. } | Call::SearchAction { .. } => {
                Namespace::Search
            }
            Call::ClipList | Call::ClipPin { .. } | Call::ClipCopy { .. } => Namespace::Clip,
            Call::SnippetList
            | Call::SnippetSave { .. }
            | Call::SnippetDelete { .. }
            | Call::SnippetCopy { .. } => Namespace::Snippets,
            Call::CcPause | Call::CcResume | Call::CcStop => Namespace::Cc,
            Call::DisplaysChoose { .. }
            | Call::DisplaysMakeMain { .. }
            | Call::DisplaysSide { .. } => Namespace::Displays,
            Call::PresentSet { .. } => Namespace::Present,
            Call::KeyboardLayoutSet { .. } => Namespace::Shell,
            Call::WallpaperSet { .. } => Namespace::Wallpaper,
            Call::SpacesList
            | Call::SpacesGo { .. }
            | Call::SpacesMove { .. }
            | Call::SpacesRename { .. }
            | Call::SpacesSort
            | Call::SpacesUndoSort
            | Call::TimelineList
            | Call::TimelineRestore { .. } => Namespace::Spaces,
            Call::RingerAnswer { .. } | Call::RingerDismiss { .. } => Namespace::Ringer,
        }
    }
}
