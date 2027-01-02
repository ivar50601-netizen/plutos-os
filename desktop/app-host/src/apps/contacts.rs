//! Contacts' host: one file per person in `~/.local/share/pikko/contacts`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Permissions};
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use gtk4::prelude::ApplicationExtManual;
use gtk4::{gio, glib};
use pikko_app_bridge::{
    AppCall, ContactAddress, ContactBirthday, ContactEntry, ContactForm, ContactKind, ContactRow,
    ContactView, ContactsDone, ContactsEvent, ContactsFound, ContactsPreview, ContactsSame,
    ContactsView,
};
use pikko_apps_core::contacts::{
    Address, Contact, ContactsError, ContactsStore, Day, Duplicates, Extra, Imported, Kind,
    Labeled, SameBecause, duplicates, kind_of, search,
};
use pikko_apps_core::editor::{self, SaveError};
use pikko_apps_core::{private, vcard};
use pikko_shell_core::menubar::plain_text;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::backend::{AppBackend, AppCtx, TokenTarget};
use crate::pick::{self, PickKind};
use crate::window::WindowHandle;

const MAX_VCF: u64 = vcard::MAX_FILE_BYTES;
/// What one preview may read, all its files together.
const MAX_HELD: u64 = 2 * MAX_VCF;
/// How many people a preview lists.
const SHOWN: usize = 50;
const MAX_DRAFT: u64 = 1_000_000;
/// How many changes can be taken back.
const MAX_ACTS: usize = 10;
const MAX_NAME: usize = 120;
const MAX_LABEL: usize = 40;

const GONE: &str = "That person isn't there any more.";
const NAMELESS: &str = "No name";
const NO_NAME_YET: &str = "Add a name, a phone number or an email address first.";
const NOBODY: &str =
    "There are no people in that file. Choose a .vcf file: phones and mail programs can make one.";
const NOT_HERE: &str = "That file isn't on this computer. Copy it here first, then open it.";
const TOO_LATE: &str = "That can't be undone any more.";
const BROKE: &str = "Something went wrong in Contacts. Close it and open it again.";

/// `what` happened, and what to do about it.
fn failed(what: &str, e: &io::Error) -> String {
    eprintln!("pikko-app: contacts: {e}");
    let next = match e.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            "There isn't enough room on the disk. Make some, then try again."
        }
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            "You don't have permission to change that folder."
        }
        _ => "Try again.",
    };
    format!("{what} {next}")
}

fn not_saved(e: ContactsError) -> String {
    match e {
        ContactsError::TooBig => e.to_string(),
        ContactsError::Io(e) => failed("That wasn't saved.", &e),
    }
}

fn name_of(c: &Contact) -> String {
    let name = plain_text(&c.display_name(), MAX_NAME);
    if name.is_empty() {
        NAMELESS.to_owned()
    } else {
        name
    }
}

fn row(c: &Contact) -> ContactRow {
    let name = name_of(c);
    let reached = c.phones.iter().chain(&c.emails).map(|l| &l.value);
    let line = reached
        .chain(&c.org)
        .map(|s| plain_text(s, MAX_NAME))
        .find(|s| !s.is_empty() && *s != name);
    ContactRow {
        id: c.id,
        name,
        line: line.unwrap_or_default(),
    }
}

fn view(c: &Contact) -> ContactView {
    ContactView {
        id: c.id,
        name: name_of(c),
        person: form_of(c),
    }
}

/// `row` with everything that tells two people with one name apart.
fn full_row(c: &Contact) -> ContactRow {
    let reached = c.phones.iter().chain(&c.emails).map(|l| &l.value);
    let all: Vec<String> = c
        .org
        .iter()
        .chain(reached)
        .map(|s| plain_text(s, MAX_NAME))
        .filter(|s| !s.is_empty())
        .collect();
    ContactRow {
        line: all.join(" · "),
        ..row(c)
    }
}

fn found_row(c: &Contact, known: bool) -> ContactsFound {
    let reached = c.phones.iter().chain(&c.emails).map(|l| &l.value);
    let name = name_of(c);
    let all: Vec<String> = reached
        .map(|s| plain_text(s, MAX_NAME))
        .filter(|s| !s.is_empty() && *s != name)
        .collect();
    ContactsFound {
        name,
        line: all.join(" · "),
        known,
    }
}

fn because(why: &[SameBecause]) -> String {
    let words: Vec<&str> = why
        .iter()
        .map(|w| match w {
            SameBecause::Email => "email address",
            SameBecause::Phone => "phone number",
            SameBecause::Name => "name",
        })
        .collect();
    match &words[..] {
        [first @ .., last] if !first.is_empty() => {
            format!("The same {} and {last}", first.join(", "))
        }
        _ => format!("The same {}", words.join("")),
    }
}

fn joined<'a>(parts: impl IntoIterator<Item = &'a String>, with: &str) -> String {
    let parts: Vec<&str> = parts
        .into_iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    parts.join(with)
}

fn kind(kinds: &[String], group: Option<&str>, extras: &[Extra]) -> (ContactKind, String) {
    let kind = match kind_of(kinds, group, extras) {
        Kind::Mobile => ContactKind::Mobile,
        Kind::Home => ContactKind::Home,
        Kind::Work => ContactKind::Work,
        Kind::Other => ContactKind::Other,
        Kind::Own(label) => return (ContactKind::Own, plain_text(&label, MAX_LABEL)),
    };
    (kind, String::new())
}

fn entry_forms(all: &[Labeled], extras: &[Extra]) -> Vec<ContactEntry> {
    let form = |(at, l): (usize, &Labeled)| {
        let (kind, label) = kind(&l.kinds, l.group.as_deref(), extras);
        ContactEntry {
            at: Some(at as u32),
            kind,
            label,
            value: l.value.trim().to_owned(),
        }
    };
    all.iter().enumerate().map(form).collect()
}

fn address_forms(all: &[Address], extras: &[Extra]) -> Vec<ContactAddress> {
    let form = |(at, a): (usize, &Address)| {
        let (kind, label) = kind(&a.kinds, a.group.as_deref(), extras);
        ContactAddress {
            at: Some(at as u32),
            kind,
            label,
            street: joined([&a.po_box, &a.extended, &a.street], "\n"),
            city: a.locality.trim().to_owned(),
            region: a.region.trim().to_owned(),
            postcode: a.postal_code.trim().to_owned(),
            country: a.country.trim().to_owned(),
        }
    };
    all.iter().enumerate().map(form).collect()
}

fn birthday_form(birthday: &str) -> ContactBirthday {
    let Some(day) = Day::read(birthday) else {
        return ContactBirthday::default();
    };
    ContactBirthday {
        day: day.day as u8,
        month: day.month as u8,
        year: day.year.map(|y| format!("{y:04}")).unwrap_or_default(),
    }
}

/// A company's own card, called by the company.
fn is_company(c: &Contact) -> bool {
    c.name.is_empty() && c.org.iter().any(|o| o.trim() == c.display.trim())
}

fn form_of(c: &Contact) -> ContactForm {
    let shown = c.display.trim();
    let (first, shown) = if !c.name.is_empty() {
        let first = joined([&c.name.prefix, &c.name.given, &c.name.additional], " ");
        let same = shown == c.name.joined();
        (first, if same { "" } else { shown })
    } else if is_company(c) {
        (String::new(), "")
    } else {
        // The file said only what to call them.
        (shown.to_owned(), "")
    };
    ContactForm {
        id: Some(c.id),
        first,
        last: joined([&c.name.family, &c.name.suffix], " "),
        shown: shown.to_owned(),
        company: joined(&c.org, ", "),
        title: c.title.trim().to_owned(),
        phones: entry_forms(&c.phones, &c.extras),
        emails: entry_forms(&c.emails, &c.extras),
        links: entry_forms(&c.urls, &c.extras),
        addresses: address_forms(&c.addresses, &c.extras),
        birthday: birthday_form(&c.birthday),
        note: Some(c.note.clone()),
    }
}

