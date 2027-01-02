//! The helper as the consumer of `plutos_agent_v1` (Task 22, Linux): the
//! compositor hands it the ring of every window whose app the student lets
//! agents see, and each ring fills a [`NativeSource`] the desktop tree is
//! made of.
//!
//! - It is connected only while somebody needs the trees: the first read of
//!   a session or a dump starts it ([`Consumer::start`]) and the end of it
//!   drops it. Then every subscription ends with the connection, the apps
//!   hear `observed` off and stop writing, and nothing of theirs is kept.
//! - One task holds the Wayland connection; every ring has a task of its
//!   own, which waits on the ring's eventfd (edge-triggered: the app can
//!   keep the counter up, see `pap_schema::ring`) and drains it once, at
//!   most every `drain_gap`. How much time and memory it may take is
//!   `pace`'s, what the frames mean [`SceneStream`](super::scene)'s.
//! - The ring of a never-show app isn't even subscribed to.
//! - The shell's dock, menu bar, app grid and home come by name with their
//!   place on the screen, which changes together with the tree of the same
//!   picture.
//! - Whose window a ring is (`window_id`), which app's (`app_id`, its
//!   cgroup's) and what it allows (`rights`) is the compositor's word.
//! - A fresh snapshot is asked for by unsubscribing and subscribing again:
//!   the app is told `observed` off and on.
//! - Each invoke is sent once, followed by a `wl_display.sync`
//!   ([`Unanswered`] says whose a refusal is).

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use pap_schema::pb;
use pap_schema::ring::RingConsumer;
use pap_tree::RectI;
use pikko_agent::computer::NeverShow;
use pikko_wl_protocols::plutos_agent::client::plutos_agent_consumer_v1::{
    self, InvokeRefusal, PlutosAgentConsumerV1,
};
use pikko_wl_protocols::plutos_agent::client::plutos_agent_scene_handle_v1::PlutosAgentSceneHandleV1;
use prost::Message;
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop, event_created_child,
};

use super::pace::{Ask, Feed, Said, Shown, Turns, Worked};
use super::scene::Unanswered;
use super::sources::{
    INVOKE_QUEUE, LogGate, NativeSource, Refusal, SEE, SHELL_KEY, SharedSources, Sources,
    valid_shell,
};
use crate::pikko::config::RingLimits;
use crate::walk::hidden_whole_app;

/// What the helper reads, told to the apps with `observed`.
pub const FEATURES: &str = "text_delta,wait_for,teach,canvas,snapshot_parts";

/// What the compositor said, in order, until the task acts on it.
enum Event {
    Added {
        handle: PlutosAgentSceneHandleV1,
        window_id: u64,
        app_id: String,
        rights: u32,
        ring: OwnedFd,
        wake: OwnedFd,
        size: u32,
    },
    /// One of the shell's own surfaces, by name, and where it is.
    ShellAdded {
        handle: PlutosAgentSceneHandleV1,
        surface: String,
        place: Option<RectI>,
        rights: u32,
        ring: OwnedFd,
        wake: OwnedFd,
        size: u32,
    },
    Place(ObjectId, Option<RectI>),
    Committed(ObjectId, u64),
    Removed(PlutosAgentSceneHandleV1),
    Rights(ObjectId, u32),
    Refused(ObjectId, Refusal),
    /// The sync after this scene's invoke was answered.
    Synced(u32, u64),
}

#[derive(Default)]
struct State {
    events: Vec<Event>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore PlutosAgentSceneHandleV1);

impl Dispatch<WlCallback, (u32, u64)> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        (tag, request_id): &(u32, u64),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.events.push(Event::Synced(*tag, *request_id));
    }
}

