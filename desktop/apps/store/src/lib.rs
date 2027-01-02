//! The App store's Rust half (GTK-free; `pikko-app store` wraps it in an
//! `AppBackend`).
//!
//! - One search over Ubuntu's archive, the Snap Store and Flathub, run by the
//!   short-lived `pikko-appsrc-helper`, merged with `pikko_appsrc::merge`
//!   (the best-maintained source is the default, the others are offered), plus
//!   the apps Pikko made and the websites the person pinned.
//! - Installing and removing never happen here. The module asks agentd
//!   (`apps.install`, `apps.uninstall`, `apps.remove_made`) through the
//!   locked-down `Invoker`, hands the approval to the shell's dock and waits
//!   for `ApprovalSettled`. The page only ever sees text and ids.
//! - Store listings (names, summaries, publishers) are data: they are cleaned
//!   and shown as text, and never trigger anything.
//! - Updating asks the same way (`apps.update`). Opening an app is asked of the
//!   shell (`Shell1.LaunchApp`), which starts it as the dock does, so an app is
//!   never part of the store's own unit.
//! - "Saved for later" is a file on this computer ([`saved`]).
//! - Pinned websites only write or delete a launcher file carrying
//!   `X-Pikko-WebApp`, so they need no approval and never touch other files.
//!   Taking a ready-made web app out of the launcher, or putting it back, is
//!   the same.
#![allow(
    clippy::collapsible_if,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

pub mod helper;
pub mod icons;
pub mod open;
pub mod saved;
mod shelf;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pikko_app_bridge::AppCall;
use pikko_apps_common::approval::{self, Events};
use pikko_apps_common::invoker::{InvokeReply, Invoker, app_ref_args, remove_made_args};
use pikko_appsrc::model::clean;
use pikko_appsrc::{AppEntry, AppRef, Level, Source, merge};
use pikko_genapp::Store as MadeStore;
use pikko_ipc::{Request, Settled};
use pikko_shell_core::agent::AgentClient;
use pikko_shell_core::shellctl;
use pikko_webapps::WebAppError;
use pikko_webapps::ready::{self, READY};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::helper::{Helper, LIST_TIMEOUT, Output, PLAN_TIMEOUT, REFRESH_TIMEOUT, SEARCH_TIMEOUT};
use crate::icons::{GENERIC_SVG, GENERIC_URL, Icons};
use crate::open::AppDirs;
use crate::saved::Saved;

/// The most rows a search returns.
pub const MAX_ROWS: usize = 30;
/// The most rows from made apps and websites in one search.
const MAX_LOCAL_ROWS: usize = 5;
/// The longest search text, in characters.
pub const MAX_QUERY_CHARS: usize = 100;
/// How long the module waits for an approval and the install behind it.
const SETTLE_MAX: Duration = Duration::from_secs(45 * 60);

pub const OFFLINE_LINE: &str = "You're offline. Showing the last list.";
pub const SNAP_DOWN_LINE: &str = "The Snap Store can't be reached right now.";
pub const WAITING: &str = "Waiting for your OK in the dock";
pub const NOT_ALLOWED: &str = "This app can't do that.";
const NO_APP: &str = "I can't find that app.";
const CANT_OPEN: &str = "That app didn't open. Try again.";
/// How many apps the module remembers having shown, for Save.
const SEEN_MAX: usize = 1000;

/// Where the module keeps and finds things.
pub struct StorePaths {
    /// The user's launchers folder (`~/.local/share/applications`).
    pub launchers: PathBuf,
    /// The apps Pikko made.
    pub made: MadeStore,
    /// The browser a pinned website opens in; `None` looks for Firefox when a
    /// website is added.
    pub browser: Option<PathBuf>,
    /// Where installed apps' launchers are.
    pub apps: AppDirs,
    /// The "Saved for later" file.
    pub saved: PathBuf,
}

pub struct StoreModule {
    helper: Helper,
    paths: StorePaths,
    icons: Mutex<Icons>,
    /// The listings shown so far: what Save keeps, so the page only names an app.
    seen: Mutex<HashMap<AppRef, AppEntry>>,
    saved: Mutex<Saved>,
    /// Set while one approval is waiting on the dock.
    waiting: Mutex<bool>,
    /// Events for the open page, as JSON text (`{"event": …, "data": …}`).
    events: UnboundedSender<String>,
}

