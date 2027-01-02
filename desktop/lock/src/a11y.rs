//! What the lock page is told of the person's settings, as the shell tells
//! its pages: with Settings' "Reduce motion" on, or GNOME's animations off,
//! nothing on it moves and the planet is simply there. WebKit's own
//! `prefers-reduced-motion` didn't follow them in the rig: with animations off
//! the planet still rose. The text scale is WebKit's (the program's
//! `page_scale`), so the page's own stays 1. High contrast is GNOME's, as the
//! shell's surfaces have it.

use gio::prelude::*;
use pikko_bridge::Event;
use pikko_shell_core::a11y::{
    A11yPrefs, ANIMATIONS_KEY, HIGH_CONTRAST_KEY, REDUCED_MOTION_KEY, reduces_motion,
};

/// `schema`, when it is installed: GSettings ends the process over a schema
/// that is missing.
pub fn installed(schema: &str) -> Option<gio::Settings> {
    gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    Some(gio::Settings::new(schema))
}

/// The page's `a11y` event, from GNOME's accessibility settings (`a11y`,
/// `org.gnome.desktop.a11y.interface`) and its interface settings (`iface`,
/// `org.gnome.desktop.interface`). A schema or key that isn't there keeps
/// its default.
pub fn page_a11y(a11y: Option<&gio::Settings>, iface: Option<&gio::Settings>) -> Event {
    let has = |s: &gio::Settings, key: &str| s.settings_schema().is_some_and(|k| k.has_key(key));
    let mut p = A11yPrefs::default();
    if let Some(s) = a11y {
        if has(s, HIGH_CONTRAST_KEY) {
            p.high_contrast = s.boolean(HIGH_CONTRAST_KEY);
        }
        // GNOME 50's word, not yes or no.
        if has(s, REDUCED_MOTION_KEY) {
            p.reduced_motion = reduces_motion(&s.string(REDUCED_MOTION_KEY));
        }
    }
    if let Some(s) = iface
        && has(s, ANIMATIONS_KEY)
    {
        p.enable_animations = s.boolean(ANIMATIONS_KEY);
    }
    // The text scale is WebKit's here: the page's own stays 1.
    p.event()
}
