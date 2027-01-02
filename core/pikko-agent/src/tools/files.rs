//! `files.find`: a read-only search of the user's home folder, by name,
//! extension, date and size. It never changes a file, never follows a link
//! and never looks outside home.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use super::storage::human_size;
use crate::ipc::FileHit;
use crate::tool::{ActionPlan, Outcome, Tool, ToolCall, ToolError};

/// The most hits one search returns.
pub const MAX_HITS: usize = 200;
/// The most folder entries one search looks at, so a huge home can't hang it.
const MAX_VISITED: usize = 200_000;
/// The longest file name to search for, counted in characters (a Tamil or
/// Hindi letter is three bytes).
const MAX_NAME_CHARS: usize = 100;
const ACTION: &str = "files.find";

/// What to look for. Every filter that is set must match.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FindArgs {
    /// Lower-case extensions without the dot; any one may match.
    pub ext: Vec<String>,
    /// Part of the file name, any case.
    pub name: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_within_days: Option<u64>,
    pub modified_before_days: Option<u64>,
}

impl FindArgs {
    pub fn from_json(v: &Value) -> Result<FindArgs, ToolError> {
        let bad = |m: &str| ToolError::BadArgs(m.into());
        let mut a = FindArgs::default();
        if let Some(list) = v.get("ext") {
            for e in list
                .as_array()
                .ok_or_else(|| bad("I couldn't tell which kinds of file to look for."))?
            {
                let e = e
                    .as_str()
                    .ok_or_else(|| bad("I couldn't tell which kinds of file to look for."))?
                    .trim_start_matches('.')
                    .to_lowercase();
                if e.is_empty() || e.len() > 12 || !e.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return Err(bad("That isn't a file type I can look for."));
                }
                a.ext.push(e);
            }
        }
        if let Some(n) = v.get("name") {
            let n = n
                .as_str()
                .ok_or_else(|| bad("I couldn't tell which file name to look for."))?
                .trim()
                .to_lowercase()
                .nfc()
                .collect::<String>();
            if n.chars().count() > MAX_NAME_CHARS || n.chars().any(|c| c.is_control() || c == '/') {
                return Err(bad("That isn't a file name I can look for."));
            }
            if !n.is_empty() {
                a.name = Some(n);
            }
        }
        let num = |key: &str| -> Result<Option<u64>, ToolError> {
            match v.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(x) => x.as_u64().map(Some).ok_or_else(|| {
                    ToolError::BadArgs(
                        match key {
                            "min_size" | "max_size" => {
                                "I couldn't tell how big the files should be."
                            }
                            _ => "I couldn't tell how recent the files should be.",
                        }
                        .into(),
                    )
                }),
            }
        };
        a.min_size = num("min_size")?;
        a.max_size = num("max_size")?;
        a.modified_within_days = num("modified_within_days")?;
        a.modified_before_days = num("modified_before_days")?;
        Ok(a)
    }
}

/// What a search found, and whether it is the whole story.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FindResult {
    pub hits: Vec<FileHit>,
    /// The search gave up after looking at too many entries.
    pub stopped_early: bool,
    /// More files matched than are listed here.
    pub cut: bool,
}

/// Searches `home` and returns up to [`MAX_HITS`] files, newest first. Links
/// (to files or folders) and hidden folders are skipped, so nothing outside
/// `home` can be listed. Nothing is changed.
pub fn find(home: &Path, args: &FindArgs) -> Vec<FileHit> {
    search(home, args).hits
}

/// Like [`find`], and also says when the answer is not complete.
pub fn search(home: &Path, args: &FindArgs) -> FindResult {
    search_limited(home, args, MAX_VISITED, MAX_HITS)
}

