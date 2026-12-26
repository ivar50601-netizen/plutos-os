//! The page area: the front tab's view, placed over the chrome at the
//! rectangle the chrome reports (its page area), clamped into the window
//! every time the window is laid out. The chrome only says where; it never
//! reaches the page.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;
use pikko_bridge::Rect;
use pikko_web_host::slots::clamp;

#[derive(Default)]
struct Inner {
    view: Option<gtk4::Widget>,
    /// What the chrome asked for (before clamping); `None` until it says.
    want: Option<Rect>,
    /// The chrome-context view for menus (Task 45d): at the page area's top
    /// end, always above the page.
    popover: Option<gtk4::Widget>,
}

/// The popover's place inside the page area (its own size, at most the
/// area's, at the top end with a small margin).
fn popover_rect(area: Rect, w: i32, h: i32) -> Rect {
    let margin = 8;
    let width = w.clamp(1, (area.width as i32 - 2 * margin).max(1));
    let height = h.clamp(1, (area.height as i32 - margin).max(1));
    Rect {
        x: area.x + area.width as i32 - width - margin,
        y: area.y + margin / 2,
        width: width as u32,
        height: height as u32,
    }
}

/// The one page shown over one overlay. Cheap to clone.
#[derive(Clone)]
pub struct PageArea {
    overlay: gtk4::Overlay,
    inner: Rc<RefCell<Inner>>,
}

impl PageArea {
    /// Takes over placing the overlay's overlay children (the chrome is the
    /// overlay's main child).
    pub fn new(overlay: &gtk4::Overlay) -> PageArea {
        let inner: Rc<RefCell<Inner>> = Rc::default();
        let i = inner.clone();
        overlay.connect_get_child_position(move |overlay, child| {
            let inner = i.borrow();
            if inner.popover.as_ref() == Some(child) {
                let area = clamp(inner.want?, overlay.width(), overlay.height());
                let (_, natural, _, _) = child.measure(gtk4::Orientation::Horizontal, -1);
                let (_, tall, _, _) = child.measure(gtk4::Orientation::Vertical, -1);
                let (w, h) = child.size_request();
                let r = popover_rect(area, w.max(natural), h.max(tall));
                return Some(gdk::Rectangle::new(
                    r.x,
                    r.y,
                    r.width.try_into().unwrap_or(1),
                    r.height.try_into().unwrap_or(1),
                ));
            }
            if inner.view.as_ref() != Some(child) {
                return None;
            }
            let r = clamp(inner.want?, overlay.width(), overlay.height());
            Some(gdk::Rectangle::new(
                r.x,
                r.y,
                r.width.try_into().unwrap_or(1),
                r.height.try_into().unwrap_or(1),
            ))
        });
        PageArea {
            overlay: overlay.clone(),
            inner,
        }
    }

    /// Shows `view` in the page area, in place of the one shown before. It
    /// stays hidden until the chrome has said where the area is.
    pub fn show(&self, view: &impl IsA<gtk4::Widget>) {
        let view = view.as_ref().clone();
        let mut inner = self.inner.borrow_mut();
        if inner.view.as_ref() == Some(&view) {
            return;
        }
        if let Some(old) = inner.view.take() {
            self.overlay.remove_overlay(&old);
        }
        view.set_halign(gtk4::Align::Fill);
        view.set_valign(gtk4::Align::Fill);
        view.set_visible(inner.want.is_some());
        self.overlay.add_overlay(&view);
        inner.view = Some(view);
        // The menus stay above whichever page is in front.
        if let Some(p) = inner.popover.clone() {
            self.overlay.remove_overlay(&p);
            self.overlay.add_overlay(&p);
        }
        drop(inner);
        self.overlay.queue_resize();
    }

    /// The popover view (made once, by `popover::show`): placed at the page
    /// area's top end, above the page.
    pub fn set_popover(&self, view: &impl IsA<gtk4::Widget>) {
        let view = view.as_ref().clone();
        let mut inner = self.inner.borrow_mut();
        if let Some(old) = inner.popover.take() {
            self.overlay.remove_overlay(&old);
        }
        self.overlay.add_overlay(&view);
        inner.popover = Some(view);
        drop(inner);
        self.overlay.queue_resize();
    }

    /// The tab shown has no page yet: its view stays where it is but isn't
    /// seen and takes no pointer, so the chrome's new tab page under it does.
    /// It is never unmapped: what reads the view's place still finds it.
    pub fn set_blank(&self, blank: bool) {
        if let Some(v) = &self.inner.borrow().view {
            v.set_opacity(if blank { 0.0 } else { 1.0 });
            v.set_can_target(!blank);
        }
    }

    /// The view in the page area now.
    pub fn shown(&self) -> Option<gtk4::Widget> {
        self.inner.borrow().view.clone()
    }

    /// `view` is gone (its tab closed or went to sleep): taken away if it
    /// was the one shown.
    pub fn forget(&self, view: &impl IsA<gtk4::Widget>) {
        let view = view.as_ref();
        let mut inner = self.inner.borrow_mut();
        if inner.view.as_ref() == Some(view) {
            inner.view = None;
            self.overlay.remove_overlay(view);
        }
    }

    /// Takes the page away (it stays alive in the caller).
    pub fn clear(&self) {
        if let Some(old) = self.inner.borrow_mut().view.take() {
            self.overlay.remove_overlay(&old);
        }
    }

    /// The chrome's page area moved or changed size.
    pub fn set_rect(&self, rect: Rect) {
        let mut inner = self.inner.borrow_mut();
        inner.want = Some(rect);
        if let Some(v) = &inner.view {
            v.set_visible(true);
        }
        drop(inner);
        self.overlay.queue_resize();
    }

    /// What the chrome last asked for.
    pub fn wanted(&self) -> Option<Rect> {
        self.inner.borrow().want
    }

    /// Where the page is now, in the window's pixels, after clamping; `None`
    /// while nothing is shown.
    pub fn placed(&self) -> Option<Rect> {
        let inner = self.inner.borrow();
        let view = inner.view.as_ref().filter(|v| v.is_visible())?;
        let b = view.compute_bounds(&self.overlay)?;
        Some(Rect {
            x: b.x().round() as i32,
            y: b.y().round() as i32,
            width: b.width().round().max(0.0) as u32,
            height: b.height().round().max(0.0) as u32,
        })
    }
}
