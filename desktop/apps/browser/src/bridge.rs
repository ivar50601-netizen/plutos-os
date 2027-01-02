//! The chrome's calls, checked: one message from the chrome's page through
//! the app bridge's decode (size, exact shape, the browser's own namespaces)
//! into a [`Command`] for the window. Nothing a page in a tab sends ever
//! reaches this: page views have no message handler.
//!
//! The window takes its own commands ([`Command`]); the tab strip's, the
//! address bar's suggestions, the first-run choice, the restart and the
//! resend answer (Task 45c) go to [`handle`].

use std::cell::RefCell;
use std::rc::Rc;

use futures_util::FutureExt;
use gtk4::glib;
use pikko_app_bridge::{
    AppCall, AppEnvelope, AppId, BookmarkOp, MenuItem, Popover, Reply, TabOp, decode,
};
use pikko_bridge::Rect;
use pikko_browser_core::bookmarks::BookmarkId;
use pikko_browser_core::tabs::TabId;
use pikko_browser_core::{Origin, zoom};
use pikko_web_host::view::{bridge_attach_raw, id_of, refused_with};
use serde_json::Value;
use webkit6::WebView;
use webkit6::prelude::*;

use crate::tabs::PageTabs;
use crate::window::Browser;
use crate::{find, popover, print, reader, restore};

/// Said when the window has gone while a call was on its way.
const GONE: &str = "This window is closing.";

/// What the chrome asked the window to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// The chrome has drawn: answer with the state.
    Ready,
    /// Open what was typed in the address bar.
    Navigate(String),
    Back,
    Forward,
    Reload,
    Stop,
    /// The page area moved or changed size.
    PageArea(Rect),
    /// Start Firefox (the refusal screen).
    OpenFirefox,
    /// The app frame's own calls (`app_ready`, `app_set_title`, ...).
    App(AppCall),
}

/// Words for a call the browser does not take.
pub const NOT_UNDERSTOOD: &str = "I didn't understand that request.";
/// Until Task 45c brings search and short addresses.
pub const FULL_ADDRESS: &str = "Type a full web address, starting with https://.";
/// Said to every page call while the sandbox check has failed.
pub const REFUSED: &str = "This computer can't run web pages safely.";
/// Why, under [`REFUSED`] (the chrome's refusal screen says the same).
pub const REFUSED_WHY: &str = "Plutos Browser opens a page only inside a safe space of its own, and it can't make one here. Firefox can still open the web.";
/// The refusal screen's button.
pub const OPEN_FIREFOX: &str = "Open Firefox";
/// Said to a page call while the start-up sandbox check runs.
pub const CHECKING: &str = "Plutos Browser is still checking that it can open pages safely.";
/// The refusal screen's button, when there is no Firefox (Task 45j's words).
pub const NO_FIREFOX: &str = crate::compat::MISSING;

/// Decodes one raw message from the chrome: `Ok((id, command))`, or the
/// reply that refuses it (counted as a bridge error).
pub fn command(raw: Option<&str>) -> Result<(u32, Command), Reply> {
    let Some(raw) = raw else {
        return Err(refused_with(0, NOT_UNDERSTOOD.into()));
    };
    let AppEnvelope { id, body, .. } =
        decode(AppId::Browser, raw).map_err(|e| refused_with(id_of(raw), e.words()))?;
    let cmd = match body {
        AppCall::BrowserReady => Command::Ready,
        AppCall::BrowserNavigate { input } => Command::Navigate(input),
        AppCall::BrowserBack => Command::Back,
        AppCall::BrowserForward => Command::Forward,
        AppCall::BrowserReload => Command::Reload,
        AppCall::BrowserStop => Command::Stop,
        AppCall::BrowserPageArea { rect } => Command::PageArea(rect),
        AppCall::BrowserOpenFirefox => Command::OpenFirefox,
        other => Command::App(other),
    };
    Ok((id, cmd))
}

/// One listener for the chrome's events.
type Listener = Rc<dyn Fn(&str, &Value)>;

