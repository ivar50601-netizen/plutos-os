//! Calendar's backend: the events in `~/.local/share/pikko/calendar/`, one `.ics` file per
//! calendar. `CalendarCore` has no toolkit in it, so its tests need no display.

use std::cell::RefCell;
use std::collections::HashSet;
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
    CalendarKept, CalendarNews, CalendarRepeat, CalendarSaved, CalendarView,
};
use pikko_apps_core::calendar::edit::{
    self, Choice, Draft, Refused, Wall, alone, changed, followed, is_on, wall,
};
use pikko_apps_core::calendar::{
    CalendarError, CalendarStore, Event, Imported, Occurrence, Repeat, YEARS, here, occurrences_of,
    span_at, to_utc, words,
};
use pikko_apps_core::private;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::clock::{CLOCK_FORMAT, interface_settings, is_h12};
use crate::backend::{AppBackend, AppCtx, TokenTarget};
use crate::pick::{self, PickKind};
use crate::window::WindowHandle;

/// Ten busy years of events are a few MB.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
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
    /// What the last import added.
    imported: Option<(Uuid, Vec<Event>)>,
    /// The open form as typed so far.
    form_file: PathBuf,
}

fn unread(e: io::Error) -> String {
    format!("Calendar couldn't read your events: {e}. Close Calendar and open it again.")
}