impl Dispatch<PlutosAgentConsumerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &PlutosAgentConsumerV1,
        event: plutos_agent_consumer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use plutos_agent_consumer_v1::Event as E;
        state.events.push(match event {
            E::SceneAdded {
                scene_handle,
                window_id,
                app_id,
                rights,
                ring,
                wake,
                size,
            } => Event::Added {
                handle: scene_handle,
                window_id: u64::from(window_id),
                app_id,
                rights,
                ring,
                wake,
                size,
            },
            E::ShellSceneAdded {
                scene_handle,
                surface,
                x,
                y,
                width,
                height,
                rights,
                ring,
                wake,
                size,
            } => Event::ShellAdded {
                handle: scene_handle,
                surface,
                place: place(x, y, width, height),
                rights,
                ring,
                wake,
                size,
            },
            E::ShellSceneGeometry {
                scene_handle,
                x,
                y,
                width,
                height,
            } => Event::Place(scene_handle.id(), place(x, y, width, height)),
            E::SceneCommitted {
                scene_handle,
                seq_hi,
                seq_lo,
            } => Event::Committed(
                scene_handle.id(),
                (u64::from(seq_hi) << 32) | u64::from(seq_lo),
            ),
            E::SceneRemoved { scene_handle } => Event::Removed(scene_handle),
            E::SceneRights {
                scene_handle,
                rights,
            } => Event::Rights(scene_handle.id(), rights),
            E::InvokeRefused {
                scene_handle,
                reason,
            } => Event::Refused(
                scene_handle.id(),
                match reason.into_result() {
                    Ok(InvokeRefusal::Gone) => Refusal::Gone,
                    Ok(InvokeRefusal::RateLimited) => Refusal::RateLimited,
                    Ok(InvokeRefusal::Locked) => Refusal::Locked,
                    // Or one this helper doesn't know: not done, anyway.
                    _ => Refusal::NoAct,
                },
            ),
            _ => return,
        });
    }

    event_created_child!(State, PlutosAgentConsumerV1, [
        plutos_agent_consumer_v1::EVT_SCENE_ADDED_OPCODE => (PlutosAgentSceneHandleV1, ()),
        plutos_agent_consumer_v1::EVT_SHELL_SCENE_ADDED_OPCODE => (PlutosAgentSceneHandleV1, ()),
    ]);
}

/// A place the compositor gave, None for one no screen has.
fn place(x: i32, y: i32, width: u32, height: u32) -> Option<RectI> {
    Some(RectI {
        x,
        y,
        w: i32::try_from(width).ok()?,
        h: i32::try_from(height).ok()?,
    })
}

/// A scene the helper follows, as the connection's task holds it.
struct Scene {
    handle: PlutosAgentSceneHandleV1,
    /// What is on screen, as the compositor said it last, and as the ring's
    /// task has it: a place and the seq of the same picture go there
    /// together ([`Link::publish`]).
    latest: Said,
    shown: watch::Sender<Shown>,
    unanswered: Unanswered,
    /// Its ring's task, while the ring is read.
    ring: Option<AbortHandle>,
}

/// The live connection. [`Consumer::stop`] ends it; dropping it does too, but
/// doesn't wait until it has.
pub struct Consumer {
    task: JoinHandle<()>,
    sources: SharedSources,
    limits: RingLimits,
}

impl Drop for Consumer {
    fn drop(&mut self) {
        // The task's `Link` goes with it, and takes the sources along.
        self.task.abort();
    }
}

struct Connected {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    consumer: PlutosAgentConsumerV1,
}

/// Connects to the trusted display and asks for the consumer. The scenes
/// there are now are in `state` when it returns.
fn connect(stream: UnixStream) -> Result<Connected, String> {
    let conn = Connection::from_socket(stream).map_err(|e| format!("no connection: {e}"))?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).map_err(|e| format!("no registry: {e}"))?;
    let qh = queue.handle();
    let consumer: PlutosAgentConsumerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "this compositor has no plutos_agent_consumer_v1 for me".to_string())?;
    consumer.set_features(FEATURES.into());
    let mut state = State::default();
    queue
        .roundtrip(&mut state)
        .map_err(|e| format!("no answer: {e}"))?;
    Ok(Connected {
        conn,
        queue,
        state,
        consumer,
    })
}

