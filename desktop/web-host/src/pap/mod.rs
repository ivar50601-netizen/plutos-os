//! PAP for web pages: the host side of a page's tree (F14).
//!
//! A page's provider (`desktop/ui/packages/app/src/pap`) sends JSON frames through its
//! bridge. A [`PapSurface`] takes them, checks them, interns their strings,
//! encodes them as PAP protobuf frames with `pap-schema` and hands them to its
//! [`Carrier`] (a ring the helper reads, [`WaylandCarrier`]). Invokes come
//! back the other way and reach the page as `pap_invoke` events. It lives
//! here, in web-host, because both the app host and the shell use it.
//!
//! A page is untrusted, so the surface trusts nothing it says beyond the page
//! itself:
//!
//! - Every frame is checked before anything is sent: its page seq follows the
//!   last one, its ids are in the page's own space ([`Layout`]), and the
//!   frames it becomes apply cleanly to the surface's own copy of what the
//!   helper holds (a `pap_tree::Mirror`, with the helper's rules and limits).
//!   A frame that fails is refused (the page starts over with `pap_open` and
//!   a snapshot), nothing of it is sent, and the page's tree goes: what it
//!   showed no longer follows what is in the window, so none of it may be
//!   clicked. Another page's tree in the same window stays.
//! - A secure node's value never leaves: it is dropped from upserts and text
//!   deltas, whatever the page sends.
//! - A page's snapshot parts are held until the last one; the tree goes out
//!   as fresh parts (`Mirror::to_snapshot`), so one source's snapshot can
//!   replace its own subtree in a merged tree without touching another's.
//! - A split change (diff frames with `more`) is held until its last frame,
//!   at most [`MAX_HELD_FRAMES`] frames.
//! - Invokes are checked (ids a JS number holds, finite numbers, bounded
//!   params) and routed to the source that owns the node or verb; a source
//!   may answer only the invokes it was sent.
//! - Each page load opens with its own token (`pap_open`), and every invoke
//!   goes to the page with the token its source last opened with. An invoke
//!   sent just before a reload, before the host has the new page's
//!   `pap_open`, carries the old page's token: the new page, whose node may
//!   have the same id, refuses it.
//!
//! Plutos Browser ([`PapSurface::for_browser`]) puts its chrome and its
//! tabs' pages in one surface. A page is someone else's, and the browser,
//! not the page, says where it is:
//!
//! - its site is the one the browser stamps from its own view
//!   ([`PapSurface::set_source_site`]) on the host's `Document` node above
//!   the page's tree. A page frame can't name one: the contract has no field
//!   for it, and a frame with one doesn't decode. When the stamp changes,
//!   the tree the page sent goes: it was another site's;
//! - its places are its view's, which the browser gives
//!   ([`PapSurface::set_source_place`]): they are moved into the window's;
//! - a tab the browser doesn't read (its site isn't allowed, or not yet
//!   decided) is one `Document` node with its site, no name and nothing
//!   under it;
//! - nothing in a page is a window, a desktop, a document or a pane of its
//!   own (it is a container), and a page frame with an app verb is refused.
//!
//! Seqs (F12): the page numbers its frames; the surface numbers its own,
//! keeps page seq -> surface seq for recent frames, and translates an
//! invoke result's `resultSeq`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::{Rc, Weak};

use pap_schema::{
    Body, Frame, HEADER_LEN, Header, MAX_PART_BYTES, MAX_STRING_BYTES, SCHEMA_VERSION, StringTable,
    decode_frame, encode_frame, pb,
};
use pap_tree::{Action, Mirror, Node, RectI, Role, States};
use pikko_app_bridge::{
    AppError, MAX_PAP_DOCUMENTS, MAX_PAP_REQUEST_ID, MAX_PAP_RESULT_MESSAGE_BYTES, PapDiffFrame,
    PapPageFrame, PapPageInvoke, PapPageNode, PapPageResult, PapParam, PapSnapshotFrame,
    pap_observed_event, pap_resync_event,
};

mod encode;
mod outbox;
pub mod wayland;

pub use encode::{Layout, MERGED_ROOT};
use encode::{Secrecy, action_pb, cut_diff, diff_parts, drop_secrets, held_cost, node_pb, status};
/// A page's site, as Plutos Browser stamps it ([`PapSurface::set_source_site`]).
pub use pap_page::browser::SEND_STOPPED;
pub use pap_tree::{Risk, Site};
pub use wayland::{DrawnView, WaylandCarrier};

/// Where a surface's frames go and its invokes come from. There is one
/// carrier per surface, so frames carry no surface tag.
pub trait Carrier {
    /// One encoded frame (header and body), in order.
    fn send(&self, frame: Vec<u8>);
    /// Calls `f` with each invoke for this surface.
    fn on_invoke(&self, f: Box<dyn Fn(pb::Invoke)>);
    /// Calls `f` when the surface starts or stops being observed. The
    /// default never does: nobody observes.
    fn on_observed(&self, f: Box<dyn Fn(bool)>) {
        let _ = f;
    }
    /// Calls `f` when a frame was lost on its way (the ring had no room): the
    /// helper waits for a whole tree now. The default never does.
    fn on_lost(&self, f: Box<dyn Fn(())>) {
        let _ = f;
    }
    /// Calls `f` with each chunk of the site list the shell set for this
    /// app (Task 45h, `plutos_agent_scene_v1.sites`: NUL-separated origins,
    /// and the flags first 1 and last 2), as it came. The default never
    /// does: no site is allowed.
    fn on_sites(&self, f: Box<dyn Fn((Vec<u8>, u32))>) {
        let _ = f;
    }
}

/// The carrier of a surface nobody reads: it drops every frame and never
/// sends an invoke.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullCarrier;

impl Carrier for NullCarrier {
    fn send(&self, _frame: Vec<u8>) {}
    fn on_invoke(&self, _f: Box<dyn Fn(pb::Invoke)>) {}
}

/// The most diff frames of one split change a source may have held, and
/// about the most memory they may take (the helper's own limit for a held
/// change, `pap_tree::MAX_HELD_BYTES`).
pub const MAX_HELD_FRAMES: usize = 128;
pub const MAX_HELD_BYTES: usize = pap_tree::MAX_HELD_BYTES;
/// The most invokes waiting for their result.
const MAX_OUTSTANDING: usize = 256;
/// Page seq -> surface seq entries kept per source.
const SEQ_MAP: usize = 1_024;
/// The most params one invoke may carry, and the longest change id.
const MAX_PARAMS: usize = 64;
const MAX_CHANGE_ID: usize = 128;
/// An undo token longer than this (bytes) is answered FAILED.
pub const MAX_UNDO_TOKEN_BYTES: usize = 256;
/// The most results of one source that may wait for its frames; past it a
/// result is answered FAILED, never sent naming an earlier frame.
pub const MAX_WAITING_PER_SOURCE: usize = 32;
/// The longest page token (`pap_open`): letters, digits, `-` and `_`.
pub const MAX_PAGE_TOKEN_BYTES: usize = 64;
/// How long an invoke with no deadline, or a change split over frames, may
/// take by default (ms): past it a waiting result is answered FAILED and an
/// unfinished change is dropped.
pub const DEFAULT_INVOKE_TIMEOUT_MS: u64 = 30_000;
/// What the helper hears when a result waited for a change that never came.
const UNFINISHED: &str = "The app didn't finish its change.";

/// One page's tree, a window's or an Office tab's, as the surface sees it.
#[derive(Default)]
struct Source {
    phase: Phase,
    /// The page seq of the last frame taken.
    last: u64,
    /// The snapshot sequence in progress.
    scratch: Option<Scratch>,
    /// The frames of a split change so far, and their page seqs.
    held: Vec<PapDiffFrame>,
    /// About the memory `held` takes ([`held_cost`]).
    held_cost: usize,
    /// When its first frame was held (Unix ms).
    held_since: Option<u64>,
    /// Page seq -> the surface seq that shows it.
    seqs: BTreeMap<u64, u64>,
    /// The source's root in the surface's ids, once its tree went out.
    root: Option<u64>,
    /// A tree went out under its number (see [`Layout::number`]): the next
    /// page here needs another.
    used: bool,
    /// Paths of its open documents (from tokens the host issued).
    documents: Vec<String>,
    busy: bool,
    /// The token its page last opened with: every invoke sent to it carries
    /// this one.
    token: String,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Waiting for a snapshot.
    #[default]
    Fresh,
    /// Snapshot parts are arriving (in `scratch`).
    InSnapshot,
    /// Its tree is out; diffs and deltas follow.
    Live,
    /// A frame was refused: everything is dropped until `pap_open`.
    Broken,
}

