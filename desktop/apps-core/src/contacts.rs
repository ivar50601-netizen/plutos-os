//! Contacts store: one JSON file per person under `<root>/<id>.json`, atomic saves, a 30-day bin
//! in `<root>/deleted/`, search, and finding and merging duplicates with an exact undo.
//! Reading and writing `.vcf` files is in [`crate::vcard`]. Times are Unix seconds.

use crate::drafts::{sync_dir, write_atomic, write_unsynced};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use uuid::Uuid;

/// One person, photo included, has to fit in this.
pub const MAX_CONTACT_BYTES: usize = 10_000_000;
const BIN_DAYS: i64 = 30;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Name {
    pub family: String,
    pub given: String,
    pub additional: String,
    pub prefix: String,
    pub suffix: String,
}

impl Name {
    pub fn is_empty(&self) -> bool {
        [
            &self.family,
            &self.given,
            &self.additional,
            &self.prefix,
            &self.suffix,
        ]
        .iter()
        .all(|s| s.trim().is_empty())
    }

    /// "Dr Ana María Ruiz Jr", leaving out the parts that are empty.
    pub fn joined(&self) -> String {
        [
            &self.prefix,
            &self.given,
            &self.additional,
            &self.family,
            &self.suffix,
        ]
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
    }
}

/// A phone number, email address or web address, with its kinds (`cell`, `home`, `work`,
/// `pref`, ...) in lower case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Labeled {
    pub value: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
    /// The file's group, such as `item1`: it ties the value to its label (`item1.X-ABLABEL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    pub po_box: String,
    pub extended: String,
    pub street: String,
    pub locality: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
    /// The file's group, as for [`Labeled`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Address {
    fn parts(&self) -> [&str; 7] {
        [
            &self.po_box,
            &self.extended,
            &self.street,
            &self.locality,
            &self.region,
            &self.postal_code,
            &self.country,
        ]
    }

    pub fn is_empty(&self) -> bool {
        self.parts().iter().all(|s| s.trim().is_empty())
    }
}

/// A line of a `.vcf` file that Contacts doesn't show (a photo, a nickname, a phone's own
/// fields), kept so that exporting gives it back.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Extra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// In upper case, such as `PHOTO` or `X-ANDROID-CUSTOM`.
    pub name: String,
    /// Parameter names in upper case, each with its values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<(String, Vec<String>)>,
    /// The value as written in the file, escapes and all.
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub id: Uuid,
    pub created: i64,
    pub updated: i64,
    /// The name as the person wants it shown. Empty means "made from the other fields".
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub name: Name,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phones: Vec<Labeled>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emails: Vec<Labeled>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<Address>,
    /// The organisation, then its units.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub org: Vec<String>,
    #[serde(default)]
    pub title: String,
    /// A date as the file wrote it (`1990-04-02` or `19900402`), or `--0402` when there's no
    /// year, however the file said so.
    #[serde(default)]
    pub birthday: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<Labeled>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<Extra>,
}

impl Contact {
    pub fn new(now: i64) -> Contact {
        Contact {
            id: Uuid::new_v4(),
            created: now,
            updated: now,
            ..Contact::default()
        }
    }

    /// What to call the person: the chosen name, else the name's parts, else the
    /// organisation, an email address or a phone number.
    pub fn display_name(&self) -> String {
        let chosen = self.display.trim();
        if !chosen.is_empty() {
            return chosen.to_string();
        }
        let joined = self.name.joined();
        if !joined.is_empty() {
            return joined;
        }
        self.org
            .iter()
            .chain(self.emails.iter().map(|e| &e.value))
            .chain(self.phones.iter().map(|p| &p.value))
            .map(|s| s.trim())
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .to_string()
    }

    /// Nothing worth keeping: no name, number, address, organisation, title, birthday, note,
    /// link or other line (a photo, a nickname). Only an id or a kind says nothing.
    pub fn is_empty(&self) -> bool {
        self.display.trim().is_empty()
            && self.name.is_empty()
            && self.phones.iter().all(|p| p.value.trim().is_empty())
            && self.emails.iter().all(|e| e.value.trim().is_empty())
            && self.addresses.iter().all(Address::is_empty)
            && self.org.iter().all(|o| o.trim().is_empty())
            && self.title.trim().is_empty()
            && self.birthday.trim().is_empty()
            && self.note.trim().is_empty()
            && self.urls.iter().all(|u| u.value.trim().is_empty())
            && self
                .extras
                .iter()
                .all(|x| ["UID", "KIND"].contains(&x.name.as_str()) || x.value.trim().is_empty())
    }

