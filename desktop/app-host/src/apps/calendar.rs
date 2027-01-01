//! Calendar's backend: the events in `~/.local/share/pikko/calendar/`, one `.ics` file per
//! calendar. `CalendarCore` has no toolkit in it, so its tests need no display.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, io};

use async_trait::async_trait;
use chrono::{
    DateTime, Datelike, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Utc,
};
use chrono_tz::Tz;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::{
    AppCall, CalendarDetails, CalendarDraft, CalendarForm, CalendarImported, CalendarItem,
    CalendarKept, CalendarNews, CalendarPreview, CalendarPreviewItem, CalendarRepeat,
    CalendarSaved, CalendarView,
};
use pikko_apps_core::calendar::edit::{
    self, Choice, Draft, Refused, Wall, alone, changed, followed, is_on, wall,
};
use pikko_apps_core::calendar::opening::Opening;
use pikko_apps_core::calendar::{
    CalendarError, CalendarStore, Event, Occurrence, Repeat, YEARS, here, occurrences_of, span_at,
    to_utc, words,
};
use pikko_apps_core::private;
use pikko_shell_core::menubar::ClockFormat;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::backend::{AppBackend, AppCtx, TokenTarget};
use crate::pick::{self, PickKind};
use crate::window::WindowHandle;

const MAX_FORM_BYTES: u64 = 1024 * 1024;
/// How an id names a repeat: by its start in the event's own zone.
const REPEAT: &str = "%Y%m%dT%H%M%S";

const GONE: &str = "That event isn't there any more.";
const NO_DAY: &str = "That isn't a day Calendar can show.";
const NOT_HERE: &str = "Calendar can only open files on this computer. Copy it here first.";
const BROKE: &str = "Something went wrong in Calendar. Close it and open it again.";

/// The time now, and where the person is.
type Now = Box<dyn Fn() -> (DateTime<Utc>, Tz) + Send>;

pub struct CalendarCore {
    store: CalendarStore,
    now: Now,
    h12: Arc<AtomicBool>,
    /// Files shown and not added yet, and what the last Add added.
    opening: Opening,
    /// The open form as typed so far.
    form_file: PathBuf,
}

fn unread(e: io::Error) -> String {
    format!("Calendar couldn't read your events: {e}. Close Calendar and open it again.")
}

fn unsaved(e: CalendarError) -> String {
    words::unsaved(e)
}

fn day_of(text: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .filter(|day| YEARS.contains(&day.year()))
        .ok_or_else(|| NO_DAY.to_owned())
}

fn id_of(calendar: Uuid, start: NaiveDateTime, uid: &str) -> String {
    format!("{calendar}/{}/{uid}", start.format(REPEAT))
}

fn read_id(id: &str) -> Option<(Uuid, NaiveDateTime, &str)> {
    let mut parts = id.splitn(3, '/');
    let calendar = parts.next()?.parse().ok()?;
    let start = NaiveDateTime::parse_from_str(parts.next()?, REPEAT).ok()?;
    Some((calendar, start, parts.next()?))
}

const REPEATS: [(Choice, CalendarRepeat); 8] = [
    (Choice::Never, CalendarRepeat::Never),
    (Choice::Daily, CalendarRepeat::Daily),
    (Choice::Weekdays, CalendarRepeat::Weekdays),
    (Choice::Weekly, CalendarRepeat::Weekly),
    (Choice::TwoWeeks, CalendarRepeat::TwoWeeks),
    (Choice::Monthly, CalendarRepeat::Monthly),
    (Choice::Yearly, CalendarRepeat::Yearly),
    (Choice::Other, CalendarRepeat::Other),
];

/// The form of `event`, for the page.
fn form_of(event: &Event, zone: &Tz) -> CalendarDraft {
    let Draft {
        title,
        wall,
        place,
        notes,
        repeat,
        until,
        reminders,
    } = edit::draft(event, zone);
    let repeat = REPEATS.iter().find(|(c, _)| *c == repeat);
    CalendarDraft {
        title,
        all_day: wall.all_day,
        first: wall.first.to_string(),
        last: wall.last.to_string(),
        start: wall.start,
        end: wall.end,
        place,
        notes,
        repeat: repeat.map_or(CalendarRepeat::Other, |(_, r)| *r),
        until: until.map(|day| day.to_string()),
        reminders: reminders
            .iter()
            .filter_map(|m| (*m).try_into().ok())
            .collect(),
        zone: zone.name().to_owned(),
    }
}

