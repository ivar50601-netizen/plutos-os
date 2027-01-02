//! The browser's window as a PAP provider (Task 45g): its chrome and the
//! page in its front tab, in one surface over the window's ring
//! (pikko-web-host's `PapSurface::for_browser` and `WaylandCarrier`).
//!
//! - Source 0 is the chrome, our own page: its provider runs on the app
//!   bridge, as every Plutos app's does, and its calls come here
//!   ([`WindowPap::chrome_call`]).
//! - Source 1 is the page in the front tab. Its tree comes from the
//!   page-world script ([`crate::inject`]), and only while that tab is the
//!   one shown, someone observes the window and the page's site is allowed
//!   ([`crate::sites`]). Otherwise the tab is one `Document` node with its
//!   site and nothing else.
//! - Which sites are allowed, the shell says through the window's scene
//!   (Task 45h): each list that comes is taken at once, so a site allowed
//!   or taken away in a session or in Settings is read, or no longer read,
//!   without a restart, and the tab strip names only the allowed sites'
//!   pages ([`WindowPap::readable`]). The helper stays the gate.
//! - The site is the browser's: read from the view's own address on every
//!   committed load (`Site::from_url`) and stamped by the surface on the
//!   `Document` node. A frame that names one doesn't decode.
//! - Every committed load closes the page's source first: the old page's
//!   ids then name nothing, and an invoke that names one is answered "I
//!   can't find that on screen." with nothing pressed.
//! - The page's places are its view's: the surface adds where the view is
//!   in the window, and its zoom is applied here.
//! - The ring's question "is this tree drawn?" paints a pixel in the chrome
//!   only; the page is only waited for (`DrawnView { paint: false }`).
//!
//! - The send net (Task 45m, [`crate::sendnet`]): each invoke on the page
//!   arms it with how far the helper says the step was approved, and what
//!   its node was judged as; while it holds, the page can't submit a form,
//!   POST or move to another site, and the step's result says it was
//!   stopped.
//!
//! Private windows never get one: no PAP source and no ring is ever made
//! for them (Task 45e), so no step and no net either.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4::glib::{self, SignalHandlerId};
use gtk4::prelude::*;
use pikko_app_bridge::{AppCall, AppError, PapInvokeStatus, PapPageFrame, PapPageResult};
use pikko_web_host::pap::{Carrier, DrawnView, PapSurface, Risk, Site, WaylandCarrier};
use pikko_web_host::view::emit_json;
use serde::Deserialize;
use serde_json::{Value, json};
use webkit6::prelude::*;
use webkit6::{LoadEvent, NavigationPolicyDecision, NavigationType, PolicyDecisionType, WebView};

use crate::inject::{self, Injected, PAP_HANDLER, PAP_WORLD, should_inject};
use crate::sendnet::{Decision, Navigation, STOPPED_WORDS, SendNet};
use crate::sites::AllowedSites;

/// The chrome's source.
pub const CHROME: u16 = 0;
/// The front tab's page's source.
pub const PAGE: u16 = 1;
/// How often the surface ends what has run out of time, while it has any.
const TICK: Duration = Duration::from_millis(250);
/// The longest an invoke's step holds the send net, when its deadline is
/// further off (agentd's longest wait for an app, `MAX_INVOKE_TIMEOUT_MS`).
const STEP_MS: u64 = 10_000;
/// The longest message the page-world script may post (a frame and its
/// wrapping).
const MAX_MESSAGE: usize = pikko_app_bridge::MAX_PAP_MESSAGE_BYTES;

/// What the page-world script posts.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum FromPage {
    Open { token: String },
    Frame { frame: PapPageFrame },
    Result { result: PapPageResult },
}

/// The page in the front tab, as the surface has it.
struct Front {
    view: WebView,
    load: SignalHandlerId,
    zoom: SignalHandlerId,
    /// The site stamped from the view's address.
    site: Option<Site>,
    /// The page-world script, while it is in the page.
    injected: Option<Injected>,
    /// The zoom the page's places were last scaled by.
    scale: f64,
}

