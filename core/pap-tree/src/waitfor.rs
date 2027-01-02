//! Wait-for conditions (Task 28): what agentd asks the helper to wait for
//! instead of looking again and again, such as "node save is enabled" or
//! "settled for 150 ms".
//!
//! - [`parse`] reads a condition. The grammar, one condition per line:
//!   - `node <ref> <state>` and `not node <ref> <state>`, a state word of
//!     [`StateWord`]: the node is there and has (or lacks) the state;
//!   - `exists <ref>` and `gone <ref>`;
//!   - `value <ref> = "<text>"` (`\"` and `\\` inside the quotes);
//!   - `settled <ms>` and `settled <ms> in <ref>`: no busy signal and no
//!     frame for `ms` milliseconds, on the whole screen or in one window;
//!   - `pressed <ref>`: the student pressed it (not an invoke) since the
//!     wait began;
//!   - `all(<cond>, …)` and `any(<cond>, …)`.
//!
//!   A ref is what the outline writes: `save`, `[save]`, `#45`, `[#45]` (or
//!   `45`). Anything else is refused with [`CANT_WAIT`], and so is a
//!   condition longer than [`MAX_COND_BYTES`], nested deeper than
//!   [`MAX_COND_DEPTH`] or with more than [`MAX_COND_LEAVES`] parts. The
//!   refusal starts with [`CANT_WAIT`] and then says why (too long, too
//!   deep, too many parts, or the first word it couldn't read), so the
//!   model that wrote the condition can write a better one.
//! - A [`Waiter`] holds one condition and its timeout. Its caller checks it
//!   on every applied frame (and at [`Waiter::wake_at`], for what time alone
//!   changes); the first check that finds it true, or past the timeout,
//!   returns the outcome, and no check returns anything after that, so the
//!   waiting side is woken once.
//! - A [`WaitView`] is what a waiter reads: one [`Mirror`] (one stream), or
//!   the helper's view of many apps' trees, whose ids and keys are the
//!   desktop tree's.
//! - The stage 4 benchmark (Task 30): a true outcome carries an
//!   [`IdleMark`] when an app's last idle frame carried the test stamp
//!   (`Settle.test_sent_unix_us`, test builds only), so agentd can time
//!   its wake from the app's idle frame.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::mirror::{Applied, Mirror};
use crate::node::{Node, NodeValue, States};
use crate::outline::{quoted, usable_key};

/// What a condition the grammar doesn't have is refused with. The refusal
/// starts with this, and a short reason follows (see [`parse`]); compare with
/// `starts_with`, not `==`.
pub const CANT_WAIT: &str = "I can't wait for that.";
/// The longest condition read.
pub const MAX_COND_BYTES: usize = 1024;
/// How deep `all(...)` and `any(...)` may nest.
pub const MAX_COND_DEPTH: usize = 4;
/// The most simple conditions one condition holds.
pub const MAX_COND_LEAVES: usize = 16;

/// The states a `node` condition names, in the outline's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateWord {
    Enabled,
    Focused,
    Selected,
    Checked,
    Expanded,
    Busy,
    Offscreen,
    Required,
    Invalid,
}

impl StateWord {
    pub const ALL: [StateWord; 9] = [
        StateWord::Enabled,
        StateWord::Focused,
        StateWord::Selected,
        StateWord::Checked,
        StateWord::Expanded,
        StateWord::Busy,
        StateWord::Offscreen,
        StateWord::Required,
        StateWord::Invalid,
    ];

    pub fn word(self) -> &'static str {
        match self {
            StateWord::Enabled => "enabled",
            StateWord::Focused => "focused",
            StateWord::Selected => "selected",
            StateWord::Checked => "checked",
            StateWord::Expanded => "expanded",
            StateWord::Busy => "busy",
            StateWord::Offscreen => "offscreen",
            StateWord::Required => "required",
            StateWord::Invalid => "invalid",
        }
    }

    pub fn from_word(w: &str) -> Option<StateWord> {
        StateWord::ALL
            .into_iter()
            .find(|s| s.word().eq_ignore_ascii_case(w))
    }

    pub fn bit(self) -> States {
        match self {
            StateWord::Enabled => States::ENABLED,
            StateWord::Focused => States::FOCUSED,
            StateWord::Selected => States::SELECTED,
            StateWord::Checked => States::CHECKED,
            StateWord::Expanded => States::EXPANDED,
            StateWord::Busy => States::BUSY,
            StateWord::Offscreen => States::OFFSCREEN,
            StateWord::Required => States::REQUIRED,
            StateWord::Invalid => States::INVALID,
        }
    }
}

