//! The rights of apps in the text loop (Task 24): what the person lets
//! Plutos do with each app's windows, and the question asked the first
//! time an app is on screen.
//!
//! - An app's rights come from, first to last: the never-show list (no
//!   right at all, never asked), this session's answers, the person's saved
//!   `pap-rights.toml` (the shell writes it; agentd only reads it), and the
//!   defaults (a built-in app may be seen, read and used; Contacts and any
//!   other app wait for an answer). A damaged file counts for nothing.
//! - Only the text loop asks, for native and accessibility trees alike, and
//!   for a window the helper hid whole because it couldn't read it (an app
//!   with a tree of its own gets no scene before its yes). Today's
//!   screenshot loop is unchanged (F21).
//! - While an app on screen has no answer yet, the step is a screenshot
//!   step, and that app is blacked out in it, picture and element list,
//!   exactly as a no (the founder's option A, replacing F21's "as 0.4.0");
//!   the model is told it waits for the person. A yes ("This time" or
//!   "Always") shows it from the next step, in the text loop; a no hides
//!   its windows whole. An unanswered question that runs out of time leaves
//!   the app blacked out for the rest of the session; it isn't asked again.
//! - In the tree the model is shown, an app without `see` is one hidden
//!   window node with no name, key or children; without `see text` its
//!   nodes carry no values; without `act` its window is see-only and offers
//!   no actions. A window with no app id has no rights (as in the
//!   compositor).
//! - The shell's own surfaces (`shell.<name>`) and the protected panes are
//!   the compositor's and the shell's, not an app's: they pass as they are.
//! - The apps whose windows a step reads (decided with `see`, read whole)
//!   are the looking dot's list (Task 25). "Stop reading <App>" there takes
//!   `see` away for the rest of the session, and with it see text, act and
//!   pixels (as a no): its windows are hidden whole from the next step on.
//!
//! Sites (Task 44a). In a browser's window ([`pap_tree::is_browser`]) each
//! top-level document carries the site its browser reported (the helper
//! sets it; a page can't). A site's rights come from the never-show list's
//! `sites` (none, never asked), this session's answers and the saved
//! `[sites]`; a site with none of those is asked about once a session ("Let
//! Plutos read and use mail.example.com?"). A page has the rights of both
//! its site and its browser, never more than the browser: the browser is
//! asked first, as any app. Until the answer, the step is a screenshot step
//! with the browser's window blacked out, as for an undecided app (on the
//! device, the page is closed in the tree). A page whose site has no `see`
//! (a no, never-show) is one closed node, and its window loses its title;
//! a page with no site (no address, not `https`) is closed by the helper
//! and stays closed here. Without `see text` the page has no values, and
//! without `act` it is see-only. The site rights decided this session go to
//! the helper on their own line (`pap_sites`), which closes and refuses as
//! well.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use pap_tree::{Mirror, Node, RectI, Role, Site, States, is_browser};
use pikko_ipc::pap_rights::{Rights, RightsDoc, asks_first, defaults_for, is_builtin};

use crate::computer::rules::NeverShow;

/// The first-use question's buttons.
pub const THIS_TIME: &str = "This time";
pub const ALWAYS: &str = "Always";
pub const NO: &str = "No";

/// "Let Plutos see and use <App>?"
pub fn question_summary(app: &str) -> String {
    format!("Let Plutos see and use {app}?")
}

/// The question's one line of details.
pub fn question_details(app: &str) -> String {
    format!(
        "It will read what {app} shows and can press its buttons, asking first for anything risky."
    )
}

/// A site's first-use question: "Let Plutos read and use
/// mail.example.com?" (`site` as people read it, from the browser).
pub fn site_question_summary(site: &str) -> String {
    format!("Let Plutos read and use {site}?")
}

/// The site question's one line of details.
pub fn site_question_details() -> String {
    "It will read what the page shows and can press its buttons, asking first for anything risky."
        .to_string()
}

/// A site waiting for its first-use answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteAsk {
    /// The browser the page is in (its app id).
    pub browser: String,
    /// The site, as `pap_tree::Site` writes it.
    pub site: String,
}