/// One window's PAP provider. Made for ordinary windows only.
pub struct WindowPap {
    surface: RefCell<PapSurface>,
    chrome: WebView,
    window: gtk4::Window,
    /// Where the chrome (and the page area it holds) starts in the window.
    overlay: gtk4::Widget,
    sites: Rc<dyn AllowedSites>,
    script: &'static str,
    front: RefCell<Option<Front>>,
    /// Views whose content manager has the handler (each gets it once).
    handled: RefCell<Vec<WebView>>,
    /// The front page, for the carrier's question (it can't borrow `front`).
    shown: Rc<RefCell<Option<WebView>>>,
    injecting: Rc<Cell<bool>>,
    update_pending: Cell<bool>,
    /// Called when the allowed sites changed (the window's tab strip).
    sites_changed: RefCell<Option<Box<dyn Fn()>>>,
    /// The assistant's steps on pages now (Task 45m).
    net: RefCell<SendNet<WebView>>,
    me: RefCell<Weak<WindowPap>>,
}

impl WindowPap {
    /// The provider of `window`, whose chrome is `chrome`, drawn in
    /// `overlay` (the page views are placed over it).
    pub fn new(
        app_id: &str,
        window: &gtk4::ApplicationWindow,
        chrome: &WebView,
        overlay: &impl IsA<gtk4::Widget>,
        sites: Rc<dyn AllowedSites>,
        script: &'static str,
    ) -> Rc<WindowPap> {
        let shown: Rc<RefCell<Option<WebView>>> = Rc::default();
        let injecting = Rc::new(Cell::new(false));
        let (c, s, i) = (chrome.clone(), shown.clone(), injecting.clone());
        let carrier = WaylandCarrier::with_views(app_id, window, move || {
            let mut views = vec![DrawnView {
                view: c.clone(),
                paint: true,
            }];
            if i.get()
                && let Some(page) = s.borrow().clone()
            {
                views.push(DrawnView {
                    view: page,
                    paint: false,
                });
            }
            views
        });
        let lists = carrier.clone();
        let surface = PapSurface::for_browser(app_id, carrier, 1);
        let me = Rc::new(WindowPap {
            surface: RefCell::new(surface),
            chrome: chrome.clone(),
            window: window.clone().upcast(),
            overlay: overlay.as_ref().clone(),
            sites,
            script,
            front: RefCell::new(None),
            handled: RefCell::new(Vec::new()),
            shown,
            injecting,
            update_pending: Cell::new(false),
            sites_changed: RefCell::new(None),
            net: RefCell::new(SendNet::new()),
            me: RefCell::new(Weak::new()),
        });
        *me.me.borrow_mut() = Rc::downgrade(&me);
        // The shell's list of allowed sites, chunk by chunk (Task 45h).
        let weak = Rc::downgrade(&me);
        lists.on_sites(Box::new(move |(chunk, flags)| {
            if let Some(me) = weak.upgrade() {
                me.sites_came(&chunk, flags);
            }
        }));
        {
            let s = me.surface.borrow();
            let weak = Rc::downgrade(&me);
            s.set_page_sink(move |source, json| {
                if let Some(me) = weak.upgrade() {
                    me.send_to(source, json);
                }
            });
            let weak = Rc::downgrade(&me);
            s.on_observed(move |_| {
                if let Some(me) = weak.upgrade() {
                    me.update_later();
                }
            });
            let weak = Rc::downgrade(&me);
            s.set_wake(move || {
                let weak = weak.clone();
                glib::timeout_add_local(TICK, move || {
                    let Some(me) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let more = match me.surface.try_borrow() {
                        Ok(s) => s.tick(),
                        Err(_) => true,
                    };
                    if more {
                        glib::ControlFlow::Continue
                    } else {
                        glib::ControlFlow::Break
                    }
                });
            });
        }
        // Where the page view is follows the window's layout.
        let weak = Rc::downgrade(&me);
        window.connect_realize(move |w| {
            let Some(clock) = w.frame_clock() else { return };
            let weak = weak.clone();
            clock.connect_layout(move |_| {
                if let Some(me) = weak.upgrade() {
                    me.place();
                }
            });
        });
        me
    }

