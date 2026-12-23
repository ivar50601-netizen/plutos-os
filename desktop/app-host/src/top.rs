//! The top of a window, drawn by the window itself: a white row of 40 px with
//! the app's icon and name, its tabs and the three window buttons, and a thin
//! line below. An app asks for it with `AppBackend::top_tabs`; every other
//! window has the compositor's bar.
//!
//! GTK draws it and not the page, so the window can be moved, filled and
//! closed while its page is loading, hidden or broken. GTK then also makes
//! the shadow, the edge, the round corners and the borders to resize by.
//! labwc must leave such a window alone, by a rule of its own after the one
//! for all of Plutos's apps in `desktop/session/data/labwc/rc.xml` (a test
//! below looks).
//!
//! The page owns which tab is shown. A click on one only tells the page
//! (`{"event": "tab", "data": {"tab": 1}}`); the page says what it shows with
//! `app_set_tab`, and then the top marks it.
//!
//! The top follows the system's high contrast, and tells the page, which
//! WebKit doesn't (it never matches `prefers-contrast`):
//! `{"event": "contrast", "data": {"high": true}}`, once the page says it is
//! ready (`app_ready`, just before the answer: a page listens from its
//! start) and on every change.
//!
//! In a window too narrow for everything the name goes first, then the tabs
//! become one button with a menu. The window gets no narrower than that.
//!
//! The keyboard reaches the top from the page by Tab, and goes back by Tab or
//! Esc. A shortcut pressed in the top (a key with Ctrl, as Ctrl+N) is the
//! page's: the page gets it, and the keyboard with it. WebKit's own text view
//! inside the page is kept out of the way (see `keep_out_of_tab_order`).

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use gtk4::accessible::{Property, State};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{cairo, gdk, gio, glib, gsk};
use pikko_app_bridge::AppId;
use pikko_shell_core::a11y::{A11Y_SCHEMA, HIGH_CONTRAST_KEY};
use serde_json::json;

use crate::window::WindowHandle;

/// What a page hears when it marks a tab its window hasn't got.
const NO_SUCH_TAB: &str = "This window has no such tab.";

/// The apps that draw their own top, each with its icon as the dock has it.
const ICONS: &[(AppId, &[u8])] = &[(
    AppId::Clock,
    include_bytes!("../../ui/src/lib/appicons/org.pikkoos.Clock.svg"),
)];

// The design canvas, in px. Text is in points in the styles below, and grows
// with the text size setting; the row and its tabs grow with it.
const HEIGHT: i32 = 40;
const START: i32 = 12;
const ICON: i32 = 20;
const NAME_GAP: i32 = 9;
const TAB_GAP: i32 = 4;
/// Over and under a tab.
const TAB_MARGIN: i32 = 6;
/// Kept free beside the tabs: something to take the window by.
const ROOM: i32 = 8;
/// The part of a window button that lights up under the pointer, and the
/// drawing in it. The button itself is 40 px.
const LIT: i32 = 32;
const SIGN: f64 = 14.0;
/// The least of the page that stays in a window made small.
const LEAST_PAGE: i32 = 60;

// The window buttons, in the canvas's box of 24.
const MINIMISE: &str = "M6 12h12";
const MAXIMISE: &str = "M6 6h12v12H6z";
const RESTORE: &str = "M6 9h9v9H6z M9 9V6h9v9h-3";
const CLOSE: &str = "M7 7l10 10 M17 7L7 17";

/// The edge is a shadow 1 px wide, not a border: it lies outside the window,
/// so the window is as big for the compositor as for whoever reads its
/// places, and the page starts at its left side. With it the corners are the
/// canvas's 12 px. GTK paints a later shadow over an earlier one (CSS the
/// other way round), so the edge comes last, to lie over the big shadow as
/// the canvas's border does. The big shadow stays, unseen, in a window that
/// isn't active: the room for it is part of the surface, and changing that
/// moves the window.
const STYLES: &str = "
window.own-top {
  --ink: #12151C;
  --quiet: #666D7C;
  --line: #E8EAEF;
  --edge: #D9DEE8;
  --soft: #F5F6F8;
  --brand: #1F4FC4;
  background: #FFFFFF;
  color: var(--ink);
  font-family: Inter, sans-serif;
}
window.own-top.hc {
  --quiet: #4A5060;
  --line: #12151C;
  --edge: #12151C;
}
window.own-top.csd {
  border-radius: 11px;
  box-shadow: 0 28px 70px rgba(9, 20, 55, 0.34), 0 0 0 1px var(--edge);
  transition: none;
}
window.own-top.csd:backdrop {
  box-shadow: 0 28px 70px transparent, 0 12px 30px rgba(9, 20, 55, 0.2), 0 0 0 1px var(--edge);
  transition: none;
}
window.own-top.csd.tiled,
window.own-top.csd.tiled-top,
window.own-top.csd.tiled-right,
window.own-top.csd.tiled-bottom,
window.own-top.csd.tiled-left {
  border-radius: 0;
  box-shadow: 0 0 0 1px var(--edge);
}
window.own-top.csd.maximized,
window.own-top.csd.fullscreen {
  border-radius: 0;
  box-shadow: none;
}

