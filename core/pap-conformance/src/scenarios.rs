//! The scenarios. What the checker learns from the frames, and the rules
//! every frame is held to, are in stream.rs.
//!
//! [`run`] drives one provider through the scenarios with a [`Driver`] (the
//! Wayland side, in `main.rs`, or the browser's, in `web.rs`). It needs
//! nothing but PAP from the provider: everything it makes happen, it asks
//! for with invokes of the target's app verbs (README.md, "The target").
//!
//! A web page has no app verbs and no ring (Task 44g, [`Route::Page`]): there
//! each change is a press of a button of the page's own, the browser's
//! announcement of the page stands in for the hello, and a frame lost on
//! the way stands in for a ring that overflowed.

use std::collections::{HashMap, HashSet};

use pap_schema::{LONG_VALUE_BYTES, pb};
use pap_tree::{Node, Role};

use crate::stream::Stream;

/// Every scenario, in the order the report lists them.
pub const SCENARIOS: [&str; 13] = [
    HELLO,
    APPLY,
    UPSERTS,
    TEXT,
    PARTS,
    OVERFLOW,
    SECURE,
    PRESS,
    LATE,
    UNKNOWN_VERB,
    UNOBSERVED,
    IDS,
    ROLE,
];

pub const HELLO: &str = "hello_lists_features";
pub const APPLY: &str = "snapshot_then_diffs_apply_cleanly";
pub const UPSERTS: &str = "upserts_carry_only_changed_fields";
pub const TEXT: &str = "text_delta_matches_value";
pub const PARTS: &str = "snapshot_parts_complete";
pub const OVERFLOW: &str = "overflow_sets_resync_and_next_commit_is_snapshot";
pub const SECURE: &str = "secure_nodes_have_no_value";
pub const PRESS: &str = "invoke_press_returns_done_with_result_seq";
pub const LATE: &str = "late_invoke_is_refused_late_and_not_run";
pub const UNKNOWN_VERB: &str = "unknown_verb_is_refused";
pub const UNOBSERVED: &str = "no_frames_while_unobserved";
pub const IDS: &str = "ids_never_reused";
pub const ROLE: &str = "unknown_role_keeps_raw_string";

/// The web route's names for the two scenarios it runs its own way.
pub const ANNOUNCED: &str = "browser_announces_the_page";
pub const LOST: &str = "a_lost_frame_leads_to_a_fresh_snapshot";

/// The name `name` has in the report of a check on `route`.
pub fn report_name(route: Route, name: &'static str) -> &'static str {
    match (route, name) {
        (Route::Page, HELLO) => ANNOUNCED,
        (Route::Page, OVERFLOW) => LOST,
        _ => name,
    }
}

/// How the checker reaches the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
pub enum Route {
    /// A window's ring, through the compositor (Task 26).
    Ring,
    /// A web page, through the browser's add-on and its host (Task 44g).
    Page,
}

/// The features the checker says it has (all of PAP's).
pub const FEATURES: &str = "text_delta,wait_for,teach,canvas,snapshot_parts";
/// The features a provider must list: the checker tests both.
pub const NEEDED_FEATURES: [&str; 2] = ["text_delta", "snapshot_parts"];

/// The target's keyed nodes (README.md, "The target").
pub mod keys {
    pub const COUNTER: &str = "conf.counter";
    pub const COUNT: &str = "conf.count";
    pub const TEXT: &str = "conf.text";
    pub const SECRET: &str = "conf.secret";
    pub const CUSTOM: &str = "conf.custom";
    pub const LABEL: &str = "conf.label";
    pub const ITEM: &str = "conf.item";
    pub const TICK: &str = "conf.tick";
    pub const STATUS: &str = "conf.status";
    pub const LONG: &str = "conf.long";
    /// The web page's buttons for what app verbs do elsewhere (Task 44g).
    pub const RENAME: &str = "conf.rename";
    pub const REPLACE: &str = "conf.replace";
    pub const TICKER: &str = "conf.ticker";
}

/// The target's app verbs.
pub mod verbs {
    pub const TYPE: &str = "conf.type";
    pub const RENAME: &str = "conf.rename";
    pub const REPLACE: &str = "conf.replace";
    pub const FLOOD: &str = "conf.flood";
    pub const TICK: &str = "conf.tick";
}

/// What the secure field holds. It must never be in any frame.
pub const SECRET: &str = "conformance-secret-7f3a";
/// The raw role of the node keyed `conf.custom`.
pub const RAW_ROLE: &str = "sparkline";
/// What `conf.type` is asked to type: not only ASCII, so offsets in code
/// points and bytes differ.
pub const TYPED: &str = " typed ✓ 😀 ünï";
/// What `conf.type` is asked to type in the middle, after the first astral
/// character.
pub const TYPED_MID: &str = "«mid 🎉»";
/// The standard verb `press`.
pub const PRESS_VERB: u32 = 1;
/// The standard verb `set_value`.
pub const SET_VALUE_VERB: u32 = 3;
/// The first app verb's index: on a web page, every one is unknown.
pub const FIRST_APP_VERB: u32 = 100;

/// The value of the node keyed `conf.long`: "00000 00001 … 05999 ", 36,000
/// bytes, over `LONG_VALUE_BYTES`, so a snapshot sends it as text deltas.
pub fn long_value() -> String {
    (0..6000).map(|i| format!("{i:05} ")).collect()
}

/// Where a value a mirror holds first differs from the value `sent`, if it
/// does. Every mirror, the checker's included, hides a card number as `*`s
/// (Task 44f, `pap_tree::hide_card_numbers`; since Task 44g a run of more
/// than 23 digits is never looked at, so `conf.long`, a list of numbers, is
/// held as sent).
/// A `*` for a digit is the same; anything else is not.
pub fn first_difference(held: &str, sent: &str) -> Option<usize> {
    let mut sent_chars = sent.chars();
    for (i, h) in held.chars().enumerate() {
        match sent_chars.next() {
            Some(s) if h == s || (h == '*' && s.is_ascii_digit()) => {}
            _ => return Some(i),
        }
    }
    sent_chars.next().map(|_| held.chars().count())
}

/// How long the checker waits for things (ms).
const OBSERVE_WITHIN: u64 = 20_000;
const ANSWER_WITHIN: u64 = 5_000;
/// The deadline an invoke gets: agentd's `[pap] invoke_timeout_ms` default.
const DEADLINE: u64 = 2_000;
/// After an unsubscribe, frames already on their way may still come.
const UNOBSERVED_GRACE: u64 = 1_000;
const UNOBSERVED_WATCH: u64 = 2_500;
const FLOOD_FILLS_WITHIN: u64 = 20_000;
const RESYNC_WITHIN: u64 = 30_000;

/// What a scenario found: `Ok` or why it failed.
pub type Verdict = Result<(), String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub name: &'static str,
    pub pass: bool,
    pub detail: String,
}

