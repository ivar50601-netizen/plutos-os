//! The file tools of agent mode: `files.create`, `files.move`, `files.rename`
//! and `files.trash`. Every change
//! goes through the journal (written down first, put back by Undo). Nothing is
//! ever deleted: trash moves into the journal's own 30-day area.
//!
//! Paths are never taken on trust: a path must be absolute (a leading `~/` is
//! the home folder), have no `..`, not be a link, and resolve inside the
//! grant's folders and outside the protected places.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::journal::{Content, Journal, JournalError, RunCtx, current_run, is_runnable_ext};
use crate::tool::{ActionPlan, Outcome, Registry, Tool, ToolContext, ToolError};

/// The most files one call may touch.
pub const MAX_PER_CALL: usize = 100;
/// The biggest file `files.create` writes or copies.
pub const MAX_FILE: u64 = 25 * 1024 * 1024;
/// A folder with more entries than this is not moved in one go.
const MAX_FOLDER_ENTRIES: usize = 1000;

/// Places no tool touches, as home-relative prefixes.
pub const PROTECTED: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".config/pikko",
    ".local/share/pikko",
    ".local/share/keyrings",
    "Library/Keychains",
    "Library/Application Support/pikko",
    ".aws",
    ".kube",
];

/// Places whose files run by themselves when the person signs in or opens a
/// terminal, as home-relative paths. A change there always asks, says so in
/// plain words with the whole path and the start of the text, and a job's
/// folders may not include them.
pub const RUNS_AT_SIGN_IN: &[&str] = &[
    ".config/autostart",
    ".config/systemd/user",
    ".local/share/systemd/user",
    ".config/environment.d",
    ".config/labwc/autostart",
    ".config/labwc/environment",
    ".config/plasma-workspace/env",
    ".config/fish",
    ".local/bin",
    "Library/LaunchAgents",
    ".profile",
    ".bash_profile",
    ".bash_login",
    ".bashrc",
    ".bash_logout",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".zlogout",
    ".xprofile",
    ".xsession",
    ".xsessionrc",
    ".xinitrc",
    ".pam_environment",
];

/// The stricter action a change in one of [`RUNS_AT_SIGN_IN`] falls under: it
/// always asks, whatever the settings say for `files.write` or `files.move`.
pub const SIGN_IN_ACTION: &str = "files.startup";

/// The line every question about such a change starts with.
pub const SIGN_IN_NOTE: &str =
    "This changes what runs by itself when you sign in or open a terminal.";

/// The places of [`RUNS_AT_SIGN_IN`] under `home`, as written and as they
/// resolve on this computer.
pub fn sign_in_places(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in RUNS_AT_SIGN_IN {
        let at = home.join(p);
        if let Some(real) = at.canonicalize().ok().filter(|r| *r != at) {
            out.push(real);
        }
        out.push(at);
    }
    out
}

/// The folders a run may touch. In this step the grant is the home folder,
/// less the protected places; a per-job grant comes with the run grant.
#[derive(Debug, Clone)]
pub struct Grant {
    roots: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    home: PathBuf,
    sign_in: Vec<PathBuf>,
}

impl Grant {
    pub fn for_home(home: &Path, journal: &Path) -> Grant {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let home = canon(home);
        let mut protected: Vec<PathBuf> = PROTECTED.iter().map(|p| home.join(p)).collect();
        protected.push(canon(journal));
        Grant {
            sign_in: sign_in_places(&home),
            roots: vec![home.clone()],
            protected,
            home,
        }
    }

    pub fn with_roots(mut self, roots: Vec<PathBuf>) -> Grant {
        self.roots = roots
            .iter()
            .map(|r| r.canonicalize().unwrap_or(r.clone()))
            .collect();
        self
    }

    fn home(&self) -> &Path {
        &self.roots[0]
    }

    /// True when a change at `real` (a resolved path) changes what runs by
    /// itself at sign-in.
    pub fn runs_at_sign_in(&self, real: &Path) -> bool {
        self.sign_in.iter().any(|x| real.starts_with(x))
    }

