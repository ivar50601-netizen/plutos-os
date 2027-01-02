//! Plutos Browser's chrome: what the browser tells its own buttons, and the
//! limits on what they may ask. The chrome is a Plutos web app
//! (`pikko://app/browser/`); the page itself is a native WebKit view beside
//! it, which this bridge never reaches.
//!
//! Task 45b: `BrowserState`, `TabView`, `Security` and the window's calls.
//! Task 45c: the tab operations, suggestions, the first-run choice, the
//! update bar and "Send the form again?".
//! Task 45d: menus, bookmarks, downloads, find, zoom and site permissions.
//! No field ever carries a file path: a download is named by its file name
//! only.

use pikko_bridge::Rect;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::call::AppCall;
use crate::decode::AppError;

/// The most bytes the address bar may send (what was typed).
pub const MAX_BROWSER_INPUT_BYTES: usize = 8 * 1024;
/// The largest page area, and the farthest it may start from the window's
/// corner, in logical pixels.
pub const MAX_PAGE_AREA_PX: u32 = 16_384;
/// The longest search engine id.
pub const MAX_ENGINE_ID_CHARS: usize = 32;

/// How safe the front page's connection is, as the lock shows it. Nothing
/// loaded yet is not secure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum Security {
    /// https with a valid certificate.
    Secure,
    /// http, or nothing loaded yet.
    #[default]
    NotSecure,
    /// The certificate was not valid: the browser's error page shows instead
    /// of the site.
    Error,
}

/// One tab as the chrome shows it. The title and address are the page's
/// words: the chrome shows them as text, never as markup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct TabView {
    pub id: u32,
    pub title: String,
    /// The address of what the tab shows ("" before anything is opened).
    pub url: String,
    pub loading: bool,
    pub security: Security,
    pub can_back: bool,
    pub can_forward: bool,
    /// Room for the tab menu and tab groups (Task 45n): pinned to the start
    /// of the strip, its sound off, the group it is in.
    pub pinned: bool,
    pub muted: bool,
    pub group: Option<u32>,
    /// A note on the tab (Task 45f): "Reloaded to save memory", "This page
    /// used too much memory, so it was stopped.", "This page is using a lot
    /// of memory" or "Reload to send the form again?".
    pub note: Option<String>,
    /// The site is on the known-sites list (Task 45j), and what it needs
    /// that Plutos Browser doesn't have yet ("drm" or "calls"): the bar
    /// offers Open in Firefox.
    pub needs_firefox: Option<String>,
    /// The assistant may be told what the tab shows (Task 45h): the site of
    /// the page it committed is one the person allowed. Otherwise the tab
    /// strip leaves its title out of what the assistant reads.
    #[serde(default)]
    pub readable: bool,
    /// Nothing was opened in the tab yet: the chrome's new tab page shows
    /// where the page would be.
    #[serde(default)]
    pub blank: bool,
}

/// The `browser_state` event, and the reply to `BrowserReady`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BrowserState {
    /// The window these tabs are in (each window's chrome is sent its own).
    pub window: u32,
    /// A private window (Task 45e): dark, with "Private" in the chrome.
    pub private: bool,
    pub tabs: Vec<TabView>,
    /// The id of the tab in front.
    pub front: u32,
    /// The sandbox check failed: no page is ever loaded, and the chrome shows
    /// "This computer can't run web pages safely."
    pub refused: bool,
    /// The window is a ready-made web app's: no address bar, no new tab, and
    /// the site's name and who runs it. `None` in the browser's own windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub web_app: Option<WebAppView>,
    /// Task 45d: find, zoom, the permission question, menus, downloads,
    /// bookmarks.
    pub tools: BrowserTools,
}

/// A ready-made web app, as its window's chrome shows it
/// (`pikko_webapps::ready`; every word is the shipped list's, none a page's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct WebAppView {
    pub name: String,
    /// Who runs the site, and that Plutos doesn't.
    pub notice: String,
    /// Google refused the sign-in on the page in front: the chrome offers
    /// the app's start page in Firefox.
    pub sign_in_refused: bool,
    /// Why a link couldn't be opened in the web browser, in plain words.
    pub problem: Option<String>,
}

