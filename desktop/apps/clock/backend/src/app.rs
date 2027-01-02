//! Clock itself, as the app host runs it: it follows the desktop's 12-hour setting, looks at the
//! clock with GLib's timers, and reads the time-zone rules this system has.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use chrono::{DateTime, Local, Utc};
use gio::glib;
use gio::prelude::*;
use pikko_apps_core::clock::keeper::AlarmEdit;
use pikko_apps_core::clock::kept::Kept;
use pikko_apps_core::clock::phrases::Half;
use pikko_apps_core::clock::{Days, cities};
use pikko_apps_core::private;
use pikko_ringer::client::{self, Again, Told};
use pikko_ringer::now::{now, this_boot};
use pikko_ringer::service::{NOT_SAVED, State};
use pikko_shell_core::menubar::ClockFormat;
use plutos_app::{App, AppCtx};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    ClockCall, ClockCore, ClockFound, ClockFoundReply, ClockHalf, ClockMadeReply, ClockPress,
    ClockRinger, ClockSaidReply, ClockView, FILE, Look, Saver, alarm_asked, which,
};

/// How far the clock in `zone` is ahead of UTC at `when`, by this system's own rules.
fn ahead(zone: &str, when: DateTime<Utc>) -> Option<i32> {
    let rules = glib::TimeZone::from_identifier(Some(zone))?;
    let then = rules.find_interval(glib::TimeType::Universal, when.timestamp());
    Some(rules.offset(then))
}

/// The backend `pikko-app clock` runs.
pub struct ClockApp(Rc<Inner>);

struct Inner {
    core: RefCell<ClockCore>,
    saver: Saver,
    /// Which start of the computer this is.
    boot: Uuid,
    /// Times as "9:48 PM".
    h12: Cell<bool>,
    /// Where that is set. It is followed for as long as this is kept.
    settings: Option<gio::Settings>,
    /// The windows whose page has begun, each once.
    windows: RefCell<Vec<AppCtx>>,
    /// Asks the ringer again, while it is followed.
    again: RefCell<Option<Again>>,
    /// Somebody looks at the clock ([`Inner::look_after`]).
    looks: Cell<bool>,
}

/// Clock, as the registry makes it for `pikko-app clock` (`crate::new`).
pub(crate) fn at_home() -> ClockApp {
    let xdg = std::env::var("XDG_STATE_HOME").ok();
    let file = private::state_file(xdg.as_deref(), &glib::home_dir(), FILE);
    ClockApp::with(file, interface_settings())
}

impl ClockApp {
    fn with(file: PathBuf, settings: Option<gio::Settings>) -> ClockApp {
        let core = ClockCore::open(&file, Utc::now());
        let saver = Saver::start(file, core.kept.clone());
        let app = Rc::new(Inner {
            core: RefCell::new(core),
            saver,
            boot: this_boot(),
            h12: Cell::new(false),
            settings,
            windows: RefCell::default(),
            again: RefCell::default(),
            looks: Cell::new(false),
        });
        if let Some(settings) = &app.settings {
            let weak = Rc::downgrade(&app);
            settings.connect_changed(Some(CLOCK_FORMAT), move |settings, _| {
                if let Some(app) = weak.upgrade() {
                    app.h12.set(is_h12(settings));
                    // The ringer hears it from the desktop, and its times come with what it says.
                    app.tell();
                }
            });
            // Only a setting that was read after this is followed.
            app.h12.set(is_h12(settings));
        }
        ClockApp(app)
    }
}

const CLOCK_FORMAT: &str = "clock-format";

/// The desktop's own settings, when they are installed (a missing schema would end the program, so
/// look first).
fn interface_settings() -> Option<gio::Settings> {
    const SCHEMA: &str = "org.gnome.desktop.interface";
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    schema
        .has_key(CLOCK_FORMAT)
        .then(|| gio::Settings::new(SCHEMA))
}

fn is_h12(settings: &gio::Settings) -> bool {
    ClockFormat::from_setting(&settings.string(CLOCK_FORMAT)) == ClockFormat::H12
}

impl Inner {
    fn view(&self) -> ClockView {
        let now = now(self.boot);
        self.core.borrow().view(&now, self.h12.get(), &Local, ahead)
    }

    fn has_page(&self) -> bool {
        self.windows.borrow().iter().any(AppCtx::is_open)
    }

