//! The carrier of a window (or one of the shell's layer surfaces): its tree
//! goes into a ring shared with the helper, which pikko-labwc hands over
//! (`plutos_agent_v1`).
//!
//! # A scene per showing
//!
//! The scene, and its ring, are made when the window is mapped and go when
//! it is unmapped. GDK owns the Wayland connection: this binds the provider
//! over it, on a queue of its own, and reads nothing from the socket itself
//! (GDK does; this only looks whether something came for its queue). Every
//! mapped window has its ring, a memfd of [`RING_BYTES_VAR`] bytes (256 KiB
//! unless set), but until somebody observes the window only its control
//! block, one 4 KiB page, is ever touched (a memfd takes memory only where
//! it has been written), and nothing here runs.
//!
//! # Which picture a tree belongs to
//!
//! `commit(seq)` says "the tree up to seq is what the next surface commit
//! shows". A tree must never be ahead of the picture: the agent would click
//! where something isn't yet. But the page sends its tree while it works on
//! a picture that reaches the window some frames later: WebKit paints it in
//! another process, and GTK draws it when it comes. No signal says which
//! picture GTK has drawn. So the page is asked ([`DRAWN`]):
//!
//! 1. In the first animation frame after the question, WebKit takes
//!    everything the page did before it into a picture, A.
//! 2. In the second, the script paints one almost clear pixel, so that a
//!    picture B follows whatever else the page does.
//! 3. The third comes only when WebKit has begun on B, and it doesn't begin
//!    on a picture before GTK has drawn the one before. So now A has been
//!    drawn.
//!
//! The answer is followed by one round of GTK's frame clock (with WebKit's
//! accelerated drawing off, a picture can be in the window but not drawn
//! yet), and at its end the seq is committed, with a surface commit of its
//! own: GTK commits nothing when nothing changed. So a tree comes a few
//! frames after its picture, and never before it. A window that isn't shown
//! (minimised, or wholly covered) draws nothing, so its tree stays the one
//! last seen until it is. A question the page doesn't answer within
//! [`DRAWN_WITHIN_VAR`]'s time (it went to another page, or hangs) counts as
//! a no, and the page is asked again.
//!
//! That surface commit is ours, on GTK's own `wl_surface`, after GTK has
//! committed its frame (the frame clock's after-paint). It assumes what GTK
//! 4 does today: GTK leaves nothing pending on the surface between its
//! commit and after-paint (buffer, damage, opaque region and the rest are
//! set and committed together in its paint phase), so our commit carries
//! only `plutos_agent_scene_v1.commit`'s seq and changes nothing GTK set. If
//! a later GTK set surface state outside its paint, that state would go out
//! early with this commit; t_pap_frames would show a picture out of step.
//!
//! The script runs in a world of its own, so the page's scripts can't reach
//! its variables or call it. Its canvas, though, is an element of the page's
//! own document: the page's scripts and observers can see it (it is hidden
//! from assistive technology, takes no pointer and changes no layout).
//!
//! # Views that are asked without painting
//!
//! Plutos Browser's window holds the chrome (ours) and a tab's page
//! (someone else's), each a view of its own ([`WaylandCarrier::with_views`]).
//! Someone else's page would notice a pixel painted in it, so a view marked
//! `paint: false` is only asked, in the same world, to wait two animation
//! frames and answer ([`WAITED`]); nothing is drawn in it. A seq is
//! committed only once every view has answered yes, after the same round
//! of GTK's frame clock. A view that answers no (it went to another page)
//! makes the whole question a no, and it is asked again.
//!
//! # The sites the person allowed
//!
//! The provider is bound at version 2 when the compositor has it, so each
//! scene also hears the site list the shell set for this app
//! ([`Carrier::on_sites`], Task 45h); it gets the current one with its ring,
//! so a window shown again hears it again. A version-1 compositor sends
//! none.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gdk4_wayland::WaylandSurface;
use gdk4_wayland::prelude::*;
use gtk4::glib::{self, SignalHandlerId};
use gtk4::prelude::*;
use gtk4::{gdk, gio};
use pap_schema::ring::{MAX_RING_BYTES, MIN_RING_BYTES, RingProducer};
use pap_schema::{DEFAULT_RING_BYTES, pb};
use pikko_wl_protocols::plutos_agent::client::plutos_agent_provider_v1::PlutosAgentProviderV1;
use pikko_wl_protocols::plutos_agent::client::plutos_agent_scene_v1::{self, PlutosAgentSceneV1};
use prost::Message;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use webkit6::WebView;
use webkit6::prelude::*;