/// [`search`] with its two limits given, so tests can use small ones.
pub fn search_limited(
    home: &Path,
    args: &FindArgs,
    max_visited: usize,
    max_hits: usize,
) -> FindResult {
    let now = SystemTime::now();
    let days = |d: u64| std::time::Duration::from_secs(86_400u64.saturating_mul(d));
    let mut hits: Vec<FileHit> = Vec::new();
    let mut stack = vec![home.to_path_buf()];
    let mut visited = 0usize;
    let mut stopped_early = false;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > max_visited {
                stopped_early = true;
                stack.clear();
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if ft.is_dir() {
                if !name.starts_with('.') {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() || !path.starts_with(home) {
                continue;
            }
            // Same Unicode form as the search text, however the name was saved.
            let lower: String = name.to_lowercase().nfc().collect();
            if !args.ext.is_empty() {
                let ext = Path::new(&lower)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("");
                if !args.ext.iter().any(|e| e == ext) {
                    continue;
                }
            }
            if args
                .name
                .as_ref()
                .is_some_and(|n| !lower.contains(n.as_str()))
            {
                continue;
            }
            let size = meta.len();
            if args.min_size.is_some_and(|m| size < m) || args.max_size.is_some_and(|m| size > m) {
                continue;
            }
            let modified = meta.modified().ok();
            if let Some(d) = args.modified_within_days {
                match modified {
                    Some(m)
                        if now
                            .duration_since(m)
                            .map(|age| age <= days(d))
                            .unwrap_or(true) => {}
                    _ => continue,
                }
            }
            if let Some(d) = args.modified_before_days {
                match modified {
                    Some(m)
                        if now
                            .duration_since(m)
                            .map(|age| age > days(d))
                            .unwrap_or(false) => {}
                    _ => continue,
                }
            }
            let Some(path) = path.to_str() else { continue };
            hits.push(FileHit {
                path: path.to_string(),
                size: Some(size),
                modified: modified
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64),
            });
        }
    }
    hits.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    let cut = hits.len() > max_hits;
    hits.truncate(max_hits);
    FindResult {
        hits,
        stopped_early,
        cut,
    }
}

/// A plain sentence about an answer that isn't complete, or nothing.
fn incomplete_note(r: &FindResult) -> String {
    let mut note = String::new();
    if r.stopped_early {
        note.push_str(" I looked through a lot of files and stopped early, so there may be more.");
    }
    if r.cut {
        note.push_str(&format!(
            " More files matched than I can list, so these are the {} newest.",
            r.hits.len()
        ));
    }
    note
}

/// [`hits_text`], with a note when the search stopped early or the list was cut.
pub fn result_text(r: &FindResult) -> String {
    let mut out = hits_text(&r.hits);
    let note = incomplete_note(r);
    if !note.is_empty() {
        // After a list the note starts a new line; after the one-sentence
        // "didn't find" answer it follows with a space (the note has one).
        if !r.hits.is_empty() {
            out.push('\n');
        }
        out.push_str(if r.hits.is_empty() {
            &note
        } else {
            note.trim_start()
        });
    }
    out
}

/// [`hits_message`], with a note when the search stopped early or the list was cut.
pub fn result_message(r: &FindResult) -> String {
    format!("{}{}", hits_message(&r.hits), incomplete_note(r))
}

/// The plain-words list of what was found, one file per line.
pub fn hits_text(hits: &[FileHit]) -> String {
    if hits.is_empty() {
        return "I didn't find any files like that.".into();
    }
    let head = if hits.len() == 1 {
        "I found 1 file:".to_string()
    } else {
        format!("I found {} files:", hits.len())
    };
    let mut out = head;
    for h in hits {
        let path: String = h.path.chars().filter(|c| !c.is_control()).collect();
        match h.size {
            Some(s) => out.push_str(&format!("\n{path} ({})", human_size(s))),
            None => out.push_str(&format!("\n{path}")),
        }
    }
    out
}

/// The short sentence shown above a structured list.
pub fn hits_message(hits: &[FileHit]) -> String {
    match hits.len() {
        0 => "I didn't find any files like that.".into(),
        1 => "I found 1 file.".into(),
        n => format!("I found {n} files."),
    }
}

fn kind_words() -> &'static [(&'static str, &'static [&'static str])] {
    &[
        ("pdf", &["pdf"]),
        ("document", &["doc", "docx", "odt", "txt", "rtf", "pdf"]),
        ("spreadsheet", &["xls", "xlsx", "ods", "csv"]),
        ("presentation", &["ppt", "pptx", "odp"]),
        ("slide", &["ppt", "pptx", "odp"]),
        ("picture", &["jpg", "jpeg", "png", "gif", "webp", "heic"]),
        ("photo", &["jpg", "jpeg", "png", "heic"]),
        ("image", &["jpg", "jpeg", "png", "gif", "webp", "heic"]),
        ("video", &["mp4", "mkv", "mov", "webm", "avi"]),
        ("song", &["mp3", "flac", "ogg", "m4a", "wav"]),
        ("music", &["mp3", "flac", "ogg", "m4a", "wav"]),
    ]
}

struct Patterns {
    lead: Regex,
    named: Regex,
    larger: Regex,
    recent: Regex,
    last_period: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        lead: Regex::new(r"(?i)^(?:please\s+)?(?:find|search\s+for|look\s+for|list)\s+(?:me\s+)?(?:all\s+)?(?:of\s+)?(?:the\s+|my\s+)?(.+)$").unwrap(),
        named: Regex::new(r"(?i)\b(?:named|called)\s+([\w.\- ]{1,60}?)(?:\s+(?:larger|bigger|from|in|modified|changed)\b.*)?$").unwrap(),
        larger: Regex::new(r"(?i)\b(?:larger|bigger)\s+than\s+(\d{1,6})\s*(kb|mb|gb)\b").unwrap(),
        recent: Regex::new(r"(?i)\b(?:from|in|modified\s+in|changed\s+in)\s+the\s+(?:last|past)\s+(\d{1,4})\s+days?\b").unwrap(),
        last_period: Regex::new(r"(?i)\b(?:from|in|modified\s+in|changed\s+in)\s+(?:the\s+)?(?:last|past)\s+(week|month)\b").unwrap(),
    })
}

