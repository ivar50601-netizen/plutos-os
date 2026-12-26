//! The merged desktop tree (Task 4): every window the read covers, as one
//! PAP tree for agentd, and the trees the helper sent lately.
//!
//! The tree:
//! - The root is a `Desktop` node with key `desktop` and the screens'
//!   bounds. Its children are the protected Plutos surfaces (role `Pane`,
//!   named "Plutos", no actions, in front), then the windows, front to back.
//! - A window node's key is `window.<app_id>` and its bounds are the
//!   compositor's rectangle in screen points. Every node under it has screen
//!   bounds too (the window's origin is added to the bridge's).
//! - A window hidden whole is one window node with `HIDDEN`, no children,
//!   and today's name: `""` for never-show (and then no key either, so not
//!   even its app id is sent), else `UNANSWERED_NAME`. Its title never
//!   leaves the helper (F9).
//! - A canvas window (Task 34): a window with no tree to read (no provider,
//!   and the bridge reads nothing of it) whose app has the `pixels` right is
//!   one window node, named by its title, with one `Canvas` child covering
//!   it, so the agent's loop is the same as for a provider's canvas. The
//!   right is the app's real identity's (its scene's app, else its process's
//!   app), never what the window calls itself, and a scene's own rights must
//!   allow it too; a never-show window, or a process in no app, never is
//!   one. Without the right the window stays hidden whole. A provider's own
//!   canvas nodes are its tree's, kept as they are, siblings and all.
//! - While a system prompt is open, the root has one child: a window node
//!   named "A system prompt is open", `HIDDEN`, with no children. Nothing
//!   is read.
//!
//! Sources (Task 16). Each window is read from one source: its app's own
//! tree (a native source: from its ring, matched by the compositor's window
//! id), else the AT-SPI bridge, else it is hidden whole. A never-show window
//! is hidden whole whatever its source, and so is a window whose ring the
//! compositor says is a never-show app's, whatever app id the window gives
//! itself. The shell's surfaces sit under the root itself, with key
//! `shell.<surface>`, the screen bounds the compositor gives and no actions
//! (F15); only a read of the whole desktop has them. The root's children
//! stay front to back as the compositor stacks them: the dock, the menu bar
//! and the app grid after the protected panes and before the windows, the
//! home (on the bottom layer) after the windows. A native tree is the helper's to trust in nothing:
//! - its window node is the compositor's window (title, key, rectangle);
//! - its ids are the helper's (`SourceKey::Native`, one serial per
//!   connection), so a provider can't name or reuse another node, and when
//!   its source goes its nodes go with it: the bridge reads the window on
//!   the next read, and a ref into the gone tree names nothing;
//! - its bounds are the surface's: the window's origin is added, and they
//!   are cut to the window (a node wholly outside it is `OFFSCREEN`, with
//!   no bounds);
//! - `HIDDEN` is cleared; a secure node (or a password field) has no value
//!   and nothing under it, a field around one has no value, and with `see
//!   text` off for its app no node has one (a scene without that right
//!   has none from the bridge either);
//! - each source's standard verbs (1-9) stay 1-9; its app verbs get fresh
//!   desktop indices from 100 (`VerbAlloc`), and [`Desktop::action_source`]
//!   and [`Desktop::node_source`] turn them back into the source's own (F16);
//! - it counts against the same response caps as the bridge's nodes.
//!
//! A browser's document (Task 44c, `browser`) is a native source of no
//! window: when the bridge reads a page the add-on sent the tree of (see
//! `bridge`), that tree goes under the page's node, as a native tree goes
//! in its window (the helper's ids, bounds placed at the page and cut to
//! it, values only with the site's `see text`, none that holds a card
//! number, no app verbs). Only the page's node carries its site; the
//! document's address never leaves the helper.
//!
//! Plutos Browser's pages (Task 45h) are in its window's own tree: the
//! browser stamps each tab's `Document` node with the site of the view's own
//! address. Only a scene whose app is one of `pap_tree::SITE_READERS` (by the
//! compositor's identity) may name a site; every other provider's word for
//! one is dropped. In such a window the helper is the gate, as the bridge is
//! for other browsers' pages:
//! - a page (a node with a site, or a `Document` right under a `Tab`) is read
//!   only when the session's site rights give its site `see`, its values
//!   only with its `see text`; inside it nothing is a window, a page or a
//!   pane, there are no app verbs and no card numbers, and a part naming
//!   another site is one closed node named for it;
//! - otherwise (no rights yet, a no, a never-show site, no site) it is one
//!   closed node: `HIDDEN`, its site when it has one (none for a never-show
//!   site), no name and nothing under it. The window's title goes, and so do
//!   every tab's title and the page's title and host from the window's
//!   other names and values (the tab strip, the address bar);
//! - the browser's own parts show an open page's site, never its whole
//!   address, and a tab that isn't the one shown has no title.
//!
//! The helper keeps the last [`KEEP_MIRRORS`] trees it sent, keyed by the
//! seq of their last frame, so a `PapRead` from any of them gets a diff
//! (`serve`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use pap_tree::{Mirror, Node, NodeValue, RectI, Refs, Role, Shape, States};
use pikko_agent::computer::pap::PapScope;
use pikko_agent::computer::{Element, ElementId, NeverShow, Rect};

use super::bridge::{
    BridgeCtx, BridgeRead, Caps, DocOffer, Hidden, RESERVED_STRING_BYTES, RESERVED_STRINGS,
    WRAP_DEPTH, bridge_windows, chrome_address, label, rect_i, scrub_node,
};
pub use super::browser::DocPlace;
use super::ids::{FIRST_APP_VERB, IdAlloc, KEEP_READS, SourceKey, VerbAlloc};
use super::ink::Ink;
pub use super::sources::SourceRef;
use super::sources::{
    NativeSource, PIXELS, SEE_TEXT, SHELL_KEY, SharedSources, Sources, shell_sources,
    window_sources,
};
use crate::pikko::atspi::{AtspiRead, AtspiTree};
use crate::pikko::read_plan::private;
use crate::pikko::windows::CompWindow;
use crate::walk::hidden_whole_app;
use pap_tree::Action;

/// How many sent trees are kept for diffs (the ids of the same reads are
/// kept too, `ids::KEEP_READS`).
pub const KEEP_MIRRORS: usize = KEEP_READS as usize;
/// Kept trees cost at most about this much memory, the newest one aside:
/// older ones are dropped first, and a `since` naming one gets a snapshot.
pub const KEPT_BYTES: usize = 96 * 1024 * 1024;

pub const DESKTOP_KEY: &str = "desktop";
pub const SYSTEM_PROMPT_NAME: &str = "A system prompt is open";
pub const PROTECTED_NAME: &str = "Plutos";
pub(super) const WINDOW_KEY: &str = "window.";

/// What a mirror node costs in memory: about `pap_tree`'s own estimate.
const NODE_COST: usize = 320 + 8;

/// What one read sees besides the accessibility tree.
pub struct View<'a> {
    /// The compositor's windows (any order; minimised ones are left out).
    pub windows: &'a [CompWindow],
    pub screens: &'a [Rect],
    pub never_show: &'a NeverShow,
    /// The app id a process's systemd or Snap scope names.
    pub scope_of: &'a dyn Fn(i32) -> Option<String>,
    /// The shell's guard: a system prompt is open.
    pub system_prompt: bool,
    /// The shell's guard: Plutos's own surfaces, in screen points.
    pub protected: &'a [Rect],
    /// Trees from the apps and the shell themselves; None reads every
    /// window through the bridge.
    pub native: Option<&'a SharedSources>,
}

/// One read's tree, before it is sent.
pub struct Built {
    pub mirror: Mirror,
    /// Windows hidden whole because they weren't read completely (or the
    /// response was full). Counted for the log (Task 8), never named.
    pub hidden_unread: usize,
    /// The walker's budget (nodes or time) ran out during the read.
    pub budget_spent: bool,
}

struct Kept {
    seq: u64,
    mirror: Mirror,
    bytes: usize,
}

/// The helper's desktop: node ids for the session, the trees it sent, and
/// the next frame seq.
pub struct Desktop {
    ids: IdAlloc,
    /// Native sources' app verbs, as desktop indices.
    verbs: VerbAlloc,
    /// The native sources at the last read: serial -> tag.
    live: HashMap<u64, u32>,
    /// Apps whose `see text` right is off: no value of theirs is sent.
    no_text: HashSet<String>,
    /// Apps with the `pixels` right: a window of theirs with no tree is a
    /// canvas, not hidden whole. Empty until told (fail closed).
    pixels: HashSet<String>,
    kept: VecDeque<Kept>,
    next_seq: u64,
    caps: Caps,
    /// The AT-SPI window object each window was last read from by the
    /// bridge (Task 41).
    bridge_roots: HashMap<u32, crate::pikko::atspi::NodeRef>,
    /// The sites' rights a text-loop session decided (Task 44a). None: no
    /// browser's page is read.
    sites: Option<HashMap<String, u8>>,
    /// Where each browser document's tree was last placed (Task 44c), by
    /// its source's serial.
    doc_places: HashMap<u64, DocPlace>,
    /// Each screen's device scale, by output name, as the compositor said
    /// last (Task 44c). Empty: no browser document is placed.
    output_scales: HashMap<String, f64>,
    /// Pictures of the screens for the next read only (Task 44g): an
    /// outside page's words are read where they show. None: none are.
    ink: Option<Ink>,
    /// Where each browser window's open page was last read, in screen
    /// points (Task 44g): what a picture for its words is cut to.
    page_areas: HashMap<u32, Rect>,
}

