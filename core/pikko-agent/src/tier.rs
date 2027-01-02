//! Permission tiers and the policy that maps actions to them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use pikko_ipc::Tier;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PolicyError {
    #[error("That setting is always left to you, so it can't be changed: {0}")]
    UserOnly(String),
    #[error("I couldn't read the permissions file: {0}")]
    Parse(String),
    #[error("{}", unknown_words(.name, .suggestion.as_deref()))]
    Unknown {
        name: String,
        suggestion: Option<String>,
    },
}

fn unknown_words(name: &str, suggestion: Option<&str>) -> String {
    match suggestion {
        Some(s) => format!(
            "I don't know an action called \"{name}\", so I didn't save it. Did you mean \"{s}\"?"
        ),
        None => format!(
            "I don't know an action called \"{name}\", so I didn't save it. \"pikko tiers\" lists the names I know."
        ),
    }
}

/// Built-in defaults. Matching is by exact name, then the longest `prefix.*`.
const DEFAULTS: &[(&str, Tier)] = &[
    // User only: never done by the assistant.
    ("auth.*", Tier::UserOnly),
    ("payment.*", Tier::UserOnly),
    ("account.signin", Tier::UserOnly),
    ("disk.encryption", Tier::UserOnly),
    // Just does it.
    ("audio.*", Tier::JustDoesIt),
    ("display.*", Tier::JustDoesIt),
    ("network.wifi.*", Tier::JustDoesIt),
    ("bluetooth.*", Tier::JustDoesIt),
    ("text.size", Tier::JustDoesIt),
    ("printers.*", Tier::JustDoesIt),
    ("media.*", Tier::JustDoesIt),
    ("music.play_mix", Tier::JustDoesIt),
    ("clock.*", Tier::JustDoesIt),
    ("docs.create", Tier::JustDoesIt),
    ("docs.rewrite", Tier::JustDoesIt),
    ("docs.export", Tier::JustDoesIt),
    // Going back to a kept version of a made app takes nothing away.
    ("apps.revert", Tier::JustDoesIt),
    ("files.find", Tier::JustDoesIt),
    // Named actions on screen (Task 17), by risk: the higher of the app's
    // and Plutos's own reading of its words.
    ("screen.read", Tier::JustDoesIt),
    ("screen.change", Tier::JustDoesIt),
    // Asks first.
    // Agent mode's file tools. Deleting always asks; the others ask until the
    // run grant lets a job's reversible changes run on their own.
    ("files.write", Tier::AsksFirst),
    ("files.move", Tier::AsksFirst),
    ("files.delete", Tier::AsksFirst),
    ("storage.delete", Tier::AsksFirst),
    ("storage.purge", Tier::AsksFirst),
    ("apps.install", Tier::AsksFirst),
    ("apps.update", Tier::AsksFirst),
    ("apps.remove", Tier::AsksFirst),
    ("apps.uninstall", Tier::AsksFirst),
    ("apps.make", Tier::AsksFirst),
    ("apps.change", Tier::AsksFirst),
    ("apps.remove_made", Tier::AsksFirst),
    ("network.disconnect", Tier::AsksFirst),
    ("online.send", Tier::AsksFirst),
    ("screen.send", Tier::AsksFirst),
    ("screen.delete", Tier::AsksFirst),
    ("screen.spend", Tier::AsksFirst),
    // Connectors (SPEC-0033): every call to another service asks, whatever
    // the server says about its tools. `connector.<id>.read`, `.change`,
    // `.send`, `.delete`; paying is `payment.connector.<id>` (User only).
    ("connector.*", Tier::AsksFirst),
];

/// The stricter of two tiers: `UserOnly`, then `Off`, then `AsksFirst`, then `JustDoesIt`.
pub fn stricter(a: Tier, b: Tier) -> Tier {
    fn rank(t: Tier) -> u8 {
        match t {
            Tier::JustDoesIt => 0,
            Tier::AsksFirst => 1,
            Tier::Off => 2,
            Tier::UserOnly => 3,
        }
    }
    if rank(b) > rank(a) { b } else { a }
}

