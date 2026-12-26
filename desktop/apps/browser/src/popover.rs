//! Menus over the page (Task 45d): the browser menu, the downloads list and
//! the bookmarks open in a small view of their own, a chrome page
//! (`pikko://app/browser/popover/`) in the chrome's context, laid over the
//! page area. Nothing is ever drawn into the page: a page can't see, restyle
//! or click a menu, and our menu never needs a script in the page's world.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use pikko_app_bridge::Popover;
use pikko_web_host::scheme;
use webkit6::WebView;
use webkit6::prelude::*;

use crate::bridge;
use crate::window::Browser;

const WIDTH: i32 = 340;
const HEIGHT: i32 = 460;

/// The popover's view, made the first time a menu opens.
#[derive(Default)]
pub struct PopoverView {
    view: RefCell<Option<WebView>>,
}

impl PopoverView {
    pub fn view(&self) -> Option<WebView> {
        self.view.borrow().clone()
    }
}

/// The folder the popover's view may load.
pub fn prefix() -> String {
    format!("{}popover/", scheme::app_prefix("browser"))
}

/// Opens `kind` over the page (or switches the open one to it).
pub fn show(b: &Rc<Browser>, kind: Popover) {
    let view = match b.popover.view() {
        Some(v) => v,
        None => {
            // The chrome's context, like the chrome itself: never a page's.
            let v = b.chrome_views.borrow_mut().create_in(prefix());
            // Outside the card's round corners the page shows through.
            v.set_background_color(&gtk4::gdk::RGBA::TRANSPARENT);
            v.set_size_request(WIDTH, HEIGHT);
            v.set_halign(gtk4::Align::End);
            v.set_valign(gtk4::Align::Start);
            v.set_margin_end(8);
            v.set_margin_top(4);
            bridge::attach(b, &v);
            // Kept over the page area's top end by the page area itself,
            // and above the page view whichever tab is in front.
            b.area.set_popover(&v);
            v.load_uri(&format!("{}index.html", prefix()));
            *b.popover.view.borrow_mut() = Some(v.clone());
            v
        }
    };
    b.popover_kind.set(Some(kind));
    view.set_visible(true);
    view.grab_focus();
    b.emit_state();
}

/// Closes whatever is open over the page.
pub fn close(b: &Rc<Browser>) {
    if b.popover_kind.take().is_some() {
        if let Some(v) = b.popover.view() {
            v.set_visible(false);
        }
        // A new tab has nothing in its page to hold the keyboard.
        match b.page().filter(|_| !b.is_blank()) {
            Some(page) => page.grab_focus(),
            None => b.chrome.grab_focus(),
        };
        b.emit_state();
    }
}