/// One condition. Refs are kept in one form: `#<id>` for an id, else the
/// key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cond {
    Node {
        r: String,
        state: StateWord,
        negate: bool,
    },
    Exists(String),
    Gone(String),
    ValueIs(String, String),
    Settled {
        ms: u32,
        window: Option<String>,
    },
    Pressed(String),
    All(Vec<Cond>),
    Any(Vec<Cond>),
}

impl Cond {
    /// True when it waits for the student's own action (a `pressed` part):
    /// their mouse and keyboard are then expected, not an interruption.
    pub fn waits_for_the_student(&self) -> bool {
        match self {
            Cond::Pressed(_) => true,
            Cond::All(cs) | Cond::Any(cs) => cs.iter().any(Cond::waits_for_the_student),
            _ => false,
        }
    }

    /// Every `pressed` ref.
    pub fn pressed_refs(&self) -> Vec<&str> {
        let mut out = Vec::new();
        collect_pressed(self, &mut |r| out.push(r));
        out
    }

    /// Every ref the condition names, windows included.
    pub fn refs(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.each_ref(&mut |r| out.push(r));
        out
    }

    fn each_ref<'a>(&'a self, f: &mut impl FnMut(&'a str)) {
        match self {
            Cond::Node { r, .. }
            | Cond::Exists(r)
            | Cond::Gone(r)
            | Cond::ValueIs(r, _)
            | Cond::Pressed(r) => f(r),
            Cond::Settled { window, .. } => {
                if let Some(w) = window {
                    f(w);
                }
            }
            Cond::All(cs) | Cond::Any(cs) => cs.iter().for_each(|c| c.each_ref(f)),
        }
    }
}

/// The id a ref names, for an `#<id>` ref; None for a key.
pub fn ref_id(r: &str) -> Option<u64> {
    r.strip_prefix('#')?.parse().ok()
}

/// How a wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitOutcome {
    /// The condition was true this long after the wait began. `idle` is
    /// the stage 4 benchmark's mark, from test builds of apps only.
    True {
        after_ms: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idle: Option<IdleMark>,
    },
    TimedOut,
    /// The student pressed Stop (the helper's bar) during the wait.
    Stopped,
    /// The student paused, or used the mouse or keyboard, during a wait
    /// that wasn't waiting for them.
    Interrupted,
}

/// The newest idle frame with the test stamp that the waiter saw (Task 30),
/// on a true outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdleMark {
    /// When the app sent it: `Settle.test_sent_unix_us`, microseconds since
    /// the Unix epoch, by the app's clock (the same machine's).
    pub at_us: u64,
    /// From when the waiter saw it to the last change before the screen
    /// settled (the app's idle to stable). None when the frame came before
    /// the wait began, or the condition has no `settled` part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_ms: Option<u32>,
}

// ---- the grammar ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Text(String),
    Open,
    Close,
    Comma,
    Equals,
}

fn tokens(s: &str) -> Option<Vec<Tok>> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '(' | ')' | ',' | '=' => {
                chars.next();
                out.push(match c {
                    '(' => Tok::Open,
                    ')' => Tok::Close,
                    ',' => Tok::Comma,
                    _ => Tok::Equals,
                });
            }
            '"' => {
                chars.next();
                let mut text = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\') => text.push(c),
                            _ => return None,
                        },
                        c => text.push(c),
                    }
                }
                out.push(Tok::Text(text));
            }
            _ => {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, '(' | ')' | ',' | '=' | '"') {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                out.push(Tok::Word(word));
            }
        }
    }
    Some(out)
}

/// The longest word of a condition that a refusal repeats.
const WORD_SHOWN: usize = 24;