/// The node roles a browser's page has: its top-level document.
fn is_document(n: &Node) -> bool {
    matches!(n.role, Role::RootWebArea | Role::Document) || n.site.is_some()
}

/// An app's standing in this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Not answered yet (and not built in).
    Undecided,
    Decided(Rights),
}

/// The rights a session goes by, and the questions it has to ask.
#[derive(Debug, Clone)]
pub struct PapRights {
    /// No gate: every app is read and used as before rights existed (a
    /// service given no rights file, unit tests of other things).
    open: bool,
    saved: BTreeMap<String, Rights>,
    session: HashMap<String, Rights>,
    never_show: NeverShow,
    /// Apps asked about this session (each once).
    asked: HashSet<String>,
    /// Apps to ask about, in the order they were seen.
    to_ask: Vec<String>,
    /// The saved file is there but counts for nothing (unreadable, too
    /// big, not written correctly): an Always can't be kept.
    damaged: bool,
    /// The session has ended: answers that come now change nothing.
    closed: bool,
    /// The apps the last step read (the looking dot's list), in the order
    /// their windows came.
    reading: Vec<String>,
    /// The list as the shell was last told it.
    told: Vec<String>,
    /// Sites saved in `[sites]` (Task 44a).
    saved_sites: BTreeMap<String, Rights>,
    /// This session's answers about sites.
    session_sites: HashMap<String, Rights>,
    /// Sites asked about this session (each once).
    asked_sites: HashSet<String>,
    /// Sites to ask about, in the order they were seen.
    to_ask_sites: Vec<SiteAsk>,
    /// The site each browser read by the last step shows (as people read
    /// it), for the looking dot.
    reading_sites: BTreeMap<String, String>,
    /// The same, as the shell was last told it.
    told_sites: BTreeMap<String, String>,
}

/// A bigger `pap-rights.toml` counts as damaged (the shell's cap too).
pub const MAX_FILE: u64 = 256 * 1024;

impl Default for PapRights {
    fn default() -> Self {
        PapRights::open()
    }
}

/// One step's tree after the rights.
#[derive(Debug, Clone)]
pub struct Gated {
    /// The tree the model is shown (same seq, ids and refs).
    pub tree: Mirror,
    /// Apps on screen with no answer yet: this step is a screenshot step.
    pub undecided: Vec<String>,
    /// Apps on screen a screenshot step must not show (no `see` or no
    /// `see text`): left out of its element list and checks.
    pub hidden: Vec<String>,
    /// Their windows, blacked out in a screenshot step's picture.
    pub blackout: Vec<RectI>,
    /// Apps on screen that may be read but not used (no `act`): a
    /// screenshot step's input never lands in them.
    pub no_act: Vec<String>,
    /// The rights decided for each app on screen whose window is proven
    /// (for the helper, which keeps input out of every other window).
    pub decided: BTreeMap<String, u8>,
    /// Apps on screen whose first-use question has no answer yet.
    pub waiting: Vec<String>,
    /// Sites on screen (as people read them) whose first-use question has
    /// no answer yet.
    pub waiting_sites: Vec<String>,
    /// Browsers on screen whose read found no page at all (its page lives
    /// where the reader can't see): nobody can tell which site it shows, so
    /// the window is blacked out in pictures and its title is gone.
    pub unknown_sites: Vec<String>,
    /// A browser's window was read (a picture step then reads again just
    /// before its capture, so a page that moved on is judged anew).
    pub browsers: bool,
    /// A window that must be blacked out has no place: the step can't hide
    /// it, so the session stops in plain words.
    pub cant_hide: bool,
}

impl PapRights {
    /// No gate at all.
    pub fn open() -> PapRights {
        PapRights {
            open: true,
            saved: BTreeMap::new(),
            session: HashMap::new(),
            never_show: NeverShow::default(),
            asked: HashSet::new(),
            to_ask: Vec::new(),
            damaged: false,
            closed: false,
            reading: Vec::new(),
            told: Vec::new(),
            saved_sites: BTreeMap::new(),
            session_sites: HashMap::new(),
            asked_sites: HashSet::new(),
            to_ask_sites: Vec::new(),
            reading_sites: BTreeMap::new(),
            told_sites: BTreeMap::new(),
        }
    }