/// Gives a value the kind chosen for it, unless that is the one it was `shown` with.
fn set_kind(
    chosen: ContactKind,
    shown: Option<ContactKind>,
    kinds: &mut Vec<String>,
    group: &mut Option<String>,
) {
    if shown == Some(chosen) {
        return;
    }
    kinds.retain(|k| k == "pref");
    *group = None;
    match chosen {
        ContactKind::Mobile => kinds.push("cell".to_owned()),
        ContactKind::Home => kinds.push("home".to_owned()),
        ContactKind::Work => kinds.push("work".to_owned()),
        ContactKind::Other | ContactKind::Own => {}
    }
}

fn entries(typed: &[ContactEntry], was: &[Labeled], shown: &[ContactEntry]) -> Vec<Labeled> {
    let mut out = Vec::new();
    for e in typed.iter().filter(|e| !e.value.trim().is_empty()) {
        let at = e.at.map(|at| at as usize);
        let mut l = at.and_then(|at| was.get(at)).cloned().unwrap_or_default();
        let seen = at.and_then(|at| shown.get(at));
        if seen.is_none_or(|s| s.value != e.value.trim()) {
            l.value = e.value.trim().to_owned();
        }
        set_kind(e.kind, seen.map(|s| s.kind), &mut l.kinds, &mut l.group);
        out.push(l);
    }
    out
}

fn addresses(typed: &[ContactAddress], was: &[Address], shown: &[ContactAddress]) -> Vec<Address> {
    let mut out = Vec::new();
    for t in typed {
        let at = t.at.map(|at| at as usize);
        let mut a = at.and_then(|at| was.get(at)).cloned().unwrap_or_default();
        let seen = at.and_then(|at| shown.get(at));
        let street = t.street.trim();
        if seen.is_none_or(|s| s.street != street) {
            a.po_box.clear();
            a.extended.clear();
            a.street = street.to_owned();
        }
        for (have, new) in [
            (&mut a.locality, t.city.trim()),
            (&mut a.region, t.region.trim()),
            (&mut a.postal_code, t.postcode.trim()),
            (&mut a.country, t.country.trim()),
        ] {
            if have.trim() != new {
                *have = new.to_owned();
            }
        }
        set_kind(t.kind, seen.map(|s| s.kind), &mut a.kinds, &mut a.group);
        if !a.is_empty() {
            out.push(a);
        }
    }
    out
}

fn birthday(typed: &ContactBirthday) -> Result<String, String> {
    let year = typed.year.trim();
    if (typed.day, typed.month, year) == (0, 0, "") {
        return Ok(String::new());
    }
    if typed.day == 0 || typed.month == 0 {
        return Err("Choose the day and the month of the birthday, or leave it all empty.".into());
    }
    let digits = year.bytes().all(|b| b.is_ascii_digit()) && !year.starts_with('0');
    let year = match year.len() {
        0 => None,
        4 if digits => year.parse().ok(),
        _ => return Err("Write the birthday's year with four digits, like 1990.".into()),
    };
    Day::new(typed.day.into(), typed.month.into(), year)
        .map(|d| d.written())
        .ok_or_else(|| "There is no such day. Check the birthday.".into())
}

/// `was` with what is different in `form`. What the page doesn't show stays as it is.
fn written(form: &ContactForm, was: Option<&Contact>, now: i64) -> Result<Contact, String> {
    let shown = was.map(form_of).unwrap_or_default();
    let mut c = was.cloned().unwrap_or_else(|| Contact::new(now));
    let (first, last, called) = (form.first.trim(), form.last.trim(), form.shown.trim());
    if first != shown.first || last != shown.last {
        if first != shown.first || c.name.is_empty() {
            c.name.given = first.to_owned();
            c.name.prefix.clear();
            c.name.additional.clear();
        }
        if last != shown.last {
            c.name.family = last.to_owned();
            c.name.suffix.clear();
        }
        if called.is_empty() {
            c.display.clear();
        }
    }
    if called != shown.shown {
        c.display = called.to_owned();
    }
    let company = form.company.trim();
    if company != shown.company {
        if is_company(&c) {
            c.display.clear();
        }
        c.org = vec![company.to_owned()];
        c.org.retain(|o| !o.is_empty());
    }
    if form.title.trim() != shown.title {
        c.title = form.title.trim().to_owned();
    }
    c.phones = entries(&form.phones, &c.phones, &shown.phones);
    c.emails = entries(&form.emails, &c.emails, &shown.emails);
    c.urls = entries(&form.links, &c.urls, &shown.links);
    c.addresses = addresses(&form.addresses, &c.addresses, &shown.addresses);
    c.drop_loose_labels();
    if form.birthday != shown.birthday {
        c.birthday = birthday(&form.birthday)?;
    }
    if let Some(note) = &form.note
        && note.trim() != c.note.trim()
    {
        c.note = note.trim().to_owned();
    }
    if c.display_name().is_empty() {
        return Err(NO_NAME_YET.to_owned());
    }
    Ok(c)
}

fn count(n: usize, one: &str, more: &str) -> String {
    match n {
        0 => format!("Nobody {one}."),
        1 => format!("1 person {one}."),
        n => format!("{n} people {more}."),
    }
}

fn import_words(done: &Imported) -> String {
    let mut said = vec![count(done.added.len(), "was added", "were added")];
    if done.already > 0 {
        said.push(count(done.already, "was here already", "were here already"));
    }
    if done.skipped > 0 {
        said.push(count(done.skipped, "couldn't be read", "couldn't be read"));
    }
    if let Some(e) = done.stopped {
        said.push(failed("The others weren't saved.", &e.into()));
    }
    said.join(" ")
}

fn file_name(file: &Path) -> String {
    plain_text(&file.file_name().unwrap_or_default().to_string_lossy(), 80)
}

fn read_vcf(file: &Path) -> Result<Vec<u8>, String> {
    let name = file_name(file);
    let wrong = |e: &io::Error| match e.kind() {
        ErrorKind::NotFound => format!("{name} isn't there any more."),
        ErrorKind::PermissionDenied => format!("You don't have permission to open {name}."),
        _ => failed(&format!("{name} couldn't be read."), e),
    };
    let meta = fs::metadata(file).map_err(|e| wrong(&e))?;
    if !meta.is_file() {
        return Err(format!("{name} isn't a file with people in it."));
    }
    let mut bytes = Vec::new();
    File::open(file)
        .and_then(|f| f.take(MAX_VCF + 1).read_to_end(&mut bytes))
        .map_err(|e| wrong(&e))?;
    if bytes.len() as u64 > MAX_VCF {
        let mb = MAX_VCF / 1_000_000;
        return Err(format!("{name} is too big for Contacts (over {mb} MB)."));
    }
    Ok(bytes)
}

/// A name that any disk takes, for the file one person is exported to.
fn vcf_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if "/\\:*?\"<>|".contains(c) { ' ' } else { c })
        .collect();
    let clean = plain_text(&clean, 60);
    let clean = clean.trim_matches(['.', ' ']);
    format!("{}.vcf", if clean.is_empty() { "Contact" } else { clean })
}

/// A change that can be taken back.
enum Act {
    Added(Vec<Uuid>),
    Changed(Box<Contact>),
    Deleted(Uuid),
    Merged(Uuid),
}