    /// Every window shows how things stand now.
    fn tell(&self) {
        let mut windows = self.windows.borrow_mut();
        windows.retain(AppCtx::is_open);
        if windows.is_empty() {
            return;
        }
        match serde_json::to_value(self.view()) {
            Ok(view) => windows.iter().for_each(|w| w.emit("clock", view.clone())),
            Err(e) => eprintln!("pikko-app: Clock's view can't be sent: {e}"),
        }
    }

    /// A page begins: from now on its window is told.
    fn listen(self: &Rc<Self>, window: &AppCtx) {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|w| w.win_id() != window.win_id());
        windows.push(window.clone());
        drop(windows);
        self.ask();
        if !self.looks.replace(true) {
            self.look_after(Look::at(&now(self.boot), &Local));
        }
    }

    /// Asks the ringer how things stand, which also starts one that isn't running. The first time
    /// it is followed from then on.
    fn ask(self: &Rc<Self>) {
        if let Some(again) = &*self.again.borrow() {
            again.ask();
            return;
        }
        let (tx, rx) = async_channel::unbounded();
        let boot = self.boot;
        let follower = client::follow::<State>("pikko-app", move |told| {
            tx.try_send((told, now(boot))).is_ok()
        });
        *self.again.borrow_mut() = Some(follower);
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok((told, at)) = rx.recv().await {
                let Some(app) = weak.upgrade() else { return };
                if app.core.borrow_mut().hear(told, at) {
                    app.tell();
                }
            }
            // The thread couldn't start, so nothing is heard. "Try again" starts another.
            if let Some(app) = weak.upgrade() {
                app.again.take();
                if app.core.borrow_mut().hear(Told::Gone, now(boot)) {
                    app.tell();
                }
            }
        });
    }

    /// "Try again".
    fn try_again(self: &Rc<Self>) {
        let mut core = self.core.borrow_mut();
        if core.ringer == ClockRinger::Gone {
            core.ringer = ClockRinger::Asked;
        }
        drop(core);
        self.tell();
        self.ask();
    }

    /// Looks at the clock once a second and right at each full minute, for as long as there is a
    /// page. A timer alone would be late: it stands still while the computer sleeps, and knows
    /// nothing of a clock that was set.
    fn look_after(self: &Rc<Self>, before: Look) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(before.wait(), move || {
            let Some(app) = weak.upgrade() else { return };
            if !app.has_page() {
                app.looks.set(false);
                return;
            }
            let look = Look::at(&now(app.boot), &Local);
            if look.is_news_after(&before) {
                app.tell();
                // "Next alarm in 9 hours 12 minutes" is the ringer's, and grows old as well. One
                // that left isn't started by this.
                let ringer = app.core.borrow().ringer;
                if ringer != ClockRinger::Gone {
                    app.ask();
                }
            }
            app.look_after(look);
        });
    }

    /// At the time of the press, which is answered at once. The disk may take its time, and the
    /// stopwatch runs also when it can't be kept.
    fn press(&self, press: ClockPress) -> Result<(), String> {
        let mut core = self.core.borrow_mut();
        core.press(press, &now(self.boot))?;
        let _ = self.saver.save(core.kept.clone());
        drop(core);
        self.tell();
        Ok(())
    }

    /// Answers when the change is in the file; the windows don't wait for that. A city that
    /// can't be kept isn't shown either, and that is said.
    async fn change_cities(
        &self,
        change: impl FnOnce(&mut Kept) -> Result<(), &'static str>,
    ) -> Result<(), String> {
        let written = {
            let mut core = self.core.borrow_mut();
            core.change_cities(change)?;
            self.saver.save(core.kept.clone())
        };
        self.tell();
        if written.recv().await.unwrap_or(false) {
            return Ok(());
        }
        let mut core = self.core.borrow_mut();
        core.cities_back(self.saver.on_disk());
        // What waits to be written may still have the city.
        let _ = self.saver.save(core.kept.clone());
        drop(core);
        self.tell();
        Err(NOT_SAVED.to_owned())
    }
}

fn to_value(reply: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(reply).map_err(|e| e.to_string())
}

fn made(id: u32) -> Result<Value, String> {
    to_value(&ClockMadeReply { id })
}