/// What the page's form says.
fn draft_of(form: &CalendarDraft) -> Result<Draft, String> {
    let repeat = REPEATS.iter().find(|(_, r)| *r == form.repeat);
    Ok(Draft {
        title: form.title.clone(),
        wall: Wall {
            all_day: form.all_day,
            first: day_of(&form.first)?,
            last: day_of(&form.last)?,
            start: form.start,
            end: form.end,
        },
        place: form.place.clone(),
        notes: form.notes.clone(),
        repeat: repeat.map_or(Choice::Other, |(c, _)| *c),
        until: form.until.as_deref().map(day_of).transpose()?,
        reminders: form.reminders.iter().map(|m| (*m).into()).collect(),
    })
}

/// A day with one of `events` on it: the next one, else the last.
fn next_day(events: &[Event], now: DateTime<Utc>, zone: &Tz) -> Option<NaiveDate> {
    let far = now + TimeDelta::days(366);
    let next = events
        .iter()
        .filter_map(|e| {
            let on = occurrences_of(Uuid::nil(), e, now, far, zone);
            Some(wall(&on.first()?.span, zone).first)
        })
        .min();
    next.or_else(|| {
        let first = |e: &Event| wall(&span_at(e, e.when.start_local(), zone), zone).first;
        events.iter().map(first).max()
    })
}

impl CalendarCore {
    pub fn open(dir: &Path, form_file: PathBuf, now: Now) -> io::Result<CalendarCore> {
        let store = CalendarStore::open(dir)?;
        store.purge_deleted(now().0.timestamp());
        Ok(CalendarCore {
            store,
            now,
            h12: Arc::default(),
            opening: Opening::default(),
            form_file,
        })
    }

    fn h12(&self) -> bool {
        self.h12.load(Ordering::Relaxed)
    }

    /// Where new events go.
    fn first(&self) -> Result<Uuid, String> {
        let all = self.store.calendars().map_err(unread)?;
        all.first()
            .map(|c| c.id)
            .ok_or_else(|| unsaved(CalendarError::NoSuchCalendar))
    }

    fn view(&self, from: &str, days: u8) -> Result<CalendarView, String> {
        let (now, zone) = (self.now)();
        let local = now.with_timezone(&zone);
        let from = day_of(from)?;
        let until = from
            .checked_add_days(Days::new(days.into()))
            .ok_or(NO_DAY)?;
        let [from, until] = [from, until].map(|day| to_utc(&zone, day.and_time(NaiveTime::MIN)));
        let on = self.store.occurrences(from, until, &zone).map_err(unread)?;
        let today = local.date_naive();
        Ok(CalendarView {
            today: today.to_string(),
            now: (local.hour() * 60 + local.minute()) as u16,
            h12: self.h12(),
            zone: zone.name().to_owned(),
            events: on.iter().map(|o| self.item(o, &zone, today)).collect(),
        })
    }

    fn item(&self, on: &Occurrence, zone: &Tz, today: NaiveDate) -> CalendarItem {
        let wall = wall(&on.span, zone);
        let title = on.title.trim();
        CalendarItem {
            id: id_of(on.calendar, on.instance, &on.uid),
            title: if title.is_empty() { "No title" } else { title }.to_owned(),
            all_day: wall.all_day,
            first: wall.first.to_string(),
            last: wall.last.to_string(),
            start: wall.start,
            end: wall.end,
            time: if wall.all_day {
                String::new()
            } else {
                words::clock(wall.start, self.h12())
            },
            when: words::times(&wall, self.h12(), today),
        }
    }

