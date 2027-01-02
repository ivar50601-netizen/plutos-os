//! Named actions (Task 17): agentd's `PapInvoke` done by the app that owns
//! the node, and input only as the risk rules allow when it can't be.
//!
//! - A node from a native source: the verb goes to that source as a
//!   `pb::Invoke` with a wall-clock deadline (`now + timeout_ms`), and the
//!   helper waits `timeout_ms` for the answer. `wait_for` is the helper's
//!   own to check; it is never sent to the app. A request id is used once
//!   and never sent again, with a fresh deadline or otherwise.
//! - A node the AT-SPI bridge read: the app's own accessibility action,
//!   through the helper's own gates (`bridge_act`, Task 41); when it has
//!   none, or turned it down, straight to the fallback.
//! - The fallback:
//!   - send, delete and spend never fall back: the student finishes them;
//!   - after an invoke that wasn't answered, a change answers that it may
//!     or may not have happened: it is never done again by input;
//!   - otherwise (read, or a press on a bridge node) the verb's shortcut if
//!     it has one, else a press at the node's centre through `perform`,
//!     unless the student has used the mouse or keyboard since the action
//!     began (then it pauses).
//! - Nothing is ever done in a see-only part or a Settings window but
//!   scrolling, and no input of the text loop lands in either
//!   ([`input_refusal`], which `perform` asks for every click and keystroke
//!   that carries a tree seq). Today's screenshot loop sends no seq and
//!   uses Settings as it always has.
//! - What was judged is what is done. `pap_seq` names the tree agentd
//!   judged (and the student said yes to): the node must be in it, its name
//!   must be the same now (a window's title aside), the verb must be on it
//!   then and now (an app verb through [`Desktop::live_verb`]: the same
//!   source, the same verb at that index), and the risk now must be no
//!   higher than `risk`, what agentd judged. Otherwise nothing is sent or
//!   pressed ([`CHANGED`]); a tree the helper no longer keeps is `Gone`.
//! - No input starts later than [`INVOKE_INPUT_BY`] after the request came,
//!   well inside agentd's wait, so nothing is pressed after agentd gave up.
//! - `wait_for` (Task 28) is read first: one the helper can't watch is
//!   refused before anything is sent or pressed. Once the action is done
//!   (by the app, or by input in its place) the answer waits until the
//!   condition holds, for at most `timeout_ms` and never past
//!   [`INVOKE_INPUT_BY`] after the request came; agentd's next read shows
//!   what came of it.
//!
//! The risk is the higher of the app's and Plutos's own reading of the
//! verb's words (`node_risk`, the same function agentd judged with, on
//! the same words): an app can't make a send look like a save. A fallback
//! goes by the higher of that and what agentd judged.
//!
//! A node of a browser's document (Task 44c, `browser`) takes the standard
//! verbs only; its name and description must be what was judged, and the
//! invoke carries what was judged (`expect`, read off the node as agentd
//! saw it), which the page checks again as the action starts. The
//! compositor never sees it, so the helper's own gate comes first
//! (`browser::document_gate`): the lock, the browser's and the site's
//! `act`, the rate, and the page read again (its site, the tab shown).

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pap_schema::pb;
use pap_tree::{Action, Mirror, Node, ParamSpec, Risk, Role, States, node_risk};
use pikko_agent::computer::bench::Fallback;
use pikko_agent::computer::helper::INPUT_CUT_SHORT;
pub use pikko_agent::computer::pap::{APP_REFUSED, CANT_CHECK_TOP, CHANGED};
use pikko_agent::computer::pap::{
    INVOKE_INPUT_BY, PapFiles, PapFilesQuery, PapInvoke, PapInvokeOutcome,
};
use pikko_agent::computer::rules::{
    CANT_DO_THAT, SETTINGS_APP, only_scrolls, path_to, standard_verb, window_app,
};
pub use pikko_agent::computer::rules::{
    NO_ACT_SITE_WORDS, NO_ACT_WORDS, SEE_ONLY_WORDS, SETTINGS_WORDS, UNPROVEN_WORDS,
};
use pikko_agent::computer::{HelperError, Point};
use serde_json::Value;

use super::bridge::label;
use super::bridge_act::{self, BridgeBus, BridgeJob};
use super::browser::{DocPlace, document_gate, judged, site_only};
use super::desktop::{Desktop, NodeOrigin, SourceRef};
use super::ids::{FIRST_ID_HIGH, FIRST_ID_LOW, MAX_ID, boot_random};
use super::sources::{ACT, DocInfo, InvokeError, Refusal, SharedSources, Sources, window_sources};
use super::wait::{NoWatch, WaitLimits, WaitWatch, prepare, wait};
use crate::pikko::windows::CompWindow;
use pap_page::browser::{InvokeExpect, SEND_STOPPED};

/// What a change that wasn't answered in time says.
pub const TIMED_OUT: &str = "It didn't answer in time; it may or may not have happened.";
/// What a send, delete or spend that wasn't answered in time says.
pub const LATE_HAND_OVER: &str = "It didn't answer in time, so it may or may not have happened. \
     Please check, and finish it yourself if it's still needed.";
/// What a send, delete or spend on a node the bridge read says.
pub const BRIDGE_HAND_OVER: &str =
    "This needs you: this app can't do it for me, and I never send, delete or pay by clicking.";
pub(super) const PASSWORD: &str = "This needs you: This is a password box.";
const NOT_FOUND: &str = "I can't find that on screen.";
const MORE_THAN_ONE: &str = "More than one window can do that, so I didn't guess which.";
pub(super) const BAD_PARAMS: &str = "The action's details aren't written correctly.";
pub(super) const BUSY: &str = "The app is busy, so I didn't do it.";
pub(super) const NOT_ALLOWED: &str = "I'm not allowed to do things in that app.";
const LOCKED: &str = "The screen is locked, so I didn't do it.";
const TOO_LONG: &str = "That's too much to send to the app at once.";
const APP_FAILED: &str = "The app couldn't do it.";