/// The Wayland and process side of a check (main.rs), so the scenarios read
/// as what they check.
pub trait Driver {
    /// Lets `ms` pass: Wayland events are handled, and the ring is drained
    /// into the stream unless reading is paused.
    fn pump(&mut self, ms: u64);
    fn stream(&mut self) -> &mut Stream;
    /// Subscribes to the scene (on) or unsubscribes.
    fn subscribe(&mut self, on: bool);
    /// Sends an invoke through the compositor.
    fn invoke(&mut self, inv: &pb::Invoke);
    /// Invokes the compositor refused since the last call
    /// (`invoke_refusal` numbers).
    fn take_refusals(&mut self) -> Vec<u32>;
    /// The newest seq the compositor said is on screen (`scene_committed`).
    fn committed(&self) -> Option<u64>;
    /// Stops (true) or starts again draining the ring.
    fn pause(&mut self, paused: bool);
    /// Whether the provider has set the ring's resync flag (it dropped a
    /// frame), looked at without draining.
    fn ring_dropped(&self) -> bool;
    /// The ring's size in bytes.
    fn ring_size(&self) -> u32;
    /// The features the provider said in its hello.
    fn hello(&mut self) -> Result<String, String>;
    /// Wall-clock Unix time in ms.
    fn now_ms(&self) -> u64;
    /// How the checker reaches the provider.
    fn route(&self) -> Route {
        Route::Ring
    }
    /// The web route: whether the browser announced the page it was asked
    /// to read, as the browser itself gives it (its address, in front). The
    /// stand-in for the hello.
    fn announce(&mut self) -> Verdict {
        Err("only a web page is announced by its browser".to_string())
    }
    /// The web route: the next frame of the tree is dropped on the way, as a
    /// frame lost between the browser and the helper is.
    fn lose_next_frame(&mut self) {}
}

/// Pumps until `done` says so or `ms` pass; whether it did.
fn wait(d: &mut dyn Driver, ms: u64, mut done: impl FnMut(&mut Stream) -> bool) -> bool {
    let mut left = ms;
    loop {
        if done(d.stream()) {
            return true;
        }
        if left == 0 {
            return false;
        }
        let step = left.min(20);
        d.pump(step);
        left -= step;
    }
}

/// Runs every scenario against the provider behind `d`, which has just
/// found its window (not yet subscribed).
pub fn run(d: &mut dyn Driver) -> Vec<Outcome> {
    let mut verdicts: HashMap<&'static str, Verdict> = HashMap::new();
    // What the ring held before anybody observed it counts too.
    d.pump(200);
    let route = d.route();
    let announced = match route {
        Route::Ring => hello(d),
        Route::Page => d.announce(),
    };
    verdicts.insert(HELLO, announced);

    let first = observe(d);
    match first {
        Err(why) => {
            for name in SCENARIOS {
                verdicts.entry(name).or_insert_with(|| Err(why.clone()));
            }
        }
        Ok(()) => {
            verdicts.insert(PARTS, parts(d));
            verdicts.insert(PRESS, press(d));
            verdicts.insert(LATE, late(d));
            verdicts.insert(UNKNOWN_VERB, unknown_verb(d));
            verdicts.insert(UPSERTS, rename(d));
            verdicts.insert(TEXT, typing(d));
            verdicts.insert(IDS, replace(d));
            verdicts.insert(SECURE, secure(d));
            verdicts.insert(ROLE, role(d));
            verdicts.insert(UNOBSERVED, unobserved(d));
            let resynced = match route {
                Route::Ring => overflow(d),
                Route::Page => lost_frame(d),
            };
            verdicts.insert(OVERFLOW, resynced);
            let applied = if d.stream().diffs_applied == 0 {
                Err("no diff came".to_string())
            } else {
                Ok(())
            };
            verdicts.insert(APPLY, applied);
        }
    }
    d.subscribe(false);
    d.pump(100);

    // The rules every frame is held to come on top of each scenario's own.
    SCENARIOS
        .iter()
        .map(|&name| {
            let own = verdicts.remove(name).unwrap_or(Ok(()));
            let rules = d.stream().fault(name);
            let detail = match (own, rules) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(a), Ok(())) | (Ok(()), Err(a)) => Err(a),
                (Err(a), Err(b)) => Err(format!("{a}; {b}")),
            };
            Outcome {
                name: report_name(route, name),
                pass: detail.is_ok(),
                detail: detail.err().unwrap_or_default(),
            }
        })
        .collect()
}

fn hello(d: &mut dyn Driver) -> Verdict {
    let features = d.hello()?;
    let listed: Vec<&str> = features.split(',').filter(|f| !f.is_empty()).collect();
    if let Some(bad) = listed.iter().find(|f| {
        !f.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }) {
        return Err(format!("its hello lists \"{bad}\", not a feature name"));
    }
    let missing: Vec<&str> = NEEDED_FEATURES
        .into_iter()
        .filter(|f| !listed.contains(f))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "its hello (\"{features}\") does not list {}",
            missing.join(" or ")
        ))
    }
}