    /// The event that `id` names, its calendar, and the start of the repeat.
    fn find(&self, id: &str) -> Result<(Uuid, Event, NaiveDateTime), String> {
        let (calendar, start, uid) = read_id(id).ok_or(GONE)?;
        let all = self.store.calendar(calendar).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => GONE.to_owned(),
            _ => unread(e),
        })?;
        let event = all.events.into_iter().find(|e| e.uid == uid).ok_or(GONE)?;
        Ok((calendar, event, start))
    }

    fn details(&self, id: &str) -> Result<CalendarDetails, String> {
        let (now, zone) = (self.now)();
        let today = now.with_timezone(&zone).date_naive();
        let (_, event, start) = self.find(id)?;
        if !is_on(&event, start, &zone) {
            return Err(GONE.to_owned());
        }
        let wall = wall(&span_at(&event, start, &zone), &zone);
        Ok(CalendarDetails {
            when: words::when(&wall, false, today),
            when_h12: words::when(&wall, true, today),
            repeats: words::repeats(&event, &zone, today),
            fixed: matches!(event.repeat, Repeat::Unsupported(_)),
            once: matches!(event.repeat, Repeat::Rule(_))
                .then(|| form_of(&alone(&event, start, 0), &zone)),
            event: form_of(&event, &zone),
        })
    }

    fn save(
        &self,
        id: Option<&str>,
        once: bool,
        form: &CalendarDraft,
    ) -> Result<CalendarSaved, String> {
        let (now, here) = (self.now)();
        let now = now.timestamp();
        // The form's times stay what they were when it was opened.
        let zone = form.zone.parse().unwrap_or(here);
        let draft = draft_of(form)?;
        let refused = |why: Refused| why.to_string();
        let (calendar, event, start) = match id {
            None => {
                let calendar = self.first()?;
                let new = edit::new_event(&draft, &zone, now).map_err(refused)?;
                self.store.add(calendar, &new).map_err(unsaved)?;
                let start = new.when.start_local();
                (calendar, new, start)
            }
            Some(id) => {
                let (calendar, event, start) = self.find(id)?;
                if once {
                    if !is_on(&event, start, &zone) {
                        return Err(GONE.to_owned());
                    }
                    let one =
                        changed(&alone(&event, start, now), &draft, &zone, now).map_err(refused)?;
                    self.store
                        .take_out(calendar, &event.uid, start, Some(&one))
                        .map_err(unsaved)?;
                    let start = one.when.start_local();
                    (calendar, one, start)
                } else {
                    let new = changed(&event, &draft, &zone, now).map_err(refused)?;
                    self.store.change(calendar, &new).map_err(unsaved)?;
                    let start = followed(&event, &new, start, &zone);
                    (calendar, new, start)
                }
            }
        };
        let kept = self
            .kept_form()
            .is_some_and(|kept| (kept.id.as_deref(), kept.once, &kept.draft) == (id, once, form));
        if kept {
            let _ = self.keep(None);
        }
        Ok(CalendarSaved {
            id: id_of(calendar, start, &event.uid),
            day: wall(&span_at(&event, start, &here), &here)
                .first
                .to_string(),
        })
    }

    fn delete(&self, id: &str, once: bool) -> Result<(), String> {
        let (calendar, event, start) = self.find(id)?;
        if once {
            self.store.take_out(calendar, &event.uid, start, None)
        } else {
            self.store.delete(calendar, &event.uid)
        }
        .map_err(unsaved)
    }

    fn put_back(&self, id: &str, once: bool) -> Result<(), String> {
        if once {
            let (calendar, mut event, start) = self.find(id)?;
            event.except.retain(|at| *at != start);
            self.store.change(calendar, &event).map_err(unsaved)
        } else {
            let (_, _, uid) = read_id(id).ok_or(GONE)?;
            self.store.restore(uid).map(|_| ()).map_err(unsaved)
        }
    }

    /// What adding `files` would do. Nothing is added until [`add`](Self::add).
    fn preview(&mut self, files: &[PathBuf]) -> Result<CalendarPreview, String> {
        let (now, zone) = (self.now)();
        let calendar = self.first()?;
        let shown = self
            .opening
            .preview(&self.store, calendar, files, now.timestamp())?;
        let today = now.with_timezone(&zone).date_naive();
        let events = shown.events.iter().map(|e| {
            let title = e.title.trim();
            let wall = wall(&span_at(e, e.when.start_local(), &zone), &zone);
            CalendarPreviewItem {
                title: if title.is_empty() { "No title" } else { title }.to_owned(),
                when: words::when(&wall, false, today),
                when_h12: words::when(&wall, true, today),
            }
        });
        let events: Vec<CalendarPreviewItem> = events.collect();
        let more = shown.adds.saturating_sub(events.len());
        Ok(CalendarPreview {
            message: shown.message,
            events,
            more: more.try_into().unwrap_or(u32::MAX),
            adds: shown.adds.try_into().unwrap_or(u32::MAX),
        })
    }

    /// Adds what the last preview showed: null when there is none.
    fn add(&mut self) -> Result<Option<CalendarImported>, String> {
        let (now, zone) = (self.now)();
        let Some(done) = self.opening.add(&self.store, now.timestamp())? else {
            return Ok(None);
        };
        let day = next_day(&done.new, now, &zone);
        Ok(Some(CalendarImported {
            message: done.message,
            added: done.added.try_into().unwrap_or(u32::MAX),
            day: day.map(|day| day.to_string()),
        }))
    }

    fn take_back(&mut self) -> Result<Option<String>, String> {
        self.opening.take_back(&self.store)
    }

    /// Keeps what is typed so far, or forgets it.
    fn keep(&self, form: Option<&CalendarForm>) -> Result<(), String> {
        let kept = match form {
            Some(form) => serde_json::to_vec(form)
                .map_err(io::Error::from)
                .and_then(|json| private::write(&self.form_file, &json)),
            None => match fs::remove_file(&self.form_file) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                done => done,
            },
        };
        kept.map_err(|e| format!("What you type can't be kept until you save it: {e}."))
    }

    fn kept_form(&self) -> Option<CalendarForm> {
        let kept = private::read(&self.form_file, MAX_FORM_BYTES).ok()??;
        serde_json::from_slice(&kept).ok()
    }

    /// The form that was open, as a new event when the one it changes went.
    fn kept(&self) -> Option<CalendarKept> {
        let CalendarForm {
            id,
            once,
            mut draft,
        } = self.kept_form()?;
        let (now, here) = (self.now)();
        let zone = draft.zone.parse().unwrap_or(here);
        let there = id.and_then(|id| {
            let (_, event, start) = self.find(&id).ok()?;
            let fixed = matches!(event.repeat, Repeat::Unsupported(_));
            (!fixed && is_on(&event, start, &zone)).then_some((id, event, start))
        });
        let Some((id, event, start)) = there else {
            if once || draft.repeat == CalendarRepeat::Other {
                draft.repeat = CalendarRepeat::Never;
                draft.until = None;
            }
            return Some(CalendarKept {
                id: None,
                once: false,
                draft,
                repeats: String::new(),
                was: None,
            });
        };
        let was = if once {
            form_of(&alone(&event, start, 0), &zone)
        } else {
            form_of(&event, &zone)
        };
        Some(CalendarKept {
            id: Some(id),
            once,
            draft,
            repeats: words::repeats(&event, &zone, now.with_timezone(&here).date_naive()),
            was: Some(was),
        })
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

/// Times are shown as "9:48 PM".
fn is_h12(settings: &gio::Settings) -> bool {
    ClockFormat::from_setting(&settings.string(CLOCK_FORMAT)) == ClockFormat::H12
}

type Window = Rc<RefCell<Option<WindowHandle>>>;

fn changed_outside(window: &Window) {
    if let Some(window) = &*window.borrow() {
        window.emit(&json!(CalendarNews::CalendarChanged).to_string());
    }
}

pub struct CalendarApp {
    /// Fair, so the calls are answered in the order they came.
    core: Arc<Mutex<CalendarCore>>,
    window: Window,
    /// Both are followed for as long as they are kept.
    _settings: Option<gio::Settings>,
    _zone: Option<gio::FileMonitor>,
}

impl CalendarApp {
    pub fn new() -> Result<CalendarApp, String> {
        let var = |name: &str| std::env::var(name).ok();
        let home = glib::home_dir();
        let dir = here::folder(var("XDG_DATA_HOME").as_deref(), &home);
        let form_file = private::state_file(
            var("XDG_STATE_HOME").as_deref(),
            &home,
            "calendar-form.json",
        );
        let now = Box::new(|| (Utc::now(), here::zone()));
        let core = CalendarCore::open(&dir, form_file, now).map_err(unread)?;
        let window = Window::default();
        let settings = interface_settings();
        if let Some(settings) = &settings {
            let (h12, window) = (core.h12.clone(), window.clone());
            settings.connect_changed(Some(CLOCK_FORMAT), move |settings, _| {
                h12.store(is_h12(settings), Ordering::Relaxed);
                changed_outside(&window);
            });
            // Only a setting that was read after this is followed.
            core.h12.store(is_h12(settings), Ordering::Relaxed);
        }
        let zone = gio::File::for_path("/etc/localtime")
            .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok();
        if let Some(zone) = &zone {
            let window = window.clone();
            zone.connect_changed(move |_, _, _, _| changed_outside(&window));
        }
        Ok(CalendarApp {
            core: Arc::new(Mutex::new(core)),
            window,
            _settings: settings,
            _zone: zone,
        })
    }

    /// Does `work` away from the window's thread, to its end even if the window closes.
    async fn run<T: Serialize + Send + 'static>(
        &self,
        work: impl FnOnce(&mut CalendarCore) -> Result<T, String> + Send + 'static,
    ) -> Result<Value, String> {
        let _stay = gio::Application::default().map(|app| app.hold());
        let mut core = self.core.clone().lock_owned().await;
        let done = gio::spawn_blocking(move || work(&mut core)).await;
        let done = done.unwrap_or_else(|_| Err(BROKE.to_owned()))?;
        serde_json::to_value(done).map_err(|e| e.to_string())
    }
}