/// What `invoke` needs from the live helper (a recording stand-in in the
/// tests).
#[async_trait]
pub trait InvokeEnv: Send + Sync {
    /// Wall-clock milliseconds since 1970: the invoke's deadline is this
    /// plus its timeout.
    fn now_unix_ms(&self) -> u64;
    /// The student used the mouse or keyboard since `t`.
    async fn user_active_since(&self, t: Instant) -> Result<bool, HelperError>;
    /// Presses node `id` (a desktop id) at its centre, through `perform`
    /// (which refuses a see-only part, a Settings window and Plutos's own
    /// surfaces), with `seq` the tree that was judged, and only while the
    /// node is still called `name` (else [`CHANGED`], nothing pressed).
    async fn press_node(&self, id: u64, seq: u64, name: &str) -> Result<(), HelperError>;
    /// Presses `combo` for `src`'s window, through `perform`. False, with
    /// nothing pressed, when that window doesn't have the keyboard.
    async fn shortcut(&self, src: &SourceRef, combo: &str) -> Result<bool, HelperError>;
    /// The accessibility bus, for actions on bridge nodes (Task 41). None
    /// (a stand-in without one): a bridge node falls back as before.
    fn bridge(&self) -> Option<&dyn BridgeBus> {
        None
    }
    /// What ends a `wait_for` early (Task 28); nothing by default.
    fn watch(&self) -> &dyn WaitWatch {
        &NoWatch
    }
    /// How a `wait_for` watches.
    fn wait_limits(&self) -> WaitLimits {
        WaitLimits::default()
    }
}

/// Invoke request ids: one counter for the helper's life, from a random
/// start in `[2^16, 2^32)`, so a late answer to another boot's request
/// never matches. Each id is used once; past 2^53 - 1 (the largest a page's
/// JSON number holds exactly) they start again at 1.
#[derive(Debug)]
pub struct RequestIds(AtomicU64);

impl Default for RequestIds {
    fn default() -> Self {
        RequestIds::new()
    }
}

impl RequestIds {
    pub fn new() -> RequestIds {
        RequestIds::starting_at(FIRST_ID_LOW + boot_random() % (FIRST_ID_HIGH - FIRST_ID_LOW))
    }

    /// Ids from `first` (tests).
    pub fn starting_at(first: u64) -> RequestIds {
        RequestIds(AtomicU64::new(first.clamp(1, MAX_ID)))
    }

    /// The next id, never 0.
    pub fn take(&self) -> u64 {
        let step = |id: u64| Some(if id >= MAX_ID { 1 } else { id + 1 });
        match self
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, step)
        {
            Ok(id) | Err(id) => id,
        }
    }
}

/// What a `PapInvoke` comes to before anything is sent or pressed.
#[derive(Debug)]
enum Plan {
    /// Send it to a native source.
    Native {
        src: SourceRef,
        node: Option<u64>,
        action: u32,
        params: Vec<pb::ParamValue>,
        risk: Risk,
        shortcut: Option<String>,
        /// The desktop node to press if it falls back (a press only), and
        /// its name in the tree that was judged.
        press: Option<Press>,
        /// A node on a page: a browser's document (Task 44c), or a site
        /// reader's page (Task 45m). Boxed, as few invokes have one.
        page: Option<Box<OnPage>>,
    },
    /// A node the bridge read: its app's accessibility action when the
    /// helper knows its object (`job`), else, or when the app can't, input
    /// for a press.
    Bridge {
        risk: Risk,
        press: Option<Press>,
        job: Option<Box<BridgeJob>>,
        /// On a browser's page: a press there is hit-tested first.
        on_page: bool,
    },
    /// Nothing to do: the answer.
    Answer(PapInvokeOutcome),
}

/// What an invoke on a page carries.
#[derive(Debug)]
enum OnPage {
    /// A browser's document (Task 44c): where it is, where its tree was
    /// placed, and what the node was judged as.
    Doc(DocInvoke),
    /// A node of a site reader's page (Task 45m, Plutos Browser): what it
    /// was judged as, sent on the invoke (`Invoke.expect`) for the page to
    /// check as the action starts.
    Site(InvokeExpect),
}

/// An invoke on a browser's document (Task 44c).
#[derive(Debug)]
struct DocInvoke {
    info: DocInfo,
    place: Option<DocPlace>,
    expect: InvokeExpect,
}

/// A node to press: its desktop id and the name it was judged by.
#[derive(Debug, Clone)]
struct Press {
    id: u64,
    name: String,
}

fn refused(w: &str) -> Plan {
    Plan::Answer(PapInvokeOutcome::Refused(w.into()))
}

/// The params a standard verb takes.
fn standard_params(verb: &str) -> Vec<ParamSpec> {
    let spec = |name: &str, kind: pb::ParamKind| ParamSpec {
        name: name.into(),
        kind: kind as i32,
        choices: vec![],
    };
    match verb {
        "set_value" => vec![spec("value", pb::ParamKind::String)],
        "scroll_by" => vec![
            spec("dx", pb::ParamKind::Number),
            spec("dy", pb::ParamKind::Number),
        ],
        _ => vec![],
    }
}

/// `params` (a JSON object) as the values `specs` declare. An unknown name,
/// or a value of the wrong kind, is refused. With `number_as_text` a number
/// for a string is sent as text (a range or number field's `set_value`).
fn param_values(
    specs: &[ParamSpec],
    params: &Value,
    number_as_text: bool,
) -> Result<Vec<pb::ParamValue>, &'static str> {
    use pb::param_value::Value as V;
    let map = match params {
        Value::Null => return Ok(Vec::new()),
        Value::Object(m) => m,
        _ => return Err(BAD_PARAMS),
    };
    let mut out = Vec::with_capacity(map.len());
    for (name, v) in map {
        let spec = specs.iter().find(|s| &s.name == name).ok_or(BAD_PARAMS)?;
        let kind = pb::ParamKind::try_from(spec.kind).unwrap_or(pb::ParamKind::Unspecified);
        let value = match (kind, v) {
            (pb::ParamKind::String, Value::String(t)) => V::Text(t.clone()),
            (pb::ParamKind::String, Value::Number(n)) if number_as_text => V::Text(n.to_string()),
            (pb::ParamKind::OneOf, Value::String(t)) if spec.choices.contains(t) => {
                V::Text(t.clone())
            }
            (pb::ParamKind::Number, Value::Number(n)) => {
                V::Number(n.as_f64().filter(|f| f.is_finite()).ok_or(BAD_PARAMS)?)
            }
            (pb::ParamKind::Boolean, Value::Bool(b)) => V::Flag(*b),
            (pb::ParamKind::FileToken, Value::String(t)) => V::FileToken(t.clone()),
            _ => return Err(BAD_PARAMS),
        };
        out.push(pb::ParamValue {
            name: name.clone(),
            value: Some(value),
        });
    }
    Ok(out)
}

