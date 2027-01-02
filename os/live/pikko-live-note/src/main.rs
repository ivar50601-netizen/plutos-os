//! The Try-mode note (plan Task 19 Part B, R8): one line at the top centre of every screen
//! of the live session, on a layer-shell surface in the top layer: one window per monitor,
//! following screens as they are plugged in or out. It never takes the keyboard or the
//! pointer (empty input region), so nothing underneath is blocked. A live-only user unit
//! starts it; it reads nothing, writes nothing and uses no network.

use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow, Label, cairo, gdk, gio};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;

/// The exact words (plan R8). The rig test compares this text through AT-SPI.
const NOTE: &str = "Trying Plutos OS. Nothing on this computer is touched.";
/// Fixed layer namespace, so the compositor's rules and the rig can name the surface.
const NAMESPACE: &str = "pikko-live-note";

const CSS: &str = "\
window.pikko-live-note { background: transparent; }\
label.pikko-live-note { background: rgba(20, 24, 32, 0.92); color: #ffffff; \
 padding: 8px 18px; border-radius: 0 0 12px 12px; font-size: 14px; font-weight: 600; }";

fn main() -> gtk4::glib::ExitCode {
    let app = Application::builder()
        .application_id("org.pikkoos.LiveNote")
        .build();
    app.connect_activate(activate);
    app.run()
}

fn activate(app: &Application) {
    if !gtk4_layer_shell::is_supported() {
        // A plain window would sit in the middle of the screen and get in the way.
        eprintln!("pikko-live-note: the compositor has no layer shell; showing nothing");
        app.quit();
        return;
    }
    let Some(display) = gdk::Display::default() else {
        eprintln!("pikko-live-note: no display; showing nothing");
        app.quit();
        return;
    };
    let css = gtk4::CssProvider::new();
    css.load_from_string(CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    // One note per screen, in the order of the display's list of monitors. A screen plugged
    // in later gets its own; one unplugged loses its note. Kept alive with no screen at all,
    // so a screen plugged in after that still gets one.
    let hold = app.hold();
    let notes: Rc<RefCell<Vec<Option<ApplicationWindow>>>> = Rc::default();
    let follow = {
        let app = app.clone();
        move |monitors: &gio::ListModel, position: u32, removed: u32, added: u32| {
            let _keep_running = &hold;
            let gone = splice_notes(&mut notes.borrow_mut(), position, removed, added, |i| {
                monitors
                    .item(i)
                    .and_then(|m| m.downcast::<gdk::Monitor>().ok())
                    .map(|m| note_window(&app, &m))
            });
            for w in gone.into_iter().flatten() {
                w.destroy();
            }
        }
    };
    let monitors = display.monitors();
    follow(&monitors, 0, 0, monitors.n_items());
    monitors.connect_items_changed(move |m, position, removed, added| {
        follow(m, position, removed, added)
    });
}

/// Keeps one entry per monitor, in the list's order: replaces the `removed` entries at
/// `position` with `added` new ones made by `make` (given each new monitor's place in the
/// list) and returns the ones replaced, so their windows can be closed.
fn splice_notes<T>(
    notes: &mut Vec<T>,
    position: u32,
    removed: u32,
    added: u32,
    make: impl FnMut(u32) -> T,
) -> Vec<T> {
    let start = (position as usize).min(notes.len());
    let end = (start + removed as usize).min(notes.len());
    notes
        .splice(start..end, (position..position + added).map(make))
        .collect()
}

/// The note on one screen: top centre of that monitor, never taking keys or clicks.
fn note_window(app: &Application, monitor: &gdk::Monitor) -> ApplicationWindow {
    let label = Label::new(Some(NOTE));
    label.add_css_class("pikko-live-note");
    let window = ApplicationWindow::builder()
        .application(app)
        .title(NOTE)
        .decorated(false)
        .resizable(false)
        .child(&label)
        .build();
    window.add_css_class("pikko-live-note");
    window.init_layer_shell();
    window.set_namespace(Some(NAMESPACE));
    window.set_layer(Layer::Top);
    window.set_monitor(Some(monitor));
    // Anchored to the top edge only, so the compositor centres it across the screen.
    window.set_anchor(Edge::Top, true);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(0);
    // Clicks go to whatever is underneath; the note is only to be read.
    window.connect_realize(|w| {
        if let Some(surface) = w.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    });
    window.present();
    window
}

#[cfg(test)]
mod tests {
    use super::splice_notes;

    #[test]
    fn one_note_per_screen_at_start() {
        let mut notes = Vec::new();
        let gone = splice_notes(&mut notes, 0, 0, 2, |i| i);
        assert_eq!(notes, [0, 1]);
        assert!(gone.is_empty());
    }

    #[test]
    fn a_screen_plugged_in_gets_its_own_note() {
        let mut notes = vec!["a", "b"];
        let gone = splice_notes(&mut notes, 1, 0, 1, |_| "new");
        assert_eq!(notes, ["a", "new", "b"]);
        assert!(gone.is_empty());
    }

    #[test]
    fn a_screen_unplugged_loses_its_note_only() {
        let mut notes = vec!["a", "b", "c"];
        let gone = splice_notes(&mut notes, 1, 1, 0, |_| "new");
        assert_eq!(notes, ["a", "c"]);
        assert_eq!(gone, ["b"]);
    }

    #[test]
    fn a_changed_list_replaces_only_what_changed() {
        let mut notes = vec!["a", "b"];
        let gone = splice_notes(&mut notes, 0, 2, 1, |_| "x");
        assert_eq!(notes, ["x"]);
        assert_eq!(gone, ["a", "b"]);
    }

    #[test]
    fn a_change_past_the_end_never_panics() {
        let mut notes = vec!["a"];
        let gone = splice_notes(&mut notes, 3, 2, 0, |_| "x");
        assert_eq!(notes, ["a"]);
        assert!(gone.is_empty());
    }
}