#[async_trait(?Send)]
impl AppBackend for CalendarApp {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        match call {
            AppCall::CalendarView { from, days } => {
                self.window.replace(Some(ctx.window.clone()));
                self.run(move |core| core.view(&from, days)).await
            }
            AppCall::CalendarEvent { id } => self.run(move |core| core.details(&id)).await,
            AppCall::CalendarSave { id, once, draft } => {
                self.run(move |core| core.save(id.as_deref(), once, &draft))
                    .await
            }
            AppCall::CalendarDelete { id, once } => {
                self.run(move |core| core.delete(&id, once)).await
            }
            AppCall::CalendarPutBack { id, once } => {
                self.run(move |core| core.put_back(&id, once)).await
            }
            AppCall::CalendarImport => match pick::pick_file(PickKind::Calendar).await {
                Some(file) => self.run(move |core| core.preview(&[file])).await,
                None => Ok(Value::Null),
            },
            AppCall::CalendarOpened if ctx.launch.is_empty() => Ok(Value::Null),
            AppCall::CalendarOpened => {
                let files = ctx.launch.iter().map(|target| match target {
                    TokenTarget::Path(file) => Ok(file.clone()),
                    _ => Err(NOT_HERE),
                });
                let files = files.collect::<Result<Vec<_>, _>>()?;
                self.run(move |core| core.preview(&files)).await
            }
            AppCall::CalendarAdd => self.run(CalendarCore::add).await,
            AppCall::CalendarTakeBack => self.run(CalendarCore::take_back).await,
            AppCall::CalendarKeep { form } => {
                self.run(move |core| core.keep(form.as_deref())).await
            }
            AppCall::CalendarKept => self.run(|core| Ok(core.kept())).await,
            _ => Err("That isn't something Calendar does.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::sync::Mutex as Shared;

    const KOLKATA: Tz = chrono_tz::Asia::Kolkata;

    struct Fixture {
        dir: tempfile::TempDir,
        zone: Arc<Shared<Tz>>,
        core: CalendarCore,
    }

    /// Wednesday 23 December 2026, 14:30 in Kolkata.
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let zone = Arc::new(Shared::new(KOLKATA));
        let now = Utc.with_ymd_and_hms(2026, 12, 23, 9, 0, 0).unwrap();
        let here = zone.clone();
        let core = CalendarCore::open(
            &dir.path().join("calendar"),
            dir.path().join("form.json"),
            Box::new(move || (now, *here.lock().unwrap())),
        )
        .unwrap();
        Fixture { dir, zone, core }
    }