/// True when `id` or a node above it in `m` is see-only.
fn see_only(m: &Mirror, id: u64) -> bool {
    path_to(m, id)
        .iter()
        .any(|n| n.states.contains(States::SEE_ONLY))
}

/// What `inv` comes to on the desktop and sources as they are now, checked
/// against the tree that was judged: nothing whose risk went up since.
fn plan(desktop: &Desktop, sources: &Sources, inv: &PapInvoke) -> Plan {
    let planned = plan_now(desktop, sources, inv);
    let risk = match &planned {
        Plan::Native { risk, .. } | Plan::Bridge { risk, .. } => *risk,
        Plan::Answer(_) => return planned,
    };
    if risk > inv.risk {
        return refused(CHANGED);
    }
    planned
}

fn gone() -> Plan {
    Plan::Answer(PapInvokeOutcome::Gone)
}

/// The route of app verb `desc` (a descriptor of the judged tree) while it
/// is still that verb ([`Desktop::live_verb`]). Gone when its source went;
/// [`CHANGED`] when the source's index is another verb now.
fn route(
    desktop: &Desktop,
    sources: &Sources,
    desc: &Action,
) -> Result<super::desktop::VerbRoute, Plan> {
    if let Some(r) = desktop.live_verb(desc.index, sources) {
        return Ok(r);
    }
    let connected = desktop
        .action_source(desc.index)
        .is_some_and(|r| sources.by_ref(&r.source).is_some());
    Err(if connected { refused(CHANGED) } else { gone() })
}

/// Everything but the risk check (see [`plan`]).
fn plan_now(desktop: &Desktop, sources: &Sources, inv: &PapInvoke) -> Plan {
    let verb = inv.action.as_str();
    let standard = standard_verb(verb);
    // App verbs are dotted names (as the desktop only lists those).
    if standard.is_none() && !verb.contains('.') {
        return refused(CANT_DO_THAT);
    }
    // The tree agentd judged; one the helper no longer keeps names nothing.
    let Some(seen) = desktop.kept(inv.pap_seq) else {
        return gone();
    };
    let Some(id) = inv.node else {
        // An app verb with no node: the one the judged tree has.
        if standard.is_some() {
            return refused(CANT_DO_THAT);
        }
        let mut found = seen.actions().iter().filter(|a| a.id == verb);
        let desc = match (found.next(), found.next()) {
            (Some(d), None) => d,
            (None, _) => return refused(CANT_DO_THAT),
            _ => return refused(MORE_THAN_ONE),
        };
        let r = match route(desktop, sources, desc) {
            Ok(r) => r,
            Err(p) => return p,
        };
        let Some(s) = sources.by_ref(&r.source) else {
            return gone();
        };
        if s.app_id == SETTINGS_APP && !only_scrolls(verb) {
            return refused(SETTINGS_WORDS);
        }
        let Some(live) = s.mirror.action(r.index) else {
            return refused(CHANGED);
        };
        return native(&s.mirror, r.source, s.mirror.root_id(), &[], live, inv);
    };
    // The node as it was judged.
    let Some(was) = seen.node(id) else {
        return gone();
    };
    let seen_path = path_to(seen, id);
    // The words judged: the node's name as the model saw it, never a
    // window's title, and on a page what Plutos marked on it (`node_risk`,
    // the rule agentd judged by).
    let in_settings = window_app(&seen_path) == Some(SETTINGS_APP);
    match desktop.node_origin(id) {
        NodeOrigin::Gone => gone(),
        NodeOrigin::Helper => refused(CANT_DO_THAT),
        NodeOrigin::Bridge => match bridge_act::plan(desktop, seen, id, was, inv) {
            Ok(b) => Plan::Bridge {
                on_page: b.on_page,
                risk: b.risk,
                press: b.press.then_some(Press { id, name: b.name }),
                job: b.job.map(Box::new),
            },
            Err(o) => Plan::Answer(*o),
        },
        NodeOrigin::Native(src, own) => {
            let Some(s) = sources.by_ref(&src) else {
                return gone();
            };
            let m = &s.mirror;
            let Some(n) = m.node(own) else {
                return gone();
            };
            if !only_scrolls(verb) && (in_settings || s.app_id == SETTINGS_APP) {
                return refused(SETTINGS_WORDS);
            }
            let mut site_expect = None;
            // A page of a site reader's own tree (Task 45h, Plutos Browser):
            // standard verbs only, its site's `act` now, and the page in the
            // provider's tree still that site (the browser stamps it on the
            // page's node; a tab that moved on is another page).
            if pap_tree::reads_sites(&s.app_id)
                && let Some(site) = seen_path.iter().rev().find_map(|n| n.site.as_deref())
            {
                if standard.is_none() {
                    return refused(CANT_DO_THAT);
                }
                if u32::from(desktop.site_rights(site)) & ACT == 0 {
                    return refused(NO_ACT_SITE_WORDS);
                }
                let now = path_to(m, own).iter().rev().find_map(|n| n.site.clone());
                if now.as_deref() != Some(site) {
                    return refused(SITE_CHANGED_WORDS);
                }
                // The node still says what was judged, its addresses cut to
                // their sites as agentd saw them; what goes to the page is
                // read off the provider's own copy, full addresses and all
                // (Task 45m), and the page checks it again.
                let page = pap_tree::Site::parse(site);
                if site_only(&label(&n.description), page.as_ref()) != was.description {
                    return refused(CHANGED);
                }
                site_expect = Some(judged(&was.name, &label(&n.description)));
            }
            // A browser's document: standard verbs only, on a node that
            // still says what was judged, its addresses cut to their sites
            // as agentd saw them. The expectation is filled here, from the
            // document's mirror, full addresses and all (the page checks it
            // again); agentd never sees it.
            let doc = match &s.document {
                None => None,
                Some(_) if standard.is_none() => return refused(CANT_DO_THAT),
                Some(info)
                    if site_only(&label(&n.description), info.site.as_ref()) != was.description =>
                {
                    return refused(CHANGED);
                }
                Some(info) => Some(Box::new(DocInvoke {
                    info: info.clone(),
                    place: desktop.doc_place(src.serial).cloned(),
                    expect: judged(&was.name, &label(&n.description)),
                })),
            };
            if !only_scrolls(verb) && see_only(m, own) {
                return refused(SEE_ONLY_WORDS);
            }
            // The window's name is the compositor's title; any other node's
            // is the app's, and must be what was judged.
            // A browser's document is no window: its root's name counts.
            let is_window = own == m.root_id() && s.document.is_none();
            if !is_window && label(&n.name) != was.name {
                return refused(CHANGED);
            }
            match standard {
                Some(index) => {
                    if !was.actions.contains(&index) {
                        return refused(CANT_DO_THAT);
                    }
                    if !n.actions.contains(&index) {
                        return refused(CHANGED);
                    }
                    let mut planned =
                        standard_native(n, src, own, index, (id, was, seen_path.as_slice()), inv);
                    if let Plan::Native { page, .. } = &mut planned {
                        *page = match (doc, site_expect) {
                            (Some(d), _) => Some(Box::new(OnPage::Doc(*d))),
                            (None, Some(e)) => Some(Box::new(OnPage::Site(e))),
                            (None, None) => None,
                        };
                    }
                    planned
                }
                None => {
                    // The verb on the node as judged, then the same verb at
                    // that index of the same source now.
                    let Some(desc) = was
                        .actions
                        .iter()
                        .filter_map(|i| seen.action(*i))
                        .find(|a| a.id == verb)
                    else {
                        return refused(CANT_DO_THAT);
                    };
                    let r = match route(desktop, sources, desc) {
                        Ok(r) => r,
                        Err(p) => return p,
                    };
                    if r.source != src {
                        return refused(CHANGED);
                    }
                    let Some(live) = m.action(r.index) else {
                        return refused(CHANGED);
                    };
                    if !is_window && !n.actions.contains(&r.index) {
                        return refused(CHANGED);
                    }
                    native(m, src, own, &seen_path, live, inv)
                }
            }
        }
    }
}

