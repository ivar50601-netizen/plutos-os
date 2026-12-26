//! Which windows one read of the desktop covers, and which accessibility app
//! draws each: the rules `elements::collect` (the screenshot loop) and the
//! PAP bridge (`crate::pap::bridge`) share, so both hide the same windows.
//!
//! - Minimised windows are not on screen and are left out.
//! - Never-show windows (by app id or by title) are hidden whole before
//!   anything is asked of the bus.
//! - A window no accessibility app matches, or every window when the bus
//!   can't be reached, is unmatched: hidden whole.
//! - A matched app whose root doesn't answer has no roots: its windows are
//!   hidden whole too.
//! - Of a matched app's top-level accessibility windows, only those drawn
//!   as one of its readable compositor windows are walked
//!   (`paired_roots`): paired by the object the compositor names, else by
//!   frame, never by title alone. One process can draw a never-show window
//!   beside ordinary ones (Plutos Browser's private and fill windows), and
//!   the bus shows them all as one app; the never-show one is never walked,
//!   whatever its title says.

use std::time::Duration;

use pikko_agent::computer::{Element, ElementId, NeverShow};

use super::atspi::{AtspiApp, AtspiRead, AtspiTree, NodeRef};
use super::windows::{CompWindow, Match, match_windows};
use crate::walk::{Tree, close, hidden_whole_app};

/// Most nodes the walker looks at in one read.
pub const NODE_BUDGET: usize = 20_000;
/// Longest one read's walk may take.
pub const READ_TIME: Duration = Duration::from_secs(5);
/// Deepest the walker goes; a deeper tree is not read completely.
pub const MAX_DEPTH: usize = 64;

/// A window the never-show list hides whole, by app id or by title.
pub fn private(w: &CompWindow, never_show: &NeverShow) -> bool {
    let probe = Element {
        id: ElementId(String::new()),
        role: "AXWindow".into(),
        name: String::new(),
        frame: w.rect,
        secure: true,
        enabled: true,
        app_bundle: w.app_id.clone(),
        window_title: w.title.clone(),
        default_button: false,
        default_button_unknown: false,
    };
    hidden_whole_app(&w.app_id, never_show) || never_show.hides(&probe)
}

/// What one read covers, before any window's tree is walked.
#[derive(Debug, Default)]
pub struct ReadPlan {
    /// The windows that are on screen (not minimised), in the order given.
    pub on_screen: Vec<CompWindow>,
    /// Never-show windows (`CompWindow::id`).
    pub private: Vec<u32>,
    /// Windows no app was matched to, or all of them without a bus.
    pub unmatched: Vec<u32>,
    /// The apps on the bus.
    pub apps: Vec<AtspiApp>,
    /// Each matched window and its app's index in `apps`.
    pub matched: Vec<Match>,
    /// `roots[i]`: app `i`'s top-level children; None if it didn't answer or
    /// has no matched window.
    pub roots: Vec<Option<Vec<NodeRef>>>,
}

impl ReadPlan {
    /// The matched apps, the front window's first, then the rest front to
    /// back.
    pub fn app_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = Vec::new();
        for m in &self.matched {
            if !order.contains(&m.app) {
                order.push(m.app);
            }
        }
        order
    }

    /// App `app`'s matched windows, front to back.
    pub fn windows_of(&self, app: usize) -> Vec<&CompWindow> {
        self.matched
            .iter()
            .filter(|m| m.app == app)
            .filter_map(|m| self.on_screen.iter().find(|w| w.id == m.window))
            .collect()
    }
}