/// Where a desktop app-verb index goes: the source, its own index, and the
/// verb's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerbRoute {
    pub source: SourceRef,
    pub index: u32,
    pub id: String,
}

/// Where a desktop node came from ([`Desktop::node_origin`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeOrigin {
    /// A native source's node, and the provider's own id for it.
    Native(SourceRef, u64),
    /// Read by the AT-SPI bridge.
    Bridge,
    /// The helper's own: the root, a window node, a protected pane.
    Helper,
    /// Not remembered, or its source has gone.
    Gone,
}

/// A window's (or shell surface's) native source, as matched before the
/// read: the source and its root's id then.
#[derive(Clone)]
struct Claim {
    src: SourceRef,
    root: u64,
}

/// The native sources one read uses.
#[derive(Default)]
struct Claims {
    /// By compositor window id.
    windows: HashMap<u32, Claim>,
    /// Shell surfaces, by key (`shell.<surface>`).
    shell: Vec<(String, Claim)>,
    scenes: Scenes,
    /// The browsers' documents that may be placed: the tab shown, with a
    /// tree (Task 44c).
    docs: Vec<DocOffer>,
}

/// Windows with a scene (with a tree or not): the app the compositor says
/// they are, whether its text may be read, and whether it may be captured.
#[derive(Default)]
struct Scenes(HashMap<u32, (String, bool, bool)>);

impl Scenes {
    fn of(sources: &Sources) -> Scenes {
        let mut out = Scenes::default();
        for (_, s) in sources.iter() {
            let Some(id) = s.window_id.and_then(|id| u32::try_from(id).ok()) else {
                continue;
            };
            let text = s.rights & SEE_TEXT != 0;
            let pixels = s.rights & PIXELS != 0;
            out.0
                .entry(id)
                .and_modify(|(_, t, p)| {
                    *t &= text;
                    *p &= pixels;
                })
                .or_insert_with(|| (s.app_id.clone(), text, pixels));
        }
        out
    }

    fn app(&self, window: u32) -> Option<&str> {
        self.0.get(&window).map(|(app, _, _)| app.as_str())
    }

    /// Whether the window's text may be sent, at the end of a read that
    /// began with these: the student may have said no meanwhile, and a
    /// scene that went may have gone because of it.
    fn see_text(&self, window: u32, now: &Scenes) -> bool {
        let text = |s: &Scenes| s.0.get(&window).map(|(_, text, _)| *text);
        match (text(self), text(now)) {
            (Some(then), now) => then && now == Some(true),
            (None, now) => now.unwrap_or(true),
        }
    }

    /// The compositor's word on capturing the window, as `see_text`: None
    /// when it had no scene then or now (the helper's own list decides).
    fn pixels(&self, window: u32, now: &Scenes) -> Option<bool> {
        let px = |s: &Scenes| s.0.get(&window).map(|(_, _, px)| *px);
        match (px(self), px(now)) {
            (Some(then), now) => Some(then && now == Some(true)),
            (None, now) => now,
        }
    }
}

impl Default for Desktop {
    fn default() -> Self {
        Desktop::new()
    }
}

impl Desktop {
    /// Frame seqs start at a random value each time the helper starts, so an
    /// agentd mirror left from a helper that was restarted never names a seq
    /// this one sent (it would get a diff against the wrong tree).
    pub fn new() -> Desktop {
        Desktop::starting_at(boot_seq())
    }

    /// Frame seqs start at `seq` (tests).
    pub fn starting_at(seq: u64) -> Desktop {
        Desktop {
            ids: IdAlloc::new(),
            verbs: VerbAlloc::new(),
            live: HashMap::new(),
            no_text: HashSet::new(),
            pixels: HashSet::new(),
            kept: VecDeque::new(),
            next_seq: seq.max(1),
            caps: Caps::desktop(),
            bridge_roots: HashMap::new(),
            sites: None,
            doc_places: HashMap::new(),
            output_scales: HashMap::new(),
            ink: None,
            page_areas: HashMap::new(),
        }
    }

    /// Pictures of the screens, taken just before the next read, which uses
    /// them once (Task 44g): an outside page's static words are read only
    /// where they show as text. None reads none.
    pub fn set_ink(&mut self, ink: Option<Ink>) {
        self.ink = ink;
    }

    /// Whether a page's words may be read at all: the session gave some
    /// site its text right (Task 44a, 44g).
    pub fn sites_with_text(&self) -> bool {
        self.sites
            .as_ref()
            .is_some_and(|m| m.values().any(|r| r & 2 != 0))
    }

    /// Where each browser window's open page was last read, in screen
    /// points, by compositor window id (Task 44g).
    pub fn page_areas(&self) -> &HashMap<u32, Rect> {
        &self.page_areas
    }

    /// Where the document of source `serial` was last placed (Task 44c).
    pub fn doc_place(&self, serial: u64) -> Option<&DocPlace> {
        self.doc_places.get(&serial)
    }

    /// Each screen's device scale, by output name, as the compositor says
    /// now (Task 44c): a browser's document is placed only when the scale
    /// its browser reports is that of the screen its window is on.
    pub fn set_output_scales(&mut self, scales: HashMap<String, f64>) {
        self.output_scales = scales;
    }

    /// The sites' rights a text-loop session decided (Task 44a), by site:
    /// from the next read, a browser's page is read only when its site has
    /// `see` here. None (no session) reads no page.
    pub fn set_sites(&mut self, sites: Option<HashMap<String, u8>>) {
        self.sites = sites;
    }

    /// The rights the session decided for `site` (Task 44a): none unless
    /// told.
    pub fn site_rights(&self, site: &str) -> u8 {
        self.sites
            .as_ref()
            .and_then(|m| m.get(site))
            .copied()
            .unwrap_or(0)
    }

    /// Turns `see text` for `app_id` on or off: while it is off no value of
    /// that app's (native or bridge) is sent. In stage 2 it is on for every
    /// built-in app.
    pub fn set_see_text(&mut self, app_id: &str, on: bool) {
        if on {
            self.no_text.remove(app_id);
        } else {
            self.no_text.insert(app_id.to_owned());
        }
    }

    /// Turns `pixels` for `app_id` (an app's real identity) on or off: while
    /// it is on, a window of that app with no tree is a canvas node instead
    /// of hidden whole (see the module docs). Off for every app until told.
    pub fn set_pixels(&mut self, app_id: &str, on: bool) {
        if on {
            self.pixels.insert(app_id.to_owned());
        } else {
            self.pixels.remove(app_id);
        }
    }

    /// The `pixels` list from the rights a text-loop session decided (Task
    /// 24), keyed by each app's real identity: exactly the apps whose
    /// decided rights have `pixels`. None (no session) clears it.
    pub fn pixels_from(&mut self, decided: Option<&HashMap<String, u8>>) {
        self.pixels = decided
            .into_iter()
            .flatten()
            .filter(|(_, r)| u32::from(**r) & PIXELS != 0)
            .map(|(app, _)| app.clone())
            .collect();
    }

    /// True when window `w`, which has no tree, may stand as a canvas: its
    /// app's real identity (`who`: the compositor's scene app, else its
    /// process's app) has the `pixels` right, it isn't never-show, and its
    /// scene (if it has one) allows capture too (`scene_pixels`).
    fn canvas_allowed(
        &self,
        w: &CompWindow,
        never_show: &NeverShow,
        who: Option<&str>,
        scene_pixels: Option<bool>,
    ) -> bool {
        if scene_pixels == Some(false) || private(w, never_show) {
            return false;
        }
        who.is_some_and(|app| {
            !app.is_empty() && !hidden_whole_app(app, never_show) && self.pixels.contains(app)
        })
    }

    /// The native source of node `id` and the provider's own id for it, for
    /// an invoke (Task 17). None for a node the bridge read, a helper node,
    /// an id no longer remembered, and once its source has gone.
    pub fn node_source(&self, id: u64) -> Option<(SourceRef, u64)> {
        match self.ids.source_of(id)? {
            SourceKey::Native { serial, id } => Some((self.source_ref(*serial)?, *id)),
            _ => None,
        }
    }

    /// Where node `id` came from, for an invoke (Task 17): a native
    /// source's node (and the provider's own id for it), a node the bridge
    /// read, one of the helper's own (the root, a window it hid or read
    /// whole, a protected pane, a window's canvas), or gone (an id no
    /// longer remembered, or whose source went at the last read).
    pub fn node_origin(&self, id: u64) -> NodeOrigin {
        match self.ids.source_of(id) {
            None => NodeOrigin::Gone,
            Some(SourceKey::Native { serial, id }) => match self.source_ref(*serial) {
                Some(r) => NodeOrigin::Native(r, *id),
                None => NodeOrigin::Gone,
            },
            Some(SourceKey::Atspi { .. }) => NodeOrigin::Bridge,
            Some(_) => NodeOrigin::Helper,
        }
    }

    /// The AT-SPI object the bridge read as node `id` (Task 41), while its
    /// id is remembered.
    pub fn atspi_object(&self, id: u64) -> Option<crate::pikko::atspi::NodeRef> {
        match self.ids.source_of(id)? {
            SourceKey::Atspi { bus, path } => Some(crate::pikko::atspi::NodeRef {
                bus: bus.clone(),
                path: path.clone(),
            }),
            _ => None,
        }
    }

    /// The AT-SPI window object compositor window `window` was last read
    /// from by the bridge.
    pub fn bridge_root(&self, window: u32) -> Option<&crate::pikko::atspi::NodeRef> {
        self.bridge_roots.get(&window)
    }