    fn form(first: &str, repeat: CalendarRepeat) -> CalendarDraft {
        CalendarDraft {
            title: "Dentist".into(),
            all_day: false,
            first: first.into(),
            last: first.into(),
            start: 930,
            end: 960,
            place: "Main Street".into(),
            notes: "Bring the card".into(),
            repeat,
            until: None,
            reminders: vec![10],
            zone: KOLKATA.name().into(),
        }
    }

    impl Fixture {
        fn week(&self) -> Vec<CalendarItem> {
            self.core.view("2026-12-21", 7).unwrap().events
        }

        fn whens(&self) -> Vec<String> {
            self.week().into_iter().map(|e| e.when).collect()
        }

        /// Shows `file`, then adds it.
        fn import(&mut self, file: PathBuf) {
            self.core.preview(&[file]).unwrap();
            self.core.add().unwrap().unwrap();
        }

        fn file(&self, name: &str, text: &str) -> PathBuf {
            let file = self.dir.path().join(name);
            fs::write(&file, text).unwrap();
            file
        }
    }

    #[test]
    fn a_new_event_is_shown_where_the_person_is() {
        let f = fixture();
        let new = f
            .core
            .save(None, false, &form("2026-12-23", CalendarRepeat::Never))
            .unwrap();
        assert_eq!(new.day, "2026-12-23");
        let view = f.core.view("2026-12-21", 7).unwrap();
        assert_eq!(
            (view.today.as_str(), view.now, view.h12),
            ("2026-12-23", 870, false)
        );
        let [event] = view.events.as_slice() else {
            panic!("{:?}", view.events)
        };
        assert_eq!(event.id, new.id);
        assert_eq!(
            (event.title.as_str(), event.time.as_str()),
            ("Dentist", "15:30")
        );
        assert_eq!(event.when, "15:30 to 16:00");
        let details = f.core.details(&new.id).unwrap();
        assert_eq!(details.when, "Wednesday 23 December, 15:30 to 16:00");
        assert_eq!(
            details.when_h12,
            "Wednesday 23 December, 3:30 PM to 4:00 PM"
        );
        assert_eq!(details.event, form("2026-12-23", CalendarRepeat::Never));
        assert_eq!((details.repeats.as_str(), details.once), ("", None));

        // The same moment, with the clock and the zone changed.
        f.core.h12.store(true, Ordering::Relaxed);
        *f.zone.lock().unwrap() = chrono_tz::Europe::Berlin;
        assert_eq!(f.whens(), ["11:00 AM to 11:30 AM"]);
        // The page picks one, so details that stay open follow a switch of the clock.
        let details = f.core.details(&new.id).unwrap();
        assert_eq!(details.when, "Wednesday 23 December, 11:00 to 11:30");
        assert_eq!(
            details.when_h12,
            "Wednesday 23 December, 11:00 AM to 11:30 AM"
        );
    }