/// Subscribes and waits for the whole first snapshot, then for the target
/// to be in the tree (a page may start its provider after its window shows:
/// its tree comes later). A target that never comes is each scenario's to
/// report.
fn observe(d: &mut dyn Driver) -> Verdict {
    let before = d.stream().snapshots.len();
    d.stream().observed();
    d.subscribe(true);
    if !wait(d, OBSERVE_WITHIN, |s| s.snapshots.len() > before) {
        return Err(format!(
            "no whole snapshot came within {} s of being observed",
            OBSERVE_WITHIN / 1000
        ));
    }
    let long = long_value().len();
    let page = d.route() == Route::Page;
    wait(d, OBSERVE_WITHIN, |s| {
        s.key(keys::COUNTER).is_some()
            && (if page {
                s.key(keys::TICKER).is_some()
            } else {
                s.verb(verbs::TICK).is_some()
            })
            && s.key(keys::LONG)
                .and_then(Node::value_text)
                .is_some_and(|v| v.len() == long)
    });
    Ok(())
}

/// The node keyed `key`, its id.
fn node(d: &mut dyn Driver, key: &str) -> Result<u64, String> {
    d.stream()
        .key(key)
        .map(|n| n.id)
        .ok_or_else(|| format!("the target has no node keyed {key}"))
}

fn verb(d: &mut dyn Driver, id: &str) -> Result<u32, String> {
    d.stream()
        .verb(id)
        .ok_or_else(|| format!("the target describes no verb {id}"))
}

/// A text param.
fn text(name: &str, value: &str) -> pb::ParamValue {
    pb::ParamValue {
        name: name.to_string(),
        value: Some(pb::param_value::Value::Text(value.to_string())),
    }
}

/// Sends an invoke with a deadline `deadline_in` ms from now (in the past
/// when negative), and waits for its answer.
fn call(
    d: &mut dyn Driver,
    node: Option<u64>,
    action: u32,
    params: Vec<pb::ParamValue>,
    deadline_in: i64,
) -> Result<pb::InvokeResult, String> {
    let request_id = next_request();
    let deadline = d.now_ms().saturating_add_signed(deadline_in);
    d.take_refusals();
    d.invoke(&pb::Invoke {
        request_id,
        node,
        action,
        params,
        change_id: String::new(),
        deadline_unix_ms: deadline,
        approved_risk: None,
        expect: None,
    });
    let answered = wait(d, ANSWER_WITHIN, |s| s.results.contains_key(&request_id));
    let refused = d.take_refusals();
    if let Some(reason) = refused.first() {
        return Err(format!(
            "the compositor did not pass the invoke on (refusal {reason}: 0 is no act right)"
        ));
    }
    if !answered {
        return Err(format!(
            "no answer to invoke {request_id} (action {action}) within {} s",
            ANSWER_WITHIN / 1000
        ));
    }
    Ok(d.stream().results[&request_id].clone())
}

fn next_request() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn status(r: &pb::InvokeResult) -> String {
    let name = match pb::InvokeStatus::try_from(r.status) {
        Ok(pb::InvokeStatus::Done) => "done",
        Ok(pb::InvokeStatus::Refused) => "refused",
        Ok(pb::InvokeStatus::Failed) => "failed",
        _ => "unspecified",
    };
    match &r.message {
        Some(m) => format!("{name} (\"{m}\")"),
        None => name.to_string(),
    }
}

fn is(r: &pb::InvokeResult, s: pb::InvokeStatus) -> bool {
    r.status == s as i32
}

/// Presses the node keyed `key` (a web page's button) and waits for it to
/// be done.
fn press_key(d: &mut dyn Driver, key: &str) -> Verdict {
    let id = node(d, key)?;
    let r = call(d, Some(id), PRESS_VERB, Vec::new(), DEADLINE as i64)?;
    if is(&r, pb::InvokeStatus::Done) {
        Ok(())
    } else {
        Err(format!("a press of {key} answered {}", status(&r)))
    }
}

/// Calls verb `id` with `params` and waits for it to be done.
fn run_verb(d: &mut dyn Driver, id: &str, params: Vec<pb::ParamValue>) -> Verdict {
    let index = verb(d, id)?;
    let r = call(d, None, index, params, DEADLINE as i64)?;
    if is(&r, pb::InvokeStatus::Done) {
        Ok(())
    } else {
        Err(format!("{id} answered {}", status(&r)))
    }
}

fn parts(d: &mut dyn Driver) -> Verdict {
    let s = d.stream();
    // The snapshot that brought the target.
    let Some(snap) = s.snapshots.last().cloned() else {
        return Err("no snapshot came".to_string());
    };
    let long = s
        .key(keys::LONG)
        .ok_or_else(|| format!("the target has no node keyed {}", keys::LONG))?;
    let sent = long_value();
    let got = long.value_text().unwrap_or_default();
    if let Some(first) = first_difference(got, &sent) {
        return Err(format!(
            "after the snapshot, {}'s value is {} code points, not the {} the target holds \
             (the first difference at code point {first})",
            keys::LONG,
            got.chars().count(),
            sent.chars().count()
        ));
    }
    if !snap.inline_long.is_empty() {
        return Err(format!(
            "the snapshot sends node {}'s value of over {LONG_VALUE_BYTES} bytes inline, not as text deltas",
            snap.inline_long[0]
        ));
    }
    if snap.frames < 2 || snap.deltas == 0 {
        return Err(format!(
            "the snapshot from frame {} came in {} frame(s) with {} text delta(s): a long value needs parts",
            snap.first_seq, snap.frames, snap.deltas
        ));
    }
    Ok(())
}

/// Waits for the compositor to say `seq` is on screen; whether it did.
fn committed(d: &mut dyn Driver, seq: u64) -> bool {
    for _ in 0..ANSWER_WITHIN / 20 {
        if d.committed().is_some_and(|c| c >= seq) {
            return true;
        }
        d.pump(20);
    }
    false
}

/// The number in a name like "count 3".
fn count_of(name: &str) -> Option<u64> {
    name.rsplit(' ').next()?.parse().ok()
}

