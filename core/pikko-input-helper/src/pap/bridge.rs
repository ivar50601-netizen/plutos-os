//! The AT-SPI bridge (stage 1): each compositor window's AT-SPI tree as PAP
//! nodes, for apps without a PAP provider of their own.
//!
//! The bridge decides nothing about what may be seen on its own: it reads
//! through the same plan (`read_plan`) and walker (`walk::read_roots`) as the
//! screenshot loop, so a window is hidden whole in exactly the cases
//! `elements::collect` hides it (never-show, unmatched, not read
//! completely). Only then does it turn what that read saw into nodes; it
//! asks the bus for nothing the walker didn't.
//!
//! Mapping:
//! - roles are AccessKit roles (`pap_role`); an unknown one is `Unknown`
//!   with the AT-SPI role name in `role_raw`;
//! - `accessible_id` is the key, the window-relative extents the bounds;
//! - states: `sensitive` (or `enabled`) is `ENABLED`, `busy` is `BUSY`, a
//!   password field or the `secure` state is `SECURE` with no value, and
//!   extents outside the window are `OFFSCREEN`. A text field with a
//!   password field one or two levels below it is `SECURE` too; anything
//!   else there has no value and no `set_value`, and is `SECURE` only when
//!   that password field isn't read with a box of its own (#733). The
//!   bridge never sets `HIDDEN`: the desktop tree (Task 4) sets it on
//!   hidden-whole windows;
//! - actions: `click`, `press` and `activate` are `press` (1), `expand or
//!   contract` is `expand` (5) or, on an expanded node, `collapse` (6), and
//!   `focus` is `focus` (2); any other action is dropped. A field whose text
//!   can be set, and a slider, spin button or dial, also have `focus` and
//!   `set_value` (3), unless secure (Task 41).
//!
//! Browsers' pages (Task 44a). In a browser's window (`pap_tree::is_browser`,
//! by the window's app id or its unit's) each document's address is read
//! (`DocURL` or `URI`, `Raw::doc_url`) and only its site leaves the helper:
//! - a top-level page carries its site (`Node::site`); it is read only when
//!   the session's site rights (`BridgeCtx::sites`) give that site `see`.
//!   Otherwise (no rights yet, a no, a never-show site, no address, not
//!   https) it is one closed node: `HIDDEN`, its site when it has one (none
//!   for a never-show site), no name and nothing under it. Its title goes
//!   too, from every name in the window that shows it (the window, its tab),
//!   and so does its host from every name and value (the address bar).
//!   Without `see text` for its site, nothing in it has a value;
//! - a document inside a page that is another site's (an ad, a payment
//!   form, a sign-in), or has none, is one closed node named for its site
//!   ("Part of this page belongs to ads.example.net"); a yes to the page is
//!   never a yes to it. One of the page's own site is read as the page.
//! - Nothing of a closed document is read into the tree, and the full
//!   address is never sent or logged.
//! - A page the browser's add-on sends a tree of (Task 44c, `browser`) is
//!   not walked: the page's node is kept, and the desktop puts the add-on's
//!   tree under it ([`BridgeCtx::placed`]). Only when exactly one of the
//!   browser's own documents ([`DocOffer`]: its process, the tab shown,
//!   with a tree) has the very address the page has on the accessibility
//!   bus, and only one window of that browser shows a page at that address.
//!   Otherwise (two windows fit, or none, or the address differs) the
//!   bridge reads the page as before.
//!
//! - An open page is a site that isn't ours, and gets the add-on's
//!   secrecy (Task 44g, design 6.2 and 6.5), failing closed:
//!   - a field is secure (no value, no `set_value`) when its role, states,
//!     `text-input-type`, autocomplete, name, description, placeholder, id,
//!     or the words around it (its parent's own text and name, the words
//!     just before it) name a password or another secret, or a card or bank
//!     field (`pap_tree::names_secret`, the add-on's list), or its value is
//!     a card number; the reader remembers it for the session
//!     (`AtspiTree::mark_secure`);
//!   - a paragraph's, label's, heading's, cell's or other part's words are
//!     its value, as a field's text is, so the site's text right and the
//!     card rule cover them. Its name on the bus (hover text, a label's
//!     whole subtree with its field's text) is never sent. Its words are
//!     read as drawn (`AtspiRead::words_drawn`): word by word, cut where
//!     the text attributes change, dropped where they hide it, and kept
//!     only where this read's picture of the screen (the compositor's
//!     masked copy, ADR-0036) shows letters across the word's own box,
//!     inside the page and the window and under nothing else
//!     ([`super::ink`]). No picture, no words; a plain box's ("section")
//!     never;
//!   - a control's name that isn't what it shows is marked "the screen
//!     shows"; a control or picture showing no words, whose name the page
//!     doesn't show, "not shown on screen"; any other part's name the page
//!     doesn't show goes, and no description is sent; no name or value
//!     holds a secure field's value, a field's name holds no field's
//!     value, and card numbers are hidden.
//!
//! The output is capped (`Caps`), so agentd's mirror never refuses it: a
//! node that would pass a cap is left out with everything under it, and its
//! parent's `row_count` says how many children it really has, the way
//! `pap_schema::split_snapshot` marks a cut.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use pap_tree::{
    Action, MARK_CLOSE, MARK_OPEN, Node, NodeValue, RectI, Role, Site, States, card_autocomplete,
    closed_frame_name, hide_card_numbers, is_browser, is_control, names_card_field, names_secret,
};
use pikko_agent::computer::pap::SettleView;
use pikko_agent::computer::{NeverShow, Rect};

use super::ids::{IdAlloc, SourceKey};
use super::ink::{Ink, contains, overlaps};
use super::sources::SourceRef;
use crate::logic::window_id;
use crate::pikko::atspi::{
    AtspiRead, AtspiTree, Drawn, NodeRef, Raw, is_document_role, is_secure, word_role,
};
use crate::pikko::atspi_roles::translate_role_with_states;
use crate::pikko::read_plan::{
    MAX_DEPTH, NODE_BUDGET, READ_TIME, paired_roots, plan, private, window_root,
};
use crate::pikko::windows::{CompWindow, to_listed};
use crate::walk::{AppCtx, Budget, ListedWindow, UNANSWERED_NAME, hide_unread_windows, read_roots};

/// One look at what the bridge reads (Task 29): what the model would read
/// of it (the windows, the focus and the focused window, as agentd's
/// settle compared them) and whether a node there has `busy`.
#[derive(Debug, Clone)]
pub struct Glance {
    pub view: SettleView,
    pub busy: bool,
}

/// The settle guess for apps the bridge reads (Task 29). They send no
/// frames and no settle signal, so the helper looks at them every
/// `settle_ms` (`PapConfig`, F28) while a wait needs the screen settled. A
/// node with `busy` is busy, and a look that differs from the one before
/// is a change, which a wait counts as a frame: so `settled <ms>`, for any
/// `ms` of at least `settle_ms`, holds only after two equal looks
/// `settle_ms` apart with nothing busy.
#[derive(Debug, Clone)]
pub struct SettleGuess {
    every: Duration,
    /// The last look (None inside: nothing the bridge reads was there).
    last: Option<Option<Glance>>,
    changes: u64,
    next: Option<Instant>,
}

impl SettleGuess {
    pub fn new(settle_ms: u32) -> SettleGuess {
        SettleGuess {
            every: Duration::from_millis(u64::from(settle_ms.max(1))),
            last: None,
            changes: 0,
            next: None,
        }
    }

    /// Whether it is time to look (at once, for the first look).
    pub fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|n| now >= n)
    }

    /// When the next look is due; None before the first.
    pub fn next_at(&self) -> Option<Instant> {
        self.next
    }

    /// What a look at `now` saw.
    pub fn look(&mut self, g: Option<Glance>, now: Instant) {
        let changed = match (&self.last, &g) {
            (None, _) | (Some(None), None) => false,
            (Some(Some(a)), Some(b)) => a.busy != b.busy || b.view.differs(&a.view),
            (Some(_), _) => true,
        };
        if changed {
            self.changes += 1;
        }
        self.last = Some(g);
        self.next = Some(now + self.every);
    }

    /// How many looks differed from the one before.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Whether the last look saw a busy node.
    pub fn busy(&self) -> bool {
        matches!(&self.last, Some(Some(g)) if g.busy)
    }
}

/// The standard verbs' fixed indices (`pap-v1.proto`, `Activated.action`).
pub const VERB_PRESS: u32 = 1;
pub const VERB_FOCUS: u32 = 2;
pub const VERB_SET_VALUE: u32 = 3;
pub const VERB_EXPAND: u32 = 5;
pub const VERB_COLLAPSE: u32 = 6;

/// Left for the desktop tree's own nodes (the root, window nodes, protected
/// panes) when the bridge's output fills a response.
pub const RESERVED_NODES: usize = 1_024;
pub const RESERVED_STRINGS: usize = 1_024;
pub const RESERVED_STRING_BYTES: usize = 256 * 1024;

/// What a node costs the byte cap besides its strings, value and actions:
/// about what it costs agentd's mirror (`pap_tree`'s per-node overhead plus
/// its entry in its parent's children).
const NODE_COST: usize = 320 + 8;

/// Why a window is hidden whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// A never-show app or title. Nothing of it was read.
    NeverShow,
    /// No accessibility app matches it (or the bus can't be reached).
    Unmatched,
    /// Its app didn't answer, it wasn't read completely, it can't be told
    /// apart from another window, or the response is full.
    Unread,
}

impl Hidden {
    /// The window node's name: `""` for never-show, else today's
    /// `UNANSWERED_NAME`. The title is never used.
    pub fn name(self) -> &'static str {
        match self {
            Hidden::NeverShow => "",
            Hidden::Unmatched | Hidden::Unread => UNANSWERED_NAME,
        }
    }
}

/// One window's answer.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeRead {
    /// The window's nodes, the window node first (role `Window`), then the
    /// rest breadth first. Bounds are window-relative.
    Read(Vec<Node>, u64),
    HiddenWhole {
        reason: Hidden,
    },
}

fn hidden(reason: Hidden) -> BridgeRead {
    BridgeRead::HiddenWhole { reason }
}