struct Parser {
    toks: Vec<Tok>,
    at: usize,
    leaves: usize,
    /// Why it stopped: the first thing that went wrong.
    why: Option<String>,
}

impl Parser {
    /// Stops for `why` (the first reason is the one kept).
    fn stop<T>(&mut self, why: String) -> Option<T> {
        self.why.get_or_insert(why);
        None
    }

    /// Stops because `shown` can't be read here. What it quotes came from an
    /// app or a model, so it is cut short and quoted as outline names are.
    fn cant_read<T>(&mut self, shown: &str) -> Option<T> {
        let mut q = String::new();
        quoted(&mut q, shown, WORD_SHOWN);
        self.stop(format!("I couldn't read {q}."))
    }

    fn take(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        if t.is_none() {
            return self.stop("It ends too soon: is a \")\" or a part missing?".into());
        }
        t
    }

    /// The token as it was written, for a refusal.
    fn written(t: &Tok) -> String {
        match t {
            Tok::Word(w) => w.clone(),
            Tok::Text(t) => t.clone(),
            Tok::Open => "(".into(),
            Tok::Close => ")".into(),
            Tok::Comma => ",".into(),
            Tok::Equals => "=".into(),
        }
    }

    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn word(&mut self) -> Option<String> {
        match self.take()? {
            Tok::Word(w) => Some(w),
            other => self.cant_read(&Parser::written(&other)),
        }
    }

    fn keyword(&mut self) -> Option<String> {
        self.word().map(|w| w.to_ascii_lowercase())
    }

    fn reference(&mut self) -> Option<String> {
        let w = self.word()?;
        match canonical_ref(&w) {
            Some(r) => Some(r),
            None => self.cant_read(&w),
        }
    }

    fn cond(&mut self, depth: usize) -> Option<Cond> {
        let kw = self.keyword()?;
        if kw == "all" || kw == "any" {
            if depth >= MAX_COND_DEPTH {
                return self.stop("It nests all(...) and any(...) too deeply.".into());
            }
            let open = self.take()?;
            if open != Tok::Open {
                return self.cant_read(&Parser::written(&open));
            }
            let mut parts = vec![self.cond(depth + 1)?];
            loop {
                match self.take()? {
                    Tok::Comma => parts.push(self.cond(depth + 1)?),
                    Tok::Close => break,
                    other => return self.cant_read(&Parser::written(&other)),
                }
            }
            return Some(if kw == "all" {
                Cond::All(parts)
            } else {
                Cond::Any(parts)
            });
        }
        self.leaves += 1;
        if self.leaves > MAX_COND_LEAVES {
            return self.stop("It has too many parts.".into());
        }
        let (kw, negate) = if kw == "not" {
            (self.keyword()?, true)
        } else {
            (kw, false)
        };
        if negate && kw != "node" {
            return self.stop("\"not\" only goes with \"node\".".into());
        }
        Some(match kw.as_str() {
            "node" => {
                let r = self.reference()?;
                let word = self.word()?;
                let Some(state) = StateWord::from_word(&word) else {
                    return self.cant_read(&word);
                };
                Cond::Node { r, state, negate }
            }
            "exists" => Cond::Exists(self.reference()?),
            "gone" => Cond::Gone(self.reference()?),
            "pressed" => Cond::Pressed(self.reference()?),
            "value" => {
                let r = self.reference()?;
                let equals = self.take()?;
                if equals != Tok::Equals {
                    return self.cant_read(&Parser::written(&equals));
                }
                match self.take()? {
                    Tok::Text(t) => Cond::ValueIs(r, t),
                    other => return self.cant_read(&Parser::written(&other)),
                }
            }
            "settled" => {
                let word = self.word()?;
                let Some(ms) = millis(&word) else {
                    return self.cant_read(&word);
                };
                let window = match self.peek() {
                    Some(Tok::Word(w)) if w.eq_ignore_ascii_case("in") => {
                        self.take();
                        Some(self.reference()?)
                    }
                    _ => None,
                };
                Cond::Settled { ms, window }
            }
            _ => return self.cant_read(&kw),
        })
    }
}