/// What Plutos Browser says of one of its tabs: the site its view shows
/// and where the view is in the window.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Stamp {
    site: Option<Site>,
    place: (i32, i32, i32, i32),
}

/// A snapshot sequence being put together, with its own string table and
/// seqs, in a mirror that checks it as the helper would.
struct Scratch {
    mirror: Mirror,
    strings: StringTable,
    seq: u64,
    seqs: Vec<u64>,
    documents: Vec<String>,
}

impl Scratch {
    fn new() -> Scratch {
        Scratch {
            mirror: Mirror::new(),
            strings: StringTable::default(),
            seq: 0,
            seqs: Vec::new(),
            documents: Vec::new(),
        }
    }

    fn apply(&mut self, body: Body) -> Result<(), String> {
        let base = self.seq;
        self.seq += 1;
        let header = Header {
            version: SCHEMA_VERSION,
            kind: body.kind(),
            seq: self.seq,
            base_seq: base,
            body_len: 0,
        };
        self.mirror
            .apply(&Frame { header, body })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

type Sink = Rc<dyn Fn(u16, &str)>;
type Resolver = Rc<dyn Fn(&str) -> Option<String>>;

struct Inner {
    app_id: String,
    layout: Layout,
    /// Where the page starts in the surface ([`PapSurface::set_origin`]).
    origin: (i32, i32),
    carrier: Rc<dyn Carrier>,
    /// The surface stream's string table.
    strings: StringTable,
    /// What the helper holds, as far as the frames sent say.
    mirror: Mirror,
    next_seq: u64,
    /// The seq of the last frame sent (the next one's base).
    last_sent: u64,
    sources: BTreeMap<u16, Source>,
    /// Plutos Browser's tabs, by source: from the first
    /// [`PapSurface::set_source_site`] until the source closes.
    stamps: BTreeMap<u16, Stamp>,
    /// How many of its numbers each source has used up (see
    /// [`Layout::number`]). Kept when a source closes.
    generations: BTreeMap<u16, u32>,
    observed: bool,
    busy: bool,
    /// The string table or the mirror is ahead of what was sent
    /// ([`Inner::spoil`]).
    spoiled: bool,
    sink: Option<Sink>,
    documents: Option<Resolver>,
    /// Invokes sent to a page and not yet answered.
    outstanding: VecDeque<Outstanding>,
    /// Results naming a page frame not sent yet. They go once it is, or are
    /// answered FAILED when their invoke's time is up.
    waiting: Vec<Waiting>,
    /// Unix ms now (the system clock; tests set their own).
    clock: Rc<dyn Fn() -> u64>,
    timeout_ms: u64,
    /// Asks the host for ticks ([`PapSurface::set_wake`]).
    wake: Option<Rc<dyn Fn()>>,
    /// Told when the surface starts or stops being observed
    /// ([`PapSurface::on_observed`]).
    observed_hook: Option<Rc<dyn Fn(bool)>>,
    /// The host has been asked for ticks and has not been told to stop.
    armed: bool,
}

#[derive(Clone, Copy)]
struct Outstanding {
    request_id: u64,
    source: u16,
    /// When its time is up (Unix ms).
    expires: u64,
}

struct Waiting {
    source: u16,
    page_seq: u64,
    result: pb::InvokeResult,
    expires: u64,
}

fn system_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The app's busy or idle frame. In test builds an idle one says when it
/// was sent (`Settle.test_sent_unix_us`): the stage 4 benchmark times
/// agentd's wake from it (Task 30). Other builds never stamp it.
fn settle_frame(busy: bool) -> Body {
    let stamp = (cfg!(feature = "test-hooks") && !busy).then(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
    });
    Body::Settle(pb::Settle {
        busy,
        test_sent_unix_us: stamp,
    })
}

/// Something that reached the surface from its carrier, handled once the
/// surface is free (a carrier may call back while the surface is busy).
enum Queued {
    Invoke(Box<pb::Invoke>),
    Observed(bool),
    /// The carrier lost a frame.
    Lost,
}

/// What a fresh snapshot of the surface's tree changes.
enum Change {
    /// The source's tree is this one now.
    Put(u16, Box<Scratch>),
    /// The source's tree goes.
    Drop(u16),
    /// Nothing: every tree goes again as it is.
    Keep,
}

impl Change {
    fn source(&self) -> Option<u16> {
        match self {
            Change::Put(s, _) | Change::Drop(s) => Some(*s),
            Change::Keep => None,
        }
    }
}

/// The host side of one surface's PAP tree: one window of an app (one page,
/// or Office's window and its tabs) or one shell surface.
pub struct PapSurface {
    inner: Rc<RefCell<Inner>>,
    queue: Rc<RefCell<VecDeque<Queued>>>,
}

impl PapSurface {
    /// A surface with one page.
    pub fn new(app_id: &str, carrier: Rc<dyn Carrier>) -> PapSurface {
        PapSurface::with_layout(app_id, carrier, Layout::Single)
    }

    /// Office's surface: the window's page (source 0) and up to `tabs` tabs
    /// (sources 1..=tabs), each tab's tree under a `Tab` node.
    pub fn with_tabs(app_id: &str, carrier: Rc<dyn Carrier>, tabs: u8) -> PapSurface {
        PapSurface::with_layout(app_id, carrier, Layout::Tabs { tabs })
    }

    /// Plutos Browser's surface: the chrome (source 0) and up to `tabs`
    /// pages (sources 1..=tabs), each under a `Tab` node and a `Document`
    /// node with the site the browser stamps
    /// ([`set_source_site`](Self::set_source_site)).
    pub fn for_browser(app_id: &str, carrier: Rc<dyn Carrier>, tabs: u8) -> PapSurface {
        PapSurface::with_layout(app_id, carrier, Layout::Browser { tabs })
    }

    fn with_layout(app_id: &str, carrier: Rc<dyn Carrier>, layout: Layout) -> PapSurface {
        let inner = Rc::new(RefCell::new(Inner {
            app_id: app_id.to_owned(),
            layout,
            origin: (0, 0),
            carrier: carrier.clone(),
            strings: StringTable::default(),
            mirror: Mirror::new(),
            next_seq: 1,
            last_sent: 0,
            sources: BTreeMap::new(),
            stamps: BTreeMap::new(),
            generations: BTreeMap::new(),
            observed: false,
            busy: false,
            spoiled: false,
            sink: None,
            documents: None,
            outstanding: VecDeque::new(),
            waiting: Vec::new(),
            clock: Rc::new(system_ms),
            timeout_ms: DEFAULT_INVOKE_TIMEOUT_MS,
            wake: None,
            observed_hook: None,
            armed: false,
        }));
        let queue: Rc<RefCell<VecDeque<Queued>>> = Rc::default();
        let hook = |inner: Weak<RefCell<Inner>>, queue: Weak<RefCell<VecDeque<Queued>>>| {
            move |q: Queued| {
                let (Some(inner), Some(queue)) = (inner.upgrade(), queue.upgrade()) else {
                    return;
                };
                queue.borrow_mut().push_back(q);
                drain(&inner, &queue);
                wake(&inner);
            }
        };
        let on = hook(Rc::downgrade(&inner), Rc::downgrade(&queue));
        carrier.on_invoke(Box::new(move |inv| on(Queued::Invoke(Box::new(inv)))));
        let on = hook(Rc::downgrade(&inner), Rc::downgrade(&queue));
        carrier.on_observed(Box::new(move |b| on(Queued::Observed(b))));
        let on = hook(Rc::downgrade(&inner), Rc::downgrade(&queue));
        carrier.on_lost(Box::new(move |()| on(Queued::Lost)));
        PapSurface { inner, queue }
    }

    /// Numbers the surface's frames from `seq` (default 1).
    pub fn first_seq(self, seq: u64) -> PapSurface {
        self.inner.borrow_mut().next_seq = seq.max(1);
        self
    }