/// A standard verb on provider node `n`: desktop id `id`, judged as `was`
/// at the end of `path` (the judged tree's), which `node_risk` reads.
fn standard_native(
    n: &Node,
    src: SourceRef,
    own: u64,
    index: u32,
    (id, was, path): (u64, &Node, &[&Node]),
    inv: &PapInvoke,
) -> Plan {
    let verb = inv.action.as_str();
    if n.is_secure() && verb == "set_value" {
        return Plan::Answer(PapInvokeOutcome::HandOver(PASSWORD.into()));
    }
    let params = match param_values(&standard_params(verb), &inv.params, verb == "set_value") {
        Ok(p) => p,
        Err(w) => return refused(w),
    };
    Plan::Native {
        src,
        node: Some(own),
        action: index,
        params,
        risk: node_risk(verb, "", path),
        shortcut: None,
        press: (verb == "press").then(|| Press {
            id,
            name: was.name.clone(),
        }),
        page: None,
    }
}

/// App verb `desc` of the source (its descriptor now), asked on provider
/// node `own`, at the end of `path` in the judged tree (empty for no node),
/// which counts for the risk (`node_risk`: a window's title never does, as
/// agentd counts it).
fn native(
    m: &Mirror,
    src: SourceRef,
    own: u64,
    path: &[&Node],
    desc: &Action,
    inv: &PapInvoke,
) -> Plan {
    if !only_scrolls(&desc.id) && see_only(m, own) {
        return refused(SEE_ONLY_WORDS);
    }
    let params = match param_values(&desc.params, &inv.params, false) {
        Ok(p) => p,
        Err(w) => return refused(w),
    };
    Plan::Native {
        src,
        // An app verb takes no node.
        node: None,
        action: desc.index,
        params,
        risk: desc.risk.max(node_risk(&desc.id, &desc.label, path)),
        shortcut: desc.shortcut.clone().filter(|s| !s.trim().is_empty()),
        press: None,
        page: None,
    }
}

/// The files a named action may change (Task 17a), for agentd to copy
/// before it runs: the documents open in the node's window, as its own
/// tree names them (`Snapshot.documents`, paths the app host made from the
/// tokens it issued). A node the bridge read has none. They are the whole
/// window's: for a node in one of several tabs the answer says so (`shared`).
///
/// A file token is the app host's to resolve, and the protocol has no way
/// to ask it, so every token is unknown here: agentd then asks
/// first and says undo is limited.
pub fn files(desktop: &Desktop, sources: &Sources, q: &PapFilesQuery) -> PapFiles {
    let source = desktop
        .node_source(q.node)
        .and_then(|(src, own)| sources.by_ref(&src).map(|s| (&s.mirror, own)));
    PapFiles {
        documents: source.map_or_else(Vec::new, |(m, _)| m.documents().to_vec()),
        shared: source.is_some_and(|(m, own)| one_of_tabs(m, own)),
        tokens: vec![None; q.tokens.len()],
    }
}

/// True when node `own` of `m` is in one of several tabs: `Tab` nodes keyed
/// `tab.<n>` right under the root, as the app host merges an Office window.
fn one_of_tabs(m: &Mirror, own: u64) -> bool {
    let is_tab =
        |n: &Node| n.role == Role::Tab && n.key.as_deref().is_some_and(|k| k.starts_with("tab."));
    let tabs = m.root().map_or(0, |r| {
        let nodes = r.children.iter().filter_map(|c| m.node(*c));
        nodes.filter(|n| is_tab(n)).count()
    });
    tabs > 1 && path_to(m, own).get(1).is_some_and(|n| is_tab(n))
}