windowtop {
  border-bottom: 1px solid var(--line);
  background: #FFFFFF;
  font-size: 9.75pt;
}
windowtop > label {
  font-size: 10.125pt;
  font-weight: 600;
}
windowtop > label:backdrop {
  color: var(--quiet);
}

windowtop button {
  all: unset;
  color: var(--quiet);
  transition: background-color 120ms cubic-bezier(0.2, 0, 0, 1);
}
windowtop button:focus:not(:backdrop) {
  outline: 2px solid var(--brand);
  outline-offset: -2px;
}
windowtop button.tab,
windowtop menubutton > button {
  min-height: 28px;
  padding: 0 12px;
  border-radius: 8px;
}
windowtop button.tab:hover {
  background-color: var(--soft);
  color: var(--ink);
}
windowtop button.tab.shown,
windowtop menubutton > button {
  background-color: var(--soft);
  color: var(--ink);
  font-weight: 600;
}
windowtop menubutton > button > box {
  border-spacing: 4px;
}
windowtop button.sign {
  min-width: 40px;
  min-height: 40px;
}
windowtop button.sign > * {
  border-radius: 8px;
  transition: background-color 120ms cubic-bezier(0.2, 0, 0, 1);
}
windowtop button.sign:hover > * {
  background-color: var(--soft);
}
window.hc windowtop button.tab.shown,
window.hc windowtop menubutton > button {
  box-shadow: inset 0 0 0 2px var(--ink);
}
window.hc windowtop button.tab:hover,
window.hc windowtop button.sign:hover > * {
  box-shadow: inset 0 0 0 1px var(--ink);
}

windowtop popover.menu > contents {
  padding: 6px;
  border: 1px solid var(--edge);
  border-radius: 12px;
  background: #FFFFFF;
  box-shadow: 0 12px 30px rgba(9, 20, 55, 0.2);
  color: var(--ink);
  font-family: Inter, sans-serif;
  font-size: 9.75pt;
}
windowtop popover.menu modelbutton {
  min-height: 32px;
  padding: 0 12px;
  border-radius: 8px;
  color: var(--ink);
}
windowtop popover.menu modelbutton:hover,
windowtop popover.menu modelbutton:selected {
  background-color: var(--soft);
  color: var(--ink);
}
window.hc windowtop popover.menu modelbutton:selected {
  box-shadow: inset 0 0 0 2px var(--ink);
}
windowtop popover.menu radio {
  all: unset;
  -gtk-icon-size: 6px;
  min-width: 6px;
  min-height: 6px;
  margin-right: 10px;
  border-radius: 3px;
}
windowtop popover.menu radio:checked {
  background-color: var(--brand);
}

window.own-top .stopped button {
  all: unset;
  min-height: 36px;
  padding: 0 18px;
  border-radius: 18px;
  background-color: var(--soft);
  font-weight: 600;
}
window.own-top .stopped button:hover {
  background-color: #E8EAEF;
}
window.own-top .stopped button:focus {
  outline: 2px solid var(--brand);
  outline-offset: 2px;
}
";

thread_local! {
    static STYLES_ADDED: Cell<bool> = const { Cell::new(false) };
}

fn ensure_styles() {
    if STYLES_ADDED.get() {
        return;
    }
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let css = gtk4::CssProvider::new();
    css.load_from_string(STYLES);
    gtk4::style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    STYLES_ADDED.set(true);
}

/// How wide the parts of the row want to be (px).
#[derive(Debug, Clone, Copy)]
struct Wants {
    name: i32,
    tabs: i32,
    /// The one button the tabs become: the least it takes, and its whole word.
    folded: (i32, i32),
    buttons: i32,
}

