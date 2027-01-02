//! What an app's Rust side is: a backend that answers the calls its page may
//! make (beyond the ones every app has, which the host answers itself:
//! `app_ready`, `app_set_title`, `app_request_close`, `app_save_state`), and
//! the context it answers in.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use async_trait::async_trait;
use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::token::TokenTable;
use pikko_app_bridge::{AppCall, AppId, PasteMode};
use pikko_shell_core::agent::AgentClient;
use pikko_web_host::scheme::{Dynamic, Ranged};

use crate::apps::calculator::Calculator;
use crate::apps::calendar::CalendarApp;
use crate::apps::contacts::ContactsApp;
use crate::apps::convert::Convert;
use crate::apps::docs::DocsApp;
use crate::apps::editor::TextEditor;
use crate::apps::files::Files;
use crate::apps::hwcheck::HwCheck;
use crate::apps::madeapp::MadeApp;
use crate::apps::music::MusicApp;
use crate::apps::notes::Notes;
use crate::apps::office::OfficeApp;
use crate::apps::photos::PhotosApp;
use crate::apps::settings::Settings;
use crate::apps::sheets::SheetsApp;
use crate::apps::slides::SlidesApp;
use crate::apps::store::StoreApp;
use crate::apps::video::VideoApp;
use crate::apps::viewer::Viewer;
use crate::window::{AppEnv, Launch, WindowHandle};

/// Every app's policy unless its backend says otherwise: everything from
/// `pikko:` only, and no fetch, XHR, WebSocket or EventSource at all.
pub const DEFAULT_CSP: &str = pikko_web_host::scheme::CSP;

pub use pikko_app_bridge::token::TokenTarget;

/// What Files cut, copied or is dragging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipEntry {
    pub targets: Vec<TokenTarget>,
    pub mode: PasteMode,
}

/// Shared by every window of the process (ruling 20): the Files cut/copy/drag
/// payload (filled by Files' backend).
#[derive(Debug, Default)]
pub struct AppShared {
    pub clipboard: RefCell<Option<ClipEntry>>,
    pub drag: RefCell<Option<ClipEntry>>,
    /// The mounted drives and network folders Files may look in (added to
    /// the home folder to make each call's `Roots`). Kept by Files' drive
    /// code; empty until it has looked.
    pub drives: RefCell<Vec<PathBuf>>,
}

/// What a backend answers in.
#[allow(dead_code)] // read by the apps' backends (Tasks 6, 10, 22)
pub struct AppCtx {
    pub window: WindowHandle,
    /// This window's number, never reused in this process (a module keeps
    /// one small session per window under it).
    pub win_id: u32,
    /// This window's tokens.
    pub tokens: Rc<RefCell<TokenTable<TokenTarget>>>,
    /// This process's.
    pub shared: Rc<AppShared>,
    pub roots: Roots,
    pub agent: AgentClient,
    /// What this window was launched with (the Viewer's one file): the user's
    /// own act, never named by a page.
    pub launch: Vec<TokenTarget>,
}

impl pikko_apps_common::tokens::PathCtx for AppCtx {
    fn tokens(&self) -> &RefCell<TokenTable<TokenTarget>> {
        &self.tokens
    }

    fn roots(&self) -> &Roots {
        &self.roots
    }
}

/// The document or workbook a module's reply names under `key`.
pub fn id_in(reply: &serde_json::Value, key: &str) -> Option<u32> {
    reply[key].as_u64()?.try_into().ok()
}

/// Puts a token for `file` in `reply`, for a page that starts again: what it
/// holds isn't always in the file its window was launched with.
pub fn name_file(ctx: &AppCtx, reply: &mut serde_json::Value, file: Option<PathBuf>) {
    if let Some(path) = file {
        let token = ctx.tokens.borrow_mut().issue(TokenTarget::Path(path));
        reply["token"] = token.into();
    }
}

#[cfg(test)]
impl AppCtx {
    /// Window 1 of a person whose home folder is `home` (canonical).
    pub fn test(home: &std::path::Path) -> AppCtx {
        AppCtx {
            window: WindowHandle::none(),
            win_id: 1,
            tokens: Rc::default(),
            shared: Rc::default(),
            roots: Roots {
                home: home.to_path_buf(),
                drives: Vec::new(),
            },
            agent: AgentClient::new(home.join("no-agentd")),
            launch: Vec::new(),
        }
    }
}

#[async_trait(?Send)]
pub trait AppBackend {
    /// One call from the page that the host did not answer itself. Errors are
    /// plain words for the person; they become the reply's `err`.
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<serde_json::Value, String>;

    /// The page is about to hear how its window was opened. What the answer
    /// needs is looked up now (Files: the drives there are).
    fn starting(&self, _shared: &Rc<AppShared>) {}

