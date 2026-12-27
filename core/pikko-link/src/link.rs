//! The link service itself: relay rooms, handshakes, per-phone sessions, the
//! allow-list in front of agentd, questions, pairing and revoking.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use pikko_agent::asker::clean_name;
use pikko_agent::ipc::{PendingQuestion, Request, Response};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::agent::Agent;
use crate::allow::{Level, Vetted, vet};
use crate::frame::{self, Frame, Joined, Reassembler};
use crate::noise::{self, Channel, PROTOCOL};
use crate::questions::Questions;
use crate::store::{Phone, Store, hex, random_bytes32, random_hex16, unhex16};

/// Whether this computer sends notifications, as `hello` tells the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushMode {
    /// Through the push service at this address.
    On(String),
    /// The person turned them off (`link-push` holds `off`).
    Off,
    /// No push service is set up.
    Unavailable,
}

impl PushMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            PushMode::On(_) => "on",
            PushMode::Off => "off",
            PushMode::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Where the relay is, `ws://host:port` or `wss://host`, no trailing slash.
    pub relay_url: String,
    pub agentd_socket: PathBuf,
    /// Shown to the phone (hello and pairing).
    pub computer_name: String,
    pub question_ttl: Duration,
    pub requests_per_minute: usize,
    pub max_in_flight: usize,
    /// How long a QR is good for.
    pub pair_valid: Duration,
    /// How long the person has to tap Allow once the phones have shaken hands.
    pub pair_allow_wait: Duration,
    pub pair_attempts: u32,
    /// Notifications: told to every phone in `hello`.
    pub push: PushMode,
}

impl Config {
    pub fn new(relay_url: String, agentd_socket: PathBuf) -> Self {
        Config {
            relay_url: relay_url.trim_end_matches('/').to_string(),
            agentd_socket,
            computer_name: "This computer".into(),
            question_ttl: crate::questions::TTL,
            requests_per_minute: 20,
            max_in_flight: 4,
            pair_valid: Duration::from_secs(5 * 60),
            pair_allow_wait: Duration::from_secs(2 * 60),
            pair_attempts: 5,
            push: PushMode::Unavailable,
        }
    }
}

