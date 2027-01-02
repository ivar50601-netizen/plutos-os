//! The Slides backend: a thin wrapper that puts `pikko_office::SlidesModule`
//! behind `AppBackend`, and the window side of presenting.
//!
//! The split is the one Docs has: tokens and native dialogs run here on the
//! main loop; the module's work (files, `pikko-export`, agentd, the shell's
//! notification hold) runs on its own small tokio runtime and gets paths
//! already checked against the window's roots. A page never sees a path.
//!
//! Presenting (ruling: GTK4 asks the compositor, no patch). With one monitor
//! the window goes fullscreen and the page shows the slideshow. With two or
//! more it goes fullscreen on the monitor it is already on and shows the
//! presenter view, and the slideshow window belongs on another monitor
//! (`fullscreen_on_monitor`); opening that second window needs SP5's
//! `AppCtx::open_window`, which is requested but not on this branch, so until
//! it lands the page is told `show_window: false` and offers the presenter
//! view with the slide on it. When monitors are unplugged (`monitors()`
//! items-changed) down to one, the page is sent `present_mode` and shows the
//! slideshow in the one window.

use std::cell::{OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use async_trait::async_trait;
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use pikko_app_bridge::AppCall;
use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::token::TokenTable;
use pikko_apps_common::dialogs::{GtkChooser, open_token, save_token};
use pikko_apps_common::invoker::{DocKind, docs_create_args};
use pikko_apps_common::tokens::{PathCtx, issue_existing, resolve_path, resolve_save_path};
use pikko_apps_core::drafts::current_pid_start;
use pikko_office::docs::EXPORT_PROGRAM;
use pikko_office::slides::{EXTENSION, FROM_DOCUMENT_PROMPT, ShellHold};
use pikko_office::{DocsModule, MakeStart, SlidesModule};
use pikko_web_host::scheme::Dynamic;
use serde_json::{Value, json};
use tokio::runtime::Runtime;

use crate::apps::notes::drafts_dir;
use crate::backend::{AppBackend, AppCtx, TokenTarget};

const FAILED: &str = "Slides couldn't start.";
const INTERRUPTED: &str = "The work was interrupted.";
const NOT_ALLOWED: &str = "This app can't do that.";
const WAITING: &str = "Waiting for your OK in the dock";

/// What a deck may be made from: Pikko's own files and plain text (agentd
/// checks again).
const SOURCE_EXTENSIONS: &[&str] = &["pikkodoc", "pikkosheet", "pikkoslides", "txt", "md"];
/// What the open dialog offers: Pikko's decks, and the Office files that
/// `SlidesOpen` answers with the OnlyOffice hand-off.
const OPEN_EXTENSIONS: &[&str] = &["pikkoslides", "pptx", "ppt", "odp"];
const PICTURE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

struct TokenCtx {
    tokens: Rc<RefCell<TokenTable<TokenTarget>>>,
    roots: Roots,
}

impl PathCtx for TokenCtx {
    fn tokens(&self) -> &RefCell<TokenTable<TokenTarget>> {
        &self.tokens
    }

    fn roots(&self) -> &Roots {
        &self.roots
    }
}

fn name_of(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_name_of(ctx: &AppCtx, token: &str) -> Result<String, String> {
    Ok(name_of(&resolve_path(ctx, token)?))
}

pub struct SlidesApp {
    module: Arc<SlidesModule>,
    runtime: OnceCell<Runtime>,
    /// Keeps the monitor-list watch of the window that is presenting.
    watch: RefCell<Option<(glib::WeakRef<gtk4::Window>, glib::SignalHandlerId)>>,
}

impl SlidesApp {
    pub fn new() -> Result<SlidesApp, String> {
        let home = glib::home_dir();
        let state = std::env::var("XDG_STATE_HOME").ok();
        let maker = DocsModule::new(
            drafts_dir(state.as_deref(), &home),
            std::process::id(),
            current_pid_start(),
            PathBuf::from(EXPORT_PROGRAM),
        );
        let module = SlidesModule::new(
            maker,
            PathBuf::from(EXPORT_PROGRAM),
            Arc::new(ShellHold::default()),
        );
        Ok(SlidesApp {
            module,
            runtime: OnceCell::new(),
            watch: RefCell::new(None),
        })
    }

    fn rt(&self) -> Result<&Runtime, String> {
        if self.runtime.get().is_none() {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("pikko-slides")
                .enable_all()
                .build()
                .map_err(|_| FAILED.to_owned())?;
            let _ = self.runtime.set(rt);
        }
        self.runtime.get().ok_or_else(|| FAILED.to_owned())
    }

    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(Arc<SlidesModule>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let module = self.module.clone();
        self.rt()?
            .spawn_blocking(move || f(module))
            .await
            .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
    }

    /// `SlidesFromDocument`: the path exists only inside `docs_create_args`
    /// and the one Invoke. What comes back is a token for the new file; the
    /// page decides when to open it, so a late answer can never replace what
    /// the person is editing.
    #[allow(clippy::wrong_self_convention)]
    async fn from_document(&self, token: String, ctx: &AppCtx) -> Result<Value, String> {
        let args = docs_create_args(ctx, DocKind::Deck, FROM_DOCUMENT_PROMPT, &[token])?;
        let module = self.module.clone();
        let agent = ctx.agent.clone();
        let start = self
            .rt()?
            .spawn(async move { module.from_document_start(&agent, args).await })
            .await
            .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))?;
        match start {
            MakeStart::Done { path, place } => {
                let token = issue_existing(ctx, &path)?;
                Ok(
                    json!({ "state": "done", "token": token, "name": name_of(&path), "where": place }),
                )
            }
            MakeStart::Waiting(waiter) => {
                let handle = self.rt()?.handle().clone();
                let module = self.module.clone();
                let window = ctx.window.clone();
                let tctx = TokenCtx {
                    tokens: ctx.tokens.clone(),
                    roots: ctx.roots.clone(),
                };
                glib::MainContext::default().spawn_local(async move {
                    let waited = handle
                        .spawn(async move { module.from_document_wait(waiter).await })
                        .await;
                    let data = match waited.unwrap_or_else(|_| Err(INTERRUPTED.to_owned())) {
                        Ok((path, place)) => match issue_existing(&tctx, &path) {
                            Ok(token) => json!({ "ok": true, "token": token, "name": name_of(&path), "where": place }),
                            Err(message) => json!({ "ok": false, "message": message }),
                        },
                        Err(message) => json!({ "ok": false, "message": message }),
                    };
                    window.emit(&json!({ "event": "made", "data": data }).to_string());
                });
                Ok(json!({ "state": "waiting", "message": WAITING }))
            }
        }
    }

    /// The monitor `win` is on, and how many monitors there are.
    fn monitors_of(win: &gtk4::Window) -> (Option<gdk::Monitor>, u32) {
        let display = gtk4::prelude::WidgetExt::display(win);
        let count = display.monitors().n_items();
        let on = win
            .surface()
            .and_then(|surface| display.monitor_at_surface(&surface));
        (on, count)
    }

    /// Fullscreen for the slideshow: on the window's own monitor (it shows
    /// the presenter view when there are two or more, the show itself when
    /// there is one); and a watch that tells the page when a monitor goes.
    fn go_fullscreen(&self, ctx: &AppCtx) -> Value {
        let Some(win) = ctx.window.parent() else {
            return json!({ "mode": "show", "outputs": 1, "show_window": false });
        };
        let (on, count) = Self::monitors_of(&win);
        match on {
            Some(m) => win.fullscreen_on_monitor(&m),
            None => win.fullscreen(),
        }
        self.unwatch();
        let handle = ctx.window.clone();
        let weak = win.downgrade();
        let display = gtk4::prelude::WidgetExt::display(&win);
        let id = display
            .monitors()
            .connect_items_changed(move |list, _, _, _| {
                // A monitor was unplugged or plugged in: the page is told how
                // many remain, and shows the slideshow alone when only one does.
                let outputs = list.n_items();
                if let Some(w) = weak.upgrade() {
                    w.fullscreen();
                }
                let mode = if outputs >= 2 { "presenter" } else { "show" };
                handle.emit(
                &json!({ "event": "present_mode", "data": { "mode": mode, "outputs": outputs } })
                    .to_string(),
            );
            });
        // Kept so `unwatch` can disconnect it from the same list.
        *self.watch.borrow_mut() = Some((win.downgrade(), id));
        json!({
            "mode": if count >= 2 { "presenter" } else { "show" },
            "outputs": count,
            "show_window": false,
        })
    }

    fn unwatch(&self) {
        if let Some((win, id)) = self.watch.borrow_mut().take()
            && let Some(w) = win.upgrade()
        {
            gtk4::prelude::WidgetExt::display(&w)
                .monitors()
                .disconnect(id);
        }
    }

    fn leave_fullscreen(&self, ctx: &AppCtx) {
        self.unwatch();
        if let Some(w) = ctx.window.parent() {
            w.unfullscreen();
        }
    }
}

