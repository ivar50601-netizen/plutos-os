//! Contacts' page: who it shows, and a person as they are changed there.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// The longest search, in characters.
pub const MAX_CONTACTS_QUERY: usize = 200;

/// The reply to `ContactsList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactsView {
    /// Who the search found, by name.
    pub people: Vec<ContactRow>,
    /// How many people there are without a search.
    pub total: u32,
    /// How many groups of people may be the same person.
    pub same: u32,
    /// What was typed about a person and never saved.
    pub draft: Option<ContactForm>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactRow {
    pub id: Uuid,
    pub name: String,
    /// What tells them apart: a number or an address.
    pub line: String,
}

/// The reply to `ContactsGet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactView {
    pub id: Uuid,
    pub name: String,
    pub person: ContactForm,
}

/// A person as the page changes them. What Contacts knows and the page doesn't show, such as
/// a photo, isn't in it and stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactForm {
    /// Nothing for a new person.
    pub id: Option<Uuid>,
    pub first: String,
    pub last: String,
    /// The name to show, when that isn't the first and last name.
    pub shown: String,
    pub company: String,
    pub title: String,
    pub phones: Vec<ContactEntry>,
    pub emails: Vec<ContactEntry>,
    pub links: Vec<ContactEntry>,
    pub addresses: Vec<ContactAddress>,
    pub birthday: ContactBirthday,
    /// From the page, nothing says it's as it was.
    pub note: Option<String>,
}

/// A phone number, an email address or a web address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactEntry {
    /// Which of the person's it was, or nothing for a new one.
    pub at: Option<u32>,
    pub kind: ContactKind,
    /// The words of its `own` kind.
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactAddress {
    pub at: Option<u32>,
    pub kind: ContactKind,
    pub label: String,
    pub street: String,
    pub city: String,
    pub region: String,
    pub postcode: String,
    pub country: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ContactKind {
    Mobile,
    Home,
    Work,
    Other,
    /// The label it came with, which can be kept but not written here.
    Own,
}

/// A birthday as it is chosen and typed. 0 is not chosen yet, and the year may stay empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactBirthday {
    pub day: u8,
    pub month: u8,
    pub year: String,
}

/// The reply to `ContactsDuplicates` is a list of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactsSame {
    /// "The same phone number and name".
    pub because: String,
    /// Each with all their numbers and addresses in `line`.
    pub people: Vec<ContactRow>,
}

/// The reply to `ContactsImport` and `ContactsOpened`: who Add would add. Nobody is added
/// until the page sends `ContactsAdd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactsPreview {
    /// What `ContactsAdd` is sent, so that it adds who was shown and nobody else.
    pub id: Uuid,
    /// "team.vcf", or "2 files".
    pub from: String,
    /// "1 person is here already. 2 people couldn't be read.", or nothing.
    pub message: String,
    /// How many people Add would add: none, and there is no Add.
    pub adds: u32,
    /// The first of them. Those with a name that is here already come before the others.
    pub people: Vec<ContactsFound>,
    /// How many more Add would add than are listed.
    pub more: u32,
    /// Everything about them, when there is only one.
    pub one: Option<Box<ContactView>>,
}

/// Somebody in a file who isn't here yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactsFound {
    pub name: String,
    /// All their numbers and addresses.
    pub line: String,
    /// Somebody here has the same name and other details.
    pub known: bool,
}

/// The reply to every call that changes something or saves a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ContactsDone {
    /// What was done, for the person.
    pub message: String,
    /// `ContactsUndo` takes it back.
    pub undo: bool,
    /// Who to show now.
    pub show: Option<Uuid>,
}

/// What the host tells Contacts' page on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ContactsEvent {
    /// A `.vcf` file was opened with Contacts: `ContactsOpened` shows who is in it.
    Opened,
}
