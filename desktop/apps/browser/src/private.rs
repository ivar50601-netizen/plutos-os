//! Private windows (Task 45e, design section 3.5): "Nothing is stored, and
//! the assistant can never see them."
//!
//! - Their pages have a web context and a throwaway network session of
//!   their own ([`crate::views::PageViews::private`]), one per window: nothing reaches
//!   the disk, and nothing is shared with any other window, private or not.
//!   Closing the window ends its session, cookies and all.
//! - History, the session file, the downloads list, bookmark suggestions and
//!   saved passwords stay off ([`crate::views::PageViews::is_private`]).
//! - The toplevel's Wayland app id is [`PRIVATE_APP_ID`], set before the
//!   window is mapped. That id is on the built-in never-show list, so the
//!   helper hides the window whole, in any language, and a click into it is
//!   refused. The browser runs in one process, so the compositor can't give
//!   the window rights of its own; the app id is what tells it apart.
//! - No PAP source and no ring (`WaylandCarrier`) is ever made for it
//!   (Task 45g checks that).
//! - Its title is always [`PRIVATE_TITLE`], never the page's: a page title
//!   never leaves the process, not even to the compositor's window list.
//!   The title is locked ([`lock_title`]): anything that changes it is
//!   undone at once. The title is load-bearing too. All the browser's windows are one app on
//!   the accessibility bus, and the helper checks each accessibility window
//!   it walks under that app by its title, not its app id: with an ordinary
//!   window open, the private one stays unread because its title holds the
//!   never-show title word "Private". Until the helper matches
//!   accessibility windows to compositor windows by app id (a ticket that
//!   must land before Tasks 45b and 45i merge), the title must never be
//!   translated and never follow the page.
//! - It is dark, with "Private" above the page. Task 45b's chrome takes the
//!   bar's place and shows the same (`pikko://app/browser/?private=1`).

use gtk4::gdk;
use gtk4::prelude::*;

/// The private window's toplevel app id (on `NeverShow::default`).
pub const PRIVATE_APP_ID: &str = "org.pikkoos.Browser.Private";
/// A private window's title, whatever page it shows. It must keep the
/// never-show title word "Private" (see the module's notes), so it is
/// never translated: no gettext call may ever wrap it.
pub const PRIVATE_TITLE: &str = "Private window";
/// The words above a private window's page.
pub const PRIVATE_LABEL: &str = "Private";

/// The windows' own colours, behind the chrome and in the plain refusal: an
/// ordinary window is white and a private one dark, whatever the system's
/// theme (the chrome's are `ui/src/apps/browser/browser.css`).
const CSS: &str = "
window.pikko-browser {
  background-color: #FFFFFF;
  color: #12151C;
}
window.pikko-private, window.pikko-private .pikko-private-bar {
  background-color: #12151C;
  color: #F2F4F8;
}
window.pikko-private .pikko-private-bar {
  padding: 6px 12px;
  font-weight: 600;
}
";

/// Opens a new private window in `app`, showing `url` (an http or https
/// address; an empty tab when `None`) once the tracker list is on. It is a
/// whole browser window (Task 45b's chrome, 45c's tabs, 45d's tools) on
/// [`crate::views::PageViews::private`], marked private ([`mark`]).
pub fn open_private_window_at(
    app: &gtk4::Application,
    url: Option<&str>,
) -> gtk4::ApplicationWindow {
    let url = url.filter(|u| is_web_address(u));
    crate::window::open_window(app, true, url)
}

/// Makes `window` an ordinary one: white.
pub fn light(window: &gtk4::ApplicationWindow) {
    window.add_css_class("pikko-browser");
    style_once(window);
}

/// Makes `window` a private window before it is shown: the dark style, the
/// locked title, and the app id [`PRIVATE_APP_ID`] on its Wayland toplevel.
pub fn mark(window: &gtk4::ApplicationWindow) {
    window.set_title(Some(PRIVATE_TITLE));
    window.add_css_class("pikko-private");
    style_once(window);
    lock_title(window);
    // The app id goes on the toplevel before the compositor maps it. GDK
    // makes the Wayland toplevel when the window is presented, with the
    // application's id, and keeps no id given earlier (realize is too
    // soon). The widget's map handler runs right after that, before the
    // first frame is drawn and committed, so the compositor lists the
    // window under the private id from the start (t_browser_private.sh
    // checks every window update). It runs again whenever the window is
    // shown again, on its new toplevel.
    window.connect_map(|w| {
        let toplevel = w
            .surface()
            .and_then(|s| s.downcast::<gdk4_wayland::WaylandToplevel>().ok());
        match toplevel {
            Some(t) => t.set_application_id(PRIVATE_APP_ID),
            // Plutos is Wayland only; elsewhere the window can't be hidden
            // by its id, so it shows no page (see `on_wayland`).
            None => eprintln!("pikko-browser: a private window needs a Wayland session"),
        }
    });
}

/// Whether the display is Wayland: a private window shows pages only there,
/// where the helper can hide it by its app id.
pub fn on_wayland() -> bool {
    gdk::Display::default().is_some_and(|d| d.is::<gdk4_wayland::WaylandDisplay>())
}

/// Keeps `window`'s title [`PRIVATE_TITLE`]: a change is undone in the same
/// call, before the main loop can answer an accessibility read. (GTK sends
/// the changed title to the compositor before it says the title changed,
/// so the window list may see it for a moment; the chrome must still never
/// set it.)
pub fn lock_title(window: &gtk4::ApplicationWindow) {
    window.connect_title_notify(|w| {
        if w.title().as_deref() != Some(PRIVATE_TITLE) {
            w.set_title(Some(PRIVATE_TITLE));
        }
    });
}

/// Task 45e's interface: a new private window with an empty page. The menu
/// item (`MenuItem::NewPrivateWindow`) and the `app.new-private-window`
/// action open it.
pub fn open_private_window(app: &gtk4::Application) -> gtk4::ApplicationWindow {
    open_private_window_at(app, None)
}

/// Only http and https addresses are opened from outside the window.
pub fn is_web_address(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn style_once(window: &gtk4::ApplicationWindow) {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(CSS);
    gtk4::style_context_add_provider_for_display(
        &WidgetExt::display(window),
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_title_holds_the_never_show_word() {
        // `NeverShow::default().title_words` in pikko-agent.
        assert!(PRIVATE_TITLE.contains("Private"));
        assert_eq!(PRIVATE_APP_ID, "org.pikkoos.Browser.Private");
    }

    #[test]
    fn only_web_addresses_open() {
        assert!(is_web_address("https://example.com/"));
        assert!(is_web_address("HTTP://example.com/"));
        assert!(!is_web_address("file:///etc/passwd"));
        assert!(!is_web_address("javascript:alert(1)"));
        assert!(!is_web_address("http:"));
    }
}