/// What a window has room for, beside the icon and the window buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Form {
    name: bool,
    folded: bool,
}

/// From a wide window to a narrow one. One button is so much shorter than the
/// tabs that the name often fits beside it again.
const FORMS: [Form; 4] = [
    Form {
        name: true,
        folded: false,
    },
    Form {
        name: false,
        folded: false,
    },
    Form {
        name: true,
        folded: true,
    },
    NARROWEST,
];
const NARROWEST: Form = Form {
    name: false,
    folded: true,
};

impl Wants {
    /// Where the icon and the name end.
    fn start(&self, form: Form) -> i32 {
        START + ICON + if form.name { NAME_GAP + self.name } else { 0 }
    }

    fn middle(&self, form: Form) -> i32 {
        if form.folded {
            self.folded.1
        } else {
            self.tabs
        }
    }

    fn width(&self, form: Form) -> i32 {
        self.start(form) + ROOM + self.middle(form) + ROOM + self.buttons
    }

    /// The first form that fits in `width`. When none does, the word on the
    /// one button is cut short.
    fn form(&self, width: i32) -> Form {
        FORMS
            .into_iter()
            .find(|f| self.width(*f) <= width)
            .unwrap_or(NARROWEST)
    }

    fn least(&self) -> i32 {
        self.start(NARROWEST) + ROOM + self.folded.0 + ROOM + self.buttons
    }

    /// Where the tabs start and how wide they are: in the middle of what the
    /// name and the window buttons leave.
    fn place(&self, form: Form, width: i32) -> (i32, i32) {
        let free = width - self.start(form) - self.buttons;
        let wide = self.middle(form).min(free - 2 * ROOM).max(0);
        (self.start(form) + (free - wide) / 2, wide)
    }
}

/// What the row holds, from left to right.
struct Parts {
    icon: gtk4::Image,
    name: gtk4::Label,
    tabs: gtk4::Box,
    folded: gtk4::MenuButton,
    buttons: gtk4::Box,
}

impl Parts {
    fn wants(&self) -> Wants {
        let wide = |w: &gtk4::Widget| w.measure(gtk4::Orientation::Horizontal, -1);
        let folded = wide(self.folded.upcast_ref());
        Wants {
            name: wide(self.name.upcast_ref()).1,
            tabs: wide(self.tabs.upcast_ref()).1,
            folded: (folded.0, folded.1),
            buttons: wide(self.buttons.upcast_ref()).1,
        }
    }

    /// 40 px, and more when the text is larger than that holds.
    fn height(&self) -> i32 {
        let text: [&gtk4::Widget; 3] = [
            self.name.upcast_ref(),
            self.tabs.upcast_ref(),
            self.folded.upcast_ref(),
        ];
        let tallest = text.iter().map(|w| high(w)).max().unwrap_or(0);
        HEIGHT.max(tallest + 2 * TAB_MARGIN)
    }
}