    /// True when a folder at `real` would hold one of those places, as
    /// `~/.config/systemd` holds `~/.config/systemd/user`.
    pub fn holds_sign_in(&self, real: &Path) -> bool {
        self.sign_in
            .iter()
            .any(|x| x.starts_with(real) && x.as_path() != real)
    }

    /// True when a change to the file or folder at `real` changes what runs
    /// at sign-in: it is in one of those places, or it is a folder that holds
    /// one.
    pub fn changes_sign_in(&self, real: &Path, is_folder: bool) -> bool {
        self.runs_at_sign_in(real) || (is_folder && self.holds_sign_in(real))
    }

    /// `real` as the person knows it: `~/` for the home folder.
    pub fn shown(&self, real: &Path) -> String {
        match real.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.to_string_lossy()),
            Err(_) => real.to_string_lossy().into_owned(),
        }
    }

    /// Reads a path the model gave, without checking the disk.
    fn parse(&self, raw: &str) -> Result<PathBuf, ToolError> {
        let bad = || ToolError::BadArgs("I won't use a path that looks unsafe.".into());
        if raw.is_empty() || raw.len() > 1024 || raw.chars().any(|c| c.is_control()) {
            return Err(bad());
        }
        let p = match raw.strip_prefix("~/") {
            Some(rest) => self.home().join(rest),
            None => PathBuf::from(raw),
        };
        if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(bad());
        }
        Ok(p)
    }

    /// A path inside the grant. With `exists`, the thing must be there and
    /// must not be a link; either way the folders on the way are real folders
    /// inside the grant.
    pub fn check(&self, raw: &str, exists: bool) -> Result<PathBuf, ToolError> {
        let p = self.parse(raw)?;
        let outside = || ToolError::BadArgs("That is outside the folders I may use.".into());
        // Resolve the folder on the way (links in it must not lead out).
        let parent = p.parent().ok_or_else(outside)?;
        let real_parent = parent.canonicalize().map_err(|_| {
            ToolError::BadArgs("I couldn't find the folder that file is in.".into())
        })?;
        let name = p.file_name().ok_or_else(outside)?;
        let real = real_parent.join(name);
        if exists {
            let meta = std::fs::symlink_metadata(&real)
                .map_err(|_| ToolError::BadArgs("I couldn't find that file.".into()))?;
            if meta.file_type().is_symlink() {
                return Err(ToolError::BadArgs("I won't touch a link.".into()));
            }
            if !meta.is_file() && !meta.is_dir() {
                return Err(ToolError::BadArgs("That isn't a file or a folder.".into()));
            }
        }
        let inside = self.roots.iter().any(|r| real.starts_with(r) && real != *r);
        if !inside {
            return Err(outside());
        }
        if self.protected.iter().any(|x| real.starts_with(x)) {
            return Err(ToolError::BadArgs(
                "That is one of the places I never touch.".into(),
            ));
        }
        Ok(real)
    }

    /// A folder to put things in; the grant's own root is allowed here.
    pub fn check_folder(&self, raw: &str) -> Result<PathBuf, ToolError> {
        let p = self.parse(raw)?;
        let real = p
            .canonicalize()
            .map_err(|_| ToolError::BadArgs("I couldn't find that folder.".into()))?;
        if !std::fs::metadata(&real)
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            return Err(ToolError::BadArgs("That isn't a folder.".into()));
        }
        let inside = self.roots.iter().any(|r| real.starts_with(r));
        if !inside || self.protected.iter().any(|x| real.starts_with(x)) {
            return Err(ToolError::BadArgs(
                "That is outside the folders I may use.".into(),
            ));
        }
        Ok(real)
    }
}