pub(super) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Does `inv` (see the module docs), then waits for its `wait_for`.
pub async fn invoke(
    desktop: &Mutex<Desktop>,
    native: &SharedSources,
    ids: &RequestIds,
    env: &dyn InvokeEnv,
    inv: PapInvoke,
) -> Result<PapInvokeOutcome, HelperError> {
    let wait_by = tokio::time::Instant::now() + INVOKE_INPUT_BY;
    let cond = match inv.wait_for.as_deref().map(|c| prepare(&lock(desktop), c)) {
        None => None,
        Some(Ok(c)) => Some(c),
        Some(Err(HelperError::Failed(w))) => return Ok(PapInvokeOutcome::Refused(w)),
        Some(Err(e)) => return Err(e),
    };
    let wait_ms = Duration::from_millis(u64::from(inv.timeout_ms));
    let out = invoke_once(desktop, native, ids, env, inv).await?;
    if let Some(cond) = cond
        && matches!(
            out,
            PapInvokeOutcome::Done { .. } | PapInvokeOutcome::FellBack(_)
        )
    {
        let left = wait_by.saturating_duration_since(tokio::time::Instant::now());
        // The action is done whatever ends the wait (a lock, a Stop): the
        // answer is the action's, and agentd's next read shows the rest.
        let _ = wait(
            desktop,
            native,
            cond,
            wait_ms.min(left),
            env.watch(),
            &env.wait_limits(),
        )
        .await;
    }
    Ok(out)
}

/// Does `inv`, its `wait_for` aside.
async fn invoke_once(
    desktop: &Mutex<Desktop>,
    native: &SharedSources,
    ids: &RequestIds,
    env: &dyn InvokeEnv,
    inv: PapInvoke,
) -> Result<PapInvokeOutcome, HelperError> {
    let began = Instant::now();
    // No input starts after this: agentd waits longer (INVOKE_ANSWER_WITHIN).
    let input_by = tokio::time::Instant::now() + INVOKE_INPUT_BY;
    let seq = inv.pap_seq;
    // The desktop first, then the sources (the order every reader takes).
    let planned = {
        let d = lock(desktop);
        let s = lock(native);
        plan(&d, &s, &inv)
    };
    let (src, node, action, params, risk, shortcut, press, page) = match planned {
        Plan::Answer(o) => return Ok(o),
        Plan::Bridge {
            risk,
            press,
            job,
            on_page,
        } => {
            let risk = risk.max(inv.risk);
            let mut tried = false;
            // A press on a page with no way to check what is on top of it
            // (its object isn't known, or no bus) is never done by the
            // mouse unchecked: agentd asks first (Task 44f).
            if on_page
                && press.is_some()
                && !inv.press_unchecked
                && (job.is_none() || env.bridge().is_none())
            {
                return Ok(PapInvokeOutcome::Refused(CANT_CHECK_TOP.into()));
            }
            if let (Some(job), Some(bus)) = (job, env.bridge()) {
                // Nothing lands over what the person is typing.
                if env.user_active_since(began).await? {
                    return Ok(PapInvokeOutcome::Paused);
                }
                if let Some(done) = bridge_act::run(bus, *job, risk, began).await? {
                    return Ok(done);
                }
                tried = true;
            }
            // Nothing happened: only a press has input to stand in.
            let Some(press) = press else {
                let why = if tried { APP_FAILED } else { CANT_DO_THAT };
                return Ok(PapInvokeOutcome::Refused(why.into()));
            };
            let to = InputPlan {
                input_by,
                seq,
                risk,
                late: false,
                press: Some(press),
                shortcut: None,
            };
            return fallback(env, began, to).await;
        }
        Plan::Native {
            src,
            node,
            action,
            params,
            risk,
            shortcut,
            press,
            page,
        } => (src, node, action, params, risk, shortcut, press, page),
    };
    let (doc, expect) = match page.map(|p| *p) {
        Some(OnPage::Doc(d)) => (Some(d), None),
        Some(OnPage::Site(e)) => (None, Some(e)),
        None => (None, None),
    };
    // A browser's document: the helper is its only gate (Task 44c).
    if let Some(d) = &doc {
        let Some(bus) = env.bridge() else {
            return Ok(PapInvokeOutcome::Refused(CANT_DO_THAT.into()));
        };
        if let Err(o) = document_gate(bus, &d.info, d.place.as_ref()).await? {
            return Ok(o);
        }
    }
    // `wait_for` stays here: the app never sees it.
    let request_id = ids.take();
    let msg = pb::Invoke {
        request_id,
        node,
        action,
        params,
        change_id: inv.change_id.to_string(),
        deadline_unix_ms: env.now_unix_ms().saturating_add(u64::from(inv.timeout_ms)),
        // How far agentd cleared this step, from its own request: never
        // one an app or a page sent (Task 45m, the browser's send net).
        approved_risk: Some(inv.risk.to_pb() as i32),
        expect: expect.map(|e| pb::InvokeExpect {
            name: e.name,
            shown: e.shown,
            address: e.address,
            method: e.method,
            target: e.target,
        }),
    };
    let sent = match lock(native).by_ref_mut(&src) {
        Some(s) => match doc {
            Some(d) => s.send_invoke_expecting(msg, d.expect),
            None => s.send_invoke(msg),
        },
        None => return Ok(PapInvokeOutcome::Gone),
    };
    let rx = match sent {
        Ok(rx) => rx,
        Err(InvokeError::Gone) => return Ok(PapInvokeOutcome::Gone),
        // Nothing was sent.
        Err(InvokeError::Busy | InvokeError::Again) => {
            return Ok(PapInvokeOutcome::Refused(BUSY.into()));
        }
        Err(InvokeError::TooLong) => {
            return Ok(PapInvokeOutcome::Refused(TOO_LONG.into()));
        }
    };
    let wait = Duration::from_millis(u64::from(inv.timeout_ms));
    let answer_by = tokio::time::Instant::now() + wait;
    match tokio::time::timeout(wait, rx).await {
        Ok(Ok(r)) => Ok(match pb::InvokeStatus::try_from(r.status) {
            Ok(pb::InvokeStatus::Done) => PapInvokeOutcome::Done {
                result_seq: desktop_seq(desktop, native, &src, r.result_seq, answer_by).await,
                undo_token: r.undo_token,
            },
            Ok(pb::InvokeStatus::Refused) => {
                // By its place, not its serial: a refusal for a tree the
                // source no longer has ("gone") is kept there too. Request
                // ids are never reused, so it is this invoke's.
                let why = lock(native)
                    .get_mut(src.tag)
                    .and_then(|s| s.take_refusal(request_id));
                // Plutos Browser's send net stopped the page (Task 45m): the
                // one refusal of an app's whose words are passed on, as
                // they are fixed and say what happened.
                if why.is_none() && r.message.as_deref() == Some(SEND_STOPPED) {
                    return Ok(PapInvokeOutcome::Refused(SEND_STOPPED.into()));
                }
                refusal(why)
            }
            _ => PapInvokeOutcome::Failed(APP_FAILED.into()),
        }),
        // No answer in time, or the app went while it was asked: it may or
        // may not have happened. The request is never sent again.
        _ => {
            let to = InputPlan {
                input_by,
                seq,
                risk: risk.max(inv.risk),
                late: true,
                press,
                shortcut: shortcut.map(|c| (src, c)),
            };
            fallback(env, began, to).await
        }
    }
}