use super::Carrier;
use super::outbox::{Drawn, Next, Outbox};

/// The environment variable with the size of every ring made here, in
/// bytes: a power of two from 128 KiB to 4 MiB. Anything else is ignored,
/// and it is [`DEFAULT_RING_BYTES`].
pub const RING_BYTES_VAR: &str = "PLUTOS_PAP_RING_BYTES";
/// What this provider sends (F48).
const FEATURES: &str = "text_delta,snapshot_parts";
/// How soon a part that found no room is tried again, about a frame. (Not
/// on the frame clock: it stands still while the window is covered.)
const RETRY: Duration = Duration::from_millis(16);
/// The world the question below is asked in.
const WORLD: &str = "plutos-pap";
/// Resolves when everything the page has done so far is drawn (see the
/// module docs). A canvas, because painting on it changes no layout and no
/// style, and the tree's provider leaves an `aria-hidden` element out. It is
/// in the page's document all the same, where the page can see it.
const DRAWN: &str = r#"
const frame = () => new Promise((done) => requestAnimationFrame(done));
let c = globalThis.pixel;
if (!c || !c.isConnected) {
  c = document.createElement("canvas");
  c.width = c.height = 1;
  c.setAttribute("aria-hidden", "true");
  c.style.cssText = "position:fixed;left:0;top:0;width:1px;height:1px;pointer-events:none;border:0;margin:0";
  document.documentElement.append(c);
  globalThis.pixel = c;
}
await frame();
await frame();
const g = c.getContext("2d", { willReadFrequently: true });
g.clearRect(0, 0, 1, 1);
globalThis.odd = !globalThis.odd;
if (globalThis.odd) { g.fillStyle = "rgba(0,0,0,0.004)"; g.fillRect(0, 0, 1, 1); }
await frame();
return true;
"#;

/// Resolves two animation frames after it is asked, painting nothing: for
/// a view that isn't ours (see the module docs).
const WAITED: &str = r#"
const frame = () => new Promise((done) => requestAnimationFrame(done));
await frame();
await frame();
return true;
"#;

/// One view of a window whose pictures a tree must wait for.
#[derive(Debug, Clone)]
pub struct DrawnView {
    pub view: WebView,
    /// Whether the view may be painted in ([`DRAWN`]): only our own pages.
    /// Otherwise it is only waited for ([`WAITED`]).
    pub paint: bool,
}

/// The answers to one question asked of several views: yes once all said
/// yes, no as soon as one says no.
#[derive(Debug)]
struct Tally {
    left: usize,
    done: bool,
}

impl Tally {
    fn new(views: usize) -> Tally {
        Tally {
            left: views,
            done: views == 0,
        }
    }

    /// One view's answer: the question's, once it is known.
    fn answer(&mut self, yes: bool) -> Option<bool> {
        if self.done {
            return None;
        }
        if !yes {
            self.done = true;
            return Some(false);
        }
        self.left = self.left.saturating_sub(1);
        if self.left == 0 {
            self.done = true;
            return Some(true);
        }
        None
    }
}

/// The environment variable with how long a page has to say a picture is
/// drawn, in milliseconds (100 to 60000): [`DRAWN_WITHIN`] otherwise.
pub const DRAWN_WITHIN_VAR: &str = "PLUTOS_PAP_DRAWN_WITHIN_MS";
/// The default for [`DRAWN_WITHIN_VAR`]: a page that paints at all answers
/// in a few frames.
pub const DRAWN_WITHIN: Duration = Duration::from_secs(2);

/// How long a page has to answer, given what [`DRAWN_WITHIN_VAR`] holds.
fn drawn_within(var: Option<&str>) -> Duration {
    var.and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| (100..=60_000).contains(ms))
        .map_or(DRAWN_WITHIN, Duration::from_millis)
}

