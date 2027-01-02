//! The Sheets backend: a thin wrapper that puts `pikko_office::SheetsModule`
//! behind `AppBackend`.
//!
//! The split is the one Docs has. Resolving a host token to a path and the
//! native open and Save As choosers run here on the main loop (tokens and GTK
//! are not `Send`); the module's work (cells, formulas, files, `pikko-export`,
//! agentd) runs on its own small tokio runtime and gets paths already checked
//! against the window's roots, which it checks again. A page never sees a
//! path: only tokens, file names, words and the shown values of the cells it
//! draws.

use std::cell::OnceCell;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::AppCall;
use pikko_apps_common::dialogs::{GtkChooser, open_token, save_token};
use pikko_apps_common::tokens::{resolve_path, resolve_save_path};
use pikko_apps_core::drafts::current_pid_start;
use pikko_office::SheetsModule;
use pikko_office::sheets::{ChartSpot, EXPORT_PROGRAM, EXTENSION, region_locale};
use serde_json::{Value, json};
use tokio::runtime::Runtime;

use crate::apps::notes::drafts_dir;
use crate::backend::{AppBackend, AppCtx, id_in, name_file};

const FAILED: &str = "Sheets couldn't start.";
const INTERRUPTED: &str = "The work was interrupted.";
const NOT_ALLOWED: &str = "This app can't do that.";
/// What the open dialog offers: Pikko's workbooks, and the Excel files that
/// `SheetsOpen` answers with the OnlyOffice hand-off.
const OPEN_EXTENSIONS: &[&str] = &["pikkosheet", "xlsx", "xls", "ods", "csv"];

pub struct SheetsApp {
    module: Arc<SheetsModule>,
    /// The module's file, export and agentd work runs here; made at first use.
    runtime: OnceCell<Runtime>,
    /// The region chosen in Settings, followed for as long as it is kept.
    _region: Option<gio::Settings>,
}

const LOCALE_SCHEMA: &str = "org.gnome.system.locale";
const REGION: &str = "region";

/// The region setting, when it is installed (a missing schema would end the program, so look
/// first).
fn region_settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(LOCALE_SCHEMA, true)?;
    schema
        .has_key(REGION)
        .then(|| gio::Settings::new(LOCALE_SCHEMA))
}

/// The locale typed dates are read by (see [`region_locale`]).
fn region_now(settings: Option<&gio::Settings>) -> String {
    let chosen = settings.map(|s| s.string(REGION).to_string());
    region_locale(chosen.as_deref(), |k| std::env::var(k).ok())
}

impl SheetsApp {
    pub fn new() -> Result<SheetsApp, String> {
        let home = glib::home_dir();
        let state = std::env::var("XDG_STATE_HOME").ok();
        let module = SheetsModule::new(
            drafts_dir(state.as_deref(), &home),
            std::process::id(),
            current_pid_start(),
            PathBuf::from(EXPORT_PROGRAM),
        );
        // Typed dates follow the region, also when it is changed while Sheets is open.
        let region = region_settings();
        module.set_region(&region_now(region.as_ref()));
        if let Some(settings) = &region {
            let m = module.clone();
            settings.connect_changed(Some(REGION), move |s, _| {
                m.set_region(&region_now(Some(s)));
            });
        }
        Ok(SheetsApp {
            module,
            runtime: OnceCell::new(),
            _region: region,
        })
    }

