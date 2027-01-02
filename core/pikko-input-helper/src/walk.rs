//! Reading an app's accessibility tree and deciding what must be hidden
//! whole. Written against a `Tree` trait so the rules are tested on made-up
//! trees; the macOS reader plugs real accessibility calls into it.
//!
//! The rule throughout: what can't be fully read is hidden whole. A window
//! that fails to answer, is cut short by a limit, or has no matching fully
//! read accessibility surface is blacked out (R8, R12).

use std::time::Instant;

use pikko_agent::computer::redact::is_notification_owner;
use pikko_agent::computer::{Element, NeverShow, Rect};

use crate::logic::{element_id, intersects_a_screen, visible, window_id, worth_listing};

/// What one accessibility node says about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeInfo {
    pub role: String,
    pub title: String,
    pub name: String,
    pub secure: bool,
    pub frame: Option<Rect>,
    pub enabled: bool,
}

/// An accessibility tree to read.
pub trait Tree {
    type Node: PartialEq;
    /// The node's details and children, or None if it didn't answer.
    fn read(&mut self, n: &Self::Node) -> Option<(NodeInfo, Vec<Self::Node>)>;
    /// The button Enter presses in this window.
    fn default_button(&mut self, window: &Self::Node) -> DefaultButton<Self::Node>;
    /// The window server's number for the window this node is drawn in, if
    /// accessibility can tell.
    fn window_number(&mut self, n: &Self::Node) -> Option<u32>;
}

/// What a window says about its default button.
#[derive(Debug, Clone, PartialEq)]
pub enum DefaultButton<N> {
    /// It has this one, or none (`None`).
    Known(Option<N>),
    /// Reading it failed: Enter's effect in this window is unknown (O2).
    Unknown,
}

/// How much reading is left for one `elements` call.
#[derive(Debug, Clone)]
pub struct Budget {
    pub nodes_left: usize,
    pub deadline: Option<Instant>,
}

impl Budget {
    fn spent(&self) -> bool {
        self.nodes_left == 0 || self.deadline.is_some_and(|d| Instant::now() > d)
    }
}

/// What's known about the app being read.
pub struct AppCtx<'a> {
    pub pid: i32,
    pub bundle: &'a str,
    pub never_show: &'a NeverShow,
    pub screens: &'a [Rect],
    pub max_depth: usize,
    /// False for trees whose ids can't be hit-tested (the status-item bar):
    /// only password boxes are listed from them.
    pub list: bool,
}

/// Something drawn as its own window: a window, sheet, popover, open menu or
/// status item. `complete` is true only if everything inside was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    pub frame: Option<Rect>,
    pub complete: bool,
    /// The window server's number for it, when accessibility can tell.
    pub window: Option<u32>,
}

/// Roles that are drawn in a window of their own.
pub const SURFACE_ROLES: &[&str] = &[
    "AXWindow",
    "AXSheet",
    "AXDrawer",
    "AXPopover",
    "AXMenu",
    "AXMenuBarItem",
];

#[derive(Debug, Default)]
pub struct AppRead {
    pub elements: Vec<Element>,
    pub surfaces: Vec<Surface>,
}

/// Reads every root (the app's top-level children) and the surfaces in them.
/// A root that isn't read completely contributes only its password boxes;
/// the window it draws is hidden whole by `hide_unread_windows`.
pub fn read_app<T: Tree>(
    tree: &mut T,
    roots: &[T::Node],
    ctx: &AppCtx,
    budget: &mut Budget,
) -> AppRead {
    let all: Vec<(usize, &T::Node)> = roots.iter().enumerate().collect();
    read_roots(tree, &all, ctx, budget)
}

/// `read_app` for some of an app's roots only, each given with its index
/// among all of them: an element's id counts from that index, so it is the
/// same whichever other roots are left out.
pub fn read_roots<T: Tree>(
    tree: &mut T,
    roots: &[(usize, &T::Node)],
    ctx: &AppCtx,
    budget: &mut Budget,
) -> AppRead {
    let mut out = AppRead::default();
    for &(i, root) in roots {
        let mut w = Walker {
            tree: &mut *tree,
            ctx,
            budget: &mut *budget,
            found: Vec::new(),
            surfaces: Vec::new(),
        };
        let mut path = vec![i];
        let (complete, frame) = w.node(root, &mut path, None, false);
        let (found, surfaces) = (w.found, w.surfaces);
        let window = tree.window_number(root);
        out.surfaces.push(Surface {
            frame,
            complete,
            window,
        });
        // Nothing inside an unread window counts as read (N2).
        out.surfaces.extend(surfaces.into_iter().map(|s| Surface {
            complete: s.complete && complete,
            ..s
        }));
        if complete {
            out.elements
                .extend(found.into_iter().filter(|e| ctx.list || e.secure));
        } else {
            out.elements.extend(found.into_iter().filter(|e| e.secure));
        }
    }
    out
}

struct WindowCtx<N> {
    title: String,
    default_button: DefaultButton<N>,
}

struct Walker<'a, 'c, T: Tree> {
    tree: &'a mut T,
    ctx: &'a AppCtx<'c>,
    budget: &'a mut Budget,
    found: Vec<Element>,
    surfaces: Vec<Surface>,
}