/// Who was shown and not added yet.
struct Held {
    id: Uuid,
    people: Vec<Contact>,
    already: usize,
    skipped: usize,
}

/// Everyone, without their photos and notes.
struct Known {
    people: Vec<Contact>,
    same: Vec<Duplicates>,
}

pub struct ContactsCore {
    store: ContactsStore,
    draft_file: PathBuf,
    draft: Option<ContactForm>,
    clock: Box<dyn Fn() -> i64 + Send>,
    /// Read again after every change.
    known: Option<Known>,
    acts: Vec<Act>,
    held: Option<Held>,
}

impl ContactsCore {
    pub fn open(
        folder: &Path,
        draft_file: PathBuf,
        clock: Box<dyn Fn() -> i64 + Send>,
    ) -> io::Result<ContactsCore> {
        let store = ContactsStore::open(folder)?;
        let _ = fs::set_permissions(folder, Permissions::from_mode(0o700));
        store.purge_deleted(clock());
        let draft = private::read(&draft_file, MAX_DRAFT).unwrap_or_default();
        Ok(ContactsCore {
            store,
            draft: draft.and_then(|b| serde_json::from_slice(&b).ok()),
            draft_file,
            clock,
            known: None,
            acts: Vec::new(),
            held: None,
        })
    }

    fn known(&mut self) -> Result<&Known, String> {
        let known = match self.known.take() {
            Some(known) => known,
            None => {
                let mut people = self
                    .store
                    .list()
                    .map_err(|e| failed("Your contacts couldn't be read.", &e))?;
                for c in &mut people {
                    c.note = String::new();
                    c.extras = Vec::new();
                    c.urls = Vec::new();
                    c.addresses = Vec::new();
                }
                Known {
                    same: duplicates(&people),
                    people,
                }
            }
        };
        Ok(self.known.insert(known))
    }

    fn read(&self, id: Uuid) -> Result<Contact, String> {
        self.store.get(id).map_err(|e| match e.kind() {
            ErrorKind::NotFound => GONE.to_owned(),
            _ => failed("That person couldn't be read.", &e),
        })
    }

    fn did(&mut self, act: Act, message: String, show: Option<Uuid>) -> ContactsDone {
        self.known = None;
        if self.acts.len() == MAX_ACTS {
            self.acts.remove(0);
        }
        self.acts.push(act);
        ContactsDone {
            message,
            undo: true,
            show,
        }
    }

    pub fn list(&mut self, query: &str) -> Result<ContactsView, String> {
        let draft = self.draft_shown();
        let known = self.known()?;
        Ok(ContactsView {
            people: search(&known.people, query).into_iter().map(row).collect(),
            total: known.people.len() as u32,
            same: known.same.len() as u32,
            draft,
        })
    }

    pub fn get(&self, id: Uuid) -> Result<ContactView, String> {
        Ok(view(&self.read(id)?))
    }

    pub fn save(&mut self, form: &ContactForm) -> Result<ContactsDone, String> {
        // Somebody who went meanwhile is added again: what was typed isn't lost.
        let was = match form.id.map(|id| self.store.get(id)) {
            Some(Err(e)) if e.kind() != ErrorKind::NotFound => {
                return Err(failed("That wasn't saved.", &e));
            }
            Some(Ok(c)) => Some(c),
            _ => None,
        };
        let now = (self.clock)();
        let mut c = written(form, was.as_ref(), now)?;
        let (id, name) = (c.id, name_of(&c));
        let done = match was {
            Some(was) if was == c => ContactsDone {
                message: format!("{name} was saved."),
                undo: false,
                show: Some(id),
            },
            Some(was) => {
                c.updated = now.max(c.updated);
                self.store.save(&c).map_err(not_saved)?;
                let message = format!("{name} was saved.");
                self.did(Act::Changed(Box::new(was)), message, Some(id))
            }
            None => {
                self.store.save(&c).map_err(not_saved)?;
                let message = format!("{name} was added.");
                self.did(Act::Added(vec![id]), message, Some(id))
            }
        };
        let _ = self.keep_draft(None);
        Ok(done)
    }

    /// Keeps what is typed so far, or forgets it.
    pub fn keep_draft(&mut self, form: Option<ContactForm>) -> Result<(), String> {
        let kept = match &form {
            Some(form) => serde_json::to_vec(form)
                .map_err(io::Error::from)
                .and_then(|json| private::write(&self.draft_file, &json)),
            None => match fs::remove_file(&self.draft_file) {
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                done => done,
            },
        };
        self.draft = form;
        kept.map_err(|e| failed("What you type can't be kept until you save it.", &e))
    }

    /// The draft with the note it left out, or as somebody new when the person went.
    fn draft_shown(&self) -> Option<ContactForm> {
        let mut draft = self.draft.clone()?;
        let Some(id) = draft.id else {
            return Some(draft);
        };
        if let Ok(c) = self.store.get(id) {
            draft.note.get_or_insert(c.note);
            return Some(draft);
        }
        draft.id = None;
        let entries = [&mut draft.phones, &mut draft.emails, &mut draft.links];
        entries.into_iter().flatten().for_each(|e| e.at = None);
        draft.addresses.iter_mut().for_each(|a| a.at = None);
        Some(draft)
    }

    pub fn delete(&mut self, id: Uuid) -> Result<ContactsDone, String> {
        let name = name_of(&self.read(id)?);
        self.store
            .delete(id)
            .map_err(|e| failed(&format!("{name} wasn't deleted."), &e))?;
        Ok(self.did(Act::Deleted(id), format!("{name} was deleted."), None))
    }

    pub fn duplicates(&mut self) -> Result<Vec<ContactsSame>, String> {
        let known = self.known()?;
        let by_id: HashMap<Uuid, &Contact> = known.people.iter().map(|c| (c.id, c)).collect();
        let same = |g: &Duplicates| ContactsSame {
            because: because(&g.because),
            people: g.ids.iter().map(|id| full_row(by_id[id])).collect(),
        };
        Ok(known.same.iter().map(same).collect())
    }

    pub fn merge(&mut self, ids: &[Uuid]) -> Result<ContactsDone, String> {
        let now = (self.clock)();
        let one = self.store.merge(ids, now).map_err(|e| match e {
            ContactsError::Io(e) if e.kind() == ErrorKind::InvalidInput => {
                "Choose two people or more to merge.".to_owned()
            }
            ContactsError::Io(e) if e.kind() == ErrorKind::NotFound => GONE.to_owned(),
            ContactsError::Io(e) => failed("They weren't merged.", &e),
            e => e.to_string(),
        });
        self.known = None;
        let one = one?;
        let message = format!("Merged into {}.", name_of(&one));
        Ok(self.did(Act::Merged(one.id), message, Some(one.id)))
    }

    pub fn undo(&mut self) -> Result<ContactsDone, String> {
        let act = self.acts.pop().ok_or("There is nothing to undo.")?;
        self.known = None;
        let done = match &act {
            Act::Added(ids) => self.store.delete_all(ids).map(|()| None),
            Act::Changed(was) => match self.store.save(was) {
                Ok(()) => Ok(Some(was.id)),
                Err(ContactsError::Io(e)) => Err(e),
                Err(e) => Err(io::Error::other(e)),
            },
            Act::Deleted(id) => self.store.restore(*id).map(|()| Some(*id)),
            Act::Merged(id) => self.store.unmerge(*id).map(|all| all.first().copied()),
        };
        match done {
            Ok(show) => Ok(ContactsDone {
                message: "Undone.".to_owned(),
                undo: false,
                show,
            }),
            Err(e) if [ErrorKind::NotFound, ErrorKind::AlreadyExists].contains(&e.kind()) => {
                Err(TOO_LATE.to_owned())
            }
            Err(e) => {
                self.acts.push(act);
                Err(failed("That wasn't undone.", &e))
            }
        }
    }