fn press(d: &mut dyn Driver) -> Verdict {
    let counter = node(d, keys::COUNTER)?;
    node(d, keys::COUNT)?;
    let offers = d
        .stream()
        .mirror
        .node(counter)
        .is_some_and(|n| n.actions.contains(&PRESS_VERB));
    if !offers {
        return Err(format!("{} does not offer press", keys::COUNTER));
    }
    let before = d.stream().name(keys::COUNT).unwrap_or_default();
    let n = count_of(&before).ok_or_else(|| format!("{} says \"{before}\"", keys::COUNT))?;
    let want = format!("count {}", n + 1);
    let r = call(d, Some(counter), PRESS_VERB, Vec::new(), DEADLINE as i64)?;
    if !is(&r, pb::InvokeStatus::Done) {
        return Err(format!("press answered {}", status(&r)));
    }
    if r.result_seq == 0 {
        return Err("press answered done with result_seq 0, though the count changed".to_string());
    }
    let seq = r.result_seq;
    if !wait(d, ANSWER_WITHIN, |s| s.mirror.seq() >= seq) {
        return Err(format!("result_seq {seq} names a frame that never came"));
    }
    match d.stream().name_at(keys::COUNT, seq) {
        Some(at) if at == want => {}
        at => {
            return Err(format!(
                "at result_seq {seq} the count says {at:?}, not \"{want}\""
            ));
        }
    }
    // A web page is drawn by its browser: no picture is committed to the
    // compositor with a seq.
    if d.route() == Route::Ring && !committed(d, seq) {
        return Err(format!(
            "result_seq {seq} was never committed with a picture (newest commit {:?})",
            d.committed()
        ));
    }
    Ok(())
}

fn late(d: &mut dyn Driver) -> Verdict {
    let counter = node(d, keys::COUNTER)?;
    let before = d.stream().name(keys::COUNT).unwrap_or_default();
    let r = call(d, Some(counter), PRESS_VERB, Vec::new(), -1_000)?;
    if !is(&r, pb::InvokeStatus::Refused) || r.message.as_deref() != Some("late") {
        return Err(format!(
            "a press a second past its deadline answered {}, not refused \"late\"",
            status(&r)
        ));
    }
    d.pump(1_500);
    let after = d.stream().name(keys::COUNT).unwrap_or_default();
    if after != before {
        return Err(format!(
            "the late press ran anyway: the count went from \"{before}\" to \"{after}\""
        ));
    }
    Ok(())
}

fn unknown_verb(d: &mut dyn Driver) -> Verdict {
    let counter = node(d, keys::COUNTER)?;
    let before = d.stream().name(keys::COUNT).unwrap_or_default();
    // An index the surface never described, called alone and on a node.
    let top = d
        .stream()
        .mirror
        .actions()
        .iter()
        .map(|a| a.index)
        .max()
        .unwrap_or(100);
    let unknown = top.max(100) + 1_000;
    for on in [None, Some(counter)] {
        let r = call(d, on, unknown, Vec::new(), DEADLINE as i64)?;
        if !is(&r, pb::InvokeStatus::Refused) {
            return Err(format!(
                "verb {unknown}, which the surface never described, answered {}",
                status(&r)
            ));
        }
    }
    // Verbs the surface knows, where the node doesn't offer them: a
    // standard verb the counter lacks, and an app verb (which takes no
    // node) on it.
    let offered = d
        .stream()
        .mirror
        .node(counter)
        .map(|n| n.actions.clone())
        .unwrap_or_default();
    let label = d.stream().name(keys::LABEL).unwrap_or_default();
    let lacking = (2..=9).find(|v| !offered.contains(v)).unwrap_or(5);
    // A web page has no app verbs: any app verb's index, asked of a node.
    let rename = match d.route() {
        Route::Ring => verb(d, verbs::RENAME)?,
        Route::Page => FIRST_APP_VERB,
    };
    for (action, what, params) in [
        (
            lacking,
            "a standard verb the node doesn't offer",
            Vec::new(),
        ),
        (
            rename,
            "an app verb asked of a node",
            vec![text("name", "label Z")],
        ),
    ] {
        let r = call(d, Some(counter), action, params, DEADLINE as i64)?;
        if !is(&r, pb::InvokeStatus::Refused) {
            return Err(format!(
                "{what} (action {action} on {}) answered {}",
                keys::COUNTER,
                status(&r)
            ));
        }
    }
    d.pump(500);
    let after = d.stream().name(keys::COUNT).unwrap_or_default();
    if after != before {
        return Err(format!(
            "an unknown verb changed the count from \"{before}\" to \"{after}\""
        ));
    }
    let label_after = d.stream().name(keys::LABEL).unwrap_or_default();
    if label_after != label {
        return Err(format!(
            "an app verb asked of a node ran: the label went from \"{label}\" to \"{label_after}\""
        ));
    }
    Ok(())
}

fn rename(d: &mut dyn Driver) -> Verdict {
    let label = node(d, keys::LABEL)?;
    let before = d.stream().name(keys::LABEL).unwrap_or_default();
    // The same length, so nothing but the name changes.
    let want = if before == "label B" {
        "label A"
    } else {
        "label B"
    };
    match d.route() {
        Route::Ring => run_verb(d, verbs::RENAME, vec![text("name", want)])?,
        // The page's own button swaps "label A" and "label B".
        Route::Page => press_key(d, keys::RENAME)?,
    }
    if !wait(d, ANSWER_WITHIN, |s| {
        s.mirror.node(label).is_some_and(|n| n.name == want)
    }) {
        return Err(format!(
            "after {} the label says {:?}, not \"{want}\"",
            verbs::RENAME,
            d.stream().name(keys::LABEL)
        ));
    }
    Ok(())
}