/// The size of a ring, given what [`RING_BYTES_VAR`] holds.
fn ring_bytes(var: Option<&str>) -> usize {
    var.and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| n.is_power_of_two() && (MIN_RING_BYTES..=MAX_RING_BYTES).contains(n))
        .unwrap_or(DEFAULT_RING_BYTES)
}

type Hook<T> = RefCell<Option<Rc<dyn Fn(T)>>>;

/// See the module docs.
pub struct WaylandCarrier {
    shared: Rc<Shared>,
    window: glib::WeakRef<gtk4::Window>,
    signals: RefCell<Vec<SignalHandlerId>>,
}

struct Shared {
    /// For the log.
    name: String,
    /// The views whose pictures the tree waits for, now.
    views: Box<dyn Fn() -> Vec<DrawnView>>,
    invoke: Hook<pb::Invoke>,
    observed: Hook<bool>,
    lost: Hook<()>,
    sites: Hook<(Vec<u8>, u32)>,
    showing: RefCell<Option<Showing>>,
    /// A retry is on its way.
    retrying: Cell<bool>,
}

/// One showing of the window: from its map to its unmap.
struct Showing {
    id: u64,
    link: Rc<Link>,
    scene: PlutosAgentSceneV1,
    /// Only while the window is mapped: GTK destroys it.
    surface: WlSurface,
    clock: gdk::FrameClock,
    after_paint: Option<SignalHandlerId>,
    outbox: Outbox,
    drawn: Drawn,
    observed: bool,
}

impl Drop for Showing {
    fn drop(&mut self) {
        if let Some(h) = self.after_paint.take() {
            self.clock.disconnect(h);
        }
        self.link.scenes.borrow_mut().remove(&self.id);
        self.scene.destroy();
        self.link.flush();
    }
}

impl WaylandCarrier {
    /// The carrier of `window`, whose page is in the view `view` gives.
    /// `name` is for the log.
    pub fn new(
        name: &str,
        window: &impl IsA<gtk4::Window>,
        view: impl Fn() -> Option<WebView> + 'static,
    ) -> Rc<WaylandCarrier> {
        WaylandCarrier::with_views(name, window, move || {
            view()
                .map(|view| DrawnView { view, paint: true })
                .into_iter()
                .collect()
        })
    }

    /// The carrier of `window`, whose tree is drawn in the views `views`
    /// gives (Plutos Browser: the chrome, painted in, and the front tab's
    /// page, only waited for). `name` is for the log.
    pub fn with_views(
        name: &str,
        window: &impl IsA<gtk4::Window>,
        views: impl Fn() -> Vec<DrawnView> + 'static,
    ) -> Rc<WaylandCarrier> {
        let window = window.upcast_ref::<gtk4::Window>();
        let shared = Rc::new(Shared {
            name: name.to_owned(),
            views: Box::new(views),
            invoke: RefCell::default(),
            observed: RefCell::default(),
            lost: RefCell::default(),
            sites: RefCell::default(),
            showing: RefCell::default(),
            retrying: Cell::new(false),
        });
        let (s, t) = (Rc::downgrade(&shared), Rc::downgrade(&shared));
        let signals = vec![
            window.connect_map(move |w| {
                if let Some(s) = s.upgrade() {
                    s.show(w);
                }
            }),
            window.connect_unmap(move |_| {
                if let Some(t) = t.upgrade() {
                    t.hide();
                }
            }),
        ];
        if window.is_mapped() {
            shared.show(window);
        }
        Rc::new(WaylandCarrier {
            shared,
            window: window.downgrade(),
            signals: RefCell::new(signals),
        })
    }
}

impl Drop for WaylandCarrier {
    fn drop(&mut self) {
        let window = self.window.upgrade();
        for h in self.signals.take() {
            if let Some(w) = &window {
                w.disconnect(h);
            }
        }
        self.shared.showing.take();
    }
}

impl Carrier for WaylandCarrier {
    fn send(&self, frame: Vec<u8>) {
        let next = {
            let mut showing = self.shared.showing.borrow_mut();
            // While nobody reads only an answer waits (see `Outbox`).
            let Some(s) = showing.as_mut() else {
                return;
            };
            s.outbox.send(frame)
        };
        self.shared.then(next);
    }

    fn on_invoke(&self, f: Box<dyn Fn(pb::Invoke)>) {
        *self.shared.invoke.borrow_mut() = Some(f.into());
    }