/// A fixed pattern for a plain file search, such as "find my pdfs" or "find
/// files named budget larger than 5 MB". Anything else goes to the model,
/// including a request with words no pattern understood ("in Downloads").
pub fn parse_request(text: &str) -> Option<ToolCall> {
    let p = patterns();
    let t = text.trim().trim_end_matches(['.', '!', '?']).trim();
    let rest = p.lead.captures(t)?.get(1)?.as_str().to_string();
    let lower = rest.to_lowercase();
    if lower.len() != rest.len() {
        return None; // offsets would not line up; let the model read it
    }
    let mut args = json!({});
    let mut matched = false;
    // The parts of the request a pattern understood; what is left over must
    // be nothing, or the one word for a kind of file.
    let mut understood: Vec<(usize, usize)> = Vec::new();
    if let Some(c) = p.larger.captures(&lower) {
        let n: u64 = c[1].parse().ok()?;
        let mult = match &c[2] {
            "kb" => 1024,
            "mb" => 1024 * 1024,
            _ => 1024 * 1024 * 1024,
        };
        args["min_size"] = json!(n * mult);
        understood.push((c.get(0)?.start(), c.get(0)?.end()));
        matched = true;
    }
    if let Some(c) = p.recent.captures(&lower) {
        args["modified_within_days"] = json!(c[1].parse::<u64>().ok()?);
        understood.push((c.get(0)?.start(), c.get(0)?.end()));
        matched = true;
    } else if let Some(c) = p.last_period.captures(&lower) {
        args["modified_within_days"] = json!(if &c[1] == "week" { 7 } else { 30 });
        understood.push((c.get(0)?.start(), c.get(0)?.end()));
        matched = true;
    }
    if let Some(c) = p.named.captures(&rest) {
        args["name"] = json!(c[1].trim());
        understood.push((c.get(0)?.start(), c.get(1)?.end()));
        matched = true;
    }
    let mut left = lower.clone().into_bytes();
    for (start, end) in understood {
        left[start..end].fill(b' ');
    }
    let left = String::from_utf8(left).ok()?;
    let subject: Vec<&str> = left
        .split_whitespace()
        .filter(|w| !matches!(*w, "files" | "file" | "all"))
        .collect();
    match subject.as_slice() {
        [] => {}
        [word] => {
            let word = word.trim_end_matches('s');
            let (_, exts) = kind_words().iter().find(|(k, _)| *k == word)?;
            args["ext"] = json!(exts);
            matched = true;
        }
        _ => return None,
    }
    // "find files" with nothing to narrow it goes to the model too.
    matched.then(|| ToolCall {
        tool: ACTION.into(),
        args,
    })
}

pub struct FilesFind {
    home: PathBuf,
}

impl FilesFind {
    pub fn new(home: PathBuf) -> Self {
        FilesFind { home }
    }
}

#[async_trait]
impl Tool for FilesFind {
    fn name(&self) -> &'static str {
        ACTION
    }
    fn action(&self) -> &'static str {
        ACTION
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "ext": {"type": "array", "items": {"type": "string"}, "description": "File extensions without the dot, such as [\"pdf\"]."},
                "name": {"type": "string", "description": "Part of the file name."},
                "min_size": {"type": "integer", "description": "Smallest size in bytes."},
                "max_size": {"type": "integer", "description": "Largest size in bytes."},
                "modified_within_days": {"type": "integer"},
                "modified_before_days": {"type": "integer"}
            }
        })
    }
    fn description(&self) -> &'static str {
        "Find files in the person's home folder by name, type, date or size. Read only."
    }
    // The list holds file names, which are data from outside.
    fn reads_untrusted(&self) -> bool {
        true
    }
    fn read_only(&self) -> bool {
        true
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        FindArgs::from_json(args)?;
        Ok(ActionPlan {
            action: ACTION.into(),
            summary: "Search your files".into(),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let a = FindArgs::from_json(args)?;
        let home = self.home.clone();
        let result = tokio::task::spawn_blocking(move || search(&home, &a))
            .await
            .map_err(|_| ToolError::Failed("I couldn't search your files.".into()))?;
        Ok(Outcome::Done {
            message: result_text(&result),
            result: None,
        })
    }
}
