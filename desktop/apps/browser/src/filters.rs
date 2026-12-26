//! Tracker blocking (Task 45e, design section 7 "Tracker blocking", A):
//! WebKit's tracking prevention on every page session, plus one tracker list
//! compiled by `UserContentFilterStore` in `<cache>/filters/` and added to
//! every page's content manager. There is no filtering proxy, and the list
//! ships with the browser and is never fetched.
//!
//! The list:
//! - is read from [`SHIPPED_LIST`] (test-hooks builds may name another in
//!   `PIKKO_BROWSER_FILTERS`). It is EasyPrivacy (the founder's pick, D5 and
//!   ADR-0037), turned into WebKit's form when pikko-apps is built
//!   (`desktop/apps/browser/data/easyprivacy/`); without it a build runs
//!   with tracking prevention only;
//! - is checked whole by [`validate_filter`] before WebKit sees it: one bad
//!   rule refuses the whole list, so a list is never half applied;
//! - is compiled once, under an id made from its bytes ([`filter_id`]): a
//!   started browser loads the compiled list and writes nothing, a changed
//!   list is compiled again under a new id.
//!
//! Pages wait for the list ([`when_ready`]) before their first load, so no
//! page loads before the list is on, even on the first start when it is
//! compiled. A list that can't be read, checked or compiled leaves pages
//! with tracking prevention only, said in the log and in one line in each
//! window ([`notice`]). Lists compiled before are deleted once the current
//! one is on. A browser started for a private window compiles the list
//! for that run only and never opens the profile ([`start_private`]).

use std::cell::RefCell;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use gtk4::glib;
use pikko_browser_core::filters::{MAX_FILTER_BYTES, filter_id, validate_filter};
use webkit6::prelude::*;
use webkit6::{NetworkSession, UserContentFilter, UserContentFilterStore, UserContentManager};

/// Where the tracker list is installed: EasyPrivacy in WebKit's form (ADR-0037).
pub const SHIPPED_LIST: &str = "/usr/share/pikko/browser/filters/trackers.json";
/// The test rig's list (test-hooks builds only).
pub const TEST_LIST_VARIABLE: &str = "PIKKO_BROWSER_FILTERS";

#[derive(Default)]
struct State {
    /// `start` has run.
    started: bool,
    /// The list is on, or there is none to put on: pages may load.
    ready: bool,
    filter: Option<UserContentFilter>,
    /// Every page's content manager, so a list that arrives later reaches
    /// the pages made before it.
    managers: Vec<glib::WeakRef<UserContentManager>>,
    waiting: Vec<Box<dyn FnOnce()>>,
    /// A list was there but couldn't be read, checked or compiled.
    failed: bool,
    /// This run's run-only list folder ([`start_private`]).
    run_only: Option<PathBuf>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The list to use: the test rig's in test-hooks builds, else the shipped
/// one when it is installed.
pub fn list_path() -> Option<PathBuf> {
    #[cfg(feature = "test-hooks")]
    if let Some(p) = std::env::var_os(TEST_LIST_VARIABLE).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    Some(PathBuf::from(SHIPPED_LIST)).filter(|p| p.exists())
}

/// Reads, checks and loads (or first compiles) the tracker list into
/// `<cache>/filters/`, and deletes lists compiled there before. Called when
/// the first ordinary window opens; later calls do nothing.
pub fn start(cache: &Path) {
    if take_start() {
        start_in(cache.join("filters"), false);
    }
}

/// For a browser whose first window is private: the list is compiled for
/// this run only, into a folder of its own under `$XDG_RUNTIME_DIR` (kept
/// in memory, emptied at log out), and the profile is never opened. The
/// folder goes when the browser quits ([`forget_run_only`]); one a killed
/// browser left is cleared by the next private start. Does nothing once a
/// list was started.
pub fn start_private() {
    if !take_start() {
        return;
    }
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        log("no runtime folder for a run-only tracker list; tracking prevention only");
        finish(None, true);
        return;
    };
    let base = run.join("pikko-browser");
    clear_left_over(&base);
    let dir = base.join(format!("filters-{}", std::process::id()));
    STATE.with(|s| s.borrow_mut().run_only = Some(dir.clone()));
    start_in(dir, true);
}