    /// The compositor window node `id` stands for, if it is a window node.
    pub fn window_of_node(&self, id: u64) -> Option<u32> {
        match self.ids.source_of(id)? {
            SourceKey::Window { id } => Some(*id),
            _ => None,
        }
    }

    /// Whether `app_id`'s values may be read (see [`Desktop::set_see_text`]).
    pub fn sees_text(&self, app_id: &str) -> bool {
        !self.no_text.contains(app_id)
    }

    /// Node `id` as the newest tree sent that has it.
    pub fn sent_node(&self, id: u64) -> Option<&Node> {
        self.kept.iter().rev().find_map(|k| k.mirror.node(id))
    }

    /// The source of app verb `index` (a desktop index, 100 and up), the
    /// source's own index for it and the verb's id (F16). None for a
    /// standard verb (1-9: each source's own, routed by the node), an index
    /// never handed out, one whose source index has become another verb
    /// since a read, and once its source has gone.
    ///
    /// Contract for invokes: between reads a source may say its index is
    /// another verb, so this alone doesn't make an invoke safe. Use
    /// [`Desktop::live_verb`], which also checks the source's descriptor
    /// now.
    pub fn action_source(&self, index: u32) -> Option<VerbRoute> {
        let (serial, own, id) = self.verbs.route(index)?;
        Some(VerbRoute {
            source: self.source_ref(serial)?,
            index: own,
            id: id.to_owned(),
        })
    }

    /// As [`Desktop::action_source`], only while it is still true in
    /// `sources`: the same source (serial) is connected, and its descriptor
    /// at that index is the same verb. What an invoke sends to.
    pub fn live_verb(&self, index: u32, sources: &Sources) -> Option<VerbRoute> {
        let r = self.action_source(index)?;
        let s = sources.by_ref(&r.source)?;
        (s.mirror.action(r.index)?.id == r.id).then_some(r)
    }

    fn source_ref(&self, serial: u64) -> Option<SourceRef> {
        let tag = *self.live.get(&serial)?;
        Some(SourceRef { tag, serial })
    }

    /// Which windows and shell surfaces have a native tree now (the sources
    /// are held only for this). Forgets the ids and verbs of sources that
    /// went.
    fn claims(&mut self, view: &View) -> Claims {
        let mut out = Claims::default();
        self.live.clear();
        if let Some(shared) = view.native {
            let sources = lock(shared);
            self.live = sources.iter().map(|(&tag, s)| (s.serial, tag)).collect();
            let claim = |tag: u32| {
                sources.get(tag).map(|s| Claim {
                    src: SourceRef {
                        tag,
                        serial: s.serial,
                    },
                    root: s.mirror.root_id(),
                })
            };
            out.windows = window_sources(&sources, view.windows)
                .into_iter()
                .filter_map(|(w, tag)| Some((w, claim(tag)?)))
                .collect();
            // A surface two sources claim is neither's.
            let all = shell_sources(&sources);
            let mut count: HashMap<&str, usize> = HashMap::new();
            for (key, _) in &all {
                *count.entry(key.as_str()).or_default() += 1;
            }
            let mut shell: Vec<(String, Claim)> = all
                .iter()
                .filter(|(key, _)| count[key.as_str()] == 1)
                .filter_map(|(key, tag)| Some((key.clone(), claim(*tag)?)))
                .collect();
            shell.sort_by(|a, b| a.0.cmp(&b.0));
            out.shell = shell;
            out.scenes = Scenes::of(&sources);
            out.docs = sources
                .iter()
                .filter_map(|(&tag, s)| {
                    let d = s.document.as_ref()?;
                    // Its width on the screen, at the zoom the browser
                    // reports: unknown, and it is never offered.
                    let width = f64::from(s.mirror.root()?.bounds?.w) * d.points_per_css()?;
                    (d.front && d.site.is_some() && !s.unread).then(|| DocOffer {
                        owner: d.owner,
                        url: d.url.clone(),
                        src: SourceRef {
                            tag,
                            serial: s.serial,
                        },
                        width,
                        scale: d.scale,
                    })
                })
                .collect();
        }
        let live = &self.live;
        self.ids.forget_native(|s| live.contains_key(&s));
        self.verbs.forget_sources(|s| live.contains_key(&s));
        self.doc_places.retain(|s, _| live.contains_key(s));
        out
    }

    /// The element a PAP ref names now (see `ref_element_seen`): the
    /// desktop is read again (All scope), so a window that moved since the
    /// last answer is clicked where it is. A key is resolved in the tree
    /// kept under `pap_seq`, the one the model saw; with no seq, or one no
    /// longer kept, it must be unique on the whole desktop. The newest tree
    /// answered is never assumed: another reader (`pikko pap dump`, or a
    /// read after focus moved) may have been answered since.
    pub fn ref_now<R: AtspiRead>(
        &mut self,
        tree: Option<&mut AtspiTree<R>>,
        view: &View,
        r: &str,
        pap_seq: Option<u64>,
    ) -> Option<Element> {
        let now = self
            .build(tree, view, &PapScope::All, &Shape::default())
            .mirror;
        let seen = pap_seq.and_then(|seq| self.kept(seq));
        ref_element_seen(&now, seen, r)
    }

    /// Node ids start at `first` (tests; they start at a random value
    /// otherwise, see `IdAlloc::new`).
    pub fn ids_from(self, first: u64) -> Desktop {
        Desktop {
            ids: IdAlloc::starting_at(first),
            ..self
        }
    }

    pub fn with_caps(self, caps: Caps) -> Desktop {
        Desktop { caps, ..self }
    }