    /// Reads the time (Unix ms) from `f` instead of the system clock.
    pub fn with_clock(self, f: impl Fn() -> u64 + 'static) -> PapSurface {
        self.inner.borrow_mut().clock = Rc::new(f);
        self
    }

    /// How long (ms) an invoke with no deadline, or a split change, may take
    /// (default [`DEFAULT_INVOKE_TIMEOUT_MS`]).
    pub fn invoke_timeout(self, ms: u64) -> PapSurface {
        self.inner.borrow_mut().timeout_ms = ms.max(1);
        self
    }

    /// Ends what has run out of time: invokes never answered, and results
    /// that waited for a frame that never came, are answered FAILED; a change
    /// split over frames that never finished is dropped (its page is asked
    /// for a fresh snapshot). Every other call does this too.
    ///
    /// The host calls it every few hundred ms, but only while the surface
    /// asks it to: from a call of the [`set_wake`](Self::set_wake) callback
    /// until `tick` returns false.
    pub fn tick(&self) -> bool {
        {
            let mut i = self.inner.borrow_mut();
            i.expire();
        }
        drain(&self.inner, &self.queue);
        let mut i = self.inner.borrow_mut();
        i.armed = i.needs_tick();
        i.armed
    }

    /// Whether anything is waiting on time: an invoke not answered, a result
    /// waiting for a frame, or a change split over frames not finished.
    pub fn needs_tick(&self) -> bool {
        self.inner.borrow().needs_tick()
    }

    /// Called when the surface starts needing ticks (see [`tick`](Self::tick)),
    /// outside any call into it. The host starts its timer here.
    pub fn set_wake(&self, f: impl Fn() + 'static) {
        self.inner.borrow_mut().wake = Some(Rc::new(f));
    }

    /// Where events for a page go: `f(source, event JSON)`.
    pub fn set_page_sink(&self, f: impl Fn(u16, &str) + 'static) {
        self.inner.borrow_mut().sink = Some(Rc::new(f));
    }

    /// Where the page starts in the surface (default: its corner). A window
    /// that draws its own top shows the page below that, but the page gives
    /// the places of its parts from its own corner, and the helper reads them
    /// from the surface's: this is added to each. When it changes while a
    /// tree is out, its page starts over.
    pub fn set_origin(&self, origin: (i32, i32)) {
        self.run(|i| i.set_origin(origin));
    }

    /// Plutos Browser: tab `source` shows a page of `site` (None: an address
    /// with no site, such as `about:blank`), as the browser's own view says.
    /// The tab is in the tree from now on, as a `Document` node with that
    /// site, until the source closes. When the site changes, what the page
    /// had sent goes (it was another site's) and nothing more is taken from
    /// it until a page opens there again.
    pub fn set_source_site(&self, source: u16, site: Option<Site>) {
        self.run(|i| i.set_site(source, site));
    }

    /// Plutos Browser: where tab `source`'s view is in the window, in
    /// window points. Its page gives its places from its own corner: this
    /// is added to each. When the corner moves while a tree is out, the page
    /// starts over.
    pub fn set_source_place(&self, source: u16, x: i32, y: i32, w: i32, h: i32) {
        self.run(|i| i.set_place(source, (x, y, w, h)));
    }

    /// How a page's document tokens become paths. Without one, or for a
    /// token it doesn't know, the document is left out.
    pub fn set_documents(&self, f: impl Fn(&str) -> Option<String> + 'static) {
        self.inner.borrow_mut().documents = Some(Rc::new(f));
    }

    /// Calls `f` when the surface starts or stops being observed, after its
    /// pages were told, with nothing of the surface held (it may call back
    /// in). Plutos Browser starts or stops reading its front page here.
    pub fn on_observed(&self, f: impl Fn(bool) + 'static) {
        self.inner.borrow_mut().observed_hook = Some(Rc::new(f));
    }

    /// Whether anyone observes the tree now.
    pub fn observed(&self) -> bool {
        self.inner.borrow().observed
    }

    /// Tells every open page whether its tree is observed.
    pub fn set_observed(&self, on: bool) {
        self.run(|i| i.set_observed(on));
    }

    /// The page (re)starts its tree with no token: a shell page, which is
    /// see-only and runs no invoke. Returns whether it is observed now.
    pub fn page_open(&mut self) -> bool {
        self.run(|i| i.open(0, String::new())).unwrap_or(false)
    }

    /// Source `source` (re)starts its tree (`pap_open`), with its page's
    /// token: invokes go to it with that token from now on. What the surface
    /// had from it stays until its next snapshot replaces it. That snapshot
    /// says whether it is the same page (it goes on counting its seqs:
    /// observed again, or after a refusal; its ids stay) or a new one (a
    /// reload, another page: it counts from the start again, and gets ids
    /// the surface never had).
    pub fn source_open(&mut self, source: u16, token: &str) -> Result<bool, AppError> {
        if !page_token(token) {
            return Err(AppError::Malformed("bad page token".into()));
        }
        self.run(|i| i.open(source, token.to_owned()))
    }

    /// Source `source` is gone (an Office tab closed): its tree leaves the
    /// surface, and its unanswered invokes are forgotten.
    pub fn source_close(&mut self, source: u16) {
        self.run(|i| i.close(source));
    }

    /// One frame from the page.
    pub fn page_frame(&mut self, f: PapPageFrame) -> Result<(), AppError> {
        self.source_frame(0, f)
    }

    /// One frame from source `source`.
    pub fn source_frame(&mut self, source: u16, f: PapPageFrame) -> Result<(), AppError> {
        self.run(|i| {
            i.check_source(source)?;
            i.frame(source, f).map_err(AppError::Malformed)
        })
    }

    /// The page's answer to an invoke.
    pub fn page_result(&mut self, r: PapPageResult) {
        self.source_result(0, r);
    }

    /// Source `source`'s answer to an invoke. An answer to an invoke that
    /// source was not sent, or was answered already, is dropped.
    pub fn source_result(&mut self, source: u16, r: PapPageResult) {
        self.run(|i| i.result(source, r));
    }

    fn run<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let r = {
            let mut i = self.inner.borrow_mut();
            i.expire();
            f(&mut i)
        };
        drain(&self.inner, &self.queue);
        wake(&self.inner);
        r
    }
}

/// Asks the host for ticks if the surface needs them and has not asked yet.
fn wake(inner: &Rc<RefCell<Inner>>) {
    let f = {
        let Ok(mut i) = inner.try_borrow_mut() else {
            return;
        };
        if i.armed || !i.needs_tick() {
            return;
        }
        i.armed = true;
        i.wake.clone()
    };
    if let Some(f) = f {
        f();
    }
}

/// Handles what the carrier queued, unless the surface is busy (then the
/// call that holds it drains the queue when it is done).
fn drain(inner: &Rc<RefCell<Inner>>, queue: &Rc<RefCell<VecDeque<Queued>>>) {
    loop {
        let Ok(mut i) = inner.try_borrow_mut() else {
            return;
        };
        let Some(q) = queue.borrow_mut().pop_front() else {
            return;
        };
        match q {
            Queued::Invoke(inv) => i.invoke(*inv),
            Queued::Observed(on) => {
                i.set_observed(on);
                let hook = i.observed_hook.clone();
                drop(i);
                if let Some(hook) = hook {
                    hook(on);
                }
            }
            Queued::Lost => i.resend(),
        }
    }
}

/// The states of a tab's node: the tab whose page shows is the selected one (a
/// page in a hidden tab says so on its root).
fn tab_states(page: States) -> States {
    if page.contains(States::OFFSCREEN) {
        States::ENABLED
    } else {
        States::ENABLED | States::SELECTED
    }
}

impl Inner {
    fn open(&mut self, source: u16, token: String) -> Result<bool, AppError> {
        self.check_source(source)?;
        if let Err(why) = self.number(source) {
            self.break_source(source, &why);
            return Err(AppError::Malformed(why));
        }
        let old = self.sources.remove(&source).unwrap_or_default();
        self.sources.insert(
            source,
            Source {
                root: old.root,
                documents: old.documents,
                last: old.last,
                used: old.used,
                token,
                ..Source::default()
            },
        );
        // What it said before it started over never comes now.
        self.fail_waiting(source);
        Ok(self.observed)
    }

    fn check_source(&self, source: u16) -> Result<(), AppError> {
        if source < self.layout.sources() {
            Ok(())
        } else {
            Err(AppError::Malformed("no such source".into()))
        }
    }