impl Grant {
    /// A destination folder that may not exist yet: if only its last name is
    /// missing it will be made (the bool says so), inside a folder that is.
    pub fn check_folder_or_new(&self, raw: &str) -> Result<(PathBuf, bool), ToolError> {
        match self.check_folder(raw) {
            Ok(p) => Ok((p, false)),
            Err(first) => {
                let p = self.parse(raw)?;
                if std::fs::symlink_metadata(&p).is_ok() {
                    return Err(first);
                }
                let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else {
                    return Err(first);
                };
                let name = name.to_string_lossy();
                valid_name(&name)?;
                let parent = self.check_folder(&parent.to_string_lossy())?;
                let made = parent.join(name.as_ref());
                if self.protected.iter().any(|x| made.starts_with(x)) {
                    return Err(ToolError::BadArgs(
                        "That is one of the places I never touch.".into(),
                    ));
                }
                Ok((made, true))
            }
        }
    }
}

/// A file name for a new thing: one plain name, no folder parts.
pub fn valid_name(name: &str) -> Result<(), ToolError> {
    let bad = |m: &str| Err(ToolError::BadArgs(m.into()));
    let t = name.trim();
    if t.is_empty() || t.len() > 200 || t != name {
        return bad("That isn't a name I can use.");
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return bad("A name can't contain a slash.");
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == ':' || c == '\0')
    {
        return bad("That name has a character I can't use.");
    }
    if name.starts_with('.') && name.starts_with(".pikko") {
        return bad("That isn't a name I can use.");
    }
    Ok(())
}

fn ctx() -> RunCtx {
    current_run().unwrap_or_else(|| RunCtx {
        run: Uuid::new_v4(),
        job: None,
        label: "Your request".into(),
    })
}

fn plain(e: JournalError) -> String {
    e.to_string()
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| {
        let what = match key {
            "folder" => "which folder to use",
            "name" => "what to call it",
            "from" => "which file to move",
            "to_folder" => "which folder to move it to",
            "file" => "which file you mean",
            "new_name" => "what the new name should be",
            _ => "a little more about what you want",
        };
        ToolError::BadArgs(format!("I need to know {what}."))
    })
}

/// Rejects any key the schema does not name (`additionalProperties: false`).
fn only_keys(args: &Value, allowed: &[&str]) -> Result<(), ToolError> {
    let obj = args
        .as_object()
        .ok_or_else(|| ToolError::BadArgs("I couldn't understand that request.".into()))?;
    match obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(_) => Err(ToolError::BadArgs(
            "I couldn't use part of that request.".into(),
        )),
        None => Ok(()),
    }
}

fn names(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect()
}

/// True for a real folder (not a link to one).
fn is_folder(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|m| m.is_dir())
        .unwrap_or(false)
}

/// The first lines of a new file's text, for the question.
fn start_of(text: &str) -> String {
    const MAX_LINES: usize = 6;
    const MAX_CHARS: usize = 300;
    if text.trim().is_empty() {
        return "(nothing)".into();
    }
    let joined = text.lines().take(MAX_LINES).collect::<Vec<_>>().join(" / ");
    let mut shown: String = joined.chars().take(MAX_CHARS).collect();
    if text.lines().count() > MAX_LINES || joined.chars().count() > MAX_CHARS {
        shown.push_str(" …");
    }
    shown
}

/// The reply for a tool call that changed some things and refused others.
fn finish(
    done: Vec<(Uuid, Uuid)>,
    refused: Vec<String>,
    verb: &str,
    noun_one: &str,
    count: usize,
) -> Result<Outcome, ToolError> {
    if done.is_empty() {
        return Ok(Outcome::Refused {
            message: refused
                .first()
                .cloned()
                .unwrap_or_else(|| "Nothing was changed.".into()),
        });
    }
    let n = count;
    let mut message = if n == 1 {
        format!("{verb} 1 {noun_one}.")
    } else {
        format!("{verb} {n} {noun_one}s.")
    };
    if !refused.is_empty() {
        message.push_str(&format!(" I left {} alone.", refused.len()));
    }
    let run = done[0].0;
    let entries: Vec<String> = done.iter().map(|(_, e)| e.to_string()).collect();
    Ok(Outcome::Done {
        message,
        result: Some(json!({"journal": {"run": run.to_string(), "entries": entries}})),
    })
}

