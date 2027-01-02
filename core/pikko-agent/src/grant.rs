//! Agent mode, the run grant and the run-or-ask function.
//!
//! A job may carry a grant: folders and kinds of work whose reversible changes
//! run without asking, because the review card is the approval. Everything
//! else asks, as before, and the never list is refused whoever asks. The
//! decision is one pure function, [`run_or_ask`], so the property tests can
//! check it against every combination of facts.

use std::path::{Component, Path, PathBuf};

use pikko_ipc::{RunGrant, Tier};

use crate::tools::files_write::{PROTECTED, RUNS_AT_SIGN_IN, sign_in_places};

/// At most this many folders in one grant.
pub const MAX_FOLDERS: usize = 8;
/// Tool calls one run may make (design 7.2).
pub const MAX_TOOL_CALLS: u32 = 60;
/// Model calls one run may make.
pub const MAX_MODEL_CALLS: u32 = 40;
/// One run may use at most this part of the month's remaining cloud money.
pub const RUN_COST_FRACTION: f64 = 0.1;
/// The kinds of work a grant may name.
pub const KNOWN_APPS: &[&str] = &["files"];

/// Actions the assistant never takes, whoever asks and whatever a file says
/// (design 7.4, items 1 and 4 to 5): secrets and sign-in, payment, its own
/// grant, permissions and settings, the journal, and system-level commands.
const NEVER_PREFIXES: &[&str] = &[
    "auth.",
    "payment.",
    "account.",
    "disk.encryption",
    "keychain.",
    "keyring.",
    "password.",
    "agent.",
    "grant.",
    "permissions.",
    "tiers.",
    "cloud.",
    "device_only.",
    "notify.",
    "notifications.",
    "phone.",
    "pairing.",
    "journal.",
    "approvals.",
    "terminal.sudo",
    "system.",
    "installer.",
];

/// Actions that always wait for an OK, inside a grant too (design 7.3): send,
/// pay, delete, submit, install or remove an app, change Plutos's settings.
const ASK_PREFIXES: &[&str] = &[
    "files.delete",
    "files.startup",
    "storage.",
    "apps.",
    "online.",
    "network.disconnect",
    "email.send",
    "calendar.delete",
    "form.",
    "settings.",
];

/// True for an action the never list names.
pub fn never_action(action: &str) -> bool {
    NEVER_PREFIXES.iter().any(|p| action.starts_with(p))
}

/// True for an action that always asks, even inside a grant.
pub fn asks_always(action: &str) -> bool {
    ASK_PREFIXES.iter().any(|p| action.starts_with(p))
}

/// What the executor knows about one call when it decides.
#[derive(Debug, Clone, Default)]
pub struct CallFacts<'a> {
    pub action: &'a str,
    /// The tier the person's settings give the action.
    pub tier: Tier,
    pub read_only: bool,
    pub irreversible: bool,
    /// The change journal keeps it and can put it back.
    pub journaled: bool,
    /// Every place the call names is inside the grant (false when the tool
    /// cannot say where it works).
    pub in_grant: bool,
    /// The grant names this kind of work and has not run out.
    pub app_allowed: bool,
    pub safe_mode: bool,
    /// The turn has read text from outside. It changes nothing here: the
    /// grant is the limit, so what was read can never widen it.
    pub tainted: bool,
    /// The call names a place that is never touched.
    pub never_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Run,
    Ask,
    Refuse(&'static str),
}

/// Runs, asks, or refuses one call of a run that has a grant.
pub fn run_or_ask(f: &CallFacts) -> Decision {
    if never_action(f.action) || f.never_target {
        return Decision::Refuse("That is something I never do.");
    }
    match f.tier {
        Tier::UserOnly => return Decision::Refuse("That's something only you can do, so I won't."),
        Tier::Off => return Decision::Refuse("That's turned off in your settings."),
        Tier::JustDoesIt | Tier::AsksFirst => {}
    }
    // Reading changes nothing, so it is never held.
    if f.read_only {
        return Decision::Run;
    }
    if f.safe_mode
        || f.irreversible
        || !f.journaled
        || !f.in_grant
        || !f.app_allowed
        || asks_always(f.action)
    {
        return Decision::Ask;
    }
    Decision::Run
}

fn no_control(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}

/// Checks a grant when a job is made, in plain words.
pub fn validate_grant(g: &RunGrant) -> Result<RunGrant, String> {
    if g.folders.len() > MAX_FOLDERS {
        return Err(format!("A job may use at most {MAX_FOLDERS} folders."));
    }
    let mut folders = Vec::new();
    for f in &g.folders {
        if !no_control(f) {
            return Err("I couldn't read one of the folders.".into());
        }
        let rel = match f.strip_prefix("~/") {
            Some(r) if !r.trim_matches('/').is_empty() => r,
            _ => {
                return Err(
                    "A folder must be inside your home folder, like ~/Downloads. The whole home folder is too broad."
                        .into(),
                );
            }
        };
        let path = Path::new(rel);
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err("A folder can't contain \"..\" or start with a slash.".into());
        }
        let top = rel.trim_matches('/');
        let protected = top == "Library"
            || top.starts_with("Library/")
            || top == ".config"
            || top == ".local"
            || PROTECTED
                .iter()
                .any(|p| top == *p || top.starts_with(&format!("{p}/")));
        if protected || top.starts_with(".config/pikko") || top.starts_with(".local/share/pikko") {
            return Err("That folder is one of the places I never touch.".into());
        }
        if RUNS_AT_SIGN_IN
            .iter()
            .any(|p| top == *p || top.starts_with(&format!("{p}/")))
        {
            return Err(
                "Things in that folder run by themselves when you sign in, so I always ask before changing them."
                    .into(),
            );
        }
        if !folders.contains(f) {
            folders.push(f.clone());
        }
    }
    let mut apps = Vec::new();
    for a in &g.apps {
        if !KNOWN_APPS.contains(&a.as_str()) {
            return Err(format!("I don't know the kind of work \"{a}\"."));
        }
        if !apps.contains(a) {
            apps.push(a.clone());
        }
    }
    Ok(RunGrant {
        folders,
        apps,
        expires_unix: g.expires_unix,
    })
}