    /// The number in the ids of `source`'s page now.
    fn number(&self, source: u16) -> Result<u16, String> {
        let generation = self.generations.get(&source).copied().unwrap_or(0);
        self.layout
            .number(source, generation)
            .ok_or_else(|| "no ids left".to_owned())
    }

    /// A new page took `source`'s place without closing it (a reload): its
    /// tree gets a new number, so no id or verb index of the page before
    /// names one of its nodes, and nothing the page before said is waited
    /// for. Its seqs count from the start again.
    fn new_page(&mut self, source: u16) -> Result<(), String> {
        self.renumber(source);
        self.fail_waiting(source);
        self.source_mut(source).seqs.clear();
        self.number(source).map(|_| ())
    }

    /// The page of `source` starts over, or is gone: if a tree of it went out,
    /// what comes next there gets a new number.
    fn renumber(&mut self, source: u16) {
        if let Some(s) = self.sources.get_mut(&source)
            && std::mem::take(&mut s.used)
        {
            let g = self.generations.entry(source).or_default();
            *g = g.saturating_add(1);
        }
    }

    fn emit_page_event(&self, source: u16, json: &str) {
        if let Some(sink) = &self.sink {
            sink(source, json);
        }
    }

    fn set_observed(&mut self, on: bool) {
        self.observed = on;
        if on {
            // Every page now sends its tree again, under the same ids, and says
            // again if it is busy. Until a source's comes, what the surface
            // kept of it names nothing in the page: it must not go out with
            // another source's snapshot.
            for s in self.sources.values_mut() {
                s.root = None;
                s.documents.clear();
                s.busy = false;
            }
            self.busy = false;
        }
        let event = pap_observed_event(on);
        for &source in self.sources.keys() {
            self.emit_page_event(source, &event);
        }
    }

    fn set_origin(&mut self, origin: (i32, i32)) {
        if std::mem::replace(&mut self.origin, origin) == origin {
            return;
        }
        let begun: Vec<u16> = self
            .sources
            .iter()
            .filter(|(_, s)| matches!(s.phase, Phase::InSnapshot | Phase::Live))
            .map(|(&source, _)| source)
            .collect();
        for source in begun {
            self.start_over(source);
        }
    }

    fn set_site(&mut self, source: u16, site: Option<Site>) {
        if !self.layout.web_page(source) || self.check_source(source).is_err() {
            return;
        }
        let was = self.stamps.get(&source).cloned();
        if was.as_ref().is_some_and(|w| w.site == site) {
            return;
        }
        let place = was.as_ref().map_or((0, 0, 0, 0), |w| w.place);
        self.stamps.insert(source, Stamp { site, place });
        let begun = self.sources.get(&source).is_some_and(|s| {
            s.root.is_some() || matches!(s.phase, Phase::InSnapshot | Phase::Live)
        });
        if was.is_some() && begun {
            // Another site's page: what it sent never shows under this one,
            // and nothing more of it is taken.
            self.drop_page(source, "its tab went to another site");
        } else if let Err(e) = self.rebuild(Change::Keep) {
            eprintln!("pap: {} could not add a tab: {e}", self.app_id);
        }
    }

    fn set_place(&mut self, source: u16, place: (i32, i32, i32, i32)) {
        if !self.layout.web_page(source) || self.check_source(source).is_err() {
            return;
        }
        let Some(stamp) = self.stamps.get_mut(&source) else {
            return;
        };
        if stamp.place == place {
            return;
        }
        let moved = (stamp.place.0, stamp.place.1) != (place.0, place.1);
        stamp.place = place;
        let begun = self
            .sources
            .get(&source)
            .is_some_and(|s| matches!(s.phase, Phase::InSnapshot | Phase::Live));
        if moved && begun {
            self.start_over(source);
        }
        // The Document node's bounds are the view's.
        if let Err(e) = self.rebuild(Change::Keep) {
            eprintln!("pap: {} could not move a tab: {e}", self.app_id);
        }
    }

    /// What a page sent goes, and nothing more of it is taken until a page
    /// opens there again: its unanswered invokes are forgotten, and the next
    /// page there gets ids none before it had.
    fn drop_page(&mut self, source: u16, why: &str) {
        self.outstanding.retain(|o| o.source != source);
        let had_tree = self.sources.get(&source).is_some_and(|s| s.root.is_some());
        self.renumber(source);
        self.break_source(source, why);
        // With no tree out `break_source` sends nothing: the tab's
        // `Document` node shows the new stamp all the same.
        if !had_tree && let Err(e) = self.rebuild(Change::Keep) {
            eprintln!("pap: {} could not show a tab: {e}", self.app_id);
        }
    }

    /// Where `source`'s page starts in the surface: the window's own top
    /// ([`PapSurface::set_origin`]), and a Browser tab's view on top of it.
    fn origin_of(&self, source: u16) -> (i32, i32) {
        match self.stamps.get(&source) {
            Some(s) => (
                self.origin.0.saturating_add(s.place.0),
                self.origin.1.saturating_add(s.place.1),
            ),
            None => self.origin,
        }
    }

    /// Drops what `source` has begun and asks its page for a fresh tree.
    fn start_over(&mut self, source: u16) {
        let src = self.source_mut(source);
        src.scratch = None;
        src.held.clear();
        src.held_cost = 0;
        src.held_since = None;
        src.phase = Phase::Broken;
        self.fail_waiting(source);
        self.emit_page_event(source, &pap_resync_event());
    }

    // ---- frames -------------------------------------------------------------

    /// Takes one page frame. An error refuses it: the source is then broken
    /// until it opens again, and nothing of the frame was sent.
    fn frame(&mut self, source: u16, mut f: PapPageFrame) -> Result<(), String> {
        // Nothing is taken from a source that can't go on, until it opens
        // again.
        if self
            .sources
            .get(&source)
            .is_some_and(|s| s.phase == Phase::Broken)
        {
            return Ok(());
        }
        let origin = self.origin_of(source);
        let web = self.layout.web_page(source);
        match &mut f {
            PapPageFrame::Snapshot(s) => {
                if web && (s.actions.as_ref().is_some_and(|a| !a.is_empty()) || app_verbs(&s.nodes))
                {
                    return Err(self.refuse(source, "a web page named an app verb"));
                }
                shift(&mut s.nodes, origin);
            }
            PapPageFrame::Diff(d) => {
                if web
                    && (d.actions.as_ref().is_some_and(|a| !a.is_empty()) || app_verbs(&d.upserts))
                {
                    return Err(self.refuse(source, "a web page named an app verb"));
                }
                shift(&mut d.upserts, origin);
            }
            _ => {}
        }
        if web {
            match &mut f {
                PapPageFrame::Snapshot(s) => plain_roles(&mut s.nodes),
                PapPageFrame::Diff(d) => plain_roles(&mut d.upserts),
                _ => {}
            }
        }
        let src = self.sources.entry(source).or_default();
        let seq = f.seq();
        let next = seq == src.last.wrapping_add(1);
        let held = !src.held.is_empty();
        // A page counts its seqs up for as long as it lives; one that counts
        // from the start again is a new page (a reload), which numbers its
        // nodes from 1 again.
        let mut new_page = false;
        let order = match (src.phase, &f) {
            (Phase::Broken, _) => return Ok(()),
            // A snapshot may start at any seq: the page reloaded, or starts
            // over.
            (Phase::Fresh, PapPageFrame::Snapshot(_))
            | (Phase::Live, PapPageFrame::Snapshot(_)) => {
                new_page = seq <= src.last;
                src.held.clear();
                src.held_cost = 0;
                src.held_since = None;
                src.scratch = Some(Scratch::new());
                src.phase = Phase::InSnapshot;
                Ok(())
            }
            (Phase::Fresh, _) => Err("no snapshot yet".to_owned()),
            (Phase::InSnapshot, PapPageFrame::Snapshot(_) | PapPageFrame::TextDelta(_)) if next => {
                Ok(())
            }
            // Inside a split change only its diff frames may come.
            (Phase::Live, PapPageFrame::Diff(_)) if next => Ok(()),
            (Phase::Live, _) if next && !held => Ok(()),
            _ => Err(format!("frame {seq} out of order")),
        };
        if order.is_ok() {
            src.last = seq;
        }
        let order = match order {
            Ok(()) if new_page => self.new_page(source),
            other => other,
        };
        let result = order.and_then(|()| match f {
            PapPageFrame::Snapshot(s) => self.snapshot_part(source, s),
            PapPageFrame::TextDelta(d) if self.in_snapshot(source) => self.scratch_delta(source, d),
            PapPageFrame::TextDelta(d) => self.text_delta(source, d),
            PapPageFrame::Diff(d) => self.diff(source, d),
            PapPageFrame::Settle(s) => self.settle(source, s.seq, s.busy),
            PapPageFrame::Activated(a) => {
                let node = self.layout.node_out(self.number(source)?, a.node)?;
                self.send_one(
                    source,
                    &[a.seq],
                    Body::Activated(pb::Activated {
                        node,
                        by_user: a.by_user,
                    }),
                )
            }
        });
        if let Err(why) = &result {
            self.break_source(source, why);
        } else {
            self.release_waiting(source);
        }
        result
    }