// ------------------------------------------------------------------ create

pub struct FilesCreate {
    journal: Arc<Journal>,
    grant: Grant,
}

#[async_trait]
impl Tool for FilesCreate {
    fn name(&self) -> &'static str {
        "files.create"
    }
    fn grant_paths(&self, args: &Value) -> Option<Vec<String>> {
        let folder = args.get("folder")?.as_str()?;
        let mut v = vec![folder.to_string()];
        if let Some(name) = args.get("name").and_then(Value::as_str) {
            v.push(format!("{}/{name}", folder.trim_end_matches('/')));
        }
        if let Some(c) = args.get("copy_from").and_then(Value::as_str) {
            v.push(c.to_string());
        }
        Some(v)
    }
    fn raise_action(&self, args: &Value, _ctx: &ToolContext) -> Option<&'static str> {
        let p = self.parse(args).ok()?;
        self.grant
            .runs_at_sign_in(&p.folder.join(&p.name))
            .then_some(SIGN_IN_ACTION)
    }
    fn action(&self) -> &'static str {
        "files.write"
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "folder": {"type": "string", "maxLength": 1024, "description": "The folder to make it in."},
                "name": {"type": "string", "maxLength": 200, "description": "The new name. A taken name gets a number; nothing is overwritten."},
                "kind": {"type": "string", "enum": ["file", "folder"], "description": "Default file."},
                "text": {"type": "string", "maxLength": 100000, "description": "The text of a new file."},
                "copy_from": {"type": "string", "maxLength": 1024, "description": "A file to copy instead of giving text."}
            },
            "required": ["folder", "name"]
        })
    }
    fn description(&self) -> &'static str {
        "Make a new file or folder. Never overwrites. The person can put it back from the review."
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let p = self.parse(args)?;
        let what = if p.folder_kind { "folder" } else { "file" };
        let target = p.folder.join(&p.name);
        if self.grant.runs_at_sign_in(&target) {
            let mut details = vec![SIGN_IN_NOTE.to_string(), self.grant.shown(&target)];
            if let Some(src) = &p.copy_from {
                details.push(format!("A copy of {}", self.grant.shown(src)));
            } else if !p.folder_kind {
                details.push(format!("It starts with: {}", start_of(&p.text)));
            }
            return Ok(ActionPlan {
                action: "files.write".into(),
                summary: if p.folder_kind {
                    "Make a folder for things that run when you sign in".into()
                } else {
                    "Make a file that runs by itself when you sign in".into()
                },
                details,
                needs_undo: true,
                approve_label: None,
            });
        }
        Ok(ActionPlan {
            action: "files.write".into(),
            summary: format!("Make a new {what}"),
            details: vec![format!(
                "{} in {}",
                p.name,
                p.folder.file_name().unwrap_or_default().to_string_lossy()
            )],
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let p = self.parse(args)?;
        let (journal, ctx) = (self.journal.clone(), ctx());
        let made = tokio::task::spawn_blocking(move || {
            let content = if p.folder_kind {
                Content::Folder
            } else if let Some(src) = &p.copy_from {
                Content::CopyOf(src)
            } else {
                Content::Text(p.text.as_bytes())
            };
            journal.create(&ctx, &p.folder, &p.name, content)
        })
        .await
        .map_err(|_| ToolError::Failed("The file work was interrupted.".into()))?;
        match made {
            Ok(m) => finish(
                vec![(m.run, m.entry)],
                vec![],
                "Made",
                if args.get("kind").and_then(Value::as_str) == Some("folder") {
                    "folder"
                } else {
                    "file"
                },
                1,
            ),
            Err(e) => Ok(Outcome::Refused { message: plain(e) }),
        }
    }
}

struct CreateArgs {
    folder: PathBuf,
    name: String,
    folder_kind: bool,
    text: String,
    copy_from: Option<PathBuf>,
}

