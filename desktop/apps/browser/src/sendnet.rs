//! The send net (Task 45m): while one of the assistant's steps runs on a
//! page, approved below send, the page can't send anything. A form
//! submission, any request that isn't a GET (a POST), and a move to another
//! site are stopped, and the step answers [`STOPPED_WORDS`]. A move to the
//! site of the link that was judged (its `expect` address) is the step's
//! own, and goes.
//!
//! The net is armed only by an invoke on the page (the helper's
//! `approved_risk`; none counts as read), and stays [`LINGER_MS`] after its
//! result, so a page that waits for the answer before it sends is stopped
//! too. Outside a step (the person's own clicks and typing) it never stops
//! anything. A step approved at send or higher was asked about, and goes.
//!
//! WebKit's navigation actions don't say which frame they are for, so a
//! frame moved to another site during a step is stopped as well. Requests a
//! page makes without navigating (its own scripts' fetches, pictures) are
//! not the net's: they carry nothing the page didn't already hold, and the
//! assistant's typing into a page is asked about first (Task 44f).

use pikko_browser_core::Origin;
pub use pikko_web_host::pap::Risk;

/// What a step answers when the net stopped something.
pub const STOPPED_WORDS: &str = pikko_web_host::pap::SEND_STOPPED;
/// How long the net stays after a step's result, in ms.
pub const LINGER_MS: u64 = 1_000;

/// Whether a send goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Go,
    Stop,
}

/// A step's net stopped something: its result says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

/// One navigation WebKit asks about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Navigation<'a> {
    /// The request's method ("GET").
    pub method: &'a str,
    /// A form is submitted (or submitted again).
    pub form: bool,
    /// The address of the tab's page now.
    pub from: &'a str,
    /// Where it goes.
    pub to: &'a str,
}

#[derive(Debug, Clone)]
struct Step<K> {
    tab: K,
    request_id: u64,
    approved: Risk,
    /// The site of the link or form that was judged, if any.
    judged: Option<Origin>,
    /// The net holds until then (ms).
    until_ms: u64,
    answered: bool,
    stopped: bool,
}

/// The steps running now, one at most per tab.
#[derive(Debug, Clone)]
pub struct SendNet<K> {
    steps: Vec<Step<K>>,
}

impl<K: PartialEq + Clone> Default for SendNet<K> {
    fn default() -> Self {
        SendNet::new()
    }
}

impl<K: PartialEq + Clone> SendNet<K> {
    pub fn new() -> SendNet<K> {
        SendNet { steps: Vec::new() }
    }

    /// A step, `request_id`, starts on `tab`: approved at `approved` (none:
    /// read), on a node judged to go to `judged` (a link's or a form's full
    /// address), until `until_ms` at the latest. It replaces any step there.
    pub fn arm(
        &mut self,
        tab: K,
        request_id: u64,
        approved: Option<Risk>,
        judged: Option<&str>,
        until_ms: u64,
    ) {
        self.disarm(&tab);
        self.steps.push(Step {
            tab,
            request_id,
            approved: approved.unwrap_or(Risk::Read),
            judged: judged.and_then(Origin::from_url),
            until_ms,
            answered: false,
            stopped: false,
        });
    }

    /// The tab is gone, or its page is: no step holds it.
    pub fn disarm(&mut self, tab: &K) {
        self.steps.retain(|s| &s.tab != tab);
    }

    /// The step on `tab` that holds it now and was approved below send.
    fn holding(&mut self, tab: &K, now_ms: u64) -> Option<&mut Step<K>> {
        self.steps.retain(|s| now_ms <= s.until_ms);
        self.steps
            .iter_mut()
            .find(|s| &s.tab == tab && s.approved < Risk::Send)
    }

    /// Whether a step holds `tab` now.
    pub fn armed(&mut self, tab: &K, now_ms: u64) -> bool {
        self.holding(tab, now_ms).is_some()
    }

    /// A form on `tab` is about to be submitted.
    pub fn on_submit(&mut self, tab: &K, now_ms: u64) -> Decision {
        match self.holding(tab, now_ms) {
            Some(s) => {
                s.stopped = true;
                Decision::Stop
            }
            None => Decision::Go,
        }
    }

    /// `tab` (or a frame in it) is about to go somewhere.
    pub fn on_navigation(&mut self, tab: &K, nav: &Navigation, now_ms: u64) -> Decision {
        let Some(s) = self.holding(tab, now_ms) else {
            return Decision::Go;
        };
        let get = nav.method.eq_ignore_ascii_case("GET") || nav.method.eq_ignore_ascii_case("HEAD");
        let local = nav.to.starts_with("about:");
        let to = Origin::from_url(nav.to);
        let here = to.is_some() && to == Origin::from_url(nav.from);
        let judged = to.is_some() && to == s.judged;
        if !nav.form && get && (local || here || judged) {
            return Decision::Go;
        }
        s.stopped = true;
        Decision::Stop
    }

    /// Step `request_id`'s result is in on `tab`: whether the net stopped
    /// something meanwhile. The net stays [`LINGER_MS`] longer.
    pub fn result(&mut self, tab: &K, request_id: u64, now_ms: u64) -> Option<Stopped> {
        let s = self
            .steps
            .iter_mut()
            .find(|s| &s.tab == tab && s.request_id == request_id && !s.answered)?;
        s.answered = true;
        s.until_ms = s.until_ms.min(now_ms.saturating_add(LINGER_MS));
        s.stopped.then_some(Stopped)
    }
}