    /// Refuses a frame of `source` before it is looked at: the source is
    /// broken as for any refused frame. Returns `why`.
    fn refuse(&mut self, source: u16, why: &str) -> String {
        self.break_source(source, why);
        why.to_owned()
    }

    /// `source` can't go on (a frame refused, a change never finished, no
    /// number left for its page): nothing more is taken from it until it
    /// opens again, and its tree goes, so that none of its old places can be
    /// clicked.
    fn break_source(&mut self, source: u16, why: &str) {
        eprintln!(
            "pap: {} dropped the tree of page {source}: {why}",
            self.app_id
        );
        let src = self.source_mut(source);
        src.phase = Phase::Broken;
        src.scratch = None;
        src.held.clear();
        src.held_cost = 0;
        src.held_since = None;
        let had_tree = src.root.is_some();
        self.fail_waiting(source);
        if (had_tree || std::mem::take(&mut self.spoiled))
            && let Err(e) = self.rebuild(Change::Drop(source))
        {
            eprintln!("pap: {} could not drop a tree: {e}", self.app_id);
        }
        self.spoiled = false;
    }

    /// The helper lost a frame: every page's tree goes to it again, and
    /// whether the app is busy (that frame may be the lost one). A page whose
    /// tree isn't out yet sends it itself.
    fn resend(&mut self) {
        if self.sources.values().all(|s| s.root.is_none()) && self.stamps.is_empty() {
            return;
        }
        let busy = Body::Settle(pb::Settle {
            busy: self.busy,
            test_sent_unix_us: None,
        });
        if let Err(e) = self
            .rebuild(Change::Keep)
            .and_then(|()| self.send_checked(vec![busy], None).map(|_| ()))
        {
            eprintln!("pap: {} could not send its tree again: {e}", self.app_id);
        }
    }

    fn in_snapshot(&self, source: u16) -> bool {
        self.sources
            .get(&source)
            .is_some_and(|s| s.phase == Phase::InSnapshot)
    }

    fn source_mut(&mut self, source: u16) -> &mut Source {
        self.sources.entry(source).or_default()
    }

    fn snapshot_part(&mut self, source: u16, s: PapSnapshotFrame) -> Result<(), String> {
        let layout = self.layout;
        let number = self.number(source)?;
        let resolver = self.documents.clone();
        let src = self.source_mut(source);
        let Some(scratch) = src.scratch.as_mut() else {
            return Err("no snapshot in progress".into());
        };
        scratch.seqs.push(s.seq);
        let nodes = s
            .nodes
            .iter()
            .map(|n| node_pb(n, layout, number, &mut scratch.strings))
            .collect::<Result<Vec<_>, _>>()?;
        let actions = s
            .actions
            .iter()
            .flatten()
            .map(|a| action_pb(a, layout, number, &mut scratch.strings))
            .collect::<Result<Vec<_>, _>>()?;
        for token in s.documents.iter().flatten() {
            if let Some(path) = resolver.as_ref().and_then(|r| r(token))
                && scratch.documents.len() < MAX_PAP_DOCUMENTS
                && path.len() <= MAX_STRING_BYTES
            {
                scratch.documents.push(path);
            }
        }
        let body = Body::Snapshot(pb::Snapshot {
            root: layout.node_out(number, s.root)?,
            nodes,
            focus: s.focus.map(|f| layout.focus_out(number, f)).transpose()?,
            new_strings: scratch.strings.take_new(),
            actions,
            more: s.more,
            documents: Vec::new(),
        });
        scratch.apply(body)?;
        if s.more {
            return Ok(());
        }
        let Some(scratch) = src.scratch.take() else {
            return Err("no snapshot in progress".into());
        };
        self.rebuild(Change::Put(source, Box::new(scratch)))
    }

    fn scratch_delta(
        &mut self,
        source: u16,
        d: pikko_app_bridge::PapTextDeltaFrame,
    ) -> Result<(), String> {
        let node = self.layout.node_out(self.number(source)?, d.node)?;
        let Some(scratch) = self.source_mut(source).scratch.as_mut() else {
            return Err("no snapshot in progress".into());
        };
        scratch.seqs.push(d.seq);
        scratch.apply(Body::TextDelta(pb::TextDelta {
            node,
            start: d.start,
            delete_len: d.delete_len,
            insert: d.insert,
        }))
    }

    /// The surface's tree after `change`, sent as a fresh snapshot.
    fn rebuild(&mut self, change: Change) -> Result<(), String> {
        let layout = self.layout;
        let changed = change.source();
        let scratch = match &change {
            Change::Put(_, s) => Some(s),
            Change::Drop(_) | Change::Keep => None,
        };
        let new_root = scratch.map(|s| s.mirror.root_id());
        let live = |sources: &BTreeMap<u16, Source>, s: u16| {
            if changed == Some(s) {
                new_root
            } else {
                sources.get(&s).and_then(|x| x.root)
            }
        };
        // The nodes, verbs and focus that stay, as the helper has them now.
        let stays = |s: u16| changed != Some(s) && live(&self.sources, s).is_some();
        let mut nodes: Vec<Node> = self
            .mirror
            .iter()
            .filter(|n| layout.source_of_node(n.id).is_some_and(stays))
            .cloned()
            .collect();
        let mut actions: Vec<Action> = Vec::new();
        if let Some(s) = scratch {
            nodes.extend(s.mirror.iter().cloned());
            actions.extend(s.mirror.actions().iter().cloned());
        }
        actions.extend(
            self.mirror
                .actions()
                .iter()
                .filter(|a| layout.source_of_action(a.index).is_none_or(stays))
                .cloned(),
        );
        let new_focus = scratch.and_then(|s| s.mirror.focus());
        let old_focus = self
            .mirror
            .focus()
            .filter(|&f| layout.source_of_node(f).is_some_and(stays));
        let root = match layout {
            Layout::Single => match live(&self.sources, 0) {
                Some(r) => r,
                // The window's only page has no tree: an empty one, with no
                // place of its own.
                None => {
                    let r = self.sources.get(&0).and_then(|s| s.root);
                    let root = Node::new(r.unwrap_or(1), Role::GenericContainer);
                    let id = root.id;
                    nodes.push(root);
                    id
                }
            },
            Layout::Tabs { .. } => {
                let mut children = Vec::new();
                for s in 0..layout.sources() {
                    let Some(r) = live(&self.sources, s) else {
                        continue;
                    };
                    if s == 0 {
                        children.push(r);
                        continue;
                    }
                    let number = layout.number_of_node(r).unwrap_or(s);
                    let mut tab = Node::new(layout.tab_node(number), Role::Tab);
                    tab.key = Some(format!("tab.{}", s - 1));
                    if let Some(page) = nodes.iter().find(|n| n.id == r) {
                        tab.name = page.name.clone();
                        tab.states = tab_states(page.states);
                        tab.actions = layout.app_verbs(number, &page.actions);
                    }
                    tab.children = vec![r];
                    children.push(tab.id);
                    nodes.push(tab);
                }
                let mut top = Node::new(MERGED_ROOT, Role::GenericContainer);
                top.children = children;
                nodes.push(top);
                MERGED_ROOT
            }
            Layout::Browser { .. } => {
                let mut children = Vec::new();
                let mut verbs = Vec::new();
                if let Some(r) = live(&self.sources, 0) {
                    children.push(r);
                    // The chrome's own verbs (Task 45m: `browser.open` and
                    // the rest) are the window's, where an app's verbs are
                    // found.
                    if let (Some(n), Some(chrome)) =
                        (layout.number_of_node(r), nodes.iter().find(|x| x.id == r))
                    {
                        verbs = layout.app_verbs(n, &chrome.actions);
                    }
                }
                for (&s, stamp) in &self.stamps {
                    let root = live(&self.sources, s);
                    let number = match root.and_then(|r| layout.number_of_node(r)) {
                        Some(n) => n,
                        None => match self.number(s) {
                            Ok(n) => n,
                            // No ids left: the tab can't be shown at all.
                            Err(_) => continue,
                        },
                    };
                    let page = root.and_then(|r| nodes.iter().find(|n| n.id == r));
                    let mut doc = Node::new(layout.document_node(number), Role::Document);
                    doc.site = stamp.site.as_ref().map(|x| x.as_str().to_owned());
                    let (x, y, w, h) = stamp.place;
                    doc.bounds = (w > 0 && h > 0).then_some(RectI {
                        x: x.saturating_add(self.origin.0),
                        y: y.saturating_add(self.origin.1),
                        w,
                        h,
                    });
                    let mut tab = Node::new(layout.tab_node(number), Role::Tab);
                    tab.key = Some(format!("tab.{}", s - 1));
                    tab.states = States::ENABLED;
                    if let Some(page) = page {
                        doc.name = page.name.clone();
                        tab.name = page.name.clone();
                        tab.states = tab_states(page.states);
                        doc.children = vec![page.id];
                    }
                    tab.children = vec![doc.id];
                    children.push(tab.id);
                    nodes.push(doc);
                    nodes.push(tab);
                }
                let mut top = Node::new(MERGED_ROOT, Role::GenericContainer);
                top.children = children;
                top.actions = verbs;
                nodes.push(top);
                MERGED_ROOT
            }
        };
        let mut documents: Vec<String> = Vec::new();
        for (&s, src) in &self.sources {
            if changed != Some(s) && src.root.is_some() {
                documents.extend(src.documents.iter().cloned());
            }
        }
        if let Some(sc) = scratch {
            documents.extend(sc.documents.iter().cloned());
        }
        let mut tree = Mirror::from_tree(0, root, nodes, new_focus.or(old_focus));
        tree.set_actions(actions);
        tree.set_documents(documents);
        let mut strings = StringTable::default();
        let bodies = tree.to_snapshot(&mut strings);
        let mut fresh = Mirror::new();
        let last = self.send_checked(bodies, Some(&mut fresh))?;
        self.mirror = fresh;
        self.strings = strings;
        match change {
            Change::Put(source, sc) => {
                let src = self.source_mut(source);
                src.root = new_root;
                src.used = true;
                src.documents = sc.documents;
                src.phase = Phase::Live;
                for p in sc.seqs {
                    remember(src, p, last);
                }
            }
            Change::Drop(source) => {
                let src = self.source_mut(source);
                src.root = None;
                src.documents.clear();
            }
            Change::Keep => {}
        }
        Ok(())
    }

