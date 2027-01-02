//! An app's manifest, `app.toml`: who it is, how it starts and which
//! namespaces it asks for. What it asks for is given, or not, by the
//! hand-written table in `pikko-ipc` (see [`crate::rights`]).

use serde::Deserialize;

/// One `app.toml`. Unknown keys are refused.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Reverse-DNS, as `org.pikkoos.Monitor`; also the bus name.
    pub id: String,
    /// The window title and the launcher's name.
    pub name: String,
    /// `pikko-app <command>`.
    pub command: String,
    pub window: Window,
    /// Whether it opens the files and addresses given on its command line.
    #[serde(default)]
    pub targets: bool,
    /// The launcher's categories.
    pub categories: Vec<String>,
    /// The namespaces its backend answers. Left out: one, named after the
    /// command, when the app has a backend; none when it has only a page.
    pub owns: Option<Vec<String>>,
    /// Whether its page publishes its tree over PAP.
    #[serde(default = "yes")]
    pub pap: bool,
    /// `"default"`, or a named exception the host defines.
    #[serde(default = "default_csp")]
    pub csp: String,
    /// Other command names it runs under.
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub framed_pages: bool,
    #[serde(default)]
    pub top_tabs: bool,
    /// The launch flags it takes, each with one value: `"--alarm <id>"`.
    /// Its backend's `parse_launch` reads them.
    #[serde(default)]
    pub flags: Vec<String>,
    /// The launcher's one-line description.
    pub comment: Option<String>,
    /// Words the launcher also finds it by.
    #[serde(default)]
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub width: u32,
    pub height: u32,
}

fn yes() -> bool {
    true
}

fn default_csp() -> String {
    "default".into()
}

/// The words a command can't be: they mean something else to `pikko-app`.
const RESERVED_COMMANDS: [&str; 3] = ["made", "dev", "install"];

const MAX_ID: usize = 100;
const MAX_NAME: usize = 60;
const MAX_NAMESPACE: usize = 32;
const MAX_COMMENT: usize = 120;
const MAX_KEYWORD: usize = 40;
const WINDOW_SIDES: std::ops::RangeInclusive<u32> = 200..=4096;

impl Manifest {
    /// Reads and checks one `app.toml`. Each mistake is one message that
    /// names its field.
    pub fn parse(text: &str) -> Result<Manifest, Vec<String>> {
        let m: Manifest = toml::from_str(text).map_err(|e| vec![e.to_string()])?;
        let errors = m.problems();
        if errors.is_empty() {
            Ok(m)
        } else {
            Err(errors)
        }
    }

    /// The namespaces the app answers: `owns` if written, else the command's
    /// with a backend and none without.
    pub fn owns_resolved(&self, has_backend: bool) -> Vec<String> {
        match &self.owns {
            Some(owns) => owns.clone(),
            None if has_backend => vec![self.command.clone()],
            None => Vec::new(),
        }
    }