    fn on_observed(&self, f: Box<dyn Fn(bool)>) {
        *self.shared.observed.borrow_mut() = Some(f.into());
    }

    fn on_lost(&self, f: Box<dyn Fn(())>) {
        *self.shared.lost.borrow_mut() = Some(f.into());
    }

    fn on_sites(&self, f: Box<dyn Fn((Vec<u8>, u32))>) {
        *self.shared.sites.borrow_mut() = Some(f.into());
    }
}

/// Calls the hook with no borrow held: it may call back in.
fn call<T>(hook: &Hook<T>, arg: T) {
    let f = hook.borrow().clone();
    if let Some(f) = f {
        f(arg);
    }
}

impl Shared {
    /// The window is on screen: it gets a scene and a ring.
    fn show(self: &Rc<Self>, window: &gtk4::Window) {
        if self.showing.borrow().is_some() {
            return;
        }
        let Some(showing) = self.make(window) else {
            return;
        };
        *self.showing.borrow_mut() = Some(showing);
    }

    fn make(self: &Rc<Self>, window: &gtk4::Window) -> Option<Showing> {
        let surface = window.surface()?.downcast::<WaylandSurface>().ok()?;
        let clock = window.frame_clock()?;
        let wl_surface = surface.wl_surface()?;
        let link = Link::get(&wl_surface)?;
        let size = ring_bytes(std::env::var(RING_BYTES_VAR).ok().as_deref());
        let (ring, memfd, wake) = match RingProducer::create(size) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("pap: {} has no ring: {e}", self.name);
                return None;
            }
        };
        let id = link.next.get();
        link.next.set(id + 1);
        link.scenes.borrow_mut().insert(id, Rc::downgrade(self));
        let scene = link.provider.get_scene(&wl_surface, &link.handle, id);
        scene.hello(FEATURES.to_owned());
        let bytes = u32::try_from(size).unwrap_or(0);
        scene.set_ring(memfd.as_fd(), wake.as_fd(), bytes);
        link.flush();
        let s = Rc::downgrade(self);
        let after_paint = clock.connect_after_paint(move |_| {
            if let Some(s) = s.upgrade() {
                s.after_paint();
            }
        });
        Some(Showing {
            id,
            link,
            scene,
            surface: wl_surface,
            clock,
            after_paint: Some(after_paint),
            outbox: Outbox::new(ring),
            drawn: Drawn::new(drawn_within(
                std::env::var(DRAWN_WITHIN_VAR).ok().as_deref(),
            )),
            observed: false,
        })
    }

    /// The window left the screen: its tree goes with its scene.
    fn hide(&self) {
        let was = self.showing.take().is_some_and(|s| s.observed);
        if was {
            call(&self.observed, false);
        }
    }

    fn observe(self: &Rc<Self>, id: u64, on: bool) {
        let next = {
            let mut showing = self.showing.borrow_mut();
            let Some(s) = showing.as_mut().filter(|s| s.id == id) else {
                return;
            };
            s.observed = on;
            // An answer that waits goes now, the rest never.
            s.outbox.observe(on)
        };
        call(&self.observed, on);
        self.then(next);
    }

    /// What a write leaves to do.
    fn then(self: &Rc<Self>, next: Next) {
        match next {
            Next::Nothing => {}
            Next::Retry => self.retry(),
            // The surface sends its tree again, now or once it is free.
            Next::Lost => call(&self.lost, ()),
        }
        self.ask();
    }

    fn retry(self: &Rc<Self>) {
        if self.retrying.replace(true) {
            return;
        }
        let s = Rc::downgrade(self);
        glib::timeout_add_local_once(RETRY, move || {
            let Some(s) = s.upgrade() else { return };
            s.retrying.set(false);
            let next = match s.showing.borrow_mut().as_mut() {
                Some(showing) if showing.observed => showing.outbox.flush(),
                _ => return,
            };
            s.then(next);
        });
    }

    /// Asks the page whether what is in the ring is drawn, unless it is
    /// being asked.
    fn ask(self: &Rc<Self>) {
        let (id, q, within) = {
            let mut showing = self.showing.borrow_mut();
            let Some(s) = showing.as_mut().filter(|s| s.observed) else {
                return;
            };
            let Some(q) = s.drawn.ask(s.outbox.written(), Instant::now()) else {
                return;
            };
            (s.id, q, s.drawn.within())
        };
        #[cfg(feature = "test-hooks")]
        if test_commits_early() {
            return self.answered(id, q, true);
        }
        let views = (self.views)();
        if views.is_empty() {
            return self.answered(id, q, false);
        }
        // A page that never answers: asked again once its time is up.
        let s = Rc::downgrade(self);
        glib::timeout_add_local_once(within, move || {
            let Some(s) = s.upgrade() else { return };
            let overdue = s
                .showing
                .borrow_mut()
                .as_mut()
                .is_some_and(|w| w.id == id && w.drawn.overdue(q, Instant::now()));
            if overdue {
                glib::g_debug!("pikko-web-host", "pap: {} didn't say in time", s.name);
                s.ask();
            }
        });
        let tally = Rc::new(RefCell::new(Tally::new(views.len())));
        for DrawnView { view, paint } in views {
            let s = Rc::downgrade(self);
            let tally = tally.clone();
            view.call_async_javascript_function(
                if paint { DRAWN } else { WAITED },
                None,
                Some(WORLD),
                None,
                gio::Cancellable::NONE,
                move |r| {
                    if let Some(s) = s.upgrade() {
                        if let Err(e) = &r {
                            glib::g_debug!("pikko-web-host", "pap: {} didn't say: {e}", s.name);
                        }
                        let all = tally.borrow_mut().answer(r.is_ok());
                        if let Some(yes) = all {
                            s.answered(id, q, yes);
                        }
                    }
                },
            );
        }
    }

    /// The page's answer to question `q`. After a no (it went away, or is
    /// another page now) it is asked again with the next frame it sends.
    fn answered(self: &Rc<Self>, id: u64, q: u64, yes: bool) {
        {
            let mut showing = self.showing.borrow_mut();
            let Some(s) = showing.as_mut().filter(|s| s.id == id) else {
                return;
            };
            s.drawn.answer(q, yes);
            if !yes {
                return;
            }
            s.clock.request_phase(gdk::FrameClockPhase::PAINT);
        }
        self.ask();
    }

    /// GTK has drawn and committed the window.
    fn after_paint(&self) {
        let link = {
            let mut showing = self.showing.borrow_mut();
            let Some(s) = showing.as_mut() else { return };
            if let Some(seq) = s.drawn.commit() {
                s.scene.commit((seq >> 32) as u32, seq as u32);
                // GTK commits only what it changed, and it has.
                s.surface.commit();
                s.link.flush();
            }
            s.link.clone()
        };
        // Drawing may have read the socket: something may have come.
        link.dispatch();
    }
}

