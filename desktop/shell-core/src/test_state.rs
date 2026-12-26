//! What pikko-shell's test hooks report (`org.pikkoos.ShellTest1.State()`,
//! built only with `--features test-hooks`). Rig tests read it as JSON.

use serde::{Deserialize, Serialize};

use crate::toplevel::Toplevel;

/// The shell as a test sees it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShellTestState {
    /// Every surface that exists now (surfaces exist only while open).
    pub surfaces: Vec<SurfaceInfo>,
    /// The AI indicator's label as shown ("" until the indicator exists).
    pub indicator: String,
    /// The ask bar's placeholder as last given to the dock ("Ask to change
    /// Firefox" after the menu bar's "Ask to change").
    pub ask_placeholder: String,
    /// WebKit web processes serving the shell's views (one, or none before
    /// the first view).
    pub web_process_pids: Vec<u32>,
    /// URIs a view tried to navigate to or open and was refused.
    pub refused_loads: Vec<String>,
    /// Bridge messages refused as too big, malformed or not allowed.
    pub bridge_errors: u32,
    /// Notification banners on screen.
    pub banners: u32,
    /// Notifications in history that arrived while a hold (Focus, the lock,
    /// presenting, computer control) kept them off the screen.
    pub held: u32,
    /// Notifications in memory (the history panel's), on screen or not.
    #[serde(default)]
    pub notifications: u32,
    /// The canned asks (`org.pikkoos.Shell1.CannedAsk`) the shell accepted
    /// and relayed to the dock, as their wire names, in order.
    #[serde(default)]
    pub canned_asks: Vec<String>,
    /// App windows the Wayland worker reports, in the order first seen.
    pub toplevels: Vec<Toplevel>,
    /// Night light's gamma controls, one per output the worker knows.
    #[serde(default)]
    pub gamma: Vec<GammaInfo>,
    /// What computer control must never touch, as the registry holds it
    /// now (layout points).
    #[serde(default)]
    pub protected: Vec<ProtectedInfo>,
    /// The computer-control bar's state (`hidden`, `looking`, `working`,
    /// `paused`, `needs_you`; "" before the service is up).
    #[serde(default)]
    pub cc_bar: String,
    /// Calls the computer-control service answered (callers it refused are
    /// not counted).
    #[serde(default)]
    pub cc_calls: u32,
    /// The menu bar's "Pikko is looking at your screen" dot is on.
    #[serde(default)]
    pub looking: bool,
    /// Night light as last programmed (set at the same call that hands the
    /// gamma ramp to the Wayland worker); the headless rig output has no
    /// usable ramp, so tests read this.
    #[serde(default)]
    pub night_light: NightLightInfo,
    /// Who is using the camera and the microphone (the privacy dots).
    #[serde(default)]
    pub privacy: PrivacyInfo,
    /// The phones connected through the phone link (the phone dot), by name.
    #[serde(default)]
    pub phones: Vec<String>,
    /// The apps Plutos's screen session reads now, by id: the looking dot
    /// shows while this isn't empty, with "Stop reading" for each (Task 25).
    #[serde(default)]
    pub reading: Vec<String>,
    /// The names the looking dot listed, each list as it was shown, newest
    /// last (at most 32): what it showed during a read too short to catch.
    #[serde(default)]
    pub reading_seen: Vec<Vec<String>>,
    /// The menu bar's dot is on, for any of its reasons (computer control
    /// looking, a screen session running, apps read, recording, sharing).
    #[serde(default)]
    pub dot: bool,
    /// The idle machine: `active` or `screen_off`.
    #[serde(default)]
    pub idle: String,
    /// First-run, once the gate has run (`None` while it is suppressed or
    /// has not run). Never anything typed: only whether the key field is
    /// empty.
    #[serde(default)]
    pub first_run: Option<FirstRunInfo>,
    /// The teaching marks the shell holds now, as the input helper last
    /// sent them (`TeachMarks`, PAP Tasks 31 and 32), in screen points.
    #[serde(default)]
    pub teach_marks: Vec<pikko_bridge::TeachMark>,
}

/// Night light's state (`State().night_light`): `kelvin` is the ramp's
/// temperature while it is on, 0 while it is off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightLightInfo {
    pub on: bool,
    pub kelvin: u32,
}

/// The privacy dots (`State().privacy`): app names, empty lists for no dot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyInfo {
    pub camera: Vec<String>,
    pub microphone: Vec<String>,
}

/// One protected rectangle (`State().protected`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProtectedInfo {
    /// The surface name or native id it belongs to.
    pub surface: String,
    /// `card`, `banner`, `secret prompt` or `bar`.
    pub what: String,
    /// `[x, y, width, height]` in layout points.
    pub rect: [f64; 4],
}

/// The first-run gate as a test sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstRunInfo {
    /// `steps`, `tour` or `done`.
    pub phase: String,
    /// The current screen (`where`, `key`, `model`, `privacy`, `bring_over`).
    pub step: String,
    pub key_saved: bool,
    /// The native key field is empty (or there is none).
    pub key_field_empty: bool,
    /// The page's view, as last sent: the screens in this run.
    pub steps: Vec<String>,
    /// `Event::TourHint` sent so far, and the chip it last carried.
    pub tour_hints_sent: u32,
    pub tour_chip: Option<String>,
    /// First-run covers on screens other than the page's.
    pub covers: u32,
}

/// One output's gamma control, as the Wayland worker last reported it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GammaInfo {
    /// The output's connector name (`HEADLESS-1`).
    pub output: String,
    /// A `zwlr_gamma_control_v1` is bound for it (Night light is on).
    pub bound: bool,
    /// The compositor's gamma table size for it (0 until it says).
    pub size: u32,
    /// A ramp was handed to the compositor.
    pub applied: bool,
    /// The compositor refused the control (`failed`): no Night light there.
    pub failed: bool,
}

/// One surface.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceInfo {
    /// The bridge surface name, as serde writes it (`test_page`, `dock`…).
    pub kind: String,
    /// The output's connector name (`HEADLESS-1`), or "" while unknown.
    pub output: String,
    /// Mapped on screen.
    pub visible: bool,
    /// Has a web view (false for native surfaces).
    pub has_view: bool,
}