    /// The policy the app's pages are served with.
    fn csp(&self) -> &'static str {
        DEFAULT_CSP
    }

    /// The policy for the page or file with this key (`<app>/<path>`). The
    /// default is [`AppBackend::csp`] for every key; only the Viewer's PDF
    /// page is served with another.
    fn csp_for(&self, _key: &str) -> &'static str {
        self.csp()
    }

    /// The folder of the page a window launched with `launch` shows, when it
    /// is not the app's own (the Viewer's PDF page); `None` for the default.
    fn page_for(&self, _launch: &Launch) -> Option<String> {
        None
    }

    /// Big bodies served a range at a time at `pikko://app/<key>` (the PDF's
    /// bytes); `None` for none.
    fn ranged(&self) -> Option<Ranged> {
        None
    }

    /// Pages and files the backend serves itself from memory at
    /// `pikko://app/<key>` (Files' thumbnails); `None` for none.
    fn dynamic(&self) -> Option<Dynamic> {
        None
    }

    /// The page a new view loads, relative to `pikko://app/<page>/`; `None`
    /// for the app's own `index.html`. (A made app's is its current version.)
    fn start_page(&self) -> Option<String> {
        None
    }

    /// The folders (`pikko://app/<folder>/`) of other apps' pages this app's
    /// page shows in frames (Office's editors); none for every other app.
    fn framed_pages(&self) -> &'static [&'static str] {
        &[]
    }

    /// The window's title when it opens; `None` for the app's usual name.
    fn window_title(&self) -> Option<String> {
        None
    }

    /// The application runs now, for a backend that opens windows itself.
    fn started(&self, _app: &gtk4::Application, _env: &Rc<AppEnv>) {}

    /// Opens or shows the windows for a launch; `false`: the host opens the usual one.
    fn launched(&self, _targets: &[TokenTarget]) -> bool {
        false
    }

    /// Window `win` has unsaved text, so its page is asked before it closes.
    fn unsaved(&self, _win: u32) -> bool {
        false
    }

    /// The pages hold something that would be lost with them, so they stay when the app is hidden.
    fn keeps_pages(&self) -> bool {
        false
    }

    /// What the app draws itself, under its page (the Video player's picture).
    fn stage(&self, _window: &gtk4::ApplicationWindow) -> Option<gtk4::Widget> {
        None
    }

    /// A second launch asked for these files in the window there is.
    fn relaunch(&self, _targets: &[TokenTarget]) {}

    /// Session `session` (an Office tab's, see `office::Tabs`) is over for good:
    /// the backend lets go of all it has for it, and a call for it that is
    /// still under way brings nothing back. `keep_draft`: nobody was asked
    /// about its unsaved text, so that is kept for a later run.
    fn forget(&self, _session: u32, _keep_draft: bool) {}

    /// Whether the app keeps what the person has typed but not saved, so that
    /// a later run offers it again. Only these may tell the person, on the
    /// card shown after its page crashes, that their work is kept.
    fn keeps_unsaved_work(&self) -> bool {
        false
    }

    /// The app was started again, with these files, while `window` is open: whether
    /// that one takes them. Files without a taker open a window of their own.
    fn takes(&self, _targets: &[TokenTarget], _window: &WindowHandle) -> bool {
        false
    }

    /// The window is closing (`closing_last`: it is the last one) or the app
    /// is being hidden (`false`): keep what the person has typed.
    fn flush(&self, _closing_last: bool) {}
}

/// An app whose backend could not start: every call answers with the reason
/// (`None`: it isn't in this preview yet).
pub struct NoCalls(pub Option<String>);

impl NoCalls {
    fn because(why: String) -> NoCalls {
        NoCalls(Some(why))
    }
}

#[async_trait(?Send)]
impl AppBackend for NoCalls {
    async fn handle(&self, _call: AppCall, _ctx: &AppCtx) -> Result<serde_json::Value, String> {
        Err(self
            .0
            .clone()
            .unwrap_or_else(|| "That isn't in this preview of Plutos yet.".into()))
    }
}

/// The backend of `app`. `made` is the made app's id for `AppId::MadeApp`.
pub fn backend_for(app: AppId, made: Option<&str>) -> Rc<dyn AppBackend> {
    match app {
        AppId::MadeApp => match made.map(MadeApp::open) {
            Some(Ok(m)) => Rc::new(m) as Rc<dyn AppBackend>,
            Some(Err(e)) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
            None => Rc::new(NoCalls(None)) as Rc<dyn AppBackend>,
        },
        AppId::Calculator => Rc::new(Calculator::new()),
        AppId::Calendar => match CalendarApp::new() {
            Ok(c) => Rc::new(c) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Contacts => match ContactsApp::new() {
            Ok(c) => Rc::new(c) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Notes => match Notes::new() {
            Ok(n) => Rc::<Notes>::new(n) as Rc<dyn AppBackend>,
            Err(e) => Rc::<NoCalls>::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Files => Rc::new(Files::new()),
        AppId::Convert => Rc::new(Convert),
        AppId::HwCheck => Rc::new(HwCheck::new()),
        AppId::Store => match StoreApp::new() {
            Ok(s) => Rc::new(s) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Office => Rc::new(OfficeApp::new()),
        AppId::Docs => match DocsApp::new() {
            Ok(d) => Rc::new(d) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Sheets => match SheetsApp::new() {
            Ok(d) => Rc::new(d) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Slides => match SlidesApp::new() {
            Ok(d) => Rc::new(d) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Photos => match PhotosApp::new() {
            Ok(d) => Rc::new(d) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Music => match MusicApp::new() {
            Ok(d) => Rc::new(d) as Rc<dyn AppBackend>,
            Err(e) => Rc::new(NoCalls::because(e)) as Rc<dyn AppBackend>,
        },
        AppId::Settings => Rc::new(Settings::new()),
        AppId::Video => Rc::new(VideoApp::new()),
        AppId::Viewer => Rc::new(Viewer::new()),
        AppId::Editor => Rc::new(TextEditor::new()),
        _ => Rc::new(NoCalls(None)),
    }
}
