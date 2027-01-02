//! Page JSON to PAP protobuf: pap-page's encoder (strings interned, secure
//! values dropped, diffs cut into frames that fit), with ids moved into the
//! surface's id space.
//!
//! A surface has one page ([`Layout::Single`]) or several sources merged into
//! one tree ([`Layout::Tabs`], Office: the window's own page as source 0 and
//! each tab's editor as source `tab + 1`). A source's node ids carry its
//! number in their top 16 bits and its app verbs carry it in theirs, so no
//! source can name, change or remove another's nodes or verbs: whatever id a
//! page writes lands in its own space. The host's own nodes (the merged root
//! and one `Tab` node per tab) use number 0xFFFF, which no page has.
//!
//! A page that starts over (it loads again, or a tab's slot is used again once
//! its file is closed) counts from 1 again, but an id or a verb index is never
//! reused for the life of a surface. So a source gets a new number each time
//! its page starts over: `source + generation * sources`, which still says
//! which source it is. A lone page's first number is 0, so its first ids go
//! out as they are.
//!
//! A page lists its app verbs on its root. A tab's `Tab` node (key `tab.<n>`)
//! lists them too, so a verb is chosen from the tab it runs in: with several
//! workbooks open, the window's own root can't say which one's `sheet.…` is
//! meant, and offers none of them.
//!
//! Plutos Browser's windows ([`Layout::Browser`]) are merged the same way:
//! the chrome is source 0, and each tab's page hangs from a `Tab` node and,
//! below it, a `Document` node of the host's that carries the site the
//! browser stamped from its own view (never one the page names). The page
//! is someone else's, so its tree may hold no app verbs, and nothing in it
//! is a window, a document or a pane of its own.

use pap_page::{DiffParts, MAX_PAGE_ID, PapDiffFrame, PapPageNode, Space, VerbDescriptorView};
pub(crate) use pap_page::{Secrecy, cut_diff, drop_secrets, held_cost, status};
use pap_schema::{StringTable, pb};

/// The bits of a merged node id below its source's number.
const SOURCE_SHIFT: u32 = 48;
/// The host's own nodes' number.
const HOST_SOURCE: u64 = 0xFFFF;
/// The merged tree's root (Office's window).
pub const MERGED_ROOT: u64 = (HOST_SOURCE << SOURCE_SHIFT) | 1;
/// App verb indices below this are a page's own; its source's number goes
/// above it (bits 16-31).
const VERB_SHIFT: u32 = 16;
const VERB_LOCAL_MAX: u32 = pap_page::MAX_PAGE_VERB;
const _: () = assert!(VERB_LOCAL_MAX == (1 << VERB_SHIFT) - 1);
/// App verbs start here; indices below are the standard verbs, shared by
/// every source.
const FIRST_APP_VERB: u32 = pap_page::FIRST_APP_VERB;

/// How a surface's sources share its tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// One page (source 0), its tree the surface's.
    Single,
    /// The window's page (source 0) and up to `tabs` tabs (sources 1..=tabs),
    /// each under its own `Tab` node.
    Tabs { tabs: u8 },
    /// Plutos Browser's window: the chrome (source 0) and up to `tabs` pages
    /// (sources 1..=tabs), each under its own `Tab` node and the host's
    /// `Document` node, which carries the page's site.
    Browser { tabs: u8 },
}

impl Layout {
    /// How many sources there may be.
    pub fn sources(self) -> u16 {
        match self {
            Layout::Single => 1,
            Layout::Tabs { tabs } | Layout::Browser { tabs } => u16::from(tabs) + 1,
        }
    }

    pub fn merged(self) -> bool {
        matches!(self, Layout::Tabs { .. } | Layout::Browser { .. })
    }

    /// Whether `source` is a web page (someone else's): a Browser tab.
    pub fn web_page(self, source: u16) -> bool {
        matches!(self, Layout::Browser { .. }) && source > 0
    }

    /// The number source `source` has the `generation`th time its page starts
    /// over (from 0). `None` when its numbers are used up.
    pub fn number(self, source: u16, generation: u32) -> Option<u16> {
        generation
            .checked_mul(u32::from(self.sources()))
            .and_then(|n| n.checked_add(u32::from(source)))
            .and_then(|n| u16::try_from(n).ok())
            .filter(|&n| u64::from(n) != HOST_SOURCE)
    }

    /// The source that has, or had, `number`.
    fn source_of(self, number: u16) -> u16 {
        number % self.sources()
    }

    /// The node id `local` of the page numbered `number`, in the surface's
    /// space.
    pub fn node_out(self, number: u16, local: u64) -> Result<u64, String> {
        if !(1..=MAX_PAGE_ID).contains(&local) {
            return Err(format!("node id {local}"));
        }
        Ok((u64::from(number) << SOURCE_SHIFT) | local)
    }

    /// A focus id: 0 (nothing focused) stays 0.
    pub fn focus_out(self, number: u16, local: u64) -> Result<u64, String> {
        if local == 0 {
            Ok(0)
        } else {
            self.node_out(number, local)
        }
    }

    /// The action index `index` of the page numbered `number`, in the
    /// surface's space.
    pub fn action_out(self, number: u16, index: u32) -> Result<u32, String> {
        if index == 0 {
            return Err("action index 0".into());
        }
        if index < FIRST_APP_VERB {
            Ok(index)
        } else if index > VERB_LOCAL_MAX {
            Err(format!("action index {index}"))
        } else {
            Ok((u32::from(number) << VERB_SHIFT) | index)
        }
    }

    /// The number in a surface node's id; `None` for the host's own nodes and
    /// for ids no page can have.
    pub fn number_of_node(self, id: u64) -> Option<u16> {
        let number = id >> SOURCE_SHIFT;
        (number != HOST_SOURCE && id & MAX_PAGE_ID != 0)
            .then(|| u16::try_from(number).ok())
            .flatten()
    }

    /// The source a surface node belongs to (see
    /// [`number_of_node`](Self::number_of_node)).
    pub fn source_of_node(self, id: u64) -> Option<u16> {
        self.number_of_node(id).map(|n| self.source_of(n))
    }

    /// The number in an action index; `None` for a standard verb, which every
    /// source shares.
    fn number_of_action(self, index: u32) -> Option<u16> {
        (index >= FIRST_APP_VERB).then_some((index >> VERB_SHIFT) as u16)
    }

    /// The source an action index belongs to; `None` for a standard verb.
    pub fn source_of_action(self, index: u32) -> Option<u16> {
        self.number_of_action(index).map(|n| self.source_of(n))
    }

    /// The app verbs of the page numbered `number` among a node's `actions`
    /// (both in the surface's space).
    pub fn app_verbs(self, number: u16, actions: &[u32]) -> Vec<u32> {
        let own = |a: &u32| *a >= FIRST_APP_VERB && self.number_of_action(*a) == Some(number);
        actions.iter().copied().filter(own).collect()
    }

    /// Where an invoke goes. `None` when the node and the action name
    /// different pages, or the node is no page's.
    pub fn route(self, node: Option<u64>, action: u32) -> Option<Route> {
        let node_number = match node {
            None => None,
            Some(id) => Some(self.number_of_node(id)?),
        };
        let action_number = self.number_of_action(action);
        let number = match (node_number, action_number) {
            (Some(a), Some(b)) if a != b => return None,
            (a, b) => a.or(b),
        };
        Some(Route {
            source: number.map_or(0, |n| self.source_of(n)),
            number,
            node: node.map(|id| id & MAX_PAGE_ID),
            action: match action_number {
                Some(_) => action & VERB_LOCAL_MAX,
                None => action,
            },
        })
    }

    /// The `Tab` node over the tree of the page numbered `number` (merged
    /// layout).
    pub fn tab_node(self, number: u16) -> u64 {
        (HOST_SOURCE << SOURCE_SHIFT) | (0x100 + u64::from(number))
    }

    /// The `Document` node between a Browser tab's `Tab` node and the tree
    /// of the page numbered `number`: the host's, with the page's site.
    pub fn document_node(self, number: u16) -> u64 {
        (HOST_SOURCE << SOURCE_SHIFT) | (0x2_0000 + u64::from(number))
    }
}

/// Where an invoke goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub source: u16,
    /// The number its node or action carries: an earlier page's when the one
    /// there now has another. `None` when neither says (no node, and a
    /// standard verb).
    pub number: Option<u16>,
    /// The node and the action in the page's own space.
    pub node: Option<u64>,
    pub action: u32,
}

/// The page numbered `number` in a layout: where its ids go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Page {
    layout: Layout,
    number: u16,
}

impl Space for Page {
    fn node(&self, local: u64) -> Result<u64, String> {
        self.layout.node_out(self.number, local)
    }

    fn focus(&self, local: u64) -> Result<u64, String> {
        self.layout.focus_out(self.number, local)
    }

    fn action(&self, index: u32) -> Result<u32, String> {
        self.layout.action_out(self.number, index)
    }

    /// A key goes to the tab that shows, whichever tab the verb is of.
    fn shortcuts(&self) -> bool {
        !self.layout.merged() || self.layout.source_of(self.number) == 0
    }
}

/// One page node as a protobuf node in the surface's space (pap-page's
/// encoder, with the ids of the page numbered `number`).
pub(crate) fn node_pb(
    n: &PapPageNode,
    layout: Layout,
    number: u16,
    strings: &mut StringTable,
) -> Result<pb::Node, String> {
    pap_page::node_pb(n, &Page { layout, number }, strings)
}

/// One verb descriptor in the surface's space.
pub(crate) fn action_pb(
    a: &VerbDescriptorView,
    layout: Layout,
    number: u16,
    strings: &mut StringTable,
) -> Result<pb::ActionDescriptor, String> {
    pap_page::action_pb(a, &Page { layout, number }, strings)
}