impl Consumer {
    /// Connects and subscribes to every scene, inside a tokio runtime. Their
    /// trees go to `sources`. An error is for the log.
    pub async fn start(
        display: PathBuf,
        limits: RingLimits,
        never_show: NeverShow,
        sources: SharedSources,
    ) -> Result<Consumer, String> {
        let stream = UnixStream::connect(display).map_err(|e| format!("no connection: {e}"))?;
        let line = stream.try_clone();
        let connecting = tokio::task::spawn_blocking(move || connect(stream));
        let c = tokio::time::timeout(limits.connect_within, connecting)
            .await
            .map_err(|_| {
                // Ends the thread that waits for the answer.
                if let Ok(line) = line {
                    let _ = line.shutdown(std::net::Shutdown::Both);
                }
                "the compositor took too long to answer".to_string()
            })?
            .map_err(|_| "the connection couldn't be made".to_string())??;
        let socket = c
            .conn
            .as_fd()
            .try_clone_to_owned()
            .and_then(|fd| watched(fd, Interest::READABLE | Interest::WRITABLE))
            .map_err(|e| format!("can't wait for the compositor: {e}"))?;
        let (asks, asked) = mpsc::unbounded_channel();
        let mut link = Link {
            conn: c.conn,
            qh: c.queue.handle(),
            consumer: c.consumer,
            scenes: HashMap::new(),
            tags: HashMap::new(),
            rings: JoinSet::new(),
            asks,
            sources: sources.clone(),
            turns: Arc::new(Turns::new(limits.clone())),
            limits: limits.clone(),
            never_show,
            log: LogGate::default(),
        };
        let (queue, mut state) = (c.queue, c.state);
        // The scenes there are: their sources exist when this returns, so
        // `ready` knows whom to wait for.
        for e in state.events.drain(..) {
            link.on(e);
        }
        link.publish();
        let task = tokio::spawn(async move {
            let why = run(&mut link, queue, state, socket, asked).await;
            eprintln!("pap rings: the compositor's connection ended: {why}");
        });
        Ok(Consumer {
            task,
            sources,
            limits,
        })
    }

    /// Whether it still runs (it ends when the compositor goes).
    pub fn alive(&self) -> bool {
        !self.task.is_finished()
    }

    /// Ends every subscription (the connection closes) and removes the
    /// rings' sources: nothing runs and nothing is kept after this.
    pub async fn stop(mut self) {
        self.task.abort();
        // Ended for certain: its sources are gone when this returns.
        let _ = (&mut self.task).await;
    }

    /// Waits until every scene has its first tree, at most
    /// `first_trees_within`: an app that is slow is read without its own
    /// tree for now.
    pub async fn ready(&self) {
        let until = tokio::time::Instant::now() + self.limits.first_trees_within;
        while lock(&self.sources)
            .iter()
            .any(|(_, s)| !s.unread && s.mirror.is_empty())
            && tokio::time::Instant::now() < until
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }
}

fn lock(s: &SharedSources) -> std::sync::MutexGuard<'_, Sources> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// `fd`, for the runtime to wait on (edge-triggered).
fn watched(fd: OwnedFd, interest: Interest) -> std::io::Result<AsyncFd<OwnedFd>> {
    // SAFETY: an `OwnedFd` always gives the same open descriptor, and only
    // closes it when dropped, after the `AsyncFd` has let go of it.
    unsafe { AsyncFd::register_with_interest(fd, interest) }.map_err(Into::into)
}