impl<T: Tree> Walker<'_, '_, T> {
    fn element(
        &self,
        n: &NodeInfo,
        path: &[usize],
        window_title: &str,
        default_button: bool,
    ) -> Element {
        Element {
            id: element_id(self.ctx.pid, path),
            role: n.role.clone(),
            name: n.name.clone(),
            frame: n.frame.unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            }),
            secure: n.secure,
            enabled: n.enabled,
            app_bundle: self.ctx.bundle.to_string(),
            window_title: window_title.to_string(),
            default_button,
            default_button_unknown: false,
        }
    }

    /// Reads `node` and everything under it. Returns whether all of it was
    /// read, and the node's frame.
    fn node(
        &mut self,
        node: &T::Node,
        path: &mut Vec<usize>,
        window: Option<&WindowCtx<T::Node>>,
        glancing: bool,
    ) -> (bool, Option<Rect>) {
        if self.budget.spent() {
            explain(|| format!("budget spent at {path:?}"));
            return (false, None);
        }
        self.budget.nodes_left -= 1;
        let Some((info, kids)) = self.tree.read(node) else {
            // A child of a container that says it is off screen, glanced at
            // only in case it is on screen after all: if it won't answer,
            // it is taken to be off screen with its parent.
            if !glancing {
                explain(|| format!("no answer at {path:?}"));
            }
            return (glancing, None);
        };
        let frame = info.frame;

        let own;
        let sheet_own;
        let mut window = window;
        if info.role == "AXWindow" {
            let probe = Element {
                window_title: info.title.clone(),
                ..self.element(&info, path, "", false)
            };
            if title_guard_on() && self.ctx.never_show.hides(&probe) {
                // A private window: listed whole so it is blacked out; nothing
                // inside is read. Without a frame it can't be covered. This
                // is a second guard: on the Plutos desktop a window the
                // never-show list hides by its app id is never walked at all
                // (`read_plan::paired_roots`), whatever its title.
                if frame.is_none() {
                    explain(|| format!("private window with no frame at {path:?}"));
                    return (false, None);
                }
                self.found.push(Element {
                    name: String::new(),
                    secure: true,
                    ..probe
                });
                return (true, frame);
            }
            own = WindowCtx {
                title: info.title.clone(),
                default_button: self.tree.default_button(node),
            };
            window = Some(&own);
        } else if info.role == "AXSheet" {
            // O-b: a sheet has a default button of its own, which Enter
            // presses while the sheet is up, not the window's.
            let title = window.map_or_else(|| info.title.clone(), |w| w.title.clone());
            sheet_own = WindowCtx {
                title,
                default_button: self.tree.default_button(node),
            };
            window = Some(&sheet_own);
        }
        if info.secure && frame.is_none() {
            explain(|| format!("secure with no frame at {path:?}"));
            return (false, None);
        }
        // A web area with nothing in it is web content accessibility can't
        // see (N7): its window is hidden whole, in every app.
        if info.role == "AXWebArea" && kids.is_empty() {
            explain(|| format!("empty web area at {path:?} frame {frame:?}"));
            return (false, frame);
        }

        let seen = frame.is_some_and(|f| visible(&f, self.ctx.screens));
        let default_button = window
            .and_then(|w| match &w.default_button {
                DefaultButton::Known(b) => b.as_ref(),
                DefaultButton::Unknown => None,
            })
            .is_some_and(|b| b == node);
        // N1: the default button is always listed, however it looks or
        // wherever it is: Enter presses it, so it has to be judged.
        if info.secure || default_button || (seen && worth_listing(&info.role, &info.name)) {
            let title = window.map(|w| w.title.as_str()).unwrap_or("");
            let unknown =
                window.is_some_and(|w| matches!(w.default_button, DefaultButton::Unknown));
            let e = Element {
                default_button_unknown: unknown,
                ..self.element(&info, path, title, default_button)
            };
            self.found.push(e);
        }
        // Something wholly off screen has its children glanced at, one level
        // down: apps give containers frames that don't say where the parts
        // are, so a child on screen is read in full. Children that are off
        // screen themselves (or won't answer) are skipped, and so is
        // everything deeper under them.
        let off_screen = frame.is_some_and(|f| !intersects_a_screen(&f, self.ctx.screens));
        if off_screen && glancing {
            return (true, frame);
        }
        if !kids.is_empty() && path.len() >= self.ctx.max_depth {
            explain(|| format!("too deep at {path:?}"));
            return (false, frame);
        }
        for (i, kid) in kids.iter().enumerate() {
            path.push(i);
            let (ok, _) = self.node(kid, path, window, off_screen);
            path.pop();
            if !ok {
                // The rest isn't read: the window will be hidden whole anyway.
                return (false, frame);
            }
        }
        if path.len() > 1 && SURFACE_ROLES.contains(&info.role.as_str()) {
            let window = self.tree.window_number(node);
            self.surfaces.push(Surface {
                frame,
                complete: true,
                window,
            });
        }
        (true, frame)
    }
}

/// One on-screen window from the window server's list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedWindow {
    pub pid: i32,
    pub number: u32,
    pub layer: i64,
    pub bounds: Rect,
    /// The owning app's bundle id; empty for programs without one (java,
    /// Wine, bare binaries), which are read and checked like any other.
    pub bundle: String,
    /// The owning process's executable path ("" if it couldn't be read).
    pub exe: String,
    /// 0 means fully transparent.
    pub alpha: f64,
}

/// Why a read left something out, said only in a test build with
/// `PIKKO_HELPER_EXPLAIN` set (to find why a real app's window is hidden;
/// never in a shipped build, and never a name or a value).
pub fn explain(why: impl FnOnce() -> String) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        cfg!(feature = "test-hooks") && std::env::var_os("PIKKO_HELPER_EXPLAIN").is_some()
    });
    if on {
        eprintln!("explain: {}", why());
    }
}

/// Whether the walker checks each accessibility window's title against the
/// never-show list. Always, except in a test build with
/// `PIKKO_HELPER_TEST_NO_TITLE_GUARD` set: a rig test turns it off to show
/// that a private window stays unread for its app id alone, whatever its
/// title (said once on stderr, so the test can tell the hook took).
pub fn title_guard_on() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let off = *OFF.get_or_init(|| {
        let off = cfg!(feature = "test-hooks")
            && std::env::var_os("PIKKO_HELPER_TEST_NO_TITLE_GUARD").is_some();
        if off {
            eprintln!("test hook: the walker's title guard is off");
        }
        off
    });
    !off
}

/// What a window hidden because it couldn't be read is called in the list.
pub const UNANSWERED_NAME: &str = "window that didn't answer";
/// How far a window's frame may differ from its accessibility frame.
pub const FRAME_SLACK: f64 = 2.0;

/// Whole-window must-hide elements (secure, so redaction covers them).
pub fn hide_whole(windows: &[&ListedWindow], name: &str) -> Vec<Element> {
    windows
        .iter()
        .map(|w| Element {
            id: window_id(w.pid, w.number),
            role: "AXWindow".into(),
            name: name.into(),
            frame: w.bounds,
            secure: true,
            enabled: true,
            app_bundle: w.bundle.clone(),
            window_title: String::new(),
            default_button: false,
            default_button_unknown: false,
        })
        .collect()
}

/// Two frames that are the same within `FRAME_SLACK` on every side.
pub fn close(a: &Rect, b: &Rect) -> bool {
    (a.x - b.x).abs() <= FRAME_SLACK
        && (a.y - b.y).abs() <= FRAME_SLACK
        && (a.width - b.width).abs() <= FRAME_SLACK
        && (a.height - b.height).abs() <= FRAME_SLACK
}