/// What a refused invoke answers: the compositor's reason, or the app's no.
/// Input never takes its place: who refused it meant it.
fn refusal(why: Option<Refusal>) -> PapInvokeOutcome {
    let words = match why {
        Some(Refusal::Gone) => return PapInvokeOutcome::Gone,
        Some(Refusal::NoAct) => NOT_ALLOWED,
        Some(Refusal::Locked) => LOCKED,
        Some(Refusal::RateLimited) => BUSY,
        None => APP_REFUSED,
    };
    PapInvokeOutcome::Refused(words.into())
}

/// How often the helper looks whether an app's tree shows a result yet.
const SHOWN_POLL: Duration = Duration::from_millis(10);

/// The desktop seq from which the helper's reads show a result the app
/// says its own tree shows from `app_seq` (the app's seqs mean nothing to
/// agentd). The helper waits, until `by` at the latest, for the source's
/// copy to reach `app_seq`; from then every desktop read has a seq at or
/// past [`Desktop::next_seq`]. 0 when it didn't get there in time (or the
/// source went): no read is known to show it.
async fn desktop_seq(
    desktop: &Mutex<Desktop>,
    native: &SharedSources,
    src: &SourceRef,
    app_seq: u64,
    by: tokio::time::Instant,
) -> u64 {
    loop {
        // The desktop first, then the sources (the order every reader takes).
        {
            let d = lock(desktop);
            let s = lock(native);
            let shown = s.by_ref(src).map(|s| s.mirror.seq() >= app_seq);
            match shown {
                Some(true) => return d.next_seq(),
                None => return 0,
                Some(false) => {}
            }
        }
        if tokio::time::Instant::now() >= by {
            return 0;
        }
        tokio::time::sleep(SHOWN_POLL.min(by - tokio::time::Instant::now())).await;
    }
}

/// What a fallback may do: by `risk` (the higher of the helper's and what
/// agentd judged), `late` after an invoke that wasn't answered, before
/// `input_by`.
struct InputPlan {
    input_by: tokio::time::Instant,
    seq: u64,
    risk: Risk,
    late: bool,
    press: Option<Press>,
    shortcut: Option<(SourceRef, String)>,
}

/// Input in place of an invoke, only as the risk rules allow (see the
/// module docs).
async fn fallback(
    env: &dyn InvokeEnv,
    began: Instant,
    to: InputPlan,
) -> Result<PapInvokeOutcome, HelperError> {
    if to.risk >= Risk::Send {
        let why = if to.late {
            LATE_HAND_OVER
        } else {
            BRIDGE_HAND_OVER
        };
        return Ok(PapInvokeOutcome::HandOver(why.into()));
    }
    let timed_out = || Ok(PapInvokeOutcome::Failed(TIMED_OUT.into()));
    if to.late && to.risk == Risk::Change {
        return timed_out();
    }
    if to.press.is_none() && to.shortcut.is_none() {
        return timed_out();
    }
    if env.user_active_since(began).await? {
        return Ok(PapInvokeOutcome::Paused);
    }
    // agentd may have stopped waiting: no input from here on.
    let too_late = || tokio::time::Instant::now() >= to.input_by;
    if let Some((src, combo)) = &to.shortcut {
        if too_late() {
            return timed_out();
        }
        if env.shortcut(src, combo).await? {
            return Ok(PapInvokeOutcome::FellBack(Fallback::Shortcut));
        }
    }
    let Some(press) = to.press else {
        return timed_out();
    };
    if too_late() {
        return timed_out();
    }
    Ok(match env.press_node(press.id, to.seq, &press.name).await {
        Ok(()) => PapInvokeOutcome::FellBack(Fallback::Point),
        Err(HelperError::Failed(w)) if w == NOT_FOUND => PapInvokeOutcome::Gone,
        Err(HelperError::Failed(w)) if w == INPUT_CUT_SHORT => PapInvokeOutcome::Paused,
        Err(HelperError::Failed(w)) => PapInvokeOutcome::Refused(w),
        Err(e) => return Err(e),
    })
}

// ---- where input may land ---------------------------------------------------

/// The windows front to back, minimised ones left out.
fn front_to_back(windows: &[CompWindow]) -> Vec<&CompWindow> {
    let mut list: Vec<&CompWindow> = windows.iter().filter(|w| !w.minimised()).collect();
    list.sort_by_key(|w| w.stacking);
    list
}

/// The window input at `at` lands in: the front one there, or with no
/// point (keys) the focused one.
fn window_at(windows: &[CompWindow], at: Option<Point>) -> Option<&CompWindow> {
    let list = front_to_back(windows);
    match at {
        Some(p) => list.into_iter().find(|w| w.rect.contains(p)),
        None => list.into_iter().find(|w| w.focused()),
    }
}

/// Why no click or keystroke may land at `at` (screen points; None for
/// keys, which go to the focused window): a Settings window, whatever reads
/// it, a window whose app the compositor gives no `act` right (Task 24), or
/// a see-only part of a window's own tree (its node, or anything under it,
/// holds the point, or has focus). None when it may. These are the rules
/// that need no window identity; the live helper always uses
/// [`input_refusal_with`], which adds them.
pub fn input_refusal(
    windows: &[CompWindow],
    sources: &Sources,
    at: Option<Point>,
) -> Option<&'static str> {
    refusal_at(windows, sources, at, None)
}