/// A new tag for a ring's source, never used before: what is left of an
/// earlier connection can't reach a later one's source.
fn next_tag() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The connection's task: what the compositor says, and what the rings'
/// tasks ask. Returns why it ended.
async fn run(
    link: &mut Link,
    mut queue: EventQueue<State>,
    mut state: State,
    socket: AsyncFd<OwnedFd>,
    mut asked: mpsc::UnboundedReceiver<Ask>,
) -> String {
    loop {
        if let Err(e) = queue.dispatch_pending(&mut state) {
            return e.to_string();
        }
        for e in state.events.drain(..) {
            link.on(e);
        }
        link.publish();
        let unsent = match link.conn.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => return e.to_string(),
        };
        tokio::select! {
            ready = socket.readable() => {
                let Ok(mut ready) = ready else {
                    return "can't wait for it".into();
                };
                // None: events are queued already, to dispatch first.
                let Some(guard) = queue.prepare_read() else { continue };
                match guard.read() {
                    Ok(_) => {}
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        ready.clear_ready();
                    }
                    Err(e) => return e.to_string(),
                }
            }
            ready = socket.writable(), if unsent => {
                let Ok(mut ready) = ready else {
                    return "can't wait for it".into();
                };
                // Written again at the top; if that still can't, wait for
                // the next time it can.
                ready.clear_ready();
            }
            Some(ask) = asked.recv() => link.ask(ask),
            // Ended rings: their tasks have nothing to say.
            Some(_) = link.rings.join_next() => {}
        }
    }
}

struct Link {
    conn: Connection,
    qh: QueueHandle<State>,
    consumer: PlutosAgentConsumerV1,
    scenes: HashMap<u32, Scene>,
    tags: HashMap<ObjectId, u32>,
    rings: JoinSet<()>,
    asks: mpsc::UnboundedSender<Ask>,
    sources: SharedSources,
    turns: Arc<Turns>,
    limits: RingLimits,
    never_show: NeverShow,
    /// One line an app a minute: it can have scenes added all the time.
    log: LogGate,
}

impl Drop for Link {
    /// Nobody needs the trees now, or the compositor went: its own sources
    /// go, never a later connection's.
    fn drop(&mut self) {
        let mut sources = lock(&self.sources);
        for tag in self.scenes.keys() {
            sources.remove(*tag);
        }
    }
}

impl Link {
    fn on(&mut self, e: Event) {
        match e {
            Event::Added {
                handle,
                window_id,
                app_id,
                rights,
                ring,
                wake,
                size,
            } => {
                let (tx, invokes) = mpsc::channel(INVOKE_QUEUE);
                let source = NativeSource::window(window_id, app_id.clone(), rights, tx);
                self.add(handle, source, &app_id, invokes, (ring, wake, size));
            }
            Event::ShellAdded {
                handle,
                surface,
                place,
                rights,
                ring,
                wake,
                size,
            } => {
                // One without a place on the screen can't be used.
                let Some(place) = place.filter(|_| valid_shell(&surface)) else {
                    handle.destroy();
                    return;
                };
                let name = format!("{SHELL_KEY}{surface}");
                let (tx, invokes) = mpsc::channel(INVOKE_QUEUE);
                let source = NativeSource::shell(surface, place, rights, tx);
                self.add(handle, source, &name, invokes, (ring, wake, size));
            }
            Event::Place(id, place) => {
                if let Some(s) = self.scene(&id) {
                    s.latest.place(place);
                }
            }
            Event::Committed(id, seq) => {
                if let Some(s) = self.scene(&id) {
                    s.latest.committed(seq);
                }
            }
            Event::Removed(handle) => {
                if let Some(tag) = self.tags.remove(&handle.id()) {
                    if let Some(ring) = self.scenes.remove(&tag).and_then(|s| s.ring) {
                        ring.abort();
                    }
                    lock(&self.sources).remove(tag);
                }
                handle.destroy();
            }
            Event::Rights(id, rights) => {
                let Some(&tag) = self.tags.get(&id) else {
                    return;
                };
                if let Some(s) = lock(&self.sources).get_mut(tag) {
                    s.rights = rights;
                }
                if rights & SEE == 0 {
                    // The compositor takes the scene back too; what was read
                    // isn't used, and nothing more is read, from now on.
                    self.stop(tag);
                }
            }
            Event::Refused(id, why) => {
                let Some(&tag) = self.tags.get(&id) else {
                    return;
                };
                let request = self
                    .scenes
                    .get_mut(&tag)
                    .and_then(|s| s.unanswered.refused());
                if let Some(request) = request
                    && let Some(s) = lock(&self.sources).get_mut(tag)
                {
                    s.refuse(request, why);
                }
            }
            Event::Synced(tag, request) => {
                if let Some(s) = self.scenes.get_mut(&tag) {
                    s.unanswered.passed(request);
                }
            }
        }
    }