/// R12, I-2, N2: every on-screen window of an app must be accounted for by
/// its own completely read surface, or it is hidden whole.
///
/// A window is matched by its window-server number when accessibility gave
/// one (one to one; any incomplete surface with that number hides it).
/// Windows without a numbered match fall back to frames (within
/// `FRAME_SLACK`), compared only with surfaces that have no number of this
/// app's: a frame group passes only if all its surfaces are complete and
/// there are at least as many as there are windows in the group. An app that
/// didn't answer has no surfaces, so all its windows go.
pub fn hide_unread_windows(
    windows: &[&ListedWindow],
    surfaces: &[Surface],
    on_screen: &[u32],
) -> Vec<Element> {
    let ours = |n: u32| windows.iter().any(|w| w.number == n);
    let mut unread: Vec<&ListedWindow> = Vec::new();
    let mut by_frame: Vec<&ListedWindow> = Vec::new();
    for w in windows {
        let numbered: Vec<&Surface> = surfaces
            .iter()
            .filter(|s| s.window == Some(w.number))
            .collect();
        if numbered.is_empty() {
            by_frame.push(w);
        } else if numbered.iter().any(|s| !s.complete) {
            explain(|| format!("window {} has an incomplete numbered surface", w.number));
            unread.push(w);
        }
    }
    // Frames are compared only with surfaces whose number is unknown or
    // belongs to no on-screen window (M2).
    let loose: Vec<&Surface> = surfaces
        .iter()
        .filter(|s| !s.window.is_some_and(|n| ours(n) || on_screen.contains(&n)))
        .collect();
    for w in &by_frame {
        let group_windows = by_frame
            .iter()
            .filter(|o| close(&o.bounds, &w.bounds))
            .count();
        let group: Vec<&&Surface> = loose
            .iter()
            .filter(|s| s.frame.is_some_and(|f| close(&f, &w.bounds)))
            .collect();
        let accounted =
            !group.is_empty() && group.iter().all(|s| s.complete) && group.len() >= group_windows;
        if !accounted {
            explain(|| {
                format!(
                    "window {} at {:?} unaccounted: {} surfaces close ({} complete), {} windows alike; surfaces {:?}",
                    w.number,
                    w.bounds,
                    group.len(),
                    group.iter().filter(|s| s.complete).count(),
                    group_windows,
                    loose
                        .iter()
                        .map(|s| (s.frame, s.complete))
                        .collect::<Vec<_>>()
                )
            });
            unread.push(w);
        }
    }
    unread.sort_by_key(|w| windows.iter().position(|o| o.number == w.number));
    hide_whole(&unread, UNANSWERED_NAME)
}

/// Stage Manager draws live thumbnails of other windows.
pub const STAGE_MANAGER: &str = "com.apple.WindowManager";

/// Apps whose windows are always hidden whole and never read.
pub fn hidden_whole_app(bundle: &str, never_show: &NeverShow) -> bool {
    is_notification_owner(bundle)
        || bundle.eq_ignore_ascii_case(STAGE_MANAGER)
        || never_show.hides_app_id(bundle)
}

/// The window server's own drawing (menu bar backdrop, cursor) and the login
/// window's invisible full-screen overlays: not app content.
pub fn system_chrome(w: &ListedWindow) -> bool {
    // By executable, never by name or a missing bundle id (N1, M1). An owner
    // whose path can't be read is checked like any app.
    w.exe == WINDOW_SERVER_EXE || w.exe.starts_with(LOGIN_WINDOW_APP)
}

/// The window server's executable, which owns the menu bar backdrop and
/// cursor layers.
pub const WINDOW_SERVER_EXE: &str =
    "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer";
/// The login window app, whose invisible overlays cover the screen.
pub const LOGIN_WINDOW_APP: &str = "/System/Library/CoreServices/loginwindow.app/";

/// Every on-screen window at every level (status items and popovers
/// included), except system chrome and our own. Transparency is decided in
/// `reconcile`.
pub fn windows_to_check(all: &[ListedWindow], me: i32) -> Vec<&ListedWindow> {
    all.iter()
        .filter(|w| w.pid != me && !system_chrome(w))
        .collect()
}

/// What one `elements` call must account for.
#[derive(Debug, Default, PartialEq)]
pub struct Accounting {
    /// Windows that must be matched by a completely read surface.
    pub must_match: Vec<ListedWindow>,
    /// Windows hidden whole without reading: never-show, notification and
    /// Stage Manager windows at any transparency, and windows the last
    /// picture showed that are now gone or have moved (at their old place).
    pub hide: Vec<ListedWindow>,
}

/// I1: reconciles the window list taken at the last capture (`seen`) with
/// the one taken now. A window visible (alpha > 0) in either list must be
/// read or hidden; one that left or moved since the picture is also hidden
/// where the picture shows it. Hidden-whole apps are covered at any alpha.
pub fn reconcile(
    seen: &[&ListedWindow],
    now: &[&ListedWindow],
    never_show: &NeverShow,
) -> Accounting {
    let shown = |w: &ListedWindow| w.alpha > 0.0;
    let mut acc = Accounting::default();
    for w in now {
        if hidden_whole_app(&w.bundle, never_show) {
            acc.hide.push((*w).clone());
            continue;
        }
        let was_shown = seen.iter().any(|c| c.number == w.number && shown(c));
        if shown(w) || was_shown {
            acc.must_match.push((*w).clone());
        }
    }
    for c in seen {
        let gone_or_moved = match now.iter().find(|w| w.number == c.number) {
            None => true,
            Some(w) => !close(&w.bounds, &c.bounds),
        };
        let cover = gone_or_moved && (shown(c) || hidden_whole_app(&c.bundle, never_show));
        if cover && !acc.hide.contains(*c) {
            acc.hide.push((*c).clone());
        }
    }
    acc
}

/// Chromium-based browsers, whose web content appears only after an
/// assistive app asks for it.
const CHROMIUM: &[&str] = &[
    "com.google.Chrome",
    "com.google.Chrome.beta",
    "com.google.Chrome.dev",
    "com.google.Chrome.canary",
    "org.chromium.Chromium",
    "com.brave.Browser",
    "com.microsoft.edgemac",
    "com.vivaldi.Vivaldi",
    "com.operasoftware.Opera",
    "company.thebrowser.Browser",
];

/// Frameworks that embed Chromium inside an app.
const EMBEDDED_CHROMIUM: &[&str] = &[
    "Electron Framework.framework",
    "Chromium Embedded Framework.framework",
];

/// True if the app bundle holds an embedded Chromium; `has` says whether a
/// framework of that name is in the app's Contents/Frameworks.
pub fn embedded_web_framework(has: &dyn Fn(&str) -> bool) -> bool {
    EMBEDDED_CHROMIUM.iter().any(|f| has(f))
}