    /// One PAP call from the chrome's page (`pap_open`, `pap_close`,
    /// `pap_frame`, `pap_result`).
    pub fn chrome_call(&self, call: AppCall) -> Result<Value, String> {
        self.place();
        let Ok(mut s) = self.surface.try_borrow_mut() else {
            return Err("Busy.".into());
        };
        match call {
            AppCall::PapOpen { token } => s
                .source_open(CHROME, &token)
                .map(|on| json!({ "on": on }))
                .map_err(|e| e.words()),
            AppCall::PapClose => {
                s.source_close(CHROME);
                Ok(Value::Null)
            }
            AppCall::PapFrame { frame } => s
                .source_frame(CHROME, frame)
                .map(|()| Value::Null)
                .map_err(|e: AppError| {
                    glib::g_debug!("pikko-browser", "pap frame refused: {e}");
                    e.words()
                }),
            AppCall::PapResult { result } => {
                s.source_result(CHROME, result);
                Ok(Value::Null)
            }
            _ => Err("This app can't do that.".into()),
        }
    }

    /// The front tab's view is `view` now (`None`: no page is shown).
    pub fn set_front(&self, view: Option<&WebView>) {
        if self.front.borrow().as_ref().map(|f| &f.view) == view {
            return;
        }
        self.drop_front();
        let Some(view) = view else { return };
        self.handle(view);
        let weak = self.me.borrow().clone();
        let load = view.connect_load_changed(move |v, event| {
            if event == LoadEvent::Committed
                && let Some(me) = weak.upgrade()
            {
                me.committed(v);
            }
        });
        let weak = self.me.borrow().clone();
        let zoom = view.connect_zoom_level_notify(move |_| {
            if let Some(me) = weak.upgrade() {
                me.rescale();
            }
        });
        *self.front.borrow_mut() = Some(Front {
            view: view.clone(),
            load,
            zoom,
            site: site_of(view),
            injected: None,
            scale: view.zoom_level(),
        });
        *self.shown.borrow_mut() = Some(view.clone());
        self.stamp();
        self.update();
    }

    /// `view` is gone (its tab closed or went to sleep).
    pub fn forget(&self, view: &WebView) {
        if self
            .front
            .borrow()
            .as_ref()
            .is_some_and(|f| &f.view == view)
        {
            self.drop_front();
        }
        self.handled.borrow_mut().retain(|v| v != view);
        self.net.borrow_mut().disarm(view);
    }

    /// Calls `f` whenever the allowed sites change.
    pub fn on_sites_changed(&self, f: impl Fn() + 'static) {
        *self.sites_changed.borrow_mut() = Some(Box::new(f));
    }

    /// Whether a tab whose page is at `url` (the address it committed) may
    /// be named to the assistant: its site is allowed. A tab that may not
    /// is shown in the tab strip with no title for it (`data-pap-omit`).
    pub fn readable(&self, url: &str) -> bool {
        Site::from_url(url).is_some_and(|s| self.sites.allows(&s))
    }

    /// One chunk of the shell's list came: once a whole list has, the page
    /// is read, or no longer read, as it says, and the tab strip follows.
    fn sites_came(&self, chunk: &[u8], flags: u32) {
        if !self.sites.take_chunk(chunk, flags) {
            return;
        }
        self.update_later();
        if let Some(f) = self.sites_changed.borrow().as_ref() {
            f();
        }
    }

    /// Something that decides whether the page is read may have changed.
    pub fn update_later(&self) {
        if self.update_pending.replace(true) {
            return;
        }
        let weak = self.me.borrow().clone();
        glib::idle_add_local_once(move || {
            if let Some(me) = weak.upgrade() {
                me.update_pending.set(false);
                me.update();
            }
        });
    }

