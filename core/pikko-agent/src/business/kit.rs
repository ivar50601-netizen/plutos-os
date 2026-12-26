//! Starter kits: data files we write (`data/kits/*.toml`), built into agentd.
//! A page can pick one and fill in the business's details; it can never add
//! to a kit, give a job more rights, or bring a kit of its own.

use pikko_ipc::JobSpec;

/// A kit, as checked when it loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kit {
    pub id: String,
    pub name: String,
    /// What the business does, for "a starter kit for …".
    pub described: String,
    /// Words that point to this kind of business, lower case.
    pub words: Vec<String>,
    pub templates: Vec<KitTemplate>,
    /// Offered from slice 2.
    pub apps: Vec<KitApp>,
    /// Offered from slice 2. Each says what it looks at and carries no grant.
    pub jobs: Vec<JobSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitTemplate {
    /// One of [`TEMPLATES`].
    pub template: String,
    /// The made file's title and name.
    pub title: String,
    /// True when the business's name, address, phone and email go in.
    #[serde(default)]
    pub fill: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitApp {
    pub name: String,
    pub describe: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct KitError(pub String);

/// The templates a kit may name (`generate::templates::named`).
pub const TEMPLATES: &[&str] = &["invoice", "letter", "timetable", "budget", "report"];

const BUILT_IN: &[&str] = &[
    include_str!("../../data/kits/tutoring.toml"),
    include_str!("../../data/kits/freelance.toml"),
];

const MAX_TEXT: usize = 200;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KitFile {
    id: String,
    name: String,
    described: String,
    words: Vec<String>,
    templates: Vec<KitTemplate>,
    #[serde(default)]
    apps: Vec<KitApp>,
    #[serde(default)]
    jobs: Vec<KitJob>,
}

/// A job as a kit file writes it: a [`JobSpec`] with no grant field, so a
/// kit can never hand out a run grant.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KitJob {
    name: String,
    what: String,
    schedule: pikko_ipc::JobSchedule,
    #[serde(default)]
    looks_at: Vec<pikko_ipc::Scope>,
    #[serde(default)]
    does: String,
    #[serde(default)]
    asks_first: Vec<String>,
    #[serde(default)]
    never: Vec<String>,
}

fn bad(why: impl Into<String>) -> KitError {
    KitError(why.into())
}

fn short(what: &str, s: &str) -> Result<(), KitError> {
    if s.trim().is_empty() || s.chars().count() > MAX_TEXT || s.chars().any(char::is_control) {
        return Err(bad(format!("{what} must be one short line")));
    }
    Ok(())
}

pub fn parse_kit(toml: &str) -> Result<Kit, KitError> {
    let f: KitFile = toml::from_str(toml).map_err(|e| bad(format!("kit file: {e}")))?;
    let id_ok = !f.id.is_empty()
        && f.id.len() <= 32
        && f.id.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    if !id_ok {
        return Err(bad("a kit's id is lower-case letters"));
    }
    short("name", &f.name)?;
    short("described", &f.described)?;
    if f.words.is_empty() {
        return Err(bad("a kit needs words to be found by"));
    }
    for w in &f.words {
        short("a word", w)?;
    }
    if f.templates.is_empty() {
        return Err(bad("a kit needs at least one template"));
    }
    for t in &f.templates {
        if !TEMPLATES.contains(&t.template.as_str()) {
            return Err(bad(format!("no template called {}", t.template)));
        }
        short("a template's title", &t.title)?;
    }
    for a in &f.apps {
        short("an app's name", &a.name)?;
        short("an app's description", &a.describe)?;
    }
    let mut jobs = Vec::new();
    for j in f.jobs {
        short("a job's name", &j.name)?;
        short("what a job does", &j.what)?;
        if j.looks_at.is_empty() {
            return Err(bad(format!("the job {} must say what it looks at", j.name)));
        }
        jobs.push(JobSpec {
            name: j.name,
            what: j.what,
            schedule: j.schedule,
            looks_at: j.looks_at,
            does: j.does,
            asks_first: j.asks_first,
            never: j.never,
            grant: None,
        });
    }
    Ok(Kit {
        id: f.id,
        name: f.name,
        described: f.described,
        words: f.words.iter().map(|w| w.to_lowercase()).collect(),
        templates: f.templates,
        apps: f.apps,
        jobs,
    })
}

pub fn builtin_kits() -> &'static [Kit] {
    static KITS: std::sync::OnceLock<Vec<Kit>> = std::sync::OnceLock::new();
    KITS.get_or_init(|| {
        BUILT_IN
            .iter()
            .map(|t| parse_kit(t).expect("a built-in kit is valid"))
            .collect()
    })
}

/// How many of `kit`'s words appear in `text` as whole words.
fn score(kit: &Kit, text: &str) -> usize {
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|w| !w.is_empty())
        .collect();
    let joined = format!(" {} ", words.join(" "));
    kit.words
        .iter()
        .filter(|w| joined.contains(&format!(" {w} ")))
        .count()
}

pub fn kit_by_id(id: &str) -> Option<&'static Kit> {
    builtin_kits().iter().find(|k| k.id == id)
}

/// The kit whose words appear most in `text`, with at least `min` different
/// words; none when no kit has that many or two kits tie.
pub fn match_kit(text: &str, min: usize) -> Option<&'static Kit> {
    let text = text.to_lowercase();
    let mut scored: Vec<(usize, &Kit)> = builtin_kits()
        .iter()
        .map(|k| (score(k, &text), k))
        .filter(|(n, _)| *n >= min.max(1))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    match scored.as_slice() {
        [] => None,
        [(_, k)] => Some(*k),
        [(a, k), (b, _), ..] => (a > b).then_some(*k),
    }
}