#[async_trait(?Send)]
impl AppBackend for SlidesApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let win = ctx.win_id;
        let roots = ctx.roots.clone();
        match call {
            AppCall::SlidesOpen { token } => {
                let path = resolve_path(ctx, &token)?;
                self.blocking(move |m| m.open(win, &path, &roots)).await
            }
            AppCall::SlidesNew => self.module.new_deck(win),
            AppCall::SlidesNewFromTemplate { template } => {
                let path = pikko_office::template_path(template);
                self.blocking(move |m| m.new_from_template(win, &path, template.title()))
                    .await
            }
            AppCall::SlidesSaveBegin { doc, total } => self.module.save_begin(win, doc, total),
            AppCall::SlidesSaveChunk {
                doc,
                upload,
                seq,
                text,
            } => self.module.save_chunk(win, doc, upload, seq, &text),
            AppCall::SlidesSaveEnd { doc, upload } => {
                self.blocking(move |m| m.save_end(win, doc, upload, &roots))
                    .await
            }
            AppCall::SlidesDraftEnd { doc, upload } => {
                self.blocking(move |m| m.draft_end(win, doc, upload)).await
            }
            AppCall::SlidesDraftClear { doc } => self.module.draft_clear(win, doc),
            AppCall::SlidesRecoverFind => self.blocking(move |m| Ok(m.recover_find(win))).await,
            AppCall::SlidesRecoverTake => self.blocking(move |m| m.recover_take(win)).await,
            AppCall::SlidesRecoverDrop => self.blocking(move |m| Ok(m.recover_drop(win))).await,
            AppCall::SlidesSaveAs { doc } => {
                self.module.still_open(win, doc)?;
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match save_token(&chooser, ctx, "Save deck", "Untitled", EXTENSION).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        let path = resolve_save_path(ctx, &token, EXTENSION)?;
                        self.module.choose_target(win, doc, path)
                    }
                }
            }
            AppCall::SlidesPickOpen => {
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match open_token(&chooser, ctx, "Open a deck", OPEN_EXTENSIONS).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        Ok(json!({ "token": token, "name": file_name_of(ctx, &token)? }))
                    }
                }
            }
            AppCall::SlidesAddImage { doc } => {
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match open_token(&chooser, ctx, "Add a picture", PICTURE_EXTENSIONS).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        let path = resolve_path(ctx, &token)?;
                        self.blocking(move |m| m.add_image(win, doc, &path, &roots))
                            .await
                    }
                }
            }
            AppCall::SlidesPickDocument => {
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match open_token(&chooser, ctx, "Pick a document", SOURCE_EXTENSIONS).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        Ok(json!({ "token": token, "name": file_name_of(ctx, &token)? }))
                    }
                }
            }
            AppCall::SlidesEditInOnlyOffice { step } => {
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.edit_in_onlyoffice(win, step, &roots).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::SlidesExport { doc, format } => {
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.export(win, doc, format, &roots).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::SlidesFromDocument { token } => self.from_document(token, ctx).await,
            AppCall::SlidesPresent { from } => {
                let module = self.module.clone();
                let mut reply = self
                    .rt()?
                    .spawn(async move { module.present(win, from).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))?;
                // Only once notifications are held does the show go fullscreen.
                let screens = self.go_fullscreen(ctx);
                if let (Some(r), Some(s)) = (reply.as_object_mut(), screens.as_object()) {
                    r.extend(s.clone());
                }
                Ok(reply)
            }
            AppCall::SlidesEndPresent => {
                self.leave_fullscreen(ctx);
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.end_present(win).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            _ => Err(NOT_ALLOWED.to_owned()),
        }
    }

    fn dynamic(&self) -> Option<Dynamic> {
        let module = self.module.clone();
        Some(Rc::new(move |key: &str| {
            module
                .content(key)
                .map(|(bytes, mime)| (glib::Bytes::from_owned(bytes), mime.to_owned()))
        }))
    }

    fn keeps_unsaved_work(&self) -> bool {
        true
    }

    fn window_title(&self) -> Option<String> {
        Some("Slides".to_owned())
    }

    /// The tab's unsaved deck goes unless nobody was asked about it
    /// (`keep_draft`); a slideshow still on in the tab is over.
    fn forget(&self, session: u32, keep_draft: bool) {
        self.module.forget(session, keep_draft);
        if let Ok(rt) = self.rt() {
            let module = self.module.clone();
            rt.spawn(async move { module.end_present(session).await });
        }
    }

    /// The app is hidden or its last window closed: a slideshow is over, so
    /// the shell's notification hold must not outlive it.
    fn flush(&self, _closing_last: bool) {
        self.unwatch();
        if let Ok(rt) = self.rt() {
            let module = self.module.clone();
            rt.spawn(async move { module.end_all().await });
        }
    }
}
