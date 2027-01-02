//! `docs.create`, `docs.rewrite` and `docs.export`: Pikko documents, sheets
//! and slides made, rewritten and exported for the apps and the ask bar.
//!
//! Arguments are strict: unknown fields are refused. Only the Rust module or
//! the ask router ever supplies `files`; every path is checked again here.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use pikko_doc::{Kind, save};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::generate::{DocGenerator, GenError, Rewrite, TEMPLATE_NOTICE, source};
use crate::ipc::Where;
use crate::text::strip_control;
use crate::tool::{ActionPlan, Outcome, Tool, ToolContext, ToolError};
use unicode_normalization::char::{canonical_combining_class, is_combining_mark};

use crate::undo::{CommandRunner, UndoError, run_command_with};

const MAX_PROMPT_CHARS: usize = 4000;
const MAX_INSTRUCTION_CHARS: usize = 1000;
const MAX_SELECTION_BYTES: usize = 20 * 1024;
/// Exporting a long document to PDF can take a while.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);

pub fn register(
    reg: &mut crate::tool::Registry,
    generator: Arc<dyn DocGenerator>,
    home: PathBuf,
    runner: Arc<dyn CommandRunner>,
) {
    reg.register(Box::new(DocsCreate::new(generator.clone(), home.clone())));
    reg.register(Box::new(DocsRewrite::new(generator)));
    reg.register(Box::new(DocsExport::new(home, runner)));
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum KindArg {
    Doc,
    Sheet,
    Deck,
}

impl KindArg {
    fn kind(self) -> Kind {
        match self {
            KindArg::Doc => Kind::Doc,
            KindArg::Sheet => Kind::Sheet,
            KindArg::Deck => Kind::Deck,
        }
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Doc => "doc",
        Kind::Sheet => "sheet",
        Kind::Deck => "deck",
    }
}

fn thing(kind: Kind) -> &'static str {
    match kind {
        Kind::Doc => "document",
        Kind::Sheet => "spreadsheet",
        Kind::Deck => "slide deck",
    }
}

fn where_name(w: Where) -> &'static str {
    match w {
        Where::Device => "device",
        Where::Cloud => "cloud",
    }
}

fn gen_refusal(e: GenError) -> Outcome {
    Outcome::Refused {
        message: e.to_string(),
    }
}

fn bad(msg: &str) -> ToolError {
    ToolError::BadArgs(msg.into())
}

// ------------------------------------------------------------------ create

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    kind: KindArg,
    prompt: String,
    #[serde(default)]
    files: Vec<String>,
}

fn parse_create(args: &Value) -> Result<CreateArgs, ToolError> {
    let a: CreateArgs = serde_json::from_value(args.clone()).map_err(|_| {
        bad("I need to know what kind of file (doc, sheet or deck) and what to make.")
    })?;
    let n = a.prompt.chars().count();
    if n == 0 || n > MAX_PROMPT_CHARS {
        return Err(bad("Tell me what to make in up to 4,000 characters."));
    }
    if a.files.len() > source::MAX_SOURCE_FILES {
        return Err(bad("I can read up to 5 files at once."));
    }
    Ok(a)
}

pub struct DocsCreate {
    generator: Arc<dyn DocGenerator>,
    home: PathBuf,
}

impl DocsCreate {
    pub fn new(generator: Arc<dyn DocGenerator>, home: PathBuf) -> Self {
        DocsCreate { generator, home }
    }

    fn sources(&self, files: &[String]) -> Result<Vec<PathBuf>, ToolError> {
        files
            .iter()
            .map(|f| {
                source::check_source(&self.home, f).map_err(|e| ToolError::BadArgs(e.to_string()))
            })
            .collect()
    }
}

