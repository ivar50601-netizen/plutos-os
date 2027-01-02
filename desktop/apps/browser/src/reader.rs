//! Reader view (Task 45d), with Mozilla's Readability (Apache-2.0, vendored
//! in `data/readability/`, never fetched).
//!
//! - Readability runs in the script world `plutos-reader`, never in the
//!   page's own: the page's scripts can't see it, call it or change it, and
//!   it reads a copy of the document.
//! - The article loads into the same tab's view with `load_alternate_html`
//!   (the tab keeps its address and context), never into a `pikko://` view.
//! - Scripts are off for that load (`enable-javascript-markup`, and the
//!   article's own Content-Security-Policy says `script-src 'none'`), and
//!   back on with the tab's next navigation.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::glib;
use serde::Deserialize;
use webkit6::LoadEvent;
use webkit6::prelude::*;

use crate::window::Browser;

/// The script world Readability runs in.
pub const WORLD: &str = "plutos-reader";

const READABILITY: &str = include_str!("../data/readability/Readability.js");

/// Runs after Readability.js in the same world; its value is the script's.
const PARSE: &str = r#"
(() => {
  const article = new Readability(document.cloneNode(true)).parse();
  if (!article || !article.content) return null;
  return JSON.stringify({
    title: article.title || "",
    byline: article.byline || "",
    content: article.content,
    lang: article.lang || "",
    dir: article.dir || "",
  });
})()
"#;

/// The article Readability found.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Article {
    pub title: String,
    pub byline: String,
    pub content: String,
    pub lang: String,
    pub dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Off,
    /// The article was handed to the view; its load hasn't started.
    Requested,
    /// The article's load started.
    Loading,
    /// The tab shows the article.
    Showing,
}

/// Reader view's state, for the one tab it was asked in (with tabs, each
/// tab's load events come here, and only that tab's count).
#[derive(Default)]
pub struct Reader {
    mode: Cell<Mode>,
    /// The address the article came from (the way back).
    from: std::cell::RefCell<Option<String>>,
    /// The tab's view the article is in.
    view: std::cell::RefCell<Option<webkit6::WebView>>,
}

impl Reader {
    /// The article shows in `front` (the front tab's view).
    pub fn showing_in(&self, front: Option<&webkit6::WebView>) -> bool {
        self.mode.get() == Mode::Showing && front.is_some() && self.view.borrow().as_ref() == front
    }
}

/// The reader script: Readability, then the call that reads the page.
pub fn script() -> String {
    format!("{READABILITY}\n;{PARSE}")
}

/// Reads the front tab's article in the reader world.
pub async fn parse(view: &webkit6::WebView) -> Result<Article, String> {
    let value = view
        .evaluate_javascript_future(
            &script(),
            Some(WORLD),
            Some("plutos-reader:///readability.js"),
        )
        .await
        .map_err(|e| e.to_string())?;
    if !value.is_string() {
        return Err("This page has no article to show.".into());
    }
    serde_json::from_str(value.to_str().as_str()).map_err(|e| e.to_string())
}

/// Text for HTML.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The reader page. No script can run in it: scripts are off for this load,
/// and its policy allows none (images and media from the article's site
/// still show).
/// It is white, and dark in a private window, like the window around it.
pub fn article_html(a: &Article, private: bool) -> String {
    let look = if private {
        "body{color:#F2F4F8;background:#12151C}.byline{color:#9AA3B2}a{color:#8FB0FF}"
    } else {
        "body{color:#12151C;background:#FFFFFF}.byline{color:#666D7C}a{color:#1F4FC4}"
    };
    let dir = if a.dir == "rtl" { "rtl" } else { "ltr" };
    let lang: String = a
        .lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(35)
        .collect();
    let byline = if a.byline.trim().is_empty() {
        String::new()
    } else {
        format!("<p class=\"byline\">{}</p>", escape(a.byline.trim()))
    };
    format!(
        "<!doctype html>\n<html lang=\"{lang}\" dir=\"{dir}\"><head><meta charset=\"utf-8\">\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'none'; \
img-src https: http: data:; media-src https: http:; style-src 'unsafe-inline'; font-src 'none'\">\
<meta name=\"viewport\" content=\"width=device-width\">\
<title>{title}</title><style>\
body{{max-width:42rem;margin:2rem auto;padding:0 1.25rem;font:1.15rem/1.65 serif}}\
h1{{font:600 1.9rem/1.25 sans-serif}}.byline{{font-family:sans-serif}}\
img,video,figure{{max-width:100%;height:auto}}pre{{overflow:auto}}\
{look}\
</style></head><body><article><h1>{title}</h1>{byline}{content}</article></body></html>",
        title = escape(&a.title),
        content = a.content,
    )
}

/// The menu's "Reader view": shows the article, or goes back to the page.
pub fn toggle(b: &Rc<Browser>) {
    let Some(front) = b.page() else { return };
    if b.reader.showing_in(Some(&front)) {
        let back = b.reader.from.borrow().clone();
        if let Some(uri) = back {
            front.load_uri(&uri);
        }
        return;
    }
    let b = b.clone();
    glib::MainContext::default().spawn_local(async move {
        let view = front;
        let Some(uri) = view.uri().map(|u| u.to_string()) else {
            return;
        };
        match parse(&view).await {
            Ok(article) => show(&b, &view, &uri, &article),
            Err(e) => glib::g_debug!("pikko-browser", "no reader view: {e}"),
        }
    });
}

/// Loads `article` into the tab, with scripts off for that load.
pub fn show(b: &Rc<Browser>, view: &webkit6::WebView, uri: &str, article: &Article) {
    // The page may have moved on while Readability read it, or another tab
    // come to the front.
    if view.uri().as_deref() != Some(uri) || b.page().as_ref() != Some(view) {
        return;
    }
    // Another tab's article goes back to its page first.
    let other = b.reader.view.borrow_mut().replace(view.clone());
    if let Some(other) = other.filter(|o| o != view)
        && let Some(s) = WebViewExt::settings(&other)
    {
        s.set_enable_javascript_markup(true);
    }
    if let Some(s) = WebViewExt::settings(view) {
        s.set_enable_javascript_markup(false);
    }
    b.reader.mode.set(Mode::Requested);
    *b.reader.from.borrow_mut() = Some(uri.to_owned());
    let private = b.tabs().is_some_and(|t| t.is_private());
    view.load_alternate_html(&article_html(article, private), uri, Some(uri));
    b.emit_state();
}

/// Called for each of the tab's load events: the reader load becomes
/// "showing"; the next navigation after it turns scripts back on.
pub fn load_changed(b: &Rc<Browser>, view: &webkit6::WebView, event: LoadEvent) {
    if b.reader.view.borrow().as_ref() != Some(view) {
        return;
    }
    match (b.reader.mode.get(), event) {
        (Mode::Requested, LoadEvent::Started) => b.reader.mode.set(Mode::Loading),
        (Mode::Requested | Mode::Loading, LoadEvent::Committed) => b.reader.mode.set(Mode::Showing),
        // Any other navigation (or one that cut the article's load short).
        (Mode::Loading | Mode::Showing, LoadEvent::Started) => {
            if let Some(s) = WebViewExt::settings(view) {
                s.set_enable_javascript_markup(true);
            }
            b.reader.mode.set(Mode::Off);
            b.reader.view.borrow_mut().take();
        }
        _ => {}
    }
}