    fn diff(&mut self, source: u16, d: PapDiffFrame) -> Result<(), String> {
        let now = (self.clock)();
        let src = self.source_mut(source);
        let more = d.more;
        src.held_since.get_or_insert(now);
        src.held_cost += held_cost(&d);
        src.held.push(d);
        if more {
            if src.held.len() > MAX_HELD_FRAMES || src.held_cost > MAX_HELD_BYTES {
                return Err("a split change too long".into());
            }
            return Ok(());
        }
        src.held_cost = 0;
        src.held_since = None;
        let batch = std::mem::take(&mut src.held);
        let seqs: Vec<u64> = batch.iter().map(|d| d.seq).collect();
        let layout = self.layout;
        let number = self.number(source)?;
        let mut bodies = Vec::new();
        let mut secrecy: BTreeMap<u64, Secrecy> = BTreeMap::new();
        let mut converted = Vec::new();
        for d in &batch {
            let parts = match diff_parts(d, layout, number, &mut self.strings) {
                Ok(p) => p,
                Err(e) => return Err(self.spoil(e)),
            };
            converted.push((parts, d.focus));
        }
        let new_strings = self.strings.take_new();
        let mut strings = Some(new_strings);
        // A node secure anywhere in the change is secure in all of it: a value
        // in one part must not leave because a later part marks the node
        // secure.
        let mut ever_secure = BTreeSet::new();
        for (parts, _) in &converted {
            for u in &parts.upserts {
                let before = secrecy
                    .get(&u.id)
                    .copied()
                    .or_else(|| self.secrecy_of(u.id));
                let after = before.unwrap_or_default().after(u);
                if before.is_some_and(Secrecy::secure) || after.secure() {
                    ever_secure.insert(u.id);
                }
                secrecy.insert(u.id, after);
            }
        }
        secrecy.clear();
        // The source's root, whose name, app verbs and showing its Tab node
        // repeats (Office).
        let tab = match layout {
            Layout::Tabs { .. } | Layout::Browser { .. } if source > 0 => self
                .sources
                .get(&source)
                .and_then(|s| s.root)
                .filter(|_| self.mirror.node(layout.tab_node(number)).is_some()),
            _ => None,
        };
        // Plutos Browser's chrome: its root's verbs are the window's too.
        let chrome = match layout {
            Layout::Browser { .. } if source == 0 => self
                .sources
                .get(&0)
                .and_then(|s| s.root)
                .filter(|_| self.mirror.node(MERGED_ROOT).is_some()),
            _ => None,
        };
        for (mut parts, focus) in converted {
            let mut tab_change = pb::Node {
                id: layout.tab_node(number),
                ..pb::Node::default()
            };
            let mut window_verbs = None;
            for u in &mut parts.upserts {
                let before = secrecy
                    .get(&u.id)
                    .copied()
                    .or_else(|| self.secrecy_of(u.id));
                secrecy.insert(u.id, drop_secrets(u, before));
                if ever_secure.contains(&u.id) {
                    if u.value.is_some() {
                        u.value = Some(pb::Value { kind: None });
                    }
                    if u.text.is_some() {
                        u.text = Some(pb::TextInfo::default());
                    }
                }
                if Some(u.id) == chrome
                    && let Some(a) = &u.actions
                {
                    window_verbs = Some(pb::U32List {
                        values: layout.app_verbs(number, &a.values),
                    });
                }
                if Some(u.id) == tab {
                    tab_change.name_ref = u.name_ref.or(tab_change.name_ref);
                    if let Some(s) = u.states {
                        tab_change.states = Some(tab_states(States::from_bits_truncate(s)).bits());
                    }
                    if let Some(a) = &u.actions {
                        tab_change.actions = Some(pb::U32List {
                            values: layout.app_verbs(number, &a.values),
                        });
                    }
                }
            }
            // A Browser tab's `Document` node is named as its page.
            if layout.web_page(source) && tab_change.name_ref.is_some() {
                parts.upserts.push(pb::Node {
                    id: layout.document_node(number),
                    name_ref: tab_change.name_ref,
                    ..pb::Node::default()
                });
            }
            if tab_change.name_ref.is_some()
                || tab_change.states.is_some()
                || tab_change.actions.is_some()
            {
                parts.upserts.push(tab_change);
            }
            if window_verbs.is_some() {
                parts.upserts.push(pb::Node {
                    id: MERGED_ROOT,
                    actions: window_verbs,
                    ..pb::Node::default()
                });
            }
            let focus = match focus {
                Some(0) => {
                    // Nothing focused in this source: only clears a focus
                    // that is the source's own.
                    let owned = self
                        .mirror
                        .focus()
                        .is_none_or(|f| layout.source_of_node(f) == Some(source));
                    owned.then_some(0)
                }
                Some(f) => Some(match layout.node_out(number, f) {
                    Ok(f) => f,
                    Err(e) => return Err(self.spoil(e)),
                }),
                None => None,
            };
            let cut = cut_diff(
                parts.upserts,
                parts.removed,
                focus,
                parts.actions,
                strings.take().unwrap_or_default(),
            );
            match cut {
                Ok(c) => bodies.extend(c.into_iter().map(Body::Diff)),
                Err(e) => return Err(self.spoil(e)),
            }
        }
        if let Some(Body::Diff(last)) = bodies.last_mut() {
            last.more = false;
        }
        match self.send_checked(bodies, None) {
            Ok(last) => {
                let src = self.source_mut(source);
                for p in seqs {
                    remember(src, p, last);
                }
                Ok(())
            }
            Err(e) => Err(self.spoil(e)),
        }
    }