fn typing(d: &mut dyn Driver) -> Verdict {
    let field = node(d, keys::TEXT)?;
    let value = |s: &mut Stream| {
        s.mirror
            .node(field)
            .and_then(|n| n.value_text().map(str::to_string))
    };
    let before = value(d.stream()).unwrap_or_default();
    // Offsets in code points, UTF-16 units and bytes all differ only in a
    // value with astral and other non-ASCII characters before the insert.
    if !before.chars().any(|c| u32::from(c) > 0xFFFF)
        || !before
            .chars()
            .any(|c| !c.is_ascii() && u32::from(c) <= 0xFFFF)
    {
        return Err(format!(
            "{} starts as {before:?}: it must hold astral and other non-ASCII text",
            keys::TEXT
        ));
    }
    let (deltas, upserts) = {
        let s = d.stream();
        (s.text_deltas.len(), s.value_upserts.len())
    };
    // At the end, then just after the first astral character.
    let end = before.chars().count();
    let first = insert_at(&before, end, TYPED);
    let mid = first
        .chars()
        .position(|c| u32::from(c) > 0xFFFF)
        .map_or(0, |i| i + 1);
    let second = insert_at(&first, mid, TYPED_MID);
    for (at, typed, want) in [(end, TYPED, &first), (mid, TYPED_MID, &second)] {
        match d.route() {
            Route::Ring => run_verb(
                d,
                verbs::TYPE,
                vec![text("text", typed), number("at", at as f64)],
            )?,
            // A web page's field takes its whole new value (`set_value`), as
            // typing gives it; the page sends what changed.
            Route::Page => {
                let r = call(
                    d,
                    Some(field),
                    SET_VALUE_VERB,
                    vec![text("value", want)],
                    DEADLINE as i64,
                )?;
                if !is(&r, pb::InvokeStatus::Done) {
                    return Err(format!(
                        "set_value of {} answered {}",
                        keys::TEXT,
                        status(&r)
                    ));
                }
            }
        }
        if !wait(d, ANSWER_WITHIN, |s| {
            value(s).as_deref() == Some(want.as_str())
        }) {
            return Err(format!(
                "after typing {typed:?} at code point {at}, {} holds {:?}, not {want:?}",
                keys::TEXT,
                value(d.stream())
            ));
        }
    }
    let s = d.stream();
    if !s.text_deltas[deltas..].iter().any(|&(_, n)| n == field) {
        return Err("the typing came with no text delta".to_string());
    }
    if let Some((seq, _)) = s.value_upserts[upserts..]
        .iter()
        .find(|&&(_, n)| n == field)
    {
        return Err(format!(
            "diff frame {seq} resends the whole value of {} instead of a text delta",
            keys::TEXT
        ));
    }
    Ok(())
}

/// `text` with `typed` put in at code point `at`.
fn insert_at(text: &str, at: usize, typed: &str) -> String {
    let byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
    format!("{}{typed}{}", &text[..byte], &text[byte..])
}

fn number(name: &str, value: f64) -> pb::ParamValue {
    pb::ParamValue {
        name: name.to_string(),
        value: Some(pb::param_value::Value::Number(value)),
    }
}

/// Twice: a provider that hands out the new id before it frees the old one,
/// or reuses a freed id, shows it the second time.
fn replace(d: &mut dyn Driver) -> Verdict {
    for round in 1..=2 {
        let old = node(d, keys::ITEM)?;
        let seen: HashSet<u64> = d.stream().ever.clone();
        match d.route() {
            Route::Ring => run_verb(d, verbs::REPLACE, Vec::new())?,
            Route::Page => press_key(d, keys::REPLACE)?,
        }
        if !wait(d, ANSWER_WITHIN, |s| {
            s.key(keys::ITEM).is_some_and(|n| n.id != old)
        }) {
            return Err(format!(
                "{} kept id {old} after {} number {round}",
                keys::ITEM,
                verbs::REPLACE
            ));
        }
        let new = node(d, keys::ITEM)?;
        if seen.contains(&new) {
            return Err(format!(
                "replace number {round} gave the new item id {new}, which the tree had before"
            ));
        }
        if d.stream().mirror.node(old).is_some() {
            return Err(format!("the replaced item's id {old} is still in the tree"));
        }
    }
    Ok(())
}

fn secure(d: &mut dyn Driver) -> Verdict {
    let id = node(d, keys::SECRET)?;
    let n = d.stream().mirror.node(id).cloned().unwrap_or_default();
    if !n.is_secure() {
        return Err(format!(
            "{} is neither marked secure nor a password input",
            keys::SECRET
        ));
    }
    Ok(())
}

fn role(d: &mut dyn Driver) -> Verdict {
    let id = node(d, keys::CUSTOM)?;
    let n = d.stream().mirror.node(id).cloned().unwrap_or_default();
    if n.role != Role::Unknown || n.role_raw.as_deref() != Some(RAW_ROLE) {
        return Err(format!(
            "{} is role {:?} with raw role {:?}, not Unknown with \"{RAW_ROLE}\"",
            keys::CUSTOM,
            n.role,
            n.role_raw
        ));
    }
    Ok(())
}

fn unobserved(d: &mut dyn Driver) -> Verdict {
    if d.route() == Route::Page {
        return unobserved_page(d);
    }
    let tick = verb(d, verbs::TICK)?;
    node(d, keys::TICK)?;
    let r = call(d, None, tick, vec![flag("on", true)], DEADLINE as i64)?;
    if !is(&r, pb::InvokeStatus::Done) {
        return Err(format!("{} on answered {}", verbs::TICK, status(&r)));
    }
    let changes = |s: &mut Stream| s.names.get(keys::TICK).map_or(0, Vec::len);
    let at = changes(d.stream());
    if !wait(d, ANSWER_WITHIN, |s| changes(s) >= at + 2) {
        return Err(format!("{} does not tick while observed", keys::TICK));
    }
    let snapshots = d.stream().snapshots.len();
    d.subscribe(false);
    d.stream().unobserved(UNOBSERVED_GRACE);
    d.pump(UNOBSERVED_GRACE + UNOBSERVED_WATCH);
    // A frame in that time is a fault of this scenario (Stream::ingest).
    d.stream().observed();
    d.subscribe(true);
    let fresh = wait(d, OBSERVE_WITHIN, |s| s.snapshots.len() > snapshots);
    let off = call(d, None, tick, vec![flag("on", false)], DEADLINE as i64);
    if !fresh {
        return Err("observed again, it sent no fresh snapshot".to_string());
    }
    off.map(|_| ())
}