/// A safe file name from a title the model chose.
pub(crate) fn file_stem(title: &str) -> String {
    let mapped: String = title
        .chars()
        .map(|c| {
            // Marks (a Tamil or Hindi vowel sign, a virama, an accent typed as
            // its own character) and the joiners are part of the letters.
            if c.is_alphanumeric()
                || is_combining_mark(c)
                || matches!(c, ' ' | '-' | '_' | '(' | ')' | '\u{200c}' | '\u{200d}')
            {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = mapped.split_whitespace().collect();
    let all: Vec<char> = words.join(" ").chars().collect();
    // At most 80 characters, but never cut between a letter and its vowel
    // sign, virama, accent or joiner: step back to the start of that letter.
    let is_part = |c: char| is_combining_mark(c) || matches!(c, '\u{200c}' | '\u{200d}');
    let mut end = all.len().min(80);
    while end > 0 && end < all.len() && is_part(all[end]) {
        end -= 1;
    }
    // A cut that leaves a virama at the end split a joined letter (ka + sha):
    // drop it too. A title that simply ends in one ("தமிழ்") is left alone.
    let cut = end < all.len();
    while cut && end > 0 && canonical_combining_class(all[end - 1]) == 9 {
        end -= 1;
    }
    let joined: String = all[..end].iter().collect();
    // A joiner at either end joins nothing.
    let joined = joined
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{200c}' | '\u{200d}'))
        .to_string();
    // A title with no letter or digit left (only marks, joiners or dashes)
    // would make an invisible or odd name.
    if joined.chars().any(char::is_alphanumeric) {
        joined
    } else {
        "Untitled".into()
    }
}

/// Saves bytes as a new file named after `stem`, never replacing anything:
/// a number is added when the name is taken.
pub(crate) fn write_new(
    dir: &Path,
    stem: &str,
    ext: &str,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    for n in 1..=1000 {
        let name = if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem} {n}.{ext}")
        };
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                let wrote = f.write_all(bytes).and_then(|()| f.sync_all());
                if let Err(e) = wrote {
                    drop(f);
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "too many files with that name",
    ))
}

#[async_trait]
impl Tool for DocsCreate {
    fn name(&self) -> &'static str {
        "docs.create"
    }
    fn action(&self) -> &'static str {
        "docs.create"
    }
    fn description(&self) -> &'static str {
        "Make a new document, spreadsheet or slide deck in the Documents folder."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["kind", "prompt"],
            "properties": {
                "kind": {"enum": ["doc", "sheet", "deck"]},
                "prompt": {"type": "string", "minLength": 1, "maxLength": MAX_PROMPT_CHARS},
                "files": {"type": "array", "maxItems": 5, "items": {"type": "string"}}
            }
        })
    }

    /// Sending files to the cloud asks first.
    fn raise_action(&self, args: &Value, ctx: &ToolContext) -> Option<&'static str> {
        let a = serde_json::from_value::<CreateArgs>(args.clone()).ok()?;
        (!a.files.is_empty() && ctx.will_use_cloud).then_some("online.send")
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let a = parse_create(args)?;
        let paths = self.sources(&a.files)?;
        let details = paths
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        Ok(ActionPlan {
            action: "docs.create".into(),
            summary: format!(
                "Make a new {} from what you asked for",
                thing(a.kind.kind())
            ),
            details,
            needs_undo: false,
            approve_label: None,
        })
    }

    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let a = parse_create(args)?;
        let kind = a.kind.kind();
        let paths = self.sources(&a.files)?;
        let texts = tokio::task::spawn_blocking(move || source::source_texts(&paths))
            .await
            .map_err(|_| ToolError::Failed("The file work was interrupted.".into()))?;
        let texts = match texts {
            Ok(t) => t,
            Err(e) => return Ok(gen_refusal(e)),
        };
        let (container, place, template) =
            match self.generator.generate_noted(kind, &a.prompt, &texts).await {
                Ok(r) => r,
                Err(e) => return Ok(gen_refusal(e)),
            };
        let bytes = match save(&container) {
            Ok(b) => b,
            Err(_) => {
                return Ok(gen_refusal(GenError::Invalid(
                    crate::generate::INVALID_SENTENCE.into(),
                )));
            }
        };
        let title = match &container.body {
            pikko_doc::Body::Doc(d) => d.title.as_str(),
            pikko_doc::Body::Sheet(w) => w.title.as_str(),
            pikko_doc::Body::Deck(d) => d.title.as_str(),
        };
        let stem = file_stem(title);
        let dir = self.home.join("Documents");
        let ext = kind.extension();
        let path = tokio::task::spawn_blocking(move || write_new(&dir, &stem, ext, &bytes))
            .await
            .map_err(|_| ToolError::Failed("The file work was interrupted.".into()))?
            .map_err(|_| {
                ToolError::Failed("I couldn't save that in your Documents folder.".into())
            })?;
        let name = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let message = if template {
            TEMPLATE_NOTICE.to_string()
        } else {
            format!(
                "I made “{}” and saved it in your Documents folder.",
                strip_control(&name, false)
            )
        };
        Ok(Outcome::Done {
            message,
            result: Some(
                json!({"path": path, "kind": kind_name(kind), "where": where_name(place)}),
            ),
        })
    }
}

