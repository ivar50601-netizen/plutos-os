//! The conversation home: one web surface on the main display, below every
//! window and above the wallpaper.
//! It is the desktop: the jobs rail, the thread and the composer. It
//! replaces the dock and the desktop icons at session start.
//!
//! Two shapes. Full: anchored on every edge, reserving nothing, so windows
//! open over it. Panel: after a card opened an app, the conversation is a
//! column on the left (the Top layer, anchored top, bottom and left, with
//! its width reserved) so the app opens in the room that is left. The page
//! is `pikko://shell/home/`.

use gtk4::gdk;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use pikko_web_host::layer::{Edges, LayerSpec};

/// The layer-shell namespace of the home.
pub const NAMESPACE: &str = "pikko-home";

/// The width of the conversation while it is a side panel (CSS pixels).
pub const PANEL_WIDTH: i32 = 380;

/// The full home on `monitor`.
pub fn spec(monitor: &gdk::Monitor) -> LayerSpec {
    LayerSpec {
        layer: Layer::Bottom,
        anchors: Edges {
            top: true,
            bottom: true,
            left: true,
            right: true,
        },
        exclusive: 0,
        keyboard: KeyboardMode::OnDemand,
        monitor: Some(monitor.clone()),
        namespace: NAMESPACE,
    }
}

/// Changes `window` between the full home (`panel: false`) and the side
/// panel (`panel: true`), in place: the same page, the same thread.
pub fn set_panel(window: &gtk4::Window, panel: bool) {
    if panel {
        window.set_layer(Layer::Top);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, false);
        window.set_exclusive_zone(PANEL_WIDTH);
        window.set_default_size(PANEL_WIDTH, -1);
    } else {
        window.set_layer(Layer::Bottom);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_exclusive_zone(0);
        window.set_default_size(-1, -1);
    }
}

/// While the home holds the keyboard (`held`) it is the full home on the
/// Top layer, over the windows, so what has the keyboard is in sight and
/// a click lands on the home, never on a window that can't take the
/// keyboard; given back, it is its own shape again (`panel`).
/// Over a full-screen window (`over_full_screen`) it goes on the Overlay
/// layer and over the whole screen instead: labwc hides the Top layer of a
/// screen with a full-screen window in front, and the bars' room isn't
/// kept for them there (plutos-os issue 754).
pub fn hold(window: &gtk4::Window, held: bool, panel: bool, over_full_screen: bool) {
    if held {
        set_panel(window, false);
        cover(window, over_full_screen);
    } else {
        set_panel(window, panel);
    }
}

/// The layer and room of a surface held over the windows of a screen.
pub fn cover(window: &gtk4::Window, over_full_screen: bool) {
    if over_full_screen {
        window.set_layer(Layer::Overlay);
        window.set_exclusive_zone(-1);
    } else {
        window.set_layer(Layer::Top);
        window.set_exclusive_zone(0);
    }
}

/// Sends what `hold` or `cover` changed for the home going over a
/// full-screen window: it is mapped again, and a new map sends every
/// setting at once. With two screens the change otherwise never reached
/// labwc while the surface was hidden behind the full-screen window: no new
/// size, no keyboard, so the home stayed under the app though the shell
/// had it held (plutos-os issue 754). Most likely the hidden surface gets
/// no frames, and GTK sends its changes with the next one. The page and
/// its state stay.
pub fn send_over_full_screen(window: &gtk4::Window) {
    if window.is_mapped() {
        window.set_visible(false);
        window.set_visible(true);
    }
}