    /// Puts the page-world script in, or takes it out, as
    /// [`should_inject`] says now.
    fn update(&self) {
        let observed = self.surface.borrow().observed();
        let mut front = self.front.borrow_mut();
        let Some(f) = front.as_mut() else {
            self.injecting.set(false);
            return;
        };
        let allowed = f.site.as_ref().is_some_and(|s| self.sites.allows(s));
        let want = should_inject(true, observed, allowed);
        match (want, f.injected.is_some()) {
            (true, false) => {
                if let Some(site) = &f.site {
                    f.injected = Injected::add(&f.view, self.script, site);
                }
            }
            (false, true) => {
                if let Some(i) = f.injected.take() {
                    i.remove();
                }
                drop(front);
                // Its tree goes; the tab stays as its site alone.
                self.restamp();
                self.injecting.set(false);
                return;
            }
            _ => {}
        }
        self.injecting.set(f.injected.is_some());
    }

    /// The front page committed a load: the old page's tree goes, the
    /// tab is stamped with the new site, and the script follows.
    fn committed(&self, view: &WebView) {
        {
            let mut front = self.front.borrow_mut();
            let Some(f) = front.as_mut().filter(|f| &f.view == view) else {
                return;
            };
            f.site = site_of(view);
            f.scale = view.zoom_level();
            // The script from the page before was for its site.
            if let Some(i) = f.injected.take() {
                i.remove();
            }
        }
        self.restamp();
        self.injecting.set(false);
        self.update();
    }