    /// Reads the windows `scope` covers into one desktop tree (see the
    /// module docs). `tree` is None when the accessibility bus can't be
    /// reached: every window is then hidden whole.
    ///
    /// In `Focused` scope every on-screen window of the focused window's app
    /// is read (two windows the accessibility tree can't tell apart are
    /// both hidden), and only the focused one is kept. No other app is
    /// asked anything.
    pub fn build<R: AtspiRead>(
        &mut self,
        tree: Option<&mut AtspiTree<R>>,
        view: &View,
        scope: &PapScope,
        shape: &Shape,
    ) -> Built {
        let root = self.ids.id_for(SourceKey::Desktop);
        let screen = union(view.screens);
        let mut top = Node {
            key: Some(DESKTOP_KEY.into()),
            bounds: screen,
            ..Node::new(root, Role::Desktop)
        };
        let mut nodes: Vec<Node> = Vec::new();
        let mut focus = None;
        let mut out = Built {
            mirror: Mirror::new(),
            hidden_unread: 0,
            budget_spent: false,
        };
        let claims = self.claims(view);
        let mut actions: Vec<Action> = Vec::new();
        if view.system_prompt {
            let id = self.ids.id_for(SourceKey::SystemPrompt);
            top.children.push(id);
            nodes.push(Node {
                name: SYSTEM_PROMPT_NAME.into(),
                states: States::HIDDEN,
                bounds: screen,
                ..Node::new(id, Role::Window)
            });
            focus = Some(id);
        } else {
            for (index, r) in view.protected.iter().enumerate() {
                let id = self.ids.id_for(SourceKey::Protected { index });
                top.children.push(id);
                nodes.push(Node {
                    name: PROTECTED_NAME.into(),
                    bounds: rect_i(*r),
                    ..Node::new(id, Role::Pane)
                });
            }
            let mut on_screen = front_to_back(view.windows);
            for w in &mut on_screen {
                // A window of a never-show app counts as that app's,
                // whatever it calls itself: hidden whole, and not read.
                if let Some(app) = claims.scenes.app(w.id)
                    && hidden_whole_app(app, view.never_show)
                {
                    w.app_id = app.into();
                }
            }
            let on_screen = on_screen;
            // Who each window's app is (Task 24): the one its unit (cgroup)
            // names, as the compositor names it, else the app id the window
            // gives itself. A window giving another id than its unit's is
            // keyed by its unit's and marked unproven.
            let ident: HashMap<u32, Identity> = on_screen
                .iter()
                .map(|w| (w.id, identify(w, view.scope_of)))
                .collect();
            let id_of = |w: &CompWindow| -> String {
                ident
                    .get(&w.id)
                    .map_or_else(|| w.app_id.clone(), |i| i.app.clone())
            };
            let chosen = choose(&on_screen, scope);
            // A never-show window is hidden whole whatever its source.
            let native: HashMap<u32, Claim> = claims
                .windows
                .iter()
                .filter(|(id, _)| {
                    on_screen
                        .iter()
                        .any(|w| w.id == **id && !private(w, view.never_show))
                })
                .map(|(id, c)| (*id, c.clone()))
                .collect();
            // A window whose process is in no unit is never read (by its
            // ring or the bridge): hidden whole, below (the founder's ruling,
            // Task 41). One in a unit that calls itself another app id is
            // read, and only marked unproven. A never-show one still goes to
            // the bridge, which hides it whole without reading it, as
            // never-show.
            let no_unit = |w: &CompWindow| ident.get(&w.id).is_some_and(|i| !i.in_unit);
            let native: HashMap<u32, Claim> = native
                .into_iter()
                .filter(|(id, _)| !on_screen.iter().any(|w| w.id == *id && no_unit(w)))
                .collect();
            // Window ids first, front to back, so they are small and stay put.
            for w in &chosen {
                self.ids.id_for(window_key(w, &native));
            }
            let to_read: Vec<CompWindow> =
                without_native(to_read(&on_screen, &chosen, scope), &native)
                    .into_iter()
                    .filter(|w| !no_unit(w) || private(w, view.never_show))
                    .collect();
            for w in &chosen {
                crate::walk::explain(|| {
                    format!(
                        "window {}: native {}, in a unit {}, read by the bridge {}",
                        w.id,
                        native.contains_key(&w.id),
                        !no_unit(w),
                        to_read.iter().any(|r| r.id == w.id)
                    )
                });
            }
            let sites = self.sites.clone();
            // The pictures are this read's only (Task 44g), and what is
            // drawn over each window: the windows in front, Plutos's own
            // surfaces.
            let ink = self.ink.take();
            let over: HashMap<u32, Vec<Rect>> = on_screen
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    let front = on_screen[..i].iter().map(|o| o.rect);
                    (w.id, front.chain(view.protected.iter().copied()).collect())
                })
                .collect();
            let mut cx = BridgeCtx::new(view.never_show, view.screens)
                .with_caps(self.caps.clone())
                .with_sites(sites.as_ref())
                .with_docs(claims.docs.clone(), self.output_scales.clone())
                .with_ink(ink.as_ref(), over);
            let mut answers: HashMap<u32, BridgeRead> = if to_read.is_empty() {
                HashMap::new()
            } else {
                bridge_windows(tree, &to_read, view.scope_of, &mut self.ids, &mut cx)
                    .into_iter()
                    .collect()
            };
            self.bridge_roots.extend(cx.roots.drain());
            self.page_areas = std::mem::take(&mut cx.page_areas);
            out.budget_spent = cx.budget.nodes_left == 0
                || cx.budget.deadline.is_some_and(|d| Instant::now() >= d);
            let mut keys = OwnStrings::default();
            // The app of each window that may be a canvas (no native tree,
            // nothing read), asked before the sources are held.
            let process_app: HashMap<u32, String> = if self.pixels.is_empty() {
                HashMap::new()
            } else {
                chosen
                    .iter()
                    .filter(|w| !native.contains_key(&w.id))
                    .filter(|w| match answers.get(&w.id) {
                        Some(BridgeRead::HiddenWhole { reason }) => *reason != Hidden::NeverShow,
                        Some(BridgeRead::Read(..)) => false,
                        None => true,
                    })
                    .filter_map(|w| Some((w.id, (view.scope_of)(w.pid)?)))
                    .collect()
            };
            // The sources are held from here to the end of the read only:
            // copying their trees is quick, the bridge's read was not.
            let sources = view.native.map(lock);
            let scenes = sources.as_deref().map(Scenes::of).unwrap_or_default();
            let text_of = |w: &CompWindow| claims.scenes.see_text(w.id, &scenes);
            let source = |c: &Claim| sources.as_deref().and_then(|s| s.by_ref(&c.src));
            // The surfaces under the windows (the home, on the bottom
            // layer): after them, so the root's children stay front to
            // back and a point a window covers is the window's.
            let mut behind: Vec<Node> = Vec::new();
            if matches!(scope, PapScope::All) {
                let screen_rect = screen;
                for (key, c) in &claims.shell {
                    let Some(s) = source(c) else { continue };
                    let place = Place::Shell {
                        key: keys.key(key),
                        screen: screen_rect,
                    };
                    let mut nat = Native {
                        ids: &mut self.ids,
                        verbs: &mut self.verbs,
                        cx: &mut cx,
                        see_text: true,
                        document: None,
                        stamps: false,
                    };
                    if let Some(read) = nat.read(s, place, shape) {
                        if key.strip_prefix(SHELL_KEY).is_some_and(below_windows) {
                            behind.extend(read.nodes);
                        } else {
                            top.children.push(read.nodes[0].id);
                            nodes.extend(read.nodes);
                        }
                    }
                }
            }
            // A settle's look: the focused window only is read.
            let front = choose(&on_screen, &PapScope::Focused).first().map(|w| w.id);
            for w in chosen {
                if matches!(scope, PapScope::Settle) && Some(w.id) != front {
                    // Its id only: no title, key or bounds leave for it.
                    let id = self.ids.id_for(window_key(w, &native));
                    top.children.push(id);
                    nodes.push(Node::new(id, Role::Window));
                    continue;
                }
                let mut inside_focus = None;
                let mut theirs = if let Some(c) = native.get(&w.id) {
                    let place = Place::Window {
                        w,
                        key: keys.window_key(&id_of(w)),
                    };
                    let stamps = source(c).is_some_and(|s| pap_tree::reads_sites(&s.app_id));
                    let mut nat = Native {
                        ids: &mut self.ids,
                        verbs: &mut self.verbs,
                        cx: &mut cx,
                        see_text: !self.no_text.contains(&w.app_id) && text_of(w),
                        document: None,
                        stamps,
                    };
                    match source(c).and_then(|s| nat.read(s, place, shape)) {
                        Some(read) => {
                            actions.extend(read.actions);
                            inside_focus = read.focus;
                            read.nodes
                        }
                        // Its source went during the read (the bridge reads
                        // it next time), or not even its window node fits.
                        None => {
                            crate::walk::explain(|| {
                                format!("window {}: its native tree went", w.id)
                            });
                            out.hidden_unread += 1;
                            vec![Node {
                                key: keys.window_key(&id_of(w)),
                                name: Hidden::Unread.name().into(),
                                states: States::HIDDEN,
                                bounds: rect_i(w.rect),
                                ..Node::new(self.ids.id_for(window_key(w, &native)), Role::Window)
                            }]
                        }
                    }
                } else {
                    let answer = answers.remove(&w.id).unwrap_or_else(|| {
                        crate::walk::explain(|| {
                            format!("window {}: the bridge gave no answer", w.id)
                        });
                        BridgeRead::HiddenWhole {
                            reason: Hidden::Unread,
                        }
                    });
                    match answer {
                        BridgeRead::Read(read, _) => {
                            let see_text = !self.no_text.contains(&w.app_id) && text_of(w);
                            let mut read =
                                window_nodes(read, w, shape, keys.window_key(&id_of(w)), see_text);
                            // The browser's own trees of its pages (Task 44c).
                            for p in cx.placed.remove(&w.id).unwrap_or_default() {
                                let Some(s) = sources.as_deref().and_then(|s| s.by_ref(&p.src))
                                else {
                                    continue;
                                };
                                let Some(at) = read.iter().position(|n| n.id == p.page_id) else {
                                    continue;
                                };
                                let bounds = read[at].bounds;
                                // At the zoom the browser reports, and only
                                // when the document fits the page at it.
                                let Some(zoom) = s
                                    .document
                                    .as_ref()
                                    .and_then(|d| d.points_per_css())
                                    .filter(|z| fits_at(s, *z, bounds))
                                    .filter(|_| {
                                        let reported =
                                            s.document.as_ref().map_or(f64::NAN, |d| d.scale);
                                        self.output_scales.get(&w.output).is_some_and(|sc| {
                                            super::bridge::same_scale(reported, *sc)
                                        })
                                    })
                                else {
                                    continue;
                                };
                                let mut nat = Native {
                                    ids: &mut self.ids,
                                    verbs: &mut self.verbs,
                                    cx: &mut cx,
                                    see_text: see_text && p.text,
                                    document: Some(DocView {
                                        site: s.document.as_ref().and_then(|d| d.site.clone()),
                                        zoom,
                                    }),
                                    stamps: false,
                                };
                                if let Some(doc) = nat.read(s, Place::Document { bounds }, shape) {
                                    read[at].children = vec![doc.nodes[0].id];
                                    if inside_focus.is_none() {
                                        inside_focus = doc.focus;
                                    }
                                    self.doc_places.insert(
                                        p.src.serial,
                                        DocPlace {
                                            page: p.page,
                                            window: w.id,
                                            site: p.site,
                                        },
                                    );
                                    read.extend(doc.nodes);
                                }
                            }
                            read
                        }
                        BridgeRead::HiddenWhole { reason } => {
                            // No tree to read, and the app may be captured:
                            // the window is one canvas (Task 34), if it fits.
                            // Never of a window whose app isn't its unit's
                            // (unproven, Task 24).
                            let unproven = ident.get(&w.id).is_some_and(|i| i.unproven);
                            let allowed = reason != Hidden::NeverShow
                                && !unproven
                                && self.canvas_allowed(
                                    w,
                                    view.never_show,
                                    claims
                                        .scenes
                                        .app(w.id)
                                        .or(scenes.app(w.id))
                                        .or(process_app.get(&w.id).map(String::as_str)),
                                    claims.scenes.pixels(w.id, &scenes),
                                );
                            let canvas = if allowed {
                                canvas_window(w, &mut cx)
                            } else {
                                None
                            };
                            if let Some(mut nodes) = canvas {
                                let window = self.ids.id_for(SourceKey::Window { id: w.id });
                                let inside = self.ids.id_for(SourceKey::Canvas { window: w.id });
                                nodes[0].id = window;
                                nodes[0].key = keys.window_key(&id_of(w));
                                nodes[0].children = vec![inside];
                                nodes[1].id = inside;
                                nodes
                            } else {
                                if reason == Hidden::Unread {
                                    out.hidden_unread += 1;
                                }
                                let key = match reason {
                                    Hidden::NeverShow => None,
                                    Hidden::Unmatched | Hidden::Unread => {
                                        keys.window_key(&id_of(w))
                                    }
                                };
                                vec![Node {
                                    key,
                                    name: reason.name().into(),
                                    states: States::HIDDEN,
                                    bounds: rect_i(w.rect),
                                    ..Node::new(
                                        self.ids.id_for(SourceKey::Window { id: w.id }),
                                        Role::Window,
                                    )
                                }]
                            }
                        }
                    }
                };
                let window = theirs[0].id;
                if ident.get(&w.id).is_some_and(|i| i.unproven) {
                    theirs[0].states.insert(States::UNPROVEN);
                }
                if w.focused() && focus.is_none() {
                    let inside = inside_focus.or_else(|| {
                        theirs
                            .iter()
                            .skip(1)
                            .find(|n| n.states.contains(States::FOCUSED))
                            .map(|n| n.id)
                    });
                    focus = Some(inside.unwrap_or(window));
                }
                top.children.push(window);
                nodes.append(&mut theirs);
            }
            if let Some(first) = behind.first() {
                top.children.push(first.id);
                nodes.append(&mut behind);
            }
        }
        self.ids.end_read();
        self.verbs.end_read();
        nodes.insert(0, top);
        out.mirror = Mirror::from_tree(0, root, nodes, focus);
        out.mirror.set_actions(actions);
        out
    }

    /// As [`build`](Self::build), a pure look: the ids and verbs the read
    /// handed out, and the read count that ages them, are put back as they
    /// were, so nothing a session holds is forgotten by it (`pikko pap
    /// dump`). The tree's ids are the session's where a source is the same;
    /// a source new to this read gets an id the next real read may give to
    /// another, which only matters to whoever reads this one tree.
    pub fn look<R: AtspiRead>(
        &mut self,
        tree: Option<&mut AtspiTree<R>>,
        view: &View,
        scope: &PapScope,
        shape: &Shape,
    ) -> Built {
        let (ids, verbs) = (self.ids.clone(), self.verbs.clone());
        let built = self.build(tree, view, scope, shape);
        self.ids = ids;
        self.verbs = verbs;
        built
    }

    /// The tree sent with `seq` as its last frame's seq, if still kept.
    pub fn kept(&self, seq: u64) -> Option<&Mirror> {
        self.kept.iter().find(|k| k.seq == seq).map(|k| &k.mirror)
    }

    /// The seqs of the kept trees, oldest first.
    pub fn kept_seqs(&self) -> Vec<u64> {
        self.kept.iter().map(|k| k.seq).collect()
    }

    /// The seq the next answer's first frame takes: every tree sent from
    /// now on has a seq at or past it.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Takes `n` frame seqs; returns the first.
    pub fn take_seqs(&mut self, n: usize) -> u64 {
        let first = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(n as u64).max(1);
        first
    }

    /// Keeps `mirror`, sent with `seq` as its last frame's seq. At most
    /// [`KEEP_MIRRORS`] trees and [`KEPT_BYTES`] are kept, the newest always.
    pub fn keep(&mut self, seq: u64, mirror: Mirror) {
        let bytes = cost(&mirror);
        self.kept.push_back(Kept { seq, mirror, bytes });
        while self.kept.len() > KEEP_MIRRORS {
            self.kept.pop_front();
        }
        while self.kept.len() > 1 && self.kept.iter().map(|k| k.bytes).sum::<usize>() > KEPT_BYTES {
            self.kept.pop_front();
        }
        // Teaching marks on nodes the bridge read move with this tree.
        super::teach::moved();
    }

    /// The trees sent and kept, newest first.
    pub fn sent_trees(&self) -> Vec<&Mirror> {
        self.kept.iter().rev().map(|k| &k.mirror).collect()
    }

    /// The newest tree sent that has node `id` (Task 32).
    pub fn sent_tree(&self, id: u64) -> Option<&Mirror> {
        self.kept
            .iter()
            .rev()
            .map(|k| &k.mirror)
            .find(|m| m.node(id).is_some())
    }

    /// The compositor window that node `id` stands for whole (Task 32): a
    /// window node's (`false`), or a window's canvas's (`true`, Task 34).
    /// None for any other node, and an id no longer remembered.
    pub fn window_node(&self, id: u64) -> Option<(u32, bool)> {
        match self.ids.source_of(id)? {
            SourceKey::Window { id } => Some((*id, false)),
            SourceKey::Canvas { window } => Some((*window, true)),
            _ => None,
        }
    }
}