    /// The gate with the saved file's text (`None`: no file). A file that
    /// isn't written correctly counts for nothing: built-in apps keep their
    /// defaults and every other app is asked.
    pub fn from_text(text: Option<&str>, never_show: NeverShow) -> PapRights {
        let saved = text.map(|t| {
            toml::from_str::<RightsDoc>(t).ok().and_then(|doc| {
                let sites = doc.saved_sites(|s| Site::parse(s).is_some())?;
                Some((doc.saved()?, sites))
            })
        });
        let (apps, sites) = saved.clone().flatten().unwrap_or_default();
        PapRights {
            open: false,
            damaged: matches!(saved, Some(None)),
            saved: apps,
            saved_sites: sites.into_iter().map(|(s, e)| (s, e.rights)).collect(),
            never_show,
            ..PapRights::open()
        }
    }

    /// The gate with a saved file that counts for nothing.
    fn damaged(never_show: NeverShow) -> PapRights {
        PapRights {
            open: false,
            damaged: true,
            never_show,
            ..PapRights::open()
        }
    }

    /// The gate with `pap-rights.toml` at `path`. A file that can't be read
    /// (other than missing) counts for nothing, as a damaged one.
    pub fn load(path: &Path, never_show: NeverShow) -> PapRights {
        match std::fs::metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return PapRights::from_text(None, never_show);
            }
            // Unreadable, not a file, or bigger than the shell reads: as
            // damaged, nothing saved counts.
            Err(_) => return PapRights::damaged(never_show),
            Ok(m) if !m.is_file() || m.len() > MAX_FILE => {
                return PapRights::damaged(never_show);
            }
            Ok(_) => {}
        }
        match std::fs::read_to_string(path) {
            Ok(text) => PapRights::from_text(Some(&text), never_show),
            Err(_) => PapRights::damaged(never_show),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The saved file can't be read or isn't written correctly, so an
    /// Always can't be kept (the shell never writes over it).
    pub fn is_damaged(&self) -> bool {
        self.damaged
    }

    /// The session ended: answers from now change nothing, and nothing is
    /// read any more.
    pub fn close(&mut self) {
        self.closed = true;
        self.reading.clear();
        self.reading_sites.clear();
    }

    /// The apps the last step read: decided with `see`, their windows read
    /// (not hidden whole, not unproven). The looking dot lists them.
    pub fn reading(&self) -> Vec<String> {
        self.reading.clone()
    }

    /// The list when it differs from the one last taken (the shell is told
    /// each change, and an empty list once nothing is read).
    pub fn reading_news(&mut self) -> Option<Vec<String>> {
        if self.reading == self.told && self.reading_sites == self.told_sites {
            return None;
        }
        self.told = self.reading.clone();
        self.told_sites = self.reading_sites.clone();
        Some(self.told.clone())
    }

    /// The site browser `app_id` showed in the list last taken
    /// ([`PapRights::reading_news`]), as people read it.
    pub fn reading_site(&self, app_id: &str) -> Option<String> {
        self.told_sites.get(app_id).cloned()
    }

    /// The looking dot's "Stop reading <App>": for the rest of the session
    /// the app has no `see`, and so no see text, act or pixels either (as a
    /// no); only teach stays (an app with no answer yet has its default,
    /// teach, as the shell gives it). It is never asked about. False, and
    /// nothing changes, once the session has ended (or with no gate at all).
    pub fn stop_reading(&mut self, app_id: &str) -> bool {
        if self.closed || self.open || app_id.is_empty() {
            return false;
        }
        let now = match self.decision(app_id) {
            Decision::Decided(r) => r,
            Decision::Undecided => defaults_for(app_id, is_builtin(app_id)),
        };
        let left = now.without(Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::PIXELS);
        self.session.insert(app_id.to_string(), left);
        self.asked.insert(app_id.to_string());
        self.reading.retain(|a| a != app_id);
        true
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Where `app_id` stands now.
    pub fn decision(&self, app_id: &str) -> Decision {
        if self.open {
            return Decision::Decided(Rights::ALL);
        }
        if app_id.is_empty() || self.never_show.hides_app_id(app_id) {
            return Decision::Decided(Rights::NONE);
        }
        if let Some(r) = self.session.get(app_id) {
            return Decision::Decided(*r);
        }
        if let Some(r) = self.saved.get(app_id) {
            return Decision::Decided(*r);
        }
        if !asks_first(app_id) {
            return Decision::Decided(defaults_for(app_id, true));
        }
        Decision::Undecided
    }

    /// Whether `app_id` may be shown in a picture taken with no tree read
    /// (no gate ran on that screen): decided with `see` and `see text`. A
    /// browser isn't, with a gate (Task 44a): without a read, nobody knows
    /// which site its page is.
    pub fn may_show_unread(&self, app_id: &str) -> bool {
        match self.decision(app_id) {
            Decision::Decided(r) => {
                r.contains(Rights::SEE | Rights::SEE_TEXT) && (self.open || !is_browser(app_id))
            }
            Decision::Undecided => false,
        }
    }

    /// The person's answer for this session (a never-show app stays as it
    /// is). False, and nothing changes, once the session has ended.
    pub fn grant(&mut self, app_id: &str, rights: Rights) -> bool {
        if self.closed {
            return false;
        }
        self.session
            .insert(app_id.to_string(), Rights::from_bits(rights.bits()));
        true
    }

    /// The apps that need asking, each once a session.
    pub fn take_asks(&mut self) -> Vec<String> {
        std::mem::take(&mut self.to_ask)
    }

    /// Where `site` stands now (Task 44a), by itself: a page has these
    /// rights and its browser's, never more than the browser's.
    pub fn site_decision(&self, site: &str) -> Decision {
        if self.open {
            return Decision::Decided(Rights::ALL);
        }
        if Site::parse(site).is_none() || self.never_show.hides_site(site) {
            return Decision::Decided(Rights::NONE);
        }
        if let Some(r) = self.session_sites.get(site) {
            return Decision::Decided(*r);
        }
        if let Some(r) = self.saved_sites.get(site) {
            return Decision::Decided(*r);
        }
        Decision::Undecided
    }

    /// The person's answer about `site` for this session. False, and
    /// nothing changes, once the session has ended, and for a site that is
    /// never read (never-show) or isn't one.
    pub fn grant_site(&mut self, site: &str, rights: Rights) -> bool {
        if self.closed || Site::parse(site).is_none() || self.never_show.hides_site(site) {
            return false;
        }
        self.session_sites
            .insert(site.to_string(), Rights::from_bits(rights.bits()));
        true
    }

    /// The sites that need asking, each once a session.
    pub fn take_site_asks(&mut self) -> Vec<SiteAsk> {
        std::mem::take(&mut self.to_ask_sites)
    }

    /// The sites' rights decided now, for the helper (`pap_sites`): saved
    /// and this session's answers. A site not in it has none (never-show
    /// sites are left out).
    pub fn helper_sites(&self) -> BTreeMap<String, u8> {
        let mut out: BTreeMap<String, u8> = self
            .saved_sites
            .iter()
            .map(|(s, r)| (s.clone(), r.bits()))
            .collect();
        for (s, r) in &self.session_sites {
            out.insert(s.clone(), r.bits());
        }
        out.retain(|s, _| !self.never_show.hides_site(s));
        out
    }

    /// The tree `m` as the model may see it (see the module docs); apps on
    /// screen with no answer are noted to be asked about.
    pub fn gate(&mut self, m: &Mirror) -> Gated {
        self.gate_for(m, true)
    }

    /// [`PapRights::gate`] for a session that may take pictures or not.
    /// Without pictures ("This device only") there is no screenshot step to
    /// go by: an unanswered (or unproven) app's windows are hidden whole in
    /// the tree, as a no, until the person answers; the step goes on.
    pub fn gate_for(&mut self, m: &Mirror, pictures: bool) -> Gated {
        if self.open {
            return Gated {
                tree: m.clone(),
                undecided: Vec::new(),
                hidden: Vec::new(),
                blackout: Vec::new(),
                no_act: Vec::new(),
                decided: BTreeMap::new(),
                waiting: Vec::new(),
                waiting_sites: Vec::new(),
                unknown_sites: Vec::new(),
                browsers: false,
                cant_hide: false,
            };
        }
        let mut undecided: Vec<String> = Vec::new();
        let mut hidden: Vec<String> = Vec::new();
        let mut blackout: Vec<RectI> = Vec::new();
        let mut no_act: Vec<String> = Vec::new();
        let mut decided: BTreeMap<String, u8> = BTreeMap::new();
        let mut waiting: Vec<String> = Vec::new();
        let mut waiting_sites: Vec<String> = Vec::new();
        let mut unknown_sites: Vec<String> = Vec::new();
        let mut browsers = false;
        let mut reading: Vec<String> = Vec::new();
        let mut reading_sites: BTreeMap<String, String> = BTreeMap::new();
        // Each browser page's rights (its site's, within its browser's), by
        // the document node's id; and the windows whose title must go.
        let mut docs: HashMap<u64, Rights> = HashMap::new();
        let mut untitled: HashSet<u64> = HashSet::new();
        let mut blacked: HashSet<u64> = HashSet::new();
        let mut cant_hide = false;
        let push = |list: &mut Vec<String>, app: &str| {
            if !app.is_empty() && !list.iter().any(|a| a == app) {
                list.push(app.to_string());
            }
        };
        // Each window's rights, by the window node's id.
        let mut windows: HashMap<u64, Rights> = HashMap::new();
        if let Some(root) = m.root() {
            for w in root.children.iter().filter_map(|c| m.node(*c)) {
                if w.role != Role::Window {
                    continue;
                }
                let hidden_whole = w.states.contains(States::HIDDEN);
                let app = match window_app_id(w) {
                    Some(app) => app,
                    // A never-show window or a system prompt (hidden, no
                    // key): nothing to ask about.
                    None if hidden_whole => continue,
                    None => "",
                };
                // Its app id isn't the one its unit names: unanswered,
                // whatever that id was told (Task 24, fail closed).
                let unproven = w.states.contains(States::UNPROVEN);
                match (self.decision(app), unproven) {
                    (Decision::Undecided, _) | (Decision::Decided(_), true) => {
                        push(&mut undecided, app);
                        let ask = matches!(self.decision(app), Decision::Undecided);
                        if ask {
                            push(&mut waiting, app);
                        }
                        if ask && !app.is_empty() && self.asked.insert(app.to_string()) {
                            self.to_ask.push(app.to_string());
                        }
                        // Not shown until the person answers (the founder,
                        // option A): blacked out like a no.
                        push(&mut hidden, app);
                        match w.bounds {
                            Some(b) => blackout.push(b),
                            // Nowhere to black out: the step can't hide it.
                            None => cant_hide = true,
                        }
                        // With pictures, as it is: the step goes by the
                        // picture. Without, hidden whole in the tree.
                        let r = if pictures { Rights::ALL } else { Rights::NONE };
                        windows.insert(w.id, r);
                    }
                    (Decision::Decided(r), false) => {
                        if !app.is_empty() {
                            decided.insert(app.to_string(), r.bits());
                        }
                        let unseen = !r.contains(Rights::SEE | Rights::SEE_TEXT);
                        if unseen {
                            push(&mut hidden, app);
                            match w.bounds {
                                Some(b) => blackout.push(b),
                                // Nowhere to black out: the step can't hide it.
                                None => cant_hide = true,
                            }
                        } else if !r.contains(Rights::ACT) {
                            push(&mut no_act, app);
                        }
                        // Hidden whole by the helper (unread): as it is.
                        if !hidden_whole {
                            windows.insert(w.id, r);
                            if r.contains(Rights::SEE) {
                                push(&mut reading, app);
                            }
                        }
                        // A browser's pages: each by its site too (Task 44a).
                        if !hidden_whole && r.contains(Rights::SEE) && is_browser(app) {
                            browsers = true;
                            let pages = top_documents(m, w.id);
                            // No page found at all: nobody can tell which
                            // site it shows (fail closed).
                            if pages.is_empty() {
                                push(&mut unknown_sites, app);
                                untitled.insert(w.id);
                                if blacked.insert(w.id) {
                                    push(&mut hidden, app);
                                    match w.bounds {
                                        Some(b) => blackout.push(b),
                                        None => cant_hide = true,
                                    }
                                }
                            }
                            for (doc, site) in pages {
                                let site = site.as_deref().and_then(Site::parse);
                                let eff = match &site {
                                    // No site (no address, not https):
                                    // closed, never asked.
                                    None => Rights::NONE,
                                    Some(s) => match self.site_decision(s.as_str()) {
                                        Decision::Undecided => {
                                            push(&mut waiting_sites, &s.shown_host());
                                            if self.asked_sites.insert(s.as_str().to_string()) {
                                                self.to_ask_sites.push(SiteAsk {
                                                    browser: app.to_string(),
                                                    site: s.as_str().to_string(),
                                                });
                                            }
                                            // As an undecided app: a picture
                                            // step with the window blacked
                                            // out; on the device, closed.
                                            if pictures {
                                                push(&mut undecided, app);
                                            }
                                            Rights::NONE
                                        }
                                        Decision::Decided(sr) => {
                                            // Never more than its browser.
                                            let eff = Rights::from_bits(sr.bits() & r.bits());
                                            if eff.contains(Rights::SEE) {
                                                reading_sites
                                                    .insert(app.to_string(), s.shown_host());
                                            }
                                            eff
                                        }
                                    },
                                };
                                docs.insert(doc, eff);
                                if !eff.contains(Rights::SEE) {
                                    untitled.insert(w.id);
                                }
                                // A picture would show it (and its title in
                                // the tabs): the whole window is blacked out.
                                if !eff.contains(Rights::SEE | Rights::SEE_TEXT)
                                    && blacked.insert(w.id)
                                {
                                    push(&mut hidden, app);
                                    match w.bounds {
                                        Some(b) => blackout.push(b),
                                        None => cant_hide = true,
                                    }
                                }
                            }
                            // A picture never shows a page's full address: the
                            // browser's address bar is blacked out (A2).
                            if !blacked.contains(&w.id) {
                                match address_strip(m, w) {
                                    Some(rects) => blackout.extend(rects),
                                    None => cant_hide = true,
                                }
                                // Nor the tabs not shown: their pages are not
                                // in the tree (the helper leaves them out),
                                // so nobody judged their sites or titles.
                                match other_tabs(m, w) {
                                    Some(rects) => blackout.extend(rects),
                                    None => cant_hide = true,
                                }
                            }
                        }
                    }
                }
            }
        }
        if !self.closed {
            self.reading = reading;
            self.reading_sites = reading_sites;
        }
        Gated {
            tree: shown(m, &windows, &docs, &untitled),
            undecided,
            hidden,
            blackout,
            no_act,
            decided,
            waiting,
            waiting_sites,
            unknown_sites,
            browsers,
            cant_hide,
        }
    }

    /// `never_show` with the apps hidden whole this session added, for a
    /// screenshot step's picture, element list and checks.
    pub fn never_show_with(&self, never_show: &NeverShow, hidden: &[String]) -> NeverShow {
        let mut out = never_show.clone();
        for app in hidden {
            if !out.bundle_ids.iter().any(|b| b.eq_ignore_ascii_case(app)) {
                out.bundle_ids.push(app.clone());
            }
        }
        out
    }
}

/// The app id of a window node (its `window.<app id>` key).
fn window_app_id(w: &Node) -> Option<&str> {
    w.key.as_deref()?.strip_prefix("window.")
}

/// The top-level documents in window `window` of `m` (a browser's pages),
/// with the site the helper gave each: the first document on each path
/// down from the window. Nothing under a document is looked at.
fn top_documents(m: &Mirror, window: u64) -> Vec<(u64, Option<String>)> {
    let mut out = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut stack: Vec<u64> = m
        .node(window)
        .map(|w| w.children.iter().rev().copied().collect())
        .unwrap_or_default();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        if is_document(n) {
            out.push((id, n.site.clone()));
            continue;
        }
        stack.extend(n.children.iter().rev().copied());
    }
    out
}