/// A change to the tab strip (`browser_tab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "op", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum TabOp {
    /// A new tab after the front one, in front.
    New,
    Close {
        id: u32,
    },
    Switch {
        id: u32,
    },
    /// Move a tab to `to` in the strip (past the end means last).
    Move {
        id: u32,
        to: u32,
    },
    /// Bring back the last closed tab (the last ten are kept).
    Reopen,
}

/// One line under the address bar (`browser_suggest`'s answer). From this
/// computer's history and bookmarks only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum Suggestion {
    Open { url: String, title: String },
    Search { words: String },
}

/// What the new tab page shows (`browser_start`'s answer), from this
/// computer's history and bookmarks only.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BrowserStart {
    pub sites: Vec<StartSite>,
    pub reading: Vec<StartRead>,
}

/// A site on the new tab page: a bookmark, or one opened often.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct StartSite {
    pub url: String,
    pub name: String,
}

/// A page under "Carry on reading".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct StartRead {
    pub url: String,
    pub title: String,
    /// Its site's host.
    pub site: String,
    /// When it was read last (Unix time, in milliseconds).
    #[ts(type = "number")]
    pub last_ms: i64,
}

/// A search engine offered at first run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct EngineView {
    pub id: String,
    pub name: String,
}

/// The `browser_first_run` event: ask which engine to search with. The first
/// is DuckDuckGo, and is chosen until the person picks another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BrowserFirstRun {
    pub engines: Vec<EngineView>,
}

/// The `browser_resend` event: a tab would send a form again (a reload, or a
/// step back to a page a form made). Nothing is sent until the person
/// answers `browser_resend { send }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BrowserResendAsk {
    pub tab: u32,
    /// The site the form goes to (its host), for the question.
    pub site: String,
}

/// The `browser_update` event: WebKitGTK was updated, and a restart finishes
/// it ("Restart to finish an update").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BrowserUpdate {
    pub restart: bool,
    /// Why a restart the person asked for did not happen, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

/// Task 45d's part of the state.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BrowserTools {
    /// The front tab's zoom (0.3 to 3.0; 1 is 100%).
    pub zoom: f64,
    /// The find bar, when it is open.
    pub find: Option<FindView>,
    /// A site's question, when one waits (the permission bar).
    pub ask: Option<PermissionAsk>,
    /// What the small view over the page shows, when it is open.
    pub popover: Option<Popover>,
    pub downloads: Vec<DownloadItem>,
    pub bookmarks: Vec<BookmarkItem>,
    /// The front tab's address is a bookmark (the star is filled).
    pub bookmarked: bool,
    /// The front tab shows its reader view.
    pub reader: bool,
}

/// The find bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct FindView {
    pub text: String,
    /// How many times the text is on the page (at most 1,000 are counted).
    pub count: u32,
    /// False when the text isn't on the page.
    pub found: bool,
}

/// A site asks for the camera, the microphone, the location or
/// notifications, or to download a file nobody clicked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PermissionAsk {
    /// The whole question, e.g. "maps.example.com wants to know your location."
    pub text: String,
    /// "Remember for this site" is offered (never in a private window, nor
    /// for a download).
    pub can_remember: bool,
}

/// The small chrome view over the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum Popover {
    Menu,
    Downloads,
    Bookmarks,
    /// About Plutos Browser: what it is built on, with credit for the tracker
    /// list (EasyPrivacy, ADR-0037) and Reader view's Readability.
    About,
}

/// Where a download is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum DownloadState {
    Running,
    Done,
    Failed,
}