/// A seq to start at, different each time the helper starts.
fn boot_seq() -> u64 {
    // Room to count up for ever; never 0.
    (super::ids::boot_random() >> 16) + 1
}

/// Who a window's app is (Task 24): the app its unit (cgroup) names, as the
/// compositor names it, and true when that isn't proven: the window gives
/// itself another app id, or its process is in no app unit at all (Task 41
/// ruling: the window's own id is never proof). An unproven window never
/// takes another id's rights and is never acted on in a session with
/// decided rights; one in no unit is never read nor acted on at all
/// ([`Identity::in_unit`], the founder's ruling). An app started from a terminal runs
/// in the terminal's unit, so it counts as the terminal's app, and its
/// windows are unproven.
pub fn identity(w: &CompWindow, scope_of: &dyn Fn(i32) -> Option<String>) -> (String, bool) {
    let i = identify(w, scope_of);
    (i.app, i.unproven)
}

/// What [`identity`] says, and whether the window's process is in an app
/// unit at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The app its unit names (in no unit: the window's own app id).
    pub app: String,
    /// Not proven: another app id than its unit's, or in no unit.
    pub unproven: bool,
    /// Its process is in an app unit. A window in none is never read
    /// (hidden whole): the founder's ruling on Task 41.
    pub in_unit: bool,
}

/// [`identity`], with whether the window is in a unit; asks `scope_of` once.
pub fn identify(w: &CompWindow, scope_of: &dyn Fn(i32) -> Option<String>) -> Identity {
    match scope_of(w.pid).filter(|s| !s.is_empty()) {
        Some(s) => {
            // A Snap's window may say `<name>_<app>`.
            let same = s == w.app_id || w.app_id.split('_').next() == Some(s.as_str());
            Identity {
                app: s,
                unproven: !same,
                in_unit: true,
            }
        }
        None => Identity {
            app: w.app_id.clone(),
            unproven: true,
            in_unit: false,
        },
    }
}

/// A shell surface the windows cover: the home sits on the bottom layer;
/// the dock, the menu bar and the app grid sit above every window.
pub fn below_windows(surface: &str) -> bool {
    surface == "home"
}

/// The windows on screen, front to back.
fn front_to_back(windows: &[CompWindow]) -> Vec<CompWindow> {
    let mut on: Vec<CompWindow> = windows.iter().filter(|w| !w.minimised()).cloned().collect();
    on.sort_by_key(|w| w.stacking);
    on
}

/// The windows the tree shows, front to back.
fn choose<'a>(on_screen: &'a [CompWindow], scope: &PapScope) -> Vec<&'a CompWindow> {
    match scope {
        PapScope::All | PapScope::Settle => on_screen.iter().collect(),
        PapScope::App(id) => on_screen.iter().filter(|w| w.app_id == *id).collect(),
        PapScope::Focused => on_screen
            .iter()
            .find(|w| w.focused())
            .or(on_screen.first())
            .into_iter()
            .collect(),
    }
}

/// The windows the bridge reads: the chosen ones, plus, in `Focused` scope,
/// the other windows of the focused window's app. In `Settle` scope, those
/// of `Focused` only.
fn to_read(on_screen: &[CompWindow], chosen: &[&CompWindow], scope: &PapScope) -> Vec<CompWindow> {
    let focused = match scope {
        PapScope::Settle => choose(on_screen, &PapScope::Focused).first().copied(),
        _ => chosen.first().copied(),
    };
    match (scope, focused) {
        (PapScope::Focused | PapScope::Settle, Some(f)) => on_screen
            .iter()
            .filter(|w| {
                w.id == f.id || w.pid == f.pid || (!w.app_id.is_empty() && w.app_id == f.app_id)
            })
            .cloned()
            .collect(),
        _ => chosen.iter().map(|w| (*w).clone()).collect(),
    }
}

/// The id key of a chosen window's node: its native tree's root, or the
/// compositor window. A native window's node is not the bridge's, so a ref
/// to it names nothing once its source goes.
fn window_key(w: &CompWindow, native: &HashMap<u32, Claim>) -> SourceKey {
    match native.get(&w.id) {
        Some(c) => SourceKey::Native {
            serial: c.src.serial,
            id: c.root,
        },
        None => SourceKey::Window { id: w.id },
    }
}

/// The windows the bridge reads, without those a native tree shows. A
/// process with a window the bridge does read has all its windows read, so
/// the bridge's rules that need them all (two windows it can't tell apart)
/// still hold; the native ones' answers are not used.
fn without_native(mut to_read: Vec<CompWindow>, native: &HashMap<u32, Claim>) -> Vec<CompWindow> {
    let mixed: HashSet<i32> = to_read
        .iter()
        .filter(|w| !native.contains_key(&w.id))
        .map(|w| w.pid)
        .collect();
    to_read.retain(|w| !native.contains_key(&w.id) || mixed.contains(&w.pid));
    to_read
}

fn lock(s: &SharedSources) -> std::sync::MutexGuard<'_, Sources> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a native tree goes.
enum Place<'a> {
    /// In a compositor window, with the window's key.
    Window {
        w: &'a CompWindow,
        key: Option<String>,
    },
    /// Under the desktop root (a shell surface), with its key; `screen` is
    /// every screen's union.
    Shell {
        key: Option<String>,
        screen: Option<RectI>,
    },
    /// Under a browser's page the bridge read (Task 44c): `bounds` are the
    /// page's on the screen.
    Document { bounds: Option<RectI> },
}

/// One native tree as desktop nodes.
struct NativeRead {
    /// The root (the window or shell node) first, then breadth first.
    nodes: Vec<Node>,
    /// Its app verbs' descriptors, with desktop indices.
    actions: Vec<Action>,
    /// The provider's focus, if it is among `nodes`.
    focus: Option<u64>,
}

