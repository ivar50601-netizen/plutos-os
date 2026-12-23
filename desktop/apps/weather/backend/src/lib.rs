//! Weather's backend: the forecast of the chosen cities, from [`met`]'s source.
//!
//! What needs the network or the desktop is behind [`Desktop`], so the rest is tested without them.

pub mod forecast;
#[cfg(feature = "host")]
mod host;
pub mod kept;
pub mod last;
pub mod met;
pub mod page;
pub mod state;
pub mod units;

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{Local, TimeDelta, Utc};
use pikko_apps_core::clock::cities;
use pikko_apps_core::private;
use pikko_ipc::{Request, Response};
use pikko_shell_core::agent::AgentClient;
use plutos_app::{App, AppCtx};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::kept::Kept;
use crate::last::{Fault, Reply, Trouble};
use crate::page::{WeatherCall, WeatherFoundReply, WeatherSite, WeatherView};
use crate::state::{WeatherCore, from_page, place, read_last};

const AGENT_TIMEOUT: Duration = Duration::from_secs(5);
pub const NOT_SAVED: &str = "Plutos couldn't save that. The disk may be full.";

/// What Weather asks of the desktop and the network.
pub trait Desktop: 'static {
    /// The reply of this address. `since`: only when it changed after that.
    fn get(
        &self,
        address: String,
        since: Option<String>,
    ) -> impl Future<Output = Result<Reply, Fault>>;
    /// Does this away from the window. None when it broke off.
    fn off<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = Option<T>>;
    fn open(&self, what: WeatherSite) -> impl Future<Output = Result<(), String>>;
    /// The page hears `online` when the network is back.
    fn listen(&self, ctx: &AppCtx);
    /// Whether the network came back since this was last asked.
    fn came_back(&self) -> bool;
    /// Whether times are shown with AM and PM.
    fn h12(&self) -> bool;
    /// How much later than it may each ask is made, so that computers don't all ask at once.
    fn spread(&self) -> TimeDelta;
}

pub struct Weather<D> {
    core: RefCell<WeatherCore>,
    desktop: D,
    agent: AgentClient,
    server: String,
    /// One ask at a time, and one change.
    asks: Mutex<()>,
    changes: Mutex<()>,
}

/// Weather as the app host runs it.
#[cfg(feature = "host")]
pub fn new() -> impl App {
    host::weather()
}

impl<D: Desktop> Weather<D> {
    pub fn with(file: PathBuf, server: String, agent: AgentClient, desktop: D) -> Weather<D> {
        Weather {
            core: RefCell::new(WeatherCore::open(file, Utc::now())),
            desktop,
            agent,
            server,
            asks: Mutex::default(),
            changes: Mutex::default(),
        }
    }

    fn view(&self) -> WeatherView {
        let h12 = self.desktop.h12();
        self.core.borrow().view(Utc::now(), h12, &Local)
    }

    async fn refresh(&self, again: bool) {
        let _one = self.asks.lock().await;
        if self.desktop.came_back() {
            self.core.borrow_mut().back();
        }
        let due = self.core.borrow_mut().due(Utc::now(), again);
        let Some(id) = due else { return };
        let agent = self.agent.clone();
        let stop = match self
            .desktop
            .off(move || device_only(&agent))
            .await
            .flatten()
        {
            Some(false) => None,
            Some(true) => Some(Trouble::DeviceOnly),
            None => Some(Trouble::CantTell),
        };
        if let Some(why) = stop {
            self.core.borrow_mut().trouble = Some((id, why));
            return;
        }
        let ask = self.core.borrow().ask(id, &self.server);
        let Some((address, since)) = ask else { return };
        let got = self.desktop.get(address, since).await;
        let spread = self.desktop.spread();
        if self.core.borrow_mut().hear(id, got, Utc::now(), spread) {
            self.save_last(id).await;
            let file = self.core.borrow().rest_file();
            let _ = self.desktop.off(move || fs::remove_file(file)).await;
            return;
        }
        let rest = self.core.borrow().rest_to_save();
        if let Some((file, json)) = rest {
            self.save(file, json).await;
        }
    }