impl FilesCreate {
    fn parse(&self, args: &Value) -> Result<CreateArgs, ToolError> {
        only_keys(args, &["folder", "name", "kind", "text", "copy_from"])?;
        let folder = self.grant.check_folder(str_arg(args, "folder")?)?;
        let name = str_arg(args, "name")?.to_string();
        valid_name(&name)?;
        let folder_kind = match args.get("kind").and_then(Value::as_str) {
            None | Some("file") => false,
            Some("folder") => true,
            Some(_) => {
                return Err(ToolError::BadArgs(
                    "A new thing is a file or a folder.".into(),
                ));
            }
        };
        let text = args
            .get("text")
            .map(|t| {
                t.as_str().map(str::to_string).ok_or_else(|| {
                    ToolError::BadArgs("I couldn't use that as the words to write.".into())
                })
            })
            .transpose()?
            .unwrap_or_default();
        if text.len() as u64 > MAX_FILE {
            return Err(ToolError::BadArgs("That file would be too big.".into()));
        }
        let copy_from = args
            .get("copy_from")
            .and_then(Value::as_str)
            .map(|c| self.grant.check(c, true))
            .transpose()?;
        if folder_kind && (copy_from.is_some() || !text.is_empty()) {
            return Err(ToolError::BadArgs("A folder has no text to give.".into()));
        }
        if copy_from.is_some() && !text.is_empty() {
            return Err(ToolError::BadArgs(
                "Give text or a file to copy, not both.".into(),
            ));
        }
        if let Some(c) = &copy_from {
            let m = std::fs::symlink_metadata(c)
                .map_err(|_| ToolError::BadArgs("I couldn't find that file.".into()))?;
            if !m.is_file() || m.len() > MAX_FILE {
                return Err(ToolError::BadArgs(
                    "I can only copy a plain file under 25 MB.".into(),
                ));
            }
        }
        Ok(CreateArgs {
            folder,
            name,
            folder_kind,
            text,
            copy_from,
        })
    }
}

// -------------------------------------------------------------------- move

pub struct FilesMove {
    journal: Arc<Journal>,
    grant: Grant,
}

struct MoveItem {
    from: PathBuf,
    to_folder: PathBuf,
    /// The folder is new: it is made first, as its own line in the review.
    make: bool,
}

impl FilesMove {
    fn parse(&self, args: &Value) -> Result<Vec<MoveItem>, ToolError> {
        only_keys(args, &["moves"])?;
        let list = args
            .get("moves")
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::BadArgs("I need the list of moves.".into()))?;
        if list.is_empty() || list.len() > MAX_PER_CALL {
            return Err(ToolError::BadArgs(format!(
                "I can move 1 to {MAX_PER_CALL} things at a time."
            )));
        }
        let mut out = Vec::new();
        for m in list {
            only_keys(m, &["from", "to_folder"])?;
            let from = self.grant.check(str_arg(m, "from")?, true)?;
            let (to_folder, make) = self.grant.check_folder_or_new(str_arg(m, "to_folder")?)?;
            if from == to_folder || (make && from.starts_with(&to_folder)) {
                return Err(ToolError::BadArgs(
                    "A folder can't go inside itself.".into(),
                ));
            }
            if std::fs::symlink_metadata(&from)
                .map(|m| m.is_dir())
                .unwrap_or(false)
                && count_entries(&from) > MAX_FOLDER_ENTRIES
            {
                return Err(ToolError::BadArgs(
                    "That folder has too many things in it to move in one go.".into(),
                ));
            }
            out.push(MoveItem {
                from,
                to_folder,
                make,
            });
        }
        Ok(out)
    }
}

impl FilesMove {
    fn touches_sign_in(&self, i: &MoveItem) -> bool {
        let name = i.from.file_name().unwrap_or_default();
        let folder = is_folder(&i.from);
        self.grant.changes_sign_in(&i.from, folder)
            || self.grant.changes_sign_in(&i.to_folder.join(name), folder)
    }
}

