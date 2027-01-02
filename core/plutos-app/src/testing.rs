//! Runs an app's backend without a window, on the host's path: a raw
//! message is routed, the host's own calls get the host's simplest answers,
//! and the app's calls go to the app. Events the app sends are kept.
//!
//! [`call_rule_problems`] checks an app's `Call` type against the rules every
//! call keeps; each app's tests assert it is empty.

use std::any::TypeId;
use std::cell::RefCell;
use std::collections::HashSet;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ts_rs::{Config, TS, TypeVisitor};

use crate::call::{App, DynApp, erase};
use crate::ctx::{AppCtx, Host, Secret, SecretAsk, SecretFuture};
use crate::route::{MAX_CALL_BYTES, Target, route};

/// How long one call may wait before the test fails, unless
/// [`Harness::with_time_limit`] says otherwise.
const CALL_LIMIT: Duration = Duration::from_secs(30);

pub struct Harness {
    app: Box<dyn DynApp>,
    owns: &'static [&'static str],
    ctx: AppCtx,
    events: Rc<Events>,
    limit: Duration,
}

#[derive(Default)]
struct Events {
    sent: RefCell<Vec<(String, Value)>>,
    /// What the desktop's prompt answers; `None`: cancelled.
    secret: RefCell<Option<String>>,
    asked: RefCell<Vec<SecretAsk>>,
}

impl Host for Events {
    fn emit(&self, event: &str, data: Value) {
        self.sent.borrow_mut().push((event.to_string(), data));
    }

    fn ask_secret(&self, ask: SecretAsk) -> SecretFuture {
        self.asked.borrow_mut().push(ask);
        let answer = self.secret.borrow().as_deref().map(Secret::new);
        Box::pin(async move { answer })
    }
}

impl Harness {
    /// `app`, answering the namespaces `owns`, in window 1.
    pub fn new<A: App>(app: A, owns: &'static [&'static str]) -> Harness {
        let events = Rc::new(Events::default());
        Harness {
            app: erase(app),
            owns,
            ctx: AppCtx::new(1, events.clone()),
            events,
            limit: CALL_LIMIT,
        }
    }

    /// The same harness, giving each call at most `limit` (30 seconds unless
    /// set).
    pub fn with_time_limit(self, limit: Duration) -> Harness {
        Harness { limit, ..self }
    }

    /// Sends one raw message as the page would and returns the reply as the
    /// host sends it: `{"id": …, "ok": …, "err": …}`, with `ok` null on a
    /// refusal and `err` null on success.
    ///
    /// `app_ready` is answered `{"state": null}` after the app's
    /// `starting`; any other shared call is answered null, unchecked (the
    /// host's own decoder is not here).
    ///
    /// # Panics
    ///
    /// When the app's answer isn't ready within the limit: it waits for
    /// something that isn't running here, such as a GLib main loop. (Code
    /// that blocks the thread, instead of awaiting, can't be stopped.)
    pub fn call(&self, raw: &str) -> Value {
        let routed = match route(raw, self.owns) {
            Ok(r) => r,
            Err(e) => return reply(id_of(raw), Err(e.words())),
        };
        let answer = match routed.target {
            Target::Shared => {
                let is_ready = serde_json::from_str::<Value>(raw)
                    .is_ok_and(|v| v["body"]["call"] == "app_ready");
                if is_ready {
                    self.app.starting();
                    Ok(json!({ "state": null }))
                } else {
                    Ok(Value::Null)
                }
            }
            Target::Own { ns, body } => match self.app.call(ns, &body, &self.ctx) {
                Ok(running) => block_on(running, self.limit).unwrap_or_else(|| {
                    panic!(
                        "{} had no answer after {:?}: it waits for something that isn't running in this test",
                        body["call"], self.limit
                    )
                }),
                Err(e) => Err(e.words()),
            },
        };
        reply(routed.id, answer)
    }

    /// What the host does when a window closes (`closing_last`: the last
    /// one) or the app is hidden (`false`).
    pub fn flush(&self, closing_last: bool) {
        self.app.flush(closing_last);
    }

    /// The app is launched again with `launch` (what its `parse_launch`
    /// made of the flags) while its page listens.
    pub fn launched_again(&self, launch: Value) {
        self.app.launched_again(launch, &self.ctx);
    }

    /// The tabs its window's own top shows.
    pub fn top_tabs(&self) -> &'static [&'static str] {
        self.app.top_tabs()
    }

    /// Every event the app has sent so far, oldest first.
    pub fn events(&self) -> Vec<(String, Value)> {
        self.events.sent.borrow().clone()
    }

    /// What the desktop's password prompt answers from now on, as if the
    /// person typed it; `None` (the default) is Cancel.
    pub fn answer_secrets(&self, secret: Option<&str>) {
        *self.events.secret.borrow_mut() = secret.map(str::to_owned);
    }

    /// Every time the app asked for a secret, oldest first.
    pub fn secret_asks(&self) -> Vec<SecretAsk> {
        self.events.asked.borrow().clone()
    }
}