/// The web route's: the page's ticker button starts and stops the tick. Not
/// observed, the browser stops reading the page; observed again, it reads it
/// as a new document, with a fresh snapshot.
fn unobserved_page(d: &mut dyn Driver) -> Verdict {
    node(d, keys::TICK)?;
    press_key(d, keys::TICKER)?;
    let changes = |s: &mut Stream| s.names.get(keys::TICK).map_or(0, Vec::len);
    let at = changes(d.stream());
    if !wait(d, ANSWER_WITHIN, |s| changes(s) >= at + 2) {
        return Err(format!("{} does not tick while observed", keys::TICK));
    }
    let snapshots = d.stream().snapshots.len();
    d.subscribe(false);
    d.stream().unobserved(UNOBSERVED_GRACE);
    d.pump(UNOBSERVED_GRACE + UNOBSERVED_WATCH);
    // A frame in that time is a fault of this scenario (Stream::ingest).
    d.stream().observed();
    d.subscribe(true);
    let fresh = wait(d, OBSERVE_WITHIN, |s| {
        s.snapshots.len() > snapshots && s.key(keys::TICKER).is_some()
    });
    let off = press_key(d, keys::TICKER);
    if !fresh {
        return Err("observed again, it sent no fresh snapshot".to_string());
    }
    off
}

/// The web route's stand-in for a ring that overflowed: a frame of the tree
/// is lost on the way. The reader asks for a snapshot (as the helper does
/// when a frame doesn't follow on), and the snapshot that comes shows the
/// page as it is.
fn lost_frame(d: &mut dyn Driver) -> Verdict {
    node(d, keys::COUNT)?;
    let before = d.stream().name(keys::COUNT).unwrap_or_default();
    let n = count_of(&before).ok_or_else(|| format!("{} says \"{before}\"", keys::COUNT))?;
    let (snapshots, resyncs) = {
        let s = d.stream();
        (s.snapshots.len(), s.resyncs)
    };
    d.lose_next_frame();
    press_key(d, keys::COUNTER)?;
    let mut want = format!("count {}", n + 1);
    // The loss shows only when a frame after it comes: when the press made
    // just the one, a second press makes another.
    if !wait(d, 2_000, |s| s.snapshots.len() > snapshots) {
        press_key(d, keys::COUNTER)?;
        want = format!("count {}", n + 2);
    }
    let back = wait(d, RESYNC_WITHIN, |s| {
        s.resyncs > resyncs
            && s.snapshots.len() > snapshots
            && s.name(keys::COUNT).as_deref() == Some(want.as_str())
    });
    let s = d.stream();
    if s.resyncs == resyncs {
        return Err("no frame was lost: the page sent nothing to lose".to_string());
    }
    if s.snapshots.len() == snapshots {
        return Err(format!(
            "no snapshot came within {} s of the lost frame",
            RESYNC_WITHIN / 1000
        ));
    }
    if !back {
        return Err(format!(
            "after the snapshot the count says {:?}, not \"{want}\"",
            s.name(keys::COUNT)
        ));
    }
    Ok(())
}

fn flag(name: &str, on: bool) -> pb::ParamValue {
    pb::ParamValue {
        name: name.to_string(),
        value: Some(pb::param_value::Value::Flag(on)),
    }
}

fn overflow(d: &mut dyn Driver) -> Verdict {
    let flood = verb(d, verbs::FLOOD)?;
    node(d, keys::STATUS)?;
    let token = d.now_ms().to_string();
    let bytes = f64::from(d.ring_size()) * 4.0;
    let (snapshots, resyncs) = {
        let s = d.stream();
        (s.snapshots.len(), s.resyncs)
    };
    d.pause(true);
    let request_id = next_request();
    let deadline = d.now_ms() + DEADLINE;
    d.invoke(&pb::Invoke {
        request_id,
        node: None,
        action: flood,
        params: vec![
            pb::ParamValue {
                name: "bytes".to_string(),
                value: Some(pb::param_value::Value::Number(bytes)),
            },
            text("token", &token),
        ],
        change_id: String::new(),
        deadline_unix_ms: deadline,
        approved_risk: None,
        expect: None,
    });
    let mut full = false;
    for _ in 0..FLOOD_FILLS_WITHIN / 20 {
        d.pump(20);
        if d.ring_dropped() {
            full = true;
            break;
        }
    }
    d.pause(false);
    if !full {
        return Err(format!(
            "{} of {bytes} bytes never filled the ring (no resync flag within {} s)",
            verbs::FLOOD,
            FLOOD_FILLS_WITHIN / 1000
        ));
    }
    let want = format!("flooded {token}");
    let back = wait(d, RESYNC_WITHIN, |s| {
        s.resyncs > resyncs
            && s.snapshots.len() > snapshots
            && s.name(keys::STATUS).as_deref() == Some(want.as_str())
    });
    let s = d.stream();
    if s.resyncs == resyncs {
        return Err("the drained ring did not say resync".to_string());
    }
    if s.snapshots.len() == snapshots {
        return Err(format!(
            "no snapshot came within {} s of the drop",
            RESYNC_WITHIN / 1000
        ));
    }
    if !back {
        return Err(format!(
            "after the snapshot the status says {:?}, not \"{want}\"",
            s.name(keys::STATUS)
        ));
    }
    let last = s.snapshots[snapshots].last_seq;
    if !committed(d, last) {
        return Err(format!(
            "the snapshot after the drop (to seq {last}) was never committed (newest commit {:?})",
            d.committed()
        ));
    }
    Ok(())
}

/// The scenarios against a provider that lives in memory, so a change to
/// them can be checked without a compositor (`tests::Fake` plays a small
/// well-behaved target; each test that breaks a rule says which).
#[cfg(test)]
mod tests {
    use super::*;
    use pap_schema::{Body, StringTable, encode_frame, encode_parts, states};
    use pap_tree::{Action, Mirror, NodeValue, Risk, States, UndoKind, diff};