    fn rt(&self) -> Result<&Runtime, String> {
        if self.runtime.get().is_none() {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("pikko-sheets")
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
        f: impl FnOnce(Arc<SheetsModule>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let module = self.module.clone();
        self.rt()?
            .spawn_blocking(move || f(module))
            .await
            .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
    }
}

#[async_trait(?Send)]
impl AppBackend for SheetsApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let win = ctx.win_id;
        let roots = ctx.roots.clone();
        match call {
            AppCall::SheetsOpen { token } => {
                let path = resolve_path(ctx, &token)?;
                self.blocking(move |m| m.open(win, &path, &roots)).await
            }
            AppCall::SheetsNew => self.module.new_book(win),
            AppCall::SheetsNewFromTemplate { template } => {
                let path = pikko_office::template_path(template);
                self.blocking(move |m| m.new_from_template(win, &path, template.title()))
                    .await
            }
            AppCall::SheetsCurrent => {
                let (mut reply, file) = self
                    .blocking(move |m| {
                        let reply = m.current(win)?;
                        let file = id_in(&reply, "book").and_then(|b| m.file_of(win, b, &roots));
                        Ok((reply, file))
                    })
                    .await?;
                name_file(ctx, &mut reply, file);
                Ok(reply)
            }
            // The engine works in memory, but a big apply or a sheet of
            // thousands of formulas takes a moment, so these run on the
            // blocking pool and the window stays alive meanwhile.
            AppCall::SheetsSetCell {
                book,
                sheet,
                row,
                col,
                input,
            } => {
                self.blocking(move |m| m.set_cell(win, book, sheet, row, col, &input))
                    .await
            }
            AppCall::SheetsSetFormat {
                book,
                sheet,
                row,
                col,
                fmt,
            } => self.module.set_format(win, book, sheet, row, col, fmt),
            AppCall::SheetsWindow {
                sheet,
                row0,
                rows,
                col0,
                cols,
            } => {
                self.blocking(move |m| m.window(win, sheet, row0, rows, col0, cols))
                    .await
            }
            AppCall::SheetsApply { book, sheet, edits } => {
                self.blocking(move |m| m.apply(win, book, sheet, &edits))
                    .await
            }
            AppCall::SheetsCharts { sheet } => self.blocking(move |m| m.charts(win, sheet)).await,
            AppCall::SheetsChartAdd {
                book,
                sheet,
                kind,
                title,
                values,
                labels,
            } => self
                .module
                .chart_add(win, book, sheet, kind, &title, &values, labels.as_deref()),
            AppCall::SheetsChartPlace {
                book,
                sheet,
                chart,
                row,
                col,
                rows,
                cols,
            } => {
                let spot = ChartSpot {
                    row,
                    col,
                    rows,
                    cols,
                };
                self.module.chart_place(win, book, sheet, chart, spot)
            }
            AppCall::SheetsChartRemove { book, sheet, chart } => {
                self.module.chart_remove(win, book, sheet, chart)
            }
            AppCall::SheetsChartRestore { book, sheet, chart } => {
                self.module.chart_restore(win, book, sheet, chart)
            }
            AppCall::SheetsSave { book } => self.blocking(move |m| m.save(win, book, &roots)).await,
            AppCall::SheetsSaveAs { book } => {
                self.module.still_open(win, book)?;
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match save_token(
                    &chooser,
                    ctx,
                    "Save as Plutos workbook",
                    "Untitled",
                    EXTENSION,
                )
                .await?
                {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        let path = resolve_save_path(ctx, &token, EXTENSION)?;
                        self.module.choose_target(win, book, path)
                    }
                }
            }
            AppCall::SheetsPickOpen => {
                let chooser = GtkChooser {
                    parent: ctx.window.parent(),
                };
                match open_token(&chooser, ctx, "Open a workbook", OPEN_EXTENSIONS).await? {
                    None => Ok(json!({ "cancelled": true })),
                    Some(token) => {
                        let name = resolve_path(ctx, &token)?
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        Ok(json!({ "token": token, "name": name }))
                    }
                }
            }
            AppCall::SheetsLook => self.blocking(move |m| m.look(win, &roots)).await,
            AppCall::SheetsKeepMine { book } => self.module.keep_mine(win, book),
            AppCall::SheetsTakeTheirs => self.blocking(move |m| m.take_theirs(win, &roots)).await,
            AppCall::SheetsAutosave { book } => self.blocking(move |m| m.autosave(win, book)).await,
            AppCall::SheetsRecoverFind => self.blocking(move |m| Ok(m.recover_find(win))).await,
            AppCall::SheetsRecoverTake => self.blocking(move |m| m.recover_take(win)).await,
            AppCall::SheetsRecoverDrop => self.blocking(move |m| Ok(m.recover_drop(win))).await,
            AppCall::SheetsEditInOnlyOffice { step } => {
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.edit_in_onlyoffice(win, step, &roots).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::SheetsExport { book, format } => {
                let module = self.module.clone();
                self.rt()?
                    .spawn(async move { module.export(win, book, format, &roots).await })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            AppCall::SheetsAsk {
                instruction,
                sheet,
                row0,
                rows,
                col0,
                cols,
            } => {
                let module = self.module.clone();
                let agent = ctx.agent.clone();
                self.rt()?
                    .spawn(async move {
                        module
                            .ask(&agent, win, &instruction, sheet, row0, rows, col0, cols)
                            .await
                    })
                    .await
                    .unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
            }
            _ => Err(NOT_ALLOWED.to_owned()),
        }
    }

    fn forget(&self, session: u32, keep_draft: bool) {
        self.module.forget(session, keep_draft);
    }

    fn keeps_unsaved_work(&self) -> bool {
        true
    }

    fn window_title(&self) -> Option<String> {
        Some("Sheets".to_owned())
    }
}

#[cfg(test)]
impl SheetsApp {
    /// Sheets with its drafts in the test's own `home`.
    pub fn test(home: &std::path::Path) -> SheetsApp {
        SheetsApp {
            module: SheetsModule::new(
                home.join("state/drafts"),
                std::process::id(),
                current_pid_start(),
                PathBuf::from("/nonexistent"),
            ),
            runtime: OnceCell::new(),
            _region: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pikko_apps_common::tokens::issue_existing;

    #[test]
    fn a_page_that_starts_again_is_told_the_file_its_workbook_is_in() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let app = SheetsApp::test(&home);
        let ctx = AppCtx::test(&home);
        let main = glib::MainContext::new();
        let call = |c: AppCall| main.block_on(app.handle(c, &ctx)).unwrap();
        let file = |name: &str| {
            let book = call(AppCall::SheetsNew)["book"].as_u64().unwrap() as u32;
            let path = home.join(name);
            app.module.choose_target(1, book, path.clone()).unwrap();
            call(AppCall::SheetsSave { book });
            issue_existing(&ctx, &path).unwrap()
        };
        let (launched, next) = (file("a.pikkosheet"), file("b.pikkosheet"));

        call(AppCall::SheetsOpen { token: launched });
        let token = next.clone();
        call(AppCall::SheetsOpen { token });
        let now = call(AppCall::SheetsCurrent);
        assert_eq!(now["open"], true);
        assert_eq!(now["token"], json!(next));
        // A workbook with no file of its own has none to name.
        call(AppCall::SheetsNew);
        assert_eq!(call(AppCall::SheetsCurrent)["token"], Value::Null);
    }
}