/// The reply as `pikko_bridge::Reply` serializes it.
fn reply(id: u32, answer: Result<Value, String>) -> Value {
    match answer {
        Ok(ok) => json!({ "id": id, "ok": ok, "err": null }),
        Err(err) => json!({ "id": id, "ok": null, "err": err }),
    }
}

/// The id a refused message is answered with, as the host finds it: 0 when
/// the message is too large to read or has none.
fn id_of(raw: &str) -> u32 {
    if raw.len() > MAX_CALL_BYTES {
        return 0;
    }
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("id").and_then(Value::as_u64))
        .and_then(|id| u32::try_from(id).ok())
        .unwrap_or(0)
}

struct NoWake;

impl Wake for NoWake {
    fn wake(self: Arc<Self>) {}
}

/// Runs `f` to the end on this thread, polling until it is ready; `None`
/// when it isn't within `limit`.
fn block_on<F: Future>(f: F, limit: Duration) -> Option<F::Output> {
    let waker = Waker::from(Arc::new(NoWake));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    let started = Instant::now();
    loop {
        if let Poll::Ready(out) = f.as_mut().poll(&mut cx) {
            return Some(out);
        }
        if started.elapsed() >= limit {
            return None;
        }
        std::thread::yield_now();
    }
}

/// Where a `Call` type breaks the rules every call keeps (see
/// [`crate::call`]), as far as its type shows: a field whose name says it is
/// a command, program, path, URL or secret, and any f32 or f64 (integers
/// only). Every type it reaches is looked at. Empty when it keeps them.
pub fn call_rule_problems<C: TS + 'static>() -> Vec<String> {
    let cfg = Config::new();
    let mut walk = Walk {
        cfg: &cfg,
        seen: HashSet::new(),
        problems: Vec::new(),
    };
    walk.visit::<C>();
    walk.problems
}

struct Walk<'a> {
    cfg: &'a Config,
    seen: HashSet<TypeId>,
    problems: Vec<String>,
}

impl TypeVisitor for Walk<'_> {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        let id = TypeId::of::<T>();
        if !self.seen.insert(id) {
            return;
        }
        if id == TypeId::of::<f32>() || id == TypeId::of::<f64>() {
            self.problems.push(format!(
                "a call carries an {}: integers only",
                std::any::type_name::<T>()
            ));
        }
        let ty = T::name(self.cfg);
        for field in field_names(&T::inline(self.cfg)) {
            if names_a_destination(&field) {
                self.problems.push(format!(
                    "{ty} has a field named `{field}`: files are tokens, and no call names a command, program, path or URL"
                ));
            }
            if names_a_secret(&field) {
                self.problems.push(format!(
                    "{ty} has a field named `{field}`: no call carries a secret"
                ));
            }
        }
        T::visit_dependencies(self);
        T::visit_generics(self);
    }
}

/// The bridge's list (pikko-app-bridge's `no_call_takes_a_path_or_command`).
fn names_a_destination(name: &str) -> bool {
    const NAMES: [&str; 9] = [
        "path", "cmd", "command", "url", "argv", "uri", "exec", "program", "script",
    ];
    const SUFFIXES: [&str; 5] = ["_path", "_cmd", "_command", "_url", "_uri"];
    let n = name.to_ascii_lowercase();
    NAMES.contains(&n.as_str()) || SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// The bridge's list. A bare `key` is a storage or shortcut name, never a
/// secret: a cloud key is typed in the shell's own field, never in a page.
fn names_a_secret(name: &str) -> bool {
    if name == "key" {
        return false;
    }
    const NAMES: [&str; 5] = ["password", "passphrase", "psk", "secret", "key"];
    const SUFFIXES: [&str; 3] = ["_key", "_secret", "_password"];
    let n = name.to_ascii_lowercase();
    NAMES.contains(&n.as_str()) || SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// The names written as `name:`, `name?:` or `"name":` in TypeScript text.
fn field_names(ts: &str) -> Vec<String> {
    let bytes = ts.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !word(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && word(bytes[i]) {
            i += 1;
        }
        let mut j = i;
        if bytes.get(j) == Some(&b'"') {
            j += 1;
        }
        if bytes.get(j) == Some(&b'?') {
            j += 1;
        }
        while bytes.get(j) == Some(&b' ') {
            j += 1;
        }
        if bytes.get(j) == Some(&b':') {
            out.push(ts[start..i].to_owned());
        }
    }
    out
}
