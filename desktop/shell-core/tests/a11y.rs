//! Task 31: the desktop's accessibility settings, as the shell reads them
//! and sends them to every surface, and the text scale as GTK and WebKit
//! take it.

use pikko_bridge::Event;
use pikko_shell_core::a11y::{
    A11Y_SCHEMA, A11yPrefs, ANIMATIONS_KEY, HIGH_CONTRAST_KEY, INTERFACE_SCHEMA, NO_PREFERENCE,
    REDUCE, REDUCED_MOTION_KEY, TEXT_SCALE_KEY, reduced_motion_word, reduces_motion,
    web_zoom_level, xft_dpi,
};

fn event(p: &A11yPrefs) -> (bool, bool, f32) {
    match p.event() {
        Event::A11y {
            high_contrast,
            reduce_motion,
            text_scale,
        } => (high_contrast, reduce_motion, text_scale.get()),
        other => panic!("not an a11y event: {other:?}"),
    }
}

#[test]
fn the_keys_are_gnomes() {
    assert_eq!(A11Y_SCHEMA, "org.gnome.desktop.a11y.interface");
    assert_eq!(HIGH_CONTRAST_KEY, "high-contrast");
    assert_eq!(REDUCED_MOTION_KEY, "reduced-motion");
    assert_eq!(INTERFACE_SCHEMA, "org.gnome.desktop.interface");
    assert_eq!(ANIMATIONS_KEY, "enable-animations");
    assert_eq!(TEXT_SCALE_KEY, "text-scaling-factor");
}

/// GNOME 50's `reduced-motion` is a choice of words (its
/// `GDesktopReducedMotion`), not yes or no: a bool written there is refused,
/// and one read from it is always no.
#[test]
fn reduced_motion_is_a_choice_of_words() {
    assert_eq!((REDUCE, NO_PREFERENCE), ("reduce", "no-preference"));
    assert!(reduces_motion("reduce"));
    assert!(!reduces_motion("no-preference"));
    assert!(!reduces_motion(""));
    assert!(!reduces_motion("true"));
    assert_eq!(reduced_motion_word(true), "reduce");
    assert_eq!(reduced_motion_word(false), "no-preference");
    for on in [true, false] {
        assert_eq!(reduces_motion(reduced_motion_word(on)), on);
    }
}

#[test]
fn defaults_are_plain() {
    let p = A11yPrefs::default();
    assert_eq!(event(&p), (false, false, 1.0));
}

#[test]
fn settings_become_the_event() {
    let p = A11yPrefs {
        high_contrast: true,
        ..A11yPrefs::default()
    };
    assert_eq!(event(&p), (true, false, 1.0));
    // Animations off is reduced motion; so is GNOME's newer reduced-motion.
    let p = A11yPrefs {
        enable_animations: false,
        ..A11yPrefs::default()
    };
    assert_eq!(event(&p), (false, true, 1.0));
    let p = A11yPrefs {
        reduced_motion: true,
        ..A11yPrefs::default()
    };
    assert_eq!(event(&p), (false, true, 1.0));
    let p = A11yPrefs {
        text_scaling_factor: 1.25,
        ..A11yPrefs::default()
    };
    assert_eq!(event(&p), (false, false, 1.25));
}

#[test]
fn the_text_scale_is_clamped_and_never_nan() {
    for (given, want) in [(0.1, 0.5), (9.0, 3.0), (f64::NAN, 1.0), (1.5, 1.5)] {
        let p = A11yPrefs {
            text_scaling_factor: given,
            ..A11yPrefs::default()
        };
        assert_eq!(event(&p).2, want, "{given}");
    }
}

#[test]
fn gtk_gets_the_scale_as_its_font_dpi() {
    // GTK's gtk-xft-dpi is 1024 × dots per inch; 96 dpi is a scale of 1.
    assert_eq!(xft_dpi(1.0), 98_304);
    assert_eq!(xft_dpi(1.25), 122_880);
    assert_eq!(xft_dpi(2.0), 196_608);
    assert_eq!(xft_dpi(f64::NAN), 98_304);
    assert_eq!(xft_dpi(10.0), xft_dpi(3.0));
    assert_eq!(xft_dpi(0.0), xft_dpi(0.5));
}

#[test]
fn web_pages_scale_their_own_text_so_webkits_zoom_is_undone() {
    // WebKitGTK zooms each page by GTK's font DPI over 96; the page scales
    // its text itself (from the a11y event), so the view's zoom level is
    // the inverse and the page is drawn at 1:1, never scaled twice.
    assert_eq!(web_zoom_level(98_304), 1.0);
    assert_eq!(web_zoom_level(xft_dpi(1.5)), 1.0 / 1.5);
    assert_eq!(web_zoom_level(xft_dpi(2.0)), 0.5);
    // A DPI GTK doesn't have (unset is -1) never makes a NaN or a zero zoom.
    assert_eq!(web_zoom_level(-1), 1.0);
    assert_eq!(web_zoom_level(0), 1.0);
    for dpi in [1, 4_000, 1_000_000_000] {
        let z = web_zoom_level(dpi);
        assert!(z.is_finite() && z > 0.0, "{dpi}: {z}");
        assert!((1.0 / 3.0..=2.0).contains(&z), "{dpi}: {z}");
    }
}