/// What a picture of browser window `w` must not show of a page's address
/// (Task 44a, ruling A2): its address bar, each text field of its own (not
/// a page's) where the tree places it; with none placed, the strip from the
/// window's top down to its first page (or the whole window, with no page
/// placed either). None when the window has no place.
fn address_strip(m: &Mirror, w: &Node) -> Option<Vec<RectI>> {
    let win = w.bounds?;
    let mut fields: Vec<RectI> = Vec::new();
    let mut page_top: Option<i32> = None;
    let mut seen: HashSet<u64> = HashSet::new();
    let mut stack: Vec<u64> = w.children.clone();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        if is_document(n) {
            if let Some(b) = n.bounds {
                page_top = Some(page_top.map_or(b.y, |t| t.min(b.y)));
            }
            continue;
        }
        let field = matches!(
            n.role,
            Role::TextInput
                | Role::MultilineTextInput
                | Role::SearchInput
                | Role::ComboBox
                | Role::EditableComboBox
        );
        if field && let Some(b) = n.bounds {
            fields.push(b);
        }
        stack.extend(n.children.iter().copied());
    }
    if !fields.is_empty() {
        return Some(fields);
    }
    let bottom = page_top
        .filter(|t| *t > win.y)
        .map_or(win.y + win.h, |t| t.min(win.y + win.h));
    Some(vec![RectI {
        h: bottom - win.y,
        ..win
    }])
}