/// The bridge's output limits for one response (every window together),
/// below what agentd's mirror and string table accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    /// Nodes, every window together.
    pub nodes: usize,
    /// Nodes of one window.
    pub window_nodes: usize,
    /// Bytes, costed about as the mirror costs them.
    pub bytes: usize,
    /// Distinct strings (names, descriptions, keys, raw roles).
    pub strings: usize,
    /// Bytes of those strings.
    pub string_bytes: usize,
}

impl Caps {
    /// The limits for a desktop response, with room left for the desktop
    /// tree's own nodes and strings.
    pub fn desktop() -> Caps {
        Caps {
            nodes: pap_tree::MAX_NODES - RESERVED_NODES,
            window_nodes: NODE_BUDGET,
            bytes: pap_tree::MAX_TREE_BYTES / 2,
            strings: pap_schema::MAX_STRINGS - RESERVED_STRINGS,
            string_bytes: pap_schema::MAX_STRING_TABLE_BYTES - RESERVED_STRING_BYTES,
        }
    }
}

/// What one response has used of its caps, and the AT-SPI objects it holds
/// (each at most once, so no id is in it twice). The logs let a window that
/// ends up hidden give back what it took (`Mark`, `rollback`).
#[derive(Debug, Default)]
struct Used {
    nodes: usize,
    /// Action descriptors (native sources' app verbs).
    actions: usize,
    bytes: usize,
    strings: HashSet<String>,
    string_bytes: usize,
    seen: HashSet<NodeRef>,
    string_log: Vec<String>,
    seen_log: Vec<NodeRef>,
}

/// Where `Used` stood before a window was built.
#[derive(Debug, Clone, Copy)]
struct Mark {
    nodes: usize,
    bytes: usize,
    string_bytes: usize,
    strings: usize,
    seen: usize,
}

impl Used {
    fn mark(&self) -> Mark {
        Mark {
            nodes: self.nodes,
            bytes: self.bytes,
            string_bytes: self.string_bytes,
            strings: self.string_log.len(),
            seen: self.seen_log.len(),
        }
    }

    fn rollback(&mut self, m: Mark) {
        self.nodes = m.nodes;
        self.bytes = m.bytes;
        self.string_bytes = m.string_bytes;
        for s in self.string_log.drain(m.strings..) {
            self.strings.remove(&s);
        }
        for n in self.seen_log.drain(m.seen..) {
            self.seen.remove(&n);
        }
    }

    fn see(&mut self, n: &NodeRef) {
        if self.seen.insert(n.clone()) {
            self.seen_log.push(n.clone());
        }
    }
}

/// What one read needs besides the tree: the rules, the walker's budget
/// and the output caps, shared by every window of the read.
pub struct BridgeCtx<'a> {
    pub never_show: &'a NeverShow,
    pub screens: &'a [Rect],
    pub budget: Budget,
    pub caps: Caps,
    used: Used,
    /// The AT-SPI window object each read window was read from (Task 41:
    /// an action checks its node is still inside it).
    pub roots: HashMap<u32, NodeRef>,
    /// The sites' rights the session decided (Task 44a), by site: a page
    /// whose site has no `see` here is closed. None: no page is read.
    pub sites: Option<&'a HashMap<String, u8>>,
    /// The windows (compositor ids) whose app is a browser.
    browsers: HashSet<u32>,
    /// The browsers' documents that may be placed (Task 44c).
    pub docs: Vec<DocOffer>,
    /// Each screen's device scale, by output name, as the compositor says.
    pub scales: HashMap<String, f64>,
    /// The pages this read placed a document at, by compositor window.
    pub placed: HashMap<u32, Vec<Placed>>,
    /// The addresses of the pages shown in the windows of the app being
    /// read, and how many show each.
    shown: HashMap<String, usize>,
    /// Pictures of the screens, taken for this read (Task 44g): an outside
    /// page's static text is read only where they show it. None: none is.
    pub ink: Option<&'a Ink>,
    /// What is drawn over each window (by compositor id), in screen
    /// points: the windows in front of it and Plutos's own surfaces. Words
    /// under any of it are not read.
    pub over: HashMap<u32, Vec<Rect>>,
    /// The fields this read found secure by their words, for the reader to
    /// remember (Task 44g).
    secured: Vec<NodeRef>,
    /// Where each window's open page is, in screen points (Task 44g).
    pub page_areas: HashMap<u32, Rect>,
    /// How a read's page words fared, for the live tests' log (test builds
    /// print it): pieces looked at, with a place, in the page and window,
    /// under nothing, shown; and the first few that weren't, where.
    words_seen: [usize; 5],
    words_notes: Vec<String>,
}

/// A browser's document whose tree may be placed at a page (Task 44c): its
/// browser's process, its full address (for matching only) and its
/// source.
#[derive(Clone, PartialEq)]
pub struct DocOffer {
    pub owner: i32,
    pub url: String,
    pub src: SourceRef,
    /// Its root's width in screen points, at the zoom the browser reports.
    pub width: f64,
    /// The device scale the browser reports for its screen.
    pub scale: f64,
}

/// Whether a device scale the browser reports is the screen's own, as the
/// compositor gives it (`wl_output`'s mode over its logical size): within
/// 0.02, for fractional scales rounded either way.
pub fn same_scale(reported: f64, screen: f64) -> bool {
    reported.is_finite() && screen.is_finite() && (reported - screen).abs() <= 0.02
}

/// The slack between a document's width at its zoom and its page's, in
/// points: a scroll bar's width, or 3% of the page.
pub const FIT_SLACK: f64 = 16.0;

/// Whether a document `width` points wide (its CSS width at its zoom) fits
/// a page `page_w` points wide: within [`FIT_SLACK`] or 3%.
pub fn fits(width: f64, page_w: i32) -> bool {
    let page_w = f64::from(page_w);
    width.is_finite() && (width - page_w).abs() <= FIT_SLACK.max(page_w * 0.03)
}

impl std::fmt::Debug for DocOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocOffer")
            .field("owner", &self.owner)
            .field("src", &self.src)
            .finish_non_exhaustive()
    }
}

/// A page a document is placed at: the page node's id and object, its
/// site, whether its text is read, and the document's source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub page_id: u64,
    pub page: NodeRef,
    pub site: String,
    pub text: bool,
    pub src: SourceRef,
}

impl<'a> BridgeCtx<'a> {
    pub fn new(never_show: &'a NeverShow, screens: &'a [Rect]) -> BridgeCtx<'a> {
        BridgeCtx {
            never_show,
            screens,
            budget: Budget {
                nodes_left: NODE_BUDGET,
                deadline: Some(Instant::now() + READ_TIME),
            },
            caps: Caps::desktop(),
            used: Used::default(),
            roots: HashMap::new(),
            sites: None,
            browsers: HashSet::new(),
            scales: HashMap::new(),
            docs: Vec::new(),
            placed: HashMap::new(),
            shown: HashMap::new(),
            ink: None,
            over: HashMap::new(),
            secured: Vec::new(),
            page_areas: HashMap::new(),
            words_seen: [0; 5],
            words_notes: Vec::new(),
        }
    }

    /// The pictures of the screens this read checks an outside page's
    /// words against, and what is drawn over each window (Task 44g).
    pub fn with_ink(self, ink: Option<&'a Ink>, over: HashMap<u32, Vec<Rect>>) -> BridgeCtx<'a> {
        BridgeCtx { ink, over, ..self }
    }

    /// The browsers' documents that may be placed (Task 44c), and each
    /// screen's device scale by output name.
    pub fn with_docs(self, docs: Vec<DocOffer>, scales: HashMap<String, f64>) -> BridgeCtx<'a> {
        BridgeCtx {
            docs,
            scales,
            ..self
        }
    }

    /// The one document to place at a page at `url`, `page_w` points wide,
    /// in window `win`: exactly one of its browser's documents has that
    /// address, only one window of the app shows a page at it, the document
    /// fits the page at its zoom ([`fits`]), and the device scale the
    /// browser reports is that of the screen the window is on
    /// ([`same_scale`]; a screen whose scale isn't known places nothing).
    fn offer_for(
        &self,
        win: &CompWindow,
        url: Option<&str>,
        page_w: Option<i32>,
    ) -> Option<SourceRef> {
        let pid = win.pid;
        let screen = *self.scales.get(&win.output)?;
        let url = url?;
        let page_w = page_w?;
        if self.shown.get(url).copied() != Some(1) {
            return None;
        }
        let mut same = self.docs.iter().filter(|d| d.owner == pid && d.url == url);
        match (same.next(), same.next()) {
            (Some(one), None) if fits(one.width, page_w) && same_scale(one.scale, screen) => {
                Some(one.src.clone())
            }
            _ => None,
        }
    }

    pub fn with_caps(self, caps: Caps) -> BridgeCtx<'a> {
        BridgeCtx { caps, ..self }
    }

    /// The session's sites' rights (Task 44a).
    pub fn with_sites(self, sites: Option<&'a HashMap<String, u8>>) -> BridgeCtx<'a> {
        BridgeCtx { sites, ..self }
    }

    /// The rights decided for `site`: none unless told.
    pub(super) fn site_rights(&self, site: &Site) -> u8 {
        if self.never_show.hides_site(site.as_str()) {
            return 0;
        }
        self.sites
            .and_then(|m| m.get(site.as_str()))
            .copied()
            .unwrap_or(0)
    }

    /// Takes `n` into the response if it fits every cap, as the
    /// `window_nodes`-th node of its window.
    fn admit(&mut self, n: &Node, window_nodes: usize) -> bool {
        self.admit_costing(n, window_nodes, 0)
    }

    /// As `admit`, for a node that also costs `extra` bytes the bridge's
    /// nodes don't (a native node's relations and line starts).
    pub(super) fn admit_costing(&mut self, n: &Node, window_nodes: usize, extra: usize) -> bool {
        let caps = &self.caps;
        let used = &mut self.used;
        if used.nodes >= caps.nodes || window_nodes >= caps.window_nodes {
            return false;
        }
        let strs = [
            Some(n.name.as_str()),
            Some(n.description.as_str()),
            n.key.as_deref(),
            n.role_raw.as_deref(),
            n.site.as_deref(),
        ];
        let mut new: Vec<&str> = Vec::new();
        for s in strs.into_iter().flatten() {
            if !s.is_empty() && !used.strings.contains(s) && !new.contains(&s) {
                new.push(s);
            }
        }
        let new_bytes: usize = new.iter().map(|s| s.len()).sum();
        let value = match &n.value {
            Some(NodeValue::Text(t)) => t.len(),
            _ => 0,
        };
        let cost = NODE_COST
            + n.name.len()
            + n.description.len()
            + n.key.as_ref().map_or(0, String::len)
            + n.role_raw.as_ref().map_or(0, String::len)
            + n.site.as_ref().map_or(0, String::len)
            + value
            + 4 * n.actions.len()
            + extra;
        if cost > caps.bytes.saturating_sub(used.bytes)
            || new.len() > caps.strings.saturating_sub(used.strings.len())
            || new_bytes > caps.string_bytes.saturating_sub(used.string_bytes)
        {
            return false;
        }
        used.nodes += 1;
        used.bytes += cost;
        used.string_bytes += new_bytes;
        for s in new {
            used.strings.insert(s.to_string());
            used.string_log.push(s.to_string());
        }
        true
    }

    /// Takes string `s`, added to a node already taken, into the response
    /// if it fits the caps.
    fn charge(&mut self, s: &str) -> bool {
        let caps = &self.caps;
        let used = &mut self.used;
        if s.is_empty() {
            return true;
        }
        let new = !used.strings.contains(s);
        if s.len() > caps.bytes.saturating_sub(used.bytes)
            || (new
                && (used.strings.len() >= caps.strings
                    || s.len() > caps.string_bytes.saturating_sub(used.string_bytes)))
        {
            return false;
        }
        used.bytes += s.len();
        if new {
            used.string_bytes += s.len();
            used.strings.insert(s.to_string());
            used.string_log.push(s.to_string());
        }
        true
    }

    /// Takes an action descriptor into the response if it fits: at most
    /// `pap_tree::MAX_ACTIONS` in all, its label in the string caps, and its
    /// bytes (about as the mirror costs them) in the byte cap.
    pub(super) fn admit_action(&mut self, a: &Action) -> bool {
        let caps = &self.caps;
        let used = &mut self.used;
        if used.actions >= pap_tree::MAX_ACTIONS {
            return false;
        }
        let label = a.label.as_str();
        let new = !label.is_empty() && !used.strings.contains(label);
        let cost = 128
            + a.id.len()
            + label.len()
            + a.shortcut.as_ref().map_or(0, String::len)
            + a.params
                .iter()
                .map(|p| 64 + p.name.len() + p.choices.iter().map(|c| 24 + c.len()).sum::<usize>())
                .sum::<usize>();
        if cost > caps.bytes.saturating_sub(used.bytes)
            || (new
                && (used.strings.len() >= caps.strings
                    || label.len() > caps.string_bytes.saturating_sub(used.string_bytes)))
        {
            return false;
        }
        used.actions += 1;
        used.bytes += cost;
        if new {
            used.string_bytes += label.len();
            used.strings.insert(label.to_string());
            used.string_log.push(label.to_string());
        }
        true
    }
}