fn high(w: &gtk4::Widget) -> i32 {
    w.measure(gtk4::Orientation::Vertical, -1).1
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Row {
        pub(super) parts: OnceCell<Parts>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "PikkoWindowTop";
        type Type = super::Row;
        type ParentType = gtk4::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("windowtop");
        }
    }

    impl ObjectImpl for Row {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Row {
        fn measure(&self, side: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let Some(parts) = self.parts.get() else {
                return (0, 0, -1, -1);
            };
            let (least, whole) = if side == gtk4::Orientation::Horizontal {
                let wants = parts.wants();
                (wants.least(), wants.width(FORMS[0]))
            } else {
                (parts.height(), parts.height())
            };
            (least, whole, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(parts) = self.parts.get() else {
                return;
            };
            let wants = parts.wants();
            let form = wants.form(width);
            let (middle, wide) = wants.place(form, width);
            let put = |part: &gtk4::Widget, x: i32, wide: i32, high: i32| {
                let y = (height - high) / 2;
                part.size_allocate(&gtk4::Allocation::new(x, y, wide, high), -1);
            };
            // What isn't shown takes no clicks and no focus, and a screen
            // reader doesn't find it.
            parts.name.set_child_visible(form.name);
            parts.tabs.set_child_visible(!form.folded);
            parts.folded.set_child_visible(form.folded);
            put(parts.icon.upcast_ref(), START, ICON, ICON);
            if form.name {
                let x = START + ICON + NAME_GAP;
                put(parts.name.upcast_ref(), x, wants.name, height);
            }
            let tabs: &gtk4::Widget = if form.folded {
                parts.folded.upcast_ref()
            } else {
                parts.tabs.upcast_ref()
            };
            put(tabs, middle, wide, high(tabs).min(height));
            let x = width - wants.buttons;
            put(parts.buttons.upcast_ref(), x, wants.buttons, height);
        }
    }
}

glib::wrapper! {
    /// The row: its own layout, as GTK has none that leaves parts out when
    /// there is no room for them.
    pub struct Row(ObjectSubclass<imp::Row>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Row {
    fn new(parts: Parts) -> Row {
        let row: Row = glib::Object::new();
        // The order the Tab key goes through them, and a screen reader.
        parts.icon.set_parent(&row);
        parts.name.set_parent(&row);
        parts.tabs.set_parent(&row);
        parts.folded.set_parent(&row);
        parts.buttons.set_parent(&row);
        let _ = row.imp().parts.set(parts);
        row
    }
}

/// A window button.
#[derive(Clone)]
struct Sign {
    button: gtk4::Button,
    area: gtk4::DrawingArea,
    drawing: Rc<Cell<&'static str>>,
}

impl Sign {
    fn new(name: &str, drawing: &'static str, press: impl Fn(&gtk4::Window) + 'static) -> Sign {
        let area = gtk4::DrawingArea::builder()
            .content_width(LIT)
            .content_height(LIT)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build();
        let cell = Rc::new(Cell::new(drawing));
        let drawn = cell.clone();
        area.set_draw_func(move |area, cr, w, h| draw(area, cr, w, h, drawn.get()));
        let button = gtk4::Button::builder()
            .child(&area)
            .css_classes(["sign"])
            .focus_on_click(false)
            .build();
        button.connect_clicked(move |b| {
            if let Some(w) = b.root().and_downcast::<gtk4::Window>() {
                press(&w);
            }
        });
        let sign = Sign {
            button,
            area,
            drawing: cell,
        };
        sign.show(name, drawing);
        sign
    }

    fn show(&self, name: &str, drawing: &'static str) {
        self.drawing.set(drawing);
        self.area.queue_draw();
        self.button.update_property(&[Property::Label(name)]);
    }
}

/// Draws one of the window buttons' signs in the middle of `area`, in its
/// text colour.
fn draw(area: &gtk4::DrawingArea, cr: &cairo::Context, w: i32, h: i32, drawing: &str) {
    let Ok(path) = gsk::Path::parse(drawing) else {
        return;
    };
    cr.translate((f64::from(w) - SIGN) / 2.0, (f64::from(h) - SIGN) / 2.0);
    cr.scale(SIGN / 24.0, SIGN / 24.0);
    cr.set_line_width(2.0);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_source_color(&area.color());
    path.to_cairo(cr);
    // Only a context that is already broken refuses, and then nothing is
    // drawn at all.
    let _ = cr.stroke();
}

/// What a page hears when a tab is chosen in its window's top.
fn tab_event(tab: u8) -> String {
    json!({"event": "tab", "data": {"tab": tab}}).to_string()
}

/// What a page hears of the system's high contrast.
fn contrast_event(high: bool) -> String {
    json!({"event": "contrast", "data": {"high": high}}).to_string()
}

/// Marks `window` while the system asks for high contrast, and tells `page`
/// when that changes. The settings it returns must be kept: they carry the
/// signal.
pub fn follow_contrast(
    window: &gtk4::ApplicationWindow,
    page: WindowHandle,
) -> Option<gio::Settings> {
    // Looked up first: GSettings ends the process over a schema that is missing.
    gio::SettingsSchemaSource::default()?.lookup(A11Y_SCHEMA, true)?;
    let settings = gio::Settings::new(A11Y_SCHEMA);
    let weak = window.downgrade();
    let mark = move |high: bool| {
        let Some(w) = weak.upgrade() else { return };
        if high {
            w.add_css_class("hc");
        } else {
            w.remove_css_class("hc");
        }
    };
    let marks = mark.clone();
    // Heard before the key is first read: GSettings needn't tell of a change
    // to a key that was read before anyone listened.
    settings.connect_changed(Some(HIGH_CONTRAST_KEY), move |s, _| {
        let high = s.boolean(HIGH_CONTRAST_KEY);
        marks(high);
        page.emit(&contrast_event(high));
    });
    mark(settings.boolean(HIGH_CONTRAST_KEY));
    Some(settings)
}

/// Tells `page` whether the system asks for high contrast, by [`follow_contrast`]'s settings.
pub fn tell_contrast(settings: Option<&gio::Settings>, page: &WindowHandle) {
    let high = settings.is_some_and(|s| s.boolean(HIGH_CONTRAST_KEY));
    page.emit(&contrast_event(high));
}

/// What is shown below the top: the page, or what stands in for it.
fn page_below(handle: &gtk4::WindowHandle) -> Option<gtk4::Widget> {
    handle.next_sibling()
}

/// Keys the top has no use for are the page's. Esc gives it the keyboard
/// back; a shortcut (a key with Ctrl, as Ctrl+N for a new alarm) goes to the
/// page as if it had been pressed there, and the keyboard with it. Tab and
/// Shift+Tab go through the top, and off either end into the page with the
/// key, so that the page's first part (or, going back, its last) gets the
/// keyboard. The arrows, Space and Enter stay the top's, and so does every
/// key while the menu of the one button is open. When what is below can't
/// take the keyboard (the card of a page that stopped), GTK moves it, as in
/// any window.
fn pass_keys_on(row: &Row, folded: &gtk4::MenuButton, handle: &gtk4::WindowHandle) {
    let keys = gtk4::EventControllerKey::new();
    let (top, folded, handle) = (row.downgrade(), folded.downgrade(), handle.downgrade());
    keys.connect_key_pressed(move |keys, key, _, state| {
        let held = state & gtk4::accelerator_get_default_mod_mask();
        let tab = [gdk::Key::Tab, gdk::Key::ISO_Left_Tab, gdk::Key::KP_Tab].contains(&key);
        let leave = key == gdk::Key::Escape && held.is_empty();
        let shortcut = held.contains(gdk::ModifierType::CONTROL_MASK) && !tab;
        let step = tab && held.difference(gdk::ModifierType::SHIFT_MASK).is_empty();
        let menu_open = folded.upgrade().is_some_and(|f| f.is_active());
        if menu_open || !(leave || shortcut || step) {
            return glib::Propagation::Proceed;
        }
        if step {
            let back =
                key == gdk::Key::ISO_Left_Tab || held.contains(gdk::ModifierType::SHIFT_MASK);
            let way = if back {
                gtk4::DirectionType::TabBackward
            } else {
                gtk4::DirectionType::TabForward
            };
            if top.upgrade().is_some_and(|t| t.child_focus(way)) {
                return glib::Propagation::Stop;
            }
        }
        match handle.upgrade().as_ref().and_then(page_below) {
            Some(page) if page.grab_focus() => {
                if !leave {
                    keys.forward(&page);
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    row.add_controller(keys);
}

/// WebKit keeps a text view of GTK's inside each web view, 0 px big, to
/// read the key bindings it borrows from GTK. It could take the keyboard:
/// Tab off the page's last part went there and stayed (Tab types into it),
/// and never reached the top. It is kept out of the Tab order; WebKit hands
/// it keys itself, wherever the keyboard is.
fn keep_out_of_tab_order(page: &gtk4::Widget) {
    if !page.is::<webkit6::WebView>() {
        return;
    }
    let mut child = page.first_child();
    while let Some(c) = child {
        if c.is::<gtk4::TextView>() || c.is::<gtk4::Text>() {
            c.set_focusable(false);
            c.set_can_focus(false);
        }
        child = c.next_sibling();
    }
}

/// A window's own top, and the place for the page below it.
pub struct Top {
    /// The window's child: the row, then the page or what stands in for it.
    all: gtk4::Box,
    handle: gtk4::WindowHandle,
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))] // the test hooks look at its parts
    row: Row,
    names: &'static [&'static str],
    tabs: Vec<gtk4::Button>,
    folded: gtk4::MenuButton,
    /// The menu of the one button: its state is the tab the page shows.
    choose: gio::SimpleAction,
    /// Whom the top tells which tab was chosen, and the contrast.
    page: WindowHandle,
    contrast: Option<gio::Settings>,
}

impl Top {
    /// Gives `window`, not shown yet, a top with `app`'s icon, `name` and
    /// `tabs`. `page` hears which tab is chosen, and the contrast.
    pub fn new(
        window: &gtk4::ApplicationWindow,
        app: AppId,
        name: &str,
        tabs: &'static [&'static str],
        page: WindowHandle,
    ) -> Top {
        ensure_styles();
        window.add_css_class("own-top");
        // GTK draws the edge, the shadow and the corners only for a window
        // with a title bar of GTK's. The row can't be it, because that goes
        // away while the window fills the screen. So this one is never seen.
        let unseen = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        unseen.set_visible(false);
        window.set_titlebar(Some(&unseen));

        let icon = gtk4::Image::builder()
            .pixel_size(ICON)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build();
        if let Some((_, svg)) = ICONS.iter().find(|(a, _)| *a == app) {
            let svg = gtk4::Svg::from_bytes(&glib::Bytes::from_static(svg));
            icon.set_paintable(Some(&svg));
        }

        let tell = page.clone();
        let on_tab = Rc::new(move |tab: u8| tell.emit_tagged(&tab.to_string(), &tab_event(tab)));
        let strip = gtk4::Box::builder()
            .spacing(TAB_GAP)
            .accessible_role(gtk4::AccessibleRole::TabList)
            .build();
        strip.update_property(&[Property::Label(name)]);
        let menu = gio::Menu::new();
        let mut buttons = Vec::new();
        for (i, tab) in (0u8..).zip(tabs) {
            let button = gtk4::Button::builder()
                .label(*tab)
                .css_classes(["tab"])
                .accessible_role(gtk4::AccessibleRole::Tab)
                .focus_on_click(false)
                .build();
            let chosen = on_tab.clone();
            button.connect_clicked(move |_| chosen(i));
            strip.append(&button);
            buttons.push(button);
            let item = gio::MenuItem::new(Some(*tab), None);
            item.set_action_and_target_value(Some("top.tab"), Some(&i.to_variant()));
            menu.append_item(&item);
        }
        let choose =
            gio::SimpleAction::new_stateful("tab", Some(glib::VariantTy::BYTE), &0u8.to_variant());
        choose.connect_activate(move |_, tab| {
            if let Some(tab) = tab.and_then(|t| t.get::<u8>()) {
                on_tab(tab);
            }
        });
        let folded = fold(&menu);
        on_menu_open(&folded, tabs, &choose);

        let minimise = Sign::new("Minimise", MINIMISE, |w| w.minimize());
        let fill = Sign::new("Maximise", MAXIMISE, |w| {
            if w.is_fullscreen() {
                w.unfullscreen();
            } else if w.is_maximized() {
                w.unmaximize();
            } else {
                w.maximize();
            }
        });
        let close = Sign::new("Close", CLOSE, |w| w.close());
        let signs = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        // Where every window has them, Close last, in a right-to-left
        // language too (the tabs read from the right then).
        signs.set_direction(gtk4::TextDirection::Ltr);
        signs.append(&minimise.button);
        signs.append(&fill.button);
        signs.append(&close.button);
        let follow = move |w: &gtk4::ApplicationWindow| {
            if w.is_fullscreen() {
                fill.show("Leave full screen", RESTORE);
            } else if w.is_maximized() {
                fill.show("Restore", RESTORE);
            } else {
                fill.show("Maximise", MAXIMISE);
            }
        };
        window.connect_maximized_notify(follow.clone());
        window.connect_fullscreened_notify(follow);

        let row = Row::new(Parts {
            icon,
            name: gtk4::Label::new(Some(name)),
            tabs: strip,
            folded: folded.clone(),
            buttons: signs,
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&choose);
        row.insert_action_group("top", Some(&actions));
        let handle = gtk4::WindowHandle::builder().child(&row).build();
        let all = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        all.append(&handle);
        window.set_child(Some(&all));
        back_after_click(window, &folded, &handle);
        pass_keys_on(&row, &folded, &handle);

        let top = Top {
            all,
            handle,
            row,
            names: tabs,
            tabs: buttons,
            folded,
            choose,
            contrast: follow_contrast(window, page.clone()),
            page,
        };
        // The first one, until the page says otherwise; a top may have none.
        let _ = top.mark(0);
        top
    }

    /// Tells the page whether the system asks for high contrast. For when it
    /// says it is ready: it hears nothing before.
    pub fn tell_contrast(&self) {
        tell_contrast(self.contrast.as_ref(), &self.page);
    }

    /// Shows `page` below the top, in place of what was there.
    pub fn set_page(&self, page: Option<&gtk4::Widget>) {
        if let Some(old) = page_below(&self.handle) {
            self.all.remove(&old);
        }
        if let Some(page) = page {
            page.set_vexpand(true);
            page.set_size_request(-1, LEAST_PAGE);
            keep_out_of_tab_order(page);
            self.all.append(page);
        }
    }

    /// Marks the tab the page shows now, 0 for the first.
    pub fn mark(&self, tab: u8) -> Result<(), &'static str> {
        let at = usize::from(tab);
        let name = self.names.get(at).ok_or(NO_SUCH_TAB)?;
        for (i, button) in self.tabs.iter().enumerate() {
            if i == at {
                button.add_css_class("shown");
            } else {
                button.remove_css_class("shown");
            }
            button.update_state(&[State::Selected(Some(i == at))]);
        }
        self.folded.set_label(name);
        self.choose.set_state(&tab.to_variant());
        Ok(())
    }

    /// How high the top is with its line, so where the page starts (px). Known
    /// before the window is laid out: a page may speak earlier than that.
    pub fn height(&self) -> i32 {
        high(self.handle.upcast_ref())
    }

    /// What the top shows and where, for the test hooks: places are
    /// `[x, y, width, height]` in the window, null for what isn't shown.
    #[cfg(feature = "test-hooks")]
    pub fn state(&self, window: &gtk4::ApplicationWindow) -> serde_json::Value {
        use serde_json::{Value, json};
        let place = |w: &gtk4::Widget| match w.compute_bounds(window) {
            Some(b) if w.is_mapped() => {
                json!([b.x(), b.y(), b.width(), b.height()].map(|v| v.round() as i32))
            }
            _ => Value::Null,
        };
        let places = |inside: &gtk4::Box| {
            let mut list = Vec::new();
            let mut next = inside.first_child();
            while let Some(w) = next {
                list.push(place(&w));
                next = w.next_sibling();
            }
            list
        };
        let parts = self.row.imp().parts.get().expect("made with its parts");
        json!({
            "tab": self.choose.state().and_then(|s| s.get::<u8>()),
            "icon": place(parts.icon.upcast_ref()),
            "name": place(parts.name.upcast_ref()),
            "tabs": places(&parts.tabs),
            "folded": place(parts.folded.upcast_ref()),
            "buttons": places(&parts.buttons),
            "page": page_below(&self.handle).map(|p| place(&p)),
        })
    }
}

/// The one button the tabs become in a narrow window, with `menu` behind it.
fn fold(menu: &gio::Menu) -> gtk4::MenuButton {
    let popover = gtk4::PopoverMenu::from_model(Some(menu));
    popover.set_has_arrow(false);
    let folded = gtk4::MenuButton::builder()
        .popover(&popover)
        .can_shrink(true)
        .build();
    if let Some(button) = folded.first_child() {
        button.set_focus_on_click(false);
    }
    folded
}

/// When the one button's menu opens, its choices get their tabs' names for
/// a screen reader (GTK 4.22 gave them none: it names a choice by its label,
/// and keeps that label from a screen reader), and the shown tab's choice
/// gets the keyboard: GTK left that on the menu's frame, so Enter chose
/// nothing. GTK links the label again when the shown tab changes, so this is
/// done on every opening.
fn on_menu_open(
    folded: &gtk4::MenuButton,
    names: &'static [&'static str],
    choose: &gio::SimpleAction,
) {
    let Some(popover) = folded.popover() else {
        return;
    };
    let choose = choose.clone();
    popover.connect_map(move |p| {
        let shown = choose
            .state()
            .and_then(|s| s.get::<u8>())
            .map_or(0, usize::from);
        let p = p.downgrade();
        glib::idle_add_local_once(move || {
            let Some(p) = p.upgrade() else {
                return;
            };
            let mut items = Vec::new();
            choices(p.upcast_ref(), &mut items);
            for (item, name) in items.iter().zip(names) {
                // GTK names a choice by its label, which it hides from a
                // screen reader, so the name came out empty: its own instead.
                item.reset_relation(gtk4::AccessibleRelation::LabelledBy);
                item.update_property(&[Property::Label(name)]);
            }
            if let Some(item) = items.get(shown).or_else(|| items.first()) {
                item.grab_focus();
            }
        });
    });
}

/// The choices in a menu of GTK's (its model buttons), in their order.
fn choices(w: &gtk4::Widget, into: &mut Vec<gtk4::Widget>) {
    let mut child = w.first_child();
    while let Some(c) = child {
        if c.type_().name() == "GtkModelButton" {
            if c.is_visible() {
                into.push(c.clone());
            }
        } else {
            choices(&c, into);
        }
        child = c.next_sibling();
    }
}

/// As with the tabs, a click on the one button leaves the keyboard with the
/// page. GTK gives it to the button when its menu closes; it goes back.
fn back_after_click(
    window: &gtk4::ApplicationWindow,
    folded: &gtk4::MenuButton,
    handle: &gtk4::WindowHandle,
) {
    let clicked = Rc::new(Cell::new(false));
    let press = gtk4::GestureClick::new();
    press.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let set = clicked.clone();
    press.connect_pressed(move |_, _, _, _| set.set(true));
    folded.add_controller(press);
    let (folded, handle) = (folded.downgrade(), handle.downgrade());
    window.connect_focus_widget_notify(move |w| {
        let Some(folded) = folded.upgrade() else {
            return;
        };
        let on_it = GtkWindowExt::focus(w).is_some_and(|f| f.is_ancestor(&folded));
        if on_it && !folded.is_active() && clicked.replace(false) {
            let handle = handle.clone();
            glib::idle_add_local_once(move || {
                if let Some(page) = handle.upgrade().as_ref().and_then(page_below) {
                    page.grab_focus();
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clock's, about as wide as Inter sets its words.
    const CLOCK: Wants = Wants {
        name: 39,
        tabs: 262,
        folded: (60, 92),
        buttons: 120,
    };

    #[test]
    fn a_narrower_window_shows_less() {
        let form = |width| {
            let f = CLOCK.form(width);
            (f.name, f.folded)
        };
        assert_eq!(form(560), (true, false));
        assert_eq!(form(CLOCK.width(FORMS[0])), (true, false));
        assert_eq!(form(CLOCK.width(FORMS[0]) - 1), (false, false));
        // One button, and the name beside it again.
        assert_eq!(form(CLOCK.width(FORMS[1]) - 1), (true, true));
        assert_eq!(form(360), (true, true));
        assert_eq!(form(CLOCK.least()), (false, true));
        assert!(CLOCK.least() <= 360);
    }

    #[test]
    fn the_tabs_are_in_the_middle_of_what_is_left() {
        let form = CLOCK.form(560);
        // The name ends at 80 and the window buttons start at 440.
        assert_eq!(CLOCK.place(form, 560), (80 + (360 - 262) / 2, 262));
        // Too narrow for the whole word: as much of it as there is room for.
        let width = CLOCK.least() + 10;
        let (x, wide) = CLOCK.place(CLOCK.form(width), width);
        assert_eq!((x, wide), (START + ICON + ROOM, 70));
    }

    #[test]
    fn nothing_lies_over_anything_else_at_any_width() {
        for width in CLOCK.least()..1200 {
            let form = CLOCK.form(width);
            let (x, wide) = CLOCK.place(form, width);
            assert!(x >= CLOCK.start(form) + ROOM, "{width}: {x}");
            assert!(
                x + wide + ROOM <= width - CLOCK.buttons,
                "{width}: {x} {wide}"
            );
            assert!(wide >= CLOCK.folded.0, "{width}: {wide}");
        }
    }

    /// What a page hears from its window's top.
    #[test]
    fn what_the_page_hears() {
        let heard = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();
        assert_eq!(
            heard(tab_event(2)),
            json!({"event": "tab", "data": {"tab": 2}})
        );
        assert_eq!(
            heard(contrast_event(true)),
            json!({"event": "contrast", "data": {"high": true}})
        );
        assert_eq!(heard(contrast_event(false))["data"]["high"], false);
    }

    #[test]
    fn a_top_without_tabs_keeps_the_name_as_long_as_it_fits() {
        let none = Wants {
            tabs: 0,
            folded: (0, 0),
            ..CLOCK
        };
        assert!(none.form(560).name);
        assert!(!none.form(none.least()).name);
    }

    /// labwc draws its bar over every window of Plutos's apps but these: the
    /// last rule that fits a window wins.
    #[test]
    fn labwc_leaves_these_windows_alone() {
        let rc = include_str!("../../session/data/labwc/rc.xml");
        let rule = |id: &str, bar: &str| {
            rc.find(&format!(
                r#"<windowRule identifier="{id}" serverDecoration="{bar}" />"#
            ))
        };
        let every = rule("org.pikkoos.*", "yes").expect("the rule for every app");
        for (app, _) in ICONS {
            let own = rule(app.app_id(), "no");
            assert!(own.is_some_and(|at| at > every), "{}", app.app_id());
        }
        assert_eq!(
            rc.matches(r#"serverDecoration="no""#).count(),
            ICONS.len(),
            "a window without any top"
        );
    }
}
