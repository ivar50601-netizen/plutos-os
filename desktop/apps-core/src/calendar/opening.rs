//! Taking in `.ics` files. A file is shown first: what it would add, and nothing of it is
//! written, so none of its reminders can show, until the person presses Add. Undo then takes
//! back what Add added.

use super::words;
use super::{CalendarError, CalendarStore, Event, Imported};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Ten busy years of events are a few MB.
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// What one preview may hold until Add, all its files together.
pub const MAX_HELD_BYTES: u64 = 2 * MAX_FILE_BYTES;
/// How many of the events Add would add a preview lists.
pub const SHOWN: usize = 50;

/// The bytes of a calendar file: a regular file of at most [`MAX_FILE_BYTES`] with a
/// `BEGIN:VCALENDAR` in it. What is read is bounded even when the file grows meanwhile.
pub fn read_file(file: &Path) -> Result<Vec<u8>, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let lost = |_| {
        format!(
            "Calendar couldn't open {name}. Check that the file is still there, then try again."
        )
    };
    let too_big = || format!("{name} is too big for Calendar.");
    let mut bytes = Vec::new();
    // A folder, a pipe or a device: no bytes, so it isn't a calendar.
    if std::fs::metadata(file).map_err(lost)?.is_file() {
        let opened = File::open(file).map_err(lost)?;
        let about = opened.metadata().map_err(lost)?;
        if !about.is_file() {
            return Err(not_calendar(&name));
        }
        if about.len() > MAX_FILE_BYTES {
            return Err(too_big());
        }
        opened
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(lost)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(too_big());
        }
    }
    const BEGIN: &[u8] = b"BEGIN:VCALENDAR";
    let is_calendar = bytes
        .windows(BEGIN.len())
        .any(|part| part.eq_ignore_ascii_case(BEGIN));
    if is_calendar {
        Ok(bytes)
    } else {
        Err(not_calendar(&name))
    }
}

fn not_calendar(name: &str) -> String {
    format!("{name} isn't a calendar file. Choose one whose name ends in .ics.")
}

fn too_many(name: &str) -> String {
    format!(
        "{name} has more than 10,000 events, which is too many for Calendar. Nothing in it was added."
    )
}

fn name_of(file: &Path) -> String {
    file.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// What Add would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// "Add 3 events to your calendar? 1 event couldn't be read.", with what couldn't be opened.
    pub message: String,
    /// The first [`SHOWN`] of the events Add would add, in the files' order.
    pub events: Vec<Event>,
    /// How many events Add would add.
    pub adds: usize,
}

/// What Add did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// "Added 3 events. 1 event couldn't be read."
    pub message: String,
    pub added: usize,
    /// The events added, as they are in the calendar now.
    pub new: Vec<Event>,
}

/// The calendar a preview is for, and each file's name and bytes as they were shown.
type Held = (Uuid, Vec<(String, Vec<u8>)>);

/// The files shown and not added yet, and what the last Add added.
#[derive(Debug, Default)]
pub struct Opening {
    held: Option<Held>,
    imported: Option<(Uuid, Vec<Event>)>,
}

impl Opening {
    /// Reads `files` and says what adding them to `calendar` would do. Nothing is written; the
    /// bytes are held for [`add`](Self::add), so Add adds what was shown even if a file changes
    /// meanwhile. An error when no file could be read.
    pub fn preview(
        &mut self,
        store: &CalendarStore,
        calendar: Uuid,
        files: &[PathBuf],
        now: i64,
    ) -> Result<Preview, String> {
        self.held = None;
        let mut held = Vec::new();
        let mut held_bytes = 0u64;
        let mut done = Imported::default();
        let mut events = Vec::new();
        let mut uids = HashSet::new();
        let mut wrong = Vec::new();
        for file in files {
            let name = name_of(file);
            let one = read_file(file).and_then(|bytes| {
                held_bytes += bytes.len() as u64;
                if held_bytes > MAX_HELD_BYTES {
                    return Err(format!("{name} is too big for Calendar."));
                }
                let (one, new) = store
                    .preview_ics(calendar, &bytes, now)
                    .map_err(|e| match e {
                        CalendarError::TooMany => too_many(&name),
                        e => words::unsaved(e),
                    })?;
                Ok((bytes, one, new))
            });
            match one {
                Ok((bytes, one, new)) => {
                    add_up(&mut done, &one);
                    for e in new {
                        // A second file with the same event adds it once.
                        if uids.insert(e.uid.clone()) {
                            if events.len() < SHOWN {
                                events.push(e);
                            }
                        } else {
                            done.added -= 1;
                            done.already += 1;
                        }
                    }
                    held.push((name, bytes));
                }
                Err(why) => wrong.push(why),
            }
        }
        if wrong.len() == files.len() {
            return Err(wrong.join(" "));
        }
        let mut said = vec![words::to_add(&done)];
        said.extend(wrong);
        if done.added > 0 {
            self.held = Some((calendar, held));
        }
        Ok(Preview {
            message: said.join(" "),
            events,
            adds: done.added,
        })
    }

    /// Whether a preview waits for Add.
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Forgets what was shown (the preview was closed).
    pub fn forget(&mut self) {
        self.held = None;
    }

    /// Adds what the last preview showed: nothing when there is none.
    pub fn add(&mut self, store: &CalendarStore, now: i64) -> Result<Option<Added>, String> {
        let Some((calendar, held)) = self.held.take() else {
            return Ok(None);
        };
        let uids = |store: &CalendarStore| {
            store
                .calendar(calendar)
                .map(|c| c.events)
                .map_err(|e| words::unsaved(CalendarError::Io(e)))
        };
        let before: HashSet<String> = uids(store)?.into_iter().map(|e| e.uid).collect();
        let mut done = Imported::default();
        let mut wrong = Vec::new();
        for (name, bytes) in &held {
            match store.import_ics(calendar, bytes, now) {
                Ok(one) => add_up(&mut done, &one),
                Err(CalendarError::TooMany) => wrong.push(too_many(name)),
                Err(e) => wrong.push(words::unsaved(e)),
            }
        }
        if wrong.len() == held.len() {
            // Nothing was added: it can be tried again.
            self.held = Some((calendar, held));
            return Err(wrong.join(" "));
        }
        let new: Vec<Event> = uids(store)?
            .into_iter()
            .filter(|e| !before.contains(&e.uid))
            .collect();
        self.imported = Some((calendar, new.clone()));
        let mut said = vec![words::imported(&done)];
        said.extend(wrong);
        Ok(Some(Added {
            message: said.join(" "),
            added: done.added,
            new,
        }))
    }

    /// Undo, for the last Add. What was changed since stays: words that say so, or nothing.
    pub fn take_back(&mut self, store: &CalendarStore) -> Result<Option<String>, String> {
        let Some((calendar, added)) = &self.imported else {
            return Ok(None);
        };
        let left = store
            .undo_import(*calendar, added)
            .map_err(words::unsaved)?;
        self.imported = None;
        Ok(words::left(left))
    }
}

fn add_up(done: &mut Imported, one: &Imported) {
    done.added += one.added;
    done.already += one.already;
    done.different += one.different;
    done.skipped += one.skipped;
    done.no_zone += one.no_zone;
    done.no_reminder += one.no_reminder;
}