    /// Everything but the id and the times, as one number. The name is the one shown, as in
    /// a file: an exported person is the same person.
    fn details(&self) -> u64 {
        let mut h = DefaultHasher::new();
        (self.display_name(), &self.name, &self.org, &self.title).hash(&mut h);
        (&self.phones, &self.emails, &self.addresses, &self.urls).hash(&mut h);
        (&self.birthday, &self.note, &self.extras).hash(&mut h);
        h.finish()
    }

    /// Their name, for finding others called the same. Only a name the person was given,
    /// never one made from an email or a number.
    pub fn name_key(&self) -> Option<String> {
        let name = if self.display.trim().is_empty() {
            self.name.joined()
        } else {
            self.display.clone()
        };
        Some(fold(&name)).filter(|name| !name.is_empty())
    }

    /// Drops the labels whose number or address is gone.
    pub fn drop_loose_labels(&mut self) {
        let label =
            |x: &Extra| x.group.is_some() && ["X-ABLABEL", "X-ABADR"].contains(&x.name.as_str());
        let mut bare = self.clone();
        bare.extras.retain(|x| !label(x));
        let used = groups_of(&bare);
        self.extras
            .retain(|x| !label(x) || x.group.as_ref().is_some_and(|g| used.contains(g)));
    }
}

/// What a number or an address is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Mobile,
    Home,
    Work,
    Other,
    /// The person's own label, or several kinds at once: "Beach house", "Work fax".
    Own(String),
}

/// The kind of a value with these `kinds` and `group`, in a person with these `extras`.
pub fn kind_of(kinds: &[String], group: Option<&str>, extras: &[Extra]) -> Kind {
    let label = extras
        .iter()
        .find(|x| x.name == "X-ABLABEL" && group.is_some() && x.group.as_deref() == group)
        .map(|x| crate::vcard::unescape(&x.value));
    if let Some(label) = &label {
        // An iPhone writes its own words as `_$!<Home>!$_`.
        let words = label
            .trim()
            .trim_start_matches("_$!<")
            .trim_end_matches(">!$_")
            .trim();
        if !words.is_empty() {
            return Kind::Own(words.to_string());
        }
    }
    const WORDS: [(&str, &str); 8] = [
        ("home", "home"),
        ("work", "work"),
        ("cell", "mobile"),
        ("mobile", "mobile"),
        ("main", "main"),
        ("car", "car"),
        ("fax", "fax"),
        ("pager", "pager"),
    ];
    let mut words: Vec<&str> = WORDS
        .iter()
        .filter(|(kind, _)| kinds.iter().any(|k| k == kind))
        .map(|(_, word)| *word)
        .collect();
    words.dedup();
    match words[..] {
        [] => Kind::Other,
        ["mobile"] => Kind::Mobile,
        ["home"] => Kind::Home,
        ["work"] => Kind::Work,
        _ => {
            let mut said = words.join(" ");
            said[..1].make_ascii_uppercase();
            Kind::Own(said)
        }
    }
}

/// A birthday, with or without its year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day {
    pub day: u32,
    pub month: u32,
    pub year: Option<i32>,
}

impl Day {
    /// `None` for a day there never was, such as 31 April.
    pub fn new(day: u32, month: u32, year: Option<i32>) -> Option<Day> {
        // Without a year it can be 29 February, as in 2000.
        NaiveDate::from_ymd_opt(year.unwrap_or(2000), month, day)?;
        Some(Day { day, month, year })
    }

    /// What [`Contact::birthday`] says, if that is a date.
    pub fn read(birthday: &str) -> Option<Day> {
        let date = birthday.trim().split(['T', ' ']).next()?;
        let digits: String = date.chars().filter(char::is_ascii_digit).collect();
        let (year, rest) = match (date.starts_with("--"), digits.len()) {
            (true, 4) => (None, &digits[..]),
            (false, 8) => (Some(digits[..4].parse().ok()?), &digits[4..]),
            _ => return None,
        };
        Day::new(rest[2..].parse().ok()?, rest[..2].parse().ok()?, year)
    }

