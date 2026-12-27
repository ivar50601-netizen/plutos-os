//! What lies under the page: the film's picture on black, and the subtitle over it.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use gtk4::{gdk, glib, pango};

const STYLES: &str = "
.film { background: #000000; }
.film-line {
  background: rgba(0, 0, 0, 0.8);
  color: #FFFFFF;
  border-radius: 8px;
  padding: 4px 12px;
  font-family: Inter, sans-serif;
  font-weight: 500;
}
overlay > .stopped {
  background: #FFFFFF;
  color: #12151C;
  border-radius: 12px;
  padding: 24px;
}
";

/// A subtitle's size, and how far it is from the picture's edge, as parts of the window's height.
const TEXT: f64 = 0.05;
const EDGE: f64 = 0.04;
const TEXT_PX: (f64, f64) = (18.0, 72.0);
/// GTK counts 1024ths of a dot in an inch, of which a screen has 96.
const USUAL_DPI: f64 = 96.0 * 1024.0;

pub struct Stage {
    root: gtk4::Overlay,
    picture: gtk4::Picture,
    line: gtk4::Label,
    /// How much of the height the page's controls take at the foot, in percent.
    covered: Cell<u8>,
}

impl Stage {
    pub fn new() -> Rc<Stage> {
        if let Some(display) = gdk::Display::default() {
            let css = gtk4::CssProvider::new();
            css.load_from_string(STYLES);
            let priority = gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION;
            gtk4::style_context_add_provider_for_display(&display, &css, priority);
        }
        let floor = gtk4::DrawingArea::new();
        let picture = gtk4::Picture::new();
        picture.set_content_fit(gtk4::ContentFit::Contain);
        picture.set_alternative_text(Some("The video"));
        let line = gtk4::Label::new(None);
        line.add_css_class("film-line");
        line.set_halign(gtk4::Align::Center);
        line.set_valign(gtk4::Align::End);
        line.set_justify(gtk4::Justification::Center);
        line.set_wrap(true);
        line.set_visible(false);
        let root = gtk4::Overlay::new();
        root.add_css_class("film");
        root.set_visible(false);
        root.set_child(Some(&floor));
        root.add_overlay(&picture);
        root.add_overlay(&line);
        let stage = Rc::new(Stage {
            root,
            picture,
            line,
            covered: Cell::new(0),
        });
        let weak = Rc::downgrade(&stage);
        floor.connect_resize(move |_, _, _| fit_soon(&weak));
        stage
    }

    pub fn widget(&self) -> gtk4::Widget {
        self.root.clone().upcast()
    }

    pub fn show(self: &Rc<Self>, picture: Option<&gdk::Paintable>) {
        if let Some(p) = picture {
            let weak = Rc::downgrade(self);
            p.connect_invalidate_size(move |_| fit_soon(&weak));
        }
        self.picture.set_paintable(picture);
        self.root.set_visible(picture.is_some());
    }

    pub fn say(&self, line: &str) {
        if self.line.text() != line {
            self.line.set_text(line);
            self.line.set_visible(!line.is_empty());
        }
    }

    pub fn cover(&self, percent: u8) {
        if self.covered.replace(percent) != percent {
            self.fit();
        }
    }

    fn fit(&self) {
        let (width, height) = (f64::from(self.root.width()), f64::from(self.root.height()));
        let larger = gtk4::Settings::default()
            .map(|s| f64::from(s.gtk_xft_dpi()) / USUAL_DPI)
            .filter(|scale| *scale > 1.0)
            .unwrap_or(1.0);
        let px = (height * TEXT).clamp(TEXT_PX.0, TEXT_PX.1) * larger;
        let text = pango::AttrList::new();
        text.insert(pango::AttrSize::new_size_absolute(
            (px * f64::from(pango::SCALE)) as i32,
        ));
        self.line.set_attributes(Some(&text));
        let shape = self.picture.paintable().map(|p| p.intrinsic_aspect_ratio());
        let black = shape
            .filter(|s| *s > 0.0)
            .map_or(0.0, |s| (height - width / s) / 2.0);
        let foot = black.max(height * f64::from(self.covered.get()) / 100.0);
        self.line.set_margin_bottom((foot + height * EDGE) as i32);
        let side = (width * EDGE) as i32;
        self.line.set_margin_start(side);
        self.line.set_margin_end(side);
    }
}

/// Not while GTK is still handing out sizes.
fn fit_soon(stage: &Weak<Stage>) {
    let stage = stage.clone();
    glib::idle_add_local_once(move || {
        if let Some(stage) = stage.upgrade() {
            stage.fit();
        }
    });
}