fn count_entries(p: &Path) -> usize {
    let mut n = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            n += 1;
            if n > MAX_FOLDER_ENTRIES {
                return n;
            }
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                stack.push(e.path());
            }
        }
    }
    n
}

#[async_trait]
impl Tool for FilesMove {
    fn name(&self) -> &'static str {
        "files.move"
    }
    fn grant_paths(&self, args: &Value) -> Option<Vec<String>> {
        let mut v = Vec::new();
        for m in args.get("moves")?.as_array()? {
            let from = m.get("from")?.as_str()?;
            let to = m.get("to_folder")?.as_str()?;
            v.push(from.to_string());
            v.push(to.to_string());
            if let Some(name) = Path::new(from).file_name() {
                v.push(Path::new(to).join(name).to_string_lossy().into_owned());
            }
        }
        Some(v)
    }
    fn action(&self) -> &'static str {
        "files.move"
    }
    fn raise_action(&self, args: &Value, _ctx: &ToolContext) -> Option<&'static str> {
        let items = self.parse(args).ok()?;
        items
            .iter()
            .any(|i| self.touches_sign_in(i))
            .then_some(SIGN_IN_ACTION)
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "moves": {
                    "type": "array", "minItems": 1, "maxItems": MAX_PER_CALL,
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "from": {"type": "string", "maxLength": 1024},
                            "to_folder": {"type": "string", "maxLength": 1024, "description": "A folder. If only its last name is missing, it is made."}
                        },
                        "required": ["from", "to_folder"]
                    }
                }
            },
            "required": ["moves"]
        })
    }
    fn description(&self) -> &'static str {
        "Move files or folders into another folder. A taken name gets a number. The person can put each one back."
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let items = self.parse(args)?;
        let n = items.len();
        let mut details: Vec<String> = items
            .iter()
            .take(10)
            .map(|i| {
                format!(
                    "{} to {}",
                    i.from.file_name().unwrap_or_default().to_string_lossy(),
                    i.to_folder
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                )
            })
            .collect();
        if n > 10 {
            details.push(format!("and {} more", n - 10));
        }
        let mut made: Vec<&PathBuf> = items
            .iter()
            .filter(|i| i.make)
            .map(|i| &i.to_folder)
            .collect();
        made.sort();
        made.dedup();
        for m in made {
            details.push(format!(
                "Make the folder {}",
                m.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
        let at_sign_in: Vec<&MoveItem> = items.iter().filter(|i| self.touches_sign_in(i)).collect();
        if !at_sign_in.is_empty() {
            let mut first = vec![SIGN_IN_NOTE.to_string()];
            for i in at_sign_in.iter().take(10) {
                first.push(format!(
                    "{} to {}",
                    self.grant.shown(&i.from),
                    self.grant.shown(&i.to_folder)
                ));
            }
            first.append(&mut details);
            details = first;
        }
        Ok(ActionPlan {
            action: "files.move".into(),
            summary: if n == 1 {
                "Move 1 file".into()
            } else {
                format!("Move {n} files")
            },
            details,
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let items = self.parse(args)?;
        let (journal, ctx) = (self.journal.clone(), ctx());
        let (done, refused, moved) = tokio::task::spawn_blocking(move || {
            let (mut done, mut refused, mut moved) = (Vec::new(), Vec::new(), 0usize);
            // A new folder is made once, as its own line, before what goes in it.
            let mut made: std::collections::HashMap<PathBuf, PathBuf> = Default::default();
            for i in items {
                let mut dest = i.to_folder.clone();
                if i.make {
                    if let Some(d) = made.get(&i.to_folder) {
                        dest = d.clone();
                    } else {
                        let (Some(parent), Some(name)) =
                            (i.to_folder.parent(), i.to_folder.file_name())
                        else {
                            continue;
                        };
                        match journal.create(&ctx, parent, &name.to_string_lossy(), Content::Folder)
                        {
                            Ok(m) => {
                                done.push((m.run, m.entry));
                                made.insert(i.to_folder.clone(), m.path.clone());
                                dest = m.path;
                            }
                            Err(JournalError::Injected(s)) => {
                                refused.push(format!("stopped at {s}"));
                                break;
                            }
                            Err(e) => {
                                refused.push(plain(e));
                                continue;
                            }
                        }
                    }
                }
                match journal.relocate(&ctx, &i.from, &dest, None) {
                    Ok(m) => {
                        done.push((m.run, m.entry));
                        moved += 1;
                    }
                    Err(JournalError::Injected(s)) => {
                        refused.push(format!("stopped at {s}"));
                        break;
                    }
                    Err(e) => refused.push(plain(e)),
                }
            }
            (done, refused, moved)
        })
        .await
        .map_err(|_| ToolError::Failed("The file work was interrupted.".into()))?;
        finish(done, refused, "Moved", "thing", moved)
    }
}

// ------------------------------------------------------------------ rename

pub struct FilesRename {
    journal: Arc<Journal>,
    grant: Grant,
}

impl FilesRename {
    fn parse(&self, args: &Value) -> Result<(PathBuf, String), ToolError> {
        only_keys(args, &["file", "new_name"])?;
        let file = self.grant.check(str_arg(args, "file")?, true)?;
        let new_name = str_arg(args, "new_name")?.to_string();
        valid_name(&new_name)?;
        let old = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let ext = |n: &str| {
            Path::new(n)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
        };
        // Changing a file's kind to or from something that runs is refused.
        if ext(&old) != ext(&new_name) && (is_runnable_ext(&old) || is_runnable_ext(&new_name)) {
            return Err(ToolError::BadArgs(
                "I won't change a file to or from a kind that can run.".into(),
            ));
        }
        Ok((file, new_name))
    }

    fn touches_sign_in(&self, file: &Path, new_name: &str) -> bool {
        let folder = is_folder(file);
        self.grant.changes_sign_in(file, folder)
            || self
                .grant
                .changes_sign_in(&file.with_file_name(new_name), folder)
    }
}

#[async_trait]
impl Tool for FilesRename {
    fn name(&self) -> &'static str {
        "files.rename"
    }
    fn grant_paths(&self, args: &Value) -> Option<Vec<String>> {
        let file = args.get("file")?.as_str()?;
        let mut v = vec![file.to_string()];
        if let (Some(parent), Some(new_name)) = (
            Path::new(file).parent(),
            args.get("new_name").and_then(Value::as_str),
        ) {
            v.push(parent.join(new_name).to_string_lossy().into_owned());
        }
        Some(v)
    }
    fn raise_action(&self, args: &Value, _ctx: &ToolContext) -> Option<&'static str> {
        let (file, new_name) = self.parse(args).ok()?;
        self.touches_sign_in(&file, &new_name)
            .then_some(SIGN_IN_ACTION)
    }
    fn action(&self) -> &'static str {
        "files.move"
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "file": {"type": "string", "maxLength": 1024},
                "new_name": {"type": "string", "maxLength": 200}
            },
            "required": ["file", "new_name"]
        })
    }
    fn description(&self) -> &'static str {
        "Give a file or folder a new name, keeping it where it is."
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let (file, new_name) = self.parse(args)?;
        let mut details = vec![format!(
            "{} to {new_name}",
            file.file_name().unwrap_or_default().to_string_lossy()
        )];
        if self.touches_sign_in(&file, &new_name) {
            details = vec![
                SIGN_IN_NOTE.to_string(),
                format!(
                    "{} to {}",
                    self.grant.shown(&file),
                    self.grant.shown(&file.with_file_name(&new_name))
                ),
            ];
        }
        Ok(ActionPlan {
            action: "files.move".into(),
            summary: "Rename 1 file".into(),
            details,
            needs_undo: true,
            approve_label: None,
        })
    }
    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let (file, new_name) = self.parse(args)?;
        let (journal, ctx) = (self.journal.clone(), ctx());
        let folder = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let made = tokio::task::spawn_blocking(move || {
            journal.relocate(&ctx, &file, &folder, Some(&new_name))
        })
        .await
        .map_err(|_| ToolError::Failed("The file work was interrupted.".into()))?;
        match made {
            Ok(m) => finish(vec![(m.run, m.entry)], vec![], "Renamed", "thing", 1),
            Err(e) => Ok(Outcome::Refused { message: plain(e) }),
        }
    }
}

