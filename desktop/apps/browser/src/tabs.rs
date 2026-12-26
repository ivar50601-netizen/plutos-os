//! The window's tabs: one WebKit view per awake tab, kept in step with
//! `pikko_browser_core::tabs::Tabs`, the browser's own record.
//!
//! Task 45c:
//! - Every tab change and every page a tab commits saves the session file
//!   (shortly after, once for a burst), so a crash loses at most a moment.
//!   A private window keeps no session file, history or bookmarks.
//! - A link with a target (WebKit's `create` signal) opens a tab after its
//!   opener's tab, never a new window.
//! - History records each page a tab finishes loading (not one that
//!   failed); suggestions read it and the bookmarks, and nothing else.
//! - The session file keeps each tab's address, title and scroll, never
//!   WebKit's saved state; a restored tab loads its address with a GET.
//! - A load that would send a form again (a reload or a step back to a page
//!   a form made) waits for the person's answer (`browser_resend`). A
//!   reopened tab loads its address with a GET.
//! - A load that failed after a newer one began never shows an error page
//!   over the newer page: the browser handles every failed load itself and
//!   shows its own static page (never WebKit's) only for the tab's current
//!   load.
//! - A page that asks before it is closed (`beforeunload`) is noted, and the
//!   restart after an update first asks every page ([`PageTabs::close_check`]).
//!
//! Task 45b's rules for what the address bar and the lock show, per tab: the
//! address and lock of the page the tab has committed, never of a load that
//! has not committed; what the person typed, marked not secure, until its
//! page commits; a same-page navigation only on the committed page's site;
//! a certificate error shows the browser's own page with no way on.
//!
//! Task 45f: a background tab sleeps (its view and web process go, its
//! history is kept in memory) by `pikko_browser_core::sleep::SleepPolicy`,
//! every [`sleep::TICK`] and on every tab change; a woken tab never sends a
//! form again ([`sleep::restore`]); a page over the memory limit in the back
//! is stopped.
//!
//! Where the front tab's view is shown is the window's business
//! ([`PageHost`]).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk4::{gio, glib};
use pikko_app_bridge::{
    BrowserFirstRun, BrowserStart, BrowserState, EngineView, Security, StartRead, StartSite,
    Suggestion, TabView,
};
use pikko_browser_core::bookmarks::Bookmarks;
use pikko_browser_core::handoff::{Needs, known_site};
use pikko_browser_core::history::History;
use pikko_browser_core::omnibox::{self, Input, Omnibox};
use pikko_browser_core::search::{self, ENGINES, read_choice, search_url, write_choice};
use pikko_browser_core::session::{SavedSession, SessionFile};
use pikko_browser_core::sleep::{MemoryUse, memory_use};
use pikko_browser_core::start;
use pikko_browser_core::tabs::{TabId, TabState, Tabs};
use pikko_browser_core::{Origin, Profile, SleepPolicy, read_memory};
use serde_json::{Value, json};
use webkit6::prelude::*;
use webkit6::{
    LoadEvent, NavigationPolicyDecision, NavigationType, PolicyDecision, PolicyDecisionType,
    ScriptDialogType, WebView,
};

use crate::errors::{LoadError, error_page};
use crate::sleep::{self, Note, Outcome, SleptTab, TabWatch};
use crate::views::PageViews;

/// How long after a change the session file is written.
const SAVE_DELAY: Duration = Duration::from_millis(250);
/// The script world our own small scripts (scroll) run in: never the page's.
const SESSION_WORLD: &str = "plutos-session";
/// How long the restart after an update waits for every page to answer.
const AUTO_CLOSE_CHECK: Duration = Duration::from_secs(3);
/// How long a restart the person asked for waits (a page may ask them).
const ASKED_CLOSE_CHECK: Duration = Duration::from_secs(120);
/// The world the test hooks count a page's controls in (never the page's own).
const TEST_WORLD: &str = "pikko-test";

/// What a window's tabs open with and keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// Plutos Browser's window: the last session's tabs, history, bookmarks
    /// and the search engine (none of it in a private window).
    Browser,
    /// A ready-made web app's: it opens on `home`, never on an empty tab, and
    /// keeps no history list or bookmarks. Its pages come back only after the
    /// restart that finishes an update (`resume`).
    WebApp { home: String, resume: bool },
}

/// Where the window shows the tabs' views, and how it hears of changes.
pub trait PageHost {
    /// A tab's view exists (it is not shown yet): the window adds what it
    /// keeps per view (downloads, find, site permissions, saved passwords).
    fn add(&self, id: TabId, view: &WebView);
    /// A tab's view is gone.
    fn remove(&self, view: &WebView);
    /// This view is the front tab's now.
    fn show(&self, view: &WebView);
    /// Something the chrome shows changed (`browser_state`).
    fn changed(&self);
    /// Another event for the chrome (`browser_resend`).
    fn event(&self, name: &str, data: Value);
}

/// What the browser knows about the page one tab's view shows: Task 45b's
/// address-bar rules, kept per view.
#[derive(Default)]
struct Shown {
    /// The address whose certificate failed, while the browser's page shows.
    failed_tls: RefCell<Option<String>>,
    /// The load just started is the browser's own page (an error page, a
    /// stopped page): it keeps the failure and the tab's note.
    alternate: Cell<bool>,
    /// Test hooks: the links, buttons and fields on the page, counted in a
    /// world of the test's own once it has loaded, with the document's own
    /// address.
    controls: RefCell<Option<(String, i32)>>,
    /// Counts the loads started, so a count from an older document is dropped.
    loads: Cell<u64>,
    /// The address and lock of the page on screen, taken when it committed.
    committed: RefCell<(String, Security)>,
    /// What the person typed, while its load has not committed.
    typed: RefCell<Option<String>>,
    /// A load has started and has neither committed nor finished.
    provisional: Cell<bool>,
    /// Between a load's start and its commit (Task 45d): no page is
    /// committed, so no site may be asked about or decided for.
    between: Cell<bool>,
}

/// One awake tab: its view, its address-bar record and its sleep watch.
struct Page {
    view: WebView,
    shown: Rc<Shown>,
    watch: TabWatch,
}