/// Test hooks: `PIKKO_TEST_PAP_COMMIT=early` commits a tree with the next
/// paint, without asking whether its picture is in it: the control of
/// `t_pap_frames.sh`.
#[cfg(feature = "test-hooks")]
fn test_commits_early() -> bool {
    std::env::var("PIKKO_TEST_PAP_COMMIT").as_deref() == Ok("early")
}

/// This process's side of the protocol, on GDK's connection.
struct Link {
    connection: Connection,
    queue: RefCell<EventQueue<Came>>,
    handle: QueueHandle<Came>,
    provider: PlutosAgentProviderV1,
    /// The showings, by the id their scene's events carry.
    scenes: RefCell<HashMap<u64, Weak<Shared>>>,
    next: Cell<u64>,
}

/// What came for the scenes, until it is handed on.
#[derive(Default)]
struct Came(Vec<(u64, plutos_agent_scene_v1::Event)>);

thread_local! {
    /// `Some(None)`: this compositor has no provider.
    static LINK: RefCell<Option<Option<Rc<Link>>>> = const { RefCell::new(None) };
}

impl Link {
    fn get(surface: &WlSurface) -> Option<Rc<Link>> {
        LINK.with(|l| {
            l.borrow_mut()
                .get_or_insert_with(|| Link::new(surface))
                .clone()
        })
    }

