//! The system's high contrast, for every app window: the window has the CSS
//! class `hc` while it is on (a window's own top follows it), and the page is
//! told, which WebKit doesn't do (it never matches `prefers-contrast`):
//! `{"event": "contrast", "data": {"high": true}}`, once the page says it is
//! ready (`app_ready`, just before the answer: a page listens from its start)
//! and on every change. Office's page hands a change on to its tabs' editors.

use gtk4::gio;
use gtk4::prelude::*;
use pikko_shell_core::a11y::{A11Y_SCHEMA, HIGH_CONTRAST_KEY};
use serde_json::json;

use crate::window::WindowHandle;

/// What a page hears of the system's high contrast.
fn contrast_event(high: bool) -> String {
    json!({"event": "contrast", "data": {"high": high}}).to_string()
}

/// Marks `window` while the system asks for high contrast, and tells `page`
/// when that changes. The settings it returns must be kept: they carry the
/// signal.
pub fn follow(window: &gtk4::ApplicationWindow, page: WindowHandle) -> Option<gio::Settings> {
    // Looked up first: GSettings ends the process over a schema that is missing.
    gio::SettingsSchemaSource::default()?.lookup(A11Y_SCHEMA, true)?;
    let settings = gio::Settings::new(A11Y_SCHEMA);
    let weak = window.downgrade();
    let mark = move |high: bool| {
        let Some(w) = weak.upgrade() else { return };
        if high {
            w.add_css_class("hc");
        } else {
            w.remove_css_class("hc");
        }
    };
    let marks = mark.clone();
    // Heard before the key is first read: GSettings needn't tell of a change
    // to a key that was read before anyone listened.
    settings.connect_changed(Some(HIGH_CONTRAST_KEY), move |s, _| {
        let high = s.boolean(HIGH_CONTRAST_KEY);
        marks(high);
        page.emit(&contrast_event(high));
    });
    mark(settings.boolean(HIGH_CONTRAST_KEY));
    Some(settings)
}

/// Tells `page` whether the system asks for high contrast. For when it says
/// it is ready: it hears nothing before.
pub fn tell(settings: Option<&gio::Settings>, page: &WindowHandle) {
    let high = settings.is_some_and(|s| s.boolean(HIGH_CONTRAST_KEY));
    page.emit(&contrast_event(high));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_page_hears() {
        let heard = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();
        assert_eq!(
            heard(contrast_event(true)),
            json!({"event": "contrast", "data": {"high": true}})
        );
        assert_eq!(heard(contrast_event(false))["data"]["high"], false);
    }
}