/// Exact names beat any pattern; longer `prefix.*` patterns beat shorter ones.
fn specificity(pattern: &str) -> usize {
    if pattern.ends_with(".*") {
        pattern.matches('.').count()
    } else {
        100
    }
}

fn matches(pattern: &str, action: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(prefix) => action.starts_with(prefix) && action[prefix.len()..].starts_with('.'),
        None => pattern == action,
    }
}

/// The most specific of `entries` that covers `action`, with its specificity.
fn most_specific<'a>(
    entries: impl Iterator<Item = (&'a str, Tier)>,
    action: &str,
) -> Option<(usize, Tier)> {
    entries
        .filter(|(p, _)| matches(p, action))
        .max_by_key(|(p, _)| specificity(p))
        .map(|(p, t)| (specificity(p), t))
}

fn default_tier(action: &str) -> Option<Tier> {
    DEFAULTS
        .iter()
        .filter(|(p, _)| matches(p, action))
        .max_by_key(|(p, _)| specificity(p))
        .map(|(_, t)| *t)
}

/// Edit distance, counting a swap of two neighbouring letters as one slip.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }
    d[a.len()][b.len()]
}

/// How far a typed name may be from a known one and still count as a slip.
fn close_enough(name: &str, dist: usize) -> bool {
    dist <= 2 || (dist == 3 && name.chars().count() >= 12)
}

/// The names `Policy::set` accepts: every built-in entry, every action
/// `extra` lists (the registered tools), a `family.*` wildcard when some known
/// name is in that family, and any name a built-in wildcard covers, unless it
/// is a near miss of a known exact name.
fn check_name(action: &str, extra: &[&str]) -> Result<(), PolicyError> {
    let known: Vec<&str> = DEFAULTS
        .iter()
        .map(|(p, _)| *p)
        .chain(extra.iter().copied())
        .collect();
    let exact = |n: &str| known.contains(&n);
    let family_known = |prefix: &str| {
        !prefix.is_empty()
            && !prefix.contains('*')
            && known
                .iter()
                .any(|k| k.starts_with(prefix) && k[prefix.len()..].starts_with('.'))
    };
    let valid = |n: &str| -> bool {
        if n.is_empty() || n.chars().any(char::is_whitespace) {
            return false;
        }
        if exact(n) {
            return true;
        }
        match n.strip_suffix(".*") {
            Some(prefix) => family_known(prefix),
            None => {
                !n.contains('*')
                    && n.split('.').all(|part| !part.is_empty())
                    && DEFAULTS
                        .iter()
                        .any(|(p, _)| p.ends_with(".*") && matches(p, n))
            }
        }
    };
    // The closest known name, for "did you mean".
    let suggest = || -> Option<String> {
        // No action name is this long, and comparing costs time.
        if action.chars().count() > 64 {
            return None;
        }
        let mut candidates: Vec<String> = known.iter().map(|k| k.to_string()).collect();
        // A slip in the family part: try each known family with the rest kept.
        if let Some((family, rest)) = action.split_once('.') {
            let mut families: Vec<&str> = known
                .iter()
                .filter_map(|k| k.split_once('.').map(|(f, _)| f))
                .collect();
            families.sort_unstable();
            families.dedup();
            for f in families {
                if f != family {
                    candidates.push(format!("{f}.{rest}"));
                }
            }
        }
        candidates
            .into_iter()
            .filter(|c| c != action && valid(c))
            .map(|c| (distance(action, &c), c))
            .filter(|(d, _)| close_enough(action, *d))
            .min()
            .map(|(_, c)| c)
    };
    let refuse = || PolicyError::Unknown {
        name: action.to_string(),
        suggestion: suggest(),
    };
    if exact(action) {
        return Ok(());
    }
    if !valid(action) {
        return Err(refuse());
    }
    // Covered by a family wildcard, but one slip away from a real action:
    // almost certainly a typo for it.
    if !action.ends_with(".*") && action.chars().count() <= 64 {
        let near = known
            .iter()
            .filter(|k| !k.ends_with(".*"))
            .any(|k| distance(action, k) <= 2);
        if near {
            return Err(refuse());
        }
    }
    Ok(())
}