/// Where browser window `w`'s tabs other than the one shown are (outside
/// its pages): a picture must not show their titles. None when one of them
/// has no place.
fn other_tabs(m: &Mirror, w: &Node) -> Option<Vec<RectI>> {
    let mut out: Vec<RectI> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut stack: Vec<u64> = w.children.clone();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        if is_document(n) {
            continue;
        }
        if n.role == Role::Tab && !n.states.contains(States::SELECTED) {
            out.push(n.bounds?);
        }
        stack.extend(n.children.iter().copied());
    }
    Some(out)
}

/// `m` with each window as its app's rights let it be seen (`windows`, by
/// the window node's id; a window not in it passes as it is), each browser
/// page as its site's (`docs`, by the document's id: without `see` one
/// closed node with its site, no name and nothing under it), and no title
/// on the windows in `untitled`.
fn shown(
    m: &Mirror,
    windows: &HashMap<u64, Rights>,
    docs: &HashMap<u64, Rights>,
    untitled: &HashSet<u64>,
) -> Mirror {
    let full = |r: &Rights| r.contains(Rights::SEE | Rights::SEE_TEXT | Rights::ACT);
    if windows.values().all(full) && docs.values().all(full) && untitled.is_empty() {
        return m.clone();
    }
    let root = m.root_id();
    let mut nodes: Vec<Node> = Vec::with_capacity(m.len());
    let mut gone: HashSet<u64> = HashSet::new();
    // Each node under a window (or page) with its rights (pre-order, so a
    // window comes before what is under it).
    let mut rights_of: HashMap<u64, Rights> = HashMap::new();
    for n in m.iter() {
        let own = windows.get(&n.id).or_else(|| docs.get(&n.id)).copied();
        let r = own.or_else(|| rights_of.get(&n.id).copied());
        let mut n = n.clone();
        if let Some(r) = r {
            for c in &n.children {
                rights_of.insert(*c, r);
            }
            let window = windows.contains_key(&n.id);
            let page = !window && docs.contains_key(&n.id);
            if !r.contains(Rights::SEE) {
                if window {
                    // Hidden whole: no name, key, value or children.
                    for c in &n.children {
                        gone.insert(*c);
                    }
                    nodes.push(Node {
                        states: States::HIDDEN,
                        bounds: n.bounds,
                        ..Node::new(n.id, Role::Window)
                    });
                } else if page {
                    // A closed page: its site and place, nothing else.
                    for c in &n.children {
                        gone.insert(*c);
                    }
                    nodes.push(Node {
                        states: States::HIDDEN,
                        bounds: n.bounds,
                        site: n.site.clone(),
                        ..Node::new(n.id, n.role)
                    });
                }
                continue;
            }
            if !r.contains(Rights::SEE_TEXT) {
                n.value = None;
                n.text = None;
            }
            if !r.contains(Rights::ACT) {
                n.actions.clear();
                if window || page {
                    n.states |= States::SEE_ONLY;
                }
            }
        }
        if untitled.contains(&n.id) {
            n.name.clear();
            n.description.clear();
        }
        if n.id != root && gone.contains(&n.id) {
            continue;
        }
        nodes.push(n);
    }
    let kept: HashSet<u64> = nodes.iter().map(|n| n.id).collect();
    // The focus stays on screen: inside a hidden window (or a closed page)
    // it is the nearest node still shown.
    let focus = m.focus().map(|f| {
        let parents: HashMap<u64, u64> = m
            .iter()
            .flat_map(|p| p.children.iter().map(move |c| (*c, p.id)))
            .collect();
        let mut at = f;
        for _ in 0..=m.len() {
            if kept.contains(&at) {
                return at;
            }
            match parents.get(&at) {
                Some(p) => at = *p,
                None => break,
            }
        }
        root
    });
    let mut out = Mirror::from_tree(m.seq(), root, nodes, focus);
    // Only the verbs some node still offers.
    let held: HashSet<u32> = out.iter().flat_map(|n| n.actions.iter().copied()).collect();
    out.set_actions(
        m.actions()
            .iter()
            .filter(|a| held.contains(&a.index))
            .cloned()
            .collect(),
    );
    out.set_documents(m.documents().to_vec());
    out
}