/// Whether a text-loop session may see what is at `at` (Task 24): the front
/// window there is proven and its app decided with `see` and `see text`,
/// and the focused window is too (its popups may lie anywhere). Nothing
/// outside a window is (the desktop, a popup or menu outside its window).
pub fn seen_at(
    windows: &[CompWindow],
    at: Point,
    decided: &Decided,
    scope_of: &dyn Fn(i32) -> Option<String>,
) -> bool {
    let seen = |w: &CompWindow| {
        let (app, unproven) = super::desktop::identity(w, scope_of);
        !unproven && decided.get(&app).is_some_and(|r| r & 3 == 3)
    };
    if front_to_back(windows)
        .into_iter()
        .any(|w| w.focused() && !seen(w))
    {
        return false;
    }
    window_at(windows, Some(at)).is_some_and(seen)
}

/// The apps a text-loop session's pictures may show (KB #71), for the
/// compositor's capture mask (plutos_agent_capture_v1), which blacks out
/// every surface of any other app, popups and tooltips included: the apps
/// decided with `see` and `see text`, less any app one of whose `windows`
/// is unproven (it names itself otherwise than its unit). In name order.
pub fn picture_apps(
    windows: &[CompWindow],
    decided: &Decided,
    scope_of: &dyn Fn(i32) -> Option<String>,
) -> Vec<String> {
    let unproven: std::collections::HashSet<String> = windows
        .iter()
        .map(|w| super::desktop::identity(w, scope_of))
        .filter(|(_, unproven)| *unproven)
        .map(|(app, _)| app)
        .collect();
    let mut apps: Vec<String> = decided
        .iter()
        .filter(|(app, r)| *r & 3 == 3 && !unproven.contains(*app))
        .map(|(app, _)| app.clone())
        .collect();
    apps.sort();
    apps
}

/// The apps' rights agentd decided for a text-loop session (Task 24), by
/// app (its unit's id): an app not in it has no answer yet.
pub type Decided = std::collections::HashMap<String, u8>;

/// As [`input_refusal`], and never in a window whose process is in no unit
/// (the founder's ruling on Task 41, for any input). In a text-loop session
/// that sent its decided rights (`decided`), also not in one whose app is
/// unproven (it gives itself another app id than its unit's), has no
/// answer yet or may not be used (no `act`). Fail closed: a window the
/// session never read has no answer.
pub fn input_refusal_with(
    windows: &[CompWindow],
    sources: &Sources,
    at: Option<Point>,
    decided: Option<&Decided>,
    scope_of: &dyn Fn(i32) -> Option<String>,
) -> Option<&'static str> {
    refusal_at(windows, sources, at, Some((decided, scope_of)))
}

/// The app rules for window `w`: in no unit; then, with `decided`,
/// unproven or no `act`.
pub fn app_refusal(
    w: &CompWindow,
    decided: Option<&Decided>,
    scope_of: &dyn Fn(i32) -> Option<String>,
) -> Option<&'static str> {
    let who = super::desktop::identify(w, scope_of);
    if !who.in_unit {
        return Some(UNPROVEN_WORDS);
    }
    let d = decided?;
    if who.unproven {
        return Some(UNPROVEN_WORDS);
    }
    d.get(&who.app)
        .is_none_or(|r| u32::from(*r) & ACT == 0)
        .then_some(NO_ACT_WORDS)
}

type AppRules<'a> = (Option<&'a Decided>, &'a dyn Fn(i32) -> Option<String>);

fn refusal_at(
    windows: &[CompWindow],
    sources: &Sources,
    at: Option<Point>,
    app: Option<AppRules<'_>>,
) -> Option<&'static str> {
    let w = window_at(windows, at)?;
    if w.app_id == SETTINGS_APP {
        return Some(SETTINGS_WORDS);
    }
    if let Some((decided, scope_of)) = app
        && let Some(words) = app_refusal(w, decided, scope_of)
    {
        return Some(words);
    }
    let tag = *window_sources(sources, windows).get(&w.id)?;
    let source = sources.get(tag)?;
    // Its app may be read but not used (`act` off): nothing lands there,
    // a bridge press or a fallback click no more than an invoke.
    if source.rights & ACT == 0 {
        return Some(NO_ACT_WORDS);
    }
    let m = &source.mirror;
    let covered = see_only_nodes(m);
    if covered.is_empty() {
        return None;
    }
    let hit = match at {
        // Provider bounds are the surface's: the window's origin is added.
        Some(p) => {
            let local = Point {
                x: p.x - w.rect.x,
                y: p.y - w.rect.y,
            };
            covered.iter().any(|id| {
                m.node(*id).and_then(|n| n.bounds).is_some_and(|b| {
                    local.x >= f64::from(b.x)
                        && local.x < f64::from(b.x) + f64::from(b.w)
                        && local.y >= f64::from(b.y)
                        && local.y < f64::from(b.y) + f64::from(b.h)
                })
            })
        }
        None => m.focus().is_some_and(|f| covered.contains(&f)),
    };
    hit.then_some(SEE_ONLY_WORDS)
}

/// What the site rules say of a click or keystroke of a text-loop session
/// (Task 44a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteVerdict {
    /// Not on a browser's page: the other rules decide.
    Fine,
    /// Refused, in these words.
    Refuse(&'static str),
    /// It lands on (or types into) page node `page`, whose site `site` may
    /// be used: the page's address is read again just before, and the input
    /// goes only if it is still that site.
    Recheck { page: u64, site: String },
}

