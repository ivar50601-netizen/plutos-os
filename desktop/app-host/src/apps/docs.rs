//! The Docs backend: a thin wrapper that puts `pikko_office::DocsModule`
//! behind `AppBackend`.
//!
//! The split follows what may cross threads. Everything that needs a token
//! table or a native dialog (resolving a host token to a path, the open and
//! Save As choosers) runs here, on the main loop, because tokens and GTK are
//! not `Send`. The module's work (reading and writing files, `pikko-export`,
//! agentd and the dock) runs on its own small tokio runtime and gets paths
//! that were already checked against the window's roots, which it checks
//! again. A page never sees a path: only tokens, file names, words and the
//! `pikko://app/docs/...` addresses the dynamic resolver serves from memory.

use std::cell::{OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use async_trait::async_trait;
use gtk4::glib;
use pikko_app_bridge::AppCall;
use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::token::TokenTable;
use pikko_apps_common::dialogs::{GtkChooser, open_token, save_token};
use pikko_apps_common::invoker::{DocKind, docs_create_args};
use pikko_apps_common::tokens::{PathCtx, issue_existing, resolve_path, resolve_save_path};
use pikko_apps_core::drafts::current_pid_start;
use pikko_office::docs::{EXPORT_PROGRAM, EXTENSION};
use pikko_office::{DocsModule, MakeStart};
use pikko_web_host::scheme::Dynamic;
use serde_json::{Value, json};
use tokio::runtime::Runtime;

use crate::apps::notes::drafts_dir;
use crate::backend::{AppBackend, AppCtx, TokenTarget, id_in, name_file};

const FAILED: &str = "Docs couldn't start.";
const INTERRUPTED: &str = "The work was interrupted.";
const NOT_ALLOWED: &str = "This app can't do that.";
const WAITING: &str = "Waiting for your OK in the dock";

/// What a new document may be described from: Pikko's own files and plain text.
const SOURCE_EXTENSIONS: &[&str] = &["pikkodoc", "pikkosheet", "pikkoslides", "txt", "md"];
/// What the open dialog offers: Pikko's documents, and the Office files that
/// `DocsOpen` answers with the OnlyOffice hand-off.
const OPEN_EXTENSIONS: &[&str] = &["pikkodoc", "docx", "doc", "odt", "rtf"];
const PICTURE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

/// A window's tokens and roots, for turning a path into a token after the
/// call that asked for it has been answered.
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

/// The file name (not the path) behind a token.
fn file_name_of(ctx: &AppCtx, token: &str) -> Result<String, String> {
    Ok(resolve_path(ctx, token)?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default())
}

pub struct DocsApp {
    module: Arc<DocsModule>,
    /// The module's file, export and agentd work runs here; made at first use.
    runtime: OnceCell<Runtime>,
}

impl DocsApp {
    pub fn new() -> Result<DocsApp, String> {
        let home = glib::home_dir();
        let state = std::env::var("XDG_STATE_HOME").ok();
        let module = DocsModule::new(
            drafts_dir(state.as_deref(), &home),
            std::process::id(),
            current_pid_start(),
            PathBuf::from(EXPORT_PROGRAM),
        );
        Ok(DocsApp {
            module,
            runtime: OnceCell::new(),
        })
    }

    fn rt(&self) -> Result<&Runtime, String> {
        if self.runtime.get().is_none() {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("pikko-docs")
                .enable_all()
                .build()
                .map_err(|_| FAILED.to_owned())?;
            let _ = self.runtime.set(rt);
        }
        self.runtime.get().ok_or_else(|| FAILED.to_owned())
    }

    /// Runs file work on the runtime's blocking pool.
    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(Arc<DocsModule>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let module = self.module.clone();
        self.rt()?
            .spawn_blocking(move || f(module))
            .await
            .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
    }

    /// `DocsMakeFromPrompt`: the paths exist only inside `docs_create_args`
    /// and the one Invoke. What comes back is a **token** for the new file
    /// (never a path); the page decides when to open it (after asking about
    /// unsaved changes), so a late answer can never replace what the person is
    /// typing.
    async fn make(
        &self,
        prompt: String,
        sources: Vec<String>,
        ctx: &AppCtx,
    ) -> Result<Value, String> {
        let args = docs_create_args(ctx, DocKind::Doc, &prompt, &sources)?;
        let module = self.module.clone();
        let agent = ctx.agent.clone();
        let start = self
            .rt()?
            .spawn(async move { module.make_start(&agent, args).await })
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
                // The question is on the dock. The page is told at once; the
                // outcome comes later as a `made` event, from this window's
                // main loop, with a token for the new document.
                let handle = self.rt()?.handle().clone();
                let module = self.module.clone();
                let window = ctx.window.clone();
                let tctx = TokenCtx {
                    tokens: ctx.tokens.clone(),
                    roots: ctx.roots.clone(),
                };
                glib::MainContext::default().spawn_local(async move {
                    let waited = handle.spawn(async move { module.make_wait(waiter).await }).await;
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
}

#[async_trait(?Send)]
impl AppBackend for DocsApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let win = ctx.win_id;
        let roots = ctx.roots.clone();
        match call {
            AppCall::DocsOpen { token } => {
                let path = resolve_path(ctx, &token)?;
                self.blocking(move |m| m.open(win, &path, &roots)).await
            }
            AppCall::DocsNew => self.module.new_doc(win),
            AppCall::DocsNewFromTemplate { template } => {
                let path = pikko_office::template_path(template);
                self.blocking(move |m| m.new_from_template(win, &path, template.title()))
                    .await
            }
            AppCall::DocsSaveBegin { doc, total } => self.module.save_begin(win, doc, total),
            AppCall::DocsSaveChunk {
                doc,
                upload,
                seq,
                text,
            } => self.module.save_chunk(win, doc, upload, seq, &text),
            AppCall::DocsSaveEnd { doc, upload } => {
                self.blocking(move |m| m.save_end(win, doc, upload, &roots))
                    .await
            }
            AppCall::DocsDraftEnd { doc, upload } => {
                self.blocking(move |m| m.draft_end(win, doc, upload)).await
            }
            AppCall::DocsLook { unsaved } => {
                self.blocking(move |m| m.look(win, unsaved, &roots)).await
            }
            AppCall::DocsKeepMine { doc } => self.module.keep_mine(win, doc),
            AppCall::DocsTakeTheirs => self.blocking(move |m| m.take_theirs(win, &roots)).await,
            AppCall::DocsDraftClear { doc } => self.module.draft_clear(win, doc),
            AppCall::DocsRecoverFind => self.blocking(move |m| Ok(m.recover_find(win))).await,
            AppCall::DocsRecoverTake => {
                let (mut reply, file) = self
                    .blocking(move |m| {
                        let reply = m.recover_take(win)?;
                        let file = id_in(&reply, "doc").and_then(|d| m.file_of(win, d, &roots));
                        Ok((reply, file))
                    })
                    .await?;
                name_file(ctx, &mut reply, file);
                Ok(reply)
            }
            AppCall::DocsRecoverDrop => self.blocking(move |m| Ok(m.recover_drop(win))).await,
            AppCall::DocsSaveAs { doc } => {
                self.module.still_open(win, doc)?;
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match save_token(
                    &chooser,
                    ctx,
                    "Save as Plutos document",
                    "Untitled",
                    EXTENSION,
                )
                .await?
                {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        let path = resolve_save_path(ctx, &token, EXTENSION)?;
                        self.module.choose_target(win, doc, path)
                    }
                }
            }
            AppCall::DocsAddImage { doc } => {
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
            AppCall::DocsPickOpen => {
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match open_token(&chooser, ctx, "Open a document", OPEN_EXTENSIONS).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        Ok(json!({ "token": token, "name": file_name_of(ctx, &token)? }))
                    }
                }
            }
            AppCall::DocsPickSource => {
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match open_token(&chooser, ctx, "Pick a file", SOURCE_EXTENSIONS).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        Ok(json!({ "token": token, "name": file_name_of(ctx, &token)? }))
                    }
                }
            }
            AppCall::DocsEditInOnlyOffice { step } => {
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.edit_in_onlyoffice(win, step, &roots).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::DocsExport { doc, format } => {
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.export(win, doc, format, &roots).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::DocsAsk {
                instruction,
                selection,
            } => {
                let module = self.module.clone();
                let agent = ctx.agent.clone();
                self.rt()?
                    .spawn(async move { module.ask(&agent, &instruction, &selection).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::DocsMakeFromPrompt { prompt, sources } => {
                self.make(prompt, sources, ctx).await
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

    fn forget(&self, session: u32, keep_draft: bool) {
        self.module.forget(session, keep_draft);
    }

    fn keeps_unsaved_work(&self) -> bool {
        true
    }

    fn window_title(&self) -> Option<String> {
        Some("Docs".to_owned())
    }
}

#[cfg(test)]
impl DocsApp {
    /// Docs with its drafts in the test's own `home`.
    pub fn test(home: &std::path::Path) -> DocsApp {
        DocsApp {
            module: DocsModule::new(
                home.join("state/drafts"),
                std::process::id(),
                current_pid_start(),
                PathBuf::from("/nonexistent"),
            ),
            runtime: OnceCell::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_starts_again_is_told_the_file_its_text_is_in() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let app = DocsApp::test(&home);
        let ctx = AppCtx::test(&home);
        let main = glib::MainContext::new();
        let call = |c: AppCall| main.block_on(app.handle(c, &ctx)).unwrap();
        let id = |r: &Value| r["doc"].as_u64().unwrap() as u32;
        let text = serde_json::to_string(&pikko_office::docs::blank()).unwrap();
        let sent = |doc: u32| {
            let total = text.len() as u32;
            let r = call(AppCall::DocsSaveBegin { doc, total });
            let upload = r["upload"].as_u64().unwrap() as u32;
            call(AppCall::DocsSaveChunk {
                doc,
                upload,
                seq: 0,
                text: text.clone(),
            });
            upload
        };
        // What the page is given once it has started again with its own text.
        let again = |doc: u32| {
            let upload = sent(doc);
            call(AppCall::DocsDraftEnd { doc, upload });
            let r = call(AppCall::DocsRecoverTake);
            assert_eq!(r["resumed"], true);
            r["token"].clone()
        };
        let file = |name: &str| {
            let doc = id(&call(AppCall::DocsNew));
            let path = home.join(name);
            app.module.choose_target(1, doc, path.clone()).unwrap();
            let upload = sent(doc);
            call(AppCall::DocsSaveEnd { doc, upload });
            issue_existing(&ctx, &path).unwrap()
        };
        let (launched, next) = (file("a.pikkodoc"), file("b.pikkodoc"));

        call(AppCall::DocsOpen { token: launched });
        let token = next.clone();
        let doc = id(&call(AppCall::DocsOpen { token }));
        assert_eq!(again(doc), json!(next));
        // A document with no file of its own has none to name.
        let doc = id(&call(AppCall::DocsNew));
        assert_eq!(again(doc), Value::Null);
    }
}