    const WINDOW: u64 = 1;
    const COUNTER: u64 = 2;
    const COUNT: u64 = 3;
    const SECRET_FIELD: u64 = 4;
    const TEXT_FIELD: u64 = 5;
    const RENAME_VERB: u32 = FIRST_APP_VERB;
    const TYPE_VERB: u32 = FIRST_APP_VERB + 1;

    /// What the fake provider gets wrong, one rule at a time.
    #[derive(Default, Clone, Copy)]
    struct Broken {
        /// A press answers done with `result_seq` 0.
        no_result_seq: bool,
        /// A verb it never described is done, not refused.
        runs_unknown_verbs: bool,
        /// The password field is a plain text field.
        secret_not_secure: bool,
        /// Typing sends the field's whole new value, not a text delta.
        typing_resends_value: bool,
    }

    /// A counter, a label, a text field, a secure field and two app verbs,
    /// answering like a provider that follows the rules.
    struct Fake {
        broken: Broken,
        stream: Stream,
        /// The provider's own tree, and the string table its frames use.
        tree: Mirror,
        strings: StringTable,
        count: u64,
        /// The text field's value: astral and other non-ASCII characters.
        text: String,
        seq: u64,
        now: u64,
        /// Frames written and not yet read by the checker.
        outbox: Vec<Vec<u8>>,
    }

    impl Fake {
        fn new(broken: Broken) -> Fake {
            let mut fake = Fake {
                broken,
                stream: Stream::new(),
                tree: Mirror::new(),
                strings: StringTable::default(),
                count: 0,
                text: "café 😀".to_string(),
                seq: 0,
                now: 1_000_000,
                outbox: Vec::new(),
            };
            fake.tree = fake.make_tree();
            fake
        }

        fn make_tree(&self) -> Mirror {
            let nodes = vec![
                Node {
                    children: vec![COUNTER, COUNT, SECRET_FIELD, TEXT_FIELD],
                    ..Node::new(WINDOW, Role::Window)
                },
                Node {
                    name: "Count".into(),
                    key: Some(keys::COUNTER.into()),
                    states: States::ENABLED,
                    actions: vec![PRESS_VERB],
                    ..Node::new(COUNTER, Role::Button)
                },
                Node {
                    name: format!("count {}", self.count),
                    key: Some(keys::COUNT.into()),
                    ..Node::new(COUNT, Role::Label)
                },
                Node {
                    key: Some(keys::TEXT.into()),
                    states: States::ENABLED,
                    value: Some(NodeValue::Text(self.text.clone())),
                    ..Node::new(TEXT_FIELD, Role::TextInput)
                },
                Node {
                    key: Some(keys::SECRET.into()),
                    states: if self.broken.secret_not_secure {
                        States::ENABLED
                    } else {
                        States::ENABLED | States::SECURE
                    },
                    ..Node::new(SECRET_FIELD, Role::TextInput)
                },
            ];
            let mut tree = Mirror::from_tree(0, WINDOW, nodes, None);
            let verb = |index, id: &str, label: &str| Action {
                index,
                id: id.into(),
                label: label.into(),
                params: Vec::new(),
                risk: Risk::Change,
                undo: UndoKind::None,
                shortcut: None,
            };
            tree.set_actions(vec![
                verb(RENAME_VERB, verbs::RENAME, "Rename"),
                verb(TYPE_VERB, verbs::TYPE, "Type"),
            ]);
            tree
        }

        /// Writes the tree as it is now as a diff on the last frame; its seq.
        fn publish(&mut self) -> u64 {
            let new = self.make_tree();
            let d = diff(&self.tree, &new, &mut self.strings);
            self.outbox
                .push(encode_frame(self.seq + 1, self.seq, &Body::Diff(d)));
            self.seq += 1;
            self.tree = new;
            self.seq
        }

        fn answer(
            &mut self,
            request_id: u64,
            status: pb::InvokeStatus,
            seq: u64,
            why: Option<&str>,
        ) {
            self.outbox.push(encode_frame(
                0,
                0,
                &Body::InvokeResult(pb::InvokeResult {
                    request_id,
                    status: status as i32,
                    result_seq: seq,
                    undo_token: None,
                    message: why.map(str::to_string),
                }),
            ));
        }
    }

    impl Driver for Fake {
        fn pump(&mut self, ms: u64) {
            self.now += ms;
            self.stream.set_now(self.now);
            for frame in std::mem::take(&mut self.outbox) {
                self.stream.ingest(&frame);
            }
        }
        fn stream(&mut self) -> &mut Stream {
            &mut self.stream
        }
        fn subscribe(&mut self, on: bool) {
            if on {
                let parts = self.tree.to_snapshot(&mut self.strings);
                let frames = encode_parts(self.seq + 1, &parts);
                self.seq += frames.len() as u64;
                self.outbox.extend(frames);
            }
        }
        fn invoke(&mut self, inv: &pb::Invoke) {
            use pb::InvokeStatus::{Done, Refused};
            if inv.deadline_unix_ms < self.now {
                return self.answer(inv.request_id, Refused, 0, Some("late"));
            }
            if inv.node == Some(COUNTER) && inv.action == PRESS_VERB {
                self.count += 1;
                let seq = self.publish();
                let seq = if self.broken.no_result_seq { 0 } else { seq };
                return self.answer(inv.request_id, Done, seq, None);
            }
            if inv.node.is_none() && inv.action == TYPE_VERB {
                let param = |name: &str| {
                    inv.params
                        .iter()
                        .find(|p| p.name == name)
                        .and_then(|p| p.value.clone())
                };
                let (
                    Some(pb::param_value::Value::Text(typed)),
                    Some(pb::param_value::Value::Number(at)),
                ) = (param("text"), param("at"))
                else {
                    return self.answer(inv.request_id, Refused, 0, Some("bad request"));
                };
                let at = at as usize;
                let seq = if self.broken.typing_resends_value {
                    self.text = insert_at(&self.text, at, &typed);
                    self.publish()
                } else {
                    let delta = pb::TextDelta {
                        node: TEXT_FIELD,
                        start: at as u32,
                        delete_len: 0,
                        insert: typed.clone(),
                    };
                    self.text = insert_at(&self.text, at, &typed);
                    self.tree = self.make_tree();
                    self.outbox.push(encode_frame(
                        self.seq + 1,
                        self.seq,
                        &Body::TextDelta(delta),
                    ));
                    self.seq += 1;
                    self.seq
                };
                return self.answer(inv.request_id, Done, seq, None);
            }
            let status = if self.broken.runs_unknown_verbs {
                Done
            } else {
                Refused
            };
            self.answer(inv.request_id, status, 0, None);
        }
        fn take_refusals(&mut self) -> Vec<u32> {
            Vec::new()
        }
        fn committed(&self) -> Option<u64> {
            Some(self.seq)
        }
        fn pause(&mut self, _: bool) {}
        fn ring_dropped(&self) -> bool {
            false
        }
        fn ring_size(&self) -> u32 {
            4096
        }
        fn hello(&mut self) -> Result<String, String> {
            Ok("text_delta,snapshot_parts".to_string())
        }
        fn now_ms(&self) -> u64 {
            self.now
        }
    }