    /// As [`Contact::birthday`] keeps it.
    pub fn written(&self) -> String {
        match self.year {
            Some(year) => format!("{year:04}-{:02}-{:02}", self.month, self.day),
            None => format!("--{:02}{:02}", self.month, self.day),
        }
    }
}

#[derive(Debug)]
pub enum ContactsError {
    TooBig,
    Io(io::Error),
}

impl From<io::Error> for ContactsError {
    fn from(e: io::Error) -> Self {
        ContactsError::Io(e)
    }
}

impl std::fmt::Display for ContactsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ContactsError::TooBig => {
                write!(f, "This person has too much in it to save (over 10 MB).")
            }
            ContactsError::Io(e) => write!(f, "Could not save the contact: {e}"),
        }
    }
}

impl std::error::Error for ContactsError {}

/// Lower case, without accents, spaces squeezed: "  José  ÁLVAREZ" is "jose alvarez".
pub fn fold(s: &str) -> String {
    let lower: String = s
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The digits of a phone number, for comparing: "+971 (50) 123-4567" is "971501234567".
pub fn phone_digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// A number for comparing. Numbers shorter than seven digits have none: they never match
/// anything.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PhoneKey {
    /// Written with its country code, after a `+` or `00`: all its digits from there, without
    /// the "(0)" some write before the area code. `tail` is the last nine of those.
    Abroad { all: String, tail: String },
    /// Without one: its digits, without the 0 some start with (a trunk prefix), and its last
    /// nine digits.
    Local { digits: String, tail: String },
}

impl PhoneKey {
    fn tail(&self) -> &str {
        match self {
            PhoneKey::Abroad { tail, .. } | PhoneKey::Local { tail, .. } => tail,
        }
    }
}

fn phone_key(s: &str) -> Option<PhoneKey> {
    let d = phone_digits(s);
    if d.len() < 7 {
        return None;
    }
    let tail = |d: &str| d[d.len().saturating_sub(9)..].to_string();
    let s = s.trim();
    Some(match s.strip_prefix('+').or_else(|| s.strip_prefix("00")) {
        Some(rest) => {
            let all = phone_digits(&rest.replace("(0)", ""));
            PhoneKey::Abroad {
                tail: tail(&all),
                all,
            }
        }
        None => PhoneKey::Local {
            digits: d.trim_start_matches('0').to_string(),
            tail: tail(&d),
        },
    })
}

/// Two numbers with a country code are the same when all their digits are, so
/// "+1 212 555 0123" and "001 (212) 555-0123" match but "+1 312 555 0123" doesn't. Otherwise
/// the digits of one must end with the other's, a leading 0 left out: "050 123 4567" is
/// "+971 50 123 4567" and "50 123 4567", "011 44 20 7946 0018" (dialled from the United States)
/// is "+44 20 7946 0018", and "312 555 0123" is neither "+1 212 555 0123" nor "212 555 0123".
/// Every match has the same last nine digits. Numbers shorter than seven digits never match
/// anything.
fn same_phone(a: &PhoneKey, b: &PhoneKey) -> bool {
    let ends = |x: &str, y: &str| x.ends_with(y) || y.ends_with(x);
    a.tail() == b.tail()
        && match (a, b) {
            (PhoneKey::Abroad { all: a, .. }, PhoneKey::Abroad { all: b, .. }) => a == b,
            (PhoneKey::Abroad { all, .. }, PhoneKey::Local { digits, .. })
            | (PhoneKey::Local { digits, .. }, PhoneKey::Abroad { all, .. }) => ends(all, digits),
            (PhoneKey::Local { digits: a, .. }, PhoneKey::Local { digits: b, .. }) => ends(a, b),
        }
}

fn email_key(s: &str) -> Option<String> {
    let e = s.trim().to_lowercase();
    e.contains('@').then_some(e)
}