    #[test]
    fn a_repeat_is_changed_or_deleted_alone_or_with_all() {
        let f = fixture();
        let mut daily = form("2026-12-21", CalendarRepeat::Daily);
        daily.until = Some("2026-12-24".into());
        f.core.save(None, false, &daily).unwrap();
        let ids: Vec<String> = f.week().into_iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 4);

        let details = f.core.details(&ids[1]).unwrap();
        assert_eq!(details.repeats, "Every day, until Thursday 24 December");
        assert_eq!(details.event, daily);
        let mut once = details.once.unwrap();
        assert_eq!(once, form("2026-12-22", CalendarRepeat::Never));
        once.start = 600;
        once.end = 630;
        let moved = f.core.save(Some(&ids[1]), true, &once).unwrap();
        let normal = "15:30 to 16:00";
        assert_eq!(f.whens(), [normal, "10:00 to 10:30", normal, normal]);
        assert_eq!(f.week()[1].id, moved.id);
        assert_eq!(f.core.details(&ids[1]).unwrap_err(), GONE);
        assert_eq!(f.core.save(Some(&ids[1]), true, &once).unwrap_err(), GONE);

        f.core.delete(&ids[2], true).unwrap();
        assert_eq!(f.week().len(), 3);
        f.core.put_back(&ids[2], true).unwrap();
        assert_eq!(f.week().len(), 4);

        daily.start = 990;
        daily.end = 1020;
        let saved = f.core.save(Some(&ids[3]), false, &daily).unwrap();
        assert_eq!(saved.day, "2026-12-24");
        let later = "16:30 to 17:00";
        assert_eq!(f.whens(), [later, "10:00 to 10:30", later, later]);
        f.core.delete(&saved.id, false).unwrap();
        assert_eq!(f.whens(), ["10:00 to 10:30"]);
        f.core.put_back(&saved.id, false).unwrap();
        assert_eq!(f.week().len(), 4);
    }