/// The events the chrome is sent (`browser_state`, `browser_first_run`,
/// `browser_update`): to its view, and in test-hooks builds to the rig.
#[derive(Default)]
pub struct Chrome {
    listeners: RefCell<Vec<Listener>>,
}

impl Chrome {
    pub fn new() -> Rc<Chrome> {
        Rc::new(Chrome::default())
    }

    pub fn listen(&self, f: impl Fn(&str, &Value) + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    pub fn emit(&self, event: &str, data: Value) {
        let listeners: Vec<_> = self.listeners.borrow().clone();
        for l in listeners {
            l(event, &data);
        }
    }
}

/// Answers one call from the chrome.
pub fn handle(tabs: &Rc<PageTabs>, call: AppCall) -> Result<Value, String> {
    tabs.note_input();
    match call {
        AppCall::BrowserNavigate { input } => tabs.navigate(&input).map(|()| Value::Null),
        AppCall::BrowserTab { op } => {
            tab_op(tabs, op);
            Ok(Value::Null)
        }
        AppCall::BrowserSuggest { text } => {
            serde_json::to_value(tabs.suggest(&text)).map_err(|e| e.to_string())
        }
        AppCall::BrowserStart => serde_json::to_value(tabs.start_page()).map_err(|e| e.to_string()),
        AppCall::BrowserFirstRun { engine } => tabs.choose_engine(&engine).map(|()| Value::Null),
        AppCall::BrowserRestart => {
            restore::restart_when_pages_allow(tabs);
            Ok(Value::Null)
        }
        AppCall::BrowserResend { send } => {
            tabs.resend(send);
            Ok(Value::Null)
        }
        _ => Err("This app can't do that.".into()),
    }
}

fn tab_op(tabs: &Rc<PageTabs>, op: TabOp) {
    match op {
        TabOp::New => {
            let front = tabs.front();
            tabs.open_tab("", (front != TabId(0)).then_some(front), true);
        }
        TabOp::Close { id } => tabs.close(TabId(id)),
        TabOp::Switch { id } => tabs.switch(TabId(id)),
        TabOp::Move { id, to } => tabs.move_to(TabId(id), to as usize),
        TabOp::Reopen => {
            tabs.reopen();
        }
    }
}

/// Attaches the bridge to a chrome-context view (the chrome or the popover):
/// its calls go to the window. Page views never get one.
pub fn attach(b: &Rc<Browser>, web: &WebView) {
    let weak = Rc::downgrade(b);
    bridge_attach_raw(
        web,
        Rc::new(move |raw| {
            let weak = weak.clone();
            async move {
                match (raw, weak.upgrade()) {
                    (Some(raw), Some(b)) => message(&b, &raw).await,
                    (None, _) => refused_with(0, NOT_UNDERSTOOD.into()),
                    _ => Reply::err(0, GONE.to_owned()),
                }
            }
            .boxed_local()
        }),
    );
}

/// One message from a chrome page, answered.
pub async fn message(b: &Rc<Browser>, raw: &str) -> Reply {
    let (id, cmd) = match command(Some(raw)) {
        Ok(c) => c,
        Err(refused) => return refused,
    };
    match b.run(cmd).await {
        Ok(v) => Reply::ok(id, v),
        Err(message) => Reply::err(id, message),
    }
}

/// Task 45d's menu items (the menu itself, downloads and bookmarks open in
/// the popover over the page).
pub fn menu(b: &Rc<Browser>, item: MenuItem) -> Result<Value, String> {
    match item {
        MenuItem::Show => popover::show(b, Popover::Menu),
        MenuItem::Downloads => popover::show(b, Popover::Downloads),
        MenuItem::Bookmarks => popover::show(b, Popover::Bookmarks),
        MenuItem::About => popover::show(b, Popover::About),
        MenuItem::Close => popover::close(b),
        MenuItem::Find => {
            popover::close(b);
            find::open(b);
        }
        MenuItem::Print => {
            popover::close(b);
            print::print(b);
        }
        MenuItem::Reader => {
            popover::close(b);
            reader::toggle(b);
        }
        MenuItem::ZoomIn => set_zoom(b, zoom::step(front_zoom(b), 1)),
        MenuItem::ZoomOut => set_zoom(b, zoom::step(front_zoom(b), -1)),
        MenuItem::ZoomReset => set_zoom(b, 1.0),
        // The window's own (they need the application or a thread).
        MenuItem::NewPrivateWindow | MenuItem::OpenInFirefox => {
            return Err(NOT_UNDERSTOOD.to_owned());
        }
    }
    b.emit_state();
    Ok(Value::Null)
}

fn front_zoom(b: &Rc<Browser>) -> f64 {
    b.page().map_or(1.0, |p| p.zoom_level())
}

/// The front tab's zoom, kept for its site (never in a private window).
pub fn set_zoom(b: &Rc<Browser>, level: f64) {
    let level = zoom::clamp(level);
    let Some(page) = b.page() else { return };
    page.set_zoom_level(level);
    if let (Some(z), Some(o)) = (&b.zoom, b.committed_origin_of(&page))
        && let Err(e) = z.set(&o, level)
    {
        glib::g_warning!("pikko-browser", "zoom not kept: {e}");
    }
    b.emit_state();
}

/// Task 45d's bookmarks: the star, and the list's remove and open.
pub fn bookmark(b: &Rc<Browser>, op: BookmarkOp) -> Result<Value, String> {
    let Some(tabs) = b.tabs() else {
        return Err(CHECKING.into());
    };
    let Some(store) = tabs.bookmarks() else {
        return Err("Bookmarks can't be kept here.".into());
    };
    match op {
        BookmarkOp::Toggle => {
            let url = tabs.front_committed();
            if Origin::from_url(&url).is_none() {
                return Err("Only web pages can be bookmarked.".into());
            }
            match store.list().into_iter().find(|m| m.url == url) {
                Some(m) => store.remove(m.id).map_err(|e| e.to_string())?,
                None => {
                    let title = b
                        .page()
                        .and_then(|p| p.title())
                        .map(|t| t.to_string())
                        .unwrap_or_default();
                    let title = if title.trim().is_empty() {
                        url.clone()
                    } else {
                        title
                    };
                    store.add(&url, &title).map_err(|e| e.to_string())?;
                }
            }
        }
        BookmarkOp::Remove { id } => store.remove(BookmarkId(id)).map_err(|e| e.to_string())?,
        BookmarkOp::Open { id } => {
            let Some(m) = store.list().into_iter().find(|m| m.id.0 == id) else {
                return Err("That bookmark is gone.".into());
            };
            popover::close(b);
            b.downloads.approve(&m.url);
            tabs.open_in_front(&m.url)?;
        }
    }
    b.emit_state();
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chrome_calls_become_commands() {
        let (id, cmd) = command(Some(
            r#"{"id":4,"body":{"call":"browser_navigate","args":{"input":"https://example.com/"}}}"#,
        ))
        .unwrap();
        assert_eq!(id, 4);
        assert_eq!(cmd, Command::Navigate("https://example.com/".into()));
        let (_, cmd) = command(Some(
            r#"{"id":5,"body":{"call":"browser_page_area","args":{"rect":{"x":0,"y":52,"width":800,"height":500}}}}"#,
        ))
        .unwrap();
        assert_eq!(
            cmd,
            Command::PageArea(Rect {
                x: 0,
                y: 52,
                width: 800,
                height: 500
            })
        );
    }

    #[test]
    fn another_apps_call_is_refused_with_its_id() {
        let refused = command(Some(r#"{"id":9,"body":{"call":"notes_list"}}"#)).unwrap_err();
        assert_eq!(refused.id, 9);
        assert!(refused.err.is_some());
        assert!(command(None).is_err());
        assert!(command(Some("not json")).is_err());
    }
}
