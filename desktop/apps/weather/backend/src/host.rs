//! What only the app host has: the network, the settings and the session bus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use chrono::TimeDelta;
use gio::glib;
use gio::prelude::*;
use pikko_apps_core::private;
use pikko_fetch::Ask;
use pikko_shell_core::agent::AgentClient;
use pikko_shell_core::menubar::ClockFormat;
use pikko_shell_core::shellctl;
use plutos_app::AppCtx;
use serde_json::Value;

use crate::last::{Fault, Reply};
use crate::page::WeatherSite;
use crate::state::FILE;
use crate::{Desktop, Weather, met};

const TIMEOUT: Duration = Duration::from_secs(20);
/// In seconds.
const SPREAD: i32 = 180;
const CLOCK_FORMAT: &str = "clock-format";
const CANT_OPEN_PAGE: &str = "Weather couldn't open the web page. Try again in a moment.";
const CANT_OPEN_SETTINGS: &str = "Weather couldn't open Settings. Open it from Apps.";

pub(crate) struct Host {
    settings: Option<gio::Settings>,
    page: Rc<RefCell<Option<AppCtx>>>,
    back: Rc<Cell<bool>>,
}

pub(crate) fn weather() -> Weather<Host> {
    let xdg = std::env::var("XDG_STATE_HOME").ok();
    let file = private::state_file(xdg.as_deref(), &glib::home_dir(), FILE);
    // A test never asks the real one.
    let server = if cfg!(feature = "test-hooks") {
        let test = std::env::var("PIKKO_TEST_WEATHER_SERVER");
        test.unwrap_or_else(|_| "http://127.0.0.1:9".to_owned())
    } else {
        met::SERVER.to_owned()
    };
    let agent = AgentClient::in_runtime_dir(&glib::user_runtime_dir());
    let host = Host {
        settings: interface_settings(),
        page: Rc::default(),
        back: Rc::default(),
    };
    Weather::with(file, server, agent, host)
}

fn interface_settings() -> Option<gio::Settings> {
    const SCHEMA: &str = "org.gnome.desktop.interface";
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    schema
        .has_key(CLOCK_FORMAT)
        .then(|| gio::Settings::new(SCHEMA))
}

impl Desktop for Host {
    async fn get(&self, address: String, since: Option<String>) -> Result<Reply, Fault> {
        let since = since.map(|time| ("If-Modified-Since".to_owned(), time));
        let ask = Ask {
            url: address,
            headers: since.into_iter().collect(),
            max_bytes: met::MAX_BYTES,
            timeout: TIMEOUT,
        };
        let got = pikko_fetch::get(ask).await.map_err(|fault| match fault {
            pikko_fetch::Fault::Offline => Fault::Offline,
            pikko_fetch::Fault::TooBig => Fault::NoUse,
            _ => Fault::NoAnswer,
        })?;
        let header = |name| got.header(name).map(str::to_owned);
        Ok(Reply {
            status: got.status,
            date: header("Date"),
            expires: header("Expires"),
            changed: header("Last-Modified"),
            body: got.body,
        })
    }

    async fn off<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        // The program doesn't end before this is done.
        let _held = gio::Application::default().map(|app| app.hold());
        gio::spawn_blocking(work).await.ok()
    }

    async fn open(&self, what: WeatherSite) -> Result<(), String> {
        let site = match what {
            WeatherSite::Source => met::SITE,
            WeatherSite::Licence => met::LICENCE_SITE,
            WeatherSite::Settings => return open_settings().await,
        };
        gio::AppInfo::launch_default_for_uri_future(site, None::<&gio::AppLaunchContext>)
            .await
            .map_err(|_| CANT_OPEN_PAGE.to_owned())
    }

    /// WebKit gives its pages no network, so they can't see it come back.
    fn listen(&self, ctx: &AppCtx) {
        if self.page.replace(Some(ctx.clone())).is_some() {
            return;
        }
        let (page, back) = (self.page.clone(), self.back.clone());
        gio::NetworkMonitor::default().connect_network_changed(move |_, online| {
            back.set(online);
            if online && let Some(page) = &*page.borrow() {
                page.emit("online", Value::Null);
            }
        });
    }

    fn came_back(&self) -> bool {
        self.back.take()
    }

    fn h12(&self) -> bool {
        self.settings.as_ref().is_some_and(|settings| {
            ClockFormat::from_setting(&settings.string(CLOCK_FORMAT)) == ClockFormat::H12
        })
    }

    fn spread(&self) -> TimeDelta {
        TimeDelta::seconds(glib::random_int_range(0, SPREAD).into())
    }
}

async fn open_settings() -> Result<(), String> {
    let cant = |_| CANT_OPEN_SETTINGS.to_owned();
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(cant)?;
    let asked = bus.call_future(
        Some(shellctl::BUS_NAME),
        shellctl::PATH,
        shellctl::INTERFACE,
        "OpenSettings",
        None,
        None,
        gio::DBusCallFlags::NONE,
        5000,
    );
    asked.await.map(|_| ()).map_err(cant)
}