    fn new(surface: &WlSurface) -> Option<Rc<Link>> {
        let connection = Connection::from_backend(surface.backend().upgrade()?);
        let (globals, queue) = registry_queue_init::<Came>(&connection)
            .map_err(|e| eprintln!("pap: no Wayland globals: {e}"))
            .ok()?;
        let handle = queue.handle();
        // Version 2 has the sites event (Task 45h); 1 is enough for a tree.
        let Ok(provider) = globals.bind(&handle, 1..=2, ()) else {
            glib::g_debug!("pikko-web-host", "pap: this compositor takes no trees");
            return None;
        };
        let fd = connection.backend().poll_fd().as_raw_fd();
        let link = Rc::new(Link {
            connection,
            queue: RefCell::new(queue),
            handle,
            provider,
            scenes: RefCell::default(),
            next: Cell::new(1),
        });
        // GDK's own source, of this same priority, has read the socket by the
        // time this one is called.
        let l = link.clone();
        glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
            l.dispatch();
            glib::ControlFlow::Continue
        });
        Some(link)
    }

    fn flush(&self) {
        // A full socket is flushed by GDK when it takes more.
        let _ = self.connection.flush();
    }

    /// Hands on what has come.
    fn dispatch(&self) {
        let mut came = Came::default();
        match self.queue.try_borrow_mut() {
            Ok(mut q) => {
                if let Err(e) = q.dispatch_pending(&mut came) {
                    glib::g_debug!("pikko-web-host", "pap: {e}");
                }
            }
            // Further up the stack.
            Err(_) => return,
        }
        for (id, event) in came.0 {
            let shared = self.scenes.borrow().get(&id).and_then(Weak::upgrade);
            let Some(shared) = shared else { continue };
            match event {
                plutos_agent_scene_v1::Event::Observed { on, .. } => shared.observe(id, on != 0),
                plutos_agent_scene_v1::Event::Invoke { payload } => {
                    match pb::Invoke::decode(payload.as_slice()) {
                        Ok(inv) => call(&shared.invoke, inv),
                        Err(e) => eprintln!("pap: {} got a bad invoke: {e}", shared.name),
                    }
                }
                plutos_agent_scene_v1::Event::Sites { chunk, flags } => {
                    call(&shared.sites, (chunk, flags));
                }
                // Teaching marks: a later stage's.
                _ => {}
            }
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Came {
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

impl Dispatch<PlutosAgentProviderV1, ()> for Came {
    fn event(
        _: &mut Self,
        _: &PlutosAgentProviderV1,
        _: <PlutosAgentProviderV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<PlutosAgentSceneV1, u64> for Came {
    fn event(
        came: &mut Self,
        _: &PlutosAgentSceneV1,
        event: plutos_agent_scene_v1::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        came.0.push((*id, event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_within_env_override_applies() {
        assert_eq!(drawn_within(None), DRAWN_WITHIN);
        assert_eq!(drawn_within(Some("500")), Duration::from_millis(500));
        for bad in ["", "0", "99", "60001", "-1", "soon"] {
            assert_eq!(drawn_within(Some(bad)), DRAWN_WITHIN, "{bad}");
        }
    }

    #[test]
    fn every_view_must_say_yes() {
        let mut t = Tally::new(2);
        assert_eq!(t.answer(true), None, "one of two");
        assert_eq!(t.answer(true), Some(true), "both");
        assert_eq!(t.answer(true), None, "asked once");
        let mut t = Tally::new(3);
        assert_eq!(t.answer(true), None);
        assert_eq!(t.answer(false), Some(false), "a no is the answer at once");
        assert_eq!(t.answer(true), None, "and nothing after it");
        let mut t = Tally::new(1);
        assert_eq!(t.answer(true), Some(true));
        let mut t = Tally::new(0);
        assert_eq!(t.answer(true), None, "no view never says yes");
    }

    #[test]
    fn ring_size_env_override_applies() {
        assert_eq!(ring_bytes(None), 256 * 1024);
        assert_eq!(ring_bytes(Some("131072")), 128 * 1024);
        assert_eq!(ring_bytes(Some("4194304")), 4 * 1024 * 1024);
        for bad in ["", "0", "65536", "200000", "8388608", "-1", "big"] {
            assert_eq!(ring_bytes(Some(bad)), 256 * 1024, "{bad}");
        }
    }
}