/// The name an app is asked about by: its desktop entry's `Name`, else the
/// last part of its id. Outside text: control characters out, at most 64
/// characters.
pub fn app_name(app_id: &str) -> String {
    desktop_name(app_id, &data_dirs()).unwrap_or_else(|| short_name(app_id))
}

/// Where desktop entries are: `$XDG_DATA_HOME`, `$XDG_DATA_DIRS` and the
/// Flatpak exports.
fn data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    match std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        Some(d) => out.push(PathBuf::from(d)),
        None => out.extend(home.as_ref().map(|h| h.join(".local/share"))),
    }
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    out.extend(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    out.extend(home.map(|h| h.join(".local/share/flatpak/exports/share")));
    out.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    out
}

/// The `Name` of `<dir>/applications/<app_id>.desktop`, the first found.
pub fn desktop_name(app_id: &str, dirs: &[PathBuf]) -> Option<String> {
    if app_id.is_empty() || app_id.contains('/') || app_id.starts_with('.') {
        return None;
    }
    for dir in dirs {
        let path = dir.join("applications").join(format!("{app_id}.desktop"));
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 256 * 1024 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut in_entry = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
                continue;
            }
            if in_entry
                && let Some(name) = line.strip_prefix("Name=")
                && let Some(name) = plain(name)
            {
                return Some(name);
            }
        }
    }
    None
}

/// The last dotted part of an id ("TextEditor" of "org.gnome.TextEditor").
fn short_name(app_id: &str) -> String {
    app_id
        .rsplit('.')
        .find_map(plain)
        .unwrap_or_else(|| "this app".into())
}

/// Control characters out, trimmed, at most 64 characters; None if empty.
fn plain(s: &str) -> Option<String> {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    let s: String = s.trim().chars().take(64).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

impl crate::computer::rules::SiteRights for PapRights {
    /// A site's `see`, as this session stands (Task 45m's `judge_open`).
    fn may_see(&self, site: &str) -> Option<bool> {
        match self.site_decision(site) {
            Decision::Undecided => None,
            Decision::Decided(r) => Some(r.contains(Rights::SEE)),
        }
    }
}