/// One download: its file name, never its path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct DownloadItem {
    pub id: u32,
    pub name: String,
    pub state: DownloadState,
    // u64 in Rust; plain numbers on the wire (sizes fit in 2^53).
    #[ts(type = "number")]
    pub received: u64,
    #[ts(type = "number | null")]
    pub total: Option<u64>,
    /// Plain words on why it stopped or wasn't opened.
    pub note: Option<String>,
}

/// One bookmark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BookmarkItem {
    #[ts(type = "number")]
    pub id: i64,
    pub title: String,
    pub url: String,
}

/// The browser menu's items (`AppCall::BrowserMenu`). `Show` opens the menu
/// over the page; `Close` closes whatever is open there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum MenuItem {
    Show,
    Close,
    Downloads,
    Bookmarks,
    Find,
    Print,
    Reader,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Task 45e: a new private window.
    NewPrivateWindow,
    /// Task 45j: the front tab's address, alone, to Firefox.
    OpenInFirefox,
    /// The About page, in the popover.
    About,
}

/// `AppCall::BrowserBookmark`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum BookmarkOp {
    /// Bookmark the front tab's page (the star). Again removes it.
    Toggle,
    Remove {
        #[ts(type = "number")]
        id: i64,
    },
    /// Open it in the front tab.
    Open {
        #[ts(type = "number")]
        id: i64,
    },
}

/// `AppCall::BrowserDownloads`. Nothing a download holds is ever run by the
/// browser itself: `Open` hands the file to the app the person set for its
/// type, and only on their click; a file that runs or installs something
/// opens its folder instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum DownloadOp {
    Open {
        id: u32,
    },
    /// Open the folder it is in.
    Show {
        id: u32,
    },
    Cancel {
        id: u32,
    },
    /// Forget the finished and failed ones (the files stay).
    Clear,
}

/// The longest text the find bar sends.
pub const MAX_FIND_CHARS: usize = 500;

/// `{"event": "browser_state", "data": state}`, as the chrome reads it.
pub fn browser_state_event(state: &BrowserState) -> String {
    serde_json::json!({ "event": "browser_state", "data": state }).to_string()
}

/// The browser's size limits: what was typed (an address bar's worth, in
/// bytes: 45b counted bytes and 45c characters, and bytes is the stricter;
/// an address is one line, 45d), where the page goes, an engine id that is
/// only lower-case letters, the find text, and a zoom level that is a number
/// (the host clamps it to 0.3-3.0).
pub(crate) fn check_browser(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::BrowserNavigate { input: text } | AppCall::BrowserSuggest { text }
            if text.len() > MAX_BROWSER_INPUT_BYTES =>
        {
            bad("text too long")
        }
        AppCall::BrowserFirstRun { engine }
            if engine.is_empty()
                || engine.len() > MAX_ENGINE_ID_CHARS
                || !engine.bytes().all(|b| b.is_ascii_lowercase()) =>
        {
            bad("no such engine")
        }
        AppCall::BrowserNavigate { input } if input.contains(['\n', '\r', '\0']) => {
            bad("an address is one line")
        }
        AppCall::BrowserPageArea { rect } if !area_fits(rect) => bad("page area out of range"),
        AppCall::BrowserFind { text, .. } if text.chars().count() > MAX_FIND_CHARS => {
            bad("find text too long")
        }
        AppCall::BrowserZoom { level } if !level.is_finite() => bad("no such zoom level"),
        AppCall::BrowserOpen { address, .. } | AppCall::BrowserDownload { address }
            if address.len() > MAX_BROWSER_INPUT_BYTES || address.contains(['\n', '\r', '\0']) =>
        {
            bad("not an address")
        }
        AppCall::BrowserUndo { token } if token.len() > 256 => bad("token too long"),
        _ => Ok(()),
    }
}

fn area_fits(r: &Rect) -> bool {
    r.width <= MAX_PAGE_AREA_PX
        && r.height <= MAX_PAGE_AREA_PX
        && r.x.unsigned_abs() <= MAX_PAGE_AREA_PX
        && r.y.unsigned_abs() <= MAX_PAGE_AREA_PX
}