    /// Reads `files` and shows who Add would add. Nobody is added; who was found is held for
    /// [`add`](Self::add), so it adds who was shown even if a file changes meanwhile.
    pub fn preview(&mut self, files: &[PathBuf]) -> Result<ContactsPreview, String> {
        let now = (self.clock)();
        let unread = |e| failed("Your contacts couldn't be read.", &e);
        let mut found = self.store.find_new().map_err(unread)?;
        let mut room = MAX_HELD;
        let mut read = Vec::new();
        let mut wrong = Vec::new();
        for file in files {
            match read_vcf(file) {
                Ok(bytes) if bytes.len() as u64 > room => wrong.push(format!(
                    "{} is too big to open with the others. Open it on its own.",
                    file_name(file)
                )),
                Ok(bytes) => {
                    room -= bytes.len() as u64;
                    found.read(&bytes, now);
                    read.push(file_name(file));
                }
                Err(e) => wrong.push(e),
            }
        }
        if read.is_empty() {
            return Err(wrong.join(" "));
        }
        let from = match &read[..] {
            [name] => name.clone(),
            _ => format!("{} files", read.len()),
        };
        let (already, skipped, adds) = (found.already, found.skipped, found.people.len());
        let mut said = Vec::new();
        if adds == 0 {
            if already == 0 && skipped == 0 {
                wrong.insert(0, NOBODY.to_owned());
                return Err(wrong.join(" "));
            }
            let none = if already > 0 { "new" } else { "to add" };
            said.push(format!("Nobody {none} in {from}."));
        }
        if already > 0 {
            said.push(count(already, "is here already", "are here already"));
        }
        if skipped > 0 {
            said.push(count(skipped, "couldn't be read", "couldn't be read"));
        }
        said.append(&mut wrong);
        let message = said.join(" ");
        if adds == 0 && already == 0 {
            return Err(message);
        }

        let here = &self.known()?.people;
        let here: HashSet<String> = here.iter().filter_map(Contact::name_key).collect();
        let known = |c: &Contact| c.name_key().is_some_and(|name| here.contains(&name));
        let (mut people, others): (Vec<Contact>, Vec<Contact>) =
            found.people.into_iter().partition(known);
        let warned = people.len();
        people.extend(others);
        let listed = people.iter().take(SHOWN).enumerate();
        let shown = ContactsPreview {
            id: Uuid::new_v4(),
            from,
            message,
            adds: adds as u32,
            people: listed.map(|(at, c)| found_row(c, at < warned)).collect(),
            more: adds.saturating_sub(SHOWN) as u32,
            one: match &people[..] {
                [one] => Some(Box::new(view(one))),
                _ => None,
            },
        };
        // With nobody to add, what is on the page already can still be added.
        if adds > 0 {
            self.held = Some(Held {
                id: shown.id,
                people,
                already,
                skipped,
            });
        }
        Ok(shown)
    }

    /// Adds who the preview `id` showed. Nothing when that isn't the last one, or was added.
    pub fn add(&mut self, id: Uuid) -> Result<Option<ContactsDone>, String> {
        let Some(held) = self.held.take_if(|held| held.id == id) else {
            return Ok(None);
        };
        let mut all = match self.store.add_new(&held.people) {
            Ok(all) => all,
            Err(e) => {
                self.held = Some(held);
                return Err(failed("Your contacts couldn't be read.", &e));
            }
        };
        if all.added.is_empty() && all.stopped.is_some() {
            // It can be tried again.
            self.held = Some(held);
            return Err(import_words(&all));
        }
        all.already += held.already;
        all.skipped += held.skipped;
        let message = import_words(&all);
        if all.added.is_empty() {
            return Ok(Some(ContactsDone {
                message,
                undo: false,
                show: None,
            }));
        }
        let show = Some(all.added[0]).filter(|_| all.added.len() == 1);
        Ok(Some(self.did(Act::Added(all.added), message, show)))
    }

    /// What to call the file for one person, or for everyone.
    pub fn export_name(&mut self, id: Option<Uuid>) -> Result<String, String> {
        if let Some(id) = id {
            return Ok(vcf_name(&name_of(&self.read(id)?)));
        }
        if self.known()?.people.is_empty() {
            return Err("There is nobody to export yet.".to_owned());
        }
        Ok("Contacts.vcf".to_owned())
    }

    pub fn export(&self, id: Option<Uuid>, to: PathBuf) -> Result<ContactsDone, String> {
        let people = match id {
            Some(id) => vec![self.read(id)?],
            None => self
                .store
                .list()
                .map_err(|e| failed("Your contacts couldn't be read.", &e))?,
        };
        let mut file = to;
        if file
            .extension()
            .is_none_or(|x| !x.eq_ignore_ascii_case("vcf"))
        {
            let mut longer = file.clone().into_os_string();
            longer.push(".vcf");
            // Nobody was asked about replacing that one.
            if !Path::new(&longer).exists() {
                file = longer.into();
            }
        }
        let here = fs::metadata(&file);
        if here.is_ok_and(|m| !m.is_file() || m.len() > MAX_VCF) {
            return Err("That name is taken by something else. Choose another one.".to_owned());
        }
        let save = || {
            let was = match fs::read(&file) {
                Ok(bytes) => Some(editor::stamp(&bytes)),
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                Err(e) => return Err(SaveError::Io(e)),
            };
            let text = vcard::write(&people);
            // The cards stay in the address book, so a file written over in
            // place has nothing else to keep first.
            editor::save(&file, text.as_bytes(), was, || Ok(())).map(|_| text.len() as u64)
        };
        let size = save().map_err(|e| match e {
            SaveError::ChangedOnDisk => {
                "That file was changed while it was being saved. Try again.".to_owned()
            }
            SaveError::Io(e) if e.kind() == ErrorKind::PermissionDenied => {
                "You don't have permission to save there. Choose another place.".to_owned()
            }
            SaveError::Io(e) => failed("The file wasn't saved.", &e),
        })?;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let who = match &people[..] {
            [one] => format!("{} was", name_of(one)),
            all => format!("{} people were", all.len()),
        };
        Ok(ContactsDone {
            message: export_words(&who, &plain_text(&name, MAX_NAME), size),
            undo: false,
            show: None,
        })
    }
}