// ----------------------------------------------------------------- rewrite

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RewriteArgs {
    kind: KindArg,
    selection: String,
    instruction: String,
}

fn parse_rewrite(args: &Value) -> Result<RewriteArgs, ToolError> {
    let a: RewriteArgs = serde_json::from_value(args.clone())
        .map_err(|_| bad("I need the kind, the text you selected and what to change."))?;
    if a.selection.is_empty() || a.selection.len() > MAX_SELECTION_BYTES {
        return Err(bad(
            "The selection has to be between 1 character and 20 KB.",
        ));
    }
    let n = a.instruction.chars().count();
    if n == 0 || n > MAX_INSTRUCTION_CHARS {
        return Err(bad("Tell me what to change in up to 1,000 characters."));
    }
    Ok(a)
}

pub struct DocsRewrite {
    generator: Arc<dyn DocGenerator>,
}

impl DocsRewrite {
    pub fn new(generator: Arc<dyn DocGenerator>) -> Self {
        DocsRewrite { generator }
    }
}

#[async_trait]
impl Tool for DocsRewrite {
    fn name(&self) -> &'static str {
        "docs.rewrite"
    }
    fn action(&self) -> &'static str {
        "docs.rewrite"
    }
    fn description(&self) -> &'static str {
        "Rewrite the text a person selected. Gives back plain text, or cell edits for a sheet."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["kind", "selection", "instruction"],
            "properties": {
                "kind": {"enum": ["doc", "sheet", "deck"]},
                "selection": {"type": "string", "maxLength": MAX_SELECTION_BYTES},
                "instruction": {"type": "string", "minLength": 1, "maxLength": MAX_INSTRUCTION_CHARS}
            }
        })
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let a = parse_rewrite(args)?;
        Ok(ActionPlan {
            action: "docs.rewrite".into(),
            summary: format!("Rewrite the {} text you selected", thing(a.kind.kind())),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }

    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let a = parse_rewrite(args)?;
        let kind = a.kind.kind();
        let (rewrite, place) = match self
            .generator
            .rewrite(kind, &a.selection, &a.instruction)
            .await
        {
            Ok(r) => r,
            Err(e) => return Ok(gen_refusal(e)),
        };
        let result = match (kind, rewrite) {
            (Kind::Sheet, Rewrite::SheetEdits(edits)) => {
                json!({"edits": edits, "where": where_name(place)})
            }
            (Kind::Doc | Kind::Deck, Rewrite::Text(text)) => {
                json!({"text": text, "where": where_name(place)})
            }
            _ => {
                return Ok(gen_refusal(GenError::Invalid(
                    crate::generate::INVALID_SENTENCE.into(),
                )));
            }
        };
        Ok(Outcome::Done {
            message: "Here is the rewrite.".into(),
            result: Some(result),
        })
    }
}

// ------------------------------------------------------------------ export

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Docx,
    Xlsx,
    Pptx,
    Pdf,
}