/// What reading native trees into one response shares.
struct Native<'r, 'c> {
    ids: &'r mut IdAlloc,
    verbs: &'r mut VerbAlloc,
    cx: &'r mut BridgeCtx<'c>,
    see_text: bool,
    /// A browser's document (Task 44c): no app verbs, no value that holds
    /// a card number, addresses cut to their site, and its coordinates at
    /// its zoom.
    document: Option<DocView>,
    /// The source's app names its pages' sites itself (Task 45h,
    /// `pap_tree::reads_sites`): its pages are gated by their sites.
    stamps: bool,
}

/// An open page of a site reader's own tree (Task 45h).
#[derive(Clone)]
struct PageCtx {
    site: pap_tree::Site,
    /// The site's `see text`.
    text: bool,
}

/// What the site gate makes of one node of a site reader's tree.
enum PageGate {
    /// Not a page: as it is.
    Content,
    /// A page whose site may be seen.
    Open(PageCtx),
    /// A page that may not be: one closed node, with its site unless it is
    /// a never-show one.
    Closed(Option<pap_tree::Site>),
    /// A part of an open page that names another site: closed, named so.
    Frame(String),
}

/// `site_rights`' bits.
const SITE_SEE: u8 = 1;
const SITE_SEE_TEXT: u8 = 2;

/// What reading a browser's document needs to know of it.
struct DocView {
    /// The page's site, for the hint on a link's address.
    site: Option<pap_tree::Site>,
    /// Screen points per CSS pixel.
    zoom: f64,
}

/// Whether document `s`, its CSS pixels at `zoom` points each, still fits
/// the page at `page` (screen points), as the bridge found when it stopped
/// there (`bridge::fits`). A root with no bounds, or a page with none,
/// doesn't, and nothing is placed.
fn fits_at(s: &NativeSource, zoom: f64, page: Option<RectI>) -> bool {
    let (Some(root), Some(page)) = (s.mirror.root().and_then(|r| r.bounds), page) else {
        return false;
    };
    super::bridge::fits(f64::from(root.w) * zoom, page.w)
}

/// `b` (CSS pixels) in screen points at `zoom`.
fn at_zoom(b: RectI, zoom: f64) -> RectI {
    let p = |v: i32| {
        (f64::from(v) * zoom)
            .round()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    };
    RectI {
        x: p(b.x),
        y: p(b.y),
        w: p(b.w).max(0),
        h: p(b.h).max(0),
    }
}

impl Native<'_, '_> {
    /// `s`'s tree, at `place` (see the module docs). None if it has no tree
    /// or not even its root fits the response.
    fn read(&mut self, s: &NativeSource, place: Place, shape: &Shape) -> Option<NativeRead> {
        let m = &s.mirror;
        let root = m.root()?;
        let shell = matches!(place, Place::Shell { .. });
        // A site reader's pages are gated by their sites (Task 45h): only in
        // its windows.
        let stamps = self.stamps && matches!(place, Place::Window { .. });
        // Bounds are the surface's: add its origin, then cut them to it.
        // A window's name is the compositor's title, not what the app says.
        let mut title = None;
        let (clip, origin, key) = match place {
            Place::Window { w, key } => {
                let r = rect_i(w.rect)?;
                title = Some(label(&w.title));
                (r, (r.x, r.y), key)
            }
            // The compositor says where a shell surface is (F15).
            Place::Shell { key, screen } => {
                let b = s.place?;
                let clip = match screen {
                    Some(sc) => place_rect(b, (0, 0), sc)?,
                    None => b,
                };
                (clip, (b.x, b.y), key)
            }
            // A page's own coordinates start at its corner.
            Place::Document { bounds } => {
                let b = bounds?;
                (b, (b.x, b.y), None)
            }
        };
        let mut out: Vec<Node> = Vec::new();
        // Per node: its native children, and whether one was left out.
        let mut kids: Vec<(usize, bool)> = Vec::new();
        let mut map: HashMap<u64, u64> = HashMap::new();
        let mut seen: HashSet<u64> = HashSet::new();
        // The root first: if not even it fits, nothing of the source's
        // (verbs included) takes any of the response's room.
        let mut n = self.copy(m, root, origin, clip, shell, &HashMap::new(), None);
        n.role = if shell {
            Role::Pane
        } else if self.document.is_none() {
            Role::Window
        } else if matches!(
            n.role,
            Role::Window | Role::Desktop | Role::RootWebArea | Role::Document | Role::Pane
        ) {
            // Inside the page's own node: never another page, nor a window.
            Role::GenericContainer
        } else {
            n.role
        };
        if let Some(t) = title {
            n.name = t;
        }
        n.key = None;
        n.bounds = Some(clip);
        n.states.remove(States::OFFSCREEN);
        // Its app verbs are mapped below; cost them now.
        let root_verbs = 4 * root
            .actions
            .iter()
            .filter(|a| **a >= FIRST_APP_VERB)
            .count();
        if !self.cx.admit_costing(&n, 0, node_extra(&n) + root_verbs) {
            return None;
        }
        // App verbs: each descriptor the response takes gets a desktop index
        // (they are the helper's for good, so only then). A shell surface
        // has none.
        let mut verb_map: HashMap<u32, u32> = HashMap::new();
        let mut actions = Vec::new();
        if !shell && self.document.is_none() {
            // App verbs are dotted names: one that isn't can't pass for a
            // standard verb ("press").
            let app_verbs = m
                .actions()
                .iter()
                .filter(|a| a.index >= FIRST_APP_VERB && a.id.contains('.'));
            for a in app_verbs {
                let mut desc = Action {
                    index: 0,
                    label: label(&a.label),
                    ..a.clone()
                };
                if !self.cx.admit_action(&desc) {
                    continue;
                }
                let Some(d) = self.verbs.index_for(s.serial, a.index, &a.id) else {
                    continue;
                };
                desc.index = d;
                verb_map.insert(a.index, d);
                actions.push(desc);
            }
        }
        n.actions = map_actions(root, shell, &verb_map);
        let root_id = m.root_id();
        seen.insert(root_id);
        n.id = self.ids.id_for(SourceKey::Native {
            serial: s.serial,
            id: root_id,
        });
        map.insert(root_id, n.id);
        kids.push((root.children.len(), false));
        out.push(n);
        // Per node: whether it is a page's (Task 45h); the open pages'
        // hosts; the closed pages' titles and hosts.
        let mut paged: Vec<bool> = vec![false];
        let mut open_hosts: Vec<(String, String)> = Vec::new();
        let mut scrub: Vec<(String, Vec<String>)> = Vec::new();
        let mut closed_any = false;
        let mut queue: VecDeque<(u64, usize, Option<PageCtx>)> = VecDeque::new();
        // Nothing under a secure node is sent.
        if !root.is_secure() {
            queue.extend(root.children.iter().map(|c| (*c, 0, None)));
        }
        while let Some((nid, p, page)) = queue.pop_front() {
            let Some(src) = m.node(nid).filter(|_| seen.insert(nid)) else {
                continue;
            };
            let mut n = self.copy(m, src, origin, clip, shell, &verb_map, page.as_ref());
            let mut inner = page.clone();
            let mut walk_on = !src.is_secure();
            // A page's own node, or a node inside one.
            let mut of_page = page.is_some();
            if stamps {
                let gate = self.page_gate(src, page.as_ref(), out[p].role);
                of_page |= !matches!(gate, PageGate::Content);
                match gate {
                    PageGate::Content => {}
                    PageGate::Open(pc) => {
                        n.site = Some(pc.site.as_str().to_string());
                        open_hosts
                            .push((pc.site.host().to_string(), pc.site.ascii_host().to_string()));
                        inner = Some(pc);
                    }
                    PageGate::Closed(site) => {
                        let hosts: Vec<String> = site
                            .iter()
                            .flat_map(|s| [s.host().to_string(), s.ascii_host().to_string()])
                            .collect();
                        scrub.push((label(&src.name), hosts));
                        closed_any = true;
                        n = Node {
                            role: n.role,
                            states: States::HIDDEN,
                            bounds: n.bounds,
                            site: site.map(|s| s.as_str().to_string()),
                            ..Node::default()
                        };
                        walk_on = false;
                    }
                    PageGate::Frame(name) => {
                        n = Node {
                            role: n.role,
                            name,
                            states: States::HIDDEN,
                            bounds: n.bounds,
                            ..Node::default()
                        };
                        walk_on = false;
                    }
                }
            }
            if !self.cx.admit_costing(&n, out.len(), node_extra(&n)) {
                kids[p].1 = true;
                continue;
            }
            n.id = self.ids.id_for(SourceKey::Native {
                serial: s.serial,
                id: nid,
            });
            map.insert(nid, n.id);
            out[p].children.push(n.id);
            let at = out.len();
            if walk_on {
                queue.extend(src.children.iter().map(|c| (*c, at, inner.clone())));
            }
            kids.push((src.children.len(), false));
            paged.push(of_page);
            out.push(n);
        }
        if stamps {
            // The browser's own parts (Task 45h): an open page's site, never
            // its whole address; a closed page's title and host nowhere; no
            // tab's title while a page is closed, nor a tab's not shown.
            for (i, n) in out.iter_mut().enumerate().skip(1) {
                if paged[i] {
                    continue;
                }
                chrome_address(n, &open_hosts);
                if n.role == Role::Tab && (closed_any || !n.states.contains(States::SELECTED)) {
                    n.name.clear();
                    n.description.clear();
                }
                for (title, hosts) in &scrub {
                    scrub_node(n, title, hosts);
                }
            }
            // The window's title names the page's site.
            if closed_any {
                out[0].name.clear();
            }
        }
        for (n, (count, cut)) in out.iter_mut().zip(kids) {
            if cut && n.row_count.is_none() {
                n.row_count = Some(u32::try_from(count).unwrap_or(u32::MAX));
            }
            // Relations only to this tree's nodes in the response.
            for r in &mut n.relations {
                r.targets = r
                    .targets
                    .iter()
                    .filter_map(|t| map.get(t).copied())
                    .collect();
            }
            n.relations.retain(|r| !r.targets.is_empty());
        }
        out[0].key = key;
        let focus = m.focus().and_then(|f| map.get(&f).copied());
        let nodes = if shape.viewport_only {
            drop_offscreen(out)
        } else {
            out
        };
        let focus = focus.filter(|f| nodes.iter().any(|n| n.id == *f));
        Some(NativeRead {
            nodes,
            actions,
            focus,
        })
    }