fn export_words(who: &str, file: &str, size: u64) -> String {
    let said = format!("{who} exported to {file}.");
    if size <= MAX_VCF {
        return said;
    }
    let mb = MAX_VCF / 1_000_000;
    format!("{said} It's over {mb} MB: too big to import again.")
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `$XDG_DATA_HOME` (when absolute) or `~/.local/share`, then `pikko/contacts`.
fn contacts_folder(xdg_data_home: Option<&str>, home: &Path) -> PathBuf {
    let data = match xdg_data_home.map(Path::new) {
        Some(dir) if dir.is_absolute() => dir.to_owned(),
        _ => home.join(".local/share"),
    };
    data.join("pikko/contacts")
}

pub struct ContactsApp {
    /// Fair, so the calls are answered in the order they came.
    core: Arc<Mutex<ContactsCore>>,
    /// Files opened with Contacts while its window was open.
    waiting: RefCell<Vec<TokenTarget>>,
    /// The window whose own files were taken.
    launched: Cell<Option<u32>>,
}

impl ContactsApp {
    pub fn new() -> Result<ContactsApp, String> {
        let home = glib::home_dir();
        let data = std::env::var("XDG_DATA_HOME").ok();
        let state = std::env::var("XDG_STATE_HOME").ok();
        let folder = contacts_folder(data.as_deref(), &home);
        let draft = private::state_file(state.as_deref(), &home, "contacts-draft.json");
        ContactsCore::open(&folder, draft, Box::new(unix_now))
            .map(ContactsApp::with)
            .map_err(|e| failed("Your contacts can't be opened.", &e))
    }

    fn with(core: ContactsCore) -> ContactsApp {
        ContactsApp {
            core: Arc::new(Mutex::new(core)),
            waiting: RefCell::default(),
            launched: Cell::default(),
        }
    }

    /// Does `work` away from the window's thread, to its end even if the window closes.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut ContactsCore) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let _stay = gio::Application::default().map(|app| app.hold());
        let mut core = self.core.clone().lock_owned().await;
        gio::spawn_blocking(move || work(&mut core))
            .await
            .unwrap_or_else(|_| Err(BROKE.to_owned()))
    }

    /// The files Contacts was opened with and nobody has read yet.
    fn opened(&self, ctx: &AppCtx) -> Vec<TokenTarget> {
        let mut files = Vec::new();
        if self.launched.replace(Some(ctx.win_id)) != Some(ctx.win_id) {
            files.clone_from(&ctx.launch);
        }
        files.append(&mut self.waiting.borrow_mut());
        files
    }

    async fn preview(&self, files: Vec<TokenTarget>) -> Result<Value, String> {
        if files.is_empty() {
            return Ok(Value::Null);
        }
        let paths: Option<Vec<PathBuf>> = files
            .into_iter()
            .map(|t| match t {
                TokenTarget::Path(path) => Some(path),
                _ => None,
            })
            .collect();
        let paths = paths.ok_or(NOT_HERE)?;
        reply(self.run(move |c| c.preview(&paths)).await)
    }

    async fn export(&self, id: Option<Uuid>) -> Result<Value, String> {
        let name = self.run(move |c| c.export_name(id)).await?;
        match pick::save_file(&name).await {
            Some(to) => reply(self.run(move |c| c.export(id, to)).await),
            None => Ok(Value::Null),
        }
    }
}

fn reply<T: Serialize>(done: Result<T, String>) -> Result<Value, String> {
    serde_json::to_value(done?).map_err(|e| e.to_string())
}