/// The site rules for a click at `at` (None for keys: the focused window's
/// focus) of a text-loop session (Task 44a), told by `sent` (the trees sent,
/// newest first), `window_of` (which compositor window a tree's window node
/// is) and `sites` (the sites' rights decided). In a browser's window:
/// - a closed page, a page whose site has no `act`, and a closed frame
///   inside an open page (another site's) are refused;
/// - a window no tree read, and one whose read found no page at all (its
///   page lives where the reader can't see, as WebKit's), are refused
///   except at the browser's own controls ("can't tell which website");
/// - keys go only to a focus known to be in the window, and outside every
///   refused part;
/// - a page that may be used is to be checked again ([`SiteVerdict::Recheck`]).
pub fn site_refusal(
    windows: &[CompWindow],
    at: Option<Point>,
    sent: &[&Mirror],
    window_of: &dyn Fn(u64) -> Option<u32>,
    sites: Option<&Decided>,
    scope_of: &dyn Fn(i32) -> Option<String>,
) -> SiteVerdict {
    let Some(w) = window_at(windows, at) else {
        return SiteVerdict::Fine;
    };
    let browser = pap_tree::is_browser(&w.app_id)
        || scope_of(w.pid).is_some_and(|a| pap_tree::is_browser(&a));
    if !browser {
        return SiteVerdict::Fine;
    }
    // The newest tree that read the window.
    let found = sent.iter().find_map(|m| {
        let win = m.root()?.children.iter().copied().find(|c| {
            window_of(*c) == Some(w.id) && m.node(*c).is_some_and(|n| !n.children.is_empty())
        })?;
        Some((*m, win))
    });
    let Some((m, win)) = found else {
        return SiteVerdict::Refuse(UNKNOWN_SITE_WORDS);
    };
    let is_page =
        |n: &Node| matches!(n.role, Role::RootWebArea | Role::Document) || n.site.is_some();
    let may = |n: &Node| {
        !n.states.contains(States::HIDDEN)
            && n.site.as_deref().is_some_and(|s| {
                sites
                    .and_then(|d| d.get(s))
                    .is_some_and(|r| u32::from(*r) & ACT != 0)
            })
    };
    // The window's pages (the first document on each path down), and inside
    // an open one, every closed frame.
    let mut blocked: Vec<u64> = Vec::new();
    let mut open: Vec<u64> = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(u64, bool)> = m
        .node(win)
        .map(|n| n.children.iter().map(|c| (*c, false)).collect())
        .unwrap_or_default();
    while let Some((id, inside)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        if inside {
            if is_page(n) && n.states.contains(States::HIDDEN) {
                blocked.push(id);
                continue;
            }
        } else if is_page(n) {
            if may(n) {
                open.push(id);
                stack.extend(n.children.iter().map(|c| (*c, true)));
            } else {
                blocked.push(id);
            }
            continue;
        }
        stack.extend(n.children.iter().map(|c| (*c, inside)));
    }
    let within = |id: u64, p: Point| {
        m.node(id).is_none_or(|n| {
            n.bounds.is_none_or(|b| {
                p.x >= f64::from(b.x)
                    && p.x < f64::from(b.x) + f64::from(b.w)
                    && p.y >= f64::from(b.y)
                    && p.y < f64::from(b.y) + f64::from(b.h)
            })
        })
    };
    let recheck = |page: u64| SiteVerdict::Recheck {
        page,
        site: m
            .node(page)
            .and_then(|n| n.site.clone())
            .unwrap_or_default(),
    };
    // Each node's parent, for the focus.
    let parents: std::collections::HashMap<u64, u64> = m
        .iter()
        .flat_map(|p| p.children.iter().map(move |c| (*c, p.id)))
        .collect();
    // The focus, the window's own, and the parts it is inside.
    let focus_path = || -> Option<Vec<u64>> {
        let f = m.focus().filter(|f| *f != win)?;
        let mut path = vec![f];
        let mut at = f;
        for _ in 0..=m.len() {
            if at == win {
                return Some(path);
            }
            at = *parents.get(&at)?;
            path.push(at);
        }
        None
    };
    // No page found at all: only the browser's own controls may be used.
    if open.is_empty() && blocked.is_empty() {
        let chrome = match at {
            Some(p) => m.iter().any(|n| {
                n.id != win
                    && pap_tree::is_control(n.role)
                    && n.bounds.is_some()
                    && within(n.id, p)
                    && parents_reach(&parents, n.id, win)
            }),
            // Keys only to one of the browser's own controls (its address
            // bar, a button): never to the place the page is drawn in.
            None => focus_path().is_some_and(|path| {
                m.node(path[0])
                    .is_some_and(|n| pap_tree::is_control(n.role))
            }),
        };
        return if chrome {
            SiteVerdict::Fine
        } else {
            SiteVerdict::Refuse(UNKNOWN_SITE_WORDS)
        };
    }
    match at {
        Some(p) => {
            if blocked.iter().any(|id| within(*id, p)) {
                SiteVerdict::Refuse(NO_ACT_SITE_WORDS)
            } else if let Some(page) = open.iter().copied().find(|id| within(*id, p)) {
                recheck(page)
            } else {
                SiteVerdict::Fine
            }
        }
        // Keys: only to a focus known to be in the window and outside every
        // refused part; on an open page, checked again.
        None => match focus_path() {
            None if blocked.is_empty() && open.len() == 1 => recheck(open[0]),
            None => SiteVerdict::Refuse(NO_ACT_SITE_WORDS),
            Some(path) if path.iter().any(|id| blocked.contains(id)) => {
                SiteVerdict::Refuse(NO_ACT_SITE_WORDS)
            }
            Some(path) => match path.iter().find(|id| open.contains(id)) {
                Some(page) => recheck(*page),
                None => SiteVerdict::Fine,
            },
        },
    }
}

/// Whether `id` is under `top` (by `parents`).
fn parents_reach(parents: &std::collections::HashMap<u64, u64>, id: u64, top: u64) -> bool {
    let mut at = id;
    for _ in 0..=parents.len() {
        if at == top {
            return true;
        }
        match parents.get(&at) {
            Some(p) => at = *p,
            None => return false,
        }
    }
    false
}

/// A browser window whose page the session can't place (Task 44a).
pub const UNKNOWN_SITE_WORDS: &str =
    "Plutos can't tell which website this is, so I didn't touch it.";
/// A page that moved to another site since it was read (Task 44a).
pub const SITE_CHANGED_WORDS: &str = "That page is on another site now, so I didn't touch it.";

/// Every node of `m` that is see-only or under one.
fn see_only_nodes(m: &Mirror) -> HashSet<u64> {
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(u64, bool)> = vec![(m.root_id(), false)];
    while let Some((id, above)) = stack.pop() {
        // A node reached twice (the tree has a cycle) is walked once.
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        let covered = above || n.states.contains(States::SEE_ONLY);
        if covered {
            out.insert(id);
        }
        stack.extend(n.children.iter().map(|c| (*c, covered)));
    }
    out
}

/// True when `src`'s window has the keyboard: its source is the one the
/// window is read from, and the window is the focused one.
pub fn source_window_focused(windows: &[CompWindow], sources: &Sources, src: &SourceRef) -> bool {
    let Some(focused) = window_at(windows, None) else {
        return false;
    };
    window_sources(sources, windows)
        .get(&focused.id)
        .is_some_and(|&tag| tag == src.tag && sources.by_ref(src).is_some())
}