    /// What the site gate makes of `src`, a node of a site reader's tree
    /// (Task 45h), inside open page `page` (None: not in one), its parent a
    /// `parent` node: a page is a node naming a site, or a `Document` right
    /// under a `Tab` (the browser's own; one with no site is no site anyone
    /// allowed).
    fn page_gate(&self, src: &Node, page: Option<&PageCtx>, parent: Role) -> PageGate {
        let named = src.site.as_deref().map(pap_tree::Site::parse);
        let never = |s: &pap_tree::Site| self.cx.never_show.hides_site(s.as_str());
        if let Some(p) = page {
            return match named {
                None => PageGate::Content,
                Some(Some(s)) if s == p.site => PageGate::Content,
                Some(s) => PageGate::Frame(pap_tree::closed_frame_name(
                    s.filter(|s| !never(s)).as_ref(),
                )),
            };
        }
        let doc = matches!(src.role, Role::Document | Role::RootWebArea) && parent == Role::Tab;
        if named.is_none() && !doc {
            return PageGate::Content;
        }
        let site = named.flatten();
        let rights = site.as_ref().map_or(0, |s| self.cx.site_rights(s));
        match site {
            Some(s) if !never(&s) && rights & SITE_SEE != 0 => PageGate::Open(PageCtx {
                site: s,
                text: rights & SITE_SEE_TEXT != 0,
            }),
            s => PageGate::Closed(s.filter(|s| !never(s))),
        }
    }

    /// One provider node as a desktop node (id 0, no children yet;
    /// relation targets are still the provider's).
    #[allow(clippy::too_many_arguments)]
    fn copy(
        &self,
        m: &Mirror,
        src: &Node,
        origin: (i32, i32),
        clip: RectI,
        shell: bool,
        verb_map: &HashMap<u32, u32>,
        page: Option<&PageCtx>,
    ) -> Node {
        // Inside a site reader's open page (Task 45h), as inside a browser's
        // document: no app verbs, no window, page or pane, no card number,
        // addresses cut to the site, values only with its text right.
        let in_page = self.document.is_some() || page.is_some();
        let page_site = match page {
            Some(p) => Some(&p.site),
            None => self.document.as_ref().and_then(|d| d.site.as_ref()),
        };
        let no_verbs = HashMap::new();
        let verb_map = if page.is_some() { &no_verbs } else { verb_map };
        let mut states = src.states;
        // Only the helper says hidden (F9), or unproven (Task 24).
        states.remove(States::HIDDEN | States::UNPROVEN);
        let bounds = match src.bounds {
            Some(b) => {
                let b = match &self.document {
                    Some(d) => at_zoom(b, d.zoom),
                    None => b,
                };
                let placed = place_rect(b, origin, clip);
                if placed.is_none() {
                    states.insert(States::OFFSCREEN);
                }
                placed
            }
            None => None,
        };
        let actions = map_actions(src, shell, verb_map);
        // Inside a browser's page, nothing is a window, a page or a pane
        // of its own: a page can't pass a part of itself off as one.
        let role = match (in_page, src.role) {
            (
                true,
                Role::Window | Role::Desktop | Role::RootWebArea | Role::Document | Role::Pane,
            ) => Role::GenericContainer,
            (_, r) => r,
        };
        let mut n = Node {
            id: 0,
            key: src.key.as_deref().map(label).filter(|k| !helpers_key(k)),
            role,
            role_raw: src.role_raw.as_deref().map(label).filter(|k| !k.is_empty()),
            name: label(&src.name),
            description: if in_page {
                super::browser::site_only(&label(&src.description), page_site)
            } else {
                label(&src.description)
            },
            value: src.value.clone(),
            states,
            bounds,
            children: Vec::new(),
            actions,
            relations: src.relations.clone(),
            text: src.text.clone(),
            row_count: src.row_count,
            // Only the helper names a page's site (Task 44a): a provider's
            // word for it is dropped.
            site: None,
        };
        // Whatever the provider says: a secure node, a password field, a
        // field around one, and every node of an app without `see text`
        // carry no value.
        if n.value.is_some() || n.text.is_some() {
            let card = in_page
                && n.value_text()
                    .is_some_and(super::browser::holds_card_number);
            let no_text = page.is_some_and(|p| !p.text);
            let hide = card
                || no_text
                || n.is_secure()
                || !self.see_text
                || wraps_secure(m, src, WRAP_DEPTH);
            if hide {
                n.value = None;
                n.text = None;
            } else if let Some(NodeValue::Text(t)) = &mut n.value
                && t.len() > pap_tree::MAX_VALUE_BYTES
            {
                *t = cut(t, pap_tree::MAX_VALUE_BYTES).to_string();
            }
        }
        n
    }
}

/// A provider node's actions in the desktop's space: standard verbs as
/// they are, app verbs through `verb_map` (one the response didn't take is
/// left out), anything else left out; none at all on a shell surface.
fn map_actions(src: &Node, shell: bool, verb_map: &HashMap<u32, u32>) -> Vec<u32> {
    if shell {
        return Vec::new();
    }
    let mut actions: Vec<u32> = src
        .actions
        .iter()
        .filter_map(|a| match *a {
            1..=9 => Some(*a),
            i => verb_map.get(&i).copied(),
        })
        .collect();
    actions.sort_unstable();
    actions.dedup();
    actions
}

/// What a native node costs the response besides what `admit` counts: its
/// relations and line starts.
fn node_extra(n: &Node) -> usize {
    32 * n.relations.len()
        + 8 * n.relations.iter().map(|r| r.targets.len()).sum::<usize>()
        + n.text.as_ref().map_or(0, |t| 4 * t.line_starts.len())
}

/// True for a key the desktop tree gives its own nodes (`desktop`,
/// `window.<app>`, `shell.<surface>`) or an empty one: a source's node
/// never carries one, so a key ref can't take it for a window or a shell
/// surface.
pub(super) fn helpers_key(k: &str) -> bool {
    k.is_empty()
        || k == DESKTOP_KEY
        || k.starts_with(WINDOW_KEY)
        || k.starts_with(super::sources::SHELL_KEY)
}

/// True when a node down to `depth` levels under `n` is secure.
pub(super) fn wraps_secure(m: &Mirror, n: &Node, depth: usize) -> bool {
    depth > 0
        && n.children.iter().any(|c| {
            m.node(*c)
                .is_some_and(|k| k.is_secure() || wraps_secure(m, k, depth - 1))
        })
}

/// `b` moved by `origin` and cut to `clip`. None when nothing of it is
/// inside `clip` (a rectangle with no area is kept if its corner is).
fn place_rect(b: RectI, origin: (i32, i32), clip: RectI) -> Option<RectI> {
    let (l, t) = (
        i64::from(b.x) + i64::from(origin.0),
        i64::from(b.y) + i64::from(origin.1),
    );
    let (r, bt) = (l + i64::from(b.w), t + i64::from(b.h));
    let (cl, ct) = (i64::from(clip.x), i64::from(clip.y));
    let (cr, cb) = (cl + i64::from(clip.w), ct + i64::from(clip.h));
    let (l2, t2, r2, b2) = (l.max(cl), t.max(ct), r.min(cr), bt.min(cb));
    let empty = b.w == 0 || b.h == 0;
    if empty {
        if l < cl || t < ct || l > cr || t > cb {
            return None;
        }
    } else if r2 <= l2 || b2 <= t2 {
        return None;
    }
    let (r2, b2) = if empty { (l2, t2) } else { (r2, b2) };
    Some(RectI {
        x: i32::try_from(l2).ok()?,
        y: i32::try_from(t2).ok()?,
        w: i32::try_from(r2 - l2).ok()?,
        h: i32::try_from(b2 - t2).ok()?,
    })
}

/// One read window's nodes for the desktop tree: screen bounds, the window
/// key, no `HIDDEN` on the window (only the helper sets it: on a window
/// hidden whole, and on a browser's page the bridge closed), no values
/// without `see_text`, and with `viewport_only`, no offscreen node.
fn window_nodes(
    mut read: Vec<Node>,
    w: &CompWindow,
    shape: &Shape,
    key: Option<String>,
    see_text: bool,
) -> Vec<Node> {
    let (ox, oy) = origin(&w.rect);
    for (i, n) in read.iter_mut().enumerate() {
        // The bridge sets `HIDDEN` only on a browser's page it closed (Task
        // 44a); never on the window node here.
        n.states.remove(States::UNPROVEN);
        if i == 0 {
            n.states.remove(States::HIDDEN);
        }
        if n.key.as_deref().is_some_and(helpers_key) {
            n.key = None;
        }
        if !see_text {
            n.value = None;
            n.text = None;
        }
        if let Some(b) = &mut n.bounds {
            b.x = b.x.saturating_add(ox);
            b.y = b.y.saturating_add(oy);
        }
    }
    let window = &mut read[0];
    window.key = key;
    window.bounds = rect_i(w.rect);
    if shape.viewport_only {
        read = drop_offscreen(read);
    }
    read
}