/// Starts a read of `windows` and plans it: sorts the on-screen windows into
/// never-show, unmatched and matched, and reads each matched app's roots.
/// `detail` makes the read ask for what the PAP bridge needs too
/// (`AtspiRead::set_detail`). `tree` is None when the accessibility bus
/// can't be reached.
pub fn plan<R: AtspiRead>(
    tree: Option<&mut AtspiTree<R>>,
    windows: &[CompWindow],
    never_show: &NeverShow,
    scope: &dyn Fn(i32) -> Option<String>,
    detail: bool,
) -> ReadPlan {
    let on_screen: Vec<CompWindow> = windows.iter().filter(|w| !w.minimised()).cloned().collect();
    let (private_windows, readable): (Vec<&CompWindow>, Vec<&CompWindow>) =
        on_screen.iter().partition(|w| private(w, never_show));
    let mut out = ReadPlan {
        private: private_windows.iter().map(|w| w.id).collect(),
        ..ReadPlan::default()
    };
    let readable: Vec<CompWindow> = readable.into_iter().cloned().collect();
    let all_unmatched =
        |out: &mut ReadPlan| out.unmatched = readable.iter().map(|w| w.id).collect();
    match tree {
        None => all_unmatched(&mut out),
        Some(tree) => {
            tree.begin_read(windows.to_vec());
            tree.set_detail(detail);
            match tree.apps() {
                None => all_unmatched(&mut out),
                Some(apps) => {
                    let (matched, unmatched) = match_windows(&readable, &apps, scope);
                    out.unmatched = unmatched;
                    out.matched = matched;
                    out.roots = vec![None; apps.len()];
                    out.apps = apps;
                    for ai in out.app_order() {
                        out.roots[ai] = tree.read(&out.apps[ai].root).map(|(_, kids)| kids);
                    }
                }
            }
        }
    }
    out.on_screen = on_screen;
    out
}

/// The one root of `roots` that is the accessibility window drawn as `win`:
/// a window or dialog whose screen frame is `win`'s within `FRAME_SLACK`.
/// When the compositor says which object `win` is (GTK tells it, Task 41),
/// that root and no other; else, if several fit, the one titled as `win`
/// is. None if there is none or more than one.
pub fn window_root<R: AtspiRead>(
    tree: &mut AtspiTree<R>,
    roots: &[NodeRef],
    win: &CompWindow,
) -> Option<NodeRef> {
    let fits_win = |tree: &mut AtspiTree<R>, r: &NodeRef| {
        tree.read(r).is_some_and(|(info, _)| {
            matches!(info.role.as_str(), "AXWindow" | "AXSheet")
                && info.frame.is_some_and(|f| close(&f, &win.rect))
        })
    };
    if let Some(own) = tree.window_ref(win.id).cloned() {
        return (roots.contains(&own) && fits_win(tree, &own)).then_some(own);
    }
    let mut fits: Vec<&NodeRef> = Vec::new();
    for r in roots {
        let Some((info, _)) = tree.read(r) else {
            continue;
        };
        let window = matches!(info.role.as_str(), "AXWindow" | "AXSheet");
        if window && info.frame.is_some_and(|f| close(&f, &win.rect)) {
            fits.push(r);
        }
    }
    if fits.len() > 1 {
        fits.retain(|r| tree.cached(r).is_some_and(|raw| raw.name == win.title));
    }
    match fits.as_slice() {
        [one] => Some((*one).clone()),
        _ => None,
    }
}

/// The roots of an app (its top-level children, `roots`) that are walked:
/// each the accessibility window of exactly one of `windows`, the app's
/// readable compositor windows (`window_root`), with its index among
/// `roots`, in their order. Left out: a root no readable window is drawn as
/// (a never-show window of the same process, whatever its title); one two
/// windows are both drawn as, since which is which can't be told; and one
/// that is the accessibility window of any of `hidden`, the never-show
/// windows of the same process, even if a readable window seems drawn as it
/// too. A readable window left without a root has no read surface, so it is
/// hidden whole.
pub fn paired_roots<R: AtspiRead>(
    tree: &mut AtspiTree<R>,
    roots: &[NodeRef],
    windows: &[&CompWindow],
    hidden: &[&CompWindow],
) -> Vec<(usize, NodeRef)> {
    let found: Vec<NodeRef> = windows
        .iter()
        .filter_map(|w| window_root(tree, roots, w))
        .collect();
    let never: Vec<NodeRef> = hidden
        .iter()
        .filter_map(|w| window_root(tree, roots, w))
        .collect();
    roots
        .iter()
        .enumerate()
        .filter(|(_, r)| found.iter().filter(|f| f == r).count() == 1 && !never.contains(*r))
        .map(|(i, r)| (i, r.clone()))
        .collect()
}

impl ReadPlan {
    /// The never-show windows on screen that process `pid` draws.
    pub fn private_of(&self, pid: i32) -> Vec<&CompWindow> {
        self.on_screen
            .iter()
            .filter(|w| w.pid == pid && self.private.contains(&w.id))
            .collect()
    }
}