/// Releases the "one question at a time" flag when dropped.
struct Waiting(Arc<StoreModule>);

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Ok(mut w) = self.0.waiting.lock() {
            *w = false;
        }
    }
}

/// What an approval-backed call is about.
#[derive(Clone)]
enum Action {
    Install(AppRef),
    Update(AppRef),
    Remove(AppRef),
    RemoveMade(String),
}

impl Action {
    fn tool(&self) -> &'static str {
        match self {
            Action::Install(_) => "apps.install",
            Action::Update(_) => "apps.update",
            Action::Remove(_) => "apps.uninstall",
            Action::RemoveMade(_) => "apps.remove_made",
        }
    }

    fn word(&self) -> &'static str {
        match self {
            Action::Install(_) => "install",
            Action::Update(_) => "update",
            Action::Remove(_) => "remove",
            Action::RemoveMade(_) => "remove_made",
        }
    }

    fn id(&self) -> &str {
        match self {
            Action::Install(a) | Action::Update(a) | Action::Remove(a) => &a.id,
            Action::RemoveMade(id) => id,
        }
    }

    fn source(&self) -> Value {
        match self {
            Action::Install(a) | Action::Update(a) | Action::Remove(a) => {
                json!(source_word(a.source))
            }
            Action::RemoveMade(_) => Value::Null,
        }
    }

    fn done_words(&self) -> &'static str {
        match self {
            Action::Install(_) => "Installed.",
            Action::Update(_) => "Updated.",
            _ => "Removed.",
        }
    }

    fn declined_words(&self) -> &'static str {
        match self {
            Action::Install(_) => "Not installed.",
            Action::Update(_) => "Not updated.",
            _ => "Not removed.",
        }
    }
}