/// Reads `windows` (front to back) as PAP nodes, one answer for each
/// on-screen window in their order; minimised windows are left out. Pass
/// every on-screen window of an app: some rules need them all (two windows
/// the accessibility tree can't tell apart are both hidden).
/// `tree` is None when the accessibility bus can't be reached.
pub fn bridge_windows<R: AtspiRead>(
    mut tree: Option<&mut AtspiTree<R>>,
    windows: &[CompWindow],
    scope: &dyn Fn(i32) -> Option<String>,
    ids: &mut IdAlloc,
    cx: &mut BridgeCtx,
) -> Vec<(u32, BridgeRead)> {
    let plan = plan(tree.as_deref_mut(), windows, cx.never_show, scope, true);
    // A browser by the app id the window gives, or its unit's: a page in
    // either is a site (an app calling itself a browser only gets less).
    cx.browsers = windows
        .iter()
        .filter(|w| is_browser(&w.app_id) || scope(w.pid).is_some_and(|a| is_browser(&a)))
        .map(|w| w.id)
        .collect();
    let mut answers: HashMap<u32, BridgeRead> = HashMap::new();
    for &w in &plan.private {
        answers.insert(w, hidden(Hidden::NeverShow));
    }
    for &w in &plan.unmatched {
        crate::walk::explain(|| format!("window {w}: no accessibility app matches it"));
        answers.insert(w, hidden(Hidden::Unmatched));
    }
    if let Some(tree) = tree {
        for ai in plan.app_order() {
            let theirs = plan.windows_of(ai);
            let Some(first) = theirs.first() else {
                continue;
            };
            let pid = plan.apps[ai].pid.unwrap_or(first.pid);
            match &plan.roots[ai] {
                Some(roots) => {
                    let never_shown = plan.private_of(pid);
                    answers.extend(bridge_app(tree, roots, pid, &theirs, &never_shown, ids, cx))
                }
                None => {
                    crate::walk::explain(|| format!("app {ai}: its roots weren't read"));
                    answers.extend(theirs.iter().map(|w| (w.id, hidden(Hidden::Unread))))
                }
            }
        }
    }
    #[cfg(feature = "test-hooks")]
    if cx.words_seen[0] > 0 {
        let [all, placed, inside, uncovered, shown] = cx.words_seen;
        eprintln!(
            "pap words: {all} piece(s), {placed} with a place, {inside} inside, {uncovered} uncovered, {shown} shown; picture {}; {}",
            cx.ink.map_or("none".to_string(), Ink::describe),
            cx.words_notes.join(" | ")
        );
    }
    plan.on_screen
        .iter()
        .map(|w| {
            let a = answers.remove(&w.id).unwrap_or_else(|| {
                crate::walk::explain(|| format!("window {}: no app read it", w.id));
                hidden(Hidden::Unread)
            });
            (w.id, a)
        })
        .collect()
}

/// Reads the on-screen windows of one app (front to back), whose top-level
/// children are `roots` and whose process is `pid` (as `collect` takes it:
/// the app's, else its first window's). The walker reads the app as the
/// screenshot loop does, only the accessibility windows paired with one of
/// `windows` (`read_plan::paired_roots`; `never_shown` are the never-show
/// windows of the same process); a window it didn't account for completely
/// is hidden whole, and so is one whose accessibility window can't be told
/// apart from another's.
#[allow(clippy::too_many_arguments)]
pub fn bridge_app<R: AtspiRead>(
    tree: &mut AtspiTree<R>,
    roots: &[NodeRef],
    pid: i32,
    windows: &[&CompWindow],
    never_shown: &[&CompWindow],
    ids: &mut IdAlloc,
    cx: &mut BridgeCtx,
) -> Vec<(u32, BridgeRead)> {
    let Some(first) = windows.first() else {
        return Vec::new();
    };
    let ctx = AppCtx {
        pid,
        bundle: &first.app_id,
        never_show: cx.never_show,
        screens: cx.screens,
        max_depth: MAX_DEPTH,
        list: true,
    };
    let paired = paired_roots(tree, roots, windows, never_shown);
    let walked: Vec<(usize, &NodeRef)> = paired.iter().map(|(i, r)| (*i, r)).collect();
    let read = read_roots(tree, &walked, &ctx, &mut cx.budget);
    let listed: Vec<ListedWindow> = windows.iter().map(|w| to_listed(w, "")).collect();
    let refs: Vec<&ListedWindow> = listed.iter().collect();
    let unread = hide_unread_windows(&refs, &read.surfaces, &[]);
    let is_unread = |w: &CompWindow| unread.iter().any(|e| e.id == window_id(w.pid, w.id));

    let found: Vec<Option<NodeRef>> = windows
        .iter()
        .map(|w| {
            if is_unread(w) {
                None
            } else {
                window_root(tree, roots, w).filter(|r| paired.iter().any(|(_, p)| p == r))
            }
        })
        .collect();
    // The pages each browser window shows, for placing documents (Task
    // 44c): an address two windows show is placed in neither.
    cx.shown.clear();
    if !cx.docs.is_empty() {
        for (w, root) in windows.iter().zip(&found) {
            if let Some(r) = root.as_ref().filter(|_| cx.browsers.contains(&w.id)) {
                for url in shown_pages(tree, r) {
                    *cx.shown.entry(url).or_default() += 1;
                }
            }
        }
    }
    windows
        .iter()
        .zip(&found)
        .map(|(w, root)| {
            let shared = root
                .as_ref()
                .is_some_and(|r| found.iter().filter(|o| o.as_ref() == Some(r)).count() > 1);
            let answer = match root {
                Some(r) if !shared => {
                    let read = build(tree, r, w, ids, cx);
                    if matches!(read, BridgeRead::Read(..)) {
                        cx.roots.insert(w.id, r.clone());
                    }
                    // What was found secure by its words stays so (Task 44g).
                    for n in std::mem::take(&mut cx.secured) {
                        tree.mark_secure(&n);
                    }
                    read
                }
                _ => {
                    crate::walk::explain(|| {
                        format!(
                            "window {} at {:?}: unread {}, its accessibility window {:?}, shared {shared}",
                            w.id,
                            w.rect,
                            is_unread(w),
                            root
                        )
                    });
                    hidden(Hidden::Unread)
                }
            };
            (w.id, answer)
        })
        .collect()
}

/// Turns what this read saw under `root` into nodes, breadth first, within
/// the caps. Children the walker didn't read (under something off screen),
/// children on another app's bus and objects this response already holds
/// are left out like cut ones. A window that ends up hidden gives back what
/// it took of the caps.
fn build<R: AtspiRead>(
    tree: &mut AtspiTree<R>,
    root: &NodeRef,
    win: &CompWindow,
    ids: &mut IdAlloc,
    cx: &mut BridgeCtx,
) -> BridgeRead {
    let mark = cx.used.mark();
    let read = build_nodes(tree, root, win, ids, cx);
    if matches!(read, BridgeRead::HiddenWhole { .. }) {
        cx.used.rollback(mark);
        cx.placed.remove(&win.id);
    }
    read
}

