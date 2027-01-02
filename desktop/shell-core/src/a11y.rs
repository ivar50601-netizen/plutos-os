//! The desktop's accessibility settings (Task 31, design 9.2.16), as the
//! shell reads them from GNOME's keys and sends them to every surface
//! (`Event::A11y`), and the text scale as GTK and WebKit take it.
//!
//! - **High contrast:** `org.gnome.desktop.a11y.interface high-contrast`.
//! - **Reduced motion:** `org.gnome.desktop.interface enable-animations`
//!   off, or GNOME's newer `org.gnome.desktop.a11y.interface
//!   reduced-motion` set to `'reduce'` (where the schema has it: GNOME 50
//!   on). That key is a choice of words, `'no-preference'` or `'reduce'`,
//!   not yes or no ([`reduces_motion`], [`reduced_motion_word`]).
//! - **Text scale:** `org.gnome.desktop.interface text-scaling-factor`,
//!   clamped to 0.5–3.0 ([`TextScale`]). Native GTK surfaces get it as
//!   GTK's font DPI ([`xft_dpi`]); web pages scale their own text from the
//!   event (the root font size), so WebKit's own zoom by that DPI is undone
//!   ([`web_zoom_level`]) and the text is scaled once.

use pikko_bridge::{Event, TextScale};

pub const A11Y_SCHEMA: &str = "org.gnome.desktop.a11y.interface";
pub const HIGH_CONTRAST_KEY: &str = "high-contrast";
pub const REDUCED_MOTION_KEY: &str = "reduced-motion";
/// `reduced-motion`'s word for less motion.
pub const REDUCE: &str = "reduce";
/// `reduced-motion`'s word for the usual motion (its default).
pub const NO_PREFERENCE: &str = "no-preference";
pub const INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";
pub const ANIMATIONS_KEY: &str = "enable-animations";
pub const TEXT_SCALE_KEY: &str = "text-scaling-factor";

/// GTK's `gtk-xft-dpi` at a text scale of 1: 96 dpi, in 1/1024 dots.
pub const BASE_XFT_DPI: i32 = 96 * 1024;

/// The settings as read (a key that isn't there keeps its default).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct A11yPrefs {
    pub high_contrast: bool,
    pub enable_animations: bool,
    pub reduced_motion: bool,
    pub text_scaling_factor: f64,
}

impl Default for A11yPrefs {
    fn default() -> Self {
        A11yPrefs {
            high_contrast: false,
            enable_animations: true,
            reduced_motion: false,
            text_scaling_factor: 1.0,
        }
    }
}

impl A11yPrefs {
    /// The text scale, clamped (never NaN).
    pub fn text_scale(&self) -> TextScale {
        TextScale::new(self.text_scaling_factor)
    }

    /// What every surface is sent.
    pub fn event(&self) -> Event {
        Event::A11y {
            high_contrast: self.high_contrast,
            reduce_motion: !self.enable_animations || self.reduced_motion,
            text_scale: self.text_scale(),
        }
    }
}

/// Whether `reduced-motion`'s word asks for less motion. Any word but
/// [`REDUCE`] (one a later GNOME may add too) leaves the motion as it is.
pub fn reduces_motion(word: &str) -> bool {
    word == REDUCE
}

/// The word `reduced-motion` stores for Reduce motion on or off.
pub fn reduced_motion_word(on: bool) -> &'static str {
    if on { REDUCE } else { NO_PREFERENCE }
}

/// GTK's font DPI for a text scale (clamped like [`TextScale`]).
pub fn xft_dpi(scale: f64) -> i32 {
    let s = f64::from(TextScale::new(scale).get());
    (f64::from(BASE_XFT_DPI) * s).round() as i32
}

/// The zoom level that undoes WebKitGTK's own zoom by GTK's font DPI
/// (`xft_dpi` / 96 dpi): its inverse, so a page is drawn 1:1. A DPI GTK
/// doesn't have (unset: -1) or one outside the text scale's range is
/// taken as the nearest scale there is, never NaN or zero.
pub fn web_zoom_level(xft_dpi: i32) -> f64 {
    if xft_dpi <= 0 {
        return 1.0;
    }
    let scale = f64::from(xft_dpi) / f64::from(BASE_XFT_DPI);
    1.0 / f64::from(TextScale::new(scale).get())
}