/// `150` or `150ms`.
fn millis(w: &str) -> Option<u32> {
    let digits = w
        .strip_suffix("ms")
        .or_else(|| w.strip_suffix("MS"))
        .unwrap_or(w);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// A ref as the outline writes it, in one form: `#<id>` or a key the
/// outline would use as a ref.
fn canonical_ref(w: &str) -> Option<String> {
    let w = w
        .strip_prefix('[')
        .and_then(|w| w.strip_suffix(']'))
        .unwrap_or(w);
    let digits = w.strip_prefix('#').unwrap_or(w);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        let id: u64 = digits.parse().ok()?;
        return Some(format!("#{id}"));
    }
    usable_key(w).then(|| w.to_string())
}

/// Reads a condition (see the module docs). Anything else is refused with
/// [`CANT_WAIT`].
pub fn parse(s: &str) -> Result<Cond, String> {
    let refuse = |why: &str| format!("{CANT_WAIT} {why}");
    if s.len() > MAX_COND_BYTES {
        return Err(refuse("It is too long."));
    }
    let Some(toks) = tokens(s) else {
        return Err(refuse(
            "A quote isn't closed, or a backslash is followed by something I can't read.",
        ));
    };
    let mut p = Parser {
        toks,
        at: 0,
        leaves: 0,
        why: None,
    };
    let Some(c) = p.cond(0) else {
        return Err(refuse(
            p.why.as_deref().unwrap_or("It isn't a condition I know."),
        ));
    };
    if let Some(extra) = p.toks.get(p.at).cloned() {
        let mut q = String::new();
        quoted(&mut q, &Parser::written(&extra), WORD_SHOWN);
        return Err(refuse(&format!("I couldn't read {q} after the end.")));
    }
    Ok(c)
}

// ---- what a waiter reads ----------------------------------------------------

/// What a ref names now.
#[derive(Debug, Clone, Copy)]
pub enum Found<'a> {
    /// No node.
    None,
    /// One node, and whether its value may be compared (never a secure
    /// node's, nor one of an app whose text may not be read).
    One { node: &'a Node, text: bool },
    /// A key more than one node has: it names none of them.
    Many,
}

/// What a [`Waiter`] reads: one stream's mirror, or the helper's view of
/// every app's tree (its ids and keys the desktop tree's).
pub trait WaitView {
    /// The node `r` (`#<id>` or a key) names now.
    fn find(&self, r: &str) -> Found<'_>;
    /// Whether the app is busy (its last settle frame, or a busy window):
    /// on the whole screen, or in the window `window` names.
    fn busy(&self, window: Option<&str>) -> bool;
    /// A number that changes whenever a frame is applied, on the whole
    /// screen or in the window `window` names.
    fn frames(&self, window: Option<&str>) -> u64;
    /// The newest test stamp of an app's last idle frame
    /// ([`Mirror::idle_stamp`]) on the whole screen; None when no app's
    /// last settle frame carried one.
    fn idle_stamp(&self) -> Option<u64> {
        None
    }
}

impl WaitView for Mirror {
    fn find(&self, r: &str) -> Found<'_> {
        let text = |n: &Node| !n.is_secure();
        if let Some(id) = ref_id(r) {
            return match self.node(id) {
                Some(node) => Found::One {
                    node,
                    text: text(node),
                },
                None => Found::None,
            };
        }
        let mut found = Found::None;
        for n in self.iter().filter(|n| n.key.as_deref() == Some(r)) {
            if matches!(found, Found::One { .. }) {
                return Found::Many;
            }
            found = Found::One {
                node: n,
                text: text(n),
            };
        }
        found
    }

    fn busy(&self, window: Option<&str>) -> bool {
        let busy = |n: Option<&Node>| n.is_some_and(|n| n.states.contains(States::BUSY));
        Mirror::busy(self)
            || match window {
                None => busy(self.root()),
                Some(w) => match self.find(w) {
                    Found::One { node, .. } => busy(Some(node)),
                    _ => false,
                },
            }
    }

    /// One stream: every frame counts, whatever window it changed.
    fn frames(&self, _window: Option<&str>) -> u64 {
        self.seq()
    }

    /// Test builds only: built without test hooks, a waiter never sees a
    /// stamp (ADR-0038).
    fn idle_stamp(&self) -> Option<u64> {
        if !cfg!(feature = "test-hooks") {
            return None;
        }
        Mirror::idle_stamp(self)
    }
}

