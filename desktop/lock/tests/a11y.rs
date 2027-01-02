//! What the lock page is told of GNOME's accessibility settings.

use gio::prelude::*;
use pikko_bridge::Event;
use pikko_lock::a11y::page_a11y;
use pikko_shell_core::a11y::{A11Y_SCHEMA, INTERFACE_SCHEMA};

/// An installed schema, its values kept in `backend`.
fn opened(backend: &gio::SettingsBackend, schema: &str) -> gio::Settings {
    let found = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup(schema, true))
        .unwrap_or_else(|| panic!("{schema} isn't installed here"));
    gio::Settings::new_full(&found, Some(backend), None)
}

/// (high contrast, reduce motion, text scale)
fn told(a11y: &gio::Settings, iface: &gio::Settings) -> (bool, bool, f32) {
    match page_a11y(Some(a11y), Some(iface)) {
        Event::A11y {
            high_contrast,
            reduce_motion,
            text_scale,
        } => (high_contrast, reduce_motion, text_scale.get()),
        other => panic!("not an a11y event: {other:?}"),
    }
}

#[test]
fn the_lock_follows_high_contrast() {
    let backend = gio::memory_settings_backend_new();
    let (a11y, iface) = (
        opened(&backend, A11Y_SCHEMA),
        opened(&backend, INTERFACE_SCHEMA),
    );
    assert_eq!(told(&a11y, &iface), (false, false, 1.0));
    a11y.set_boolean("high-contrast", true).unwrap();
    assert_eq!(told(&a11y, &iface), (true, false, 1.0));
}

/// GNOME 50's `reduced-motion` is a choice of words; so is less motion the
/// animations key turned off.
#[test]
fn the_lock_follows_less_motion() {
    let backend = gio::memory_settings_backend_new();
    let (a11y, iface) = (
        opened(&backend, A11Y_SCHEMA),
        opened(&backend, INTERFACE_SCHEMA),
    );
    assert!(
        a11y.settings_schema()
            .is_some_and(|s| s.has_key("reduced-motion")),
        "this GNOME has no reduced-motion key (it came in GNOME 50)"
    );
    a11y.set_string("reduced-motion", "reduce").unwrap();
    assert_eq!(told(&a11y, &iface), (false, true, 1.0));
    a11y.set_string("reduced-motion", "no-preference").unwrap();
    assert_eq!(told(&a11y, &iface), (false, false, 1.0));
    iface.set_boolean("enable-animations", false).unwrap();
    assert_eq!(told(&a11y, &iface), (false, true, 1.0));
    // With neither schema the page is told the plain settings.
    match page_a11y(None, None) {
        Event::A11y {
            high_contrast,
            reduce_motion,
            ..
        } => assert_eq!((high_contrast, reduce_motion), (false, false)),
        other => panic!("not an a11y event: {other:?}"),
    }
}