/// Where a path stands against a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Inside,
    Outside,
    /// A place nothing touches: keys, system folders, Plutos's own folders.
    Never,
}

/// A grant in force for the run being made: the folders resolved on this
/// computer, the kinds of work, and when it ends.
#[derive(Debug, Clone)]
pub struct ActiveGrant {
    roots: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    /// Places whose files run at sign-in: never inside the grant, so a
    /// change there always asks.
    sign_in: Vec<PathBuf>,
    home: PathBuf,
    apps: Vec<String>,
    expires_unix: Option<u64>,
    ended: bool,
}

const SYSTEM_DIRS: &[&str] = &[
    "/etc", "/usr", "/bin", "/sbin", "/boot", "/dev", "/proc", "/sys", "/System", "/Library",
];

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

impl ActiveGrant {
    /// Resolves `spec` for `home`. A folder that is not valid is dropped, so
    /// a damaged grant only ever covers less. `start_unix` is the time the
    /// run began; a grant already out of time covers nothing.
    pub fn new(spec: &RunGrant, home: &Path, journal: &Path, start_unix: i64) -> ActiveGrant {
        let home = canon(home);
        let roots = spec
            .folders
            .iter()
            .filter_map(|f| {
                let ok = validate_grant(&RunGrant {
                    folders: vec![f.clone()],
                    apps: vec![],
                    expires_unix: None,
                })
                .is_ok();
                let rel = f.strip_prefix("~/")?;
                ok.then(|| canon(&home.join(rel)))
            })
            .collect();
        let mut protected: Vec<PathBuf> = PROTECTED.iter().map(|p| home.join(p)).collect();
        protected.push(canon(journal));
        ActiveGrant {
            roots,
            protected,
            sign_in: sign_in_places(&home),
            home,
            apps: spec.apps.clone(),
            expires_unix: spec.expires_unix,
            ended: spec
                .expires_unix
                .is_some_and(|e| i64::try_from(e).unwrap_or(i64::MAX) <= start_unix),
        }
    }

    /// True once the grant's time is up.
    pub fn expired(&self) -> bool {
        self.ended
            || self.expires_unix.is_some_and(|e| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                e <= now
            })
    }

    /// True when the grant names this tool's kind of work (the part of the
    /// name before the dot) and has not run out.
    pub fn allows_tool(&self, tool: &str) -> bool {
        let kind = tool.split('.').next().unwrap_or_default();
        !self.expired() && self.apps.iter().any(|a| a == kind)
    }

    /// Where `raw` (a path as the model gave it) stands. Links are followed
    /// before the decision, so a link cannot carry a change out.
    pub fn place(&self, raw: &str) -> Place {
        if !no_control(raw) {
            return Place::Outside;
        }
        let p = match raw.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(raw),
        };
        if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Place::Outside;
        }
        // The real place: the whole path if it exists, else the nearest
        // folder that does, with the rest put back on.
        let mut tail = Vec::new();
        let mut cur = p.as_path();
        let real = loop {
            if let Ok(r) = cur.canonicalize() {
                break tail.iter().rev().fold(r, |acc: PathBuf, n| acc.join(n));
            }
            match (cur.parent(), cur.file_name()) {
                (Some(parent), Some(name)) => {
                    tail.push(name.to_owned());
                    cur = parent;
                }
                _ => return Place::Outside,
            }
        };
        if self.protected.iter().any(|x| real.starts_with(x))
            || SYSTEM_DIRS.iter().any(|d| real.starts_with(d))
        {
            return Place::Never;
        }
        if self.sign_in.iter().any(|x| real.starts_with(x)) {
            return Place::Outside;
        }
        if self.roots.iter().any(|r| real.starts_with(r)) {
            Place::Inside
        } else {
            Place::Outside
        }
    }

    /// The place of a whole call: the worst of its paths. No paths at all
    /// counts as outside, since nothing says where the call works.
    pub fn place_of_all(&self, paths: &[String]) -> Place {
        if paths.is_empty() {
            return Place::Outside;
        }
        let mut worst = Place::Inside;
        for p in paths {
            match self.place(p) {
                Place::Never => return Place::Never,
                Place::Outside => worst = Place::Outside,
                Place::Inside => {}
            }
        }
        worst
    }
}

tokio::task_local! {
    /// The grant of the run being made, if any (set around a job's run).
    pub static ACTIVE: ActiveGrant;
}

/// The grant of the run this task is part of, if it has one.
pub fn active() -> Option<ActiveGrant> {
    ACTIVE.try_with(Clone::clone).ok()
}