// ---- the waiter -------------------------------------------------------------

/// One `settled` part's clock.
#[derive(Debug, Clone)]
struct Settle {
    ms: u32,
    /// What [`WaitView::frames`] said at the last check.
    frames: Option<u64>,
    busy: bool,
    /// No frame and not busy since then.
    quiet_since: Instant,
}

/// One condition being waited for (see the module docs).
#[derive(Debug, Clone)]
pub struct Waiter {
    cond: Cond,
    began: Instant,
    deadline: Instant,
    /// One clock for each `settled` part, in the order they are written.
    settles: Vec<Settle>,
    /// The `pressed` refs the student has pressed since it began.
    pressed: HashSet<String>,
    /// The newest idle stamp ([`WaitView::idle_stamp`]) at the last check,
    /// and when a check first saw it if that was after the first check.
    idle: Option<u64>,
    idle_seen: Option<Instant>,
    checked: bool,
    done: bool,
}

impl Waiter {
    /// Waits for `cond` from `now`, for at most `timeout`.
    pub fn new(cond: Cond, timeout: Duration, now: Instant) -> Waiter {
        let mut settles = Vec::new();
        collect_settles(&cond, &mut |ms| {
            settles.push(Settle {
                ms,
                frames: None,
                busy: false,
                quiet_since: now,
            })
        });
        Waiter {
            cond,
            began: now,
            deadline: now + timeout,
            settles,
            pressed: HashSet::new(),
            idle: None,
            idle_seen: None,
            checked: false,
            done: false,
        }
    }

    pub fn cond(&self) -> &Cond {
        &self.cond
    }

    /// True once a check has returned the outcome.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The frame `a` was applied to `m`: its activations count.
    pub fn applied(&mut self, m: &Mirror, a: &Applied) {
        for &(node, by_user) in &a.activations {
            self.activated(m, node, by_user);
        }
    }

    /// Node `node` of `m` was activated; by the student when `by_user`. An
    /// invoke's press (the agent's own) never counts.
    pub fn activated(&mut self, m: &Mirror, node: u64, by_user: bool) {
        if !by_user {
            return;
        }
        let key = m.node(node).and_then(|n| n.key.clone());
        let id = format!("#{node}");
        self.pressed_where(|r| r == id || key.as_deref() == Some(r));
    }

    /// The student pressed a node; `names` says whether a ref names it.
    /// Every `pressed` part whose ref does is true from now on.
    pub fn pressed_where(&mut self, names: impl Fn(&str) -> bool) {
        let mut hit = Vec::new();
        collect_pressed(&self.cond, &mut |r| {
            if names(r) {
                hit.push(r.to_string());
            }
        });
        self.pressed.extend(hit);
    }

    /// The outcome, once: when the condition is true in `m` at `now`, or
    /// `now` is past the timeout. None before, and always after.
    pub fn check(&mut self, m: &Mirror, now: Instant) -> Option<WaitOutcome> {
        self.check_view(m, now)
    }

    /// As [`Waiter::check`], on any view.
    pub fn check_view(&mut self, v: &dyn WaitView, now: Instant) -> Option<WaitOutcome> {
        if self.done {
            return None;
        }
        let mut settles = std::mem::take(&mut self.settles);
        let mut next = 0;
        let cond = self.cond.clone();
        let truth = eval(&cond, v, now, &mut settles, &mut next, &self.pressed);
        self.settles = settles;
        let stamp = v.idle_stamp();
        if stamp != self.idle {
            // One the first check finds came before the wait.
            self.idle_seen = if self.checked { Some(now) } else { None };
            self.idle = stamp;
        }
        self.checked = true;
        let outcome = if truth {
            let ms = now.saturating_duration_since(self.began).as_millis();
            WaitOutcome::True {
                after_ms: u32::try_from(ms).unwrap_or(u32::MAX),
                idle: self.idle_mark(),
            }
        } else if now >= self.deadline {
            WaitOutcome::TimedOut
        } else {
            return None;
        };
        self.done = true;
        Some(outcome)
    }