    /// A new scene, of `app` (for the log): its ring is followed and
    /// subscribed to, unless it isn't to be read.
    fn add(
        &mut self,
        handle: PlutosAgentSceneHandleV1,
        source: NativeSource,
        app: &str,
        invokes: mpsc::Receiver<pb::Invoke>,
        (ring, wake, size): (OwnedFd, OwnedFd, u32),
    ) {
        let tag = next_tag();
        let latest = Said::new(source.place);
        let shown = watch::Sender::new(latest.shown);
        self.tags.insert(handle.id(), tag);
        let ring = self.ring(tag, source, app, &shown, invokes, || {
            let r =
                RingConsumer::open_sized(ring, wake, size as usize).map_err(|e| e.to_string())?;
            let wake = r.wake_fd().try_clone_to_owned();
            wake.and_then(|fd| watched(fd, Interest::READABLE))
                .map(|w| (r, w))
                .map_err(|e| e.to_string())
        });
        if ring.is_some() {
            self.consumer.subscribe(&handle);
        }
        let scene = Scene {
            handle,
            latest,
            shown,
            unanswered: Unanswered::default(),
            ring,
        };
        self.scenes.insert(tag, scene);
    }

    /// Gives the rings' tasks what the events just handled said is on screen
    /// now. The compositor sends a place and then the seq it belongs to.
    fn publish(&mut self) {
        for s in self.scenes.values() {
            s.shown
                .send_if_modified(|now| std::mem::replace(now, s.latest.shown) != s.latest.shown);
        }
    }

    fn scene(&mut self, id: &ObjectId) -> Option<&mut Scene> {
        self.scenes.get_mut(self.tags.get(id)?)
    }

    /// Starts to follow a scene's ring, unless it isn't to be read: then
    /// its source keeps its window's identity and rights all the same.
    fn ring(
        &mut self,
        tag: u32,
        source: NativeSource,
        app: &str,
        shown: &watch::Sender<Shown>,
        mut invokes: mpsc::Receiver<pb::Invoke>,
        open: impl FnOnce() -> Result<(RingConsumer, AsyncFd<OwnedFd>), String>,
    ) -> Option<AbortHandle> {
        let mut sources = lock(&self.sources);
        if hidden_whole_app(app, &self.never_show) {
            sources.add_unread(tag, source);
            return None;
        }
        let opened = match open() {
            Ok(r) => sources
                .add_ring(tag, source, &self.limits)
                .map(|()| r)
                .map_err(|_| "too many windows".to_string()),
            Err(e) => {
                sources.add_unread(tag, source);
                Err(e)
            }
        };
        drop(sources);
        let (ring, wake) = match opened {
            Ok(r) => r,
            Err(e) => {
                self.say(app, &e);
                return None;
            }
        };
        // Invokes don't wait until the ring is drained. This ends with the
        // source's end of the channel.
        let asks = self.asks.clone();
        self.rings.spawn(async move {
            while let Some(inv) = invokes.recv().await {
                if asks.send(Ask::Invoke(tag, Box::new(inv))).is_err() {
                    return;
                }
            }
        });
        let ring = Ring {
            ring,
            wake,
            shown: shown.subscribe(),
            feed: Feed::new(
                tag,
                app.to_owned(),
                self.sources.clone(),
                self.turns.clone(),
                shown.subscribe(),
                self.asks.clone(),
                self.limits.clone(),
            ),
            drain_gap: self.limits.drain_gap,
        };
        Some(self.rings.spawn(ring.follow()))
    }