fn unsaved(e: CalendarError) -> String {
    match e {
        CalendarError::Io(e) if e.kind() == io::ErrorKind::StorageFull => {
            "There is no room left on this computer, so nothing was saved. Delete something, then try again."
                .to_owned()
        }
        CalendarError::Io(e) => {
            format!("Calendar couldn't save that, so nothing has changed: {e}. Try again.")
        }
        e => e.to_string(),
    }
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

fn read_file(file: &Path) -> Result<Vec<u8>, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let lost = |_| {
        format!(
            "Calendar couldn't open {name}. Check that the file is still there, then try again."
        )
    };
    let about = fs::metadata(file).map_err(lost)?;
    if about.len() > MAX_FILE_BYTES {
        return Err(format!("{name} is too big for Calendar."));
    }
    let bytes = if about.is_file() {
        fs::read(file).map_err(lost)?
    } else {
        Vec::new()
    };
    const BEGIN: &[u8] = b"BEGIN:VCALENDAR";
    let is_calendar = bytes
        .windows(BEGIN.len())
        .any(|part| part.eq_ignore_ascii_case(BEGIN));
    if is_calendar {
        Ok(bytes)
    } else {
        Err(format!(
            "{name} isn't a calendar file. Choose one whose name ends in .ics."
        ))
    }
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
            imported: None,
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
            when: words::when(&wall, self.h12(), today),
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

    fn import(&mut self, files: &[PathBuf]) -> Result<CalendarImported, String> {
        let (now, zone) = (self.now)();
        let calendar = self.first()?;
        let events = || {
            self.store
                .calendar(calendar)
                .map(|c| c.events)
                .map_err(unread)
        };
        let before: HashSet<String> = events()?.into_iter().map(|e| e.uid).collect();
        let mut done = Imported::default();
        let mut wrong = Vec::new();
        for file in files {
            let one = read_file(file).and_then(|bytes| {
                let done = self.store.import_ics(calendar, &bytes, now.timestamp());
                done.map_err(|e| match e {
                    CalendarError::TooMany => format!(
                        "{} has more than 10,000 events, which is too many for Calendar. Nothing in it was added.",
                        file.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    e => unsaved(e),
                })
            });
            match one {
                Ok(one) => {
                    done.added += one.added;
                    done.already += one.already;
                    done.different += one.different;
                    done.skipped += one.skipped;
                    done.no_zone += one.no_zone;
                    done.no_reminder += one.no_reminder;
                }
                Err(why) => wrong.push(why),
            }
        }
        if wrong.len() == files.len() {
            return Err(wrong.join(" "));
        }
        let new: Vec<Event> = events()?
            .into_iter()
            .filter(|e| !before.contains(&e.uid))
            .collect();
        let day = next_day(&new, now, &zone);
        self.imported = Some((calendar, new));
        let mut said = vec![words::imported(&done)];
        said.extend(wrong);
        Ok(CalendarImported {
            message: said.join(" "),
            added: done.added.try_into().unwrap_or(u32::MAX),
            day: day.map(|day| day.to_string()),
        })
    }

    fn take_back(&mut self) -> Result<Option<String>, String> {
        let Some((calendar, added)) = &self.imported else {
            return Ok(None);
        };
        let left = self.store.undo_import(*calendar, added).map_err(unsaved)?;
        self.imported = None;
        Ok(words::left(left))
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
                Some(file) => self.run(move |core| core.import(&[file])).await,
                None => Ok(Value::Null),
            },
            AppCall::CalendarOpened if ctx.launch.is_empty() => Ok(Value::Null),
            AppCall::CalendarOpened => {
                let files = ctx.launch.iter().map(|target| match target {
                    TokenTarget::Path(file) => Ok(file.clone()),
                    _ => Err(NOT_HERE),
                });
                let files = files.collect::<Result<Vec<_>, _>>()?;
                self.run(move |core| core.import(&files)).await
            }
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
        assert_eq!(details.event, form("2026-12-23", CalendarRepeat::Never));
        assert_eq!((details.repeats.as_str(), details.once), ("", None));

        // The same moment, with the clock and the zone changed.
        f.core.h12.store(true, Ordering::Relaxed);
        *f.zone.lock().unwrap() = chrono_tz::Europe::Berlin;
        assert_eq!(f.whens(), ["11:00 AM to 11:30 AM"]);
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
    fn an_import_says_what_it_did_and_can_be_taken_back() {
        let mut f = fixture();
        let file = f.file("holidays.ics", HOLIDAYS);
        let done = f.core.import(std::slice::from_ref(&file)).unwrap();
        assert_eq!(done.message, "Added 3 events. 1 event couldn't be read.");
        assert_eq!((done.added, done.day.as_deref()), (3, Some("2026-12-24")));
        assert_eq!(f.week().len(), 2);
        f.core.take_back().unwrap();
        assert!(f.week().is_empty());

        // A second time, and with a file that is no calendar.
        f.core.import(std::slice::from_ref(&file)).unwrap();
        let notes = f.file("notes.ics", "Buy milk");
        let done = f.core.import(&[file, notes.clone()]).unwrap();
        assert_eq!(
            done.message,
            "Nothing new: those 3 events were here already. 1 event couldn't be read. \
             notes.ics isn't a calendar file. Choose one whose name ends in .ics."
        );
        assert_eq!((done.added, done.day), (0, None));
        assert!(f.core.import(&[notes]).is_err());
        assert!(f.core.import(&[f.dir.path().to_path_buf()]).is_err());
        let gone = f.core.import(&[f.dir.path().join("gone.ics")]).unwrap_err();
        assert!(
            gone.starts_with("Calendar couldn't open gone.ics."),
            "{gone}"
        );
    }

    #[test]
    fn a_repeat_that_cant_be_shown_is_never_rewritten() {
        let mut f = fixture();
        let file = f.file("holidays.ics", HOLIDAYS);
        f.core.import(&[file]).unwrap();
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
        f.core.import(&[file]).unwrap();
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
        f.core.import(&[f.file("one.ics", ONE)]).unwrap();
        let (there, away) = (f.dir.path().join("calendar"), f.dir.path().join("away"));
        fs::rename(&there, &away).unwrap();
        assert!(f.core.take_back().is_err());
        fs::rename(&away, &there).unwrap();
        f.core.take_back().unwrap();
        assert!(f.week().is_empty());
    }

    #[test]
    fn an_import_says_what_is_different_from_the_file() {
        let mut f = fixture();
        f.core.import(&[f.file("one.ics", ONE)]).unwrap();
        let moved = f.file("moved.ics", &ONE.replace("T12", "T11"));
        let said = f.core.import(&[moved]).unwrap().message;
        assert_eq!(
            said,
            "Nothing was added. 1 event is here already with other details, and wasn't changed."
        );
        let odd = ONE.replace("UID:a", "UID:b").replace(
            "DTSTART:20261224T120000Z\nDTEND:20261224T140000Z",
            "DTSTART;TZID=Mars:20261224T120000\nBEGIN:VALARM\nACTION:DISPLAY\nTRIGGER:PT5M\nEND:VALARM\n\
             BEGIN:VALARM\nACTION:NONE\nTRIGGER;VALUE=DATE-TIME:19760401T005545Z\nEND:VALARM",
        );
        let said = f.core.import(&[f.file("odd.ics", &odd)]).unwrap().message;
        assert_eq!(
            said,
            "Added 1 event. The time zone of 1 event isn't known, so it is at your own time. \
             1 event has a reminder Calendar can't show."
        );
    }

    #[test]
    fn a_file_with_too_many_events_adds_none() {
        let mut f = fixture();
        let one =
            |i: usize| format!("BEGIN:VEVENT\nUID:{i}\nDTSTART:20261224T120000Z\nEND:VEVENT\n");
        let events: String = (0..10_001).map(one).collect();
        let file = f.file(
            "many.ics",
            &format!("BEGIN:VCALENDAR\n{events}END:VCALENDAR"),
        );
        assert_eq!(
            f.core.import(&[file]).unwrap_err(),
            "many.ics has more than 10,000 events, which is too many for Calendar. Nothing in it was added."
        );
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