/// What the person sees while pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairStatus {
    Idle,
    /// The QR is up and nobody has used it.
    Waiting {
        expires_in: Duration,
    },
    /// A phone shook hands: show its name and this code, wait for Allow.
    Request {
        name: String,
        code: String,
        expires_in: Duration,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairInfo {
    pub room: String,
    /// `v=1&r=..&k=..&s=..&u=..`, for after the `#` of the QR's link.
    pub fragment: String,
    pub expires_in: Duration,
}

enum Decision {
    Allow,
    Deny,
}

struct Pairing {
    id: u64,
    expires: Instant,
    request: Option<(String, String, Instant)>,
    decide: mpsc::UnboundedSender<Decision>,
    cancel: watch::Sender<bool>,
}

struct Room {
    cancel: watch::Sender<bool>,
}

struct Inner {
    cfg: Config,
    store: Store,
    agent: Agent,
    questions: Mutex<Questions>,
    events: broadcast::Sender<Value>,
    rooms: Mutex<HashMap<String, Room>>,
    pairing: Mutex<Option<Pairing>>,
    /// Ids of the phones with a live, encrypted connection now.
    connected: Mutex<std::collections::HashSet<String>>,
    /// When each phone last said its app was in front (`presence`). In
    /// memory only: a restart forgets it, which only means a push too many.
    visible: Mutex<HashMap<String, Instant>>,
    next_pairing: std::sync::atomic::AtomicU64,
    shutdown: watch::Sender<bool>,
}

/// The running link. Cloning shares it.
#[derive(Clone)]
pub struct Link {
    inner: Arc<Inner>,
}

type Out = Value;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn refused(id: Option<u64>, why: &str) -> Out {
    json!({"id": id, "refused": why})
}

/// A link message was taken. Only a message with an `id` gets an answer.
fn ok_reply(id: Option<u64>) -> Flow {
    match id {
        Some(id) => Flow::Reply(json!({"id": id, "ok": true})),
        None => Flow::Continue,
    }
}

fn where_json(p: Option<pikko_agent::ipc::Where>) -> Value {
    serde_json::to_value(p).unwrap_or(Value::Null)
}

impl Link {
    /// Opens the state and starts everything: one room per paired phone, the
    /// agentd watcher. Nothing is reachable from a phone until a phone that
    /// the person allowed connects to its own room.
    pub fn start(cfg: Config, store: Store) -> Link {
        let (events, _) = broadcast::channel(256);
        let (shutdown, _) = watch::channel(false);
        let link = Link {
            inner: Arc::new(Inner {
                agent: Agent::new(cfg.agentd_socket.clone()),
                questions: Mutex::new(Questions::new(cfg.question_ttl)),
                cfg,
                store,
                events,
                rooms: Mutex::new(HashMap::new()),
                pairing: Mutex::new(None),
                connected: Mutex::new(std::collections::HashSet::new()),
                visible: Mutex::new(HashMap::new()),
                next_pairing: std::sync::atomic::AtomicU64::new(1),
                shutdown,
            }),
        };
        for p in link.inner.store.phones() {
            link.spawn_phone_room(&p, None);
        }
        let l = link.clone();
        tokio::spawn(async move { l.watch_agent().await });
        let l = link.clone();
        tokio::spawn(async move { l.sweep_loop().await });
        link
    }

    /// Closes every room and stops. Nothing listens afterwards.
    pub fn shutdown(&self) {
        let _ = self.inner.shutdown.send(true);
        for (_, r) in lock(&self.inner.rooms).drain() {
            let _ = r.cancel.send(true);
        }
        if let Some(p) = lock(&self.inner.pairing).take() {
            let _ = p.cancel.send(true);
        }
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    // ---------------------------------------------------------- the person's doors

    /// Starts pairing: a new QR. Any earlier one is dead.
    pub async fn pair_start(&self) -> Result<PairInfo, &'static str> {
        let i = &self.inner;
        if let Some(old) = lock(&i.pairing).take() {
            let _ = old.cancel.send(true);
        }
        let room = unhex16(&random_hex16()).expect("16 bytes");
        let secret = random_bytes32();
        // The QR is only shown once the computer is already in the room.
        let ws =
            match tokio::time::timeout(Duration::from_secs(10), self.connect(&hex(&room))).await {
                Ok(Some(ws)) => ws,
                _ => return Err("I couldn't reach the relay, so I can't pair a phone right now."),
            };
        let (decide, decide_rx) = mpsc::unbounded_channel();
        let (cancel, cancel_rx) = watch::channel(false);
        let id = i
            .next_pairing
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let expires = Instant::now() + i.cfg.pair_valid;
        *lock(&i.pairing) = Some(Pairing {
            id,
            expires,
            request: None,
            decide,
            cancel,
        });
        let link = self.clone();
        tokio::spawn(async move {
            link.pairing_room(id, room, secret, ws, decide_rx, cancel_rx)
                .await
        });
        let relay = &i.cfg.relay_url;
        let fragment = format!(
            "v=1&r={}&k={}&s={}&u={}",
            hex(&room),
            hex(&i.store.public_key()),
            hex(&secret),
            pct(relay)
        );
        Ok(PairInfo {
            room: hex(&room),
            fragment,
            expires_in: i.cfg.pair_valid,
        })
    }

    pub fn pair_status(&self) -> PairStatus {
        let now = Instant::now();
        match &*lock(&self.inner.pairing) {
            None => PairStatus::Idle,
            Some(p) => match &p.request {
                None => PairStatus::Waiting {
                    expires_in: p.expires.saturating_duration_since(now),
                },
                Some((name, code, until)) => PairStatus::Request {
                    name: name.clone(),
                    code: code.clone(),
                    expires_in: until.saturating_duration_since(now),
                },
            },
        }
    }

    /// The person tapped Allow. `code` is the one they were shown: if a
    /// different phone has taken its place meanwhile, nothing is allowed.
    pub fn pair_allow(&self, code: &str) -> Result<(), &'static str> {
        let g = lock(&self.inner.pairing);
        let Some(p) = g.as_ref() else {
            return Err("No phone is waiting to be allowed.");
        };
        match &p.request {
            Some((_, shown, _)) if shown == code => {
                let _ = p.decide.send(Decision::Allow);
                Ok(())
            }
            Some(_) => Err("That isn't the code on screen now."),
            None => Err("No phone is waiting to be allowed."),
        }
    }

    pub fn pair_deny(&self) {
        if let Some(p) = lock(&self.inner.pairing).as_ref() {
            let _ = p.decide.send(Decision::Deny);
        }
    }

    pub fn pair_cancel(&self) {
        if let Some(p) = lock(&self.inner.pairing).take() {
            let _ = p.cancel.send(true);
        }
    }

    /// Whether this phone has a live connection now.
    pub fn is_connected(&self, id: &str) -> bool {
        lock(&self.inner.connected).contains(id)
    }

    /// The names of the phones connected now, in the order they were paired.
    pub fn connected_names(&self) -> Vec<String> {
        self.phones()
            .into_iter()
            .filter(|p| self.is_connected(&p.id))
            .map(|p| p.name)
            .collect()
    }

    pub fn phones(&self) -> Vec<Phone> {
        self.inner.store.phones()
    }

    /// When this phone last said its app was in front, unless it has since
    /// said it went to the back.
    pub fn last_visible(&self, id: &str) -> Option<Instant> {
        lock(&self.inner.visible).get(id).copied()
    }

    pub fn set_level(&self, id: &str, level: Level) -> bool {
        self.inner.store.set_level(id, level).unwrap_or(false)
    }

    /// Removes a phone: its record goes, its connection is told and closed.
    pub fn remove(&self, id: &str) -> bool {
        let Some(p) = self.inner.store.phone(id) else {
            return false;
        };
        let removed = self.inner.store.remove(id).unwrap_or(false);
        lock(&self.inner.visible).remove(id);
        if let Some(r) = lock(&self.inner.rooms).remove(&p.room) {
            let _ = r.cancel.send(true);
        }
        removed
    }

    /// Removes every phone and replaces the computer's key.
    pub fn remove_all(&self) -> usize {
        self.pair_cancel();
        let gone = self.inner.store.remove_all().unwrap_or_default();
        lock(&self.inner.visible).clear();
        for (_, r) in lock(&self.inner.rooms).drain() {
            let _ = r.cancel.send(true);
        }
        gone.len()
    }

    // ---------------------------------------------------------- relay plumbing

    async fn connect(&self, room: &str) -> Option<Ws> {
        let url = format!("{}/r/{room}", self.inner.cfg.relay_url);
        tokio_tungstenite::connect_async(url)
            .await
            .ok()
            .map(|(w, _)| w)
    }

    /// Starts a phone's room. `first` is a connection already made (so the
    /// phone cannot arrive before the computer is there).
    fn spawn_phone_room(&self, phone: &Phone, first: Option<Ws>) {
        let (cancel, cancel_rx) = watch::channel(false);
        lock(&self.inner.rooms).insert(phone.room.clone(), Room { cancel });
        let link = self.clone();
        let (id, room) = (phone.id.clone(), phone.room.clone());
        tokio::spawn(async move { link.phone_room(id, room, cancel_rx, first).await });
    }

    /// One phone's room: stay connected, whoever comes and goes.
    async fn phone_room(
        &self,
        phone_id: String,
        room: String,
        mut cancel: watch::Receiver<bool>,
        mut first: Option<Ws>,
    ) {
        let mut backoff = Duration::from_millis(500);
        loop {
            if *cancel.borrow() || *self.inner.shutdown.borrow() {
                return;
            }
            let ws = match first.take() {
                Some(ws) => Some(ws),
                None => self.connect(&room).await,
            };
            let Some(ws) = ws else {
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = cancel.changed() => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            };
            backoff = Duration::from_millis(500);
            if self
                .phone_connection(&phone_id, &room, ws, &mut cancel)
                .await
            {
                return;
            }
            // The relay went away: try again.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Serves one relay connection. True when the room is finished for good
    /// (the phone was removed or the service is stopping).
    async fn phone_connection(
        &self,
        phone_id: &str,
        room: &str,
        ws: Ws,
        cancel: &mut watch::Receiver<bool>,
    ) -> bool {
        let done = self
            .phone_connection_inner(phone_id, room, ws, cancel)
            .await;
        lock(&self.inner.connected).remove(phone_id);
        done
    }

    async fn phone_connection_inner(
        &self,
        phone_id: &str,
        room: &str,
        ws: Ws,
        cancel: &mut watch::Receiver<bool>,
    ) -> bool {
        let Some(room_bytes) = unhex16(room) else {
            return true;
        };
        let (mut sink, mut stream) = ws.split();
        let mut sess = Session::new(self.inner.cfg.requests_per_minute);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Out>();
        let mut events = self.inner.events.subscribe();
        let in_flight = Arc::new(tokio::sync::Semaphore::new(self.inner.cfg.max_in_flight));
        macro_rules! send_frames {
            ($frames:expr) => {
                for f in $frames {
                    if sink.send(Message::Binary(f.into())).await.is_err() {
                        return false;
                    }
                }
            };
        }
        loop {
            tokio::select! {
                _ = cancel.changed() => {
                    // Removed (or stopping): say so, then close.
                    if let Some(frames) = sess.seal_message(json!({"ev": {"type": "revoked"}})) {
                        send_frames!(frames);
                    }
                    let _ = sink.close().await;
                    return true;
                }
                msg = stream.next() => {
                    let Some(Ok(msg)) = msg else { return false };
                    match msg {
                        Message::Binary(bytes) => {
                            let Some(f) = frame::parse(&bytes) else { continue };
                            match f {
                                Frame::Handshake { kind, step, noise } => {
                                    if kind != frame::KIND_IK || step != 1 {
                                        continue;
                                    }
                                    let Some(phone) = self.inner.store.phone(phone_id) else {
                                        return true;
                                    };
                                    let Some(reply) = self.ik_accept(&mut sess, &phone, &room_bytes, noise) else {
                                        continue;
                                    };
                                    send_frames!([reply]);
                                    let hello = json!({"hello": {
                                        "protocol": PROTOCOL,
                                        "name": self.inner.cfg.computer_name,
                                        "level": phone.level,
                                        "push": self.inner.cfg.push.as_str(),
                                    }});
                                    if let Some(frames) = sess.seal_message(hello) {
                                        send_frames!(frames);
                                    }
                                }
                                Frame::Transport(cipher) => {
                                    match self.on_transport(&mut sess, phone_id, cipher, &out_tx, &in_flight) {
                                        Flow::Continue => {}
                                        Flow::Reply(v) => {
                                            if let Some(frames) = sess.seal_message(v) { send_frames!(frames); }
                                        }
                                        Flow::Close => {
                                            let _ = sink.close().await;
                                            return false;
                                        }
                                    }
                                }
                            }
                        }
                        Message::Text(t) => {
                            // A hint from the relay, never trusted: a phone left, so its session is over.
                            if t.as_str() == "peer-left" {
                                sess.reset();
                                lock(&self.inner.connected).remove(phone_id);
                            }
                        }
                        Message::Close(_) => return false,
                        _ => {}
                    }
                }
                Some(v) = out_rx.recv() => {
                    if let Some(frames) = sess.seal_message(v) { send_frames!(frames); }
                }
                ev = events.recv() => {
                    match ev {
                        Ok(v) => {
                            if sess.subscribed && sess.chan.is_some() {
                                if v["type"] == "question"
                                    && let Some(id) = v["data"]["id"].as_str().and_then(|s| Uuid::parse_str(s).ok())
                                {
                                    lock(&sess.shown).insert(id);
                                }
                                if let Some(frames) = sess.seal_message(json!({"ev": v})) { send_frames!(frames); }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return true,
                    }
                }
            }
        }
    }

    /// Reads an IK first message. Returns the reply frame, or `None` for a
    /// handshake that is turned away without a word.
    fn ik_accept(
        &self,
        sess: &mut Session,
        phone: &Phone,
        room: &[u8; 16],
        noise_msg: &[u8],
    ) -> Option<Vec<u8>> {
        sess.reset();
        let mut hs = noise::ik_responder(&self.inner.store.private_key(), room).ok()?;
        noise::read(&mut hs, noise_msg).ok()?;
        // Only this room's phone, and only if it is still paired.
        let remote = hs.get_remote_static()?.to_vec();
        if hex(&remote) != phone.public_key {
            return None;
        }
        let reply = noise::write(&mut hs, &[]).ok()?;
        let t = hs.into_transport_mode().ok()?;
        sess.start(Channel::new(t), &phone.id);
        lock(&self.inner.connected).insert(phone.id.clone());
        Some(frame::handshake_frame(frame::KIND_IK, 2, &reply))
    }

    /// One transport frame from the phone.
    fn on_transport(
        &self,
        sess: &mut Session,
        phone_id: &str,
        cipher: &[u8],
        out_tx: &mpsc::UnboundedSender<Out>,
        in_flight: &Arc<tokio::sync::Semaphore>,
    ) -> Flow {
        let Some(chan) = sess.chan.as_mut() else {
            return Flow::Continue;
        };
        // A changed, replayed or reordered frame does not decrypt: close.
        let Ok(plain) = chan.open(cipher) else {
            return Flow::Close;
        };
        let whole = match sess.reasm.push(&plain) {
            Joined::More => return Flow::Continue,
            Joined::Bad => return Flow::Close,
            Joined::Whole(w) => w,
        };
        let Ok(msg) = serde_json::from_slice::<Value>(&whole) else {
            return Flow::Close;
        };
        // The counter only goes up.
        let n = msg["n"].as_u64().unwrap_or(0);
        if n <= sess.last_in {
            return Flow::Reply(refused(
                msg["id"].as_u64(),
                "That message was already seen.",
            ));
        }
        sess.last_in = n;
        let id = msg["id"].as_u64();
        // The record is read again for every message: a removed phone gets nothing.
        let Some(phone) = self.inner.store.phone(phone_id) else {
            return Flow::Reply(refused(id, "This phone was removed from the computer."));
        };
        if Some(phone.id.as_str()) != sess.phone_id.as_deref() {
            return Flow::Close;
        }
        let now = Instant::now();
        if !sess.rate.allow(now) {
            return Flow::Reply(refused(id, "Slow down: too many requests this minute."));
        }
        let vetted = match vet(phone.level, &msg["req"]) {
            Ok(v) => v,
            Err(r) => return Flow::Reply(refused(id, &r.0)),
        };
        match vetted {
            Vetted::Subscribe => {
                sess.subscribed = true;
                self.spawn_call(sess, &phone, id, Request::Status, out_tx, in_flight, true);
                Flow::Continue
            }
            Vetted::Answer { id: qid, yes, sig } => {
                // Before anything else: was this signed by this phone's own
                // key, for this question and this answer? A bad one does not
                // close the question.
                if !crate::approval::verify(&phone.approval_key, &phone.room, qid, yes, &sig) {
                    return Flow::Reply(refused(id, crate::approval::COULD_NOT_CHECK));
                }
                let shown = lock(&sess.shown).contains(&qid);
                // A send, delete or spend on a web page is said yes to on
                // the computer, which shows the real button (Task 44f). The
                // question stays open there.
                if yes && let Err(why) = lock(&self.inner.questions).phone_may_approve(qid) {
                    return Flow::Reply(refused(id, why));
                }
                let ok = lock(&self.inner.questions).take_for_answer(qid, shown, now);
                if let Err(why) = ok {
                    return Flow::Reply(refused(id, why));
                }
                let req = if yes {
                    Request::Approve { id: qid }
                } else {
                    Request::Decline { id: qid }
                };
                self.spawn_call(sess, &phone, id, req, out_tx, in_flight, false);
                Flow::Continue
            }
            Vetted::Send(req) => {
                self.spawn_call(sess, &phone, id, req, out_tx, in_flight, false);
                Flow::Continue
            }
            // The link's own messages: kept here, never sent to agentd.
            Vetted::PushToken(push) => match self.inner.store.set_push_token(&phone.id, push) {
                Ok(_) => ok_reply(id),
                Err(_) => Flow::Reply(refused(id, "I couldn't keep that. Try again.")),
            },
            Vetted::Presence { visible } => {
                let mut v = lock(&self.inner.visible);
                if visible {
                    v.insert(phone.id.clone(), now);
                } else {
                    v.remove(&phone.id);
                }
                ok_reply(id)
            }
        }
    }

    /// Sends a vetted request to agentd, on behalf of the phone, and puts the
    /// filtered answer on the phone's outgoing queue.
    #[allow(clippy::too_many_arguments)]
    fn spawn_call(
        &self,
        sess: &Session,
        phone: &Phone,
        id: Option<u64>,
        req: Request,
        out_tx: &mpsc::UnboundedSender<Out>,
        in_flight: &Arc<tokio::sync::Semaphore>,
        after_subscribe: bool,
    ) {
        // A phone's answer closed its question when it was taken; if it never
        // reaches agentd the question is put back, so the phone can try again.
        let answering = match &req {
            Request::Approve { id } | Request::Decline { id } => Some(*id),
            _ => None,
        };
        let Ok(permit) = in_flight.clone().try_acquire_owned() else {
            if let Some(qid) = answering {
                lock(&self.inner.questions).reopen(qid);
            }
            let _ = out_tx.send(refused(id, "Too many things are running at once."));
            return;
        };
        let link = self.clone();
        let (out, name, shown) = (out_tx.clone(), phone.name.clone(), sess.shown.clone());
        let phone_id = phone.id.clone();
        tokio::spawn(async move {
            let _permit = permit;
            debug_assert!(crate::allow::is_phone_request(&req));
            let wrapped = Request::OnBehalf {
                from: name,
                request: Box::new(req),
                phone: Some(phone_id),
            };
            let v = match link.inner.agent.call(&wrapped).await {
                Ok(r) => link.phone_reply(id, r, &shown),
                Err(_) => {
                    if let Some(qid) = answering {
                        lock(&link.inner.questions).reopen(qid);
                    }
                    refused(id, "The assistant isn't answering right now.")
                }
            };
            let _ = out.send(v);
            if after_subscribe {
                // A phone that joins late is shown what is still waiting.
                for ev in link.open_question_events().await {
                    if let Some(qid) = ev["data"]["id"]
                        .as_str()
                        .and_then(|s| Uuid::parse_str(s).ok())
                    {
                        lock(&shown).insert(qid);
                    }
                    let _ = out.send(json!({"ev": ev}));
                }
            }
        });
    }

    /// Filters what agentd answered before a phone sees it: only the kinds a
    /// phone asked for, and every question shown is remembered as shown.
    fn phone_reply(&self, id: Option<u64>, r: Response, shown: &Arc<Mutex<HashSet<Uuid>>>) -> Out {
        let now = Instant::now();
        match &r {
            Response::NeedsApproval {
                id: qid, details, ..
            } => {
                let mut qs = lock(&self.inner.questions);
                qs.opened(*qid, now);
                qs.details(*qid, details);
                drop(qs);
                lock(shown).insert(*qid);
            }
            Response::Pending(items) => {
                for q in items {
                    let mut qs = lock(&self.inner.questions);
                    qs.opened(q.id, now);
                    qs.details(q.id, &q.details);
                    drop(qs);
                    lock(shown).insert(q.id);
                }
            }
            _ => {}
        }
        match r {
            Response::Done { .. }
            | Response::NeedsApproval { .. }
            | Response::Refused { .. }
            | Response::Error { .. }
            | Response::Session(_)
            | Response::Pending(_)
            | Response::History(_)
            | Response::Status(_)
            | Response::Snapshot { .. } => {
                json!({"id": id, "res": serde_json::to_value(&r).unwrap_or(Value::Null)})
            }
            // Anything else is not something a phone asked for.
            _ => refused(id, "The assistant gave an answer a phone can't show."),
        }
    }

    // ---------------------------------------------------------- agentd's events

    async fn watch_agent(&self) {
        let mut shutdown = self.inner.shutdown.subscribe();
        loop {
            if *shutdown.borrow() {
                return;
            }
            if let Ok(mut sub) = self.inner.agent.subscribe().await {
                // What was already waiting when we came (or came back).
                if let Ok(Response::Pending(items)) = self.inner.agent.call(&Request::Pending).await
                {
                    let now = Instant::now();
                    for q in items {
                        let mut qs = lock(&self.inner.questions);
                        qs.opened(q.id, now);
                        qs.details(q.id, &q.details);
                    }
                }
                loop {
                    let ev = tokio::select! {
                        e = sub.next() => e,
                        _ = shutdown.changed() => return,
                    };
                    match ev {
                        Ok(Some(ev)) => self.on_agent_event(ev).await,
                        _ => break,
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                _ = shutdown.changed() => return,
            }
        }
    }

    async fn on_agent_event(&self, ev: Response) {
        let now = Instant::now();
        match ev {
            Response::Question { id, .. } => {
                lock(&self.inner.questions).opened(id, now);
                if let Some(v) = self.question_event(id).await {
                    let _ = self.inner.events.send(v);
                }
            }
            Response::QuestionClosed { id, .. } => {
                lock(&self.inner.questions).closed(id, now);
                if let Ok(v) = serde_json::to_value(&ev) {
                    let _ = self.inner.events.send(v);
                }
            }
            Response::Progress { .. } | Response::Session(_) | Response::Status(_) => {
                if let Ok(v) = serde_json::to_value(&ev) {
                    let _ = self.inner.events.send(v);
                }
            }
            // What a risky screen step would press is for the computer's own
            // card alone: never sent on, not even to say it exists.
            Response::QuestionPicture { .. } => {}
            // Everything else (changes, cloud use, settled results) stays on the computer.
            _ => {}
        }
    }

    /// The question as a phone is shown it: the full text, and the time left.
    async fn question_event(&self, id: Uuid) -> Option<Value> {
        let r = self
            .inner
            .agent
            .call(&Request::QuestionDetails { id })
            .await
            .ok()?;
        let Response::Pending(mut items) = r else {
            return None;
        };
        let q: PendingQuestion = items.pop()?;
        let left = {
            let mut qs = lock(&self.inner.questions);
            qs.details(id, &q.details);
            qs.remaining(id, Instant::now()).unwrap_or_default()
        };
        Some(json!({"type": "question", "data": {
            "id": q.id,
            "summary": q.summary,
            "details": q.details,
            "approve_label": q.approve_label,
            "where": where_json(q.place),
            "expires_in_secs": left.as_secs(),
        }}))
    }

    async fn open_question_events(&self) -> Vec<Value> {
        let ids = lock(&self.inner.questions).open_ids();
        let mut out = Vec::new();
        for id in ids {
            if let Some(v) = self.question_event(id).await {
                out.push(v);
            }
        }
        out
    }

    async fn sweep_loop(&self) {
        let mut shutdown = self.inner.shutdown.subscribe();
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                _ = shutdown.changed() => return,
            }
            let gone = lock(&self.inner.questions).sweep(Instant::now());
            for id in gone {
                let _ = self
                    .inner
                    .events
                    .send(json!({"type": "question_closed", "data": {"id": id, "how": "expired"}}));
            }
        }
    }

    // ---------------------------------------------------------- pairing room

    async fn pairing_room(
        &self,
        pid: u64,
        room: [u8; 16],
        secret: [u8; 32],
        ws: Ws,
        mut decide: mpsc::UnboundedReceiver<Decision>,
        mut cancel: watch::Receiver<bool>,
    ) {
        let outcome = self
            .pairing_inner(pid, room, secret, ws, &mut decide, &mut cancel)
            .await;
        let _ = outcome;
        // The QR is dead whatever happened.
        let mut g = lock(&self.inner.pairing);
        if g.as_ref().is_some_and(|p| p.id == pid) {
            *g = None;
        }
    }

    async fn pairing_inner(
        &self,
        pid: u64,
        room: [u8; 16],
        secret: [u8; 32],
        ws: Ws,
        decide: &mut mpsc::UnboundedReceiver<Decision>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Option<()> {
        let i = &self.inner;
        let mut shutdown = i.shutdown.subscribe();
        let (mut sink, mut stream) = ws.split();
        let mut deadline = tokio::time::Instant::now() + i.cfg.pair_valid;
        let mut hs: Option<snow::HandshakeState> = None;
        let mut attempts = 0u32;
        // Set once the phone has shaken hands: waiting for the person.
        let mut waiting: Option<(Channel, String, Vec<u8>, Vec<u8>)> = None;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => return None,
                _ = cancel.changed() => return None,
                _ = shutdown.changed() => return None,
                d = decide.recv() => {
                    let (Some(Decision::Allow), Some((mut chan, name, key, approval_key))) = (d, waiting.take()) else {
                        return None;
                    };
                    let phone = i.store.add_phone(&name, &key, &approval_key, Level::ViewAndApprove).ok()?;
                    // Be in the phone's room before telling the phone where it is.
                    let Some(ws) = self.connect(&phone.room).await else {
                        let _ = i.store.remove(&phone.id);
                        return None;
                    };
                    let paired = json!({"n": 1, "paired": {
                        "protocol": PROTOCOL,
                        "name": i.cfg.computer_name,
                        "room": phone.room,
                        "level": phone.level,
                    }});
                    let bytes = serde_json::to_vec(&paired).ok()?;
                    for piece in frame::split(&bytes) {
                        let c = chan.seal(&piece).ok()?;
                        sink.send(Message::Binary(frame::transport_frame(&c).into())).await.ok()?;
                    }
                    // Its own room from now on; the QR's room is left.
                    self.spawn_phone_room(&phone, Some(ws));
                    let _ = sink.close().await;
                    return Some(());
                }
                msg = stream.next() => {
                    let Some(Ok(Message::Binary(bytes))) = msg else {
                        if matches!(msg, Some(Ok(_))) { continue } else { return None }
                    };
                    let Some(Frame::Handshake { kind, step, noise: m }) = frame::parse(&bytes) else { continue };
                    if kind != frame::KIND_PAIR || waiting.is_some() {
                        continue;
                    }
                    if step == 1 {
                        let Ok(mut h) = noise::pair_responder(&i.store.private_key(), &secret, &room) else { continue };
                        if noise::read(&mut h, m).is_err() { continue }
                        let payload = json!({"v": PROTOCOL, "name": i.cfg.computer_name}).to_string();
                        let Ok(reply) = noise::write(&mut h, payload.as_bytes()) else { continue };
                        hs = Some(h);
                        if sink.send(Message::Binary(frame::handshake_frame(frame::KIND_PAIR, 2, &reply).into())).await.is_err() {
                            return None;
                        }
                    } else if step == 3 {
                        let Some(mut h) = hs.take() else { continue };
                        // A wrong secret fails here, and counts.
                        let Ok(payload) = noise::read(&mut h, m) else {
                            attempts += 1;
                            if attempts >= i.cfg.pair_attempts { return None }
                            continue;
                        };
                        if !h.is_handshake_finished() { continue }
                        let key = h.get_remote_static().map(<[u8]>::to_vec).unwrap_or_default();
                        let code = noise::compare_code(h.get_handshake_hash());
                        let info = serde_json::from_slice::<Value>(&payload).ok();
                        let name = info
                            .as_ref()
                            .and_then(|v| v["name"].as_str().and_then(clean_name))
                            .unwrap_or_else(|| "Phone".into());
                        // Protocol 2: the phone's hardware approval key is required.
                        let approval_key = info.as_ref().and_then(|v| {
                            (v["v"].as_u64()? >= 2)
                                .then(|| v["approval_key"].as_str())
                                .flatten()
                                .filter(|k| crate::approval::parse_key(k).is_some())
                                .and_then(|k| {
                                    base64::Engine::decode(
                                        &base64::engine::general_purpose::STANDARD,
                                        k,
                                    )
                                    .ok()
                                })
                        });
                        let Ok(t) = h.into_transport_mode() else { continue };
                        let Some(approval_key) = approval_key else {
                            // Too old, or no usable key: tell the phone, store nothing, end.
                            let mut chan = Channel::new(t);
                            let msg = json!({"n": 1, "refused": "Update the Plutos app"});
                            if let Ok(bytes) = serde_json::to_vec(&msg) {
                                for piece in frame::split(&bytes) {
                                    let Ok(c) = chan.seal(&piece) else { break };
                                    if sink.send(Message::Binary(frame::transport_frame(&c).into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            let _ = sink.close().await;
                            return None;
                        };
                        // Now the person must tap Allow; nothing is stored until then.
                        let until = Instant::now() + i.cfg.pair_allow_wait;
                        deadline = tokio::time::Instant::now() + i.cfg.pair_allow_wait;
                        if let Some(p) = lock(&i.pairing).as_mut().filter(|p| p.id == pid) {
                            p.request = Some((name.clone(), code, until));
                        }
                        waiting = Some((Channel::new(t), name, key, approval_key));
                    }
                }
            }
        }
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum Flow {
    Continue,
    Reply(Out),
    Close,
}

/// One phone's connection state.
struct Session {
    chan: Option<Channel>,
    phone_id: Option<String>,
    reasm: Reassembler,
    last_in: u64,
    out_n: u64,
    subscribed: bool,
    shown: Arc<Mutex<HashSet<Uuid>>>,
    rate: Rate,
    per_minute: usize,
}

impl Session {
    fn new(per_minute: usize) -> Self {
        Session {
            chan: None,
            phone_id: None,
            reasm: Reassembler::default(),
            last_in: 0,
            out_n: 0,
            subscribed: false,
            shown: Arc::new(Mutex::new(HashSet::new())),
            rate: Rate::new(per_minute),
            per_minute,
        }
    }

    fn start(&mut self, chan: Channel, phone_id: &str) {
        self.reset();
        self.chan = Some(chan);
        self.phone_id = Some(phone_id.to_string());
    }

    fn reset(&mut self) {
        *self = Session::new(self.per_minute);
    }

    /// Numbers, splits and encrypts one outgoing message into relay frames.
    fn seal_message(&mut self, mut v: Value) -> Option<Vec<Vec<u8>>> {
        let chan = self.chan.as_mut()?;
        self.out_n += 1;
        v["n"] = json!(self.out_n);
        let bytes = serde_json::to_vec(&v).ok()?;
        let mut frames = Vec::new();
        for piece in frame::split(&bytes) {
            frames.push(frame::transport_frame(&chan.seal(&piece).ok()?));
        }
        Some(frames)
    }
}

/// At most `n` requests in any 60 seconds.
struct Rate {
    n: usize,
    seen: VecDeque<Instant>,
}

impl Rate {
    fn new(n: usize) -> Self {
        Rate {
            n,
            seen: VecDeque::new(),
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        while self
            .seen
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(60))
        {
            self.seen.pop_front();
        }
        if self.seen.len() >= self.n {
            return false;
        }
        self.seen.push_back(now);
        true
    }
}

/// Percent-encodes what would break a fragment (`&`, `#`, `%`, spaces).
fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}