/// Actions that change or remove things must never run without asking.
fn must_ask(action: &str) -> bool {
    // Every kept version of a made app stays, so going back to one may just happen.
    (["storage.", "apps.", "online."]
        .iter()
        .any(|p| action.starts_with(p))
        && action != "apps.revert")
        || ALWAYS_ASK.contains(&action)
        // What reaches another service can't be taken back here.
        || action.starts_with("connector.")
}

/// Single actions held to "asks first" (the families above are held whole).
/// A file that runs by itself at sign-in, and sending, deleting and spending
/// on screen, can't be taken back.
const ALWAYS_ASK: [&str; 6] = [
    "network.disconnect",
    "files.delete",
    crate::tools::files_write::SIGN_IN_ACTION,
    "screen.send",
    "screen.delete",
    "screen.spend",
];

/// True for an action (or a `family.*` name) that is held to "asks first"
/// whatever is chosen, so a request to let it "just do it" can be answered
/// honestly.
pub fn always_asks(action: &str) -> bool {
    if must_ask(action) {
        return true;
    }
    // `screen.*` covers screen.send, which is held, whatever else it covers.
    action
        .strip_suffix('*')
        .is_some_and(|family| ALWAYS_ASK.iter().any(|a| a.starts_with(family)))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PolicyFile {
    #[serde(default)]
    safe_mode: bool,
    #[serde(default)]
    tiers: BTreeMap<String, Tier>,
}

#[derive(Debug, Clone)]
pub struct Policy {
    overrides: BTreeMap<String, Tier>,
    /// Set when the settings file was damaged and no good copy existed:
    /// nothing runs without asking until the user saves settings again.
    safe_mode: bool,
}

impl Policy {
    pub fn defaults() -> Policy {
        Policy {
            overrides: BTreeMap::new(),
            safe_mode: false,
        }
    }

    pub fn tier_for(&self, action: &str) -> Tier {
        // User-only actions can never be moved, whatever the overrides say.
        if default_tier(action) == Some(Tier::UserOnly) {
            return Tier::UserOnly;
        }
        let built_in = most_specific(DEFAULTS.iter().map(|(p, t)| (*p, *t)), action);
        let chosen = most_specific(self.overrides.iter().map(|(p, t)| (p.as_str(), *t)), action);
        let tier = match (built_in, chosen) {
            (None, None) => Tier::AsksFirst,
            (Some((_, b)), None) => b,
            (None, Some((_, u))) => u,
            // The user's choice wins over a built-in entry that is no more
            // specific than it.
            (Some((bs, _)), Some((us, u))) if us >= bs => u,
            // A choice for a whole family covers every action in it: it may
            // hold a more specific built-in entry back (turn it off, or make it
            // ask), never let it do more.
            (Some((_, b)), Some((_, u))) => stricter(b, u),
        };
        if tier == Tier::JustDoesIt && (self.safe_mode || must_ask(action)) {
            Tier::AsksFirst
        } else {
            tier
        }
    }

    /// Sets one action's tier. A name that isn't a built-in action, a
    /// wildcard over known actions, or already in the user's settings is
    /// refused, with the closest known name when there is one.
    pub fn set(&mut self, action: &str, tier: Tier) -> Result<(), PolicyError> {
        self.set_known(action, tier, &[])
    }

    /// Like [`set`](Self::set), also knowing the `actions` of the registered tools.
    pub fn set_known(
        &mut self,
        action: &str,
        tier: Tier,
        actions: &[&str],
    ) -> Result<(), PolicyError> {
        if tier == Tier::UserOnly || default_tier(action) == Some(Tier::UserOnly) {
            return Err(PolicyError::UserOnly(action.to_string()));
        }
        // A name already saved stays changeable, even one from an older file.
        if !self.overrides.contains_key(action) {
            check_name(action, actions)?;
        }
        self.insert(action, tier)
    }

    /// Stores a tier without checking the name: settings files saved before
    /// names were checked must keep loading.
    fn insert(&mut self, action: &str, tier: Tier) -> Result<(), PolicyError> {
        if tier == Tier::UserOnly || default_tier(action) == Some(Tier::UserOnly) {
            return Err(PolicyError::UserOnly(action.to_string()));
        }
        let tier = if tier == Tier::JustDoesIt && must_ask(action) {
            Tier::AsksFirst
        } else {
            tier
        };
        self.overrides.insert(action.to_string(), tier);
        Ok(())
    }

    /// True while settings are being held back after damage; only the user's
    /// confirmation (`clear_safe_mode`) ends it.
    pub fn is_safe_mode(&self) -> bool {
        self.safe_mode
    }

    pub fn clear_safe_mode(&mut self) {
        self.safe_mode = false;
    }

    /// Reads the user's file entry by entry. A bad entry is skipped (and
    /// mentioned on stderr) and never costs the user their other settings.
    pub fn from_toml(text: &str) -> Result<Policy, PolicyError> {
        let doc: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| PolicyError::Parse(e.to_string()))?;
        let mut policy = Policy::defaults();
        policy.safe_mode = doc
            .get("safe_mode")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let Some(tiers) = doc.get("tiers").and_then(|t| t.as_table()) else {
            return Ok(policy);
        };
        for (action, value) in tiers {
            let tier = value.as_str().and_then(|s| {
                serde_json::from_value::<Tier>(serde_json::Value::String(s.to_string())).ok()
            });
            match tier {
                Some(t) => {
                    if policy.insert(action, t).is_err() {
                        eprintln!("Skipping the permission for {action}: it can't be changed.");
                    }
                }
                None => eprintln!("Skipping the permission for {action}: I don't understand it."),
            }
        }
        Ok(policy)
    }

    pub fn to_toml(&self) -> String {
        let file = PolicyFile {
            safe_mode: self.safe_mode,
            tiers: self.overrides.clone(),
        };
        toml::to_string(&file).unwrap_or_default()
    }

    /// Every default action with its current tier, for showing in settings.
    pub fn listing(&self) -> Vec<(String, Tier)> {
        let mut names: Vec<String> = DEFAULTS.iter().map(|(n, _)| n.to_string()).collect();
        for k in self.overrides.keys() {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
        names.sort();
        names
            .into_iter()
            .map(|n| {
                let t = self.tier_for(&n);
                (n, t)
            })
            .collect()
    }
}

/// Loads the user's permission settings. A file damaged by a crash or power cut
/// never silently re-enables actions the user turned off: the last saved copy is
/// used instead, and if there is none, everything asks first until settings are
/// saved again. The returned notice is plain words for the user.
pub fn load_policy(path: &std::path::Path) -> (Policy, Option<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Policy::defaults(), None),
        // Anything else (unreadable bytes, permissions) is damage, not "no file".
        Err(_) => String::new(),
    };
    let readable = path.exists() && std::fs::read_to_string(path).is_ok();
    if readable && let Ok(p) = Policy::from_toml(&text) {
        return (p, None);
    }
    let _ = std::fs::rename(path, sibling(path, "broken"));
    if let Ok(p) = std::fs::read_to_string(sibling(path, "bak"))
        .map_err(|_| ())
        .and_then(|t| Policy::from_toml(&t).map_err(|_| ()))
    {
        // Put the good copy back as the real file, so the next start finds it.
        let _ = save_policy(path, &p);
        return (
            p,
            Some(
                "Your permission settings were damaged, so I restored your last saved settings."
                    .into(),
            ),
        );
    }
    let mut p = Policy::defaults();
    p.safe_mode = true;
    // Remember it on disk, so a restart can't quietly forget it.
    let _ = save_policy(path, &p);
    (p, Some("Your permission settings were damaged and no saved copy exists, so I'll ask before every change until you set them again.".into()))
}

/// Saves settings atomically (write a temporary file, flush, rename) and keeps
/// the previous good file as a backup for [`load_policy`].
pub fn save_policy(path: &std::path::Path, policy: &Policy) -> std::io::Result<()> {
    save_policy_text(path, &policy.to_toml())
}

/// Same as [`save_policy`], for settings already rendered to TOML.
pub fn save_policy_text(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if let Ok(old) = std::fs::read_to_string(path)
        && Policy::from_toml(&old).is_ok()
    {
        std::fs::write(sibling(path, "bak"), old)?;
    }
    crate::text::write_atomic(path, text.as_bytes())
}

fn sibling(path: &std::path::Path, ext: &str) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(ext);
    path.with_file_name(name)
}