pub fn source_word(s: Source) -> &'static str {
    match s {
        Source::Apt => "apt",
        Source::Snap => "snap",
        Source::Flatpak => "flatpak",
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// "12 MB", "1.4 GB"; empty when the size is not known.
pub fn size_text(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    if bytes == 0 {
        String::new()
    } else if bytes < MB {
        "less than 1 MB".into()
    } else if bytes < 1000 * MB {
        format!("{} MB", (bytes + MB / 2) / MB)
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}

fn level_word(l: Level) -> (&'static str, u8) {
    match l {
        Level::Strong => ("strong", 0),
        Level::Notice => ("notice", 1),
        Level::Info => ("info", 2),
    }
}

/// Plain words for a pinned website that was refused.
pub fn web_words(e: &WebAppError) -> &'static str {
    match e {
        WebAppError::NotHttps => "A website must start with https:// so the connection is private.",
        WebAppError::BadHost => "That doesn't look like a website name, such as example.com.",
        WebAppError::UserInfo => "Addresses with a user name or password aren't allowed.",
        WebAppError::BadPort => "Only the usual secure port is allowed.",
        WebAppError::BadUrlCharacter => "That address has a character that isn't allowed.",
        WebAppError::BadName => "The name must be 1 to 40 characters.",
    }
}

impl StoreModule {
    pub fn new(
        helper: Helper,
        paths: StorePaths,
        events: UnboundedSender<String>,
    ) -> Arc<StoreModule> {
        let saved = Mutex::new(Saved::read(&paths.saved));
        Arc::new(StoreModule {
            helper,
            paths,
            icons: Mutex::new(Icons::default()),
            seen: Mutex::default(),
            saved,
            waiting: Mutex::new(false),
            events,
        })
    }

    /// A file for the dynamic resolver (`store/icon/<token>`, `store/generic.svg`).
    pub fn content(&self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        if key == "store/generic.svg" {
            return Some((GENERIC_SVG.as_bytes().to_vec(), "image/svg+xml"));
        }
        self.icons.lock().ok()?.bytes(key)
    }

    /// One call from the page. Every other call is refused. The id of an app
    /// is checked with `AppRef::parse` before anything else happens.
    pub async fn handle(
        self: &Arc<Self>,
        call: AppCall,
        agent: &AgentClient,
    ) -> Result<Value, String> {
        match call {
            AppCall::StoreRefresh => self.refresh().await,
            AppCall::StoreSearch { query } => self.search(&query).await,
            AppCall::StoreDetail { source, id } => {
                let app = parse(source, &id)?;
                self.detail(&app).await
            }
            AppCall::StoreToday => self.today().await,
            AppCall::StoreCategory { category } => self.category(&category).await,
            AppCall::StorePage { source, id } => {
                let app = parse(source, &id)?;
                self.page(&app).await
            }
            AppCall::StorePictures { source, id } => {
                let app = parse(source, &id)?;
                self.pictures(&app).await
            }
            AppCall::StoreInstall { source, id } => {
                let app = parse(source, &id)?;
                self.approve(agent, Action::Install(app)).await
            }
            AppCall::StoreUpdate { source, id } => {
                let app = parse(source, &id)?;
                self.approve(agent, Action::Update(app)).await
            }
            AppCall::StoreUpdates => self.updates().await,
            AppCall::StorePicked => self.picked().await,
            AppCall::StoreCharts { kind } => self.charts(&kind).await,
            AppCall::StoreRating { source, id } => {
                let app = parse(source, &id)?;
                self.rating(&app).await
            }
            AppCall::StoreEvents => self.events().await,
            AppCall::StoreOpen { source, id } => {
                let app = parse(source, &id)?;
                self.open(&app).await
            }
            AppCall::StoreSave { source, id, on } => {
                let app = parse(source, &id)?;
                self.save(app, on).await
            }
            AppCall::StoreRemove { source, id } => {
                let app = parse(source, &id)?;
                self.approve(agent, Action::Remove(app)).await
            }
            AppCall::StoreInstalled => Ok(self.installed().await),
            AppCall::StoreWebAppAdd { name, site } => self.web_add(name, site).await,
            AppCall::StoreWebAppRemove { id } => self.web_remove(id).await,
            AppCall::StoreMadeApps => Ok(self.made()),
            AppCall::StoreMadeRemove { id } => {
                // Checked here as well as by the tool: it can never be a path.
                remove_made_args(&id)?;
                self.approve(agent, Action::RemoveMade(id)).await
            }
            _ => Err(NOT_ALLOWED.into()),
        }
    }

    fn icon_url(&self, path: Option<&std::path::Path>) -> String {
        match self.icons.lock() {
            Ok(mut i) => i.url_for(path),
            Err(_) => GENERIC_URL.to_owned(),
        }
    }

    /// A listing as the page gets it. It is remembered for Save.
    fn entry_json(&self, e: &AppEntry) -> Value {
        if let Ok(mut seen) = self.seen.lock() {
            if seen.len() >= SEEN_MAX {
                seen.clear();
            }
            seen.insert(e.app.clone(), e.clone());
        }
        json!({
            "source": source_word(e.app.source),
            "source_label": e.app.source.label(),
            "id": e.app.id,
            "name": clean(&e.name, 100),
            "summary": clean(&e.summary, 300),
            "icon": self.icon_url(e.icon.as_deref()),
            "verified": e.verified,
            "size_text": size_text(e.download_size),
        })
    }

    // ------------------------------------------------------------- the list

    /// `refresh all`: gets the app list ready. Sources that can't be reached
    /// are reported, not fatal.
    async fn refresh(&self) -> Result<Value, String> {
        let out = self
            .helper
            .run(&["refresh", "all"], REFRESH_TIMEOUT)
            .await?;
        Ok(reach(&out))
    }

    async fn search(&self, query: &str) -> Result<Value, String> {
        let q = query.trim();
        if q.is_empty() || q.chars().count() > MAX_QUERY_CHARS || q.chars().any(char::is_control) {
            return Err("Type what you're looking for, up to 100 letters.".into());
        }
        let out = self
            .helper
            .run(
                &["search", q, "--limit", &MAX_ROWS.to_string()],
                SEARCH_TIMEOUT,
            )
            .await?;
        let mut entries: Vec<AppEntry> = out
            .ok
            .as_ref()
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| serde_json::from_value::<AppEntry>(v.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        // The helper checked these already; a row with a bad id is dropped here too.
        entries.retain(|e| AppRef::parse(e.app.source, &e.app.id).is_ok());
        let mut rows: Vec<Value> = self.local_rows(q);
        for row in merge(entries, now_unix()) {
            if rows.len() >= MAX_ROWS {
                break;
            }
            rows.push(json!({
                "default": self.entry_json(&row.default),
                "others": row.others.iter().map(|o| self.entry_json(o)).collect::<Vec<_>>(),
            }));
        }
        rows.truncate(MAX_ROWS);
        let mut reply = reach(&out);
        reply["rows"] = json!(rows);
        if let Some((_, message)) = &out.error {
            // Every source failed: only made apps and websites could answer.
            reply["message"] = json!(if message.is_empty() {
                SNAP_DOWN_LINE
            } else {
                message.as_str()
            });
        }
        Ok(reply)
    }

    /// Made apps and pinned websites whose names contain the query.
    fn local_rows(&self, q: &str) -> Vec<Value> {
        let needle = q.to_lowercase();
        let hit = |name: &str| name.to_lowercase().contains(&needle);
        let row = |source: &str, label: &str, id: &str, name: &str, summary: &str| {
            json!({
                "default": {
                    "source": source, "source_label": label, "id": id,
                    "name": clean(name, 100), "summary": summary,
                    "icon": GENERIC_URL, "verified": false, "size_text": "",
                },
                "others": [],
            })
        };
        let mut rows = Vec::new();
        for a in self.paths.made.list() {
            if rows.len() >= MAX_LOCAL_ROWS {
                break;
            }
            if hit(&a.name) {
                rows.push(row(
                    "made",
                    "Made for you",
                    &a.id,
                    &a.name,
                    "An app Plutos made for you.",
                ));
            }
        }
        for a in READY {
            if rows.len() >= MAX_LOCAL_ROWS {
                break;
            }
            if hit(a.name) {
                rows.push(row(
                    "web",
                    "Websites",
                    &a.app_id(),
                    a.name,
                    &format!("A website run by {}, as an app.", a.owner),
                ));
            }
        }
        for w in pikko_webapps::list(&self.paths.launchers) {
            if rows.len() >= MAX_LOCAL_ROWS {
                break;
            }
            if hit(&w.name) {
                rows.push(row(
                    "web",
                    "Websites",
                    &w.id,
                    &w.name,
                    "A website you added as an app.",
                ));
            }
        }
        rows
    }

    async fn detail(&self, app: &AppRef) -> Result<Value, String> {
        let out = self
            .helper
            .run(&["plan", source_word(app.source), &app.id], PLAN_TIMEOUT)
            .await?;
        let Some(plan) = out.ok else {
            return Err(match out.error {
                Some((_, m)) if !m.is_empty() => m,
                _ => "I couldn't get the details for that app.".into(),
            });
        };
        let mut lines: Vec<(u8, Value)> = plan
            .get("permissions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(40)
                    .filter_map(|p| {
                        let words = clean(p.get("words")?.as_str()?, 200);
                        let level = match p.get("level")?.as_str()? {
                            "strong" => Level::Strong,
                            "notice" => Level::Notice,
                            _ => Level::Info,
                        };
                        let (w, rank) = level_word(level);
                        Some((rank, json!({ "words": words, "level": w })))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Strong first; the sort is stable, so each group keeps the helper's order.
        lines.sort_by_key(|(rank, _)| *rank);
        // The same questions for every app, answered (board: PvAppStore).
        // An older helper, or a source that can't say, sends none.
        let answers: Vec<Value> = plan
            .get("answers")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(20)
                    .filter_map(|x| {
                        let level = match x.get("level")?.as_str()? {
                            "strong" => Level::Strong,
                            "notice" => Level::Notice,
                            _ => Level::Info,
                        };
                        Some(json!({
                            "what": clean(x.get("what")?.as_str()?, 200),
                            "answer": clean(x.get("answer")?.as_str()?, 100),
                            "level": level_word(level).0,
                        }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let num = |k: &str| plan.get(k).and_then(Value::as_u64).unwrap_or(0);
        Ok(json!({
            "source": source_word(app.source),
            "source_label": app.source.label(),
            "id": app.id,
            "name": clean(plan.get("name").and_then(Value::as_str).unwrap_or(&app.id), 100),
            "download_text": size_text(num("download_size")),
            "installed_text": size_text(num("installed_size")),
            "permissions": lines.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            "answers": answers,
            "needs_snap_service": plan.get("needs_snapd").and_then(Value::as_bool).unwrap_or(false),
            "steps": plan.get("steps").and_then(Value::as_array).map(|a| {
                a.iter().filter_map(Value::as_str).take(10).map(|s| clean(s, 200)).collect::<Vec<_>>()
            }).unwrap_or_default(),
        }))
    }

    // ------------------------------------------------- installed, made, web

    async fn installed(&self) -> Value {
        let mut apps = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        match self.helper.run(&["installed"], LIST_TIMEOUT).await {
            Ok(out) => {
                for v in out
                    .ok
                    .as_ref()
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Ok(app) = serde_json::from_value::<AppRef>(
                        v.get("app").cloned().unwrap_or(Value::Null),
                    ) else {
                        continue;
                    };
                    if AppRef::parse(app.source, &app.id).is_err() {
                        continue;
                    }
                    let mut row = self.row(&app, v);
                    row["can_open"] = json!(self.paths.apps.desktop_id(&app).is_some());
                    apps.push(row);
                }
                failed.extend(out.source_errors.into_iter().map(|(s, _)| s));
                if out.error.is_some() {
                    failed.push("all".into());
                }
            }
            Err(_) => failed.push("all".into()),
        }
        apps.truncate(500);
        json!({
            "apps": apps, "failed": failed, "saved": self.saved_list(),
            "web_apps": self.web_list(), "ready_apps": self.ready_list(),
        })
    }

    /// What every row about an installed app has, from the helper's words.
    fn row(&self, app: &AppRef, v: &Value) -> Value {
        let name = v.get("name").and_then(Value::as_str).unwrap_or(&app.id);
        let icon = v.get("icon").and_then(Value::as_str).map(PathBuf::from);
        json!({
            "source": source_word(app.source),
            "source_label": app.source.label(),
            "id": app.id,
            "name": clean(name, 100),
            "icon": self.icon_url(icon.as_deref()),
        })
    }

    /// Asks the shell to start an installed app, by the launcher found for it
    /// here; the shell checks it is one it shows.
    async fn open(&self, app: &AppRef) -> Result<Value, String> {
        let id = self
            .paths
            .apps
            .desktop_id(app)
            .ok_or("That app has nothing to open.")?;
        let conn = zbus::Connection::session()
            .await
            .map_err(|_| CANT_OPEN.to_owned())?;
        conn.call_method(
            Some(shellctl::BUS_NAME),
            shellctl::PATH,
            Some(shellctl::INTERFACE),
            shellctl::LAUNCH_APP,
            &(id,),
        )
        .await
        .map_err(|_| CANT_OPEN.to_owned())?;
        Ok(json!({ "opened": true }))
    }

    fn saved_list(&self) -> Vec<Value> {
        let list = self
            .saved
            .lock()
            .map(|s| s.list().to_vec())
            .unwrap_or_default();
        list.iter().map(|e| self.entry_json(e)).collect()
    }

    /// Keeps an app for later, or takes it out. The words kept are the ones
    /// the store showed, never ones the page sent.
    async fn save(&self, app: AppRef, on: bool) -> Result<Value, String> {
        let entry = if on {
            let seen = self.seen.lock().ok().and_then(|s| s.get(&app).cloned());
            match seen {
                Some(e) => Some(e),
                None => {
                    self.page(&app).await?;
                    self.seen.lock().ok().and_then(|s| s.get(&app).cloned())
                }
            }
        } else {
            None
        };
        {
            let mut saved = self.saved.lock().map_err(|_| saved::CANT.to_owned())?;
            match entry {
                Some(e) => saved.add(e)?,
                None if on => return Err(NO_APP.into()),
                None => saved.remove(&app)?,
            }
        }
        Ok(json!({ "saved": self.saved_list() }))
    }

    /// The websites tab's two lists.
    fn web_reply(&self) -> Value {
        json!({ "web_apps": self.web_list(), "ready_apps": self.ready_list() })
    }

    /// The ready-made web apps, and which are in the launcher.
    fn ready_list(&self) -> Vec<Value> {
        READY
            .iter()
            .map(|a| {
                json!({
                    "id": a.app_id(), "name": a.name, "site": a.start, "shown_site": a.site(),
                    "owner": a.owner, "here": !a.is_taken_out(&self.paths.launchers),
                })
            })
            .collect()
    }

    fn web_list(&self) -> Vec<Value> {
        pikko_webapps::list(&self.paths.launchers)
            .into_iter()
            .map(|w| json!({ "id": w.id, "name": clean(&w.name, 40), "site": w.url }))
            .collect()
    }

    fn made(&self) -> Value {
        let apps: Vec<Value> = self
            .paths
            .made
            .list()
            .into_iter()
            .map(|a| json!({ "id": a.id, "name": clean(&a.name, 60) }))
            .collect();
        json!({ "apps": apps })
    }

    /// Adds a website, or puts a ready-made app that was removed back (its
    /// own name and address, as the page has them).
    async fn web_add(&self, name: String, site: String) -> Result<Value, String> {
        if let Some(app) = READY.iter().find(|a| a.name == name && a.start == site) {
            if app.is_taken_out(&self.paths.launchers) {
                return match app.put_back(&self.paths.launchers) {
                    Ok(()) => Ok(self.web_reply()),
                    Err(_) => Err("I couldn't add that website.".into()),
                };
            }
        }
        let app = pikko_webapps::validate(&name, &site).map_err(|e| web_words(&e).to_owned())?;
        let browser = self
            .paths
            .browser
            .clone()
            .or_else(pikko_webapps::find_browser)
            .ok_or("Firefox isn't installed, so a website can't be added yet.")?;
        let dir = self.paths.launchers.clone();
        let written =
            tokio::task::spawn_blocking(move || pikko_webapps::write(&dir, &app, &browser))
                .await
                .map_err(|_| "The work was interrupted.".to_owned())?;
        match written {
            Ok(_) => Ok(self.web_reply()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err("Another launcher already has that name, so I left it alone.".into())
            }
            Err(_) => Err("I couldn't add that website.".into()),
        }
    }

    async fn web_remove(&self, id: String) -> Result<Value, String> {
        let dir = self.paths.launchers.clone();
        let removed = tokio::task::spawn_blocking(move || {
            match ready::by_desktop_id(&format!("{id}.desktop")) {
                Some(app) => app.take_out(&dir),
                None => pikko_webapps::remove(&dir, &id),
            }
        })
        .await
        .map_err(|_| "The work was interrupted.".to_owned())?;
        match removed {
            Ok(()) => Ok(self.web_reply()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err("That website isn't there any more.".into())
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Err("Plutos didn't make that one, so I left it alone.".into())
            }
            Err(_) => Err("I couldn't remove that website.".into()),
        }
    }

    // ------------------------------------------------- install and remove

    fn take_waiting(self: &Arc<Self>) -> Result<Waiting, String> {
        let mut w = self
            .waiting
            .lock()
            .map_err(|_| "Something went wrong. Please try again.".to_owned())?;
        if *w {
            return Err("Another question is waiting in your dock. Answer it first.".into());
        }
        *w = true;
        Ok(Waiting(self.clone()))
    }

    /// Asks agentd to install or remove, shows its approval on the shell's
    /// dock, and returns at once with `{state: "waiting"}`; the outcome comes
    /// later as a `settled` event. Nothing is sent to agentd for a bad id
    /// (the caller has parsed it) or while another question is waiting.
    async fn approve(
        self: &Arc<Self>,
        agent: &AgentClient,
        action: Action,
    ) -> Result<Value, String> {
        let args = match &action {
            Action::Install(a) | Action::Update(a) | Action::Remove(a) => app_ref_args(a),
            Action::RemoveMade(id) => remove_made_args(id)?,
        };
        let guard = self.take_waiting()?;
        // The event connection is open before Invoke, so the outcome can't be missed.
        let mut events = approval::open_events(agent, Duration::from_secs(3))
            .await
            .map_err(|e| e.words().to_owned())?;
        let reply = Invoker::store(agent.clone())
            .call(action.tool(), args)
            .await
            .map_err(|e| e.words().to_owned())?;
        match reply {
            InvokeReply::Refused(m) => Err(plain(&m)),
            InvokeReply::Done { .. } => {
                Ok(json!({ "state": "done", "message": action.done_words() }))
            }
            InvokeReply::NeedsApproval(na) => {
                if let Err(e) = approval::present(&na).await {
                    // Nobody can answer a question that isn't shown: decline it.
                    let _ = agent.call(Request::Decline { id: na.id }).await;
                    return Err(e.words().to_owned());
                }
                let me = self.clone();
                let agent = agent.clone();
                tokio::spawn(async move {
                    let data = me.settle(&agent, &mut events, na.id, &action).await;
                    // Free first: the page may ask the next question (Update
                    // all) as soon as it hears how this one ended.
                    drop(guard);
                    me.push("settled", data);
                });
                Ok(json!({ "state": "waiting", "message": WAITING }))
            }
        }
    }

    /// Waits for how the approval ended and says so in plain words.
    async fn settle(
        &self,
        agent: &AgentClient,
        events: &mut Events,
        id: uuid::Uuid,
        action: &Action,
    ) -> Value {
        let mut data =
            json!({ "action": action.word(), "source": action.source(), "id": action.id() });
        let waited = tokio::time::timeout(SETTLE_MAX, approval::wait_settled(events, id)).await;
        let (how, message) = match waited {
            Ok(Ok(s)) => match s.how {
                Settled::Approved => ("approved", action.done_words().to_owned()),
                Settled::Declined => ("declined", action.declined_words().to_owned()),
                Settled::Expired => (
                    "expired",
                    match action {
                        Action::Install(_) => {
                            "That wasn't answered in time, so nothing was installed.".to_owned()
                        }
                        Action::Update(_) => {
                            "That wasn't answered in time, so nothing was updated.".to_owned()
                        }
                        _ => "That wasn't answered in time, so nothing was removed.".to_owned(),
                    },
                ),
                Settled::Failed => (
                    "failed",
                    plain_or("Something went wrong, so nothing was changed.", &s.message),
                ),
            },
            Ok(Err(e)) => ("failed", e.words().to_owned()),
            Err(_) => {
                let _ = agent.call(Request::Decline { id }).await;
                (
                    "failed",
                    "That took too long, so I stopped waiting.".to_owned(),
                )
            }
        };
        data["how"] = json!(how);
        data["message"] = json!(message);
        if how == "approved" {
            // Read what is installed again (made apps: the made list).
            match action {
                Action::RemoveMade(_) => data["made"] = self.made(),
                _ => data["installed"] = self.installed().await,
            }
        }
        data
    }

    fn push(&self, event: &str, data: Value) {
        let _ = self
            .events
            .send(json!({ "event": event, "data": data }).to_string());
    }
}

fn parse(source: Source, id: &str) -> Result<AppRef, String> {
    AppRef::parse(source, id).map_err(|_| NO_APP.to_owned())
}

/// agentd's or a source's words, without control characters and at most 300 long.
fn plain(s: &str) -> String {
    plain_or("Something went wrong, so nothing was changed.", s)
}

fn plain_or(fallback: &str, s: &str) -> String {
    let c = clean(s, 300);
    if c.trim().is_empty() {
        fallback.to_owned()
    } else {
        c
    }
}

/// Which sources could not be reached, in the words the page shows.
fn reach(out: &Output) -> Value {
    let offline = out.source_errors.iter().any(|(_, k)| k == "offline")
        || out.error.as_ref().is_some_and(|(k, _)| k == "offline");
    let snap_down = out.source_errors.iter().any(|(s, _)| s == "snap");
    let failed: HashSet<&str> = out.source_errors.iter().map(|(s, _)| s.as_str()).collect();
    let mut failed: Vec<&str> = failed.into_iter().collect();
    failed.sort_unstable();
    json!({
        "offline": offline,
        "snap_down": snap_down,
        "failed": failed,
        "offline_line": if offline { Some(OFFLINE_LINE) } else { None },
        "snap_line": if snap_down { Some(SNAP_DOWN_LINE) } else { None },
    })
}

/// The app host runs `handle` on a tokio runtime, so its future must be `Send`.
#[allow(dead_code)]
fn handle_is_send(m: Arc<StoreModule>, agent: AgentClient, call: AppCall) {
    fn is_send<T: Send>(_: T) {}
    is_send(async move { m.handle(call, &agent).await });
}