/// Deletes this run's run-only list folder, if there is one (at quit).
pub fn forget_run_only() {
    if let Some(dir) = STATE.with(|s| s.borrow_mut().run_only.take()) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// True the first time: the caller starts the list.
fn take_start() -> bool {
    STATE.with(|s| !std::mem::replace(&mut s.borrow_mut().started, true))
}

/// Run-only folders (`filters-<pid>`) whose browser is gone.
fn clear_left_over(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix("filters-"))
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != std::process::id() && !Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn start_in(dir: PathBuf, run_only: bool) {
    let Some(path) = list_path() else {
        log("no tracker list; tracking prevention only");
        finish(None, false);
        return;
    };
    let json = match read_list(&path) {
        Ok(j) => j,
        Err(why) => {
            log(&format!(
                "tracker list not read ({why}); tracking prevention only"
            ));
            finish(None, true);
            return;
        }
    };
    let rules = match validate_filter(&json) {
        Ok(n) => n,
        Err(e) => {
            log(&format!("tracker list refused: {e}"));
            finish(None, true);
            return;
        }
    };
    let id = filter_id(&json);
    let store = UserContentFilterStore::new(&dir.to_string_lossy());
    glib::MainContext::default().spawn_local(async move {
        let filter = match store.load_future(&id).await {
            Ok(f) => Some(f),
            Err(_) => {
                let _ = std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&dir);
                match store
                    .save_future(&id, &glib::Bytes::from_owned(json.into_bytes()))
                    .await
                {
                    Ok(f) => {
                        let when = if run_only { " for this run only" } else { "" };
                        log(&format!("tracker list {id} compiled{when}"));
                        Some(f)
                    }
                    Err(e) => {
                        log(&format!(
                            "tracker list not compiled ({e}); tracking prevention only"
                        ));
                        None
                    }
                }
            }
        };
        let failed = filter.is_none();
        if filter.is_some() {
            log(&format!("tracker list {id} on ({rules} rules)"));
        }
        finish(filter, failed);
        if !failed {
            remove_old(&store, &dir, &id).await;
        }
    });
}

/// WebKit keeps each compiled list as `ContentRuleList-<id>` in its
/// folder: every tracker list but `keep` is removed.
async fn remove_old(store: &UserContentFilterStore, dir: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let old: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_prefix("ContentRuleList-")
                .map(str::to_owned)
        })
        .filter(|id| id.starts_with("trackers-") && id != keep)
        .collect();
    for id in old {
        match store.remove_future(&id).await {
            Ok(()) => log(&format!("tracker list {id} removed")),
            Err(e) => log(&format!("old tracker list {id} not removed ({e})")),
        }
    }
}

fn read_list(path: &Path) -> Result<String, String> {
    let len = std::fs::metadata(path)
        .map_err(|e| e.kind().to_string())?
        .len();
    if len > MAX_FILTER_BYTES as u64 {
        return Err("too big".into());
    }
    std::fs::read_to_string(path).map_err(|e| e.kind().to_string())
}

/// The list is on (or there is none, or it `failed`): every page made so
/// far gets it, the notices show if it failed, and the pages waiting for it
/// load.
fn finish(filter: Option<UserContentFilter>, failed: bool) {
    let waiting = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.ready = true;
        s.failed = failed;
        if let Some(f) = &filter {
            for m in s.managers.iter().filter_map(glib::WeakRef::upgrade) {
                m.add_filter(f);
            }
        }
        s.filter = filter;
        std::mem::take(&mut s.waiting)
    });
    for w in waiting {
        w();
    }
}

/// Puts the tracker list on `manager` (a page's), now or when it arrives.
pub fn attach(manager: &UserContentManager) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.managers.retain(|m| m.upgrade().is_some());
        s.managers.push(manager.downgrade());
        if let Some(f) = &s.filter {
            manager.add_filter(f);
        }
    });
}

/// Runs `f` once the list is on (or there is none): at once when it
/// already is. A page's first load goes through here. Before [`start`] has
/// run, `f` waits for it.
pub fn when_ready(f: impl FnOnce() + 'static) {
    let mut f = Some(Box::new(f) as Box<dyn FnOnce()>);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !s.ready {
            s.waiting.extend(f.take());
        }
    });
    // Called outside the borrow: `f` may make pages, which attach.
    if let Some(f) = f {
        f();
    }
}

/// What a window says, in one line, when the list couldn't be put on.
pub const NOTICE: &str = "The tracker list couldn't be loaded; tracking prevention is still on.";

/// Whether the list couldn't be put on (false while it isn't known yet,
/// and when there is simply no list). The chrome then shows [`NOTICE`] in
/// one line at the window's top, as its own words, so the assistant reads
/// it with the rest of the chrome (Task 45g).
pub fn failed() -> bool {
    STATE.with(|s| s.borrow().failed)
}

/// WebKit's tracking prevention (ITP) on `session`: the lasting session and
/// each private window's.
pub fn enable_itp(session: &NetworkSession, which: &str) {
    session.set_itp_enabled(true);
    if cfg!(feature = "test-hooks") {
        let on = if session.is_itp_enabled() {
            "on"
        } else {
            "off"
        };
        log(&format!("{which} session: tracking prevention {on}"));
    }
}

fn log(line: &str) {
    eprintln!("pikko-browser: {line}");
}