    /// The page's zoom changed: its places are another size now, so it
    /// sends its tree again.
    fn rescale(&self) {
        let view = {
            let mut front = self.front.borrow_mut();
            let Some(f) = front.as_mut() else { return };
            f.scale = f.view.zoom_level();
            f.injected.as_ref().map(|i| i.view().clone())
        };
        if let Some(view) = view {
            inject::send(&view, r#"{"event":"pap_resync"}"#);
        }
    }

    /// The tab's source starts over: its tree goes (a new page there gets
    /// new ids), and the tab is the site the view shows.
    fn restamp(&self) {
        if let Ok(mut s) = self.surface.try_borrow_mut() {
            s.source_close(PAGE);
        }
        self.stamp();
    }

    fn stamp(&self) {
        let site = self.front.borrow().as_ref().and_then(|f| f.site.clone());
        if let Ok(s) = self.surface.try_borrow() {
            s.set_source_site(PAGE, site);
        }
        self.place();
    }

    /// Tells the surface where the chrome and the page view are in the
    /// window (the window's own top is the tracker list's notice, when it
    /// shows).
    fn place(&self) {
        let Ok(s) = self.surface.try_borrow() else {
            return;
        };
        let origin = self
            .overlay
            .compute_point(&self.window, &gtk4::graphene::Point::new(0.0, 0.0))
            .map_or((0, 0), |p| (p.x().round() as i32, p.y().round() as i32));
        s.set_origin(origin);
        let front = self.front.borrow();
        let Some(f) = front.as_ref() else { return };
        if let Some(b) = f.view.compute_bounds(&self.overlay)
            && f.view.is_visible()
        {
            s.set_source_place(
                PAGE,
                b.x().round() as i32,
                b.y().round() as i32,
                b.width().round().max(0.0) as i32,
                b.height().round().max(0.0) as i32,
            );
        }
    }

    fn drop_front(&self) {
        let Some(f) = self.front.borrow_mut().take() else {
            return;
        };
        f.view.disconnect(f.load);
        f.view.disconnect(f.zoom);
        if let Some(i) = f.injected {
            i.remove();
        }
        *self.shown.borrow_mut() = None;
        self.injecting.set(false);
        if let Ok(mut s) = self.surface.try_borrow_mut() {
            s.source_close(PAGE);
        }
    }

    /// Listens to the page-world script's handler in `view` (once).
    fn handle(&self, view: &WebView) {
        if self.handled.borrow().contains(view) {
            return;
        }
        let Some(ucm) = view.user_content_manager() else {
            return;
        };
        ucm.register_script_message_handler(PAP_HANDLER, Some(PAP_WORLD));
        let weak = self.me.borrow().clone();
        let v = view.downgrade();
        ucm.connect_script_message_received(Some(PAP_HANDLER), move |_, value| {
            let (Some(me), Some(v)) = (weak.upgrade(), v.upgrade()) else {
                return;
            };
            if value.is_string() {
                me.page_message(&v, &value.to_str());
            }
        });
        // The send net (Task 45m). Connected after the tab's own rules
        // (allowed schemes, "Send the form again?"), which only ever hold a
        // navigation back: what they let through is asked here.
        let weak = self.me.borrow().clone();
        view.connect_decide_policy(move |v, decision, kind| {
            if !matches!(
                kind,
                PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
            ) {
                return false;
            }
            let Some(me) = weak.upgrade() else {
                return false;
            };
            let Some(action) = decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
            else {
                return false;
            };
            let request = action.request();
            let method = request
                .as_ref()
                .and_then(|r| r.http_method())
                .map_or_else(|| "GET".to_string(), |m| m.to_string());
            let to = request
                .as_ref()
                .and_then(|r| r.uri())
                .map(|u| u.to_string())
                .unwrap_or_default();
            let from = v.uri().map(|u| u.to_string()).unwrap_or_default();
            let nav = Navigation {
                method: &method,
                form: matches!(
                    action.navigation_type(),
                    NavigationType::FormSubmitted | NavigationType::FormResubmitted
                ),
                from: &from,
                to: &to,
            };
            match me.net.borrow_mut().on_navigation(v, &nav, now_ms()) {
                Decision::Go => false,
                Decision::Stop => {
                    glib::g_message!(
                        "pikko-browser",
                        "send net: stopped a {} during a step",
                        if nav.form { "form" } else { "navigation" }
                    );
                    decision.ignore();
                    true
                }
            }
        });
        self.handled.borrow_mut().push(view.clone());
    }

    /// One message from the page-world script in `view`: taken only from
    /// the front page while it is read.
    fn page_message(&self, view: &WebView, raw: &str) {
        let scale = {
            let front = self.front.borrow();
            match front.as_ref() {
                Some(f) if &f.view == view && f.injected.is_some() => f.scale,
                _ => return,
            }
        };
        if raw.len() > MAX_MESSAGE {
            return self.resync(view);
        }
        let msg = match serde_json::from_str::<FromPage>(raw) {
            Ok(m) => m,
            // Not the contract's (a frame that names a site, say): refused.
            Err(_) => return self.resync(view),
        };
        self.place();
        let Ok(mut s) = self.surface.try_borrow_mut() else {
            return;
        };
        match msg {
            FromPage::Open { token } => match s.source_open(PAGE, &token) {
                Ok(on) => {
                    drop(s);
                    inject::send(
                        view,
                        &json!({"event": "pap_observed", "data": {"on": on}}).to_string(),
                    );
                }
                Err(_) => {
                    drop(s);
                    self.resync(view);
                }
            },
            FromPage::Frame { mut frame } => {
                scale_frame(&mut frame, scale);
                if s.source_frame(PAGE, frame).is_err() {
                    drop(s);
                    self.resync(view);
                }
            }
            FromPage::Result { mut result } => {
                // The net stopped the page sending meanwhile: the step says
                // so, whatever the page answered.
                let stopped = self
                    .net
                    .borrow_mut()
                    .result(view, result.request_id, now_ms());
                if stopped.is_some() {
                    result = PapPageResult {
                        request_id: result.request_id,
                        status: PapInvokeStatus::Refused,
                        result_seq: 0,
                        undo_token: None,
                        message: Some(STOPPED_WORDS.to_string()),
                    };
                }
                s.source_result(PAGE, result);
            }
        }
    }

    fn resync(&self, view: &WebView) {
        inject::send(view, r#"{"event":"pap_resync"}"#);
    }

    /// An event from the surface for one of its sources.
    fn send_to(&self, source: u16, json: &str) {
        match source {
            CHROME => emit_json(&self.chrome, json),
            PAGE => {
                let view = self.front.try_borrow().ok().and_then(|f| {
                    f.as_ref()
                        .and_then(|f| f.injected.as_ref().map(|i| i.view().clone()))
                });
                if let Some(view) = view {
                    self.arm(&view, json);
                    inject::send(&view, json);
                }
            }
            _ => {}
        }
    }
}

impl WindowPap {
    /// An invoke going to the page in `view` (`json`, the surface's
    /// `pap_invoke` event) arms the send net for its step: how far the
    /// helper says it was approved (none: read), and the address its node
    /// was judged to go to.
    fn arm(&self, view: &WebView, json: &str) {
        let Ok(ev) = serde_json::from_str::<Value>(json) else {
            return;
        };
        if ev["event"] != "pap_invoke" {
            return;
        }
        let Some(request_id) = ev["data"]["requestId"].as_u64() else {
            return;
        };
        let approved = match ev["approvedRisk"].as_str() {
            Some("change") => Risk::Change,
            Some("send") => Risk::Send,
            Some("delete") => Risk::Delete,
            Some("spend") => Risk::Spend,
            _ => Risk::Read,
        };
        let judged = ev["expect"]["address"].as_str().filter(|a| !a.is_empty());
        let now = now_ms();
        let until = match ev["data"]["deadlineUnixMs"]
            .as_str()
            .and_then(|d| d.parse::<u64>().ok())
        {
            Some(d) if d != 0 => d.min(now + STEP_MS),
            _ => now + STEP_MS,
        };
        self.net
            .borrow_mut()
            .arm(view.clone(), request_id, Some(approved), judged, until);
    }
}

/// Wall-clock Unix time in ms, as an invoke's deadline is.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The site of the page `view` shows, from the view's own address.
fn site_of(view: &WebView) -> Option<Site> {
    view.uri().and_then(|u| Site::from_url(&u))
}

/// A page gives its places in CSS pixels; at a zoom other than 1 its view
/// shows them that many times bigger.
fn scale_frame(frame: &mut PapPageFrame, zoom: f64) {
    if !zoom.is_finite() || zoom <= 0.0 || (zoom - 1.0).abs() < 1e-6 {
        return;
    }
    let nodes = match frame {
        PapPageFrame::Snapshot(s) => &mut s.nodes,
        PapPageFrame::Diff(d) => &mut d.upserts,
        _ => return,
    };
    let z = |v: i32| {
        (f64::from(v) * zoom)
            .round()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    };
    for b in nodes.iter_mut().filter_map(|n| n.bounds.as_mut()) {
        (b.x, b.y, b.w, b.h) = (z(b.x), z(b.y), z(b.w), z(b.h));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_messages_are_the_contracts() {
        let open: FromPage = serde_json::from_str(r#"{"kind":"open","token":"abc"}"#).unwrap();
        assert!(matches!(open, FromPage::Open { token } if token == "abc"));
        // A frame naming a site is no frame.
        let bad = r#"{"kind":"frame","frame":{"kind":"snapshot","seq":1,"root":1,"more":false,
            "nodes":[{"id":1,"role":"GenericContainer","site":"https://bank.example"}]}}"#;
        assert!(serde_json::from_str::<FromPage>(bad).is_err());
        let extra = r#"{"kind":"open","token":"abc","site":"https://bank.example"}"#;
        assert!(serde_json::from_str::<FromPage>(extra).is_err());
        assert!(serde_json::from_str::<FromPage>(r#"{"kind":"invoke"}"#).is_err());
    }

    #[test]
    fn places_follow_the_zoom() {
        let mut f: PapPageFrame = serde_json::from_str(
            r#"{"kind":"snapshot","seq":1,"root":1,"more":false,
                "nodes":[{"id":1,"role":"GenericContainer","bounds":{"x":10,"y":20,"w":100,"h":30}}]}"#,
        )
        .unwrap();
        scale_frame(&mut f, 1.5);
        let PapPageFrame::Snapshot(s) = &f else {
            panic!()
        };
        let b = s.nodes[0].bounds.unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (15, 30, 150, 45));
        scale_frame(&mut f, 1.0);
        let PapPageFrame::Snapshot(s) = &f else {
            panic!()
        };
        assert_eq!(s.nodes[0].bounds.unwrap().w, 150);
    }
}