/// Asking every page whether it may close, before a restart.
struct CloseCheck {
    waiting: HashSet<TabId>,
    /// The browser asks by itself (after an update): a page that asks is
    /// answered "stay" and the restart waits. Otherwise the person asked,
    /// and WebKit asks them about such a page.
    auto: bool,
    blocked: bool,
    done: Option<Box<dyn FnOnce(bool)>>,
}

pub struct PageTabs {
    views: Rc<PageViews>,
    host: Rc<dyn PageHost>,
    tabs: RefCell<Tabs>,
    pages: RefCell<HashMap<TabId, Page>>,
    /// Sleeping tabs' history (Task 45f), in memory only.
    slept: RefCell<HashMap<TabId, SleptTab>>,
    /// Task 45f's notes on tabs.
    notes: RefCell<HashMap<TabId, Note>>,
    /// Tabs just woken: their note stays through the reload.
    waking: RefCell<HashSet<TabId>>,
    policy: SleepPolicy,
    history: Option<History>,
    bookmarks: Option<Bookmarks>,
    /// `None` in a private window: nothing is kept.
    session_path: Option<PathBuf>,
    engine_path: PathBuf,
    private: bool,
    keep: Keep,
    started: Instant,
    last_input: Cell<Instant>,
    save_queued: Cell<bool>,
    /// The address each tab was last asked to load (by us or by the page).
    requested: RefCell<HashMap<TabId, String>>,
    /// Tabs opened empty that have shown no page yet: the chrome's new tab
    /// page stands where theirs would be. Never a popup, whose page may be
    /// written into it with no address of its own.
    fresh: RefCell<HashSet<TabId>>,
    /// Tabs whose last load failed (kept out of history).
    failed: RefCell<HashSet<TabId>>,
    /// Scroll to put back once a restored page has loaded.
    pending_scroll: RefCell<HashMap<TabId, u32>>,
    /// A load that would send a form again, waiting for the person.
    resend: RefCell<Option<(TabId, PolicyDecision)>>,
    close_check: RefCell<Option<CloseCheck>>,
    close_check_round: Cell<u32>,
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

/// A test hook's value: always `None` in a build without test hooks.
fn test_hook(name: &str) -> Option<std::ffi::OsString> {
    if cfg!(feature = "test-hooks") {
        std::env::var_os(name)
    } else {
        None
    }
}

impl PageTabs {
    /// The tabs of one window. A private window's (`views.is_private()`)
    /// open no history, bookmarks or session file, and write nothing to
    /// `profile`; they only read the search engine the person chose.
    pub fn new(
        views: Rc<PageViews>,
        profile: &Profile,
        host: Rc<dyn PageHost>,
        keep: Keep,
    ) -> Rc<PageTabs> {
        let private = views.is_private();
        let open = |name: &str| profile.data.join(name);
        let (history, bookmarks) = if private || keep != Keep::Browser {
            (None, None)
        } else {
            (
                History::open(&open("history.sqlite"))
                    .map_err(|e| eprintln!("pikko-browser: history is off: {e}"))
                    .ok(),
                Bookmarks::open(&open("bookmarks.sqlite"))
                    .map_err(|e| eprintln!("pikko-browser: bookmarks are off: {e}"))
                    .ok(),
            )
        };
        let tabs = Rc::new(PageTabs {
            views,
            host,
            tabs: RefCell::new(Tabs::new()),
            pages: RefCell::new(HashMap::new()),
            slept: RefCell::new(HashMap::new()),
            notes: RefCell::new(HashMap::new()),
            waking: RefCell::new(HashSet::new()),
            policy: SleepPolicy::default(),
            history,
            bookmarks,
            session_path: (!private).then(|| open("session.json")),
            engine_path: open("search-engine"),
            private,
            keep,
            started: Instant::now(),
            last_input: Cell::new(Instant::now()),
            save_queued: Cell::new(false),
            requested: RefCell::new(HashMap::new()),
            fresh: RefCell::new(HashSet::new()),
            failed: RefCell::new(HashSet::new()),
            pending_scroll: RefCell::new(HashMap::new()),
            resend: RefCell::new(None),
            close_check: RefCell::new(None),
            close_check_round: Cell::new(0),
        });
        // Tab sleep looks at the tabs every tick (and on every tab change).
        let weak = Rc::downgrade(&tabs);
        glib::timeout_add_local(sleep::TICK, move || match weak.upgrade() {
            Some(t) => {
                t.sleep_tick();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        tabs
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis().min(u64::MAX as u128) as u64
    }

    pub fn is_private(&self) -> bool {
        self.private
    }

    /// The bookmarks store (`None` in a private window, or when it can't open).
    pub fn bookmarks(&self) -> Option<&Bookmarks> {
        self.bookmarks.as_ref()
    }

    /// Brings back the last session's tabs (never in a private window), or
    /// opens one new tab; then `url` (from the command line) in a new tab in
    /// front.
    pub fn start(self: &Rc<Self>, url: Option<&str>) {
        let restores = !matches!(self.keep, Keep::WebApp { resume: false, .. });
        let saved = self
            .session_path
            .as_deref()
            .filter(|_| restores)
            .and_then(SessionFile::load)
            .and_then(|s| s.windows.into_iter().next());
        match saved {
            None => {
                self.open_tab(url.unwrap_or(&self.home()), None, true);
            }
            Some(saved) => {
                let restored = Tabs::restore(&saved);
                let list: Vec<TabState> = restored.list().to_vec();
                let pages: Vec<_> = list
                    .iter()
                    .map(|s| restored.page(s.id).cloned().unwrap_or_default())
                    .collect();
                *self.tabs.borrow_mut() = restored;
                self.tabs.borrow_mut().set_now(self.now_ms());
                for (s, page) in list.iter().zip(pages) {
                    let view = self.views.create();
                    self.attach(s.id, &view);
                    if s.front && url.is_none() {
                        self.load_restored(s.id, &view, &page.url, page.scroll);
                        self.host.show(&view);
                    }
                }
                if let Some(url) = url {
                    let front = self.front();
                    self.open_tab(url, Some(front), true);
                }
            }
        }
        self.host.changed();
    }

    /// Opens a tab after `after` (or at the end) showing `url` (nothing for
    /// an empty one), in front if `front`.
    pub fn open_tab(self: &Rc<Self>, url: &str, after: Option<TabId>, front: bool) -> TabId {
        let id = self.tabs.borrow_mut().open(url, after);
        let view = self.views.create();
        self.attach(id, &view);
        if url.is_empty() {
            self.fresh.borrow_mut().insert(id);
        } else {
            self.load(id, &view, url);
        }
        if front || self.tabs.borrow().front() == id {
            self.switch(id);
        }
        self.changed();
        id
    }

    /// Puts a tab in front; a restored tab loads now, the first time it
    /// shows, and a sleeping tab wakes (Task 45f).
    pub fn switch(self: &Rc<Self>, id: TabId) {
        let was_asleep = {
            let mut tabs = self.tabs.borrow_mut();
            tabs.set_now(self.now_ms());
            let Some(i) = tabs.index_of(id) else { return };
            let asleep = !tabs.list()[i].awake;
            tabs.switch(id);
            asleep
        };
        if was_asleep {
            let slept = self.slept.borrow_mut().remove(&id);
            match (slept, self.view(id)) {
                (Some(slept), _) => self.wake(id, &slept),
                (None, Some(view)) => {
                    let page = self.tabs.borrow().page(id).cloned().unwrap_or_default();
                    self.load_restored(id, &view, &page.url, page.scroll);
                }
                (None, None) => {
                    let page = self.tabs.borrow().page(id).cloned().unwrap_or_default();
                    let view = self.views.create();
                    self.attach(id, &view);
                    self.load_restored(id, &view, &page.url, page.scroll);
                }
            }
        }
        let Some(view) = self.view(id) else { return };
        self.host.show(&view);
        self.changed();
    }

    /// A sleeping tab wakes: a new view, its history back, its page loaded
    /// again with "Reloaded to save memory"; a page a form made is never
    /// sent again ("Reload to send the form again?").
    fn wake(self: &Rc<Self>, id: TabId, slept: &SleptTab) {
        let view = self.views.create();
        self.attach(id, &view);
        self.notes.borrow_mut().insert(id, Note::Reloaded);
        self.waking.borrow_mut().insert(id);
        let weak = Rc::downgrade(self);
        sleep::restore(&view, slept, move || {
            if let Some(t) = weak.upgrade() {
                t.notes.borrow_mut().insert(id, Note::Resubmit);
                t.host.changed();
            }
        });
    }

    /// What a window with no page opens: nothing in the browser (an empty
    /// tab), a web app's own start page in its window.
    fn home(&self) -> String {
        match &self.keep {
            Keep::Browser => String::new(),
            Keep::WebApp { home, .. } => home.clone(),
        }
    }

    /// Closes a tab; it can be reopened on its address. The last tab's
    /// close leaves a new empty tab (a web app's start page in its window).
    pub fn close(self: &Rc<Self>, id: TabId) {
        let closed = {
            let mut tabs = self.tabs.borrow_mut();
            tabs.set_now(self.now_ms());
            tabs.close(id)
        };
        if closed.is_none() {
            return;
        }
        self.slept.borrow_mut().remove(&id);
        self.fresh.borrow_mut().remove(&id);
        self.notes.borrow_mut().remove(&id);
        let removed = self.pages.borrow_mut().remove(&id);
        if let Some(page) = removed {
            self.host.remove(&page.view);
        }
        let front = self.tabs.borrow().front();
        if front == TabId(0) {
            self.open_tab(&self.home(), None, true);
        } else {
            self.switch(front);
        }
        self.changed();
    }

    /// Brings back the last closed tab, where it was, on its address.
    pub fn reopen(self: &Rc<Self>) -> Option<TabId> {
        let id = self.tabs.borrow_mut().reopen()?;
        let page = self.tabs.borrow().page(id).cloned().unwrap_or_default();
        let view = self.views.create();
        self.attach(id, &view);
        // Its address, loaded with a GET. Its back list is not given back:
        // an item in it may be a page a form made, and WebKit can send that
        // form again without asking when the item is loaded.
        self.load_restored(id, &view, &page.url, page.scroll);
        self.host.show(&view);
        self.changed();
        Some(id)
    }

    /// Loads an address in a tab (a GET).
    fn load(&self, id: TabId, view: &WebView, url: &str) {
        self.requested.borrow_mut().insert(id, url.to_string());
        self.failed.borrow_mut().remove(&id);
        view.load_uri(url);
    }

    /// Loads a restored tab's address (a GET, web pages only) and puts its
    /// scroll back once it has loaded.
    fn load_restored(&self, id: TabId, view: &WebView, url: &str, scroll: u32) {
        if !is_web(url) {
            self.fresh.borrow_mut().insert(id);
            return;
        }
        if scroll > 0 {
            self.pending_scroll.borrow_mut().insert(id, scroll);
        }
        self.load(id, view, url);
    }

    /// The person's answer to "Send the form again?".
    pub fn resend(&self, send: bool) {
        let waiting = self.resend.borrow_mut().take();
        if let Some((_, decision)) = waiting {
            if send {
                decision.use_();
            } else {
                decision.ignore();
            }
        }
        self.host.changed();
    }

    /// Sends the chrome an event.
    pub fn tell_chrome(&self, name: &str, data: Value) {
        self.host.event(name, data);
    }

    /// The tab whose load waits for "Send the form again?" (0 for none).
    pub fn pending_resend(&self) -> u32 {
        self.resend.borrow().as_ref().map_or(0, |(id, _)| id.0)
    }

    /// Asks every awake page whether it may close (`try_close`), then calls
    /// `done(true)` if all may. With `auto` (the restart after an update)
    /// a page that asks before closing is answered "stay" and `done(false)`
    /// follows; otherwise WebKit asks the person about it. Nothing is
    /// closed either way.
    pub fn close_check(self: &Rc<Self>, auto: bool, done: impl FnOnce(bool) + 'static) {
        if self.close_check.borrow().is_some() {
            return;
        }
        let ids: Vec<TabId> = self
            .tabs
            .borrow()
            .list()
            .iter()
            .filter(|s| s.awake)
            .map(|s| s.id)
            .filter(|id| {
                self.view(*id)
                    .and_then(|v| v.uri())
                    .is_some_and(|u| !u.is_empty())
            })
            .collect();
        let round = self.close_check_round.get().wrapping_add(1);
        self.close_check_round.set(round);
        *self.close_check.borrow_mut() = Some(CloseCheck {
            waiting: ids.iter().copied().collect(),
            auto,
            blocked: false,
            done: Some(Box::new(done)),
        });
        for id in ids {
            if let Some(v) = self.view(id) {
                v.try_close();
            }
        }
        self.close_check_step();
        let weak = Rc::downgrade(self);
        let wait = if auto {
            AUTO_CLOSE_CHECK
        } else {
            ASKED_CLOSE_CHECK
        };
        glib::timeout_add_local_once(wait, move || {
            if let Some(t) = weak.upgrade()
                && t.close_check_round.get() == round
            {
                t.close_check_finish(false);
            }
        });
    }

    fn close_check_step(&self) {
        let all_answered = self
            .close_check
            .borrow()
            .as_ref()
            .is_some_and(|c| c.waiting.is_empty());
        if all_answered {
            self.close_check_finish(true);
        }
    }

    fn close_check_finish(&self, answered: bool) {
        let check = self.close_check.borrow_mut().take();
        if let Some(mut c) = check
            && let Some(done) = c.done.take()
        {
            done(answered && !c.blocked);
        }
    }

    pub fn move_to(self: &Rc<Self>, id: TabId, to: usize) {
        self.tabs.borrow_mut().move_to(id, to);
        self.changed();
    }

    /// Opens what was typed in the front tab: an address, or a search with
    /// the chosen engine. What was typed shows, marked not secure, until its
    /// page commits.
    pub fn navigate(self: &Rc<Self>, input: &str) -> Result<(), String> {
        let url = match omnibox::classify(input) {
            Input::Address(url) => url,
            Input::Words(words) if words.is_empty() => return Ok(()),
            Input::Words(words) => search_url(self.engine(), &words),
        };
        self.open_in_front(&url)
    }

    /// Opens an http or https address the person chose (typed, a
    /// suggestion, a bookmark) in the front tab.
    pub fn open_in_front(self: &Rc<Self>, url: &str) -> Result<(), String> {
        let front = self.tabs.borrow().front();
        let view = self.view(front).ok_or("There's no tab to open it in.")?;
        if let Some(page) = self.pages.borrow().get(&front) {
            page.shown.typed.replace(Some(url.to_string()));
        }
        self.load(front, &view, url);
        view.grab_focus();
        self.host.changed();
        Ok(())
    }

    /// Reload in the front tab. On a woken tab whose page came from a form
    /// ("Reload to send the form again?"), this is the person's yes: the
    /// form is sent ([`sleep::send_again`]). Any other reload of a page a
    /// form made asks first (`browser_resend`).
    pub fn reload(&self) {
        let front = self.front();
        let Some(view) = self.view(front) else { return };
        let resubmit = {
            let mut notes = self.notes.borrow_mut();
            if notes.get(&front) == Some(&Note::Resubmit) {
                notes.remove(&front);
                true
            } else {
                false
            }
        };
        if resubmit {
            sleep::send_again(&view);
        } else {
            view.reload();
        }
        self.host.changed();
    }

    /// Suggestions for the address bar: this computer's history and bookmarks.
    pub fn suggest(&self, text: &str) -> Vec<Suggestion> {
        let found = match (&self.history, &self.bookmarks) {
            (Some(h), Some(b)) => Omnibox::new(h, b).suggest(text),
            _ if text.trim().is_empty() => Vec::new(),
            _ => vec![omnibox::Suggestion::Search {
                words: text.trim().to_string(),
            }],
        };
        found
            .into_iter()
            .map(|s| match s {
                omnibox::Suggestion::Open { url, title } => Suggestion::Open { url, title },
                omnibox::Suggestion::Search { words } => Suggestion::Search { words },
            })
            .collect()
    }

    /// What a new tab shows: this computer's history and bookmarks, and
    /// nothing in a private window, which reads neither.
    pub fn start_page(&self) -> BrowserStart {
        let found = start::start(self.history.as_ref(), self.bookmarks.as_ref());
        BrowserStart {
            sites: found
                .sites
                .into_iter()
                .map(|s| StartSite {
                    url: s.url,
                    name: s.name,
                })
                .collect(),
            reading: found
                .reading
                .into_iter()
                .map(|r| StartRead {
                    url: r.url,
                    title: r.title,
                    site: r.site,
                    last_ms: r.last_ms,
                })
                .collect(),
        }
    }

    /// The engine chosen at first run, else the default.
    pub fn engine(&self) -> &'static search::SearchEngine {
        read_choice(&self.engine_path).unwrap_or_else(search::default_engine)
    }

    /// No engine was chosen yet: the chrome asks (`browser_first_run`).
    /// Never in a private window, which keeps no answer, nor in a web app's,
    /// which has nothing to search from.
    pub fn first_run(&self) -> Option<BrowserFirstRun> {
        let asks = !self.private && self.keep == Keep::Browser;
        (asks && read_choice(&self.engine_path).is_none()).then(|| BrowserFirstRun {
            engines: ENGINES
                .iter()
                .map(|e| EngineView {
                    id: e.id.into(),
                    name: e.name.into(),
                })
                .collect(),
        })
    }

    pub fn choose_engine(&self, id: &str) -> Result<(), String> {
        if self.private {
            return Err("A private window keeps no choices.".to_string());
        }
        write_choice(&self.engine_path, id)
            .map_err(|_| "That search engine isn't on the list.".to_string())
    }

    /// Clears history: the visits, closed tabs, sleeping tabs' back lists,
    /// and every tab's back list (each tab is given a fresh view on the page
    /// it shows).
    pub fn clear_history(self: &Rc<Self>) -> Result<(), String> {
        if let Some(h) = &self.history {
            h.clear()
                .map_err(|e| format!("History could not be cleared: {e}"))?;
        }
        self.tabs.borrow_mut().forget_history();
        self.slept.borrow_mut().clear();
        let ids: Vec<TabId> = self.tabs.borrow().list().iter().map(|s| s.id).collect();
        let front = self.tabs.borrow().front();
        for id in ids {
            let url = self
                .tabs
                .borrow()
                .page(id)
                .map(|p| p.url.clone())
                .unwrap_or_default();
            let old = self.pages.borrow_mut().remove(&id);
            if let Some(old) = old {
                self.host.remove(&old.view);
            }
            let view = self.views.create();
            self.attach(id, &view);
            if id == front {
                self.load_restored(id, &view, &url, 0);
                self.host.show(&view);
            } else if let Some(s) = self.tabs.borrow_mut().state_mut(id) {
                // Loads when it is next shown.
                s.awake = false;
            }
        }
        self.save_now();
        self.host.changed();
        Ok(())
    }

    /// What the chrome shows. A tab's address and lock are those of the page
    /// it committed (Task 45b), or what the person typed marked not secure;
    /// a tab that has shown nothing yet (restored, asleep) shows its saved
    /// address.
    pub fn state(&self) -> BrowserState {
        self.state_with(&|_| false)
    }

    /// [`state`](Self::state), each tab `readable` when `readable` says so
    /// of the address its page committed (its saved one while it has none).
    pub fn state_with(&self, readable: &dyn Fn(&str) -> bool) -> BrowserState {
        let tabs = self.tabs.borrow();
        let pages = self.pages.borrow();
        let notes = self.notes.borrow();
        BrowserState {
            tabs: tabs
                .list()
                .iter()
                .map(|s| {
                    let record = tabs.page(s.id).cloned().unwrap_or_default();
                    let page = pages.get(&s.id);
                    let view = page.map(|p| &p.view);
                    let (url, security) = match page {
                        Some(p) => match p.shown.typed.borrow().clone() {
                            Some(typed) => (typed, Security::NotSecure),
                            None => {
                                let committed = p.shown.committed.borrow().clone();
                                if committed.0.is_empty() {
                                    (record.url.clone(), Security::NotSecure)
                                } else {
                                    committed
                                }
                            }
                        },
                        None => (record.url.clone(), Security::NotSecure),
                    };
                    let needs_firefox =
                        Origin::from_url(&url)
                            .and_then(|o| known_site(&o))
                            .map(|n| match n {
                                Needs::Drm => "drm".to_string(),
                                Needs::Calls => "calls".to_string(),
                            });
                    let committed = page
                        .map(|p| p.shown.committed.borrow().0.clone())
                        .filter(|c| !c.is_empty())
                        .unwrap_or_else(|| record.url.clone());
                    TabView {
                        blank: self.is_blank(s.id),
                        readable: readable(&committed),
                        id: s.id.0,
                        pinned: record.pinned,
                        muted: record.muted,
                        group: record.group,
                        security,
                        title: record.title,
                        url,
                        loading: view.is_some_and(|v| v.is_loading()),
                        can_back: view.is_some_and(|v| v.can_go_back()),
                        can_forward: view.is_some_and(|v| v.can_go_forward()),
                        note: notes.get(&s.id).map(|n| n.text().to_string()),
                        needs_firefox,
                    }
                })
                .collect(),
            window: tabs.window().0,
            private: self.private,
            front: tabs.front().0,
            refused: false,
            web_app: None,
            tools: Default::default(),
        }
    }

    /// The tabs' flags, for the restart rule and tab sleep: Task 45c's
    /// record (pinned, paired, sound, asks before closing) with what Task
    /// 45f's watch sees on each awake view.
    pub fn states(&self) -> Vec<TabState> {
        let core = self.tabs.borrow().states();
        let pages = self.pages.borrow();
        core.into_iter()
            .map(|s| match pages.get(&s.id) {
                Some(p) if s.awake => {
                    let w = p.watch.state(s.id, s.front, s.last_shown_ms);
                    TabState {
                        playing: w.playing || s.playing,
                        asks_before_close: w.asks_before_close || s.asks_before_close,
                        assistant: s.assistant,
                        pinned: s.pinned,
                        paired: s.paired,
                        ..w
                    }
                }
                _ => TabState { awake: false, ..s },
            })
            .collect()
    }

    pub fn front(&self) -> TabId {
        self.tabs.borrow().front()
    }

    /// The tab was opened empty, has shown no page yet, and none is on its
    /// way.
    pub fn is_blank(&self, id: TabId) -> bool {
        self.fresh.borrow().contains(&id)
            && self
                .pages
                .borrow()
                .get(&id)
                .is_none_or(|p| p.shown.typed.borrow().is_none() && !p.shown.provisional.get())
    }

    pub fn view(&self, id: TabId) -> Option<WebView> {
        self.pages.borrow().get(&id).map(|p| p.view.clone())
    }

    /// The tab a view belongs to.
    pub fn id_of(&self, view: &WebView) -> Option<TabId> {
        self.pages
            .borrow()
            .iter()
            .find(|(_, p)| p.view == *view)
            .map(|(id, _)| *id)
    }

    /// How many page views the window holds (test hooks report it).
    pub fn view_count(&self) -> usize {
        self.pages.borrow().len()
    }

    /// The committed page's address of the front tab ("" before any).
    pub fn front_committed(&self) -> String {
        let front = self.front();
        self.pages
            .borrow()
            .get(&front)
            .map(|p| p.shown.committed.borrow().0.clone())
            .unwrap_or_default()
    }

    /// The site of the page a view has committed, `None` from the moment a
    /// navigation starts until the next page commits (Task 45d's rule for
    /// site permissions and zoom), never the page's own word.
    pub fn committed_origin(&self, view: &WebView) -> Option<Origin> {
        let pages = self.pages.borrow();
        let page = pages.values().find(|p| p.view == *view)?;
        if page.shown.between.get() {
            return None;
        }
        Origin::from_url(&page.shown.committed.borrow().0)
    }

    /// Test hooks: the front page's controls, counted on the document it
    /// shows once loaded, with that document's address.
    pub fn front_controls(&self) -> Option<(String, i32)> {
        let front = self.front();
        self.pages
            .borrow()
            .get(&front)
            .and_then(|p| p.shown.controls.borrow().clone())
    }

    /// The addresses in a tab's back list, oldest first.
    pub fn back_urls(&self, id: TabId) -> Vec<String> {
        let Some(list) = self.view(id).and_then(|v| v.back_forward_list()) else {
            return Vec::new();
        };
        let mut urls = Vec::new();
        let mut n = 1;
        while let Some(item) = list.nth_item(-n) {
            urls.push(item.uri().map(|u| u.to_string()).unwrap_or_default());
            n += 1;
        }
        urls.reverse();
        urls
    }

    /// The person used the browser (idle time starts again).
    pub fn note_input(&self) {
        self.last_input.set(Instant::now());
    }

    pub fn idle_ms(&self) -> u64 {
        self.last_input
            .get()
            .elapsed()
            .as_millis()
            .min(u64::MAX as u128) as u64
    }

    /// Writes the session file now: addresses, titles and scroll. The scroll
    /// of each awake page is read for the next save (in our own script
    /// world, never the page's). A private window writes nothing.
    pub fn save_now(self: &Rc<Self>) {
        self.save_queued.set(false);
        let Some(path) = self.session_path.clone() else {
            return;
        };
        let ids: Vec<TabId> = self
            .tabs
            .borrow()
            .list()
            .iter()
            .filter(|s| s.awake)
            .map(|s| s.id)
            .collect();
        for id in ids {
            let Some(view) = self.view(id) else { continue };
            let weak = Rc::downgrade(self);
            view.evaluate_javascript(
                "Math.max(0, Math.round(window.scrollY))",
                Some(SESSION_WORLD),
                None,
                None::<&gio::Cancellable>,
                move |r| {
                    if let (Some(t), Ok(v)) = (weak.upgrade(), r) {
                        let y = v.to_int32().clamp(0, i32::MAX) as u32;
                        t.tabs.borrow_mut().set_scroll(id, y);
                    }
                },
            );
        }
        let saved = SavedSession {
            windows: vec![self.tabs.borrow().saved()],
        };
        if let Err(e) = SessionFile::save(&path, &saved) {
            eprintln!("pikko-browser: the session file could not be written: {e}");
        }
    }

    /// Tells the chrome, saves the session shortly, and lets tab sleep look.
    fn changed(self: &Rc<Self>) {
        self.host.changed();
        if !self.save_queued.replace(true) {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(SAVE_DELAY, move || {
                if let Some(t) = weak.upgrade() {
                    t.save_now();
                    t.sleep_tick();
                }
            });
        }
    }

    // ----- tab sleep (Task 45f) -----

    /// Puts to sleep the tabs the policy picks.
    fn sleep_tick(self: &Rc<Self>) {
        let mem = read_memory(Path::new("/proc"));
        let ids = self.policy.next(&self.states(), &mem, self.now_ms());
        for id in ids {
            self.put_to_sleep(id);
        }
    }

    fn put_to_sleep(self: &Rc<Self>, id: TabId) {
        let (view, watch) = {
            let pages = self.pages.borrow();
            let Some(p) = pages.get(&id) else { return };
            (p.view.clone(), p.watch.clone())
        };
        if self.front() == id {
            return;
        }
        // A popup and its opener share a process: it stays for the other.
        let end = !self.tabs.borrow().shares_process(id);
        let in_back = {
            let weak = Rc::downgrade(self);
            move || weak.upgrade().is_some_and(|t| t.front() != id)
        };
        let weak = Rc::downgrade(self);
        sleep::put_to_sleep(&view, &watch, end, in_back, move |outcome| {
            let Some(t) = weak.upgrade() else { return };
            if let Outcome::Slept(saved) = outcome {
                let removed = t.pages.borrow_mut().remove(&id);
                if let Some(page) = removed {
                    t.host.remove(&page.view);
                }
                t.slept.borrow_mut().insert(id, saved);
                t.notes.borrow_mut().remove(&id);
                if let Some(s) = t.tabs.borrow_mut().state_mut(id) {
                    s.awake = false;
                }
                t.host.changed();
            }
        });
    }

    /// A memory report from a tab's web process: a notice on the tab the
    /// person sees or uses, a stop in the back (Task 45f's rule).
    fn memory_report(self: &Rc<Self>, id: TabId, kb: u64) {
        let Some(state) = self.states().into_iter().find(|s| s.id == id) else {
            return;
        };
        let rule = memory_use(&state, Some(kb), sleep::WEB_PROCESS_LIMIT_KB, self.now_ms());
        let note = self.notes.borrow().get(&id).copied();
        match rule {
            MemoryUse::Stop if note != Some(Note::Stopped) => {
                let page = self
                    .pages
                    .borrow()
                    .get(&id)
                    .map(|p| (p.view.clone(), p.shown.clone()));
                if let Some((view, shown)) = page {
                    self.notes.borrow_mut().insert(id, Note::Stopped);
                    self.failed.borrow_mut().insert(id);
                    shown.alternate.set(true);
                    sleep::stop(&view);
                }
            }
            MemoryUse::Notice if note.is_none() => {
                self.notes.borrow_mut().insert(id, Note::Heavy);
            }
            MemoryUse::Fine if note == Some(Note::Heavy) => {
                self.notes.borrow_mut().remove(&id);
            }
            _ => return,
        }
        self.host.changed();
    }

    // ----- one tab's view -----

    /// Keeps a tab's record in step with its view.
    fn attach(self: &Rc<Self>, id: TabId, view: &WebView) {
        let weak: Weak<PageTabs> = Rc::downgrade(self);
        let w = weak.clone();
        let watch = TabWatch::new(view, move |kb| {
            if let Some(t) = w.upgrade() {
                t.memory_report(id, kb);
            }
        });
        let shown = Rc::new(Shown::default());
        self.pages.borrow_mut().insert(
            id,
            Page {
                view: view.clone(),
                shown: shown.clone(),
                watch,
            },
        );
        self.host.add(id, view);

        let w = weak.clone();
        view.connect_title_notify(move |v| {
            let Some(t) = w.upgrade() else { return };
            let title = v.title().map(|u| u.to_string()).unwrap_or_default();
            {
                let mut tabs = t.tabs.borrow_mut();
                let url = tabs.page(id).map(|p| p.url.clone()).unwrap_or_default();
                tabs.set_page(id, &url, &title);
            }
            t.changed();
        });

        let w = weak.clone();
        view.connect_is_loading_notify(move |_| {
            if let Some(t) = w.upgrade() {
                t.host.changed();
            }
        });

        let w = weak.clone();
        let s = shown.clone();
        view.connect_load_changed(move |v, event| {
            let Some(t) = w.upgrade() else { return };
            match event {
                LoadEvent::Started => {
                    // A new load forgets the last failure and note, unless it
                    // is the browser's own page for them.
                    let ours = s.alternate.replace(false);
                    if !ours {
                        s.failed_tls.replace(None);
                        t.failed.borrow_mut().remove(&id);
                        if !t.waking.borrow_mut().remove(&id) {
                            t.notes.borrow_mut().remove(&id);
                        }
                    }
                    s.controls.replace(None);
                    s.loads.set(s.loads.get() + 1);
                    s.provisional.set(true);
                    s.between.set(true);
                    // A load other than the typed one (the page's own move)
                    // replaces it: the typed address is not coming.
                    let started = shown_uri(v);
                    {
                        let mut typed = s.typed.borrow_mut();
                        if typed.as_deref().is_some_and(|x| x != started) {
                            *typed = None;
                        }
                    }
                    // A load the page began (a link, a form) is the newest too.
                    if let Some(uri) = v.uri() {
                        t.requested.borrow_mut().insert(id, uri.to_string());
                    }
                }
                LoadEvent::Redirected => {
                    // The load now goes to its redirect's target.
                    if let Some(uri) = v.uri() {
                        t.requested.borrow_mut().insert(id, uri.to_string());
                    }
                }
                LoadEvent::Committed => {
                    // The page on screen changed: its own address and lock.
                    let url = shown_uri(v);
                    let lock = security(&s, v, &url);
                    if !url.is_empty() {
                        t.fresh.borrow_mut().remove(&id);
                    }
                    s.committed.replace((url.clone(), lock));
                    s.typed.replace(None);
                    s.provisional.set(false);
                    s.between.set(false);
                    let mut tabs = t.tabs.borrow_mut();
                    // A new page: whether it asks before closing is not known yet.
                    if let Some(st) = tabs.state_mut(id) {
                        st.asks_before_close = false;
                    }
                    // The record (and the session file) keeps the committed
                    // address, never a load that has not committed.
                    let title = tabs.page(id).map(|p| p.title.clone()).unwrap_or_default();
                    tabs.set_page(id, &url, &title);
                }
                LoadEvent::Finished => {
                    // Finished without committing (stopped, or failed before
                    // any page): what was typed is not on screen.
                    s.typed.replace(None);
                    s.provisional.set(false);
                    let failed = t.failed.borrow().contains(&id);
                    if !failed && let (Some(h), Some(url)) = (&t.history, v.uri()) {
                        let title = v.title().map(|x| x.to_string()).unwrap_or_default();
                        if let Err(e) = h.visit(&url, &title, unix_ms()) {
                            eprintln!("pikko-browser: history: {e}");
                        }
                    }
                    let scroll = t.pending_scroll.borrow_mut().remove(&id);
                    if let Some(y) = scroll
                        && !failed
                    {
                        v.evaluate_javascript(
                            &format!("window.scrollTo(0, {y})"),
                            Some(SESSION_WORLD),
                            None,
                            None::<&gio::Cancellable>,
                            |_| {},
                        );
                    }
                    count_controls(&s, v, &t);
                }
                _ => {}
            }
            t.changed();
        });

        // Mixed content takes the lock away.
        let w = weak.clone();
        let s = shown.clone();
        view.connect_insecure_content_detected(move |_, _| {
            {
                let mut committed = s.committed.borrow_mut();
                if committed.1 == Security::Secure {
                    committed.1 = Security::NotSecure;
                }
            }
            if let Some(t) = w.upgrade() {
                t.host.changed();
            }
        });

        // A certificate error: the browser's own page, no way on.
        let w = weak.clone();
        let s = shown.clone();
        let private = self.private;
        view.connect_load_failed_with_tls_errors(move |v, uri, _certificate, _errors| {
            s.typed.replace(None);
            s.failed_tls.replace(Some(uri.to_owned()));
            s.alternate.set(true);
            if let Some(t) = w.upgrade() {
                t.failed.borrow_mut().insert(id);
                t.host.changed();
            }
            v.load_alternate_html(&error_page(LoadError::Tls, uri, private), uri, None);
            // Handled: the site never loads, and nothing offers to go on.
            true
        });

        // Every other failed load is the browser's to handle (never
        // WebKit's own error page, which could replace a newer load): a load
        // that failed after a newer one began shows nothing; a cancelled one
        // or one our own policy stopped (a download) leaves the page as it
        // was; the tab's current load shows the browser's static page.
        let w = weak.clone();
        let s = shown.clone();
        view.connect_load_failed(move |v, _, failing_uri, error| {
            s.typed.replace(None);
            let Some(t) = w.upgrade() else { return true };
            let replaced = t
                .requested
                .borrow()
                .get(&id)
                .is_some_and(|wanted| wanted != failing_uri);
            if !replaced {
                // Only the tab's current load counts as failed: a late
                // failure of a replaced one says nothing about the page now
                // loading.
                t.failed.borrow_mut().insert(id);
                let quiet = error.matches(webkit6::NetworkError::Cancelled)
                    || error.kind::<webkit6::PolicyError>().is_some();
                if !quiet {
                    s.alternate.set(true);
                    v.load_alternate_html(
                        &error_page(LoadError::Network, failing_uri, private),
                        failing_uri,
                        None,
                    );
                }
            }
            t.host.changed();
            true
        });

        // A same-page navigation (pushState, a hash, back or forward between
        // such entries) loads nothing: the address changes with no load in
        // progress. Taken only on the committed page's own site; the lock
        // stays as committed. Read after the signal settles, so a real load's
        // first address is never taken this way.
        for property in ["uri", "is-loading"] {
            let w = weak.clone();
            let s = shown.clone();
            view.connect_notify_local(Some(property), move |v, _| {
                let (w, s, v) = (w.clone(), s.clone(), v.clone());
                glib::idle_add_local_once(move || {
                    if let Some(t) = w.upgrade() {
                        t.same_page(id, &s, &v);
                    }
                });
            });
        }

        let w = weak.clone();
        view.connect_web_process_terminated(move |_, _| {
            if let Some(t) = w.upgrade() {
                t.host.changed();
            }
        });

        // WebKit stopped a page at the memory limit (only without our
        // extension): its note.
        let w = weak.clone();
        sleep::on_stopped(view, move |_| {
            if let Some(t) = w.upgrade() {
                t.notes.borrow_mut().insert(id, Note::Stopped);
                t.host.changed();
            }
        });

        // Sending a form again (a reload or a step back to a page a form
        // made) waits for the person: "Send the form again?".
        let w = weak.clone();
        view.connect_decide_policy(move |_, decision, kind| {
            if kind != PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(action) = decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
            else {
                return false;
            };
            // WebKit tags some replays of a form as a reload or a step back,
            // not as FormResubmitted: hold those too when they would POST.
            let posts = action
                .request()
                .and_then(|r| r.http_method())
                .is_some_and(|m| m.eq_ignore_ascii_case("POST"));
            let resend = match action.navigation_type() {
                NavigationType::FormResubmitted => true,
                NavigationType::Reload | NavigationType::BackForward => posts,
                _ => false,
            };
            if !resend {
                return false;
            }
            let Some(t) = w.upgrade() else {
                decision.ignore();
                return true;
            };
            let site = action
                .request()
                .and_then(|r| r.uri())
                .map(|u| host_of(&u))
                .unwrap_or_default();
            let older = t.resend.borrow_mut().replace((id, decision.clone()));
            if let Some((_, older)) = older {
                older.ignore();
            }
            t.host
                .event("browser_resend", json!({ "tab": id.0, "site": site }));
            t.host.changed();
            true
        });

        // A page that asks before it is closed. While tab sleep asks the
        // page (Task 45f), its own handler answers.
        let w = weak.clone();
        view.connect_script_dialog(move |v, dialog| {
            if dialog.dialog_type() != ScriptDialogType::BeforeUnloadConfirm || sleep::is_asking(v)
            {
                return false;
            }
            let Some(t) = w.upgrade() else { return false };
            if let Some(s) = t.tabs.borrow_mut().state_mut(id) {
                s.asks_before_close = true;
            }
            t.host.changed();
            let auto = {
                let mut check = t.close_check.borrow_mut();
                match check.as_mut() {
                    Some(c) if c.auto => {
                        c.blocked = true;
                        c.waiting.remove(&id);
                        true
                    }
                    _ => false,
                }
            };
            if auto {
                // The browser asked by itself: the page stays, and so does
                // what the person typed.
                dialog.confirm_set_confirmed(false);
                t.close_check_step();
                return true;
            }
            false
        });

        let w = weak.clone();
        view.connect_is_playing_audio_notify(move |v| {
            if let Some(t) = w.upgrade()
                && let Some(s) = t.tabs.borrow_mut().state_mut(id)
            {
                s.playing = v.is_playing_audio();
            }
        });

        // A link with a target, or window.open from a click: a tab after this
        // one, in front. Never a window.
        let w = weak.clone();
        view.connect_create(move |opener, action| {
            let t = w.upgrade()?;
            let url = action
                .request()
                .and_then(|r| r.uri())
                .map(|u| u.to_string())
                .unwrap_or_default();
            let child = t.views.create_related(opener);
            let new = t.tabs.borrow_mut().open_related(&url, id);
            t.attach(new, &child);
            t.switch(new);
            Some(child.upcast())
        });

        // The page may close: during a close check that is its answer; while
        // tab sleep asks, sleep's own handler hears it; otherwise the page
        // closed itself (window.close()).
        let w = weak;
        view.connect_close(move |v| {
            if sleep::is_asking(v) {
                return;
            }
            let Some(t) = w.upgrade() else { return };
            let checking = {
                let mut check = t.close_check.borrow_mut();
                // Only a page the check is waiting on answers it; any other
                // close is the page's own (window.close()).
                check.as_mut().is_some_and(|c| c.waiting.remove(&id))
            };
            if checking {
                t.close_check_step();
            } else {
                t.close(id);
            }
        });
    }

    /// The address after a same-page navigation, when no load is in progress
    /// and the site is the committed page's.
    fn same_page(self: &Rc<Self>, id: TabId, s: &Shown, view: &WebView) {
        if s.provisional.get() || view.is_loading() || s.typed.borrow().is_some() {
            return;
        }
        let now = shown_uri(view);
        let changed = {
            let mut committed = s.committed.borrow_mut();
            let same_site = matches!(
                (Origin::from_url(&now), Origin::from_url(&committed.0)),
                (Some(a), Some(b)) if a == b
            );
            if same_site && committed.0 != now {
                committed.0 = now.clone();
                true
            } else {
                false
            }
        };
        if changed {
            {
                let mut tabs = self.tabs.borrow_mut();
                let title = tabs.page(id).map(|p| p.title.clone()).unwrap_or_default();
                tabs.set_page(id, &now, &title);
            }
            self.changed();
        }
    }
}

/// Test hooks only (`PIKKO_BROWSER_TEST_STATE`): counts the page's links,
/// buttons and fields in a script world of the test's own (never the page's).
fn count_controls(s: &Rc<Shown>, view: &WebView, tabs: &Rc<PageTabs>) {
    if test_hook("PIKKO_BROWSER_TEST_STATE").is_none() {
        return;
    }
    let load = s.loads.get();
    let s = s.clone();
    let weak = Rc::downgrade(tabs);
    view.evaluate_javascript(
        "JSON.stringify([location.href, document.querySelectorAll('a, button, input, select, textarea, form, [onclick], [role=button], [role=link]').length])",
        Some(TEST_WORLD),
        None,
        None::<&gio::Cancellable>,
        move |result| {
            if let Ok(v) = result
                && s.loads.get() == load
                && let Ok((href, n)) = serde_json::from_str::<(String, i32)>(&v.to_str())
            {
                s.controls.replace(Some((href, n)));
                if let Some(t) = weak.upgrade() {
                    t.host.changed();
                }
            }
        },
    );
}

/// The view's address as the bar would show it ("" for about:blank).
fn shown_uri(view: &WebView) -> String {
    view.uri()
        .map(|u| u.to_string())
        .filter(|u| u != "about:blank")
        .unwrap_or_default()
}

/// The lock: an error while the browser's error page shows for `url`;
/// secure only for https with a certificate WebKit found valid.
fn security(s: &Shown, view: &WebView, url: &str) -> Security {
    if !url.is_empty() && s.failed_tls.borrow().as_deref() == Some(url) {
        return Security::Error;
    }
    if !url.starts_with("https:") {
        return Security::NotSecure;
    }
    match view.tls_info() {
        Some((_, errors)) if errors.is_empty() => Security::Secure,
        // Test hooks only: the rig's own certificate, trusted for one host.
        Some((_, errors))
            if errors == gio::TlsCertificateFlags::UNKNOWN_CA
                && crate::views::trusted_by_test_hook(url) =>
        {
            Security::Secure
        }
        Some(_) => Security::Error,
        None => Security::NotSecure,
    }
}

/// An address's host, for a question to the person.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.rsplit_once('@').map_or(host, |(_, h)| h).to_string()
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}