    /// The newest stamped idle frame, and how long after the waiter saw it
    /// the screen last changed: the latest of the `settled` parts' quiet
    /// starts (each part's quiet starts with the frame itself).
    fn idle_mark(&self) -> Option<IdleMark> {
        let at_us = self.idle?;
        let stable = self.settles.iter().map(|s| s.quiet_since).max();
        let stable_ms = match (self.idle_seen, stable) {
            (Some(seen), Some(quiet)) => {
                let ms = quiet.saturating_duration_since(seen).as_millis();
                Some(u32::try_from(ms).unwrap_or(u32::MAX))
            }
            _ => None,
        };
        Some(IdleMark { at_us, stable_ms })
    }

    /// When to check again if no frame comes before: the timeout, or the
    /// first time a quiet `settled` part comes true, whichever is first.
    pub fn wake_at(&self, now: Instant) -> Instant {
        self.settles
            .iter()
            .filter(|s| !s.busy)
            .map(|s| s.quiet_since + Duration::from_millis(u64::from(s.ms)))
            .filter(|t| *t > now)
            .fold(self.deadline, Instant::min)
    }
}

fn collect_settles(c: &Cond, f: &mut impl FnMut(u32)) {
    match c {
        Cond::Settled { ms, .. } => f(*ms),
        Cond::All(cs) | Cond::Any(cs) => cs.iter().for_each(|c| collect_settles(c, f)),
        _ => {}
    }
}

fn collect_pressed<'a>(c: &'a Cond, f: &mut impl FnMut(&'a str)) {
    match c {
        Cond::Pressed(r) => f(r),
        Cond::All(cs) | Cond::Any(cs) => cs.iter().for_each(|c| collect_pressed(c, f)),
        _ => {}
    }
}

/// Whether `c` holds. Every part is looked at, `all` and `any` too, so
/// each `settled` clock sees every check.
fn eval(
    c: &Cond,
    v: &dyn WaitView,
    now: Instant,
    settles: &mut [Settle],
    next: &mut usize,
    pressed: &HashSet<String>,
) -> bool {
    match c {
        Cond::Node { r, state, negate } => match v.find(r) {
            Found::One { node, .. } => node.states.contains(state.bit()) != *negate,
            _ => false,
        },
        Cond::Exists(r) => !matches!(v.find(r), Found::None),
        Cond::Gone(r) => matches!(v.find(r), Found::None),
        Cond::ValueIs(r, want) => match v.find(r) {
            Found::One { node, text: true } => value_is(node, want),
            _ => false,
        },
        Cond::Pressed(r) => pressed.contains(r),
        Cond::Settled { window, .. } => {
            let Some(s) = settles.get_mut(*next) else {
                return false;
            };
            *next += 1;
            let w = window.as_deref();
            let frames = v.frames(w);
            let busy = v.busy(w);
            // A frame, busy now, or just stopped being: quiet from now.
            if s.frames.is_some_and(|f| f != frames) || busy || s.busy {
                s.quiet_since = now;
            }
            s.frames = Some(frames);
            s.busy = busy;
            !busy
                && now.saturating_duration_since(s.quiet_since)
                    >= Duration::from_millis(u64::from(s.ms))
        }
        Cond::All(cs) => cs
            .iter()
            .map(|c| eval(c, v, now, settles, next, pressed))
            .fold(true, |a, b| a & b),
        Cond::Any(cs) => cs
            .iter()
            .map(|c| eval(c, v, now, settles, next, pressed))
            .fold(false, |a, b| a | b),
    }
}

/// A text value equal to `want`, or a number equal to it read as one.
fn value_is(n: &Node, want: &str) -> bool {
    match &n.value {
        Some(NodeValue::Text(t)) => t == want,
        Some(NodeValue::Number(x)) => want.trim().parse::<f64>().is_ok_and(|w| w == *x),
        None => false,
    }
}