/// The addresses of the pages shown in the window read from `root` (as the
/// walker cached it): each top document's, on the window's own bus, that
/// shows.
fn shown_pages<R: AtspiRead>(tree: &AtspiTree<R>, root: &NodeRef) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<&NodeRef> = HashSet::new();
    let mut queue: VecDeque<&NodeRef> = VecDeque::from([root]);
    while let Some(n) = queue.pop_front() {
        if !seen.insert(n) {
            continue;
        }
        let Some(raw) = tree.cached(n) else { continue };
        if is_document_role(&raw.role) {
            if raw.states.iter().any(|s| s == "showing")
                && let Some(url) = &raw.doc_url
            {
                out.push(url.clone());
            }
            continue;
        }
        queue.extend(raw.children.iter().filter(|k| k.bus == root.bus));
    }
    out
}

/// How many levels below a node a password field makes it secure, or
/// leaves it without a value.
pub(super) const WRAP_DEPTH: usize = 2;

/// The secure objects among `kids` on `bus`, and among theirs down to
/// `depth` levels (as far as the cache has them), into `out`.
fn secure_below<R: AtspiRead>(
    tree: &AtspiTree<R>,
    kids: &[NodeRef],
    bus: &str,
    depth: usize,
    out: &mut Vec<NodeRef>,
) {
    if depth == 0 {
        return;
    }
    for k in kids.iter().filter(|k| k.bus == bus) {
        if let Some(c) = tree.cached(k) {
            if is_secure(&c.role, &c.states) {
                out.push(k.clone());
            }
            secure_below(tree, &c.children, bus, depth - 1, out);
        }
    }
}

/// Whether `raw` is a text field, or may be one (#733): what takes typing,
/// by its states, its interfaces or its role. A toolkit wraps a password
/// field in one, and its text is the password's. Wide on purpose: what
/// passes is blacked out.
fn may_be_text_field(raw: &Raw) -> bool {
    raw.states.iter().any(|s| s == "editable")
        || raw.editable_text
        || raw.text_input
        || matches!(
            raw.role.as_str(),
            "text"
                | "entry"
                | "editbar"
                | "password text"
                | "date editor"
                | "terminal"
                | "combo box"
                | "autocomplete"
                | "spin button"
        )
}

fn build_nodes<R: AtspiRead>(
    tree: &mut AtspiTree<R>,
    root: &NodeRef,
    win: &CompWindow,
    ids: &mut IdAlloc,
    cx: &mut BridgeCtx,
) -> BridgeRead {
    let mut nodes: Vec<Node> = Vec::new();
    // Per node: how many children it has in the tree, and whether any of
    // them was left out.
    let mut kids_of: Vec<(usize, bool)> = Vec::new();
    // Each queued node with its parent and the page it is in (Task 44a).
    let mut queue: VecDeque<(&NodeRef, Option<usize>, Option<Page>)> =
        VecDeque::from([(root, None, None)]);
    let browser = cx.browsers.contains(&win.id);
    // The closed pages' titles and hosts, taken out of the window after;
    // the open pages' hosts, whose addresses are cut to them; and which
    // nodes are a page's own.
    let mut scrub: Vec<(String, Vec<String>)> = Vec::new();
    let mut open_hosts: Vec<(String, String)> = Vec::new();
    let mut paged: Vec<bool> = Vec::new();
    // Each node's object, and what an open page's node needs after (Task
    // 44g).
    let mut refs: Vec<NodeRef> = Vec::new();
    let mut notes: Vec<Option<PageNote>> = Vec::new();
    // Each node (by where it goes) that holds a password field and isn't
    // secure for it, with the secure objects below it.
    let mut holders: Vec<(usize, Vec<NodeRef>)> = Vec::new();
    let mut full = false;
    // The shadow a window draws itself (client-side decorations): its own
    // extents start that far into its surface.
    let shadow = tree
        .cached(root)
        .and_then(|r| r.rel_extents)
        .map_or((0.0, 0.0), |r| {
            let v = |x: f64| if x.is_finite() && x > 0.0 { x } else { 0.0 };
            (v(r.x), v(r.y))
        });
    while let Some((n, parent, page)) = queue.pop_front() {
        let raw = tree.cached(n).filter(|_| !cx.used.seen.contains(n));
        let taken = match raw {
            None => None,
            Some(raw) => {
                let multi_line = raw.states.iter().any(|s| s == "multi line");
                // A window inside that the never-show list hides by title
                // hides this whole window.
                if translate_role_with_states(&raw.role, multi_line) == "AXWindow"
                    && private(
                        &CompWindow {
                            title: raw.name.clone(),
                            ..win.clone()
                        },
                        cx.never_show,
                    )
                {
                    return hidden(Hidden::NeverShow);
                }
                let mut node = to_node(raw, (win.rect.width, win.rect.height), shadow);
                // A page that gives no place (Firefox gives a page in the
                // parent process (-1, -1, -1, -1)) takes its frame's, the
                // content area, else the window's.
                if is_document_role(&raw.role) && node.bounds.is_none_or(|b| b.w <= 0 || b.h <= 0) {
                    node.bounds = parent
                        .and_then(|p: usize| nodes[p].bounds)
                        .filter(|b| b.w > 0 && b.h > 0)
                        .or_else(|| {
                            rect_i(Rect {
                                x: 0.0,
                                y: 0.0,
                                width: win.rect.width,
                                height: win.rect.height,
                            })
                        });
                    node.states.remove(States::OFFSCREEN);
                }
                // Anything with a password field one or two levels below it
                // keeps no value and can't be set: its text, if the reader
                // got any, never leaves the helper. A text field around one
                // (a toolkit may wrap one so) is secure too, and blacked out
                // with it. A window or pane around one is not (#733), unless
                // the password field can't be blacked out by itself (below).
                let mut below = Vec::new();
                secure_below(tree, &raw.children, &root.bus, WRAP_DEPTH, &mut below);
                let mut held = None;
                if !below.is_empty() {
                    node.value = None;
                    node.actions.retain(|a| *a != VERB_SET_VALUE);
                    if may_be_text_field(raw) {
                        node.states.insert(States::SECURE);
                    } else {
                        held = Some(below);
                    }
                }
                // A browser's page, by its site (Task 44a).
                let doc = (browser && is_document_role(&raw.role))
                    .then(|| page_of(raw, page.as_ref(), cx));
                // A page that isn't shown (a background tab's, or the new-tab
                // page Firefox keeps loaded out of sight) is not on the
                // screen: it is left out whole, and nothing of it is read.
                // Its title and host still go from every other node.
                if let Some(Doc::Closed { scrub: s, .. }) = &doc
                    && page.is_none()
                    && !raw.states.iter().any(|s| s == "showing")
                {
                    scrub.extend(s.clone());
                    continue;
                }
                let closed = matches!(doc, Some(Doc::Closed { .. } | Doc::Frame(_)));
                let in_page = page.is_some() || doc.is_some();
                // The add-on's tree of this very page goes here (Task 44c).
                let offer = match &doc {
                    Some(Doc::Open(_)) => {
                        cx.offer_for(win, raw.doc_url.as_deref(), node.bounds.map(|b| b.w))
                    }
                    _ => None,
                };
                let inside = match doc {
                    Some(Doc::Open(mut p)) => {
                        p.bounds = node.bounds;
                        if let Some(b) = node.bounds {
                            cx.page_areas.insert(
                                win.id,
                                Rect {
                                    x: win.rect.x + f64::from(b.x),
                                    y: win.rect.y + f64::from(b.y),
                                    width: f64::from(b.w),
                                    height: f64::from(b.h),
                                },
                            );
                        }
                        node.site = Some(p.site.as_str().to_string());
                        // An untitled page is named after its address.
                        node.name = doc_name(&node.name, &p.site);
                        open_hosts
                            .push((p.site.host().to_string(), p.site.ascii_host().to_string()));
                        Some(p)
                    }
                    Some(Doc::Closed { site, scrub: s }) => {
                        node = Node {
                            role: node.role,
                            states: States::HIDDEN,
                            bounds: node.bounds,
                            site,
                            ..Node::default()
                        };
                        scrub.extend(s);
                        None
                    }
                    Some(Doc::Frame(name)) => {
                        node = Node {
                            role: node.role,
                            name,
                            states: States::HIDDEN,
                            bounds: node.bounds,
                            ..Node::default()
                        };
                        None
                    }
                    Some(Doc::Same) => {
                        // An untitled frame too (most are).
                        if let Some(p) = &page {
                            node.name = doc_name(&node.name, &p.site);
                        }
                        page.clone()
                    }
                    None => page.clone(),
                };
                if inside.as_ref().is_some_and(|p| !p.text) {
                    node.value = None;
                }
                // A page that isn't ours: the add-on's secrecy (Task 44g).
                let note = inside.as_ref().map(|p| {
                    let up = parent.map(|i| &refs[i]);
                    outside_node(tree, n, raw, up, &mut node, p, cx)
                });
                if !full && cx.admit(&node, nodes.len()) {
                    Some((raw, node, inside, closed, in_page, offer, note, held))
                } else {
                    full = true;
                    None
                }
            }
        };
        let Some((raw, mut node, inside, closed, in_page, offer, note, held)) = taken else {
            match parent {
                Some(p) => kids_of[p].1 = true,
                // Not even the window node fits: the response is full.
                None => {
                    crate::walk::explain(|| format!("window {}: no room for its node", win.id));
                    return hidden(Hidden::Unread);
                }
            }
            continue;
        };
        cx.used.see(n);
        node.id = match parent {
            None => ids.id_for(SourceKey::Window { id: win.id }),
            Some(_) => ids.id_for(SourceKey::Atspi {
                bus: n.bus.clone(),
                path: n.path.clone(),
            }),
        };
        if let Some(p) = parent {
            nodes[p].children.push(node.id);
        }
        let at = nodes.len();
        // The node goes at `at` from here on.
        if let Some(below) = held {
            holders.push((at, below));
        }
        // A page the add-on's tree goes under: nothing of the bridge's
        // under it (the desktop places the tree, Task 44c).
        if let (Some(src), Some(p)) = (offer, inside.as_ref()) {
            cx.placed.entry(win.id).or_default().push(Placed {
                page_id: node.id,
                page: n.clone(),
                site: p.site.as_str().to_string(),
                text: p.text,
                src,
            });
            nodes.push(node);
            paged.push(in_page);
            refs.push(n.clone());
            notes.push(note);
            kids_of.push((0, false));
            continue;
        }
        nodes.push(node);
        paged.push(in_page);
        refs.push(n.clone());
        notes.push(note);
        // Only children on the window's own bus: the read never followed
        // the others (`AtspiTree::followed`), and an object of another app's
        // that this read did see for that app's own window isn't this one's.
        // A closed document has nothing under it: not even a count.
        if closed {
            kids_of.push((0, false));
            continue;
        }
        let (own, foreign): (Vec<&NodeRef>, Vec<&NodeRef>) =
            raw.children.iter().partition(|k| k.bus == root.bus);
        kids_of.push((raw.children.len(), !foreign.is_empty()));
        queue.extend(own.into_iter().map(|k| (k, Some(at), inside.clone())));
    }
    for (n, (count, cut)) in nodes.iter_mut().zip(kids_of) {
        if cut && n.row_count.is_none() {
            n.row_count = Some(u32::try_from(count).unwrap_or(u32::MAX));
        }
    }
    // What holds a password field (and isn't secure for it) shows no words
    // of a page's: none are read for it. Failing closed (#733): a password
    // field that isn't in this read, or has no box of its own to black out,
    // leaves what holds it secure, so a picture blacks that out whole, as
    // before.
    let at: HashMap<&NodeRef, usize> = refs.iter().enumerate().map(|(i, r)| (r, i)).collect();
    for (i, below) in &holders {
        if let Some(note) = notes[*i].as_mut() {
            note.draw = false;
        }
        let boxed = |r: &NodeRef| {
            at.get(r).is_some_and(|j| {
                let n = &nodes[*j];
                n.is_secure() && n.bounds.is_some_and(|b| b.w > 0 && b.h > 0)
            })
        };
        if !below.iter().all(boxed) {
            nodes[*i].states.insert(States::SECURE);
        }
    }
    for (title, hosts) in &scrub {
        for n in nodes.iter_mut() {
            scrub_node(n, title, hosts);
        }
    }
    // An outside page's words, as they are drawn (Task 44g): only within
    // the read's time; what isn't read in time is not shown.
    for (i, note) in notes.iter_mut().enumerate() {
        let Some(note) = note.as_mut().filter(|n| n.draw) else {
            continue;
        };
        let Some(page) = note.page.clone() else {
            continue;
        };
        if cx.ink.is_none() {
            continue;
        }
        let left = cx
            .budget
            .deadline
            .map_or(DRAWN_WAIT, |d| d.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            break;
        }
        if let Ok(drawn) = tree
            .reader_mut()
            .words_drawn(&refs[i], left.min(DRAWN_WAIT))
        {
            note.shown = shown_words(&drawn, win, shadow, &page, cx);
        }
    }
    outside_after(&mut nodes, &notes, cx);
    if browser {
        // The browser's own parts (the address bar) show an open page's
        // site, never its whole address; with no open page, no address at
        // all. A tab that isn't the one shown has no title (its site may be
        // one the person never allowed).
        for (n, p) in nodes.iter_mut().zip(&paged) {
            if !*p {
                chrome_address(n, &open_hosts);
                if n.role == Role::Tab && !n.states.contains(States::SELECTED) {
                    n.name.clear();
                    n.description.clear();
                }
            }
        }
    }
    // Whatever a page's words gave it: what holds a password field keeps
    // no value, and can't be set.
    for (i, _) in &holders {
        nodes[*i].value = None;
        nodes[*i].actions.retain(|a| *a != VERB_SET_VALUE);
    }
    let window = nodes[0].id;
    BridgeRead::Read(nodes, window)
}