impl Format {
    fn word(self) -> &'static str {
        match self {
            Format::Docx => "docx",
            Format::Xlsx => "xlsx",
            Format::Pptx => "pptx",
            Format::Pdf => "pdf",
        }
    }
    fn suits(self, kind: Kind) -> bool {
        matches!(
            (kind, self),
            (Kind::Doc, Format::Docx)
                | (Kind::Sheet, Format::Xlsx)
                | (Kind::Deck, Format::Pptx)
                | (_, Format::Pdf)
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportArgs {
    path: String,
    format: Format,
}

fn kind_of_file(path: &Path) -> Option<Kind> {
    match path.extension()?.to_str()?.to_lowercase().as_str() {
        "pikkodoc" => Some(Kind::Doc),
        "pikkosheet" => Some(Kind::Sheet),
        "pikkoslides" => Some(Kind::Deck),
        _ => None,
    }
}

pub struct DocsExport {
    home: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl DocsExport {
    pub fn new(home: PathBuf, runner: Arc<dyn CommandRunner>) -> Self {
        DocsExport { home, runner }
    }

    fn check(&self, args: &Value) -> Result<(PathBuf, Format), ToolError> {
        let a: ExportArgs = serde_json::from_value(args.clone())
            .map_err(|_| bad("I need the file and a format: docx, xlsx, pptx or pdf."))?;
        let path = source::resolve_in_home(&self.home, &a.path)
            .map_err(|e| ToolError::BadArgs(e.to_string()))?;
        let kind = kind_of_file(&path)
            .ok_or_else(|| bad("I can only export Plutos documents, spreadsheets and slides."))?;
        if !a.format.suits(kind) {
            return Err(bad("That format doesn't suit this kind of file."));
        }
        Ok((path, a.format))
    }
}

/// A name beside the source that isn't taken: `Report.docx`, `Report 2.docx`, ...
fn free_sibling(src: &Path, ext: &str) -> Option<PathBuf> {
    let dir = src.parent()?;
    let stem = src.file_stem()?.to_string_lossy().into_owned();
    (1..=1000)
        .map(|n| {
            if n == 1 {
                format!("{stem}.{ext}")
            } else {
                format!("{stem} {n}.{ext}")
            }
        })
        .map(|name| dir.join(name))
        .find(|p| p.symlink_metadata().is_err())
}

#[async_trait]
impl Tool for DocsExport {
    fn name(&self) -> &'static str {
        "docs.export"
    }
    fn action(&self) -> &'static str {
        "docs.export"
    }
    fn description(&self) -> &'static str {
        "Save a copy of a Plutos file as Word, Excel, PowerPoint or PDF, beside the original."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path", "format"],
            "properties": {
                "path": {"type": "string"},
                "format": {"enum": ["docx", "xlsx", "pptx", "pdf"]}
            }
        })
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let (path, format) = self.check(args)?;
        Ok(ActionPlan {
            action: "docs.export".into(),
            summary: format!(
                "Save a {} copy beside the original",
                format.word().to_uppercase()
            ),
            details: vec![
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ],
            needs_undo: false,
            approve_label: None,
        })
    }

    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let (src, format) = self.check(args)?;
        let out = free_sibling(&src, format.word())
            .ok_or_else(|| ToolError::Failed("I couldn't find a free name for the copy.".into()))?;
        let (s, o) = (src.display().to_string(), out.display().to_string());
        // Fixed argv, no shell, and no `--replace`: the program refuses to overwrite.
        match run_command_with(
            &self.runner,
            &["pikko-export", &s, format.word(), &o],
            EXPORT_TIMEOUT,
        )
        .await
        {
            Ok(_) => {}
            Err(UndoError::CommandMissing { .. }) => {
                return Err(ToolError::Failed(
                    "Exporting isn't installed on this computer.".into(),
                ));
            }
            Err(_) => return Err(ToolError::Failed("I couldn't export that file.".into())),
        }
        if !out.is_file() {
            return Err(ToolError::Failed("I couldn't export that file.".into()));
        }
        Ok(Outcome::Done {
            message: "Saved the copy beside the original.".into(),
            result: Some(json!({"path": out})),
        })
    }
}