    #[test]
    fn what_cant_be_kept_is_said() {
        let f = fixture();
        let mut wrong = form("2026-12-23", CalendarRepeat::Never);
        wrong.end = 900;
        let said = f.core.save(None, false, &wrong).unwrap_err();
        assert_eq!(said, "The end is before the start.");
        wrong.first = "2026-02-30".into();
        assert_eq!(f.core.save(None, false, &wrong).unwrap_err(), NO_DAY);
        assert_eq!(f.core.view("yesterday!", 7).unwrap_err(), NO_DAY);
        for id in ["", "x", "x/y/z", "a/b"] {
            assert_eq!(f.core.details(id).unwrap_err(), GONE, "{id}");
        }
        assert!(f.week().is_empty());
        fs::remove_dir_all(f.dir.path().join("calendar")).unwrap();
        let good = form("2026-12-23", CalendarRepeat::Never);
        assert!(f.core.save(None, false, &good).is_err());
        assert!(f.core.view("2026-12-21", 7).is_err());
    }

    const HOLIDAYS: &str = "BEGIN:VCALENDAR
BEGIN:VEVENT
UID:a
SUMMARY:Office party
DTSTART:20261224T120000Z
DTEND:20261224T140000Z
END:VEVENT
BEGIN:VEVENT
UID:b
SUMMARY:Last year
DTSTART;VALUE=DATE:20251224
END:VEVENT
BEGIN:VEVENT
UID:c
SUMMARY:Every hour
DTSTART:20261222T120000Z
RRULE:FREQ=HOURLY
END:VEVENT
BEGIN:VEVENT
UID:d
SUMMARY:No start
END:VEVENT
END:VCALENDAR";

    #[test]
    fn a_file_is_shown_first_and_added_only_with_add() {
        let mut f = fixture();
        let file = f.file("holidays.ics", HOLIDAYS);
        let shown = f.core.preview(std::slice::from_ref(&file)).unwrap();
        assert_eq!(
            shown.message,
            "Add 3 events to your calendar? 1 event couldn't be read."
        );
        assert_eq!((shown.adds, shown.more, shown.events.len()), (3, 0, 3));
        assert_eq!(shown.events[0].title, "Office party");
        assert_eq!(shown.events[0].when, "Thursday 24 December, 17:30 to 19:30");
        // Nothing is there before Add.
        assert!(f.week().is_empty());
        let done = f.core.add().unwrap().unwrap();
        assert_eq!(done.message, "Added 3 events. 1 event couldn't be read.");
        assert_eq!((done.added, done.day.as_deref()), (3, Some("2026-12-24")));
        assert_eq!(f.week().len(), 2);
        // Add adds once.
        assert_eq!(f.core.add().unwrap(), None);
        f.core.take_back().unwrap();
        assert!(f.week().is_empty());
    }

    #[test]
    fn a_file_shown_has_its_times_for_either_clock() {
        // The page picks one, so a preview that stays open follows a switch of the clock.
        let mut f = fixture();
        f.core.h12.store(true, Ordering::Relaxed);
        let file = f.file("holidays.ics", HOLIDAYS);
        let shown = f.core.preview(&[file]).unwrap();
        let party = &shown.events[0];
        assert_eq!(party.when, "Thursday 24 December, 17:30 to 19:30");
        assert_eq!(party.when_h12, "Thursday 24 December, 5:30 PM to 7:30 PM");
    }

    #[test]
    fn a_repeat_that_cant_be_shown_is_never_rewritten() {
        let mut f = fixture();
        let file = f.file("holidays.ics", HOLIDAYS);
        f.import(file);
        let id = f.week().remove(0).id;
        let details = f.core.details(&id).unwrap();
        assert!(details.fixed && details.repeats.is_empty() && details.once.is_none());
        let mut form = details.event;
        form.title = "Every minute".into();
        assert!(f.core.save(Some(&id), false, &form).is_err());
        f.core.delete(&id, false).unwrap();
        f.core.put_back(&id, false).unwrap();
        let calendar = read_id(&id).unwrap().0;
        let file = f.core.store.export_ics(calendar).unwrap();
        assert!(
            file.contains("SUMMARY:Every hour\r\n") && file.contains("RRULE:FREQ=HOURLY\r\n"),
            "{file}"
        );
    }