/// The open page a node is in: its site, whether its text is read, and
/// where it is shown in the window.
#[derive(Debug, Clone)]
struct Page {
    site: Site,
    text: bool,
    bounds: Option<RectI>,
}

/// What a browser's document is (Task 44a).
enum Doc {
    /// A top-level page whose site may be seen: read, with its site.
    Open(Page),
    /// A top-level page that may not be: closed, with its site (none for a
    /// never-show site or no site), and its title and host to take out of
    /// the window.
    Closed {
        site: Option<String>,
        scrub: Option<(String, Vec<String>)>,
    },
    /// A document of the page's own site, inside it: read as the page.
    Same,
    /// A document inside the page of another site, or none: closed, named
    /// for its site.
    Frame(String),
}

/// Document `raw`, in page `page` (None: at the top), as the session's
/// site rights in `cx` take it. Only its site is kept of its address.
fn page_of(raw: &Raw, page: Option<&Page>, cx: &BridgeCtx) -> Doc {
    let site = raw.doc_url.as_deref().and_then(Site::from_url);
    let never = site
        .as_ref()
        .is_some_and(|s| cx.never_show.hides_site(s.as_str()));
    if let Some(page) = page {
        return match site {
            Some(s) if s == page.site => Doc::Same,
            s => Doc::Frame(closed_frame_name(s.filter(|_| !never).as_ref())),
        };
    }
    let rights = site.as_ref().map_or(0, |s| cx.site_rights(s));
    // Only the page shown is read (6.4): a background tab's page is closed,
    // and not even its site is named (nobody is asked about it).
    let shown = raw.states.iter().any(|s| s == "showing");
    match site {
        Some(site) if shown && !never && rights & SITE_SEE != 0 => Doc::Open(Page {
            site,
            text: rights & SITE_SEE_TEXT != 0,
            bounds: None,
        }),
        site => {
            let title = atspi_text(&raw.name);
            let mut hosts: Vec<String> = site
                .iter()
                .flat_map(|s| [s.host().to_string(), s.ascii_host().to_string()])
                .collect();
            // The address's own host and port too, site or not (an intranet
            // host with no dot, a port, an underscore, an IPv6 address).
            hosts.extend(raw.doc_url.as_deref().and_then(authority));
            Doc::Closed {
                site: site
                    .filter(|_| shown && !never)
                    .map(|s| s.as_str().to_string()),
                scrub: (!title.trim().is_empty() || !hosts.is_empty()).then_some((title, hosts)),
            }
        }
    }
}

/// The host (and port) part of address `url`, as people would see it in a
/// tab: after the scheme and any sign-in, before the first `/`, `?` or `#`,
/// in lower case. None when there is none worth matching (under 2 bytes).
fn authority(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let auth = &rest[..end];
    let host = auth
        .rsplit_once('@')
        .map_or(auth, |(_, h)| h)
        .to_lowercase();
    (host.len() >= 2).then_some(host)
}

/// The rights bits a page's site needs (`plutos_agent_v1`'s).
const SITE_SEE: u8 = 1;
const SITE_SEE_TEXT: u8 = 2;

/// Takes a closed page's `title` (and its host, in both its forms) out of
/// node `n`: a name that is the title or holds it (a title of four or more
/// letters), and any name, description or value that holds the host. The
/// closed page itself has none to take.
pub(super) fn scrub_node(n: &mut Node, title: &str, hosts: &[String]) {
    let title = title.trim();
    let shows = |s: &str| {
        let lower = s.to_lowercase();
        (!title.is_empty() && (s == title || (title.chars().count() >= 4 && s.contains(title))))
            || hosts.iter().any(|h| lower.contains(h.as_str()))
    };
    if shows(&n.name) {
        n.name.clear();
    }
    if shows(&n.description) {
        n.description.clear();
    }
    if n.value_text().is_some_and(shows) {
        n.value = None;
    }
}

// ---- a page that isn't ours (Task 44g) ----------------------------------------

/// What a page's node is, for its words and name (Task 44g).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Its words are its text (a paragraph, a label, a heading…).
    Words,
    /// A control or a picture: its name may be a label for screen readers.
    Control,
    /// The page itself: its name is its title.
    Page,
    /// Anything else: its name is kept only when the page shows it.
    #[default]
    Named,
}

/// What the pass over a read's nodes needs of a node of an open page.
#[derive(Debug, Default)]
struct PageNote {
    kind: Kind,
    /// Its words are read as drawn (`AtspiRead::words_drawn`).
    draw: bool,
    /// The page it is in.
    page: Option<Page>,
    /// The pieces of its own text a person can see.
    shown: Vec<String>,
    /// A field's value as read: never part of a field's name.
    value: Option<String>,
    /// A field found secure whose value the reader got before it was known
    /// to be: never sent, and neither is anything that holds it.
    secret: Option<String>,
    /// A field one types into.
    typed: bool,
    /// A button whose own text has no words (ADR-0044).
    no_words: bool,
}

/// The longest one part's words as drawn are waited for.
const DRAWN_WAIT: Duration = Duration::from_secs(1);
/// A text line under this height (in points) is never read, as the add-on
/// drops text under 4 px.
const MIN_TEXT_HEIGHT: f64 = 4.0;
/// At most this many objects before a field are looked at for its words.
const WORDS_BEFORE: usize = 3;

/// A field one types into: its text can be edited now (Firefox gives a
/// button the editable-text interface too), the browser says it takes
/// text, or its role is a text field.
fn typed_field(raw: &Raw, role: Role) -> bool {
    raw.states.iter().any(|s| s == "editable")
        || raw.text_input
        || matches!(
            role,
            Role::TextInput | Role::MultilineTextInput | Role::PasswordInput
        )
}

/// Whether a field (read as `raw`, with the words `around` it) holds a
/// secret on an outside page: a password by role or state or by Firefox's
/// `text-input-type`, a card's part by its autocomplete, a password, code
/// or card field by any of its words, or a card number as its whole value.
fn secret_field(raw: &Raw, around: &[String]) -> bool {
    if is_secure(&raw.role, &raw.states)
        || raw
            .input_type
            .as_deref()
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("password"))
        || raw
            .autocomplete
            .as_deref()
            .is_some_and(|a| card_autocomplete(a) || names_secret(a))
    {
        return true;
    }
    let own = [
        Some(raw.name.as_str()),
        Some(raw.description.as_str()),
        raw.placeholder.as_deref(),
        raw.accessible_id.as_deref(),
    ];
    own.into_iter()
        .flatten()
        .chain(around.iter().map(String::as_str))
        .any(|w| names_secret(w) || names_card_field(w))
        || raw.value.as_deref().is_some_and(is_card_number)
}