    async fn save(&self, file: PathBuf, json: Vec<u8>) -> bool {
        let written = self.desktop.off(move || private::write(&file, &json)).await;
        let saved = matches!(written, Some(Ok(())));
        if !saved {
            eprintln!("pikko-app: Weather can't save: {written:?}");
        }
        saved
    }

    async fn save_last(&self, id: u32) {
        // A place that is being removed doesn't get its file back.
        let _one = self.changes.lock().await;
        let last = self.core.borrow().to_save(id);
        if let Some((file, json)) = last
            && !self.save(file, json).await
        {
            self.core.borrow_mut().trouble = Some((id, Trouble::NotSaved));
        }
    }

    /// `must`: what can't be saved isn't done.
    async fn change(
        &self,
        must: bool,
        change: impl FnOnce(&mut Kept) -> Result<(), &'static str>,
    ) -> Result<(), String> {
        let _one = self.changes.lock().await;
        let (file, mut kept) = {
            let core = self.core.borrow();
            (core.file.clone(), core.kept.clone())
        };
        change(&mut kept)?;
        let json = serde_json::to_vec(&kept).map_err(|e| e.to_string())?;
        if !self.save(file, json).await && must {
            return Err(NOT_SAVED.to_owned());
        }
        let unread = self.core.borrow().unread(&kept);
        let read = self.desktop.off(move || unread.and_then(read_last)).await;
        self.core.borrow_mut().take(kept, read.flatten());
        Ok(())
    }

    async fn add(&self, id: u32, at: Option<u8>) -> Result<(), String> {
        self.change(true, |kept| kept.add(id, at.map(usize::from)))
            .await?;
        // After Undo it has one.
        self.save_last(id).await;
        Ok(())
    }

    async fn remove(&self, id: u32) -> Result<(), String> {
        let remove = |kept: &mut Kept| {
            kept.remove(id);
            Ok(())
        };
        self.change(true, remove).await?;
        let file = self.core.borrow().last_file(id);
        let _ = self.desktop.off(move || fs::remove_file(file)).await;
        Ok(())
    }
}

/// Whether "This device only" is on. None when the assistant's service doesn't say.
fn device_only(agent: &AgentClient) -> Option<bool> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let asked = runtime.ok()?.block_on(async {
        let status = agent.call(Request::Status);
        tokio::time::timeout(AGENT_TIMEOUT, status).await.ok()?.ok()
    });
    match asked {
        Some(Response::Status(status)) => Some(status.device_only),
        _ => None,
    }
}

fn to_value(reply: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(reply).map_err(|e| e.to_string())
}

impl<D: Desktop> App for Weather<D> {
    type Call = WeatherCall;

    async fn handle(&self, call: WeatherCall, ctx: &AppCtx) -> Result<Value, String> {
        match call {
            WeatherCall::WeatherView => self.desktop.listen(ctx),
            WeatherCall::WeatherRefresh { again } => self.refresh(again).await,
            WeatherCall::WeatherAdd { id, at } => self.add(id, at).await?,
            WeatherCall::WeatherRemove { id } => self.remove(id).await?,
            // A full disk is no reason not to show it.
            WeatherCall::WeatherShow { id } => self.change(false, |kept| kept.show(id)).await?,
            WeatherCall::WeatherSetUnits { units } => {
                let set = |kept: &mut Kept| {
                    kept.set_units(from_page(units));
                    Ok(())
                };
                self.change(true, set).await?;
            }
            WeatherCall::WeatherFind { text } => {
                let places = cities::find(&text).iter().map(place).collect();
                return to_value(&WeatherFoundReply { places });
            }
            WeatherCall::WeatherOpen { what } => {
                return self.desktop.open(what).await.map(|()| Value::Null);
            }
        }
        to_value(&self.view())
    }
}