/// M4: for never-show apps, notification banners, Stage Manager and
/// never-show windows, the element a hit-test or focus answers with: the app
/// and window title only, no names or text. None for anything else.
pub fn describe_private(
    pid: i32,
    bundle: &str,
    window_title: &str,
    never_show: &NeverShow,
) -> Option<Element> {
    let whole_app = hidden_whole_app(bundle, never_show);
    let blank = Element {
        id: element_id(pid, &[]),
        role: "AXWindow".into(),
        name: String::new(),
        frame: Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        },
        secure: false,
        enabled: true,
        app_bundle: bundle.to_string(),
        // A hidden app's titles are its content (a banner's message); a
        // never-show window keeps only the title the rules need.
        window_title: if whole_app {
            String::new()
        } else {
            window_title.to_string()
        },
        default_button: false,
        default_button_unknown: false,
    };
    (whole_app || never_show.hides(&blank)).then_some(blank)
}

/// R14: which switches to set before reading: None for ordinary apps;
/// `Some(true)` for Chromium (AXManualAccessibility and
/// AXEnhancedUserInterface); `Some(false)` for apps embedding Chromium
/// (Electron, CEF: AXManualAccessibility only).
pub fn web_switch(bundle: &str, embeds_chromium: bool) -> Option<bool> {
    if CHROMIUM.iter().any(|c| c.eq_ignore_ascii_case(bundle)) {
        Some(true)
    } else if embeds_chromium {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pikko_agent::computer::must_hide;

    /// A made-up tree: node i has `info[i]` and `kids[i]`; `None` info means
    /// the node doesn't answer.
    struct Fake {
        info: Vec<Option<NodeInfo>>,
        kids: Vec<Vec<usize>>,
        default_buttons: Vec<(usize, usize)>,
        unknown_defaults: Vec<usize>,
        window_ids: Vec<(usize, u32)>,
    }

    impl Tree for Fake {
        type Node = usize;
        fn read(&mut self, n: &usize) -> Option<(NodeInfo, Vec<usize>)> {
            Some((self.info[*n].clone()?, self.kids[*n].clone()))
        }
        fn default_button(&mut self, w: &usize) -> DefaultButton<usize> {
            if self.unknown_defaults.contains(w) {
                return DefaultButton::Unknown;
            }
            DefaultButton::Known(
                self.default_buttons
                    .iter()
                    .find(|(win, _)| win == w)
                    .map(|(_, b)| *b),
            )
        }
        fn window_number(&mut self, n: &usize) -> Option<u32> {
            self.window_ids
                .iter()
                .find(|(node, _)| node == n)
                .map(|(_, id)| *id)
        }
    }

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    fn node(role: &str, name: &str, frame: Rect) -> Option<NodeInfo> {
        Some(NodeInfo {
            role: role.into(),
            title: name.into(),
            name: name.into(),
            secure: role == "AXSecureTextField",
            frame: Some(frame),
            enabled: true,
        })
    }

    const SCREENS: &[Rect] = &[Rect {
        x: 0.0,
        y: 0.0,
        width: 1000.0,
        height: 800.0,
    }];

    fn ctx(ns: &NeverShow) -> AppCtx<'_> {
        AppCtx {
            pid: 7,
            bundle: "com.example.app",
            never_show: ns,
            screens: SCREENS,
            max_depth: 64,
            list: true,
        }
    }

    fn plenty() -> Budget {
        Budget {
            nodes_left: 10_000,
            deadline: None,
        }
    }

    /// Window 0 (frame W) holding a button, a password box and a group with text.
    fn window_tree() -> Fake {
        Fake {
            info: vec![
                node("AXWindow", "Mail", r(100.0, 100.0, 400.0, 300.0)),
                node("AXButton", "Send", r(110.0, 110.0, 50.0, 20.0)),
                node("AXSecureTextField", "", r(110.0, 140.0, 100.0, 20.0)),
                node("AXGroup", "", r(110.0, 170.0, 200.0, 50.0)),
                node("AXStaticText", "Hello", r(115.0, 175.0, 50.0, 20.0)),
            ],
            kids: vec![vec![1, 2, 3], vec![], vec![], vec![4], vec![]],
            default_buttons: vec![(0, 1)],
            unknown_defaults: vec![],
            window_ids: vec![],
        }
    }

    fn lw(pid: i32, number: u32, layer: i64, bounds: Rect) -> ListedWindow {
        ListedWindow {
            pid,
            number,
            layer,
            bounds,
            bundle: format!("com.example.app{pid}"),
            exe: format!("/Applications/App{pid}.app/Contents/MacOS/App{pid}"),
            alpha: 1.0,
        }
    }

    #[test]
    fn a_fully_read_window_lists_its_elements_and_is_complete() {
        let ns = NeverShow::default();
        let read = read_app(&mut window_tree(), &[0], &ctx(&ns), &mut plenty());
        let ids: Vec<&str> = read.elements.iter().map(|e| e.id.0.as_str()).collect();
        assert_eq!(ids, ["7:0", "7:0.0", "7:0.1", "7:0.2.0"]);
        assert!(
            read.elements[1].default_button,
            "Send is the window's default button"
        );
        assert!(read.elements[2].secure);
        assert!(
            read.elements
                .iter()
                .all(|e| e.window_title == "Mail" && e.app_bundle == "com.example.app")
        );
        assert_eq!(
            read.surfaces,
            vec![Surface {
                frame: Some(r(100.0, 100.0, 400.0, 300.0)),
                complete: true,
                window: None
            }]
        );
    }

    #[test]
    fn subtree_failure_hides_window() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        t.info[4] = None; // the text deep inside doesn't answer
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert_eq!(read.surfaces.len(), 1);
        assert!(
            !read.surfaces[0].complete,
            "a failure anywhere inside marks the window"
        );
        // Only password boxes survive from an unfinished window; it is hidden whole anyway.
        assert!(
            read.elements.iter().all(|e| e.secure),
            "{:?}",
            read.elements
        );
        let w = lw(7, 1, 0, r(100.0, 100.0, 400.0, 300.0));
        let hidden = hide_unread_windows(&[&w], &read.surfaces, &[]);
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].frame, w.bounds);
        assert!(hidden[0].secure);
    }

    #[test]
    fn depth_cut_hides_window() {
        let ns = NeverShow::default();
        let mut c = ctx(&ns);
        c.max_depth = 2; // window -> group, but the group's text is deeper
        let read = read_app(&mut window_tree(), &[0], &c, &mut plenty());
        assert!(!read.surfaces[0].complete, "a cut tree is not a read tree");
        // A tree that fits the depth is fine.
        c.max_depth = 3;
        assert!(read_app(&mut window_tree(), &[0], &c, &mut plenty()).surfaces[0].complete);
    }

    #[test]
    fn running_out_of_budget_hides_what_was_not_read() {
        let ns = NeverShow::default();
        let mut tight = Budget {
            nodes_left: 3,
            deadline: None,
        };
        let read = read_app(&mut window_tree(), &[0], &ctx(&ns), &mut tight);
        assert!(!read.surfaces[0].complete);
        let mut late = Budget {
            nodes_left: 10_000,
            deadline: Some(Instant::now() - std::time::Duration::from_secs(1)),
        };
        assert!(!read_app(&mut window_tree(), &[0], &ctx(&ns), &mut late).surfaces[0].complete);
    }

    #[test]
    fn a_password_box_without_a_place_hides_its_window() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        t.info[2].as_mut().unwrap().frame = None;
        assert!(!read_app(&mut t, &[0], &ctx(&ns), &mut plenty()).surfaces[0].complete);
    }

    #[test]
    fn off_screen_parts_are_skipped_without_failing() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        // The group scrolled far off screen; its child would not even answer.
        t.info[3].as_mut().unwrap().frame = Some(r(5000.0, 5000.0, 200.0, 50.0));
        t.info[4] = None;
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(read.surfaces[0].complete);
    }

    #[test]
    fn off_screen_container_does_not_skip_on_screen_children() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        // A group whose own frame says "far off screen", holding a text that is on screen
        // (apps give containers odd frames) and a secure box that is too.
        t.info[3].as_mut().unwrap().frame = Some(r(5000.0, 5000.0, 200.0, 50.0));
        t.info[4] = node("AXStaticText", "Hello", r(115.0, 175.0, 50.0, 20.0));
        t.info
            .push(node("AXSecureTextField", "", r(115.0, 200.0, 100.0, 20.0)));
        t.kids.push(vec![]);
        t.kids[3] = vec![4, 5];
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        let ids: Vec<&str> = read.elements.iter().map(|e| e.id.0.as_str()).collect();
        assert!(
            ids.contains(&"7:0.2.0"),
            "the on-screen text under it is listed: {ids:?}"
        );
        assert!(
            ids.contains(&"7:0.2.1"),
            "and so is the password box: {ids:?}"
        );
        assert!(read.surfaces[0].complete);
        // Children that are themselves off screen are still skipped.
        t.info[4].as_mut().unwrap().frame = Some(r(6000.0, 6000.0, 50.0, 20.0));
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(!read.elements.iter().any(|e| e.id.0 == "7:0.2.0"));
    }

    /// Window 0 holding a sheet 1 that holds an OK button 2 and a Delete button 3.
    fn sheet_tree() -> Fake {
        let frame = r(120.0, 120.0, 300.0, 150.0);
        Fake {
            info: vec![
                node("AXWindow", "Files", r(100.0, 100.0, 400.0, 300.0)),
                node("AXSheet", "", frame),
                node("AXButton", "Cancel", r(130.0, 230.0, 50.0, 20.0)),
                node("AXButton", "Delete", r(200.0, 230.0, 50.0, 20.0)),
                node("AXButton", "Help", r(110.0, 110.0, 50.0, 20.0)),
            ],
            kids: vec![vec![1, 4], vec![2, 3], vec![], vec![], vec![]],
            default_buttons: vec![(0, 4)],
            unknown_defaults: vec![],
            window_ids: vec![],
        }
    }

    #[test]
    fn sheet_without_readable_default_button_asks() {
        let ns = NeverShow::default();
        let by_name = |read: &AppRead, name: &str| {
            read.elements
                .iter()
                .find(|e| e.name == name)
                .unwrap()
                .clone()
        };

        // O-b: the sheet's own default button couldn't be read; Enter's effect inside it is unknown,
        // even though the window under it answered.
        let mut t = sheet_tree();
        t.unknown_defaults = vec![1];
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        for name in ["Cancel", "Delete"] {
            let e = by_name(&read, name);
            assert!(
                e.default_button_unknown,
                "{name} is in a sheet whose default is unknown"
            );
            assert!(!e.default_button);
        }
        let help = by_name(&read, "Help");
        assert!(
            !help.default_button_unknown,
            "the window's own parts are not affected"
        );
        assert!(
            help.default_button,
            "the window's default is still the window's"
        );

        // A sheet that answers is trusted for itself: its Delete is its default, not the window's Help.
        let mut t = sheet_tree();
        t.default_buttons = vec![(0, 4), (1, 3)];
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(by_name(&read, "Delete").default_button);
        assert!(
            by_name(&read, "Help").default_button,
            "the window keeps its own"
        );
        assert!(
            !by_name(&read, "Cancel").default_button
                && !by_name(&read, "Cancel").default_button_unknown
        );
        // The sheet keeps the window's title, so the title rules still see it.
        assert_eq!(by_name(&read, "Delete").window_title, "Files");
    }

    #[test]
    fn enter_or_space_with_focus_none_asks_first() {
        // N1: with nothing focused Enter or Space lands on the window's default button, so that
        // button must be in the list however it looks, or the session can't judge it.
        let ns = NeverShow::default();
        let mut t = window_tree();
        // A default button with no name and no useful size, which `worth_listing` would pass over
        // for being nameless, and one scrolled off screen.
        t.info.push(node("AXButton", "", r(110.0, 400.0, 0.0, 0.0)));
        t.kids.push(vec![]);
        t.kids[0] = vec![1, 2, 3, 5];
        t.default_buttons = vec![(0, 5)];
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        let defaults: Vec<&str> = read
            .elements
            .iter()
            .filter(|e| e.default_button)
            .map(|e| e.id.0.as_str())
            .collect();
        assert_eq!(defaults, ["7:0.3"], "the default button is always listed");

        // And one off screen entirely is listed too.
        t.info[5] = node("AXButton", "Delete", r(9000.0, 9000.0, 50.0, 20.0));
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(
            read.elements
                .iter()
                .any(|e| e.default_button && e.name == "Delete")
        );
    }

    #[test]
    fn empty_web_area_hides_window() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        t.info[3] = node("AXWebArea", "", r(110.0, 170.0, 200.0, 50.0));
        t.kids[3] = vec![];
        // Every app, not only the ones whose web content was switched on (N7).
        assert!(
            !read_app(&mut t, &[0], &ctx(&ns), &mut plenty()).surfaces[0].complete,
            "web content unread"
        );
        // With children it reads normally.
        t.kids[3] = vec![4];
        assert!(read_app(&mut t, &[0], &ctx(&ns), &mut plenty()).surfaces[0].complete);
    }

    #[test]
    fn a_private_window_is_listed_whole_and_not_read() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        t.info[1] = None; // would fail if it were read
        for title in ["Recettes — Navigation privée", "Private Browsing"] {
            t.info[0].as_mut().unwrap().title = title.into();
            let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
            assert!(read.surfaces[0].complete, "{title}");
            assert!(must_hide(&read.elements[0], &ns), "{title}");
        }
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert_eq!(read.elements.len(), 1);
        assert!(must_hide(&read.elements[0], &ns));
        assert_eq!(read.elements[0].name, "");
        assert!(read.surfaces[0].complete, "covered by its own element");
        // Without a frame it can't be covered, so its window is hidden from the window list.
        t.info[0].as_mut().unwrap().frame = None;
        assert!(!read_app(&mut t, &[0], &ctx(&ns), &mut plenty()).surfaces[0].complete);
    }

    #[test]
    fn nested_surfaces_are_recorded_and_unlisted_trees_keep_only_secrets() {
        let ns = NeverShow::default();
        // Menu bar 0 -> item 1 -> open menu 2 -> item 3.
        let mut t = Fake {
            info: vec![
                node("AXMenuBar", "", r(0.0, 0.0, 1000.0, 24.0)),
                node("AXMenuBarItem", "File", r(10.0, 0.0, 40.0, 24.0)),
                node("AXMenu", "", r(10.0, 24.0, 200.0, 300.0)),
                node("AXMenuItem", "New", r(10.0, 30.0, 200.0, 20.0)),
            ],
            kids: vec![vec![1], vec![2], vec![3], vec![]],
            default_buttons: vec![],
            unknown_defaults: vec![],
            window_ids: vec![],
        };
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(read.surfaces.contains(&Surface {
            frame: Some(r(10.0, 24.0, 200.0, 300.0)),
            complete: true,
            window: None
        }));
        assert!(read.surfaces.contains(&Surface {
            frame: Some(r(10.0, 0.0, 40.0, 24.0)),
            complete: true,
            window: None
        }));
        let mut c = ctx(&ns);
        c.list = false;
        assert!(
            read_app(&mut t, &[0], &c, &mut plenty())
                .elements
                .is_empty()
        );
    }

    #[test]
    fn unmatched_onscreen_window_hidden() {
        let read = vec![Surface {
            frame: Some(r(100.0, 100.0, 400.0, 300.0)),
            complete: true,
            window: None,
        }];
        let matched = lw(7, 1, 0, r(101.5, 99.0, 400.0, 301.0)); // within the slack
        let stray = lw(7, 2, 0, r(600.0, 100.0, 300.0, 200.0)); // no accessibility window at all
        let hidden = hide_unread_windows(&[&matched, &stray], &read, &[]);
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].id, window_id(7, 2));
        assert_eq!(hidden[0].frame, stray.bounds);
        assert_eq!(hidden[0].name, UNANSWERED_NAME);
        // An incomplete surface with the same frame doesn't count as a match.
        let unread = vec![Surface {
            frame: Some(r(100.0, 100.0, 400.0, 300.0)),
            complete: false,
            window: None,
        }];
        assert_eq!(hide_unread_windows(&[&matched], &unread, &[]).len(), 1);
        // Nor does a surface without a frame.
        let no_frame = vec![Surface {
            frame: None,
            complete: true,
            window: None,
        }];
        assert_eq!(hide_unread_windows(&[&matched], &no_frame, &[]).len(), 1);
    }

    #[test]
    fn status_level_popover_considered() {
        let me = 99;
        let all = vec![
            lw(7, 1, 0, r(100.0, 100.0, 400.0, 300.0)),
            lw(8, 2, 25, r(900.0, 0.0, 30.0, 24.0)), // a status item of a background app
            lw(8, 3, 101, r(850.0, 24.0, 300.0, 400.0)), // the popover it opened
            lw(9, 4, 20, r(0.0, 760.0, 1000.0, 40.0)), // the Dock
            lw(me, 5, 0, r(0.0, 0.0, 10.0, 10.0)),   // the helper itself
            ListedWindow {
                bundle: String::new(),
                exe: WINDOW_SERVER_EXE.into(),
                ..lw(1, 6, 24, r(0.0, 0.0, 1000.0, 24.0))
            },
        ];
        let check = windows_to_check(&all, me);
        let numbers: Vec<u32> = check.iter().map(|w| w.number).collect();
        assert_eq!(
            numbers,
            [1, 2, 3, 4],
            "every app and level, not ourselves or system chrome"
        );
        // The status item matched, the popover not: only the popover is hidden.
        let app8: Vec<&ListedWindow> = check.iter().copied().filter(|w| w.pid == 8).collect();
        let surfaces = vec![Surface {
            frame: Some(r(900.0, 0.0, 30.0, 24.0)),
            complete: true,
            window: None,
        }];
        let hidden = hide_unread_windows(&app8, &surfaces, &[]);
        assert_eq!(
            hidden.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
            vec![window_id(8, 3)]
        );
    }

    #[test]
    fn unresponsive_app_windows_are_hidden_whole() {
        let a = lw(10, 1, 0, r(0.0, 0.0, 300.0, 200.0));
        let b = lw(10, 3, 0, r(800.0, 20.0, 300.0, 200.0));
        let hidden = hide_unread_windows(&[&a, &b], &[], &[]);
        assert_eq!(
            hidden.len(),
            2,
            "both windows of the app that didn't answer"
        );
        for (e, w) in hidden.iter().zip([&a, &b]) {
            assert_eq!(e.id, window_id(w.pid, w.number));
            assert_eq!(e.frame, w.bounds, "covers the whole window");
            assert!(e.secure, "hidden like a password box");
            assert_eq!(e.role, "AXWindow");
            assert_eq!(e.app_bundle, w.bundle);
            assert!(must_hide(e, &NeverShow::default()));
        }
    }

    #[test]
    fn responsive_apps_windows_are_not_added() {
        let a = lw(10, 1, 0, r(0.0, 0.0, 300.0, 200.0));
        let surfaces = vec![Surface {
            frame: Some(a.bounds),
            complete: true,
            window: None,
        }];
        assert!(hide_unread_windows(&[&a], &surfaces, &[]).is_empty());
        assert!(hide_unread_windows(&[], &[], &[]).is_empty());
    }

    #[test]
    fn stage_manager_notifications_and_never_show_are_hidden_whole() {
        let ns = NeverShow::from_toml("bundle_ids = [\"com.example.vault\"]").unwrap();
        for b in [
            "com.apple.WindowManager",
            "com.apple.notificationcenterui",
            "com.1password.1password",
            "com.example.vault",
        ] {
            assert!(hidden_whole_app(b, &ns), "{b}");
        }
        assert!(!hidden_whole_app("com.apple.Safari", &ns));
        // By name too: the X11 class or desktop id an app's package uses.
        for b in [
            "Bitwarden",
            "bitwarden",
            "1Password",
            "keepassxc",
            "KeePass2",
        ] {
            assert!(hidden_whole_app(b, &ns), "{b}");
        }
        assert!(!hidden_whole_app("", &ns));
        let thumb = lw(5, 1, 0, r(0.0, 200.0, 120.0, 90.0));
        let hidden = hide_whole(&[&thumb], "Stage Manager");
        assert!(
            hidden[0].secure
                && hidden[0].frame == thumb.bounds
                && hidden[0].name == "Stage Manager"
        );
    }

    #[test]
    fn system_chrome_is_the_window_server_and_login_overlays() {
        let ws = ListedWindow {
            bundle: String::new(),
            exe: WINDOW_SERVER_EXE.into(),
            ..lw(1, 1, 24, r(0.0, 0.0, 1000.0, 24.0))
        };
        let login = ListedWindow {
            bundle: "com.apple.loginwindow".into(),
            exe: "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow".into(),
            ..lw(2, 2, 2001, r(-15000.0, -15000.0, 30000.0, 30000.0))
        };
        assert!(system_chrome(&ws));
        assert!(system_chrome(&login));
        assert!(!system_chrome(&lw(3, 3, 25, r(0.0, 0.0, 30.0, 24.0))));
        // M1: by executable, never by name or bundle id.
        let impostor = ListedWindow {
            bundle: "com.apple.loginwindow".into(),
            exe: "/Users/me/Downloads/loginwindow".into(),
            ..lw(4, 4, 0, r(0.0, 0.0, 500.0, 500.0))
        };
        assert!(
            !system_chrome(&impostor),
            "a program merely calling itself loginwindow"
        );
        let unknown = ListedWindow {
            bundle: String::new(),
            exe: String::new(),
            ..lw(5, 5, 24, r(0.0, 0.0, 10.0, 10.0))
        };
        assert!(
            !system_chrome(&unknown),
            "an unreadable owner is checked, not waved through"
        );
    }

    #[test]
    fn bundle_less_app_windows_are_checked() {
        // java -jar, Mono, Wine and bare binaries have no bundle id.
        let java = ListedWindow {
            bundle: String::new(),
            exe: "/usr/bin/java".into(),
            ..lw(40, 1, 0, r(50.0, 50.0, 600.0, 400.0))
        };
        assert!(
            !system_chrome(&java),
            "an empty bundle is not the window server"
        );
        assert_eq!(windows_to_check(std::slice::from_ref(&java), 99).len(), 1);
        // If it doesn't answer accessibility, it is hidden like any app.
        assert_eq!(hide_unread_windows(&[&java], &[], &[]).len(), 1);
    }

    #[test]
    fn invisible_windows_need_no_match() {
        let ns = NeverShow::default();
        let clear = ListedWindow {
            alpha: 0.0,
            ..lw(5, 1, 0, r(0.0, 0.0, 1000.0, 800.0))
        };
        let faint = ListedWindow {
            alpha: 0.2,
            ..lw(5, 2, 0, r(0.0, 0.0, 100.0, 80.0))
        };
        let acc = reconcile(&[], &[&clear, &faint], &ns);
        assert_eq!(
            acc.must_match.iter().map(|w| w.number).collect::<Vec<_>>(),
            [2],
            "only fully clear windows are skipped"
        );
        assert!(acc.hide.is_empty());
    }

    #[test]
    fn fading_never_show_window_stays_hidden() {
        let ns = NeverShow::default();
        let vault = ListedWindow {
            alpha: 0.0,
            bundle: "com.1password.1password".into(),
            ..lw(6, 1, 0, r(0.0, 0.0, 600.0, 400.0))
        };
        let banner = ListedWindow {
            alpha: 0.0,
            bundle: "com.apple.notificationcenterui".into(),
            ..lw(7, 2, 23, r(700.0, 40.0, 300.0, 80.0))
        };
        let acc = reconcile(&[], &[&vault, &banner], &ns);
        assert_eq!(
            acc.hide.iter().map(|w| w.number).collect::<Vec<_>>(),
            [1, 2],
            "covered at any alpha"
        );
        assert!(acc.must_match.is_empty(), "never read");
        // An ordinary window that was visible in the picture but has faded to
        // alpha 0 by the listing must still be read or hidden.
        let at_capture = lw(8, 3, 0, r(100.0, 100.0, 300.0, 200.0));
        let faded = ListedWindow {
            alpha: 0.0,
            ..at_capture.clone()
        };
        let acc = reconcile(&[&at_capture], &[&faded], &ns);
        assert_eq!(
            acc.must_match.iter().map(|w| w.number).collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn window_visible_at_capture_is_hidden_if_gone_at_listing() {
        let ns = NeverShow::default();
        let stays = lw(8, 1, 0, r(0.0, 0.0, 300.0, 200.0));
        let closed = lw(8, 2, 0, r(400.0, 0.0, 300.0, 200.0));
        let moved_then = lw(9, 3, 0, r(0.0, 300.0, 300.0, 200.0));
        let moved_now = ListedWindow {
            bounds: r(500.0, 300.0, 300.0, 200.0),
            ..moved_then.clone()
        };
        let opened = lw(9, 4, 0, r(800.0, 0.0, 100.0, 100.0));
        let clear_then = ListedWindow {
            alpha: 0.0,
            ..lw(9, 5, 0, r(0.0, 600.0, 50.0, 50.0))
        };
        let acc = reconcile(
            &[&stays, &closed, &moved_then, &clear_then],
            &[&stays, &moved_now, &opened],
            &ns,
        );
        let numbers = |v: &[ListedWindow]| v.iter().map(|w| w.number).collect::<Vec<_>>();
        assert_eq!(numbers(&acc.must_match), [1, 3, 4]);
        // The closed window is hidden where the picture showed it; the moved
        // one is read where it is now and hidden where it was.
        assert_eq!(acc.hide, vec![closed.clone(), moved_then.clone()]);
        // A never-show window that closed since the picture is still covered.
        let vault = ListedWindow {
            bundle: "com.1password.1password".into(),
            ..lw(6, 9, 0, r(0.0, 0.0, 600.0, 400.0))
        };
        let acc = reconcile(&[&vault], &[], &ns);
        assert_eq!(acc.hide, vec![vault]);
    }

    #[test]
    fn default_button_error_is_unknown_not_none() {
        let ns = NeverShow::default();
        let mut t = window_tree();
        t.default_buttons.clear();
        t.unknown_defaults = vec![0];
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(!read.elements.is_empty());
        for e in &read.elements {
            assert!(
                !e.default_button,
                "{}: nothing is claimed as the default",
                e.id.0
            );
            assert!(
                e.default_button_unknown,
                "{}: but Enter's effect is unknown",
                e.id.0
            );
        }
        // A window that answered "no default button" is not unknown.
        t.unknown_defaults.clear();
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(
            read.elements
                .iter()
                .all(|e| !e.default_button_unknown && !e.default_button)
        );
    }

    #[test]
    fn foreign_numbered_surface_is_not_a_frame_match() {
        let frame = r(0.0, 25.0, 800.0, 600.0);
        let w = lw(7, 1, 0, frame);
        // A read surface numbered as some other window that is on screen.
        let theirs = vec![Surface {
            frame: Some(frame),
            complete: true,
            window: Some(42),
        }];
        assert_eq!(
            hide_unread_windows(&[&w], &theirs, &[1, 42]).len(),
            1,
            "another window's read can't clear this one"
        );
        // A number that is on no screen (the menu bar's) can still match by frame.
        assert!(hide_unread_windows(&[&w], &theirs, &[1]).is_empty());
    }

    #[test]
    fn same_frame_windows_need_their_own_read() {
        let frame = r(0.0, 25.0, 1000.0, 775.0);
        let (front, back) = (lw(7, 1, 0, frame), lw(7, 2, 0, frame));
        // By window number: each window answers for itself.
        let numbered = vec![
            Surface {
                frame: Some(frame),
                complete: false,
                window: Some(1),
            },
            Surface {
                frame: Some(frame),
                complete: true,
                window: Some(2),
            },
        ];
        let hidden = hide_unread_windows(&[&front, &back], &numbered, &[]);
        assert_eq!(
            hidden.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
            vec![window_id(7, 1)]
        );
        // By frame: one complete read can't clear two windows...
        let one = vec![Surface {
            frame: Some(frame),
            complete: true,
            window: None,
        }];
        assert_eq!(hide_unread_windows(&[&front, &back], &one, &[]).len(), 2);
        // ...and an incomplete read in the group hides the whole group.
        let mixed = vec![
            Surface {
                frame: Some(frame),
                complete: true,
                window: None,
            },
            Surface {
                frame: Some(frame),
                complete: false,
                window: None,
            },
        ];
        assert_eq!(hide_unread_windows(&[&front, &back], &mixed, &[]).len(), 2);
        let both = vec![
            Surface {
                frame: Some(frame),
                complete: true,
                window: None,
            },
            Surface {
                frame: Some(frame),
                complete: true,
                window: None,
            },
        ];
        assert!(hide_unread_windows(&[&front, &back], &both, &[]).is_empty());
        // A number for some other window (the menu bar) falls back to the frame.
        let foreign = vec![Surface {
            frame: Some(frame),
            complete: true,
            window: Some(555),
        }];
        assert!(hide_unread_windows(&[&front], &foreign, &[]).is_empty());
    }

    #[test]
    fn complete_sheet_does_not_clear_incomplete_parent() {
        let ns = NeverShow::default();
        // Window 0 holds a sheet 1 (same frame, fully read) and a text 2 that fails.
        let frame = r(100.0, 100.0, 400.0, 300.0);
        let mut t = Fake {
            info: vec![
                node("AXWindow", "Doc", frame),
                node("AXSheet", "", frame),
                None,
            ],
            kids: vec![vec![1, 2], vec![], vec![]],
            default_buttons: vec![],
            unknown_defaults: vec![],
            window_ids: vec![],
        };
        let read = read_app(&mut t, &[0], &ctx(&ns), &mut plenty());
        assert!(
            read.surfaces.iter().all(|s| !s.complete),
            "nothing inside an unread window counts: {:?}",
            read.surfaces
        );
        let w = lw(7, 1, 0, frame);
        assert_eq!(hide_unread_windows(&[&w], &read.surfaces, &[]).len(), 1);
    }

    #[test]
    fn private_apps_answer_hit_tests_without_names() {
        let ns = NeverShow::default();
        for bundle in [
            "com.apple.notificationcenterui",
            "com.1password.1password",
            "com.apple.WindowManager",
        ] {
            let e = describe_private(9, bundle, "Message from Sam: the code is 4417", &ns)
                .expect(bundle);
            assert_eq!(e.name, "", "{bundle}");
            assert_eq!(e.window_title, "", "{bundle}: no banner or window text");
            assert_eq!(e.app_bundle, bundle);
        }
        // A private window in another language, as the Mac's hit test sees it.
        for title in [
            "Recettes - Google Chrome (Navigation privée)",
            "レシピ、プライベートブラウズ",
        ] {
            let e = describe_private(9, "com.apple.Safari", title, &ns).expect(title);
            assert_eq!(e.name, "", "{title}");
        }
        for title in ["Recettes - Google Chrome", "レシピ"] {
            assert_eq!(describe_private(9, "com.apple.Safari", title, &ns), None);
        }
        // A never-show window in an ordinary app keeps only the title the rules need.
        let e = describe_private(9, "com.apple.Safari", "Private Browsing", &ns).unwrap();
        assert_eq!(
            (e.name.as_str(), e.window_title.as_str()),
            ("", "Private Browsing")
        );
        assert!(ns.hides(&e));
        assert_eq!(describe_private(9, "com.apple.Safari", "Inbox", &ns), None);
    }

    #[test]
    fn embedded_chromium_is_spotted_by_framework() {
        assert!(embedded_web_framework(
            &|f| f == "Electron Framework.framework"
        ));
        assert!(embedded_web_framework(
            &|f| f == "Chromium Embedded Framework.framework"
        ));
        assert!(!embedded_web_framework(&|_| false));
        assert_eq!(web_switch("com.spotify.client", true), Some(false));
    }

    #[test]
    fn chromium_and_electron_get_web_content_switched_on() {
        assert_eq!(web_switch("com.google.Chrome", false), Some(true));
        assert_eq!(web_switch("com.brave.Browser", false), Some(true));
        assert_eq!(web_switch("com.hnc.Discord", true), Some(false), "Electron");
        assert_eq!(web_switch("com.apple.Safari", false), None);
    }
}