/// Whether `value` is a card number and nothing else (13 to 19 digits,
/// spaces or dashes between, that pass the card number check), as the
/// add-on's `looksLikeCard`.
fn is_card_number(value: &str) -> bool {
    let v = value.trim();
    v.len() <= 32
        && v.chars()
            .all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
        && matches!(hide_card_numbers(v), std::borrow::Cow::Owned(_))
}

/// The words around field `n` (whose parent is `up`): its parent's own text
/// and name (not a page's: that is its title), and the words of the
/// nearest object before it that has any.
fn words_around<R: AtspiRead>(
    tree: &AtspiTree<R>,
    n: &NodeRef,
    up: Option<&NodeRef>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(parent) = up.and_then(|p| tree.cached(p)) else {
        return out;
    };
    if !is_document_role(&parent.role) {
        out.push(parent.name.clone());
    }
    out.extend(parent.value.clone());
    if let Some(at) = parent.children.iter().position(|k| k == n) {
        for k in parent.children[..at].iter().rev().take(WORDS_BEFORE) {
            let Some(before) = tree.cached(k) else {
                continue;
            };
            let words: Vec<String> = std::iter::once(before.name.clone())
                .chain(before.value.clone())
                .filter(|w| !w.trim().is_empty())
                .collect();
            if !words.is_empty() {
                out.extend(words);
                break;
            }
        }
    }
    out
}

/// Roles whose own words a page part shows, read as drawn to compare with
/// its name (Task 44g): a button's, a link's, a menu item's or a tab's.
fn shows_own_words(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::DefaultButton
            | Role::Link
            | Role::MenuItem
            | Role::MenuItemCheckBox
            | Role::MenuItemRadio
            | Role::Tab
    )
}

/// The words of `drawn` a person can see (Task 44g), each piece's words
/// joined: a word is kept only when its attributes don't hide it, it is
/// drawn in the window and inside the page, at least `MIN_TEXT_HEIGHT`
/// tall, under no other window nor Plutos's own surface, and this read's
/// picture of the screen shows letters across its own box
/// ([`Ink::shows_word`]).
fn shown_words(
    drawn: &[Drawn],
    win: &CompWindow,
    shadow: (f64, f64),
    page: &Page,
    cx: &mut BridgeCtx,
) -> Vec<String> {
    let Some(ink) = cx.ink else {
        return Vec::new();
    };
    let window = Rect {
        x: 0.0,
        y: 0.0,
        width: win.rect.width,
        height: win.rect.height,
    };
    // Within a point of the page's box (rounded), and of the window.
    let area = page.bounds.map_or(window, |b| Rect {
        x: f64::from(b.x) - 1.0,
        y: f64::from(b.y) - 1.0,
        width: f64::from(b.w) + 2.0,
        height: f64::from(b.h) + 2.0,
    });
    let over = cx.over.get(&win.id).cloned().unwrap_or_default();
    let mut pieces: Vec<(usize, Vec<String>)> = Vec::new();
    for d in drawn {
        let seen = &mut cx.words_seen;
        seen[0] += 1;
        let why = match d.rect {
            _ if d.hidden => "hidden by its attributes",
            None => "no place",
            Some(e) => {
                seen[1] += 1;
                let rel = Rect {
                    x: e.x - shadow.0,
                    y: e.y - shadow.1,
                    ..e
                };
                let screen = Rect {
                    x: win.rect.x + rel.x,
                    y: win.rect.y + rel.y,
                    ..rel
                };
                if rel.height < MIN_TEXT_HEIGHT
                    || !contains(&window, &rel)
                    || !contains(&area, &rel)
                {
                    "outside"
                } else if over.iter().any(|r| overlaps(r, &screen)) {
                    seen[2] += 1;
                    "covered"
                } else if !ink.shows_word(screen, d.text.chars().count()) {
                    seen[2] += 1;
                    seen[3] += 1;
                    if cx.words_notes.len() < 4 {
                        let what = ink.explain(screen);
                        cx.words_notes.push(format!("no ink at {screen:?}: {what}"));
                    }
                    "no ink"
                } else {
                    seen[2] += 1;
                    seen[3] += 1;
                    seen[4] += 1;
                    match pieces.last_mut() {
                        Some((p, words)) if *p == d.piece => words.push(atspi_text(&d.text)),
                        _ => pieces.push((d.piece, vec![atspi_text(&d.text)])),
                    }
                    continue;
                }
            }
        };
        if cx.words_notes.len() < 4 {
            cx.words_notes.push(format!(
                "{why}: {} chars at {:?} in window {:?} (page {:?}, shadow {:?})",
                d.text.chars().count(),
                d.rect,
                win.rect,
                page.bounds,
                shadow
            ));
        }
    }
    pieces
        .into_iter()
        .map(|(_, words)| words.join(" "))
        .filter(|t| !t.trim().is_empty())
        .collect()
}

/// `s` with every card number in it hidden.
fn hide_cards(s: &mut String) {
    if let std::borrow::Cow::Owned(h) = hide_card_numbers(s) {
        *s = h;
    }
}

/// `s` with its white space as single spaces, in lower case: how a name
/// and the words a page shows are compared.
fn plain(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Node `node` of an open page `page` (object `n`, under `up`), as it may
/// leave the helper (Task 44g), before its words are read as drawn: a
/// field secure by its words is secure; a part whose words are its text
/// (a paragraph, a label…) has no name and, until shown, no words; no
/// description is kept (hover text or a hint no one can be sure shows).
/// What the pass after needs is returned.
#[allow(clippy::too_many_arguments)]
fn outside_node<R: AtspiRead>(
    tree: &AtspiTree<R>,
    n: &NodeRef,
    raw: &Raw,
    up: Option<&NodeRef>,
    node: &mut Node,
    page: &Page,
    cx: &mut BridgeCtx,
) -> PageNote {
    // A button that shows no words at all (ADR-0044's mark, from its own
    // text) keeps saying so; any other word about what a page part shows
    // comes only from what the picture shows (`outside_after`).
    let no_words = pap_tree::page_marks(&node.description).not_shown;
    node.description.clear();
    let typed = typed_field(raw, node.role);
    let mut note = PageNote {
        typed,
        no_words,
        page: Some(page.clone()),
        ..PageNote::default()
    };
    if typed {
        if secret_field(raw, &words_around(tree, n, up)) {
            node.states.insert(States::SECURE);
            node.value = None;
            node.actions.retain(|a| *a != VERB_SET_VALUE);
            note.secret = raw.value.clone().filter(|v| !v.trim().is_empty());
            cx.secured.push(n.clone());
        } else {
            note.value = node.value_text().map(str::to_string);
        }
    }
    let secure = node.states.contains(States::SECURE);
    let showing = raw.states.iter().any(|s| s == "showing");
    note.kind = if word_role(&raw.role) && raw.role != "section" {
        // Its name on the bus may hold its field's text or hover text,
        // and its words aren't known to show yet.
        node.name.clear();
        node.value = None;
        Kind::Words
    } else if is_document_role(&raw.role) {
        Kind::Page
    } else if typed || is_control(node.role) || node.role == Role::Image {
        Kind::Control
    } else {
        // A plain box's words are never read (a part a page marked
        // data-pap-secure or data-pap-omit can't be told apart).
        if raw.role == "section" {
            node.value = None;
        }
        Kind::Named
    };
    note.draw = page.text
        && showing
        && !secure
        && (note.kind == Kind::Words || (note.kind == Kind::Control && shows_own_words(node.role)));
    hide_cards(&mut node.name);
    if let Some(NodeValue::Text(t)) = &mut node.value {
        hide_cards(t);
    }
    note
}

/// The pass over a read's nodes once their words are read as drawn
/// (`notes`: each one's, for an open page's): a part's shown words are
/// its value; a control whose name isn't what it shows says what the
/// screen shows, and one that shows no words and whose name isn't on the
/// page says its name isn't shown; any other part's name that the page
/// doesn't show goes. A field's name loses every field's value; nothing
/// holds a secure field's value; card numbers are hidden.
fn outside_after(nodes: &mut [Node], notes: &[Option<PageNote>], cx: &mut BridgeCtx) {
    let shown: Vec<String> = notes
        .iter()
        .flatten()
        .flat_map(|n| n.shown.iter().map(|s| plain(s)))
        .collect();
    let on_page = |name: &str| {
        let name = plain(name);
        !name.is_empty() && shown.iter().any(|s| s.contains(&name))
    };
    let secrets: Vec<&str> = notes
        .iter()
        .flatten()
        .filter_map(|n| n.secret.as_deref().map(str::trim))
        .filter(|s| s.chars().count() >= 2)
        .collect();
    let values: Vec<&str> = notes
        .iter()
        .flatten()
        .filter_map(|n| n.value.as_deref().map(str::trim))
        .filter(|v| v.chars().count() >= 3)
        .collect();
    let holds_secret = |s: &str| secrets.iter().any(|x| s.contains(x));
    for (node, note) in nodes.iter_mut().zip(notes) {
        let Some(note) = note else { continue };
        let mut own = note.shown.join(" ");
        hide_cards(&mut own);
        match note.kind {
            Kind::Words => {
                let v = cut(&own, pap_tree::MAX_VALUE_BYTES).to_string();
                if !v.is_empty() && cx.charge(&v) {
                    node.value = Some(NodeValue::Text(v));
                }
            }
            Kind::Control if !node.name.trim().is_empty() => {
                let mark = if !own.trim().is_empty() {
                    (plain(&own) != plain(&node.name))
                        .then(|| format!("{MARK_OPEN}the screen shows: {own}{MARK_CLOSE}"))
                } else if note.no_words || !on_page(&node.name) {
                    Some(format!("{MARK_OPEN}not shown on screen{MARK_CLOSE}"))
                } else {
                    None
                };
                if let Some(mut m) = mark {
                    hide_cards(&mut m);
                    if cx.charge(&m) {
                        node.description = m;
                    } else {
                        // No room to say so: not the name either.
                        node.name.clear();
                    }
                }
            }
            Kind::Named if !on_page(&node.name) => node.name.clear(),
            _ => {}
        }
        if note.typed {
            for v in &values {
                if node.name.contains(v) {
                    node.name = node
                        .name
                        .replace(v, " ")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                }
            }
        }
        if holds_secret(&node.name) {
            node.name.clear();
        }
        if holds_secret(&node.description) {
            node.description.clear();
        }
        if node.value_text().is_some_and(holds_secret) {
            node.value = None;
        }
    }
}

/// Whether `s` looks like an address (or a part of one): a path, a query,
/// a fragment or a scheme. A bare host ("mail.example.com") doesn't.
fn address_like(s: &str) -> bool {
    s.contains(['/', '?', '#', '\\']) || s.contains("://") || {
        // A scheme ("data:", "file:"), not a port ("localhost:8080").
        s.split_once(':')
            .is_some_and(|(_, rest)| !rest.starts_with(|c: char| c.is_ascii_digit()))
    }
}

/// Whether `s` holds an address: a scheme ("data:…", "about:blank", not
/// "Re: lunch" or "10:30"), a `://`, or a host with a path, query or
/// fragment ("mail.example.com/inbox?x", as Chromium writes a tab).
fn url_like(s: &str) -> bool {
    if s.contains("://") {
        return true;
    }
    s.split_whitespace().any(|t| {
        let scheme = t.split_once(':').is_some_and(|(h, r)| {
            !r.is_empty()
                && !r.starts_with(|c: char| c.is_ascii_digit())
                && h.starts_with(|c: char| c.is_ascii_alphabetic())
                && h.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        });
        let path = t.find(['/', '?', '#']).is_some_and(|at| {
            let host = &t[..at];
            (host.contains('.') || host.starts_with("localhost"))
                && host
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | ':'))
        });
        scheme || path
    })
}