/// Leaves out offscreen nodes (the window node aside) and everything under
/// them. A node that lost a child says how many it has (`row_count`), as a
/// cut does. `read` is in breadth-first order, the window node first.
fn drop_offscreen(read: Vec<Node>) -> Vec<Node> {
    let mut gone: HashSet<u64> = HashSet::new();
    for (i, n) in read.iter().enumerate() {
        if i > 0 && n.states.contains(States::OFFSCREEN) {
            gone.insert(n.id);
        }
        if gone.contains(&n.id) {
            gone.extend(n.children.iter().copied());
        }
    }
    read.into_iter()
        .filter(|n| !gone.contains(&n.id))
        .map(|mut n| {
            if n.children.iter().any(|c| gone.contains(c)) {
                if n.row_count.is_none() {
                    n.row_count = Some(u32::try_from(n.children.len()).unwrap_or(u32::MAX));
                }
                n.children.retain(|c| !gone.contains(c));
            }
            n
        })
        .collect()
}

/// A canvas window's nodes (Task 34), ids and key not set yet: the window
/// node, named by its title, and one canvas covering it. None when the
/// response has no room for them (the window is then hidden whole).
fn canvas_window(w: &CompWindow, cx: &mut BridgeCtx<'_>) -> Option<Vec<Node>> {
    let bounds = rect_i(w.rect);
    let window = Node {
        name: label(&w.title),
        bounds,
        ..Node::new(0, Role::Window)
    };
    let canvas = Node {
        states: States::ENABLED,
        bounds,
        ..Node::new(0, Role::Canvas)
    };
    (cx.admit_costing(&window, 0, 0) && cx.admit_costing(&canvas, 1, 0))
        .then(|| vec![window, canvas])
}

/// A window's origin in whole points.
fn origin(r: &Rect) -> (i32, i32) {
    rect_i(*r).map_or((0, 0), |b| (b.x, b.y))
}

/// The smallest rectangle holding every screen.
fn union(screens: &[Rect]) -> Option<RectI> {
    let first = screens.first()?;
    let (mut l, mut t) = (first.x, first.y);
    let (mut r, mut b) = (first.x + first.width, first.y + first.height);
    for s in screens {
        l = l.min(s.x);
        t = t.min(s.y);
        r = r.max(s.x + s.width);
        b = b.max(s.y + s.height);
    }
    rect_i(Rect {
        x: l,
        y: t,
        width: r - l,
        height: b - t,
    })
}

/// The strings the desktop adds beside what the bridge read: the window
/// keys. The bridge leaves `RESERVED_STRINGS` and `RESERVED_STRING_BYTES`
/// for them; a key that won't fit is left off (a window may have none).
#[derive(Default)]
struct OwnStrings {
    keys: HashSet<String>,
    bytes: usize,
}

/// Room kept inside the reserve for the desktop's fixed names.
const FIXED_STRINGS: usize = 8;
const FIXED_STRING_BYTES: usize = 1024;

impl OwnStrings {
    fn window_key(&mut self, app_id: &str) -> Option<String> {
        if app_id.is_empty() {
            return None;
        }
        self.key(&format!("{WINDOW_KEY}{app_id}"))
    }

    /// `key` if it fits the reserve (a shell surface's `shell.<surface>`).
    fn key(&mut self, key: &str) -> Option<String> {
        let key = label(key);
        if self.keys.contains(&key) {
            return Some(key);
        }
        if self.keys.len() + 1 > RESERVED_STRINGS - FIXED_STRINGS
            || self.bytes + key.len() > RESERVED_STRING_BYTES - FIXED_STRING_BYTES
        {
            return None;
        }
        self.bytes += key.len();
        self.keys.insert(key.clone());
        Some(key)
    }
}

/// About what a tree costs to keep.
fn cost(m: &Mirror) -> usize {
    m.iter()
        .map(|n| {
            NODE_COST
                + n.name.len()
                + n.description.len()
                + n.key.as_ref().map_or(0, String::len)
                + n.role_raw.as_ref().map_or(0, String::len)
                + n.site.as_ref().map_or(0, String::len)
                + match &n.value {
                    Some(NodeValue::Text(t)) => t.len(),
                    _ => 0,
                }
                + 4 * n.actions.len()
                + 8 * n.children.len()
        })
        .sum()
}

/// True when every string `m` uses fits one fd 3 answer's string table
/// (at most `MAX_STRINGS` strings and `MAX_STRING_TABLE_BYTES`), so none is
/// sent as "no string". The bridge's caps and the desktop's reserve keep it
/// so; `serve` checks it on every answer.
pub fn strings_fit(m: &Mirror) -> bool {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut bytes = 0usize;
    let strings = m
        .iter()
        .flat_map(|n| {
            [
                Some(n.name.as_str()),
                Some(n.description.as_str()),
                n.key.as_deref(),
                n.role_raw.as_deref(),
                n.site.as_deref(),
            ]
        })
        .flatten()
        .chain(m.actions().iter().map(|a| a.label.as_str()));
    for s in strings {
        let s = cut(s, pap_schema::MAX_STRING_BYTES);
        if !s.is_empty() && seen.insert(s) {
            bytes += s.len();
        }
    }
    seen.len() <= pap_schema::MAX_STRINGS && bytes <= pap_schema::MAX_STRING_TABLE_BYTES
}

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

fn centre_inside(b: RectI, outer: RectI) -> bool {
    let (cx, cy) = (
        f64::from(b.x) + f64::from(b.w) / 2.0,
        f64::from(b.y) + f64::from(b.h) / 2.0,
    );
    let (x, y) = (f64::from(outer.x), f64::from(outer.y));
    cx >= x && cy >= y && cx <= x + f64::from(outer.w) && cy <= y + f64::from(outer.h)
}

/// A PAP ref (`#45`, `[#45]`, a key unique in the tree such as `save` or
/// `[save]`) in a desktop tree, as the element `perform` checks and clicks
/// (F1): its screen bounds, and the app and title of the window it is in.
///
/// It is `secure` (so `refuse_hidden_target` refuses it) when it or
/// anything above it is secure or hidden, when it is a protected Plutos
/// pane, and for the desktop root. A hidden window carries no title. None
/// for a ref the tree doesn't have, a node with no bounds, and one that is
/// offscreen or whose centre is outside its window.
pub fn ref_element(m: &Mirror, r: &str) -> Option<Element> {
    ref_element_seen(m, None, r)
}

/// As `ref_element`, where the model looked: a key (`save`, `[save]`) is
/// resolved in `seen`, the tree the model saw (unique in that tree, which
/// may be one window's), and an id (`#45`) desktop-wide.
/// Either way the node is then looked up in `now`, the desktop as it is,
/// for its bounds and every check. With no `seen`, a key must be unique in
/// `now`.
pub fn ref_element_seen(now: &Mirror, seen: Option<&Mirror>, r: &str) -> Option<Element> {
    let id = match (id_ref(r), seen) {
        (Some(id), _) => id,
        (None, Some(seen)) => Refs::new(seen).resolve(r)?,
        (None, None) => Refs::new(now).resolve(r)?,
    };
    element_at(now, id, r)
}

/// The id an id ref (`#45`, `[#45]`, `45`) names; None for a key.
fn id_ref(r: &str) -> Option<u64> {
    let s = r.trim();
    let s = s
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(s);
    let digits = s.strip_prefix('#').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Too long for a u64: no node has it.
    Some(digits.parse().unwrap_or(0))
}

fn element_at(m: &Mirror, id: u64, r: &str) -> Option<Element> {
    let n = m.node(id)?;
    let b = n.bounds?;
    let mut parent: HashMap<u64, u64> = HashMap::new();
    for p in m.iter() {
        for c in &p.children {
            parent.insert(*c, p.id);
        }
    }
    // The path up to the root's child: the window (or pane) it is in.
    let mut path = vec![n];
    let mut at = id;
    while let Some(&p) = parent.get(&at) {
        if p == m.root_id() {
            break;
        }
        path.push(m.node(p)?);
        at = p;
    }
    let top = *path.last()?;
    let hidden = path
        .iter()
        .any(|x| x.is_secure() || x.states.intersects(States::SECURE | States::HIDDEN));
    let secure = hidden || id == m.root_id() || top.role == Role::Pane;
    // A node scrolled out of its window, or whose centre is outside it, is
    // not where a click at its centre would land: it isn't on screen.
    if !secure && (n.states.contains(States::OFFSCREEN) || !centre_inside(b, top.bounds?)) {
        return None;
    }
    let app = top
        .key
        .as_deref()
        .and_then(|k| k.strip_prefix(WINDOW_KEY))
        .unwrap_or("");
    let title = if top.states.contains(States::HIDDEN) {
        ""
    } else {
        top.name.as_str()
    };
    Some(Element {
        id: ElementId(r.trim().to_string()),
        role: pap_tree::role_name(n.role, n.role_raw.as_deref()).to_string(),
        name: n.name.clone(),
        frame: Rect {
            x: f64::from(b.x),
            y: f64::from(b.y),
            width: f64::from(b.w),
            height: f64::from(b.h),
        },
        secure,
        enabled: n.states.contains(States::ENABLED),
        app_bundle: app.to_string(),
        window_title: title.to_string(),
        default_button: false,
        default_button_unknown: false,
    })
}