#[async_trait(?Send)]
impl AppBackend for ContactsApp {
    fn takes(&self, targets: &[TokenTarget], window: &WindowHandle) -> bool {
        if !targets.is_empty() {
            self.waiting.borrow_mut().extend_from_slice(targets);
            if let Ok(event) = serde_json::to_string(&ContactsEvent::Opened) {
                window.emit(&event);
            }
        }
        true
    }

    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        match call {
            AppCall::ContactsList { query } => reply(self.run(move |c| c.list(&query)).await),
            AppCall::ContactsGet { id } => reply(self.run(move |c| c.get(id)).await),
            AppCall::ContactsSave { person } => reply(self.run(move |c| c.save(&person)).await),
            AppCall::ContactsDraft { person } => {
                reply(self.run(move |c| c.keep_draft(person.map(|p| *p))).await)
            }
            AppCall::ContactsDelete { id } => reply(self.run(move |c| c.delete(id)).await),
            AppCall::ContactsImport => {
                let file = pick::pick_file(PickKind::People).await;
                self.preview(file.map(TokenTarget::Path).into_iter().collect())
                    .await
            }
            AppCall::ContactsOpened => self.preview(self.opened(ctx)).await,
            AppCall::ContactsAdd { id } => reply(self.run(move |c| c.add(id)).await),
            AppCall::ContactsExport { id } => self.export(id).await,
            AppCall::ContactsDuplicates => reply(self.run(|c| c.duplicates()).await),
            AppCall::ContactsMerge { ids } => reply(self.run(move |c| c.merge(&ids)).await),
            AppCall::ContactsUndo => reply(self.run(|c| c.undo()).await),
            _ => Err("That isn't something Contacts does.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pikko_apps_core::contacts::Name;

    const NOW: i64 = 1_000;

    fn core_in(dir: &Path) -> ContactsCore {
        ContactsCore::open(
            &dir.join("contacts"),
            dir.join("state/contacts-draft.json"),
            Box::new(|| NOW),
        )
        .unwrap()
    }

    fn core() -> (tempfile::TempDir, ContactsCore) {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        (dir, core)
    }

    fn sample(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../apps-core/tests/data/contacts")
            .join(name)
    }

    fn entry(kind: ContactKind, value: &str) -> ContactEntry {
        ContactEntry {
            at: None,
            kind,
            label: String::new(),
            value: value.into(),
        }
    }

    fn form(first: &str, phone: &str) -> ContactForm {
        ContactForm {
            first: first.into(),
            phones: vec![entry(ContactKind::Mobile, phone)],
            ..ContactForm::default()
        }
    }

    fn names(core: &mut ContactsCore) -> Vec<String> {
        let people = core.list("").unwrap().people;
        people.into_iter().map(|p| p.name).collect()
    }

    fn labeled(value: &str, kinds: &[&str], group: Option<&str>) -> Labeled {
        Labeled {
            value: value.into(),
            kinds: kinds.iter().map(|k| k.to_string()).collect(),
            group: group.map(str::to_owned),
        }
    }

    fn extra(group: Option<&str>, name: &str, value: &str) -> Extra {
        Extra {
            group: group.map(str::to_owned),
            name: name.into(),
            params: Vec::new(),
            value: value.into(),
        }
    }

    #[test]
    fn a_person_nobody_changed_is_written_as_they_were() {
        let mut seen = 0;
        for file in [
            "android-2.1.vcf",
            "iphone-3.0.vcf",
            "missing-fn.vcf",
            "outlook-1252.vcf",
            "photo-indented-2.1.vcf",
            "v4.vcf",
        ] {
            for c in vcard::read(&fs::read(sample(file)).unwrap(), NOW).people {
                let mut form = form_of(&c);
                assert_eq!(written(&form, Some(&c), 9).unwrap(), c, "{file}");
                form.note = None;
                assert_eq!(written(&form, Some(&c), 9).unwrap(), c, "{file}");
                seen += 1;
            }
        }
        assert!(seen >= 6, "{seen}");
    }

    #[test]
    fn a_change_leaves_what_the_page_doesnt_show() {
        let was = Contact {
            name: Name {
                given: "Ana".into(),
                ..Name::default()
            },
            phones: vec![
                labeled("555-0101", &["pref"], Some("item1")),
                labeled("555-0102", &["fax", "work"], None),
                labeled("555-0103", &["home", "pref"], Some("item2")),
            ],
            extras: vec![
                extra(None, "PHOTO", "AAEC"),
                extra(Some("item1"), "X-ABLABEL", "Beach house"),
                extra(Some("item2"), "X-ABLABEL", "Attic"),
            ],
            ..Contact::new(1)
        };
        let mut form = form_of(&was);
        let shown = |e: &ContactEntry| (e.kind, e.label.clone());
        assert_eq!(
            form.phones.iter().map(shown).collect::<Vec<_>>(),
            [
                (ContactKind::Own, "Beach house".to_owned()),
                (ContactKind::Own, "Work fax".to_owned()),
                (ContactKind::Own, "Attic".to_owned()),
            ]
        );
        form.phones[0].value = "555-0111".into();
        form.phones[2].kind = ContactKind::Work;
        form.phones.push(entry(ContactKind::Home, " 555-0104 "));
        form.phones.push(entry(ContactKind::Home, "  "));
        let c = written(&form, Some(&was), NOW).unwrap();
        assert_eq!(
            c.phones,
            [
                labeled("555-0111", &["pref"], Some("item1")),
                labeled("555-0102", &["fax", "work"], None),
                labeled("555-0103", &["pref", "work"], None),
                labeled("555-0104", &["home"], None),
            ]
        );
        // The photo and the label still in use stay; the attic's goes.
        assert_eq!(c.extras, was.extras[..2]);

        form.phones.remove(0);
        let c = written(&form, Some(&was), NOW).unwrap();
        assert_eq!(c.extras, was.extras[..1]);
    }

    #[test]
    fn an_address_keeps_its_parts_until_they_are_changed() {
        let was = Contact {
            display: "Ana".into(),
            addresses: vec![Address {
                po_box: "PO Box 7".into(),
                street: "12 Example Street".into(),
                locality: "Springfield".into(),
                kinds: vec!["home".into()],
                ..Address::default()
            }],
            ..Contact::new(1)
        };
        let mut form = form_of(&was);
        assert_eq!(form.addresses[0].street, "PO Box 7\n12 Example Street");
        form.addresses[0].city = "Shelbyville".into();
        let c = written(&form, Some(&was), NOW).unwrap();
        assert_eq!(c.addresses[0].po_box, "PO Box 7");
        assert_eq!(c.addresses[0].locality, "Shelbyville");
        form.addresses[0].street = "3 New Road".into();
        let c = written(&form, Some(&was), NOW).unwrap();
        assert_eq!(
            (
                c.addresses[0].po_box.as_str(),
                c.addresses[0].street.as_str()
            ),
            ("", "3 New Road")
        );
    }

    #[test]
    fn names_are_shown_and_changed_in_plain_parts() {
        let person = |display: &str, prefix: &str, given: &str, family: &str| Contact {
            display: display.into(),
            name: Name {
                prefix: prefix.into(),
                given: given.into(),
                family: family.into(),
                ..Name::default()
            },
            ..Contact::new(1)
        };
        let shown = |c: &Contact| {
            let f = form_of(c);
            (f.first, f.last, f.shown)
        };
        let is = |first: &str, last: &str, shown: &str| {
            (first.to_owned(), last.to_owned(), shown.to_owned())
        };
        let doctor = person("Dr Ana Ruiz", "Dr", "Ana", "Ruiz");
        assert_eq!(shown(&doctor), is("Dr Ana", "Ruiz", ""));
        let nick = person("Anita", "", "Ana", "Ruiz");
        assert_eq!(shown(&nick), is("Ana", "Ruiz", "Anita"));
        let bare = person("Ana", "", "", "");
        assert_eq!(shown(&bare), is("Ana", "", ""));
        let mut firm = person("Example Ltd", "", "", "");
        firm.org = vec!["Example Ltd".into(), "Sales".into()];
        assert_eq!(shown(&firm), is("", "", ""));

        let after = |c: &Contact, change: &dyn Fn(&mut ContactForm)| {
            let mut f = form_of(c);
            change(&mut f);
            written(&f, Some(c), NOW).unwrap()
        };
        let c = after(&doctor, &|f| f.last = "Vega".into());
        assert_eq!((c.name.prefix.as_str(), c.display.as_str()), ("Dr", ""));
        assert_eq!(c.display_name(), "Dr Ana Vega");
        let c = after(&doctor, &|f| f.first = "Eva".into());
        assert_eq!(c.display_name(), "Eva Ruiz");
        let c = after(&nick, &|f| f.last = "Vega".into());
        assert_eq!(c.display_name(), "Anita", "still what they're called");
        let c = after(&nick, &|f| f.shown.clear());
        assert_eq!(c.display_name(), "Ana Ruiz");
        let c = after(&bare, &|f| f.last = "Vega".into());
        assert_eq!(c.display_name(), "Ana Vega");
        let c = after(&firm, &|f| f.company = "Example Group".into());
        assert_eq!(c.display_name(), "Example Group");
    }

    #[test]
    fn a_birthday_is_checked() {
        let said = |day, month, year: &str| {
            birthday(&ContactBirthday {
                day,
                month,
                year: year.into(),
            })
        };
        assert_eq!(said(0, 0, " "), Ok(String::new()));
        assert_eq!(said(2, 4, "1990"), Ok("1990-04-02".into()));
        assert_eq!(said(29, 2, ""), Ok("--0229".into()));
        for (day, month, year, word) in [
            (0, 4, "", "Choose the day and the month"),
            (0, 0, "1990", "Choose the day and the month"),
            (2, 4, "90", "four digits"),
            (2, 4, "+199", "four digits"),
            (2, 4, "19990", "four digits"),
            (31, 4, "1990", "no such day"),
            (29, 2, "1990", "no such day"),
            (40, 13, "", "no such day"),
        ] {
            let e = said(day, month, year).unwrap_err();
            assert!(e.contains(word), "{day} {month} {year}: {e}");
        }
    }

    #[test]
    fn someone_needs_a_name_or_a_way_to_reach_them() {
        let (_d, mut core) = core();
        let mut blank = form("  ", " ");
        blank.note = Some("met at the market".into());
        assert_eq!(core.save(&blank), Err(NO_NAME_YET.to_owned()));
        let done = core.save(&form("", "555-0101")).unwrap();
        assert_eq!(done.message, "555-0101 was added.");
        let people = core.list("").unwrap().people;
        assert_eq!(
            (people[0].name.as_str(), &*people[0].line),
            ("555-0101", "")
        );
    }

    #[test]
    fn what_is_typed_is_kept_until_it_is_saved() {
        let (dir, mut core) = core();
        let ana = core.save(&form("Ana", "555-0101")).unwrap().show.unwrap();
        let mut typed = core.get(ana).unwrap().person;
        typed.note = Some("Likes tea".into());
        core.save(&typed).unwrap();
        typed.last = "Ruiz".into();
        typed.note = None;
        core.keep_draft(Some(typed.clone())).unwrap();

        // After a crash, with the note the page left out.
        let mut core = core_in(dir.path());
        let draft = core.list("nobody").unwrap().draft.unwrap();
        assert_eq!((draft.last.as_str(), draft.id), ("Ruiz", Some(ana)));
        assert_eq!(draft.note.as_deref(), Some("Likes tea"));
        core.save(&draft).unwrap();
        assert_eq!(core.list("").unwrap().draft, None);
        assert_eq!(names(&mut core), ["Ana Ruiz"]);
        assert_eq!(core_in(dir.path()).list("").unwrap().draft, None);

        // The person went meanwhile: they're somebody new, and nothing typed is lost.
        core.keep_draft(Some(typed)).unwrap();
        core.delete(ana).unwrap();
        let draft = core.list("").unwrap().draft.unwrap();
        assert_eq!((draft.id, draft.phones[0].at), (None, None));
        core.save(&draft).unwrap();
        assert_eq!(names(&mut core), ["Ana Ruiz"]);

        core.keep_draft(Some(draft)).unwrap();
        core.keep_draft(None).unwrap();
        core.keep_draft(None).unwrap();
        assert_eq!(core_in(dir.path()).list("").unwrap().draft, None);
    }

    #[test]
    fn a_draft_that_cant_be_kept_is_said() {
        let (dir, mut core) = core();
        fs::write(dir.path().join("state"), b"").unwrap();
        let e = core.keep_draft(Some(form("Ana", ""))).unwrap_err();
        assert!(e.contains("can't be kept"), "{e}");
    }

    #[test]
    fn every_change_can_be_taken_back_the_last_one_first() {
        let (_d, mut core) = core();
        let ana = core.save(&form("Ana", "555-0101")).unwrap().show.unwrap();
        let mut changed = core.get(ana).unwrap().person;
        changed.first = "Anna".into();
        assert_eq!(core.save(&changed).unwrap().message, "Anna was saved.");
        let same = core.save(&core.get(ana).unwrap().person).unwrap();
        assert!(!same.undo, "nothing was different");
        core.save(&form("Bo", "555-0102")).unwrap();
        core.save(&form("Cy", "555-0101")).unwrap();
        let same = core.duplicates().unwrap();
        assert_eq!(same[0].because, "The same phone number");
        let ids: Vec<Uuid> = same[0].people.iter().map(|p| p.id).collect();
        let merged = core.merge(&ids).unwrap();
        assert_eq!(merged.message, "Merged into Anna.");
        assert_eq!(names(&mut core), ["Anna", "Bo"]);
        let done = core.delete(merged.show.unwrap()).unwrap();
        assert_eq!(
            (done.message.as_str(), done.undo),
            ("Anna was deleted.", true)
        );
        assert_eq!(names(&mut core), ["Bo"]);

        for left in [
            &["Anna", "Bo"][..],
            &["Anna", "Bo", "Cy"],
            &["Anna", "Bo"],
            &["Anna"],
            &["Ana"],
            &[],
        ] {
            assert_eq!(core.undo().unwrap().message, "Undone.");
            assert_eq!(names(&mut core), left);
        }
        assert_eq!(core.undo(), Err("There is nothing to undo.".to_owned()));
        assert_eq!(core.delete(ana), Err(GONE.to_owned()));
        assert_eq!(
            core.merge(&[ana]),
            Err("Choose two people or more to merge.".to_owned())
        );
    }

    #[test]
    fn what_cant_be_undone_any_more_doesnt_block_the_rest() {
        let (dir, mut core) = core();
        core.save(&form("Ana", "555-0101")).unwrap();
        let bo = core.save(&form("Bo", "555-0102")).unwrap().show.unwrap();
        core.delete(bo).unwrap();
        fs::remove_file(dir.path().join(format!("contacts/deleted/{bo}.json"))).unwrap();
        assert_eq!(core.undo(), Err(TOO_LATE.to_owned()));
        core.undo().unwrap();
        core.undo().unwrap();
        assert!(names(&mut core).is_empty());
    }

    /// Shows `files` and presses Add.
    fn bring(core: &mut ContactsCore, files: &[PathBuf]) -> ContactsDone {
        let shown = core.preview(files).unwrap();
        core.add(shown.id).unwrap().unwrap()
    }

    fn found(shown: &ContactsPreview) -> Vec<(&str, &str, bool)> {
        let people = shown.people.iter();
        people
            .map(|p| (p.name.as_str(), p.line.as_str(), p.known))
            .collect()
    }

    fn cards(dir: &Path, name: &str, people: &[(&str, &str)]) -> PathBuf {
        let card = |(name, tel): &(&str, &str)| {
            format!("BEGIN:VCARD\nVERSION:3.0\nFN:{name}\nTEL:{tel}\nEND:VCARD\n")
        };
        let file = dir.join(name);
        fs::write(&file, people.iter().map(card).collect::<String>()).unwrap();
        file
    }

    #[test]
    fn a_file_is_shown_first_and_added_only_with_add() {
        let (_d, mut core) = core();
        let broken = [sample("broken.vcf")];
        let shown = core.preview(&broken).unwrap();
        assert_eq!(shown.from, "broken.vcf");
        assert_eq!(shown.message, "3 people couldn't be read.");
        assert_eq!((shown.adds, shown.more), (2, 0));
        assert_eq!(
            found(&shown),
            [("Good One", "", false), ("Good Two", "", false)]
        );
        assert_eq!(shown.one, None);
        assert!(names(&mut core).is_empty(), "nobody is there before Add");

        let done = core.add(shown.id).unwrap().unwrap();
        assert_eq!(
            done.message,
            "2 people were added. 3 people couldn't be read."
        );
        assert_eq!((done.undo, done.show), (true, None));
        assert_eq!(core.add(shown.id), Ok(None), "Add adds once");

        let again = core.preview(&broken).unwrap();
        assert_eq!(again.adds, 0);
        assert_eq!(
            again.message,
            "Nobody new in broken.vcf. 2 people are here already. 3 people couldn't be read."
        );
        assert_eq!(core.add(again.id), Ok(None));
        core.undo().unwrap();
        assert!(names(&mut core).is_empty());
    }

    #[test]
    fn one_person_in_a_file_is_shown_whole_and_opened_after_add() {
        let (_d, mut core) = core();
        let shown = core.preview(&[sample("iphone-3.0.vcf")]).unwrap();
        let one = shown.one.expect("the one person");
        assert_eq!(one.name, "Dr. Astrid Maria Lindqvist");
        assert_eq!(one.person.title, "Head of research");
        assert_eq!(one.person.phones.len(), 1);
        let done = core.add(shown.id).unwrap().unwrap();
        assert_eq!(done.message, "1 person was added.");
        assert_eq!(done.show, Some(core.list("").unwrap().people[0].id));
    }

    #[test]
    fn somebody_with_a_name_that_is_here_comes_first_with_a_warning() {
        let (dir, mut core) = core();
        core.save(&form("Mei", "555-0177")).unwrap();
        let file = cards(
            dir.path(),
            "team.vcf",
            &[("Chidi", "555-0103"), ("MEI", "555-0105")],
        );
        let shown = core.preview(&[file]).unwrap();
        assert_eq!(
            found(&shown),
            [("MEI", "555-0105", true), ("Chidi", "555-0103", false)]
        );
        assert_eq!(names(&mut core), ["Mei"]);
    }

    #[test]
    fn a_long_file_lists_its_first_people_and_counts_the_rest() {
        let (dir, mut core) = core();
        core.save(&form("Last", "555-0177")).unwrap();
        let many: Vec<String> = (0..SHOWN + 9).map(|i| format!("Person {i}")).collect();
        let mut people: Vec<(&str, &str)> = many.iter().map(|n| (n.as_str(), "555")).collect();
        people.push(("Last", "555-0100"));
        let shown = core
            .preview(&[cards(dir.path(), "many.vcf", &people)])
            .unwrap();
        assert_eq!(shown.people.len(), SHOWN);
        assert_eq!((shown.adds, shown.more), (SHOWN as u32 + 10, 10));
        // The warning isn't hidden among the rest.
        assert_eq!(found(&shown)[0], ("Last", "555-0100", true));
    }

    #[test]
    fn add_adds_what_was_shown_and_nothing_else() {
        let (dir, mut core) = core();
        let file = cards(dir.path(), "a.vcf", &[("Ana", "555-0101")]);
        let first = core.preview(std::slice::from_ref(&file)).unwrap();
        // The file changes after it was shown.
        cards(dir.path(), "a.vcf", &[("Mallory", "555-0666")]);
        core.add(first.id).unwrap().unwrap();
        assert_eq!(names(&mut core), ["Ana"]);

        // Another file is read before Add is pressed on this one.
        let second = core.preview(&[file]).unwrap();
        let third = core
            .preview(&[cards(dir.path(), "b.vcf", &[("Bo", "555-0102")])])
            .unwrap();
        assert_eq!(core.add(second.id), Ok(None));
        assert_eq!(names(&mut core), ["Ana"]);

        // One that can't be read leaves what is shown as it is.
        assert!(core.preview(&[dir.path().join("gone.vcf")]).is_err());
        core.add(third.id).unwrap().unwrap();
        assert_eq!(names(&mut core), ["Ana", "Bo"]);
    }

    #[test]
    fn a_file_with_nobody_in_it_says_why() {
        let (dir, mut core) = core();
        let text = [dir.path().join("list.vcf")];
        fs::write(&text[0], "milk, eggs").unwrap();
        assert_eq!(core.preview(&text), Err(NOBODY.to_owned()));
        fs::write(&text[0], "BEGIN:VCARD\nFN:Cut Off").unwrap();
        assert_eq!(
            core.preview(&text),
            Err("Nobody to add in list.vcf. 1 person couldn't be read.".to_owned())
        );
        let gone = dir.path().join("gone.vcf");
        assert_eq!(
            core.preview(std::slice::from_ref(&gone)),
            Err("gone.vcf isn't there any more.".to_owned())
        );
        assert_eq!(
            core.preview(&[dir.path().join("contacts")]),
            Err("contacts isn't a file with people in it.".to_owned())
        );
        let both = [gone, sample("broken.vcf"), sample("outlook-1252.vcf")];
        let both = core.preview(&both).unwrap();
        assert_eq!((both.from.as_str(), both.adds), ("2 files", 3));
        assert_eq!(
            both.message,
            "3 people couldn't be read. gone.vcf isn't there any more."
        );
    }

    #[test]
    fn a_disk_that_fills_up_is_said() {
        let said = import_words(&Imported {
            added: vec![Uuid::new_v4()],
            stopped: Some(ErrorKind::StorageFull),
            ..Imported::default()
        });
        assert_eq!(
            said,
            "1 person was added. The others weren't saved. There isn't enough room on the disk. Make some, then try again."
        );
    }

    #[test]
    fn everyone_can_be_exported_and_read_again() {
        let (dir, mut core) = core();
        assert!(core.export_name(None).is_err(), "nobody yet");
        bring(
            &mut core,
            &[sample("iphone-3.0.vcf"), sample("android-2.1.vcf")],
        );
        core.save(&form("Ana", "555-0101")).unwrap();
        let all = names(&mut core);
        assert_eq!(core.export_name(None).unwrap(), "Contacts.vcf");
        let done = core.export(None, dir.path().join("Everyone")).unwrap();
        let count = all.len();
        assert_eq!(
            done.message,
            format!("{count} people were exported to Everyone.vcf.")
        );
        let file = [dir.path().join("Everyone.vcf")];
        let again = core.preview(&file).unwrap();
        assert_eq!(
            again.message,
            format!("Nobody new in Everyone.vcf. {count} people are here already.")
        );

        let other = tempfile::tempdir().unwrap();
        let mut theirs = core_in(other.path());
        bring(&mut theirs, &file);
        assert_eq!(names(&mut theirs), all);

        // One person, over a file that was there.
        let ana = core.list("Ana").unwrap().people[0].id;
        assert_eq!(core.export_name(Some(ana)).unwrap(), "Ana.vcf");
        let [file] = file;
        let done = core.export(Some(ana), file.clone()).unwrap();
        assert_eq!(done.message, "Ana was exported to Everyone.vcf.");
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches("BEGIN:VCARD").count(), 1);
        // A folder has the name typed.
        let done = core.export(Some(ana), dir.path().join("contacts")).unwrap();
        assert_eq!(done.message, "Ana was exported to contacts.vcf.");
        assert_eq!(names(&mut core), all);
        let nowhere = core.export(Some(ana), dir.path().join("no/Ana.vcf"));
        assert!(nowhere.unwrap_err().starts_with("The file wasn't saved."));
    }

    #[test]
    fn a_file_too_big_to_come_back_is_said() {
        let said = |size| export_words("9 people were", "Contacts.vcf", size);
        assert_eq!(said(MAX_VCF), "9 people were exported to Contacts.vcf.");
        assert!(said(MAX_VCF + 1).contains("too big to import again"));
    }

    #[test]
    fn a_file_is_called_by_a_name_any_disk_takes() {
        for (name, file) in [
            ("Ana Ruiz", "Ana Ruiz.vcf"),
            ("AC/DC: live?", "AC DC  live.vcf"),
            ("..", "Contact.vcf"),
            ("Ana\u{202e}\n", "Ana.vcf"),
        ] {
            assert_eq!(vcf_name(name), file);
        }
    }

    #[test]
    fn duplicates_are_told_apart() {
        let (_d, mut core) = core();
        let mut a = form("Ana", "555-0101");
        a.company = "Example Ltd".into();
        a.emails = vec![entry(ContactKind::Other, "ana@example.com")];
        core.save(&a).unwrap();
        let mut b = form("ana", "555 0101");
        b.emails = vec![entry(ContactKind::Other, "Ana@Example.com")];
        core.save(&b).unwrap();
        assert_eq!(core.list("").unwrap().same, 1);
        let same = core.duplicates().unwrap();
        assert_eq!(
            same[0].because,
            "The same email address, phone number and name"
        );
        let mut lines: Vec<&str> = same[0].people.iter().map(|p| p.line.as_str()).collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                "555 0101 · Ana@Example.com",
                "Example Ltd · 555-0101 · ana@example.com"
            ]
        );
    }

    #[test]
    fn only_the_person_can_look_in_the_folder() {
        let (dir, _core) = core();
        let mode = fs::metadata(dir.path().join("contacts"))
            .unwrap()
            .permissions();
        assert_eq!(mode.mode() & 0o777, 0o700);
    }

    #[test]
    fn it_is_where_the_data_of_apps_belongs() {
        let home = Path::new("/home/ann");
        let ours = Path::new("/home/ann/.local/share/pikko/contacts");
        assert_eq!(contacts_folder(None, home), ours);
        assert_eq!(contacts_folder(Some("data"), home), ours);
        assert_eq!(
            contacts_folder(Some("/data"), home),
            Path::new("/data/pikko/contacts")
        );
    }

    #[test]
    fn files_opened_with_contacts_are_read_once() {
        let (dir, core) = core();
        let app = ContactsApp::with(core);
        let mut ctx = AppCtx::test(dir.path());
        ctx.launch = vec![TokenTarget::Path(sample("outlook-1252.vcf"))];
        let main = glib::MainContext::new();
        let opened = || main.block_on(app.handle(AppCall::ContactsOpened, &ctx));
        let shown = opened().unwrap();
        assert_eq!(shown["from"], "outlook-1252.vcf");
        assert_eq!(shown["adds"], 1);
        let id = serde_json::from_value(shown["id"].clone()).unwrap();
        let added = main.block_on(app.handle(AppCall::ContactsAdd { id }, &ctx));
        assert_eq!(added.unwrap()["message"], "1 person was added.");
        assert_eq!(opened(), Ok(Value::Null));

        // The app is started again with another one.
        assert!(app.takes(&[], &ctx.window));
        assert_eq!(opened(), Ok(Value::Null));
        let more = TokenTarget::Path(sample("broken.vcf"));
        assert!(app.takes(&[more], &ctx.window));
        assert_eq!(opened().unwrap()["adds"], 2);

        let far = TokenTarget::Uri("sftp://nas/people.vcf".into());
        assert!(app.takes(&[far], &ctx.window));
        assert_eq!(opened(), Err(NOT_HERE.to_owned()));
        let other = main.block_on(app.handle(AppCall::NotesList, &ctx));
        assert_eq!(other, Err("That isn't something Contacts does.".into()));
    }
}