    /// How secure the helper's copy of node `id` is, if it has one.
    fn secrecy_of(&self, id: u64) -> Option<Secrecy> {
        self.mirror.node(id).map(|n| Secrecy {
            bit: n.states.contains(pap_tree::States::SECURE),
            password: n.role == Role::PasswordInput,
        })
    }

    fn text_delta(
        &mut self,
        source: u16,
        d: pikko_app_bridge::PapTextDeltaFrame,
    ) -> Result<(), String> {
        let node = self.layout.node_out(self.number(source)?, d.node)?;
        // Typing into a secure node: nothing of it leaves.
        if self.mirror.node(node).is_some_and(Node::is_secure) {
            let last = self.last_sent;
            remember(self.source_mut(source), d.seq, last);
            return Ok(());
        }
        self.send_one(
            source,
            &[d.seq],
            Body::TextDelta(pb::TextDelta {
                node,
                start: d.start,
                delete_len: d.delete_len,
                insert: d.insert,
            }),
        )
        .map_err(|e| self.spoil(e))
    }

    fn settle(&mut self, source: u16, seq: u64, busy: bool) -> Result<(), String> {
        self.source_mut(source).busy = busy;
        let any = self.sources.values().any(|s| s.busy);
        if any == self.busy {
            let last = self.last_sent;
            remember(self.source_mut(source), seq, last);
            return Ok(());
        }
        self.busy = any;
        self.send_one(source, &[seq], settle_frame(any))
    }

    fn send_one(&mut self, source: u16, seqs: &[u64], body: Body) -> Result<(), String> {
        let last = self.send_checked(vec![body], None)?;
        let src = self.source_mut(source);
        for &p in seqs {
            remember(src, p, last);
        }
        Ok(())
    }

    /// Encodes `bodies` as the stream's next frames, applies each to the
    /// surface's mirror (or, for a snapshot, to `fresh`), and sends them only
    /// if every one applied. Returns the last frame's seq.
    fn send_checked(
        &mut self,
        bodies: Vec<Body>,
        mut fresh: Option<&mut Mirror>,
    ) -> Result<u64, String> {
        let mut base = if fresh.is_some() { 0 } else { self.last_sent };
        let mut out = Vec::with_capacity(bodies.len());
        for body in bodies {
            let seq = self.next_seq;
            self.next_seq += 1;
            let bytes = encode_frame(seq, base, &body);
            if bytes.len() - HEADER_LEN > MAX_PART_BYTES {
                return Err("a frame too big".into());
            }
            let frame = decode_frame(&bytes, MAX_PART_BYTES).map_err(|e| e.to_string())?;
            let mirror = match fresh.as_deref_mut() {
                Some(m) => m,
                None => &mut self.mirror,
            };
            mirror.apply(&frame).map_err(|e| e.to_string())?;
            out.push(bytes);
            base = seq;
        }
        for bytes in out {
            self.carrier.send(bytes);
        }
        self.last_sent = base;
        Ok(base)
    }

    /// A frame failed part way: strings may have been interned for frames
    /// never sent, and the mirror may want a snapshot, so the surface's tree
    /// goes again with a fresh string table ([`Self::break_source`] sends it).
    /// Returns `why`, for the refusal.
    fn spoil(&mut self, why: String) -> String {
        self.spoiled = true;
        why
    }

    fn close(&mut self, source: u16) {
        if self.check_source(source).is_err() {
            return;
        }
        self.outstanding.retain(|o| o.source != source);
        self.fail_waiting(source);
        let had_tree = self.sources.get(&source).is_some_and(|s| s.root.is_some());
        let stamped = self.stamps.remove(&source).is_some();
        if (had_tree || stamped)
            && self.layout.merged()
            && let Err(e) = self.rebuild(Change::Drop(source))
        {
            eprintln!("pap: {} could not drop a closed tab: {e}", self.app_id);
        }
        self.renumber(source);
        self.sources.remove(&source);
        let any = self.sources.values().any(|s| s.busy);
        if any != self.busy {
            self.busy = any;
            if let Err(e) = self.send_checked(vec![settle_frame(any)], None) {
                eprintln!("pap: {} could not settle: {e}", self.app_id);
            }
        }
    }

    // ---- invokes ------------------------------------------------------------

    /// Answers an invoke itself, without the page.
    fn answer(&mut self, request_id: u64, status: pb::InvokeStatus, message: &str) {
        let body = Body::InvokeResult(pb::InvokeResult {
            request_id,
            status: status as i32,
            result_seq: 0,
            undo_token: None,
            message: Some(message.to_owned()),
        });
        if let Err(e) = self.send_checked(vec![body], None) {
            eprintln!("pap: {} could not answer an invoke: {e}", self.app_id);
        }
    }

    fn invoke(&mut self, mut inv: pb::Invoke) {
        let refused = pb::InvokeStatus::Refused;
        // How far the step was cleared, and what an outside page's node was
        // judged as (Task 45m): the input helper's, passed on to the page
        // with the invoke.
        let approved = inv.approved_risk.map(Risk::from_pb);
        let expect = inv.expect.take();
        if inv.request_id == 0 || inv.request_id > MAX_PAP_REQUEST_ID {
            return self.answer(inv.request_id, refused, "Bad invoke.");
        }
        // Past its deadline already: never run (F10). It is answered here,
        // not left to the page, whose own refusal would come after the
        // expiry below had answered it failed.
        if inv.deadline_unix_ms != 0 && (self.clock)() > inv.deadline_unix_ms {
            return self.answer(inv.request_id, refused, "late");
        }
        let Some(route) = self.layout.route(inv.node, inv.action) else {
            return self.answer(inv.request_id, refused, "I can't find that on screen.");
        };
        let (source, node, action) = (route.source, route.node, route.action);
        // Only a page whose tree is out: not one that has opened again and
        // whose new snapshot has not landed; nor the page there now when the
        // id is one an earlier page there had.
        let live = self
            .sources
            .get(&source)
            .is_some_and(|s| s.root.is_some() && s.phase == Phase::Live)
            && route.number.is_none_or(|n| self.number(source) == Ok(n));
        if !live || self.sink.is_none() {
            return self.answer(inv.request_id, refused, "I can't find that on screen.");
        }
        let Some(params) = params(&inv.params) else {
            return self.answer(inv.request_id, refused, "Bad invoke.");
        };
        if inv.change_id.len() > MAX_CHANGE_ID {
            return self.answer(inv.request_id, refused, "Bad invoke.");
        }
        let page = PapPageInvoke {
            request_id: inv.request_id,
            node,
            action,
            params,
            change_id: (!inv.change_id.is_empty()).then_some(inv.change_id),
            deadline_unix_ms: inv.deadline_unix_ms,
        };
        // Its time is up at its deadline, and never later than the timeout
        // from now (a deadline far off must not keep a result waiting).
        let cap = (self.clock)().saturating_add(self.timeout_ms);
        let expires = match inv.deadline_unix_ms {
            0 => cap,
            d => d.min(cap),
        };
        self.outstanding.retain(|o| o.request_id != inv.request_id);
        self.outstanding.push_back(Outstanding {
            request_id: inv.request_id,
            source,
            expires,
        });
        while self.outstanding.len() > MAX_OUTSTANDING {
            // Too many at once: the oldest is answered now, never left to
            // its deadline.
            if let Some(old) = self.outstanding.pop_front() {
                self.answer(
                    old.request_id,
                    pb::InvokeStatus::Failed,
                    "Too many actions at once.",
                );
            }
        }
        // With the token of the page it is meant for: if that page has
        // reloaded meanwhile, the new one refuses it.
        let token = self.sources.get(&source).map_or("", |s| s.token.as_str());
        let mut event = serde_json::json!({ "event": "pap_invoke", "data": page, "token": token });
        if let Some(r) = approved {
            event["approvedRisk"] = serde_json::Value::from(risk_word(r));
        }
        if let Some(e) = expect {
            event["expect"] = serde_json::json!({
                "name": e.name,
                "shown": e.shown,
                "address": e.address,
                "method": e.method,
                "target": e.target,
            });
        }
        self.emit_page_event(source, &event.to_string());
    }