    /// What `run` says about each scenario against a provider with `broken`.
    fn report(broken: Broken) -> HashMap<&'static str, Outcome> {
        let mut fake = Fake::new(broken);
        run(&mut fake).into_iter().map(|o| (o.name, o)).collect()
    }

    const MINE: [&str; 7] = [HELLO, APPLY, PRESS, LATE, UNKNOWN_VERB, SECURE, TEXT];

    #[test]
    fn a_provider_that_follows_the_rules_passes_the_scenarios_it_plays() {
        let out = report(Broken::default());
        for name in MINE {
            assert!(out[name].pass, "{name}: {}", out[name].detail);
        }
    }

    #[test]
    fn a_press_without_result_seq_fails_only_the_press_scenario() {
        let out = report(Broken {
            no_result_seq: true,
            ..Broken::default()
        });
        assert!(!out[PRESS].pass);
        assert!(
            out[PRESS].detail.contains("result_seq 0"),
            "{}",
            out[PRESS].detail
        );
        for name in MINE.into_iter().filter(|&n| n != PRESS) {
            assert!(out[name].pass, "{name}: {}", out[name].detail);
        }
    }

    #[test]
    fn a_verb_it_never_described_that_runs_fails_unknown_verb() {
        let out = report(Broken {
            runs_unknown_verbs: true,
            ..Broken::default()
        });
        assert!(!out[UNKNOWN_VERB].pass);
        assert!(
            out[UNKNOWN_VERB].detail.contains("answered done"),
            "{}",
            out[UNKNOWN_VERB].detail
        );
        for name in MINE.into_iter().filter(|&n| n != UNKNOWN_VERB) {
            assert!(out[name].pass, "{name}: {}", out[name].detail);
        }
    }

    #[test]
    fn typing_that_resends_the_whole_value_fails_text_delta_matches_value() {
        let out = report(Broken {
            typing_resends_value: true,
            ..Broken::default()
        });
        assert!(!out[TEXT].pass);
        assert!(
            out[TEXT].detail.contains("no text delta"),
            "{}",
            out[TEXT].detail
        );
        for name in MINE.into_iter().filter(|&n| n != TEXT) {
            assert!(out[name].pass, "{name}: {}", out[name].detail);
        }
    }

    #[test]
    fn a_secure_field_that_is_not_secure_fails_secure_nodes_have_no_value() {
        let out = report(Broken {
            secret_not_secure: true,
            ..Broken::default()
        });
        assert!(!out[SECURE].pass);
        assert!(
            out[SECURE].detail.contains("neither marked secure"),
            "{}",
            out[SECURE].detail
        );
        for name in MINE.into_iter().filter(|&n| n != SECURE) {
            assert!(out[name].pass, "{name}: {}", out[name].detail);
        }
    }

    #[test]
    fn a_frame_carrying_the_secrets_text_fails_the_secure_scenario() {
        // The secure scenario also fails on the secret's text in any frame
        // (Stream::ingest): a frame that carries it is caught.
        let mut fake = Fake::new(Broken::default());
        fake.stream.observed();
        fake.subscribe(true);
        fake.pump(20);
        fake.outbox.push(encode_frame(
            fake.seq + 1,
            fake.seq,
            &Body::Diff(pb::Diff {
                upserts: vec![pb::Node {
                    id: SECRET_FIELD,
                    states: Some(states::SECURE),
                    value: Some(pb::Value {
                        kind: Some(pb::value::Kind::Text(SECRET.into())),
                    }),
                    ..pb::Node::default()
                }],
                ..pb::Diff::default()
            }),
        ));
        fake.pump(20);
        assert!(fake.stream.fault(SECURE).is_err());
    }

    #[test]
    fn insert_at_counts_code_points_not_bytes() {
        assert_eq!(insert_at("ab", 0, "X"), "Xab");
        assert_eq!(insert_at("ab", 1, "X"), "aXb");
        assert_eq!(insert_at("ab", 2, "X"), "abX");
        // Past the end goes at the end.
        assert_eq!(insert_at("ab", 9, "X"), "abX");
        // One astral character (4 bytes, 2 UTF-16 units) and one two-byte one.
        assert_eq!(insert_at("a😀b", 2, "X"), "a😀Xb");
        assert_eq!(insert_at("a😀b", 1, "X"), "aX😀b");
        assert_eq!(insert_at("ünï", 1, "X"), "üXnï");
        assert_eq!(insert_at("", 0, "X"), "X");
    }

    #[test]
    fn count_of_reads_the_last_word_as_a_number() {
        assert_eq!(count_of("count 3"), Some(3));
        assert_eq!(count_of("count 0"), Some(0));
        assert_eq!(count_of("count 1200"), Some(1200));
        assert_eq!(count_of("7"), Some(7));
        assert_eq!(count_of("count"), None);
        assert_eq!(count_of("count x"), None);
        assert_eq!(count_of("count -1"), None);
        assert_eq!(count_of("count 3 "), None);
        assert_eq!(count_of(""), None);
    }
}