/// A document's name, as it may leave the helper: a browser names an
/// untitled document after its address, which becomes the site's host.
fn doc_name(name: &str, site: &Site) -> String {
    if url_like(name) {
        site.host().to_string()
    } else {
        name.to_string()
    }
}

/// The browser's own node `n` (the address bar, a tooltip) never carries a
/// page's address: a value that looks like one becomes the host of the
/// open page it starts with (`open`: each host as shown and as the network
/// writes it), else nothing; a name or description that looks like one, or
/// holds an open page's host and more, goes.
pub(super) fn chrome_address(n: &mut Node, open: &[(String, String)]) {
    let bare = |s: &str| {
        let lower = s.trim().to_lowercase();
        let lower = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"))
            .map(str::to_string)
            .unwrap_or(lower);
        lower
            .strip_prefix("www.")
            .map(str::to_string)
            .unwrap_or(lower)
    };
    let host_of = |s: &str| {
        let b = bare(s);
        open.iter()
            .find(|(shown, ascii)| {
                [shown, ascii].iter().any(|h| {
                    b.strip_prefix(h.as_str())
                        .is_some_and(|r| r.is_empty() || r.starts_with(['/', '?', '#']))
                })
            })
            .map(|(shown, _)| shown.clone())
    };
    if let Some(v) = n.value_text()
        && address_like(v)
    {
        n.value = host_of(v).map(NodeValue::Text);
    }
    let goes = |s: &str| {
        let lower = s.to_lowercase();
        (address_like(s) && host_of(s).is_some())
            || url_like(s)
            || open.iter().any(|(shown, ascii)| {
                [shown, ascii]
                    .iter()
                    .any(|h| lower.contains(h.as_str()) && lower.trim() != h.as_str())
            })
    };
    if goes(&n.name) {
        n.name.clear();
    }
    if goes(&n.description) {
        n.description.clear();
    }
}

/// One AT-SPI object as a node (id 0, no children yet). `window` is the
/// window's size, for `OFFSCREEN`; `shadow` how far the window's own
/// extents start from its surface's corner (a shadow it draws itself),
/// taken off every object's.
fn to_node(raw: &Raw, window: (f64, f64), shadow: (f64, f64)) -> Node {
    let has = |s: &str| raw.states.iter().any(|x| x == s);
    // Counted from the window, not from the shadow a window draws itself.
    let rel = raw.rel_extents.map(|r| Rect {
        x: r.x - shadow.0,
        y: r.y - shadow.1,
        ..r
    });
    let secure = is_secure(&raw.role, &raw.states);
    let role = element_role(raw, has("multi line"));
    let mut states = States::empty();
    for (on, bit) in [
        (has("sensitive") || has("enabled"), States::ENABLED),
        (has("focused"), States::FOCUSED),
        (has("selected"), States::SELECTED),
        (is_checked(raw), States::CHECKED),
        (has("expanded"), States::EXPANDED),
        (has("busy"), States::BUSY),
        (secure, States::SECURE),
        (has("required"), States::REQUIRED),
        (has("invalid entry"), States::INVALID),
        (rel.is_some_and(|r| outside(&r, window)), States::OFFSCREEN),
    ] {
        states.set(bit, on);
    }
    let value = if secure {
        None
    } else {
        // Firefox puts a stray U+FEFF after a character outside the BMP
        // ("😀"): it is no part of what the field holds.
        raw.value
            .as_deref()
            .map(|t| {
                NodeValue::Text(
                    cut(&t.replace('\u{feff}', ""), pap_tree::MAX_VALUE_BYTES).to_string(),
                )
            })
            .or(raw.current_value.map(NodeValue::Number))
    };
    Node {
        key: raw
            .accessible_id
            .as_deref()
            .map(label)
            .filter(|k| !k.is_empty()),
        role,
        role_raw: (role == Role::Unknown && !raw.role.is_empty()).then(|| label(&raw.role)),
        name: atspi_text(&raw.name),
        description: shown_marks(raw, role) + &atspi_text(&raw.description),
        value,
        states,
        bounds: rel.and_then(rect_i),
        actions: node_verbs(raw, states.contains(States::EXPANDED)),
        ..Node::default()
    }
}

/// A string as the string table will carry it: at most
/// `pap_schema::MAX_STRING_BYTES`, cut at a character boundary (the same
/// cut `plutos_risk` reads through, `pap_tree::wire_text`).
pub(crate) fn label(s: &str) -> String {
    pap_tree::wire_text(s).to_string()
}

/// Plutos's own marks on a button, from the words it shows (its Text) and
/// its name (Task 44f, ADR-0044), put in front of its description after the
/// page's strings were scrubbed of mark brackets, so they are Plutos's:
/// - no visible words at all (an icon, a picture): `not shown on screen`,
///   as its name is only a label for screen readers;
/// - visible words other than its name: `the screen shows: WORDS`.
///
/// Either makes a press on a page ask (`node_risk`), with the higher risk
/// of the two. Nothing when the button has no Text to read.
fn shown_marks(raw: &Raw, role: Role) -> String {
    if !matches!(role, Role::Button | Role::DefaultButton) {
        return String::new();
    }
    let Some(shown) = raw.shown.as_deref() else {
        return String::new();
    };
    // The embedded-object character stands for a child (an icon), and
    // Firefox's stray byte-order mark is no word.
    let shown: String = shown
        .chars()
        .filter(|c| !matches!(c, '\u{fffc}' | '\u{feff}'))
        .collect();
    let norm = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    if !pap_tree::has_words(&shown) {
        return format!(
            "{}not shown on screen{}",
            pap_tree::MARK_OPEN,
            pap_tree::MARK_CLOSE
        );
    }
    let shown = atspi_text(&shown);
    if norm(&shown) == norm(&atspi_text(&raw.name)) {
        return String::new();
    }
    format!(
        "{}the screen shows: {}{}",
        pap_tree::MARK_OPEN,
        norm_spaces(&shown),
        pap_tree::MARK_CLOSE
    )
}

/// `s` with its runs of spaces and line breaks as one space.
fn norm_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Brackets that open and close Plutos's marks (Task 44e), and the ones
/// that look like them: as `outside.ts` scrubs them from a page's strings.
const MARK_LOOKALIKES: &[char] = &[
    '\u{27e6}', '\u{27e7}', '\u{301a}', '\u{301b}', '\u{27ea}', '\u{27eb}', '\u{27ec}', '\u{27ed}',
    '\u{2772}', '\u{2773}', '\u{2983}', '\u{2984}', '\u{3010}', '\u{3011}', '\u{3016}', '\u{3017}',
    '\u{3018}', '\u{3019}', '\u{298b}', '\u{298c}',
];

/// A string an app (or a page) gave the accessibility bus, as a node
/// carries it: [`label`], with no mark brackets or look-alikes (each a
/// space), so only Plutos's own route (the add-on) ever brings a mark, and
/// a page read through the bridge can't write one (Task 44f).
pub(crate) fn atspi_text(s: &str) -> String {
    if !s.contains(MARK_LOOKALIKES) {
        return label(s);
    }
    let clean: String = s
        .chars()
        .map(|c| if MARK_LOOKALIKES.contains(&c) { ' ' } else { c })
        .collect();
    label(&clean)
}

/// `s` cut to at most `max` bytes at a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Wholly outside a `(width, height)` window at the origin.
fn outside(r: &Rect, (w, h): (f64, f64)) -> bool {
    let all = [r.x, r.y, r.width, r.height, w, h];
    all.iter().all(|v| v.is_finite())
        && !(r.x < w && r.x + r.width > 0.0 && r.y < h && r.y + r.height > 0.0)
}

/// Whole pixels; None if any number isn't finite.
pub(crate) fn rect_i(r: Rect) -> Option<RectI> {
    let all = [r.x, r.y, r.width, r.height];
    if !all.iter().all(|v| v.is_finite()) {
        return None;
    }
    // `as` saturates at the i32 range.
    Some(RectI {
        x: r.x.round() as i32,
        y: r.y.round() as i32,
        w: r.width.round().max(0.0) as i32,
        h: r.height.round().max(0.0) as i32,
    })
}

