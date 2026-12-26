//! The App store's backend: a thin wrapper that puts `pikko_store::StoreModule`
//! behind `AppBackend`.
//!
//! The module's work (the helper process, agentd, the dock) runs on its own
//! small tokio runtime; the window's main loop only awaits it. The module
//! sends the page events (an install's outcome) as JSON text over a channel,
//! and a task on the main loop hands them to the window. Icons are served
//! from memory at `pikko://app/store/icon/<token>` after a PNG/JPEG check.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use async_trait::async_trait;
use gtk4::glib;
use pikko_app_bridge::AppCall;
use pikko_store::helper::Helper;
use pikko_store::open::AppDirs;
use pikko_store::{StoreModule, StorePaths};
use pikko_web_host::scheme::Dynamic;
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::backend::{AppBackend, AppCtx};

const FAILED: &str = "The app store couldn't start.";

pub struct StoreApp {
    module: Arc<StoreModule>,
    runtime: OnceCell<Runtime>,
    events: RefCell<Option<UnboundedReceiver<String>>>,
    pumping: Cell<bool>,
}

impl StoreApp {
    pub fn new() -> Result<StoreApp, String> {
        let (tx, rx) = unbounded_channel();
        let paths = StorePaths {
            launchers: glib::user_data_dir().join("applications"),
            made: super::madeapp::store(),
            browser: None,
            apps: AppDirs {
                launchers: std::iter::once(glib::user_data_dir())
                    .chain(glib::system_data_dirs())
                    .map(|d| d.join("applications"))
                    .collect(),
                packages: "/var/lib/dpkg/info".into(),
            },
            saved: glib::user_data_dir().join("pikko/store-saved.json"),
        };
        let module = StoreModule::new(Helper::new(), paths, tx);
        Ok(StoreApp {
            module,
            runtime: OnceCell::new(),
            events: RefCell::new(Some(rx)),
            pumping: Cell::new(false),
        })
    }

    fn rt(&self) -> Result<&Runtime, String> {
        if self.runtime.get().is_none() {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("pikko-store")
                .enable_all()
                .build()
                .map_err(|_| FAILED.to_owned())?;
            let _ = self.runtime.set(rt);
        }
        self.runtime.get().ok_or_else(|| FAILED.to_owned())
    }

    /// Hands the module's events to this window, from the main loop.
    fn pump(&self, ctx: &AppCtx) {
        if self.pumping.replace(true) {
            return;
        }
        let Some(mut rx) = self.events.borrow_mut().take() else {
            return;
        };
        let window = ctx.window.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(json) = rx.recv().await {
                window.emit(&json);
            }
        });
    }
}

#[async_trait(?Send)]
impl AppBackend for StoreApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        self.pump(ctx);
        let module = self.module.clone();
        let agent = ctx.agent.clone();
        self.rt()?
            .spawn(async move { module.handle(call, &agent).await })
            .await
            .unwrap_or_else(|_| Err("The work was interrupted.".to_owned()))
    }

    fn dynamic(&self) -> Option<Dynamic> {
        let module = self.module.clone();
        Some(Rc::new(move |key: &str| {
            module
                .content(key)
                .map(|(bytes, mime)| (glib::Bytes::from_owned(bytes), mime.to_owned()))
        }))
    }

    fn window_title(&self) -> Option<String> {
        Some("App store".to_owned())
    }
}