/// A page diff's upserts, removals and actions in the surface's space.
pub(crate) fn diff_parts(
    d: &PapDiffFrame,
    layout: Layout,
    number: u16,
    strings: &mut StringTable,
) -> Result<DiffParts, String> {
    pap_page::diff_parts(d, &Page { layout, number }, strings)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    use pap_schema::{Body, Frame, MAX_PART_BYTES, decode_frame, pb};
    use pap_tree::{Mirror, Role, States};
    use pikko_app_bridge::{
        AppCall, AppError, AppId, PapHostEvent, PapInvokeStatus, PapPageFrame, PapPageResult,
        decode,
    };
    use serde_json::{Value, json};

    use super::super::{Carrier, MAX_PAGE_TOKEN_BYTES, PapSurface};
    use super::*;

    type Hook<T> = RefCell<Option<Box<dyn Fn(T)>>>;
    /// An invoke's id, its node and action, and where it should land.
    type Route = (u64, (Option<u64>, u32), (u16, Option<u64>, u32));

    /// A carrier that keeps what it is sent and lets a test send invokes.
    #[derive(Default)]
    struct Rec {
        /// Every frame sent, in order.
        sent: RefCell<Vec<Vec<u8>>>,
        /// How many of them `take` has handed out.
        taken: RefCell<usize>,
        invoke: Hook<pb::Invoke>,
        observed: Hook<bool>,
        lost: Hook<()>,
    }

    impl Carrier for Rec {
        fn send(&self, frame: Vec<u8>) {
            self.sent.borrow_mut().push(frame);
        }
        fn on_invoke(&self, f: Box<dyn Fn(pb::Invoke)>) {
            *self.invoke.borrow_mut() = Some(f);
        }
        fn on_observed(&self, f: Box<dyn Fn(bool)>) {
            *self.observed.borrow_mut() = Some(f);
        }
        fn on_lost(&self, f: Box<dyn Fn(())>) {
            *self.lost.borrow_mut() = Some(f);
        }
    }

    impl Rec {
        /// The last frame sent never reached the helper.
        fn lose(&self) {
            self.sent.borrow_mut().pop();
            self.take();
            (self.lost.borrow().as_ref().unwrap())(());
        }
        fn frames(&self) -> Vec<Frame> {
            self.sent
                .borrow()
                .iter()
                .map(|b| decode_frame(b, MAX_PART_BYTES).unwrap())
                .collect()
        }
        /// The frames sent since the last `take`.
        fn take(&self) -> Vec<Frame> {
            let all = self.frames();
            let from = self.taken.replace(all.len());
            all[from..].to_vec()
        }
        fn invoke(&self, inv: pb::Invoke) {
            (self.invoke.borrow().as_ref().unwrap())(inv);
        }
    }

    type Events = Rc<RefCell<Vec<(u16, Value)>>>;

    fn surface(layout: Layout) -> (PapSurface, Rc<Rec>, Events) {
        surface_at(layout, 1)
    }

    fn surface_at(layout: Layout, first_seq: u64) -> (PapSurface, Rc<Rec>, Events) {
        let rec = Rc::new(Rec::default());
        let s = match layout {
            Layout::Single => PapSurface::new("org.pikkoos.Notes", rec.clone()),
            Layout::Tabs { tabs } => PapSurface::with_tabs("org.pikkoos.Office", rec.clone(), tabs),
            Layout::Browser { tabs } => {
                PapSurface::for_browser("org.pikkoos.Browser", rec.clone(), tabs)
            }
        }
        .first_seq(first_seq)
        // Unix ms 0: the tests' small deadlines are all still ahead.
        .with_clock(|| 0);
        let events: Events = Rc::default();
        let e = events.clone();
        s.set_page_sink(move |source, json| {
            e.borrow_mut()
                .push((source, serde_json::from_str(json).unwrap()));
        });
        (s, rec, events)
    }

    /// A page frame as the bridge decodes it (so every test frame is one a
    /// page may really send).
    fn page(f: Value) -> PapPageFrame {
        let raw = json!({"id": 1, "body": {"call": "pap_frame", "args": {"frame": f}}});
        match decode(AppId::Notes, &raw.to_string()).unwrap().body {
            AppCall::PapFrame { frame } => frame,
            other => panic!("{other:?}"),
        }
    }

    fn result(r: Value) -> PapPageResult {
        serde_json::from_value(r).unwrap()
    }

    /// The helper's side: every frame sent, applied in order.
    fn consumer(frames: &[Frame]) -> Mirror {
        let mut m = Mirror::new();
        for f in frames {
            m.apply(f).unwrap_or_else(|e| panic!("{e}: {f:?}"));
        }
        m
    }

    fn name_of(m: &Mirror, id: u64) -> String {
        m.node(id).map(|n| n.name.clone()).unwrap_or_default()
    }

    fn save_snapshot(seq: u64) -> Value {
        json!({"kind": "snapshot", "seq": seq, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "Window", "name": "Notes", "children": [2, 3]},
            {"id": 2, "key": "save", "role": "Button", "name": "Save", "actions": [1]},
            {"id": 3, "role": "PasswordInput", "name": "Password", "states": 128},
        ]})
    }

    #[test]
    fn page_frame_becomes_protobuf_with_string_refs() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
            "upserts": [{"id": 1, "children": [2, 3, 4]},
                        {"id": 4, "role": "Button", "name": "Save", "key": "save.copy"}]}),
        ))
        .unwrap();
        let frames = rec.frames();
        assert_eq!(frames.len(), 2);
        let Body::Snapshot(snap) = &frames[0].body else {
            panic!("{:?}", frames[0])
        };
        let Body::Diff(diff) = &frames[1].body else {
            panic!("{:?}", frames[1])
        };
        // "Save" travels once, in the first frame; the second names its ref.
        let saves = |v: &[String]| v.iter().filter(|s| *s == "Save").count();
        assert_eq!(saves(&snap.new_strings), 1);
        assert_eq!(saves(&diff.new_strings), 0);
        assert_eq!(diff.new_strings, ["save.copy"]);
        let save_ref = snap.nodes.iter().find(|n| n.id == 2).unwrap().name_ref;
        assert!(save_ref.is_some_and(|r| r > 0));
        assert_eq!(diff.upserts[1].name_ref, save_ref);
        assert_eq!(diff.upserts[1].role, Some(pb::Role::Button as i32));
        // The header chains: seqs from 1, the diff based on the snapshot.
        assert_eq!((frames[0].header.seq, frames[0].header.base_seq), (1, 0));
        assert_eq!((frames[1].header.seq, frames[1].header.base_seq), (2, 1));
        // The helper reads the same tree the page has.
        let m = consumer(&frames);
        assert_eq!(name_of(&m, 4), "Save");
        assert_eq!(m.node(2).unwrap().key.as_deref(), Some("save"));
        assert_eq!(m.node(1).unwrap().children, [2, 3, 4]);
    }

    /// The stage 4 benchmark (Task 30): a test build's idle frame says when
    /// it was sent, so agentd's wake can be timed from it. A busy frame never
    /// does, nor a frame of any other build.
    #[test]
    fn an_idle_frame_says_when_it_was_sent_in_test_builds() {
        let now_us = || {
            let d = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            u64::try_from(d.as_micros()).unwrap()
        };
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        s.page_frame(page(json!({"kind": "settle", "seq": 2, "busy": true})))
            .unwrap();
        let before = now_us();
        s.page_frame(page(json!({"kind": "settle", "seq": 3, "busy": false})))
            .unwrap();
        let after = now_us();
        let frames = rec.take();
        let settles: Vec<(bool, Option<u64>)> = frames
            .iter()
            .filter_map(|f| match &f.body {
                Body::Settle(st) => Some((st.busy, st.test_sent_unix_us)),
                _ => None,
            })
            .collect();
        assert_eq!(settles.len(), 2, "{settles:?}");
        assert_eq!(settles[0], (true, None), "a busy frame has no stamp");
        let (busy, stamp) = settles[1];
        assert!(!busy);
        if cfg!(feature = "test-hooks") {
            let t = stamp.expect("a test build stamps its idle frame");
            assert!((before..=after).contains(&t), "{before} <= {t} <= {after}");
        } else {
            assert_eq!(stamp, None, "only test builds stamp");
        }
        // The helper's copy keeps the stamp of the last idle frame.
        assert_eq!(consumer(&frames).idle_stamp(), stamp);
    }

    #[test]
    fn result_seq_is_translated_to_surface_seq() {
        let (mut s, rec, events) = surface_at(Layout::Single, 41);
        s.page_frame(page(save_snapshot(1))).unwrap();
        for seq in [2, 3] {
            s.page_frame(page(
                json!({"kind": "diff", "seq": seq, "more": false, "removed": [],
                "upserts": [{"id": 2, "name": format!("Save {seq}")}]}),
            ))
            .unwrap();
        }
        let seqs: Vec<u64> = rec.take().iter().map(|f| f.header.seq).collect();
        assert_eq!(seqs, [41, 42, 43]);

        rec.invoke(pb::Invoke {
            request_id: 7,
            node: Some(2),
            action: 1,
            deadline_unix_ms: 1_765_000_000_123,
            ..pb::Invoke::default()
        });
        assert_eq!(events.borrow().len(), 1);
        s.page_result(result(
            json!({"requestId": 7, "status": "done", "resultSeq": 2}),
        ));
        let sent = rec.take();
        assert_eq!(sent.len(), 1);
        let Body::InvokeResult(r) = &sent[0].body else {
            panic!("{:?}", sent[0])
        };
        assert_eq!(
            (r.request_id, r.status, r.result_seq),
            (7, pb::InvokeStatus::Done as i32, 42)
        );
        // It takes its place in the stream's chain.
        assert_eq!((sent[0].header.seq, sent[0].header.base_seq), (44, 43));
        // Nothing changed: 0 stays 0.
        rec.invoke(pb::Invoke {
            request_id: 8,
            node: Some(2),
            action: 1,
            deadline_unix_ms: 1,
            ..pb::Invoke::default()
        });
        s.page_result(result(
            json!({"requestId": 8, "status": "refused", "resultSeq": 0, "message": "late"}),
        ));
        let Body::InvokeResult(r) = &rec.take()[0].body else {
            panic!()
        };
        assert_eq!((r.result_seq, r.message.as_deref()), (0, Some("late")));
    }

    #[test]
    fn text_delta_parts_pass_through_in_order() {
        let (mut s, rec, _) = surface(Layout::Single);
        // A 120 kB document: the page sends its node empty, then the text as
        // deltas inside the part sequence, then the last part.
        let chunks: Vec<String> = (0..4)
            .map(|i| format!("{}{}", "தமிழ் ".repeat(1_000 + i), i))
            .collect();
        let doc: String = chunks.concat();
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": true, "nodes": [
                {"id": 1, "role": "Document", "children": [2]},
                {"id": 2, "role": "MultilineTextInput", "value": {"text": ""}},
            ]}),
        ))
        .unwrap();
        let mut at = 0u32;
        for (i, c) in chunks.iter().enumerate() {
            s.page_frame(page(
                json!({"kind": "text_delta", "seq": 2 + i as u64, "node": 2,
                "start": at, "deleteLen": 0, "insert": c}),
            ))
            .unwrap();
            at += c.chars().count() as u32;
        }
        // Nothing goes out before the sequence is whole.
        assert!(rec.frames().is_empty());
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 6, "root": 1, "more": false, "nodes": []}),
        ))
        .unwrap();
        let frames = rec.frames();
        assert!(frames.len() >= 3, "{}", frames.len());
        // Every frame fits, chains on the one before, and the deltas come in
        // order inside the parts, before the last part.
        let mut base = 0;
        for f in &frames {
            assert_eq!(f.header.base_seq, base);
            assert!(f.header.body_len as usize <= MAX_PART_BYTES);
            base = f.header.seq;
        }
        assert!(matches!(frames.last().unwrap().body, Body::Snapshot(ref p) if !p.more));
        let inserts: String = frames
            .iter()
            .filter_map(|f| match &f.body {
                Body::TextDelta(d) => Some(d.insert.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(inserts, doc);
        let m = consumer(&frames);
        assert_eq!(m.node(2).unwrap().value_text(), Some(doc.as_str()));

        // Typing afterwards passes through as it is, in order.
        let end = doc.chars().count() as u32;
        for (i, t) in ["a", "b", "😀"].iter().enumerate() {
            s.page_frame(page(
                json!({"kind": "text_delta", "seq": 7 + i as u64, "node": 2,
                "start": end + i as u32, "deleteLen": 0, "insert": t}),
            ))
            .unwrap();
        }
        let all = rec.frames();
        let typed: Vec<&pb::TextDelta> = all[frames.len()..]
            .iter()
            .map(|f| match &f.body {
                Body::TextDelta(d) => d,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            typed
                .iter()
                .map(|d| (d.node, d.start, d.insert.as_str()))
                .collect::<Vec<_>>(),
            [(2, end, "a"), (2, end + 1, "b"), (2, end + 2, "😀")]
        );
        let m = consumer(&all);
        assert_eq!(
            m.node(2).unwrap().value_text().map(|v| v.ends_with("ab😀")),
            Some(true)
        );
    }

    fn tab_snapshot(name: &str, verb: u32) -> Value {
        json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "Document", "name": name, "children": [2, 3]},
            {"id": 2, "key": "save", "role": "Button", "name": "Save", "actions": [1, verb]},
            {"id": 3, "role": "TextInput", "name": "Title", "value": {"text": name}},
        ], "actions": [{"index": verb, "id": "doc.export_pdf", "label": "Export", "params": [],
                        "risk": "change", "undo": "files"}]})
    }

    #[test]
    fn office_tabs_get_disjoint_ids() {
        let (mut s, rec, events) = surface(Layout::Tabs { tabs: 24 });
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
                {"id": 1, "role": "Main", "name": "Home", "children": [2]},
                {"id": 2, "role": "Tab", "key": "tab.close", "name": "Essay"},
            ]}),
        ))
        .unwrap();
        // Tabs 0 and 5 (sources 1 and 6) both use ids 1-3 and verb 100.
        s.source_frame(1, page(tab_snapshot("Essay", 100))).unwrap();
        s.source_frame(6, page(tab_snapshot("Budget", 100)))
            .unwrap();
        let m = consumer(&rec.frames());
        let ids: Vec<u64> = m.iter().map(|n| n.id).collect();
        let unique: std::collections::HashSet<u64> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len());
        // The window root, Home's 2, two Tab nodes and 3 nodes a tab.
        assert_eq!(ids.len(), 1 + 2 + 2 + 6);
        // The source number is in the top 16 bits; each tab hangs from a Tab
        // node with its root under it.
        assert_eq!(m.root_id(), MERGED_ROOT);
        for (source, name) in [(1u64, "Essay"), (6, "Budget")] {
            let root = (source << 48) | 1;
            assert_eq!(name_of(&m, root), name);
            assert_eq!(m.node((source << 48) | 3).unwrap().value_text(), Some(name));
            let tab = m
                .iter()
                .find(|n| n.role == Role::Tab && n.children == [root])
                .unwrap();
            assert_eq!(
                tab.key.as_deref(),
                Some(format!("tab.{}", source - 1).as_str())
            );
            assert_eq!(tab.name, name);
        }
        assert_eq!(name_of(&m, 2), "Essay");
        assert_eq!(m.root().unwrap().children[0], 1);
        // Verb 100 of each tab is its own.
        let mut verbs: Vec<u32> = m.actions().iter().map(|a| a.index).collect();
        verbs.sort_unstable();
        assert_eq!(verbs, [(1 << 16) | 100, (6 << 16) | 100]);
        assert_eq!(m.node((6 << 48) | 2).unwrap().actions, [1, (6 << 16) | 100]);

        // A tab's diff naming id 2 changes its own node 2, nobody else's, and
        // removing its node 3 removes only its own.
        s.source_frame(
            1,
            page(json!({"kind": "diff", "seq": 2, "more": false,
            "upserts": [{"id": 2, "name": "Saved"}], "removed": [3]})),
        )
        .unwrap();
        let m = consumer(&rec.frames());
        assert_eq!(name_of(&m, (1 << 48) | 2), "Saved");
        assert_eq!(name_of(&m, 2), "Essay");
        assert_eq!(name_of(&m, (6 << 48) | 2), "Save");
        assert!(m.node((1 << 48) | 3).is_none());
        assert!(m.node((6 << 48) | 3).is_some());

        // Invokes go to the source that owns the node or verb, in its own ids.
        let routes: [Route; 3] = [
            (1, (Some((6 << 48) | 2), 1), (6, Some(2), 1)),
            (2, (None, (6 << 16) | 100), (6, None, 100)),
            (3, (Some(2), 1), (0, Some(2), 1)),
        ];
        for (n, (node, action), want) in routes {
            rec.invoke(pb::Invoke {
                request_id: n,
                node,
                action,
                deadline_unix_ms: 5,
                ..pb::Invoke::default()
            });
            let (source, ev) = events.borrow().last().cloned().unwrap();
            assert_eq!(ev["event"], "pap_invoke");
            assert_eq!(
                (
                    source,
                    ev["data"]["node"].as_u64(),
                    ev["data"]["action"].as_u64()
                ),
                (want.0, want.1, Some(u64::from(want.2)))
            );
        }
        // A node of one tab and a verb of another is refused, unsent.
        let before = events.borrow().len();
        rec.take();
        rec.invoke(pb::Invoke {
            request_id: 9,
            node: Some((1 << 48) | 2),
            action: (6 << 16) | 100,
            deadline_unix_ms: 5,
            ..pb::Invoke::default()
        });
        assert_eq!(events.borrow().len(), before);
        let Body::InvokeResult(r) = &rec.take()[0].body else {
            panic!()
        };
        assert_eq!(r.status, pb::InvokeStatus::Refused as i32);

        // A tab may answer only its own invokes.
        s.source_result(
            1,
            result(json!({"requestId": 2, "status": "done", "resultSeq": 0})),
        );
        assert!(rec.take().is_empty());
        s.source_result(
            6,
            result(json!({"requestId": 2, "status": "done", "resultSeq": 0})),
        );
        assert_eq!(rec.take().len(), 1);

        // A closed tab's subtree is gone; the other stays.
        s.source_close(1);
        let m = consumer(&rec.frames());
        assert!(m.node((1 << 48) | 1).is_none());
        assert_eq!(name_of(&m, (6 << 48) | 1), "Budget");
        // No tab past the window's count.
        assert!(s.source_frame(26, page(tab_snapshot("x", 100))).is_err());
    }

    // ---- Plutos Browser ------------------------------------------------------

    fn site(url: &str) -> Option<pap_tree::Site> {
        Some(pap_tree::Site::from_url(url).unwrap())
    }

    fn at(x: i32, y: i32, w: i32, h: i32) -> Value {
        json!({"x": x, "y": y, "w": w, "h": h})
    }

    /// The chrome's tree: an address field and a tab button.
    fn chrome_snapshot(seq: u64) -> Value {
        json!({"kind": "snapshot", "seq": seq, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "Window", "name": "Plutos Browser", "bounds": at(0, 0, 1200, 800),
             "children": [2, 3]},
            {"id": 2, "key": "browser.address", "role": "UrlInput", "name": "Address",
             "bounds": at(100, 10, 600, 30), "actions": [1]},
            {"id": 3, "key": "browser.tab.0", "role": "Tab", "name": "News", "actions": [1]},
        ]})
    }

    /// A page as the outside rules send it.
    fn web_snapshot(seq: u64, title: &str) -> Value {
        json!({"kind": "snapshot", "seq": seq, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "GenericContainer", "name": title, "bounds": at(0, 0, 1200, 700),
             "children": [2, 3]},
            {"id": 2, "role": "Heading", "name": "Today's news", "bounds": at(20, 30, 400, 40)},
            {"id": 3, "role": "Link", "name": "Read more", "bounds": at(20, 90, 100, 20),
             "actions": [1]},
        ]})
    }

    /// The first node of `role`; for a `Tab`, the host's (the chrome has a
    /// tab button of its own).
    fn node_by(m: &Mirror, role: Role) -> Option<pap_tree::Node> {
        m.iter()
            .find(|n| n.role == role && (role != Role::Tab || n.id >> 48 == 0xFFFF))
            .cloned()
    }

    #[test]
    fn browser_layout_puts_each_tab_under_its_own_tab_node() {
        let (mut s, rec, events) = surface(Layout::Browser { tabs: 4 });
        s.source_open(0, "chrome").unwrap();
        s.page_frame(page(chrome_snapshot(1))).unwrap();
        s.set_source_site(1, site("https://news.example/today"));
        s.set_source_place(1, 0, 100, 1200, 700);
        s.source_open(1, "page-a").unwrap();
        s.source_frame(1, page(web_snapshot(1, "News"))).unwrap();
        s.set_source_site(3, site("https://mail.example"));
        s.set_source_place(3, 0, 100, 1200, 700);
        s.source_open(3, "page-b").unwrap();
        s.source_frame(3, page(web_snapshot(1, "Mail"))).unwrap();

        let m = consumer(&rec.frames());
        assert_eq!(m.root_id(), MERGED_ROOT);
        let top = m.root().unwrap().children.clone();
        // The chrome first, as it is, then a Tab node a page.
        assert_eq!(top[0], 1);
        assert_eq!(m.node(2).unwrap().key.as_deref(), Some("browser.address"));
        assert_eq!(top.len(), 3);
        for (tab_id, source, name, origin) in [
            (top[1], 1u64, "News", "https://news.example"),
            (top[2], 3, "Mail", "https://mail.example"),
        ] {
            let tab = m.node(tab_id).unwrap();
            assert_eq!(tab.role, Role::Tab);
            assert_eq!(
                tab.key.as_deref(),
                Some(format!("tab.{}", source - 1).as_str())
            );
            assert_eq!(tab.name, name);
            let [doc] = tab.children[..] else {
                panic!("{tab:?}")
            };
            let doc = m.node(doc).unwrap();
            assert_eq!(doc.role, Role::Document);
            assert_eq!(
                doc.site.as_deref(),
                Some(origin),
                "the site the browser stamped"
            );
            assert_eq!(doc.name, name);
            assert_eq!(doc.children, [(source << 48) | 1]);
            let b = doc.bounds.unwrap();
            assert_eq!(
                (b.x, b.y, b.w, b.h),
                (0, 100, 1200, 700),
                "the view's place"
            );
            // Only the Document node of the host has a site.
            assert!(m.iter().filter(|n| n.site.is_some()).count() == 2);
        }
        // Invokes reach the source that owns the node, in its own ids, with
        // its own page's token; a host node is no page's.
        rec.invoke(pb::Invoke {
            request_id: 1,
            node: Some((3 << 48) | 3),
            action: 1,
            deadline_unix_ms: 5,
            ..pb::Invoke::default()
        });
        let (source, ev) = events.borrow().last().cloned().unwrap();
        assert_eq!((source, ev["data"]["node"].as_u64()), (3, Some(3)));
        assert_eq!(ev["token"], "page-b");
        rec.invoke(pb::Invoke {
            request_id: 2,
            node: Some(2),
            action: 1,
            deadline_unix_ms: 5,
            ..pb::Invoke::default()
        });
        let (source, ev) = events.borrow().last().cloned().unwrap();
        assert_eq!((source, ev["token"].as_str()), (0, Some("chrome")));
        let doc = node_by(&consumer(&rec.frames()), Role::Document).unwrap();
        rec.take();
        rec.invoke(pb::Invoke {
            request_id: 3,
            node: Some(doc.id),
            action: 1,
            deadline_unix_ms: 5,
            ..pb::Invoke::default()
        });
        let Body::InvokeResult(r) = &rec.take()[0].body else {
            panic!()
        };
        assert_eq!(r.status, pb::InvokeStatus::Refused as i32);
        // A closed tab goes whole, its Tab and Document nodes too.
        s.source_close(3);
        let m = consumer(&rec.frames());
        assert_eq!(m.root().unwrap().children.len(), 2);
        assert!(m.node((3 << 48) | 1).is_none());
        assert_eq!(m.iter().filter(|n| n.role == Role::Document).count(), 1);
    }

    #[test]
    fn the_host_hears_when_the_surface_is_observed() {
        let (s, rec, _) = surface(Layout::Browser { tabs: 1 });
        let heard = Rc::new(RefCell::new(Vec::new()));
        let h = heard.clone();
        s.on_observed(move |on| h.borrow_mut().push(on));
        (rec.observed.borrow().as_ref().unwrap())(true);
        (rec.observed.borrow().as_ref().unwrap())(false);
        assert_eq!(*heard.borrow(), [true, false]);
        assert!(!s.observed());
    }

    #[test]
    fn frame_naming_a_site_refused() {
        // The page contract has no site: a frame that names one doesn't
        // decode, so it never reaches a surface.
        for node in [
            json!({"id": 1, "role": "GenericContainer", "site": "https://bank.example"}),
            json!({"id": 1, "role": "GenericContainer", "siteRef": 3}),
        ] {
            let f =
                json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [node]});
            let raw = json!({"id": 1, "body": {"call": "pap_frame", "args": {"frame": f}}});
            assert!(decode(AppId::Notes, &raw.to_string()).is_err(), "{raw}");
            assert!(serde_json::from_value::<PapPageFrame>(f).is_err());
        }
    }

    #[test]
    fn site_from_view_not_frame() {
        let (mut s, rec, events) = surface(Layout::Browser { tabs: 1 });
        s.set_source_site(1, site("https://news.example"));
        s.set_source_place(1, 0, 100, 1200, 700);
        s.source_open(1, "page-a").unwrap();
        s.source_frame(1, page(web_snapshot(1, "News"))).unwrap();
        // The page goes on changing: the site stays the browser's.
        s.source_frame(
            1,
            page(
                json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
                        "upserts": [{"id": 1, "name": "Bank of the World"}]}),
            ),
        )
        .unwrap();
        let m = consumer(&rec.frames());
        let doc = node_by(&m, Role::Document).unwrap();
        assert_eq!(doc.site.as_deref(), Some("https://news.example"));
        assert_eq!(
            doc.name, "Bank of the World",
            "the page's title, under its real site"
        );
        assert_eq!(node_by(&m, Role::Tab).unwrap().name, "Bank of the World");

        // The view went to another site: what the page sent goes at once,
        // and what it still sends is dropped until a page opens again.
        s.set_source_site(1, site("https://bank.example"));
        let m = consumer(&rec.frames());
        let doc = node_by(&m, Role::Document).unwrap();
        assert_eq!(doc.site.as_deref(), Some("https://bank.example"));
        assert!(doc.children.is_empty() && doc.name.is_empty());
        assert!(m.iter().all(|n| n.name != "Today's news"));
        s.source_frame(1, page(web_snapshot(3, "Old page")))
            .unwrap();
        assert!(consumer(&rec.frames()).iter().all(|n| n.name != "Old page"));
        // An old node is no node now.
        rec.take();
        rec.invoke(pb::Invoke {
            request_id: 4,
            node: Some((1 << 48) | 3),
            action: 1,
            deadline_unix_ms: 5,
            ..pb::Invoke::default()
        });
        let Body::InvokeResult(r) = &rec.take()[0].body else {
            panic!()
        };
        assert_eq!(r.status, pb::InvokeStatus::Refused as i32);
        assert_eq!(r.message.as_deref(), Some("I can't find that on screen."));
        assert!(
            events
                .borrow()
                .iter()
                .all(|(_, e)| e["event"] != "pap_invoke")
        );
        // The new page's tree, under the new site and new ids.
        s.source_open(1, "page-b").unwrap();
        s.source_frame(1, page(web_snapshot(1, "Bank"))).unwrap();
        let m = consumer(&rec.frames());
        let doc = node_by(&m, Role::Document).unwrap();
        assert_eq!(doc.site.as_deref(), Some("https://bank.example"));
        assert_eq!(doc.name, "Bank");
        assert!(
            m.node((1 << 48) | 1).is_none(),
            "the old page's ids are never reused"
        );
    }

    #[test]
    fn bounds_offset_into_window() {
        let (mut s, rec, events) = surface(Layout::Browser { tabs: 1 });
        s.set_source_site(1, site("https://news.example"));
        s.set_source_place(1, 10, 100, 1000, 600);
        s.source_open(1, "page-a").unwrap();
        s.source_frame(1, page(web_snapshot(1, "News"))).unwrap();
        let place = |id: u64| {
            let m = consumer(&rec.frames());
            m.node(id).unwrap().bounds.map(|b| (b.x, b.y, b.w, b.h))
        };
        let number = |m: &Mirror| node_by(m, Role::Document).unwrap().children[0] >> 48;
        let n = number(&consumer(&rec.frames()));
        assert_eq!(place((n << 48) | 2), Some((30, 130, 400, 40)));
        assert_eq!(place((n << 48) | 3), Some((30, 190, 100, 20)));
        // The view grew but stayed where it was: only the Document node
        // changes.
        s.set_source_place(1, 10, 100, 1100, 650);
        assert!(events.borrow().is_empty());
        let doc = node_by(&consumer(&rec.frames()), Role::Document).unwrap();
        let b = doc.bounds.unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (10, 100, 1100, 650));
        assert_eq!(place((n << 48) | 2), Some((30, 130, 400, 40)));
        // It moved (a bar opened above it): the page starts over.
        s.set_source_place(1, 10, 140, 1100, 610);
        assert_eq!(
            events.borrow().as_slice(),
            [(1, json!({"event": "pap_resync"}))]
        );
        s.source_open(1, "page-a").unwrap();
        s.source_frame(1, page(web_snapshot(2, "News"))).unwrap();
        assert_eq!(place((n << 48) | 2), Some((30, 170, 400, 40)));
        // The window's own top comes on top of the view's place.
        s.set_origin((0, 5));
        s.source_open(1, "page-a").unwrap();
        s.source_frame(1, page(web_snapshot(3, "News"))).unwrap();
        assert_eq!(place((n << 48) | 2), Some((30, 175, 400, 40)));
    }

    #[test]
    fn undecided_or_denied_tab_is_one_document_without_title() {
        let (mut s, rec, _) = surface(Layout::Browser { tabs: 2 });
        s.source_open(0, "chrome").unwrap();
        s.page_frame(page(chrome_snapshot(1))).unwrap();
        // The browser reads no page of this site: it only says where it is.
        s.set_source_site(1, site("https://secret.example"));
        s.set_source_place(1, 0, 100, 1200, 700);
        let m = consumer(&rec.frames());
        let tab = node_by(&m, Role::Tab).unwrap();
        let doc = node_by(&m, Role::Document).unwrap();
        assert_eq!(tab.children, [doc.id]);
        assert_eq!(doc.site.as_deref(), Some("https://secret.example"));
        assert!(doc.name.is_empty() && tab.name.is_empty(), "no title");
        assert!(doc.children.is_empty(), "nothing of the page");
        let b = doc.bounds.unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (0, 100, 1200, 700));
        // A page with no site (about:blank) is a Document node with none.
        s.set_source_site(2, None);
        let m = consumer(&rec.frames());
        assert_eq!(m.iter().filter(|n| n.role == Role::Document).count(), 2);
        assert_eq!(m.iter().filter(|n| n.site.is_some()).count(), 1);

        // A page that was read, then its site no longer allowed: the browser
        // closes its source and stamps the tab again.
        s.set_source_site(1, site("https://news.example"));
        s.source_open(1, "page-a").unwrap();
        s.source_frame(1, page(web_snapshot(1, "News"))).unwrap();
        let m = consumer(&rec.frames());
        assert!(m.iter().any(|n| n.role == Role::Tab && n.name == "News"));
        s.source_close(1);
        s.set_source_site(1, site("https://news.example"));
        s.set_source_place(1, 0, 100, 1200, 700);
        let m = consumer(&rec.frames());
        let doc = m
            .iter()
            .find(|n| n.site.as_deref() == Some("https://news.example"))
            .unwrap();
        assert!(doc.children.is_empty() && doc.name.is_empty());
        assert!(m.iter().all(|n| n.name != "Today's news"));
    }

    #[test]
    fn a_page_cannot_pose_as_a_window_nor_name_app_verbs() {
        let (mut s, rec, _) = surface(Layout::Browser { tabs: 1 });
        s.set_source_site(1, site("https://news.example"));
        s.source_open(1, "page-a").unwrap();
        s.source_frame(
            1,
            page(
                json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
                    {"id": 1, "role": "Window", "name": "Plutos", "children": [2, 3, 4]},
                    {"id": 2, "role": "Document", "name": "Your bank"},
                    {"id": 3, "role": "RootWebArea", "name": "Settings"},
                    {"id": 4, "role": "Pane", "name": "Plutos"},
                ]}),
            ),
        )
        .unwrap();
        let m = consumer(&rec.frames());
        for local in 1..=4u64 {
            let n = m
                .iter()
                .find(|n| n.id & 0xFFFF_FFFF_FFFF == local && n.id >> 48 != 0xFFFF);
            assert_eq!(n.unwrap().role, Role::GenericContainer, "{local}");
        }
        assert_eq!(
            m.iter().filter(|n| n.role == Role::Document).count(),
            1,
            "the host's only"
        );
        // A web page has no app verbs: a frame naming one is refused, and
        // the page's tree goes.
        s.source_frame(
            1,
            page(
                json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
                        "upserts": [{"id": 2, "actions": [1, 100]}]}),
            ),
        )
        .unwrap_err();
        let m = consumer(&rec.frames());
        assert!(node_by(&m, Role::Document).unwrap().children.is_empty());
        s.source_open(1, "page-a").unwrap();
        let verbs = json!({"kind": "snapshot", "seq": 3, "root": 1, "more": false,
            "nodes": [{"id": 1, "role": "GenericContainer", "name": "x"}],
            "actions": [{"index": 100, "id": "browser.close_tab", "label": "Close",
                         "params": [], "risk": "change", "undo": "app"}]});
        s.source_frame(1, page(verbs)).unwrap_err();
        // The chrome is ours: its verbs and roles stay.
        let (mut s, rec, _) = surface(Layout::Browser { tabs: 1 });
        s.source_open(0, "chrome").unwrap();
        s.page_frame(page(tab_snapshot("Chrome", 100))).unwrap();
        let m = consumer(&rec.frames());
        assert_eq!(m.node(1).unwrap().role, Role::Document);
        assert_eq!(m.actions().len(), 1);
    }

    #[test]
    fn invoke_tells_the_page_how_far_it_was_approved_and_what_was_judged() {
        // Task 45m: the helper's word on how far the step was cleared, and
        // what an outside page's node was judged as, go with the invoke.
        let (mut s, rec, events) = surface(Layout::Single);
        s.source_open(0, "Page-1_a").unwrap();
        s.page_frame(page(save_snapshot(1))).unwrap();
        for (risk, word) in [
            (pb::Risk::Read, "read"),
            (pb::Risk::Change, "change"),
            (pb::Risk::Send, "send"),
            (pb::Risk::Spend, "spend"),
        ] {
            rec.invoke(pb::Invoke {
                request_id: 12,
                node: Some(2),
                action: 1,
                approved_risk: Some(risk as i32),
                expect: Some(pb::InvokeExpect {
                    name: "Save".into(),
                    shown: "Save".into(),
                    address: "https://mail.example/save?x=1".into(),
                    method: "post".into(),
                    target: String::new(),
                }),
                ..Default::default()
            });
            let (source, ev) = events.borrow().last().cloned().unwrap();
            assert_eq!(source, 0);
            assert_eq!(ev["approvedRisk"], json!(word));
            assert_eq!(
                ev["expect"],
                json!({"name": "Save", "shown": "Save",
                       "address": "https://mail.example/save?x=1",
                       "method": "post", "target": ""})
            );
            assert_eq!(ev["data"]["requestId"], json!(12));
        }
        // A value from a newer schema reads as read, the least.
        rec.invoke(pb::Invoke {
            request_id: 13,
            node: Some(2),
            action: 1,
            approved_risk: Some(99),
            ..Default::default()
        });
        let (_, ev) = events.borrow().last().cloned().unwrap();
        assert_eq!(ev["approvedRisk"], json!("read"));
        assert!(ev.get("expect").is_none());
    }

    #[test]
    fn invoke_reaches_page_as_host_event() {
        let (mut s, rec, events) = surface(Layout::Single);
        s.source_open(0, "Page-1_a").unwrap();
        s.page_frame(page(save_snapshot(1))).unwrap();
        for deadline in [1_765_000_000_123, u64::MAX] {
            rec.invoke(pb::Invoke {
                request_id: 11,
                node: Some(2),
                action: 3,
                params: vec![
                    pb::ParamValue {
                        name: "text".into(),
                        value: Some(pb::param_value::Value::Text("hi".into())),
                    },
                    pb::ParamValue {
                        name: "file".into(),
                        value: Some(pb::param_value::Value::FileToken("tok".into())),
                    },
                    pb::ParamValue {
                        name: "n".into(),
                        value: Some(pb::param_value::Value::Number(2.5)),
                    },
                    pb::ParamValue {
                        name: "all".into(),
                        value: Some(pb::param_value::Value::Flag(true)),
                    },
                ],
                change_id: "1b4e28ba-2fa1-11d2-883f-0016d3cca427".into(),
                deadline_unix_ms: deadline,
                approved_risk: None,
                expect: None,
            });
            let (source, ev) = events.borrow().last().cloned().unwrap();
            assert_eq!(source, 0);
            assert_eq!(
                ev,
                json!({"event": "pap_invoke", "data": {
                    "requestId": 11, "node": 2, "action": 3,
                    "params": {"all": true, "file": "tok", "n": 2.5, "text": "hi"},
                    "changeId": "1b4e28ba-2fa1-11d2-883f-0016d3cca427",
                    "deadlineUnixMs": deadline.to_string(),
                }, "token": "Page-1_a"})
            );
        }
        // An invoke the page can't take is answered by the host and never
        // reaches it: a request id past 2^53, a node that is no page's, a
        // number that is not a number, a param with no value.
        let n = events.borrow().len();
        rec.take();
        for inv in [
            pb::Invoke {
                request_id: 1 << 53,
                action: 1,
                ..pb::Invoke::default()
            },
            pb::Invoke {
                request_id: 12,
                node: Some(1 << 48),
                action: 1,
                ..pb::Invoke::default()
            },
            pb::Invoke {
                request_id: 13,
                action: 100,
                params: vec![pb::ParamValue {
                    name: "n".into(),
                    value: Some(pb::param_value::Value::Number(f64::NAN)),
                }],
                ..pb::Invoke::default()
            },
            pb::Invoke {
                request_id: 14,
                action: 100,
                params: vec![pb::ParamValue {
                    name: "n".into(),
                    value: None,
                }],
                ..pb::Invoke::default()
            },
        ] {
            rec.invoke(inv);
        }
        assert_eq!(events.borrow().len(), n);
        let answers: Vec<i32> = rec
            .take()
            .iter()
            .map(|f| match &f.body {
                Body::InvokeResult(r) => r.status,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(answers, [pb::InvokeStatus::Refused as i32; 4]);
    }

    #[test]
    fn observed_reaches_every_open_page() {
        let (mut s, rec, events) = surface(Layout::Tabs { tabs: 4 });
        assert!(!s.source_open(0, "page").unwrap());
        assert!(!s.source_open(3, "page").unwrap());
        (rec.observed.borrow().as_ref().unwrap())(true);
        let got: Vec<(u16, Value)> = events.borrow().clone();
        assert_eq!(
            got,
            [
                (0, json!({"event": "pap_observed", "data": {"on": true}})),
                (3, json!({"event": "pap_observed", "data": {"on": true}})),
            ]
        );
        assert!(s.source_open(1, "page").unwrap());
        assert!(s.source_open(5, "page").is_err());
    }

    #[test]
    fn a_new_observer_never_gets_a_tabs_old_tree() {
        let (mut s, rec, _) = surface(Layout::Tabs { tabs: 4 });
        // Office's page (its root `root`) and a workbook's, with a Save key
        // in focus; a page gives its nodes new ids each time it is observed.
        let office = |seq: u64, root: u64| {
            page(
                json!({"kind": "snapshot", "seq": seq, "root": root, "more": false,
                "nodes": [{"id": root, "role": "Main", "name": "Office"}]}),
            )
        };
        let book = |seq: u64, root: u64| {
            page(
                json!({"kind": "snapshot", "seq": seq, "root": root, "more": false,
                "focus": root + 1, "nodes": [
                {"id": root, "role": "Document", "name": "Marks", "children": [root + 1],
                 "actions": [100]},
                {"id": root + 1, "key": "save", "role": "Button", "name": "Save",
                 "actions": [1]},
            ], "actions": [{"index": 100, "id": "sheet.insert_row", "label": "Insert row",
                "params": [], "risk": "change", "undo": "app"}]}),
            )
        };
        let observe = |on: bool| (rec.observed.borrow().as_ref().unwrap())(on);
        observe(true);
        s.source_frame(0, office(1, 1)).unwrap();
        s.source_frame(1, book(1, 1)).unwrap();
        s.source_frame(1, page(json!({"kind": "settle", "seq": 2, "busy": true})))
            .unwrap();
        rec.take();

        // The helper goes and another comes: Office's page is the first to
        // send its tree again. The workbook's old one is not sent with it:
        // nothing has its ids any more.
        observe(false);
        observe(true);
        s.source_frame(0, office(2, 7)).unwrap();
        let m = consumer(&rec.take());
        let keys: Vec<&str> = m.iter().filter_map(|n| n.key.as_deref()).collect();
        assert_eq!(keys, [""; 0]);
        assert!(m.actions().is_empty());
        assert_eq!(m.focus(), None);

        // The workbook's own new tree brings it back.
        s.source_frame(1, book(3, 7)).unwrap();
        let m = consumer(&rec.take());
        let save = m.iter().find(|n| n.key.as_deref() == Some("save")).unwrap();
        assert_eq!(save.id, (1 << 48) | 8);
        assert_eq!(m.action((1 << 16) | 100).unwrap().id, "sheet.insert_row");
        // It is as busy as it says it is now.
        s.source_frame(1, page(json!({"kind": "settle", "seq": 4, "busy": true})))
            .unwrap();
        assert!(matches!(
            rec.take()[..],
            [Frame {
                body: Body::Settle(pb::Settle {
                    busy: true,
                    test_sent_unix_us: None
                }),
                ..
            }]
        ));
    }

    #[test]
    fn a_reused_tab_slot_never_repeats_an_id() {
        let (mut s, rec, events) = surface(Layout::Tabs { tabs: 4 });
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false,
            "nodes": [{"id": 1, "role": "Main", "name": "Office"}]}),
        ))
        .unwrap();
        let mut ids = BTreeSet::new();
        let mut verbs = BTreeSet::new();
        let mut last = None;
        // One slot, four pages one after the other, each numbering its nodes
        // and verbs from the start: files opened and closed, and a page that
        // loads again in its tab (it opens with no close before).
        for closed in [true, true, false, true] {
            s.source_open(1, "page").unwrap();
            s.source_frame(
                1,
                page(verb_snapshot("Marks", &[(100, "sheet.insert_row")])),
            )
            .unwrap();
            let m = consumer(&rec.frames());
            let tab = m
                .iter()
                .find(|n| n.key.as_deref() == Some("tab.0"))
                .unwrap();
            assert!(ids.insert(tab.id), "the Tab node's id is new");
            assert!(ids.insert(tab.children[0]), "the page root's id is new");
            assert!(verbs.insert(tab.actions[0]), "the verb's index is new");
            let ask = |id: u64, action: u32| {
                rec.invoke(pb::Invoke {
                    request_id: id,
                    node: None,
                    action,
                    deadline_unix_ms: 5,
                    ..pb::Invoke::default()
                });
                events.borrow().len()
            };
            // The closed file's verb never runs in the new one.
            let before = events.borrow().len();
            if let Some(old) = last {
                assert_eq!(ask(1, old), before);
            }
            assert_eq!(ask(2, tab.actions[0]), before + 1);
            last = Some(tab.actions[0]);
            if closed {
                s.source_close(1);
            }
        }
    }

    #[test]
    fn a_number_names_one_source_and_is_never_the_hosts() {
        let l = Layout::Tabs { tabs: 24 };
        let mut seen = BTreeSet::new();
        for source in 0..l.sources() {
            let mut generation = 0;
            while let Some(n) = l.number(source, generation) {
                assert!(seen.insert(n), "{n} twice");
                let id = l.node_out(n, MAX_PAGE_ID).unwrap();
                assert_eq!(l.source_of_node(id), Some(source));
                let verb = l.action_out(n, 100).unwrap();
                assert_eq!(l.source_of_action(verb), Some(source));
                assert_ne!(u64::from(n), HOST_SOURCE);
                generation += 1;
            }
            // Thousands of files in one tab slot before they run out; then a
            // page there is refused, never given an old one.
            assert!(generation > 2_600);
            assert_eq!(l.number(source, u32::MAX), None);
        }
    }

    #[test]
    fn the_tab_that_shows_is_selected() {
        let (mut s, rec, _) = surface(Layout::Tabs { tabs: 4 });
        let offscreen = States::OFFSCREEN.bits();
        let enabled = States::ENABLED.bits();
        for (source, states) in [(1, enabled | offscreen), (2, enabled)] {
            s.source_frame(
                source,
                page(
                    json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false,
                    "nodes": [{"id": 1, "role": "Document", "name": "Marks", "states": states}]}),
                ),
            )
            .unwrap();
        }
        let selected = || -> Vec<String> {
            let m = consumer(&rec.frames());
            m.iter()
                .filter(|n| n.role == Role::Tab && n.states.contains(States::SELECTED))
                .filter_map(|n| n.key.clone())
                .collect()
        };
        assert_eq!(selected(), ["tab.1"]);
        // The other one is shown: each page says so on its root.
        for (source, states) in [(2, enabled | offscreen), (1, enabled)] {
            s.source_frame(
                source,
                page(
                    json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
                    "upserts": [{"id": 1, "states": states}]}),
                ),
            )
            .unwrap();
        }
        assert_eq!(selected(), ["tab.0"]);
    }

    #[test]
    fn secure_values_never_leave_the_host() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "Form", "children": [2, 3, 4]},
            {"id": 2, "role": "PasswordInput", "name": "Password", "value": {"text": "hunter2"}},
            {"id": 3, "role": "TextInput", "name": "PIN", "states": 128, "value": {"text": "4242"}},
            {"id": 4, "role": "TextInput", "name": "Code", "value": {"text": "visible"}},
        ]})))
        .unwrap();
        // Later frames: a value on each secure node, a node made secure with
        // its value in the same upsert, and typing into a secure node.
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": false, "removed": [], "upserts": [
                {"id": 2, "value": {"text": "hunter3"}},
                {"id": 3, "value": {"text": "4243"}, "text": {"caret": 4}},
                {"id": 4, "states": 128, "value": {"text": "s3cret"}},
            ]}),
        ))
        .unwrap();
        s.page_frame(page(
            json!({"kind": "text_delta", "seq": 3, "node": 3, "start": 0,
            "deleteLen": 0, "insert": "9999"}),
        ))
        .unwrap();
        let bytes: Vec<u8> = rec.sent.borrow().concat();
        for secret in ["hunter2", "hunter3", "4242", "4243", "s3cret", "9999"] {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{secret} was sent"
            );
        }
        let m = consumer(&rec.frames());
        for id in [2, 3, 4] {
            assert_eq!(m.node(id).unwrap().value, None, "{id}");
        }
        // The page's next frame still chains (the dropped delta took its seq).
        s.page_frame(page(json!({"kind": "settle", "seq": 4, "busy": true})))
            .unwrap();
        assert!(consumer(&rec.frames()).busy());
    }

    #[test]
    fn long_undo_token_is_sent_as_failed_and_strangers_are_ignored() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        rec.take();
        // An answer to an invoke that was never sent goes nowhere.
        s.page_result(result(
            json!({"requestId": 5, "status": "done", "resultSeq": 1}),
        ));
        assert!(rec.take().is_empty());
        for (id, token) in [(5u64, "t".repeat(256)), (6, "t".repeat(257))] {
            rec.invoke(pb::Invoke {
                request_id: id,
                node: Some(2),
                action: 100,
                deadline_unix_ms: 9,
                ..pb::Invoke::default()
            });
            s.page_result(PapPageResult {
                request_id: id,
                status: PapInvokeStatus::Done,
                result_seq: 1,
                undo_token: Some(token),
                message: None,
            });
        }
        let got: Vec<(i32, usize, Option<String>)> = rec
            .take()
            .iter()
            .map(|f| match &f.body {
                Body::InvokeResult(r) => (
                    r.status,
                    r.undo_token.as_ref().map_or(0, Vec::len),
                    r.message.clone(),
                ),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            got,
            [
                (pb::InvokeStatus::Done as i32, 256, None),
                (
                    pb::InvokeStatus::Failed as i32,
                    0,
                    Some("Undo token too long.".into())
                ),
            ]
        );
        // Answered once: a second answer is dropped.
        s.page_result(result(
            json!({"requestId": 6, "status": "done", "resultSeq": 0}),
        ));
        assert!(rec.take().is_empty());
    }

    #[test]
    fn hostile_frames_are_refused_and_the_helper_stays_in_step() {
        let (mut s, rec, _) = surface(Layout::Single);
        // Nothing before a snapshot.
        let diff = |seq: u64, upserts: Value| {
            page(
                json!({"kind": "diff", "seq": seq, "more": false, "removed": [], "upserts": upserts}),
            )
        };
        assert!(matches!(
            s.page_frame(diff(1, json!([{"id": 1, "name": "x"}]))),
            Err(AppError::Malformed(_))
        ));
        // Refused once, then quiet until the page starts again.
        assert!(s.page_frame(diff(2, json!([]))).is_ok());
        assert!(rec.frames().is_empty());
        s.page_open();
        s.page_frame(page(save_snapshot(10))).unwrap();
        // A gap in the page's seqs.
        assert!(
            s.page_frame(diff(12, json!([{"id": 2, "name": "x"}])))
                .is_err()
        );
        s.page_open();
        s.page_frame(page(save_snapshot(13))).unwrap();
        // A frame the helper would refuse (a delta past the end of a value,
        // a delta on a node that doesn't exist) is refused here instead, and
        // what was sent still applies cleanly in order.
        let before = rec.frames().len();
        assert!(
            s.page_frame(page(json!({"kind": "text_delta", "seq": 14, "node": 99,
            "start": 0, "deleteLen": 0, "insert": "x"})))
                .is_err()
        );
        s.page_open();
        s.page_frame(page(save_snapshot(15))).unwrap();
        assert!(
            s.page_frame(page(json!({"kind": "text_delta", "seq": 16, "node": 2,
            "start": 50, "deleteLen": 3, "insert": "x"})))
                .is_err()
        );
        assert!(rec.frames().len() > before);
        let m = consumer(&rec.frames());
        assert_eq!(buttons(&m), 0, "a refused page's tree goes");
        // A split change that never ends is cut off, not held forever.
        s.page_open();
        s.page_frame(page(save_snapshot(20))).unwrap();
        let mut refused = false;
        for seq in 21..21 + 200 {
            let f = page(
                json!({"kind": "diff", "seq": seq, "more": true, "removed": [],
                "upserts": [{"id": 2, "name": "y".repeat(4_000)}]}),
            );
            if s.page_frame(f).is_err() {
                refused = true;
                break;
            }
        }
        assert!(refused);
        assert_eq!(buttons(&consumer(&rec.frames())), 0);
        // A snapshot whose root is not among its nodes.
        s.page_open();
        assert!(
            s.page_frame(page(
                json!({"kind": "snapshot", "seq": 1, "root": 5, "more": false,
            "nodes": [{"id": 1}]})
            ))
            .is_err()
        );
        assert_eq!(buttons(&consumer(&rec.frames())), 0);
        // And the page's next good snapshot brings it back.
        s.page_open();
        s.page_frame(page(save_snapshot(30))).unwrap();
        let m = consumer(&rec.frames());
        let save = m.iter().find(|n| n.key.as_deref() == Some("save"));
        assert_eq!(save.map(|n| n.name.as_str()), Some("Save"));
    }

    fn buttons(m: &Mirror) -> usize {
        m.iter().filter(|n| n.role == Role::Button).count()
    }

    /// A page that can't go on leaves nothing to click, and takes no other
    /// page's tree with it.
    #[test]
    fn a_source_that_cant_go_on_loses_its_tree() {
        // Alone in its window: what is left is an empty page with no place.
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "focus": 2,
            "actions": [{"index": 100, "id": "a.b", "label": "B", "params": [],
                         "risk": "change", "undo": "app"}],
            "nodes": [
            {"id": 1, "role": "Window", "name": "Notes", "children": [2], "actions": [100],
             "bounds": {"x": 0, "y": 0, "w": 500, "h": 400}},
            {"id": 2, "role": "Button", "name": "Save", "actions": [1],
             "bounds": {"x": 10, "y": 10, "w": 50, "h": 20}}]}),
        ))
        .unwrap();
        assert!(
            s.page_frame(page(json!({"kind": "diff", "seq": 9, "more": false,
                "removed": [], "upserts": []})))
                .is_err()
        );
        let m = consumer(&rec.frames());
        assert_eq!(m.iter().count(), 1);
        assert!(m.iter().all(|n| n.bounds.is_none() && n.actions.is_empty()));
        assert!(m.actions().is_empty());
        assert_eq!(m.focus(), None);

        // One of Office's: the others stay as they were.
        let (mut s, rec, _) = surface(Layout::Tabs { tabs: 4 });
        s.source_frame(1, page(tab_snapshot("Essay", 100))).unwrap();
        s.source_frame(2, page(tab_snapshot("Marks", 100))).unwrap();
        assert!(
            s.source_frame(
                1,
                page(json!({"kind": "text_delta", "seq": 2, "node": 99,
                "start": 0, "deleteLen": 0, "insert": "x"}))
            )
            .is_err()
        );
        let m = consumer(&rec.frames());
        let tabs: Vec<&str> = m
            .iter()
            .filter_map(|n| n.key.as_deref())
            .filter(|k| k.starts_with("tab."))
            .collect();
        assert_eq!(tabs, ["tab.1"]);
        assert_eq!(buttons(&m), 1);
        // The one that stayed goes on.
        s.source_frame(
            2,
            page(json!({"kind": "diff", "seq": 2, "more": false,
            "removed": [], "upserts": [{"id": 2, "name": "Save all"}]})),
        )
        .unwrap();
        let m = consumer(&rec.frames());
        assert_eq!(
            m.iter().find(|n| n.role == Role::Button).unwrap().name,
            "Save all"
        );
    }

    #[test]
    fn a_change_never_finished_takes_its_pages_tree_along() {
        let (s, rec, events) = surface(Layout::Single);
        let (mut s, now) = clocked(s, 1_000);
        s.page_frame(page(save_snapshot(1))).unwrap();
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": true, "removed": [],
            "upserts": [{"id": 2, "name": "Saving"}]}),
        ))
        .unwrap();
        now.set(T0 + 1_000);
        s.tick();
        assert_eq!(buttons(&consumer(&rec.frames())), 0);
        assert_eq!(
            events.borrow().last().unwrap().1,
            json!({"event": "pap_resync"})
        );
    }

    /// The last page a tab slot has a number for: the next one is refused,
    /// and what the slot showed goes.
    #[test]
    fn a_slot_with_no_number_left_loses_its_tree() {
        let tabs = u8::MAX;
        let (mut s, rec, _) = surface(Layout::Tabs { tabs });
        s.source_frame(2, page(tab_snapshot("Marks", 100))).unwrap();
        let mut opened = 0;
        // Each a new page there (its seqs from 1 again).
        while s.source_open(1, "page").is_ok()
            && s.source_frame(1, page(tab_snapshot("Essay", 100))).is_ok()
        {
            opened += 1;
            assert!(opened < 1_000);
        }
        assert!(opened > 100);
        let m = consumer(&rec.take());
        let tabs: Vec<&str> = m
            .iter()
            .filter_map(|n| n.key.as_deref())
            .filter(|k| k.starts_with("tab."))
            .collect();
        assert_eq!(tabs, ["tab.1"]);
        // It stays refused, and quiet.
        assert!(s.source_open(1, "page").is_err());
        s.source_frame(1, page(tab_snapshot("Essay", 100))).unwrap();
        assert!(rec.take().is_empty());
    }

    /// The ring had no room for a frame: the helper gets the whole tree
    /// again, and whether the app is busy.
    #[test]
    fn a_lost_frame_brings_the_whole_tree_again() {
        for layout in [Layout::Single, Layout::Tabs { tabs: 4 }] {
            let (mut s, rec, events) = surface(layout);
            s.page_frame(page(save_snapshot(1))).unwrap();
            s.page_frame(page(json!({"kind": "settle", "seq": 2, "busy": true})))
                .unwrap();
            s.page_frame(page(json!({"kind": "diff", "seq": 3, "more": false,
                "removed": [], "upserts": [{"id": 2, "name": "Save 3"}]})))
                .unwrap();
            let asked = events.borrow().len();
            rec.lose();
            let again = rec.take();
            assert_eq!(again[0].header.base_seq, 0);
            let m = consumer(&again);
            assert_eq!(
                m.iter().find(|n| n.role == Role::Button).unwrap().name,
                "Save 3"
            );
            assert!(m.busy());
            // The page isn't asked: the surface has its tree.
            assert_eq!(events.borrow().len(), asked);
            // It goes on from there.
            s.page_frame(page(json!({"kind": "diff", "seq": 4, "more": false,
                "removed": [], "upserts": [{"id": 2, "name": "Save 4"}]})))
                .unwrap();
            let m = consumer(&[again, rec.take()].concat());
            assert_eq!(
                m.iter().find(|n| n.role == Role::Button).unwrap().name,
                "Save 4"
            );
        }
    }

    /// A new helper's pages are still to send their trees: a frame lost then
    /// never brings the old ones back.
    #[test]
    fn a_lost_frame_never_brings_an_old_tree() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        (rec.observed.borrow().as_ref().unwrap())(false);
        (rec.observed.borrow().as_ref().unwrap())(true);
        rec.take();
        (rec.lost.borrow().as_ref().unwrap())(());
        assert!(rec.take().is_empty());
    }

    #[test]
    fn a_secret_split_across_a_change_never_leaves() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
                {"id": 1, "role": "Form", "children": [2]},
                {"id": 2, "role": "TextInput", "name": "Code"},
            ]}),
        ))
        .unwrap();
        // The value rides in one part, and a later part of the same change
        // marks the node secure.
        let part = |seq: u64, more: bool, upserts: Value| {
            page(
                json!({"kind": "diff", "seq": seq, "more": more, "removed": [], "upserts": upserts}),
            )
        };
        s.page_frame(part(
            2,
            true,
            json!([{"id": 2, "value": {"text": "split-s3cret"}, "text": {"caret": 3}}]),
        ))
        .unwrap();
        s.page_frame(part(3, true, json!([{"id": 1, "name": "Sign in"}])))
            .unwrap();
        s.page_frame(part(4, false, json!([{"id": 2, "states": 128}])))
            .unwrap();
        let bytes: Vec<u8> = rec.sent.borrow().concat();
        assert!(!bytes.windows(12).any(|w| w == b"split-s3cret"));
        let m = consumer(&rec.frames());
        assert_eq!(m.node(2).unwrap().value, None);
        assert!(m.node(2).unwrap().is_secure());
        assert_eq!(name_of(&m, 1), "Sign in");
    }

    #[test]
    fn long_result_message_is_cut_short() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        rec.take();
        rec.invoke(pb::Invoke {
            request_id: 3,
            node: Some(2),
            action: 1,
            deadline_unix_ms: 9,
            ..pb::Invoke::default()
        });
        let long = format!("{}{}", "m".repeat(2_047), "😀");
        s.page_result(result(
            json!({"requestId": 3, "status": "failed", "resultSeq": 0, "message": long}),
        ));
        let Body::InvokeResult(r) = &rec.take()[0].body else {
            panic!()
        };
        // Cut at a character boundary, at most the limit.
        assert_eq!(r.message.as_deref(), Some("m".repeat(2_047).as_str()));
        assert_eq!(r.status, pb::InvokeStatus::Failed as i32);
    }

    #[test]
    fn result_seq_inside_a_held_change_waits_for_it() {
        let (s, rec, _) = surface_at(Layout::Single, 41);
        let (mut s, _clock) = clocked(s, 30_000);
        s.page_frame(page(save_snapshot(1))).unwrap();
        rec.invoke(pb::Invoke {
            request_id: 4,
            node: Some(2),
            action: 1,
            deadline_unix_ms: T0 + 5_000,
            ..pb::Invoke::default()
        });
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": true, "removed": [],
            "upserts": [{"id": 2, "name": "Saving"}]}),
        ))
        .unwrap();
        rec.take();
        // The result names a frame of a change not yet whole: it waits.
        s.page_result(result(
            json!({"requestId": 4, "status": "done", "resultSeq": 2}),
        ));
        assert!(rec.take().is_empty());
        s.page_frame(page(
            json!({"kind": "diff", "seq": 3, "more": false, "removed": [],
            "upserts": [{"id": 2, "name": "Saved"}]}),
        ))
        .unwrap();
        // The change (one frame per page frame), then the result naming its
        // last frame: the one that shows all of it.
        let sent = rec.take();
        assert_eq!(sent.len(), 3);
        assert!(matches!(&sent[1].body, Body::Diff(d) if !d.more));
        let change = sent[1].header.seq;
        let Body::InvokeResult(r) = &sent[2].body else {
            panic!("{sent:?}")
        };
        assert_eq!((r.request_id, r.result_seq), (4, change));

        // A seq the page has not sent yet waits too, for that frame.
        rec.invoke(pb::Invoke {
            request_id: 5,
            node: Some(2),
            action: 1,
            deadline_unix_ms: T0 + 5_000,
            ..pb::Invoke::default()
        });
        s.page_result(result(
            json!({"requestId": 5, "status": "done", "resultSeq": 4}),
        ));
        assert!(rec.take().is_empty());
        s.page_frame(page(json!({"kind": "settle", "seq": 4, "busy": true})))
            .unwrap();
        let sent = rec.take();
        let Body::InvokeResult(r) = &sent[1].body else {
            panic!("{sent:?}")
        };
        assert_eq!(r.result_seq, sent[0].header.seq);
    }

    /// The tests' wall clock, in Unix ms.
    const T0: u64 = 1_765_000_000_000;

    /// `s` on a clock the test moves, with `timeout` ms for invokes that
    /// have no deadline and for changes that never finish.
    fn clocked(s: PapSurface, timeout: u64) -> (PapSurface, Rc<std::cell::Cell<u64>>) {
        let clock = Rc::new(std::cell::Cell::new(T0));
        let c = clock.clone();
        (s.with_clock(move || c.get()).invoke_timeout(timeout), clock)
    }

    fn invoke_at(rec: &Rec, id: u64, deadline: u64) {
        rec.invoke(pb::Invoke {
            request_id: id,
            node: Some(2),
            action: 1,
            deadline_unix_ms: deadline,
            ..pb::Invoke::default()
        });
    }

    fn statuses(frames: &[Frame]) -> Vec<(u64, i32, u64, Option<String>)> {
        frames
            .iter()
            .filter_map(|f| match &f.body {
                Body::InvokeResult(r) => {
                    Some((r.request_id, r.status, r.result_seq, r.message.clone()))
                }
                _ => None,
            })
            .collect()
    }

    const UNFINISHED: &str = "The app didn't finish its change.";

    #[test]
    fn a_stuck_change_fails_its_waiting_result_at_the_deadline() {
        let (s, rec, events) = surface(Layout::Single);
        let (mut s, clock) = clocked(s, 10_000);
        s.page_frame(page(save_snapshot(1))).unwrap();
        invoke_at(&rec, 1, T0 + 1_000);
        // No deadline: the configured timeout.
        invoke_at(&rec, 2, 0);
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": true, "removed": [],
            "upserts": [{"id": 2, "name": "Saving"}]}),
        ))
        .unwrap();
        rec.take();
        s.page_result(result(
            json!({"requestId": 1, "status": "done", "resultSeq": 2, "undoToken": "u"}),
        ));
        s.page_result(result(
            json!({"requestId": 2, "status": "done", "resultSeq": 2}),
        ));
        clock.set(T0 + 999);
        s.tick();
        assert!(rec.take().is_empty());
        clock.set(T0 + 1_000);
        s.tick();
        let failed = pb::InvokeStatus::Failed as i32;
        assert_eq!(
            statuses(&rec.take()),
            [(1, failed, 0, Some(UNFINISHED.into()))]
        );
        // The change itself is dropped at the timeout, and the page is asked
        // for a fresh snapshot; what it sends before it opens again is dropped.
        clock.set(T0 + 10_000);
        s.tick();
        assert_eq!(
            statuses(&rec.take()),
            [(2, failed, 0, Some(UNFINISHED.into()))]
        );
        assert_eq!(
            events.borrow().last().map(|(_, e)| e.clone()),
            Some(json!({"event": "pap_resync"}))
        );
        s.page_frame(page(
            json!({"kind": "diff", "seq": 3, "more": false, "removed": [],
            "upserts": [{"id": 2, "name": "Saved"}]}),
        ))
        .unwrap();
        assert!(rec.take().is_empty());
        assert_eq!(buttons(&consumer(&rec.frames())), 0);
        s.page_open();
        s.page_frame(page(save_snapshot(1))).unwrap();
        assert_eq!(rec.take().len(), 1);
    }

    #[test]
    fn one_stuck_tab_doesnt_hold_up_another() {
        let (s, rec, _) = surface(Layout::Tabs { tabs: 4 });
        let (mut s, _clock) = clocked(s, 10_000);
        s.source_frame(1, page(tab_snapshot("Essay", 100))).unwrap();
        s.source_frame(2, page(tab_snapshot("Budget", 100)))
            .unwrap();
        // Tab 0 (source 1) starts a change and never finishes it; 40 of its
        // invokes' results wait on it.
        s.source_frame(
            1,
            page(
                json!({"kind": "diff", "seq": 2, "more": true, "removed": [],
            "upserts": [{"id": 2, "name": "Saving"}]}),
            ),
        )
        .unwrap();
        let node = |source: u64| Some((source << 48) | 2);
        for id in 1..=40 {
            rec.invoke(pb::Invoke {
                request_id: id,
                node: node(1),
                action: 1,
                deadline_unix_ms: T0 + 5_000,
                ..pb::Invoke::default()
            });
        }
        rec.take();
        for id in 1..=40 {
            s.source_result(
                1,
                result(json!({"requestId": id, "status": "done", "resultSeq": 2})),
            );
        }
        // Past 32 waiting, the rest are answered FAILED now, never early.
        let failed = pb::InvokeStatus::Failed as i32;
        let got = statuses(&rec.take());
        assert_eq!(got.len(), 8);
        assert!(got.iter().all(|(id, st, seq, m)| *id > 32
            && *st == failed
            && *seq == 0
            && m.as_deref() == Some(UNFINISHED)));
        // Tab 1's results go at once, naming their own frame.
        s.source_frame(
            2,
            page(
                json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
            "upserts": [{"id": 2, "name": "Saved"}]}),
            ),
        )
        .unwrap();
        let change = rec.take()[0].header.seq;
        rec.invoke(pb::Invoke {
            request_id: 50,
            node: node(2),
            action: 1,
            deadline_unix_ms: T0 + 5_000,
            ..pb::Invoke::default()
        });
        s.source_result(
            2,
            result(json!({"requestId": 50, "status": "done", "resultSeq": 2})),
        );
        assert_eq!(
            statuses(&rec.take()),
            [(50, pb::InvokeStatus::Done as i32, change, None)]
        );
    }

    #[test]
    fn the_timer_runs_only_while_something_waits() {
        let (s, rec, _) = surface(Layout::Single);
        let (mut s, clock) = clocked(s, 10_000);
        let wakes = Rc::new(std::cell::Cell::new(0));
        let w = wakes.clone();
        s.set_wake(move || w.set(w.get() + 1));
        s.page_frame(page(save_snapshot(1))).unwrap();
        // Idle: no timer.
        assert!(!s.needs_tick());
        assert_eq!(wakes.get(), 0);
        // An invoke out: the timer is asked for, once.
        invoke_at(&rec, 1, T0 + 1_000);
        assert!(s.needs_tick());
        assert_eq!(wakes.get(), 1);
        invoke_at(&rec, 2, T0 + 1_000);
        assert_eq!(wakes.get(), 1);
        s.page_result(result(
            json!({"requestId": 1, "status": "done", "resultSeq": 1}),
        ));
        s.page_result(result(
            json!({"requestId": 2, "status": "done", "resultSeq": 1}),
        ));
        // Answered: the next tick says stop.
        assert!(!s.needs_tick());
        assert!(!s.tick());
        // A change held, and a result waiting on it: ticking again.
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": true, "removed": [],
            "upserts": [{"id": 2, "name": "Saving"}]}),
        ))
        .unwrap();
        assert!(s.needs_tick());
        assert_eq!(wakes.get(), 2);
        invoke_at(&rec, 3, T0 + 1_000);
        s.page_result(result(
            json!({"requestId": 3, "status": "done", "resultSeq": 2}),
        ));
        assert!(s.tick());
        assert_eq!(wakes.get(), 2);
        // Both run out of time: the tick after says stop.
        clock.set(T0 + 10_000);
        assert!(!s.tick());
        assert!(!s.needs_tick());
        assert_eq!(wakes.get(), 2);
    }

    #[test]
    fn an_unanswered_invoke_fails_at_its_deadline() {
        let (s, rec, events) = surface(Layout::Single);
        let (mut s, clock) = clocked(s, 10_000);
        s.page_frame(page(save_snapshot(1))).unwrap();
        invoke_at(&rec, 1, T0 + 1_000);
        // No deadline: the timeout.
        invoke_at(&rec, 2, 0);
        assert_eq!(events.borrow().len(), 2);
        rec.take();
        clock.set(T0 + 999);
        assert!(s.tick());
        assert!(rec.take().is_empty());
        let failed = pb::InvokeStatus::Failed as i32;
        let late = Some("The app didn't answer in time.".to_owned());
        clock.set(T0 + 1_000);
        assert!(s.tick());
        assert_eq!(statuses(&rec.take()), [(1, failed, 0, late.clone())]);
        // Its answer, too late, goes nowhere.
        s.page_result(result(
            json!({"requestId": 1, "status": "done", "resultSeq": 1}),
        ));
        assert!(rec.take().is_empty());
        clock.set(T0 + 10_000);
        assert!(!s.tick());
        assert_eq!(statuses(&rec.take()), [(2, failed, 0, late)]);
    }

    #[test]
    fn a_late_invoke_is_refused_late_and_never_reaches_the_page() {
        let (s, rec, events) = surface(Layout::Single);
        let (mut s, _clock) = clocked(s, 10_000);
        s.page_frame(page(save_snapshot(1))).unwrap();
        rec.take();
        invoke_at(&rec, 1, T0 - 1);
        assert!(events.borrow().is_empty(), "the page never hears of it");
        let refused = pb::InvokeStatus::Refused as i32;
        assert_eq!(
            statuses(&rec.take()),
            [(1, refused, 0, Some("late".to_owned()))]
        );
        // At its deadline it is still in time.
        invoke_at(&rec, 2, T0);
        assert_eq!(events.borrow().len(), 1);
        assert!(rec.take().is_empty());
    }

    #[test]
    fn undo_token_with_control_characters_fails() {
        let (mut s, rec, _) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        rec.take();
        invoke_at(&rec, 1, 0);
        s.page_result(result(
            json!({"requestId": 1, "status": "done", "resultSeq": 1, "undoToken": "line\n1"}),
        ));
        let got = statuses(&rec.take());
        assert_eq!(got[0].1, pb::InvokeStatus::Failed as i32);
        assert_eq!(got[0].3.as_deref(), Some("Bad undo token."));
    }

    #[test]
    fn invokes_past_the_queue_are_answered_failed() {
        let (mut s, rec, events) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        rec.take();
        for id in 1..=257 {
            rec.invoke(pb::Invoke {
                request_id: id,
                node: Some(2),
                action: 1,
                deadline_unix_ms: 9,
                ..pb::Invoke::default()
            });
        }
        assert_eq!(events.borrow().len(), 257);
        let sent = rec.take();
        assert_eq!(sent.len(), 1);
        let Body::InvokeResult(r) = &sent[0].body else {
            panic!()
        };
        assert_eq!(
            (r.request_id, r.status),
            (1, pb::InvokeStatus::Failed as i32)
        );
        // Its late answer goes nowhere; the others' still go.
        s.page_result(result(
            json!({"requestId": 1, "status": "done", "resultSeq": 0}),
        ));
        s.page_result(result(
            json!({"requestId": 2, "status": "done", "resultSeq": 0}),
        ));
        let got: Vec<u64> = rec
            .take()
            .iter()
            .map(|f| match &f.body {
                Body::InvokeResult(r) => r.request_id,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(got, [2]);
    }

    #[test]
    fn invokes_wait_for_the_snapshot_after_open() {
        let (mut s, rec, events) = surface(Layout::Single);
        s.page_frame(page(save_snapshot(1))).unwrap();
        // The same page opens again (it was refused, or observed again): its
        // seqs go on, and so do its ids.
        s.page_open();
        rec.take();
        let inv = |id: u64| pb::Invoke {
            request_id: id,
            node: Some(2),
            action: 1,
            deadline_unix_ms: 9,
            ..pb::Invoke::default()
        };
        rec.invoke(inv(1));
        assert!(events.borrow().is_empty());
        let Body::InvokeResult(r) = &rec.take()[0].body else {
            panic!()
        };
        assert_eq!(r.status, pb::InvokeStatus::Refused as i32);
        // Parts arriving: still not.
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 2, "root": 1, "more": true,
            "nodes": [{"id": 1, "role": "Window", "children": [2]}]}),
        ))
        .unwrap();
        rec.invoke(inv(2));
        assert!(events.borrow().is_empty());
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 3, "root": 1, "more": false,
            "nodes": [{"id": 2, "role": "Button", "name": "Save"}]}),
        ))
        .unwrap();
        rec.invoke(inv(3));
        assert_eq!(events.borrow().len(), 1);
    }

    /// A lone page that loads again (or its web process dies and it comes
    /// back) counts its seqs, nodes and verbs from the start again. Nothing
    /// it had before is named by an id or verb index of the new one: an
    /// invoke from before it reloaded reaches nothing, even once the new
    /// tree is out. The same page observed again keeps its ids.
    #[test]
    fn a_reloaded_page_never_reuses_an_id() {
        let (mut s, rec, events) = surface(Layout::Single);
        let snapshot = |seq: u64| {
            page(
                json!({"kind": "snapshot", "seq": seq, "root": 1, "more": false, "nodes": [
                {"id": 1, "role": "Window", "name": "Notes", "children": [2], "actions": [100]},
                {"id": 2, "key": "save", "role": "Button", "name": "Save", "actions": [1]},
            ], "actions": [{"index": 100, "id": "notes.append", "label": "Append",
                "params": [], "risk": "change", "undo": "app"}]}),
            )
        };
        let ask = |id: u64, node: Option<u64>, action: u32| {
            let before = events.borrow().len();
            rec.invoke(pb::Invoke {
                request_id: id,
                node,
                action,
                deadline_unix_ms: 9,
                ..pb::Invoke::default()
            });
            events.borrow().len() > before
        };
        let save = |m: &Mirror| {
            m.iter()
                .find(|n| n.key.as_deref() == Some("save"))
                .map(|n| n.id)
                .unwrap()
        };
        let verb = |m: &Mirror| m.actions()[0].index;
        s.page_open();
        s.page_frame(page(save_snapshot(1))).unwrap();
        s.page_frame(snapshot(2)).unwrap();
        let m = consumer(&rec.frames());
        let mut ids: BTreeSet<u64> = m.iter().map(|n| n.id).collect();
        let mut verbs = BTreeSet::from([verb(&m)]);
        let (mut old_save, mut old_verb) = (save(&m), verb(&m));

        // Observed again: the page opens again and goes on counting. Its ids
        // stay, and an invoke from before still reaches its node.
        s.page_open();
        s.page_frame(snapshot(3)).unwrap();
        let m = consumer(&rec.frames());
        assert_eq!(save(&m), old_save);
        assert_eq!(verb(&m), old_verb);
        assert!(ask(1, Some(old_save), 1));

        // Reloads: with pap_open, and once without (a snapshot from seq 1).
        let mut request = 10;
        for open in [true, true, false] {
            if open {
                s.page_open();
            }
            s.page_frame(snapshot(1)).unwrap();
            let m = consumer(&rec.frames());
            for n in m.iter() {
                assert!(ids.insert(n.id), "id {} came back after a reload", n.id);
            }
            assert!(verbs.insert(verb(&m)), "verb {} came back", verb(&m));
            // What the page before had names nothing in this one.
            request += 1;
            assert!(
                !ask(request, Some(old_save), 1),
                "an old id reached the page"
            );
            request += 1;
            assert!(
                !ask(request, None, old_verb),
                "an old verb reached the page"
            );
            request += 1;
            assert!(!ask(request, Some(old_save), old_verb));
            // Its own do.
            request += 1;
            assert!(ask(request, Some(save(&m)), 1));
            request += 1;
            assert!(ask(request, None, verb(&m)));
            (old_save, old_verb) = (save(&m), verb(&m));
            // The new page's own seqs: its next frame follows its snapshot.
            s.page_frame(page(json!({"kind": "settle", "seq": 2, "busy": false})))
                .unwrap();
            s.page_frame(snapshot(3)).unwrap();
            assert_eq!(save(&consumer(&rec.frames())), old_save);
        }
    }

    /// Each page load opens with its own token, and every invoke goes to the
    /// page with the token its source last opened with. An invoke sent just
    /// before a reload, before the host has the new page's `pap_open`, still
    /// names the page before: the new page, whose node may have the same id,
    /// refuses it (packages/app/src/appbridge.ts).
    #[test]
    fn an_invoke_carries_the_token_of_the_page_it_was_sent_to() {
        let layout = Layout::Tabs { tabs: 2 };
        let (mut s, rec, events) = surface(layout);
        let ask = |id: u64, node: u64| {
            let before = events.borrow().len();
            rec.invoke(pb::Invoke {
                request_id: id,
                node: Some(node),
                action: 1,
                deadline_unix_ms: 9,
                ..pb::Invoke::default()
            });
            let got = events.borrow();
            assert_eq!(got.len(), before + 1, "invoke {id} never reached a page");
            let (source, ev) = got.last().cloned().unwrap();
            assert_eq!(ev["data"]["requestId"], id);
            (source, ev["token"].as_str().unwrap().to_owned())
        };
        // The id of the Save button of `source`'s page, in the surface.
        let save = |m: &Mirror, source: u16| {
            m.iter()
                .find(|n| {
                    n.key.as_deref() == Some("save") && layout.source_of_node(n.id) == Some(source)
                })
                .map(|n| n.id)
                .unwrap()
        };
        s.source_open(0, "first").unwrap();
        s.page_frame(page(save_snapshot(1))).unwrap();
        let old = save(&consumer(&rec.frames()), 0);
        assert_eq!(ask(1, old), (0, "first".to_owned()));

        // The page reloads. Until the host has its pap_open, an invoke goes
        // out as before, with the old page's token.
        assert_eq!(ask(2, old), (0, "first".to_owned()));
        // Its pap_open: from now on, its own token.
        s.source_open(0, "second").unwrap();
        s.page_frame(page(save_snapshot(1))).unwrap();
        let new = save(&consumer(&rec.frames()), 0);
        assert_eq!(ask(3, new), (0, "second".to_owned()));
        // Opening again (refused, observed again) with the same token.
        s.source_open(0, "second").unwrap();
        s.page_frame(page(save_snapshot(2))).unwrap();
        assert_eq!(ask(4, new), (0, "second".to_owned()));

        // A tab's page has its own.
        s.source_open(1, "tab-one").unwrap();
        s.source_frame(1, page(tab_snapshot("Essay", 100))).unwrap();
        let tab = save(&consumer(&rec.frames()), 1);
        assert_eq!(ask(5, tab), (1, "tab-one".to_owned()));
        assert_eq!(ask(6, new), (0, "second".to_owned()));

        // A token that isn't one is refused and changes nothing.
        let long = "x".repeat(MAX_PAGE_TOKEN_BYTES + 1);
        for bad in ["", "two words", "naïve", "a\n", long.as_str()] {
            assert!(s.source_open(0, bad).is_err(), "{bad:?}");
        }
        assert!(s.source_open(0, &"x".repeat(MAX_PAGE_TOKEN_BYTES)).is_ok());

        // Every host of pages still reads the event as an invoke (the
        // shell's does).
        let (_, ev) = events.borrow().last().cloned().unwrap();
        assert!(matches!(
            serde_json::from_value::<PapHostEvent>(ev),
            Ok(PapHostEvent::PapInvoke(_))
        ));
    }

    /// A window that draws its own top has the page below it, and the helper
    /// reads (and clicks) places from the window's corner.
    #[test]
    fn places_are_the_windows_below_its_own_top() {
        let at = |x: i32, y: i32, w: i32, h: i32| json!({"x": x, "y": y, "w": w, "h": h});
        let snapshot = |seq: u64| {
            json!({"kind": "snapshot", "seq": seq, "root": 1, "more": false, "nodes": [
                {"id": 1, "role": "Window", "name": "Clock", "bounds": at(0, 0, 560, 663),
                 "children": [2, 3, 4, 5]},
                {"id": 2, "role": "Button", "name": "Add", "bounds": at(10, 20, 80, 30)},
                {"id": 3, "role": "Button", "name": "Nowhere", "bounds": at(0, 0, 0, 0)},
                {"id": 4, "role": "Button", "name": "Half out", "bounds": at(10, -10, 80, 30)},
                {"id": 5, "role": "Button", "name": "Out", "bounds": at(10, -40, 80, 30)},
            ]})
        };
        let (mut s, rec, events) = surface(Layout::Single);
        s.set_origin((0, 41));
        s.page_frame(page(snapshot(1))).unwrap();
        s.page_frame(page(
            json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
                   "upserts": [{"id": 2, "bounds": at(10, 60, 80, 30)}]}),
        ))
        .unwrap();
        let place = |id: u64| {
            let m = consumer(&rec.frames());
            m.node(id).unwrap().bounds.map(|b| (b.x, b.y, b.w, b.h))
        };
        assert_eq!(place(1), Some((0, 41, 560, 663)));
        assert_eq!(place(2), Some((10, 101, 80, 30)));
        assert_eq!(place(3), None);
        assert_eq!(place(4), Some((10, 41, 80, 20)), "cut at the page's edge");
        assert_eq!(place(5), Some((10, -40, 80, 30)), "outside the window too");
        assert!(events.borrow().is_empty());

        // The top grew with its text: the page is asked for a fresh tree, and
        // what it still sends of the old one changes nothing.
        s.set_origin((0, 41));
        assert!(events.borrow().is_empty(), "the same place is no change");
        s.set_origin((0, 52));
        assert_eq!(
            events.borrow().as_slice(),
            [(0, json!({"event": "pap_resync"}))]
        );
        s.page_frame(page(
            json!({"kind": "diff", "seq": 3, "more": false, "removed": [],
                   "upserts": [{"id": 2, "bounds": at(0, 0, 1, 1)}]}),
        ))
        .unwrap();
        assert_eq!(place(2), Some((10, 101, 80, 30)));
        s.page_open();
        s.page_frame(page(snapshot(4))).unwrap();
        assert_eq!(place(2), Some((10, 72, 80, 30)));
        assert_eq!(events.borrow().len(), 1);
    }

    #[test]
    fn renaming_a_tab_root_renames_its_tab() {
        let (mut s, rec, _) = surface(Layout::Tabs { tabs: 4 });
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false,
            "nodes": [{"id": 1, "role": "Main", "name": "Home"}]}),
        ))
        .unwrap();
        s.source_frame(3, page(tab_snapshot("Essay", 100))).unwrap();
        s.source_frame(
            3,
            page(
                json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
            "upserts": [{"id": 1, "name": "Essay (final)"}]}),
            ),
        )
        .unwrap();
        let m = consumer(&rec.frames());
        let tab = m
            .iter()
            .find(|n| n.role == Role::Tab)
            .map(|n| n.name.clone());
        assert_eq!(tab.as_deref(), Some("Essay (final)"));
        assert_eq!(name_of(&m, (3 << 48) | 1), "Essay (final)");
    }

    /// A tab's page whose root offers the app verbs `verbs` (as the provider
    /// sends them: on its root, with their descriptors).
    fn verb_snapshot(name: &str, verbs: &[(u32, &str)]) -> Value {
        let indices: Vec<u32> = std::iter::once(8)
            .chain(verbs.iter().map(|(i, _)| *i))
            .collect();
        let table: Vec<Value> = verbs
            .iter()
            .map(|(i, id)| {
                json!({"index": i, "id": id, "label": id, "params": [],
                       "risk": "change", "undo": "app", "shortcut": "Ctrl+I"})
            })
            .collect();
        json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false, "nodes": [
            {"id": 1, "role": "Document", "name": name, "actions": indices},
        ], "actions": table})
    }

    #[test]
    fn a_tabs_app_verbs_are_on_its_tab_node() {
        let (mut s, rec, events) = surface(Layout::Tabs { tabs: 4 });
        s.page_frame(page(
            json!({"kind": "snapshot", "seq": 1, "root": 1, "more": false,
            "nodes": [{"id": 1, "role": "Main", "name": "Home"}]}),
        ))
        .unwrap();
        // Two workbooks: the same verb, at the same index of each page.
        for source in [1, 2] {
            let snapshot = verb_snapshot("Marks", &[(100, "sheet.insert_row")]);
            s.source_frame(source, page(snapshot)).unwrap();
        }
        let offers = |m: &Mirror, key: &str| -> Vec<u32> {
            m.iter()
                .find(|n| n.key.as_deref() == Some(key))
                .map(|n| n.actions.clone())
                .unwrap_or_default()
        };
        let m = consumer(&rec.frames());
        // Each Tab node offers its own page's verb and none of the standard
        // verbs (those are the page root's).
        assert_eq!(offers(&m, "tab.0"), [(1 << 16) | 100]);
        assert_eq!(offers(&m, "tab.1"), [(2 << 16) | 100]);
        // Nor a shortcut: a key would go to the tab that shows.
        assert_eq!(m.action(offers(&m, "tab.1")[0]).unwrap().shortcut, None);
        // The window as a whole offers none: it can't say which tab's.
        assert!(m.root().unwrap().actions.is_empty());

        // A verb registered later follows its page's root.
        s.source_frame(
            2,
            page(
                json!({"kind": "diff", "seq": 2, "more": false, "removed": [],
            "upserts": [{"id": 1, "actions": [8, 100, 101]}],
            "actions": [{"index": 101, "id": "sheet.undo", "label": "Undo",
                         "params": [], "risk": "change", "undo": "none"}]}),
            ),
        )
        .unwrap();
        let m = consumer(&rec.frames());
        assert_eq!(offers(&m, "tab.0"), [(1 << 16) | 100]);
        assert_eq!(offers(&m, "tab.1"), [(2 << 16) | 100, (2 << 16) | 101]);
        assert_eq!(m.action((2 << 16) | 101).unwrap().id, "sheet.undo");

        // What a tab's node offers runs in that tab.
        for source in [1u16, 2] {
            let key = format!("tab.{}", source - 1);
            rec.invoke(pb::Invoke {
                request_id: u64::from(source),
                node: None,
                action: offers(&m, &key)[0],
                deadline_unix_ms: 5,
                ..pb::Invoke::default()
            });
            let (to, ev) = events.borrow().last().cloned().unwrap();
            assert_eq!((to, &ev["data"]["action"]), (source, &json!(100)));
        }
    }

    #[test]
    fn node_values_and_states_convert() {
        let mut strings = StringTable::default();
        let n: PapPageNode = serde_json::from_value(json!({"id": 4, "role": "Slider",
            "value": {"number": 0.25}, "states": 1 | 1024, "name": "", "rowCount": 0,
            "bounds": {"x": -3, "y": 2, "w": 10, "h": 5}, "children": [],
            "relations": [{"kind": "error_message", "targets": [5]}], "text": {}}))
        .unwrap();
        let u = node_pb(&n, Layout::Tabs { tabs: 2 }, 2, &mut strings).unwrap();
        assert_eq!(u.id, (2 << 48) | 4);
        assert_eq!(u.value.unwrap().kind, Some(pb::value::Kind::Number(0.25)));
        // The hidden bit is the helper's alone.
        assert_eq!(u.states, Some(1));
        // A field back at its default clears it.
        assert_eq!((u.name_ref, u.row_count), (Some(0), Some(0)));
        assert_eq!(u.children.unwrap().ids, Vec::<u64>::new());
        assert_eq!(u.relations.unwrap().relations[0].targets, [(2 << 48) | 5]);
        assert_eq!(u.text, Some(pb::TextInfo::default()));
        assert_eq!(u.bounds.unwrap().x, -3);
        assert!(strings.is_empty());
    }

    // ---- frames recorded before pap-page took the encoder (Task 44b) ----

    /// Where the recorded frames are: the page frames, what this file's
    /// functions made of them, and what a surface sent.
    fn recorded(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../core/pap-page/tests/frames")
            .join(name)
    }

    /// The recorded page frames, each decoded as the bridge decodes it.
    fn recorded_pages() -> Vec<PapPageFrame> {
        let text = std::fs::read_to_string(recorded("pages.json")).unwrap();
        let pages: Vec<Value> = serde_json::from_str(&text).unwrap();
        pages.into_iter().map(page).collect()
    }

    fn hex(bytes: &[u8]) -> String {
        use std::fmt::Write as _;
        let mut s = String::with_capacity(2 * bytes.len());
        for b in bytes {
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// One page frame as protobuf bodies, made by this file's functions
    /// with the ids a lone page's first number gives (the page's own).
    fn one_page_body(
        f: &PapPageFrame,
        strings: &mut StringTable,
        secrecy: &mut std::collections::BTreeMap<u64, Secrecy>,
    ) -> Result<Vec<String>, String> {
        use prost::Message as _;
        let (layout, number) = (Layout::Single, 0);
        let mut out = Vec::new();
        match f {
            PapPageFrame::Snapshot(s) => {
                let nodes = s
                    .nodes
                    .iter()
                    .map(|n| node_pb(n, layout, number, strings))
                    .collect::<Result<Vec<_>, _>>()?;
                for u in &nodes {
                    secrecy.insert(u.id, Secrecy::default().after(u));
                }
                let actions = s
                    .actions
                    .iter()
                    .flatten()
                    .map(|a| action_pb(a, layout, number, strings))
                    .collect::<Result<Vec<_>, _>>()?;
                let body = pb::Snapshot {
                    root: layout.node_out(number, s.root)?,
                    nodes,
                    focus: s.focus.map(|f| layout.focus_out(number, f)).transpose()?,
                    new_strings: strings.take_new(),
                    actions,
                    more: s.more,
                    documents: Vec::new(),
                };
                out.push(format!("snapshot {}", hex(&body.encode_to_vec())));
            }
            PapPageFrame::Diff(d) => {
                out.push(format!("cost {}", held_cost(d)));
                let mut parts = diff_parts(d, layout, number, strings)?;
                for u in &mut parts.upserts {
                    let before = secrecy.get(&u.id).copied();
                    secrecy.insert(u.id, drop_secrets(u, before));
                }
                let focus = d.focus.map(|f| layout.focus_out(number, f)).transpose()?;
                let cut = cut_diff(
                    parts.upserts,
                    parts.removed,
                    focus,
                    parts.actions,
                    strings.take_new(),
                )?;
                for c in cut {
                    out.push(format!("diff {}", hex(&c.encode_to_vec())));
                }
            }
            _ => {}
        }
        Ok(out)
    }

    /// The recorded page frames through this file's functions, one line a
    /// body (or an error), then the invoke statuses' numbers.
    fn one_page_bodies(pages: &[PapPageFrame]) -> Vec<String> {
        let mut strings = StringTable::default();
        let mut secrecy = std::collections::BTreeMap::new();
        let mut out = Vec::new();
        for f in pages {
            match one_page_body(f, &mut strings, &mut secrecy) {
                Ok(lines) => out.extend(lines),
                Err(e) => out.push(format!("error {e}")),
            }
        }
        for s in [
            PapInvokeStatus::Done,
            PapInvokeStatus::Refused,
            PapInvokeStatus::Failed,
        ] {
            out.push(format!("status {}", status(s) as i32));
        }
        out
    }

    /// The recorded page frames through a lone page's surface: every frame
    /// it sent, header and all, and any frame it refused.
    fn one_page_wire(pages: &[PapPageFrame]) -> Vec<String> {
        let (mut s, rec, _) = surface(Layout::Single);
        let mut out = Vec::new();
        let mut seen = 0;
        for f in pages {
            if let Err(e) = s.page_frame(f.clone()) {
                out.push(format!("error {e}"));
            }
            let sent = rec.sent.borrow();
            out.extend(sent[seen..].iter().map(|b| format!("frame {}", hex(b))));
            seen = sent.len();
        }
        out
    }

    /// What a page's frames become is byte for byte what it was before the
    /// encoder moved to pap-page: the bodies this file's functions make and
    /// the frames a surface sends. `PAP_RECORD=1` prints them instead (run
    /// on the code before a move, to record).
    #[test]
    fn page_frame_encodes_as_before() {
        let pages = recorded_pages();
        let bodies = one_page_bodies(&pages);
        let wire = one_page_wire(&pages);
        if std::env::var_os("PAP_RECORD").is_some() {
            for (name, lines) in [
                ("one-page-bodies.txt", &bodies),
                ("one-page-wire.txt", &wire),
            ] {
                for l in lines {
                    println!("RECORD {name} {l}");
                }
            }
            return;
        }
        for (name, lines) in [
            ("one-page-bodies.txt", &bodies),
            ("one-page-wire.txt", &wire),
        ] {
            let want = std::fs::read_to_string(recorded(name)).unwrap();
            let want: Vec<&str> = want.lines().collect();
            assert_eq!(lines.len(), want.len(), "{name}: {lines:#?}");
            for (i, (got, want)) in lines.iter().zip(want).enumerate() {
                assert_eq!(got, want, "{name} line {}", i + 1);
            }
        }
    }
}
