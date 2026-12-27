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

/// Searches `home` and returns up to [`MAX_HITS`] files, newest first. Links
/// (to files or folders) and hidden folders are skipped, so nothing outside
/// `home` can be listed. Nothing is changed.
pub fn find(home: &Path, args: &FindArgs) -> Vec<FileHit> {
    let now = SystemTime::now();
    let days = |d: u64| std::time::Duration::from_secs(86_400u64.saturating_mul(d));
    let mut hits: Vec<FileHit> = Vec::new();
    let mut stack = vec![home.to_path_buf()];
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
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
    hits.truncate(MAX_HITS);
    hits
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
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        lead: Regex::new(r"(?i)^(?:please\s+)?(?:find|search\s+for|look\s+for|list)\s+(?:me\s+)?(?:all\s+)?(?:of\s+)?(?:the\s+|my\s+)?(.+)$").unwrap(),
        named: Regex::new(r"(?i)\b(?:named|called)\s+([\w.\- ]{1,60}?)(?:\s+(?:larger|bigger|from|modified|changed)\b.*)?$").unwrap(),
        larger: Regex::new(r"(?i)\b(?:larger|bigger)\s+than\s+(\d{1,6})\s*(kb|mb|gb)\b").unwrap(),
        recent: Regex::new(r"(?i)\b(?:from|in|modified\s+in|changed\s+in)\s+the\s+(?:last|past)\s+(\d{1,4})\s+days?\b").unwrap(),
    })
}

/// A fixed pattern for a plain file search, such as "find my pdfs" or "find
/// files named budget larger than 5 MB". Anything else goes to the model.
pub fn parse_request(text: &str) -> Option<ToolCall> {
    let p = patterns();
    let t = text.trim().trim_end_matches(['.', '!', '?']).trim();
    let rest = p.lead.captures(t)?.get(1)?.as_str().to_string();
    let lower = rest.to_lowercase();
    let mut args = json!({});
    let mut matched = false;
    if let Some(c) = p.larger.captures(&lower) {
        let n: u64 = c[1].parse().ok()?;
        let mult = match &c[2] {
            "kb" => 1024,
            "mb" => 1024 * 1024,
            _ => 1024 * 1024 * 1024,
        };
        args["min_size"] = json!(n * mult);
        matched = true;
    }
    if let Some(c) = p.recent.captures(&lower) {
        args["modified_within_days"] = json!(c[1].parse::<u64>().ok()?);
        matched = true;
    }
    if let Some(c) = p.named.captures(&rest) {
        args["name"] = json!(c[1].trim());
        matched = true;
    }
    let subject = lower
        .split_whitespace()
        .take_while(|w| {
            !matches!(
                *w,
                "named" | "called" | "larger" | "bigger" | "from" | "in" | "modified" | "changed"
            )
        })
        .collect::<Vec<_>>();
    let subject: Vec<&str> = subject
        .into_iter()
        .filter(|w| !matches!(*w, "files" | "file" | "all"))
        .collect();
    if let [word] = subject.as_slice() {
        let word = word.trim_end_matches('s');
        if let Some((_, exts)) = kind_words().iter().find(|(k, _)| *k == word) {
            args["ext"] = json!(exts);
            matched = true;
        }
    }
    // Anything the patterns don't fully understand goes to the model; so does
    // "find files" with nothing to narrow it.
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
        let hits = tokio::task::spawn_blocking(move || find(&home, &a))
            .await
            .map_err(|_| ToolError::Failed("I couldn't search your files.".into()))?;
        Ok(Outcome::Done {
            message: hits_text(&hits),
            result: None,
        })
    }
}