    fn problems(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut say = |field: &str, what: String| errors.push(format!("{field}: {what}"));

        if !is_reverse_dns(&self.id) || self.id.len() > MAX_ID {
            say(
                "id",
                format!(
                    "{:?} must be reverse-DNS, like org.example.App, at most {MAX_ID} characters",
                    self.id
                ),
            );
        }
        let name_chars = self.name.chars().count();
        if !(1..=MAX_NAME).contains(&name_chars) || self.name.chars().any(char::is_control) {
            say(
                "name",
                format!("must be 1 to {MAX_NAME} characters, with no control characters"),
            );
        }
        let command_ok = is_command(&self.command);
        if !command_ok {
            say(
                "command",
                format!(
                    "{:?} must be 2 to 31 of a-z, 0-9 and -, start with a letter, and not be made, dev or install",
                    self.command
                ),
            );
        }
        for (i, alias) in self.aliases.iter().enumerate() {
            if !is_command(alias) {
                say(
                    "aliases",
                    format!(
                        "{alias:?} must be 2 to 31 of a-z, 0-9 and -, start with a letter, and not be made, dev or install"
                    ),
                );
            } else if *alias == self.command || self.aliases[..i].contains(alias) {
                say("aliases", format!("{alias:?} is named twice"));
            }
        }
        let Window { width, height } = self.window;
        if !WINDOW_SIDES.contains(&width) || !WINDOW_SIDES.contains(&height) {
            say(
                "window",
                format!("width and height must be 200 to 4096 (got {width} by {height})"),
            );
        }
        match &self.owns {
            Some(owns) => {
                for (i, ns) in owns.iter().enumerate() {
                    if !is_namespace(ns) {
                        say(
                            "owns",
                            format!(
                                "{ns:?} must be up to {MAX_NAMESPACE} of a-z and 0-9 in words joined by _, and not app, pap or one starting app_ or pap_"
                            ),
                        );
                    } else if owns[..i].contains(ns) {
                        say("owns", format!("{ns:?} is named twice"));
                    }
                }
            }
            // The default namespace is the command's, so it must be one.
            None if command_ok && !is_namespace(&self.command) => say(
                "owns",
                format!(
                    "the command {:?} can't be a namespace, so write owns out (owns = [] for none)",
                    self.command
                ),
            ),
            None => {}
        }
        if self.categories.is_empty() {
            say("categories", "must name at least one".into());
        }
        for c in &self.categories {
            if !is_category(c) {
                say(
                    "categories",
                    format!("{c:?} must be letters, digits and -, starting with a letter"),
                );
            }
        }
        if let Some(comment) = &self.comment
            && comment.chars().count() > MAX_COMMENT
        {
            say(
                "comment",
                format!("must be at most {MAX_COMMENT} characters"),
            );
        }
        let mut words: Vec<&str> = Vec::new();
        for flag in &self.flags {
            match flag_word(flag) {
                None => say(
                    "flags",
                    format!(
                        "{flag:?} must be --word <value>: a-z, 0-9 and - in each, starting with a letter"
                    ),
                ),
                Some(word) if HOST_FLAGS.contains(&word) => say(
                    "flags",
                    format!("{word} is the app host's own; pick another word"),
                ),
                Some(word) if words.contains(&word) => {
                    say("flags", format!("{word} is named twice"))
                }
                Some(word) => words.push(word),
            }
        }
        for k in &self.keywords {
            let n = k.chars().count();
            if !(1..=MAX_KEYWORD).contains(&n) || k.contains(';') {
                say(
                    "keywords",
                    format!("{k:?} must be 1 to {MAX_KEYWORD} characters, without ;"),
                );
            }
        }
        errors
    }
}

/// The flags `pikko-app` reads itself, for the apps on its old path.
const HOST_FLAGS: [&str; 3] = ["--place", "--page", "--detail"];

/// `--word <value>`, each `[a-z][a-z0-9-]*`: the flag's word.
fn flag_word(flag: &str) -> Option<&str> {
    let (word, value) = flag.split_once(' ')?;
    let name = word.strip_prefix("--")?;
    let value = value.strip_prefix('<')?.strip_suffix('>')?;
    let ok = |w: &str| {
        let mut chars = w.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    (ok(name) && ok(value)).then_some(word)
}

/// `[A-Za-z][A-Za-z0-9]*`, three or more joined by dots.
fn is_reverse_dns(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    parts.len() >= 3
        && parts.iter().all(|p| {
            let mut chars = p.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric())
        })
}

/// `[a-z][a-z0-9-]{1,30}`, and not one of the reserved words.
fn is_command(word: &str) -> bool {
    let mut chars = word.chars();
    (2..=31).contains(&word.len())
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !RESERVED_COMMANDS.contains(&word)
}

/// `[a-z][a-z0-9]*(_[a-z0-9]+)*`, at most 32, and not the host's (`app`,
/// `pap`, or one starting `app_` or `pap_`).
fn is_namespace(ns: &str) -> bool {
    let mut words = ns.split('_');
    let first_ok = words.next().is_some_and(|w| {
        w.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && w.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    });
    first_ok
        && words.all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
        && ns.len() <= MAX_NAMESPACE
        && !crate::route::is_hosts(ns)
}

/// `[A-Za-z][A-Za-z0-9-]*`.
fn is_category(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}
