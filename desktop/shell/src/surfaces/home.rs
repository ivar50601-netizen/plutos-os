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