/// AT-SPI action names as standard verb indices, sorted, each once. Names
/// are compared without case (Qt says "Press").
pub fn verbs(actions: &[String], expanded: bool) -> Vec<u32> {
    let mut out: Vec<u32> = actions
        .iter()
        .filter_map(|a| match a.to_lowercase().as_str() {
            "click" | "press" | "activate" => Some(VERB_PRESS),
            "expand or contract" if expanded => Some(VERB_COLLAPSE),
            "expand or contract" => Some(VERB_EXPAND),
            "focus" => Some(VERB_FOCUS),
            _ => None,
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The standard verbs of one object (Task 41): those its AT-SPI actions
/// name ([`verbs`]), and `focus` and `set_value` for a field whose text can
/// be set (`EditableText`, `editable`, not secure) or a slider, spin button
/// or dial with a value. A secure field never offers `set_value`, and a
/// text field's `activate` (its Enter key) is not a press.
pub fn node_verbs(raw: &Raw, expanded: bool) -> Vec<u32> {
    let text = takes_text(raw);
    let actions: Vec<String> = offered(raw).map(|(_, a)| a.clone()).collect();
    let mut out = verbs(&actions, expanded);
    let secure = is_secure(&raw.role, &raw.states);
    let number = raw.current_value.is_some() && settable_value_role(&raw.role);
    if !secure && (text || number) {
        out.extend([VERB_FOCUS, VERB_SET_VALUE]);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The object takes typed text (`EditableText` and `editable`).
fn takes_text(raw: &Raw) -> bool {
    raw.editable_text && raw.states.iter().any(|s| s == "editable")
}

/// The object's AT-SPI actions a verb may use, with their indices: all but
/// a text field's "activate", which is its Enter key, not a press (a click
/// on the field must stay a click; it puts the caret there).
fn offered(raw: &Raw) -> impl Iterator<Item = (usize, &String)> {
    let text = takes_text(raw);
    raw.actions
        .iter()
        .enumerate()
        .filter(move |(_, a)| !(text && a.eq_ignore_ascii_case("activate")))
}

/// The index of the AT-SPI action that does standard verb `verb` on the
/// object as it is now (by [`node_verbs`]'s rules), if it offers one.
pub fn action_index(raw: &Raw, verb: u32) -> Option<usize> {
    let expanded = raw.states.iter().any(|s| s == "expanded");
    offered(raw)
        .find(|(_, a)| verbs(std::slice::from_ref(*a), expanded).contains(&verb))
        .map(|(i, _)| i)
}

/// Whether the object is checked (or a pressed toggle button), as the
/// bridge reads it.
pub fn is_checked(raw: &Raw) -> bool {
    let has = |s: &str| raw.states.iter().any(|x| x == s);
    has("checked") || (raw.role == "toggle button" && has("pressed"))
}

/// Roles whose `Value.CurrentValue` is a setting, not a reading.
pub fn settable_value_role(role: &str) -> bool {
    matches!(role, "slider" | "spin button" | "dial")
}

/// An object's role as a node carries it: [`pap_role`], except that a page's
/// `<button>` is a button whatever ARIA role the page gives it, and so is
/// an `<input>` unless the browser itself says it takes text (its text
/// can be edited now, or Firefox's `text-input-type`): its role is
/// the page's word, so with no such sign it counts as a button, which may
/// submit a form (Task 44f). A checkbox or radio `<input>` the page gave
/// no role of its own is one by the browser's word (its type), and keeps
/// its role; one the page gave a role is a button: fail closed.
pub fn element_role(raw: &Raw, multi_line: bool) -> Role {
    let role = pap_role(&raw.role, multi_line);
    let by_type = !raw.page_role && matches!(role, Role::CheckBox | Role::RadioButton);
    match raw.tag.as_deref() {
        Some("button") => Role::Button,
        // Firefox gives a button the editable-text interface too: a field
        // is one whose text can be edited now (`editable`).
        Some("input") if !(takes_text(raw) || raw.text_input || by_type) => Role::Button,
        _ => role,
    }
}

/// An AT-SPI role name (as libatspi names it) as an AccessKit role. A
/// `text` with the `multi line` state is a text area. Unlisted names are
/// `Unknown`.
pub fn pap_role(atspi_role: &str, multi_line: bool) -> Role {
    use Role::*;
    match atspi_role {
        "frame" | "window" | "input method window" => Window,
        "dialog" | "file chooser" | "color chooser" | "font chooser" | "option pane" => Dialog,
        "alert" => AlertDialog,
        "popup menu" | "menu" => Menu,
        "menu bar" => MenuBar,
        "menu item" | "tearoff menu item" => MenuItem,
        "check menu item" => MenuItemCheckBox,
        "radio menu item" => MenuItemRadio,
        "push button" | "button" | "toggle button" | "push button menu" => Button,
        "check box" => CheckBox,
        "switch" => Switch,
        "radio button" => RadioButton,
        "combo box" | "autocomplete" => ComboBox,
        "slider" | "dial" => Slider,
        "spin button" => SpinButton,
        "text" | "entry" | "editbar" if multi_line => MultilineTextInput,
        "text" | "entry" | "editbar" => TextInput,
        "password text" => PasswordInput,
        "date editor" => DateInput,
        "terminal" => Terminal,
        "label" | "static" | "accelerator label" => Label,
        "caption" => Caption,
        "link" => Link,
        "heading" => Heading,
        "paragraph" => Paragraph,
        "image" | "icon" | "desktop icon" | "image map" => Image,
        "page tab" => Tab,
        "page tab list" => TabList,
        "list" => List,
        "list box" => ListBox,
        "list item" => ListItem,
        "table" => Table,
        "tree" => Tree,
        "tree table" => TreeGrid,
        "tree item" => TreeItem,
        "table row" => Row,
        "table cell" => Cell,
        "table column header" | "column header" => ColumnHeader,
        "table row header" | "row header" => RowHeader,
        "document web" => RootWebArea,
        "document frame"
        | "document text"
        | "document spreadsheet"
        | "document presentation"
        | "document email" => Document,
        "panel" | "filler" | "section" | "html container" | "layered pane" | "root pane"
        | "glass pane" | "viewport" | "split pane" | "directory pane" | "redundant object"
        | "embedded" => GenericContainer,
        "grouping" => Group,
        "scroll pane" => ScrollView,
        "scroll bar" => ScrollBar,
        "separator" => Splitter,
        "tool bar" => Toolbar,
        "tool tip" => Tooltip,
        "status bar" | "info bar" => Status,
        "progress bar" => ProgressIndicator,
        "level bar" => Meter,
        "title bar" => TitleBar,
        "header" => Header,
        "footer" => Footer,
        "form" => Form,
        "landmark" => Region,
        "article" => Article,
        "block quote" => Blockquote,
        "comment" => Comment,
        "definition" | "description value" => Definition,
        "description list" => DescriptionList,
        "description term" => Term,
        "footnote" => DocFootnote,
        "content deletion" => ContentDeletion,
        "content insertion" => ContentInsertion,
        "mark" => Mark,
        "suggestion" => Suggestion,
        "log" => Log,
        "marquee" => Marquee,
        "math" => Math,
        "timer" => Timer,
        "notification" => Alert,
        "audio" => Audio,
        "video" => Video,
        "canvas" | "drawing area" => Canvas,
        "application" => Application,
        _ => Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn verbs_map_click_press_activate_expand_and_focus() {
        assert_eq!(verbs(&names(&["click"]), false), vec![VERB_PRESS]);
        assert_eq!(
            verbs(&names(&["press", "activate", "Click"]), false),
            vec![VERB_PRESS]
        );
        assert_eq!(
            verbs(&names(&["expand or contract"]), false),
            vec![VERB_EXPAND]
        );
        assert_eq!(
            verbs(&names(&["expand or contract"]), true),
            vec![VERB_COLLAPSE]
        );
        assert_eq!(
            verbs(&names(&["focus", "jump", "showmenu", "click"]), false),
            vec![VERB_PRESS, VERB_FOCUS]
        );
        assert!(verbs(&[], false).is_empty());
    }

    #[test]
    fn roles_are_accesskit_roles() {
        assert_eq!(pap_role("frame", false), Role::Window);
        assert_eq!(pap_role("button", false), Role::Button);
        assert_eq!(pap_role("push button", false), Role::Button);
        assert_eq!(pap_role("text", false), Role::TextInput);
        assert_eq!(pap_role("text", true), Role::MultilineTextInput);
        assert_eq!(pap_role("entry", true), Role::MultilineTextInput);
        assert_eq!(pap_role("password text", true), Role::PasswordInput);
        assert_eq!(pap_role("label", false), Role::Label);
        assert_eq!(pap_role("document web", false), Role::RootWebArea);
        assert_eq!(pap_role("frobnicator", false), Role::Unknown);
        assert_eq!(pap_role("", false), Role::Unknown);
    }

    #[test]
    fn rects_round_and_refuse_non_finite_numbers() {
        let r = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            rect_i(r(1.4, 1.6, 10.5, -3.0)),
            Some(RectI {
                x: 1,
                y: 2,
                w: 11,
                h: 0
            })
        );
        assert_eq!(rect_i(r(f64::NAN, 0.0, 1.0, 1.0)), None);
        assert!(outside(&r(500.0, 0.0, 10.0, 10.0), (480.0, 360.0)));
        assert!(outside(&r(-20.0, 0.0, 10.0, 10.0), (480.0, 360.0)));
        assert!(!outside(&r(470.0, 350.0, 20.0, 20.0), (480.0, 360.0)));
        assert!(!outside(&r(f64::NAN, 0.0, 10.0, 10.0), (480.0, 360.0)));
    }

    #[test]
    fn a_hidden_window_gives_back_what_it_took() {
        let never_show = NeverShow::default();
        let mut cx = BridgeCtx::new(&never_show, &[]);
        let node = |name: &str| Node {
            name: name.into(),
            ..Node::default()
        };
        let at = |p: &str| NodeRef {
            bus: ":1.1".into(),
            path: p.into(),
        };
        assert!(cx.admit(&node("kept"), 0));
        cx.used.see(&at("/kept"));
        let before = (cx.used.nodes, cx.used.bytes, cx.used.string_bytes);
        let mark = cx.used.mark();
        assert!(cx.admit(&node("dropped"), 1));
        assert!(cx.admit(&node("kept"), 2));
        cx.used.see(&at("/dropped"));
        cx.used.rollback(mark);
        assert_eq!((cx.used.nodes, cx.used.bytes, cx.used.string_bytes), before);
        assert!(cx.used.strings.contains("kept") && !cx.used.strings.contains("dropped"));
        assert!(cx.used.seen.contains(&at("/kept")) && !cx.used.seen.contains(&at("/dropped")));
    }

    #[test]
    fn cut_keeps_whole_characters() {
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(cut("héllo", 3), "hé");
        assert_eq!(cut("abc", 10), "abc");
    }
}