/// Does what a typed sentence asks for. When the ringer asks which half of the day an hour is in,
/// nothing is set, and the reply has the question with the two times to choose from.
async fn said(text: &str, half: Option<ClockHalf>) -> Result<Value, String> {
    let made = match half {
        None => client::say(text).await,
        Some(ClockHalf::Am) => client::say_in(text, Half::Am).await,
        Some(ClockHalf::Pm) => client::say_in(text, Half::Pm).await,
    };
    let reply = match made {
        Ok(id) => ClockSaidReply {
            id: Some(id),
            which: None,
        },
        Err(refused) => match which(text, &refused, Utc::now(), &Local) {
            Some(which) => ClockSaidReply {
                id: None,
                which: Some(which),
            },
            None => return Err(refused),
        },
    };
    to_value(&reply)
}

impl App for ClockApp {
    type Call = ClockCall;

    async fn handle(&self, call: ClockCall, ctx: &AppCtx) -> Result<Value, String> {
        let app = &self.0;
        // What came of a change the ringer says by itself.
        match call {
            ClockCall::ClockState => {
                app.listen(ctx);
                return to_value(&app.view());
            }
            ClockCall::ClockTryAgain => app.try_again(),
            ClockCall::ClockSay { text, half } => return said(&text, half).await,
            ClockCall::ClockSetAlarm {
                id,
                hour,
                minute,
                days,
                name,
                on,
            } => {
                let edit = AlarmEdit {
                    id,
                    hour,
                    minute,
                    days: Days(days),
                    date: None,
                    name,
                    on,
                };
                let edit = app.core.borrow().with_its_day(edit, Utc::now(), &Local);
                return made(client::set_alarm(&edit).await?);
            }
            ClockCall::ClockSwitchAlarm { id, on } => client::switch_alarm(id, on).await?,
            ClockCall::ClockDeleteAlarm { id } => client::delete_alarm(id).await?,
            ClockCall::ClockStartTimer { seconds, name } => {
                return made(client::start_timer(seconds, &name).await?);
            }
            ClockCall::ClockPauseTimer { id } => client::pause_timer(id).await?,
            ClockCall::ClockResumeTimer { id } => client::resume_timer(id).await?,
            ClockCall::ClockStopTimer { id } => client::stop_timer(id).await?,
            ClockCall::ClockPutBack { id } => client::put_back(id).await?,
            ClockCall::ClockHear => client::hear().await?,
            ClockCall::ClockStopwatch { press } => app.press(press)?,
            ClockCall::ClockFindCity { text } => {
                let found = cities::find(&text).into_iter().map(|c| ClockFound {
                    id: c.id,
                    name: c.name.to_owned(),
                    country: c.country.to_owned(),
                });
                let cities = found.collect();
                return to_value(&ClockFoundReply { cities });
            }
            ClockCall::ClockAddCity { id, at } => {
                let add = |kept: &mut Kept| kept.add_city(id, at.map(usize::from));
                app.change_cities(add).await?;
            }
            ClockCall::ClockRemoveCity { id } => {
                let remove = |kept: &mut Kept| {
                    kept.remove_city(id);
                    Ok(())
                };
                app.change_cities(remove).await?;
            }
        }
        Ok(Value::Null)
    }