/// The people that match every word of `query`, in the order given. A word matches a name,
/// an email address, the organisation or the title, ignoring case and accents. A query of
/// three or more digits (spaces, dashes, brackets and `+` allowed) also matches phone numbers
/// that contain those digits. An empty query matches everyone.
pub fn search<'a>(people: &'a [Contact], query: &str) -> Vec<&'a Contact> {
    let words: Vec<String> = fold(query).split(' ').map(str::to_string).collect();
    let words: Vec<String> = words.into_iter().filter(|w| !w.is_empty()).collect();
    let digits = phone_digits(query);
    let numberish = digits.len() >= 3
        && query
            .chars()
            .all(|c| c.is_ascii_digit() || " +-().".contains(c));
    people
        .iter()
        .filter(|c| {
            if words.is_empty() {
                return true;
            }
            if numberish
                && c.phones
                    .iter()
                    .any(|p| phone_digits(&p.value).contains(&digits))
            {
                return true;
            }
            let mut text = vec![c.display_name(), c.name.joined(), c.title.clone()];
            text.extend(c.org.iter().cloned());
            text.extend(c.emails.iter().map(|e| e.value.clone()));
            let hay = fold(&text.join(" "));
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SameBecause {
    Email,
    Phone,
    Name,
}

/// People who may be the same person, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicates {
    pub ids: Vec<Uuid>,
    pub because: Vec<SameBecause>,
}

/// Groups people who share an email address, a phone number (see `same_phone`) or a name.
/// The order of `people` is kept, inside groups and between them.
pub fn duplicates(people: &[Contact]) -> Vec<Duplicates> {
    // Union-find over indexes.
    let mut parent: Vec<usize> = (0..people.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut first_with: BTreeMap<(SameBecause, String), usize> = BTreeMap::new();
    // Who has which number with a country code, and which without, by the last nine digits: a
    // number is compared (see `same_phone`) with every one without a country code and every one
    // of the other kind. Numbers with one match only their exact `+` key.
    let numbers: Vec<Vec<PhoneKey>> = people
        .iter()
        .map(|c| {
            c.phones
                .iter()
                .filter_map(|p| phone_key(&p.value))
                .collect()
        })
        .collect();
    let mut abroad: BTreeMap<String, Vec<(usize, &PhoneKey)>> = BTreeMap::new();
    let mut local: BTreeMap<String, Vec<(usize, &PhoneKey)>> = BTreeMap::new();
    let mut reasons: Vec<(usize, usize, SameBecause)> = Vec::new();
    let mut join = |parent: &mut Vec<usize>, j: usize, i: usize, why| {
        reasons.push((j, i, why));
        let (a, b) = (root(parent, j), root(parent, i));
        parent[a.max(b)] = a.min(b);
    };
    for (i, c) in people.iter().enumerate() {
        let phones = &numbers[i];
        let mut keys: BTreeSet<(SameBecause, String)> = BTreeSet::new();
        keys.extend(
            c.emails
                .iter()
                .filter_map(|e| email_key(&e.value))
                .map(|k| (SameBecause::Email, k)),
        );
        keys.extend(phones.iter().filter_map(|k| match k {
            PhoneKey::Abroad { all, .. } => Some((SameBecause::Phone, format!("+{all}"))),
            PhoneKey::Local { .. } => None,
        }));
        keys.extend(c.name_key().map(|k| (SameBecause::Name, k)));
        for key in keys {
            let why = key.0;
            match first_with.get(&key) {
                Some(&j) => join(&mut parent, j, i, why),
                None => {
                    first_with.insert(key, i);
                }
            }
        }
        for k in phones {
            let mut seen = local
                .get(k.tail())
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            if let PhoneKey::Local { .. } = k {
                seen.extend(abroad.get(k.tail()).into_iter().flatten());
            }
            for &(j, them) in seen {
                if j != i && same_phone(k, them) {
                    join(&mut parent, j, i, SameBecause::Phone);
                }
            }
            let own = match k {
                PhoneKey::Abroad { .. } => &mut abroad,
                PhoneKey::Local { .. } => &mut local,
            };
            // A number once, for the first who has it: everyone else with it is joined to them, so
            // one number that thousands share isn't compared for every two of them.
            let own = own.entry(k.tail().to_string()).or_default();
            if !own.iter().any(|(_, known)| *known == k) {
                own.push((i, k));
            }
        }
    }
    let mut groups: BTreeMap<usize, (Vec<usize>, BTreeSet<SameBecause>)> = BTreeMap::new();
    for i in 0..people.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().0.push(i);
    }
    for (j, _, why) in reasons {
        let r = root(&mut parent, j);
        groups.entry(r).or_default().1.insert(why);
    }
    groups
        .into_values()
        .filter(|(members, _)| members.len() > 1)
        .map(|(members, because)| Duplicates {
            ids: members.iter().map(|&i| people[i].id).collect(),
            because: because.into_iter().collect(),
        })
        .collect()
}

/// Each number once. One that is surely the same as another (see [`same_phone`]) goes into it,
/// with its kinds: into the one that says more, which is kept. Numbers are looked at from the
/// one that says most (with a country code, then with more digits), so that a short number
/// two longer ones end with goes into one of them, and both are kept. No two kept numbers are
/// the same, and every number is kept or the same as a kept one, in any order. The numbers
/// stay in the order they first came in, a kept one where the first of its own came. A kept
/// number without a group takes the group, and so the label, of the first that went into it.
fn unique_phones(all: Vec<Labeled>) -> Vec<Labeled> {
    let keys: Vec<Option<PhoneKey>> = all.iter().map(|l| phone_key(&l.value)).collect();
    let same = |a: usize, b: usize| match (&keys[a], &keys[b]) {
        (Some(x), Some(y)) => same_phone(x, y),
        _ => phone_digits(&all[a].value) == phone_digits(&all[b].value),
    };
    let says = |i: usize| match &keys[i] {
        Some(PhoneKey::Abroad { all, .. }) => (0, std::cmp::Reverse(all.len())),
        Some(PhoneKey::Local { digits, .. }) => (1, std::cmp::Reverse(digits.len())),
        None => (2, std::cmp::Reverse(phone_digits(&all[i].value).len())),
    };
    let mut most_first: Vec<usize> = (0..all.len()).collect();
    most_first.sort_by_key(|&i| says(i));
    let mut kept: Vec<usize> = Vec::new();
    let mut into = vec![0; all.len()];
    for i in most_first {
        into[i] = match kept.iter().find(|&&k| same(k, i)) {
            Some(&k) => k,
            None => {
                kept.push(i);
                i
            }
        };
    }
    let mut out: Vec<Labeled> = Vec::new();
    let mut at: BTreeMap<usize, usize> = BTreeMap::new();
    for (i, l) in all.iter().enumerate() {
        let k = into[i];
        let slot = *at.entry(k).or_insert_with(|| {
            out.push(Labeled {
                kinds: Vec::new(),
                ..all[k].clone()
            });
            out.len() - 1
        });
        for kind in &l.kinds {
            if !out[slot].kinds.contains(kind) {
                out[slot].kinds.push(kind.clone());
            }
        }
        // Its label ("Office") goes with it to a kept number that has none.
        if out[slot].group.is_none() {
            out[slot].group.clone_from(&l.group);
        }
    }
    out
}

fn push_unique(into: &mut Vec<Labeled>, add: &Labeled, key: impl Fn(&str) -> String) {
    let k = key(&add.value);
    match into.iter_mut().find(|l| key(&l.value) == k) {
        Some(have) => {
            for kind in &add.kinds {
                if !have.kinds.contains(kind) {
                    have.kinds.push(kind.clone());
                }
            }
        }
        None => into.push(add.clone()),
    }
}

/// One person made of several, as a new contact. Single values (the name, organisation,
/// title, birthday) come from the first person that has one; numbers, addresses and the
/// rest are all kept, without repeats; notes are joined.
pub fn merged(people: &[Contact], now: i64) -> Contact {
    let mut m = Contact::new(now);
    m.created = people.iter().map(|c| c.created).min().unwrap_or(now);
    let first = |f: &dyn Fn(&Contact) -> bool| people.iter().find(|c| f(c));
    if let Some(c) = first(&|c| !c.display.trim().is_empty()) {
        m.display = c.display.clone();
    }
    if let Some(c) = first(&|c| !c.name.is_empty()) {
        m.name = c.name.clone();
    }
    if let Some(c) = first(&|c| c.org.iter().any(|o| !o.trim().is_empty())) {
        m.org = c.org.clone();
    }
    if let Some(c) = first(&|c| !c.title.trim().is_empty()) {
        m.title = c.title.clone();
    }
    if let Some(c) = first(&|c| !c.birthday.trim().is_empty()) {
        m.birthday = c.birthday.clone();
    }
    let mut notes: Vec<String> = Vec::new();
    for c in people {
        let c = &regrouped(c, &m);
        // All of them for now: which are the same is settled once every number is known.
        m.phones.extend(c.phones.iter().cloned());
        for e in &c.emails {
            push_unique(&mut m.emails, e, |v| v.trim().to_lowercase());
        }
        for u in &c.urls {
            push_unique(&mut m.urls, u, |v| v.trim().to_string());
        }
        for a in &c.addresses {
            if !m.addresses.iter().any(|have| have.parts() == a.parts()) {
                m.addresses.push(a.clone());
            }
        }
        for x in &c.extras {
            // One UID: the merged person is a new one, so the first is kept.
            let single = x.name == "UID" && m.extras.iter().any(|h| h.name == "UID");
            if !single && !m.extras.contains(x) {
                m.extras.push(x.clone());
            }
        }
        let note = c.note.trim();
        if !note.is_empty() && !notes.iter().any(|n| n == note) {
            notes.push(note.to_string());
        }
    }
    m.note = notes.join("\n\n");
    m.phones = unique_phones(std::mem::take(&mut m.phones));
    // The labels of numbers that went into one with a label of its own.
    m.drop_loose_labels();
    m
}

fn groups_of(c: &Contact) -> BTreeSet<String> {
    c.phones
        .iter()
        .chain(&c.emails)
        .chain(&c.urls)
        .filter_map(|l| l.group.clone())
        .chain(c.addresses.iter().filter_map(|a| a.group.clone()))
        .chain(c.extras.iter().filter_map(|x| x.group.clone()))
        .collect()
}

/// `c` with its groups renamed where `m` uses them already for something else, so that a
/// label stays with its own value: two people can both have an `item1`. A group whose lines
/// `m` has already, the same person read twice, is kept as it is.
fn regrouped(c: &Contact, m: &Contact) -> Contact {
    let ours = groups_of(c);
    let mut taken = groups_of(m);
    let in_m = |g: &str| {
        let has = |l: &Labeled, list: &[Labeled]| l.group.as_deref() != Some(g) || list.contains(l);
        c.phones.iter().all(|l| has(l, &m.phones))
            && c.emails.iter().all(|l| has(l, &m.emails))
            && c.urls.iter().all(|l| has(l, &m.urls))
            && c.addresses
                .iter()
                .all(|a| a.group.as_deref() != Some(g) || m.addresses.contains(a))
            && c.extras
                .iter()
                .all(|x| x.group.as_deref() != Some(g) || m.extras.contains(x))
    };
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    for g in &ours {
        if !taken.contains(g) || in_m(g) {
            continue;
        }
        let new = (1..)
            .map(|n| format!("item{n}"))
            .find(|n| !taken.contains(n) && !ours.contains(n))
            .unwrap();
        taken.insert(new.clone());
        renamed.insert(g.clone(), new);
    }
    let rename = |g: &mut Option<String>| {
        if let Some(new) = g.as_ref().and_then(|g| renamed.get(g)) {
            *g = Some(new.clone());
        }
    };
    let mut c = c.clone();
    for l in c.phones.iter_mut().chain(&mut c.emails).chain(&mut c.urls) {
        rename(&mut l.group);
    }
    for a in &mut c.addresses {
        rename(&mut a.group);
    }
    for x in &mut c.extras {
        rename(&mut x.group);
    }
    c
}

/// What a merge did, kept until the originals leave the bin, so that it can be undone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRecord {
    pub merged: Uuid,
    pub originals: Vec<Uuid>,
    pub at: i64,
}