    /// Why a window of `app` isn't read from its ring.
    fn say(&self, app: &str, why: &str) {
        if self.log.allow(Path::new(app), Instant::now()) {
            eprintln!("pap rings: a window of {app} isn't read from its ring: {why}");
        }
    }

    /// Doesn't read ring `tag` any more: its task ends and the app is told
    /// nobody looks. The scene stays, for its window's identity and rights.
    fn stop(&mut self, tag: u32) {
        if let Some(s) = lock(&self.sources).get_mut(tag) {
            s.stop_reading();
        }
        if let Some(s) = self.scenes.get_mut(&tag)
            && let Some(ring) = s.ring.take()
        {
            ring.abort();
            self.consumer.unsubscribe(&s.handle);
        }
    }

    fn ask(&mut self, ask: Ask) {
        match ask {
            Ask::Snapshot(tag) => {
                if let Some(s) = self.scenes.get(&tag).filter(|s| s.ring.is_some()) {
                    // A new observation: the app may number its nodes anew.
                    if let Some(src) = lock(&self.sources).get_mut(tag) {
                        src.reobserve();
                    }
                    self.consumer.unsubscribe(&s.handle);
                    self.consumer.subscribe(&s.handle);
                }
            }
            Ask::Stop(tag) => {
                self.stop(tag);
                let app = lock(&self.sources).get(tag).map(|s| s.app_id.clone());
                if let Some(app) = app {
                    self.say(&app, "it takes too much memory");
                }
            }
            Ask::Invoke(tag, inv) => {
                // Nobody waits for it any more: the asker gave up (and may
                // have done it another way), or the source went.
                // Nor does one asked of a tree the source no longer has (it
                // was observed again, or took a new snapshot): it is
                // answered "gone" there.
                let wanted = lock(&self.sources)
                    .get_mut(tag)
                    .is_some_and(|s| s.pass(inv.request_id));
                if wanted && let Some(s) = self.scenes.get_mut(&tag) {
                    self.consumer.invoke(&s.handle, inv.encode_to_vec());
                    self.conn.display().sync(&self.qh, (tag, inv.request_id));
                    s.unanswered.sent(inv.request_id);
                }
            }
        }
    }
}

/// One ring's task.
struct Ring {
    ring: RingConsumer,
    wake: AsyncFd<OwnedFd>,
    shown: watch::Receiver<Shown>,
    feed: Feed,
    drain_gap: Duration,
}

impl Ring {
    /// Follows the ring until the scene goes or isn't read any more.
    async fn follow(mut self) {
        // Opening the ring may have taken a wake: drained once unasked.
        let mut due = true;
        let mut next_drain = tokio::time::Instant::now();
        loop {
            if due && tokio::time::Instant::now() >= next_drain {
                due = false;
                let ring = &mut self.ring;
                let read = || (ring.read(), ring.take_resync());
                next_drain = match self.feed.work(read).await {
                    Worked::Done => tokio::time::Instant::now() + self.drain_gap,
                    Worked::RestUntil(t) => {
                        due = true;
                        t.into()
                    }
                    Worked::Gone => return,
                };
            }
            let Some(at) = self.feed.tick() else { return };
            let at = at.map(tokio::time::Instant::from_std);
            tokio::select! {
                woken = self.wake.readable(), if !due => {
                    let Ok(mut woken) = woken else { return };
                    // Before the drain: a write after it wakes again.
                    woken.clear_ready();
                    due = true;
                }
                () = tokio::time::sleep_until(next_drain), if due => {}
                changed = self.shown.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    match self.feed.work(|| (Vec::new(), false)).await {
                        Worked::Done => {}
                        Worked::RestUntil(t) => {
                            due = true;
                            next_drain = t.into();
                        }
                        Worked::Gone => return,
                    }
                }
                () = async { tokio::time::sleep_until(at.unwrap_or(next_drain)).await },
                    if at.is_some() => {}
            }
        }
    }
}