// ------------------------------------------------------------------- trash

pub struct FilesTrash {
    journal: Arc<Journal>,
    grant: Grant,
}

impl FilesTrash {
    fn parse(&self, args: &Value) -> Result<Vec<PathBuf>, ToolError> {
        only_keys(args, &["paths"])?;
        let list = args
            .get("paths")
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::BadArgs("I need the list of files.".into()))?;
        if list.is_empty() || list.len() > MAX_PER_CALL {
            return Err(ToolError::BadArgs(format!(
                "I can move 1 to {MAX_PER_CALL} things to the undo area at a time."
            )));
        }
        list.iter()
            .map(|v| {
                let s = v.as_str().ok_or_else(|| {
                    ToolError::BadArgs("I couldn't read one of the file names.".into())
                })?;
                self.grant.check(s, true)
            })
            .collect()
    }
}

#[async_trait]
impl Tool for FilesTrash {
    fn name(&self) -> &'static str {
        "files.trash"
    }
    fn grant_paths(&self, args: &Value) -> Option<Vec<String>> {
        args.get("paths")?
            .as_array()?
            .iter()
            .map(|p| p.as_str().map(str::to_string))
            .collect()
    }
    fn action(&self) -> &'static str {
        "files.delete"
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "paths": {"type": "array", "minItems": 1, "maxItems": MAX_PER_CALL, "items": {"type": "string", "maxLength": 1024}}
            },
            "required": ["paths"]
        })
    }
    fn description(&self) -> &'static str {
        "Move files to the undo area. Nothing is deleted; the person can get each one back for 30 days. Always asks first."
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let paths = self.parse(args)?;
        let n = paths.len();
        let mut details = names(&paths);
        details.truncate(10);
        if n > 10 {
            details.push(format!("and {} more", n - 10));
        }
        if paths
            .iter()
            .any(|p| self.grant.changes_sign_in(p, is_folder(p)))
        {
            details.insert(0, SIGN_IN_NOTE.to_string());
        }
        Ok(ActionPlan {
            action: "files.delete".into(),
            summary: if n == 1 {
                "Move 1 file to the undo area".into()
            } else {
                format!("Move {n} files to the undo area")
            },
            details,
            needs_undo: true,
            approve_label: Some("Move to the undo area".into()),
        })
    }
    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let paths = self.parse(args)?;
        let (journal, ctx) = (self.journal.clone(), ctx());
        let (done, refused) = tokio::task::spawn_blocking(move || {
            let (mut done, mut refused) = (Vec::new(), Vec::new());
            for p in paths {
                match journal.trash(&ctx, &p) {
                    Ok(m) => done.push((m.run, m.entry)),
                    Err(JournalError::Injected(s)) => {
                        refused.push(format!("stopped at {s}"));
                        break;
                    }
                    Err(e) => refused.push(plain(e)),
                }
            }
            (done, refused)
        })
        .await
        .map_err(|_| ToolError::Failed("The file work was interrupted.".into()))?;
        let n = done.len();
        finish(done, refused, "Moved", "file", n)
    }
}

/// Adds the four file-change tools. They exist only when agent mode is on and
/// a journal is open.
pub fn register(reg: &mut Registry, journal: Arc<Journal>, grant: Grant) {
    reg.register(Box::new(FilesCreate {
        journal: journal.clone(),
        grant: grant.clone(),
    }));
    reg.register(Box::new(FilesMove {
        journal: journal.clone(),
        grant: grant.clone(),
    }));
    reg.register(Box::new(FilesRename {
        journal: journal.clone(),
        grant: grant.clone(),
    }));
    reg.register(Box::new(FilesTrash { journal, grant }));
}