    fn top_tabs(&self) -> &'static [&'static str] {
        &["Alarms", "Stopwatch", "World clock"]
    }

    /// `pikko-app clock --alarm <id>` with the window open: its page shows the alarm, ready to
    /// change.
    fn launched_again(&self, launch: Value, ctx: &AppCtx) {
        if let Some(id) = alarm_asked(&launch) {
            ctx.emit("open_alarm", json!({ "id": id }));
        }
    }

    /// The last window closes: the program ends when what is kept is in the file.
    fn flush(&self, closing_last: bool) {
        if closing_last {
            self.0.saver.hold_until_done();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::TimeZone;

    use super::*;
    use crate::tests::{LONDON, MUMBAI, NEW_YORK};

    /// A window whose page hears nothing.
    struct NoPage;

    impl plutos_app::Host for NoPage {
        fn emit(&self, _event: &str, _data: Value) {}
    }

    #[test]
    fn what_cant_be_kept() {
        let dir = tempfile::tempdir().expect("a folder");
        let state = dir.path().join("state");
        let app = ClockApp::with(state.join(FILE), None);
        let ctx = AppCtx::new(1, Rc::new(NoPage));
        let main = glib::MainContext::new();
        let call = |c: ClockCall| main.block_on(app.handle(c, &ctx));
        let add = |id| call(ClockCall::ClockAddCity { id, at: None });
        let names = || -> Vec<String> {
            let cities = app.0.view().cities.into_iter();
            cities.map(|c| c.name).collect()
        };
        assert_eq!(add(LONDON), Ok(Value::Null));
        // A file stands where the folder was. (Root may write everywhere.)
        fs::remove_dir_all(&state).expect("removed");
        fs::write(&state, b"").expect("written");
        assert_eq!(add(NEW_YORK), Err(NOT_SAVED.to_owned()));
        assert_eq!(names(), ["London"], "a city that isn't kept isn't shown");
        let remove = ClockCall::ClockRemoveCity { id: LONDON };
        assert_eq!(call(remove), Err(NOT_SAVED.to_owned()));
        assert_eq!(names(), ["London"]);
        // The stopwatch is useful all the same.
        let press = ClockPress::Start;
        assert_eq!(call(ClockCall::ClockStopwatch { press }), Ok(Value::Null));
        app.0.saver.wait();
        assert!(app.0.view().stopwatch.runs);
    }

    #[test]
    fn its_own_calls_need_no_ringer() {
        let dir = tempfile::tempdir().expect("a folder");
        let app = ClockApp::with(dir.path().join(FILE), None);
        let ctx = AppCtx::new(1, Rc::new(NoPage));
        let main = glib::MainContext::new();
        let call = |c: ClockCall| main.block_on(app.handle(c, &ctx));
        let text = "bombay".to_owned();
        let found = call(ClockCall::ClockFindCity { text }).expect("found");
        assert_eq!(found["cities"][0]["id"], MUMBAI);
        assert_eq!(found["cities"][0]["country"], "India");
        for id in [MUMBAI, LONDON] {
            let at = Some(0);
            assert_eq!(call(ClockCall::ClockAddCity { id, at }), Ok(Value::Null));
        }
        call(ClockCall::ClockRemoveCity { id: MUMBAI }).expect("removed");
        let press = ClockPress::Start;
        call(ClockCall::ClockStopwatch { press }).expect("pressed");
        app.0.saver.wait();
        let kept = ClockCore::open(&dir.path().join(FILE), Utc::now()).kept;
        assert_eq!(kept.cities(), [LONDON]);
        assert!(kept.stopwatch.runs());
    }

    /// Ubuntu has taken old names of time zones out before.
    #[test]
    fn this_system_knows_the_time_in_every_city() {
        let list = include_str!("../../../../apps-core/data/cities.tsv");
        let mut zones: Vec<&str> = list.lines().filter_map(|l| l.split('\t').nth(3)).collect();
        zones.sort_unstable();
        zones.dedup();
        assert!(zones.len() > 300, "{}", zones.len());
        let now = Utc::now();
        zones.retain(|zone| ahead(zone, now).is_none());
        assert!(zones.is_empty(), "no rules for {zones:?}");
        assert_eq!(ahead("Nowhere/At_all", now), None);
        let summer = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
        assert_eq!(ahead("Europe/London", summer), Some(3600));
        assert_eq!(ahead("Asia/Kolkata", summer), Some(5 * 3600 + 1800));
    }

    #[test]
    fn clock_answers_on_the_hosts_path_and_shows_an_alarm_asked_for_again() {
        let dir = tempfile::tempdir().expect("a folder");
        let app = ClockApp::with(dir.path().join(FILE), None);
        let h = plutos_app::testing::Harness::new(app, &["clock"]);
        assert_eq!(h.top_tabs(), ["Alarms", "Stopwatch", "World clock"]);
        let r = h.call(r#"{"id":3,"body":{"call":"clock_find_city","args":{"text":"bombay"}}}"#);
        assert_eq!(
            (&r["id"], &r["ok"]["cities"][0]["id"]),
            (&json!(3), &json!(MUMBAI)),
            "{r}"
        );
        // Another app's call, and one Clock hasn't got.
        let r = h.call(r#"{"id":4,"body":{"call":"notes_list"}}"#);
        assert_eq!(r["err"], "This app can't do that.", "{r}");
        let r = h.call(r#"{"id":5,"body":{"call":"clock_nap"}}"#);
        assert_eq!(r["err"], "I didn't understand that request.", "{r}");
        // `pikko-app clock --alarm 9` again: the page shows it; without one, nothing is said.
        h.launched_again(json!({ "alarm": 9 }));
        h.launched_again(json!({ "alarm": null }));
        assert_eq!(h.events(), [("open_alarm".to_owned(), json!({ "id": 9 }))]);
    }
}
