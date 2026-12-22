//! What rings and what was missed: one card at
//! the top of the main screen, over everything (the overlay layer), full-screen windows too. It
//! exists only while there is something to show (`host::ring`), takes clicks on the card alone, and
//! has the keyboard only after Super+P.

use gtk4::gdk;
use gtk4_layer_shell::{KeyboardMode, Layer};
use pikko_web_host::layer::{Edges, LayerSpec};

/// The layer-shell namespace of the card.
pub const NAMESPACE: &str = "pikko-ringing";

/// The bar, at most 600 px wide, with room for its shadow, and a height until the page asks for
/// what it needs.
pub const SIZE: (i32, i32) = (720, 220);

/// In the middle of `monitor`'s top edge. It leaves the menu bar's room out of account: the page
/// puts the card below the bar, and its shadow isn't cut off there.
pub fn spec(monitor: &gdk::Monitor) -> LayerSpec {
    LayerSpec {
        layer: Layer::Overlay,
        anchors: Edges {
            top: true,
            ..Edges::NONE
        },
        exclusive: -1,
        keyboard: KeyboardMode::None,
        monitor: Some(monitor.clone()),
        namespace: NAMESPACE,
    }
}