    const ONE: &str = "BEGIN:VCALENDAR
BEGIN:VEVENT
UID:a
SUMMARY:Office party
DTSTART:20261224T120000Z
DTEND:20261224T140000Z
END:VEVENT
END:VCALENDAR";

    #[test]
    fn taking_an_import_back_leaves_what_was_changed_since() {
        let mut f = fixture();
        let file = f.file("holidays.ics", HOLIDAYS);
        f.import(file);
        let id = f.week().remove(1).id;
        let mut form = f.core.details(&id).unwrap().event;
        form.title = "Office party, bring a cake".into();
        f.core.save(Some(&id), false, &form).unwrap();
        assert_eq!(
            f.core.take_back().unwrap().unwrap(),
            "1 event that you changed since then was left."
        );
        assert_eq!(f.core.take_back().unwrap(), None);
        let left: Vec<String> = f.week().into_iter().map(|e| e.title).collect();
        assert_eq!(left, ["Office party, bring a cake"]);
    }

    #[test]
    fn taking_back_can_be_tried_again() {
        let mut f = fixture();
        f.import(f.file("one.ics", ONE));
        let (there, away) = (f.dir.path().join("calendar"), f.dir.path().join("away"));
        fs::rename(&there, &away).unwrap();
        assert!(f.core.take_back().is_err());
        fs::rename(&away, &there).unwrap();
        f.core.take_back().unwrap();
        assert!(f.week().is_empty());
    }

    #[test]
    fn a_form_is_saved_in_the_zone_it_was_read_in() {
        let f = fixture();
        let new = form("2026-12-23", CalendarRepeat::Never);
        let id = f.core.save(None, false, &new).unwrap().id;
        let mut form = f.core.details(&id).unwrap().event;
        *f.zone.lock().unwrap() = chrono_tz::Europe::Berlin;
        assert_eq!(f.whens(), ["11:00 to 11:30"]);
        form.title = "Dentist, second floor".into();
        form.start -= 30;
        let id = f.core.save(Some(&id), false, &form).unwrap().id;
        assert_eq!(f.whens(), ["10:30 to 11:30"]);
        assert_eq!(f.core.details(&id).unwrap().event.title, form.title);
    }

    #[test]
    fn what_is_typed_is_there_at_the_next_start() {
        let f = fixture();
        assert_eq!(f.core.kept(), None);
        let typed = |id: Option<&str>, once, draft: &CalendarDraft| CalendarForm {
            id: id.map(str::to_owned),
            once,
            draft: draft.clone(),
        };
        let mut new = form("2026-12-21", CalendarRepeat::Daily);
        f.core.keep(Some(&typed(None, false, &new))).unwrap();
        let kept = f.core.kept().unwrap();
        assert_eq!((kept.id, kept.was), (None, None));
        assert_eq!(kept.draft, new);
        f.core.save(None, false, &new).unwrap();
        assert_eq!(f.core.kept(), None, "it is saved");

        // A change to one of them; a save of something else leaves it.
        let id = f.week().remove(1).id;
        let once = f.core.details(&id).unwrap().once.unwrap();
        let mut changed = once.clone();
        changed.title = "Dentist, second floor".into();
        f.core
            .keep(Some(&typed(Some(&id), true, &changed)))
            .unwrap();
        *f.zone.lock().unwrap() = chrono_tz::Europe::Berlin;
        new.first = "2026-12-30".into();
        new.last = "2026-12-30".into();
        f.core.save(None, false, &new).unwrap();
        let kept = f.core.kept().unwrap();
        assert_eq!((kept.id.as_deref(), kept.once), (Some(id.as_str()), true));
        assert_eq!((&kept.draft, kept.was), (&changed, Some(once)));
        assert_eq!(kept.repeats, "Every day");

        // The event went: it can still be saved, as a new one.
        f.core.delete(&id, false).unwrap();
        let kept = f.core.kept().unwrap();
        assert_eq!((kept.id, kept.once, kept.was), (None, false, None));
        assert_eq!(kept.draft, changed);
        f.core.keep(None).unwrap();
        f.core.keep(None).unwrap();
        assert_eq!(f.core.kept(), None);
        fs::write(f.dir.path().join("form.json"), "{").unwrap();
        assert_eq!(f.core.kept(), None);
    }
}