    fn result(&mut self, source: u16, r: PapPageResult) {
        let Some(at) = self
            .outstanding
            .iter()
            .position(|o| o.request_id == r.request_id && o.source == source)
        else {
            return;
        };
        let Some(invoke) = self.outstanding.remove(at) else {
            return;
        };
        let (status, undo_token, message) = match r.undo_token {
            Some(t) if t.len() > MAX_UNDO_TOKEN_BYTES => (
                pb::InvokeStatus::Failed,
                None,
                Some("Undo token too long.".to_owned()),
            ),
            Some(t) if t.chars().any(char::is_control) => (
                pb::InvokeStatus::Failed,
                None,
                Some("Bad undo token.".to_owned()),
            ),
            t => (
                status(r.status),
                t.map(String::into_bytes),
                r.message.map(|m| cut(m, MAX_PAP_RESULT_MESSAGE_BYTES)),
            ),
        };
        let result = pb::InvokeResult {
            request_id: r.request_id,
            status: status as i32,
            result_seq: 0,
            undo_token,
            message,
        };
        if let Some(seq) = self.shown_at(source, r.result_seq) {
            return self.send_result(result, seq);
        }
        // It names a frame not sent yet: it waits for it, until its time is
        // up, and only so many of one page's wait.
        let waiting = self.waiting.iter().filter(|w| w.source == source).count();
        if waiting >= MAX_WAITING_PER_SOURCE
            || invoke.expires <= (self.clock)()
            || !self.sources.contains_key(&source)
        {
            return self.answer(r.request_id, pb::InvokeStatus::Failed, UNFINISHED);
        }
        self.waiting.push(Waiting {
            source,
            page_seq: r.result_seq,
            result,
            expires: invoke.expires,
        });
    }

    /// The surface frame that shows page frame `page` of `source`: that
    /// frame's, or else the next one sent after it. `None` while no frame
    /// sent shows it yet.
    fn shown_at(&self, source: u16, page: u64) -> Option<u64> {
        if page == 0 {
            return Some(0);
        }
        let src = self.sources.get(&source)?;
        src.seqs.range(page..).next().map(|(_, &surface)| surface)
    }

    /// Sends the results waiting for `source`'s frames that are out now.
    fn release_waiting(&mut self, source: u16) {
        let waiting = std::mem::take(&mut self.waiting);
        for w in waiting {
            match (w.source == source)
                .then(|| self.shown_at(w.source, w.page_seq))
                .flatten()
            {
                Some(seq) => self.send_result(w.result, seq),
                None => self.waiting.push(w),
            }
        }
    }

    /// Answers FAILED every result waiting for `source`'s frames: the page
    /// started over, was refused, or is gone, so they never come.
    fn fail_waiting(&mut self, source: u16) {
        let (gone, kept) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| w.source == source);
        self.waiting = kept;
        for w in gone {
            self.answer(w.result.request_id, pb::InvokeStatus::Failed, UNFINISHED);
        }
    }

    /// What has run out of time: waiting results are answered FAILED, and a
    /// split change held past the timeout is dropped, its page broken until
    /// it opens again and asked to.
    fn needs_tick(&self) -> bool {
        !self.outstanding.is_empty()
            || !self.waiting.is_empty()
            || self.sources.values().any(|s| s.held_since.is_some())
    }

    fn expire(&mut self) {
        let now = (self.clock)();
        // Invokes the page never answered, in time.
        let mut unanswered = Vec::new();
        self.outstanding.retain(|o| {
            let late = o.expires <= now;
            if late {
                unanswered.push(o.request_id);
            }
            !late
        });
        for id in unanswered {
            self.answer(
                id,
                pb::InvokeStatus::Failed,
                "The app didn't answer in time.",
            );
        }
        let (late, kept): (Vec<Waiting>, Vec<Waiting>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| w.expires <= now);
        self.waiting = kept;
        for w in late {
            self.answer(w.result.request_id, pb::InvokeStatus::Failed, UNFINISHED);
        }
        let timeout = self.timeout_ms;
        let stuck: Vec<u16> = self
            .sources
            .iter()
            .filter(|(_, s)| {
                s.held_since
                    .is_some_and(|t| now >= t.saturating_add(timeout))
            })
            .map(|(&source, _)| source)
            .collect();
        for source in stuck {
            self.break_source(source, "a change it never finished");
            self.emit_page_event(source, &pap_resync_event());
        }
    }

    fn send_result(&mut self, mut result: pb::InvokeResult, result_seq: u64) {
        result.result_seq = result_seq;
        if let Err(e) = self.send_checked(vec![Body::InvokeResult(result)], None) {
            eprintln!("pap: {} could not send a result: {e}", self.app_id);
        }
    }
}

/// Whether `t` may be a page's token: 1 to [`MAX_PAGE_TOKEN_BYTES`]
/// letters, digits, `-` and `_`.
fn page_token(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= MAX_PAGE_TOKEN_BYTES
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `s` cut to at most `max` bytes, at a character boundary.
fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut at = max;
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        s.truncate(at);
    }
    s
}

/// Moves the places `nodes` give by `by`, from the page's corner to the
/// surface's. The window's own top lies above the page then: what is scrolled
/// partly out over the page's edge is cut there, so that its middle isn't a
/// place on the top. What is out whole stays outside, and all zeros (no
/// place at all) stay zeros.
fn shift(nodes: &mut [PapPageNode], by: (i32, i32)) {
    if by == (0, 0) {
        return;
    }
    let cut = |at: i32, len: i32, by: i32| match at.saturating_add(len) {
        ..=0 => (at, len),
        end => (at.max(0).saturating_add(by), end - at.max(0)),
    };
    for b in nodes.iter_mut().filter_map(|n| n.bounds.as_mut()) {
        let (x, w) = cut(b.x, b.w, by.0);
        let (y, h) = cut(b.y, b.h, by.1);
        (b.x, b.y, b.w, b.h) = (x, y, w, h);
    }
}

/// Whether any of `nodes` lists an app verb (a web page may have none).
fn app_verbs(nodes: &[PapPageNode]) -> bool {
    nodes
        .iter()
        .filter_map(|n| n.actions.as_ref())
        .flatten()
        .any(|&a| a >= pap_page::FIRST_APP_VERB)
}

/// Inside a web page nothing is a window, a desktop, a document, a page or
/// a pane of its own: a page can't pass a part of itself off as one (the
/// host's `Document` node above it is the page).
fn plain_roles(nodes: &mut [PapPageNode]) {
    use pap_page::PapRole as R;
    for n in nodes {
        if matches!(
            n.role,
            Some(R::Window | R::Desktop | R::RootWebArea | R::Document | R::Pane | R::Tab)
        ) {
            n.role = Some(R::GenericContainer);
        }
    }
}

/// Page seq `page` is shown by surface frame `surface`; old entries go.
fn remember(src: &mut Source, page: u64, surface: u64) {
    src.seqs.insert(page, surface);
    while src.seqs.len() > SEQ_MAP {
        src.seqs.pop_first();
    }
}

/// An invoke's params as the page takes them, or `None` when one is not a
/// value a page can use: no value, a number that is not finite, a name used
/// twice, or too many or too long.
fn params(list: &[pb::ParamValue]) -> Option<BTreeMap<String, PapParam>> {
    use pb::param_value::Value as V;
    if list.len() > MAX_PARAMS {
        return None;
    }
    let mut out = BTreeMap::new();
    for p in list {
        if p.name.is_empty() || p.name.len() > MAX_STRING_BYTES {
            return None;
        }
        let v = match p.value.as_ref()? {
            V::Text(t) | V::FileToken(t) if t.len() <= MAX_STRING_BYTES => {
                PapParam::Text(t.clone())
            }
            V::Number(x) if x.is_finite() => PapParam::Number(*x),
            V::Flag(b) => PapParam::Flag(*b),
            _ => return None,
        };
        if out.insert(p.name.clone(), v).is_some() {
            return None;
        }
    }
    Some(out)
}

/// A risk as the pages' contract writes it.
fn risk_word(r: Risk) -> &'static str {
    match r {
        Risk::Read => "read",
        Risk::Change => "change",
        Risk::Send => "send",
        Risk::Delete => "delete",
        Risk::Spend => "spend",
    }
}