pub struct ContactsStore {
    root: PathBuf,
}

impl ContactsStore {
    pub fn open(root: &Path) -> io::Result<ContactsStore> {
        fs::create_dir_all(root.join("deleted"))?;
        fs::create_dir_all(root.join("merges"))?;
        Ok(ContactsStore {
            root: root.to_path_buf(),
        })
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }
    fn bin_path(&self, id: Uuid) -> PathBuf {
        self.root.join("deleted").join(format!("{id}.json"))
    }
    fn merge_path(&self, merged: Uuid) -> PathBuf {
        self.root.join("merges").join(format!("{merged}.json"))
    }

    fn read(path: &Path) -> io::Result<Contact> {
        serde_json::from_slice(&fs::read(path)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Everyone, by name. A file that can't be read, or that names someone else, is left out.
    pub fn list(&self) -> io::Result<Vec<Contact>> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.root)?.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(id) = p
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                continue;
            };
            match Self::read(&p) {
                Ok(c) if c.id == id => out.push(c),
                _ => continue,
            }
        }
        out.sort_by_cached_key(|c| {
            let name = fold(&c.display_name());
            // People with no name at all go last.
            (name.is_empty(), name, c.id)
        });
        Ok(out)
    }

    pub fn get(&self, id: Uuid) -> io::Result<Contact> {
        Self::read(&self.path(id))
    }

    pub fn save(&self, c: &Contact) -> Result<(), ContactsError> {
        self.save_unsynced(c)?;
        Ok(sync_dir(&self.root)?)
    }

    fn save_unsynced(&self, c: &Contact) -> Result<(), ContactsError> {
        Ok(write_unsynced(&self.path(c.id), &to_keep(c)?)?)
    }

    /// Reads a `.vcf` file and saves everyone in it as new people, but nobody who is here
    /// already, the same in every detail: a file that is read twice adds nothing.
    pub fn import_vcf(&self, bytes: &[u8], now: i64) -> io::Result<Imported> {
        let mut found = self.find_new()?;
        found.read(bytes, now);
        let mut done = self.add_new(&found.people)?;
        done.already += found.already;
        done.skipped += found.skipped;
        Ok(done)
    }

    /// For reading files and seeing who in them isn't here yet. Nothing is saved.
    pub fn find_new(&self) -> io::Result<Found> {
        Ok(Found {
            here: self.all_details()?,
            people: Vec::new(),
            already: 0,
            skipped: 0,
        })
    }

    fn all_details(&self) -> io::Result<HashSet<u64>> {
        Ok(self.list()?.iter().map(Contact::details).collect())
    }

    /// Saves `people`, but nobody who came in since they were found.
    pub fn add_new(&self, people: &[Contact]) -> io::Result<Imported> {
        let mut here = self.all_details()?;
        let mut done = Imported::default();
        for c in people {
            if !here.insert(c.details()) {
                done.already += 1;
                continue;
            }
            match self.save_unsynced(c) {
                Ok(()) => done.added.push(c.id),
                Err(ContactsError::TooBig) => done.skipped += 1,
                Err(ContactsError::Io(e)) => {
                    done.stopped = Some(e.kind());
                    break;
                }
            }
        }
        if !done.added.is_empty()
            && let Err(e) = sync_dir(&self.root)
        {
            done.stopped.get_or_insert(e.kind());
        }
        Ok(done)
    }

    /// Moves the person to `deleted/`; the bin clock starts now.
    pub fn delete(&self, id: Uuid) -> io::Result<()> {
        self.bin(id)?;
        self.sync_bin()
    }

    /// Deletes those of `ids` who are still here.
    pub fn delete_all(&self, ids: &[Uuid]) -> io::Result<()> {
        let done = ids.iter().try_for_each(|id| match self.bin(*id) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        });
        done.and(self.sync_bin())
    }

    fn sync_bin(&self) -> io::Result<()> {
        sync_dir(&self.root.join("deleted"))?;
        sync_dir(&self.root)
    }

    fn bin(&self, id: Uuid) -> io::Result<()> {
        let to = self.bin_path(id);
        fs::rename(self.path(id), &to)?;
        // The bin age is the file's modification time, so touch it at deletion.
        fs::OpenOptions::new()
            .write(true)
            .open(&to)?
            .set_modified(std::time::SystemTime::now())
    }

    pub fn restore(&self, id: Uuid) -> io::Result<()> {
        if self.path(id).exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "contact exists",
            ));
        }
        fs::rename(self.bin_path(id), self.path(id))?;
        sync_dir(&self.root)
    }

    /// Saves one person made of `ids` (see [`merged`]) and moves the originals to the bin.
    /// [`ContactsStore::unmerge`] undoes it. One that fails changes nothing.
    pub fn merge(&self, ids: &[Uuid], now: i64) -> Result<Contact, ContactsError> {
        let mut unique: Vec<Uuid> = Vec::new();
        for id in ids {
            if !unique.contains(id) {
                unique.push(*id);
            }
        }
        if unique.len() < 2 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a merge needs two people or more",
            )
            .into());
        }
        let people = unique
            .iter()
            .map(|id| self.get(*id))
            .collect::<io::Result<Vec<_>>>()?;
        let m = merged(&people, now);
        let done = self.replace(&unique, &m, now);
        if done.is_err() {
            self.put_back(&unique, m.id);
        }
        done.map(|()| m)
    }

    fn replace(&self, originals: &[Uuid], m: &Contact, now: i64) -> Result<(), ContactsError> {
        let record = MergeRecord {
            merged: m.id,
            originals: originals.to_vec(),
            at: now,
        };
        let bytes = serde_json::to_vec(&record).map_err(io::Error::other)?;
        write_atomic(&self.merge_path(m.id), &bytes)?;
        self.save(m)?;
        for id in originals {
            self.bin(*id)?;
        }
        Ok(self.sync_bin()?)
    }

    /// After a merge that failed. The merged person goes only once every original is back.
    fn put_back(&self, originals: &[Uuid], merged: Uuid) {
        for id in originals {
            if !self.path(*id).exists() {
                let _ = fs::rename(self.bin_path(*id), self.path(*id));
            }
        }
        if sync_dir(&self.root).is_ok() && originals.iter().all(|id| self.get(*id).is_ok()) {
            let _ = fs::remove_file(self.path(merged));
            let _ = fs::remove_file(self.merge_path(merged));
        }
    }

    /// Puts back the people a merge was made of, and moves the merged person to the bin
    /// (changes made to it since are kept there). Fails, changing nothing, if an original
    /// has left the bin.
    pub fn unmerge(&self, merged: Uuid) -> io::Result<Vec<Uuid>> {
        let record: MergeRecord = serde_json::from_slice(&fs::read(self.merge_path(merged))?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        for id in &record.originals {
            if !self.bin_path(*id).exists() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "a person from this merge is no longer in the bin",
                ));
            }
            if self.path(*id).exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "a person from this merge is back already",
                ));
            }
        }
        for id in &record.originals {
            self.restore(*id)?;
        }
        if self.path(merged).exists() {
            self.delete(merged)?;
        }
        fs::remove_file(self.merge_path(merged))?;
        sync_dir(&self.root.join("merges"))?;
        Ok(record.originals)
    }

    /// Removes bin entries deleted more than 30 days before `now`, and merges that can't be
    /// undone any more. Returns how many people were removed.
    pub fn purge_deleted(&self, now: i64) -> usize {
        let old = |e: &fs::DirEntry| {
            e.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .is_some_and(|d| now - d.as_secs() as i64 > BIN_DAYS * 86_400)
        };
        let mut n = 0;
        if let Ok(rd) = fs::read_dir(self.root.join("deleted")) {
            for e in rd.flatten() {
                if old(&e) && fs::remove_file(e.path()).is_ok() {
                    n += 1;
                }
            }
        }
        if let Ok(rd) = fs::read_dir(self.root.join("merges")) {
            for e in rd.flatten() {
                let record: Option<MergeRecord> = fs::read(e.path())
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok());
                let gone = record
                    .is_none_or(|r| r.originals.iter().any(|id| !self.bin_path(*id).exists()));
                if gone {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        n
    }
}

/// A person as they are kept on the disk.
fn to_keep(c: &Contact) -> Result<Vec<u8>, ContactsError> {
    let bytes = serde_json::to_vec(c).map_err(io::Error::other)?;
    if bytes.len() > MAX_CONTACT_BYTES {
        return Err(ContactsError::TooBig);
    }
    Ok(bytes)
}

/// Who [`ContactsStore::find_new`] found in the files read so far.
#[derive(Debug)]
pub struct Found {
    /// Everyone who is here or was found, by their details.
    here: HashSet<u64>,
    /// Who isn't here yet, in the files' order.
    pub people: Vec<Contact>,
    /// Who is here already, or was in an earlier file too.
    pub already: usize,
    /// Cards that couldn't be read, or are too big to keep.
    pub skipped: usize,
}

impl Found {
    /// Reads one more `.vcf` file.
    pub fn read(&mut self, bytes: &[u8], now: i64) {
        let read = crate::vcard::read(bytes, now);
        self.skipped += read.skipped;
        for c in read.people {
            if self.here.contains(&c.details()) {
                self.already += 1;
            } else if to_keep(&c).is_err() {
                self.skipped += 1;
            } else {
                self.here.insert(c.details());
                self.people.push(c);
            }
        }
    }
}

/// What [`ContactsStore::import_vcf`] or [`ContactsStore::add_new`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: Vec<Uuid>,
    /// Who was here already.
    pub already: usize,
    /// Cards that couldn't be read, or were too big to keep.
    pub skipped: usize,
    /// Why the rest wasn't saved, when the disk stopped it half-way.
    pub stopped: Option<io::ErrorKind>,
}
