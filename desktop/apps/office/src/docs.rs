//! Docs' module: one `DocsModule` per `pikko-app docs` process, with one
//! small session per window.
//!
//! What a session holds: the file the document lives in (and the place a
//! pending Save As chose), the pictures the document uses, the uploads in
//! progress, and the body last handed to the page. Nothing here is shown to a
//! page except plain words, host-issued URLs (`pikko://app/docs/body/<token>`,
//! `pikko://app/docs/asset/<sha256>`) and file names, never paths.
//!
//! Safety rules this file keeps:
//! - a save writes a temporary file beside the target and renames it over, so
//!   a power cut leaves the old file or the new one, never half of one;
//! - a body is parsed with the format's strict parser and `validate`d before
//!   anything is written; a refused body changes nothing;
//! - an export never overwrites (a numbered name is used instead) and runs
//!   `pikko-export` with a fixed command line, no shell, no agentd;
//! - the assistant sees only text the person selected and typed (rewrite), or
//!   the description and files they pointed at (create); a cloud request with
//!   files asks first, on the shell's dock, never in this window.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::{ExportFormat, HandoffStep};
use pikko_apps_common::approval::{self, Events};
use pikko_apps_common::chunks::{Assembler, ChunkError, UploadId};
use pikko_apps_common::invoker::{DocKind, InvokeReply, Invoker, docs_rewrite_args};
use pikko_apps_common::tokens::{existing_file, save_target};
use pikko_apps_core::drafts::{DraftStore, MAX_DRAFT_BYTES, pid_alive, scan_orphans};
use pikko_apps_core::editor::take_after;
use pikko_doc::{
    Align, AssetId, Block, Body, Container, Document, FORMAT_VERSION, Kind, MAX_ASSET_BYTES,
    MAX_BODY_BYTES, MAX_UNPACKED_BYTES, Page, load, save, validate,
};
use pikko_ipc::{Request, Settled, Where};
use pikko_ooxml::{DocxFile, OoxmlError};
use pikko_shell_core::agent::AgentClient;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::onlyoffice::Handoff;
use crate::watch::{self, Editors, Watching};
use pikko_doc::editing::Outside;

/// The extension of Pikko's own document files.
pub const EXTENSION: &str = "pikkodoc";
/// Where the installed export helper is (fixed; the module never searches).
pub const EXPORT_PROGRAM: &str = "/usr/libexec/pikko/pikko-export";
/// How long one export may run.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the module waits for an approval on the dock and the work behind it.
const SETTLE_MAX: Duration = Duration::from_secs(30 * 60);
/// Windows whose sessions are kept; the least recently used is dropped past it.
const MAX_SESSIONS: usize = 16;
/// The most picture bytes one document may hold (the container's own cap is
/// 64 MB unpacked, and the body may take 5 MB of that).
const MAX_PICTURE_BYTES: usize = MAX_UNPACKED_BYTES - MAX_BODY_BYTES - 1024 * 1024;
/// The longest suggestion kept, in characters.
const MAX_SUGGESTION_CHARS: usize = 60_000;
/// How many numbered names an export tries before giving up.
const MAX_EXPORT_NAMES: u32 = 99;

pub const AUTOSAVE_OFF: &str = "Autosave is off for this large document.";
pub const KEPT_TEXT: &str = "I kept your unsaved text.";
const SAVE_FAILED: &str = "I couldn't save, so nothing was changed.";
pub(crate) const SAVE_FIRST: &str = "Save the document first.";
pub(crate) const CHOOSE_FIRST: &str = "Choose where to save first.";
/// Said to a call for a document this window no longer holds: nothing was written.
const ANOTHER_DOC: &str = "Another document is open here now, so nothing was saved.";
/// Said to a call for a window that has closed (nobody is left to read it).
pub(crate) const CLOSED: &str = "That file was closed.";
const NOT_ITS_PICTURE: &str = "Another document is open here now, so the picture wasn't added.";
const TOO_BIG_TO_SAVE: &str = "This document is too big to save. The limit is 5 MB of text, so remove some of it or split it into two documents.";
pub(crate) const NOT_UNDERSTOOD: &str =
    "That document couldn't be understood, so nothing was saved.";
pub(crate) const GENERIC: &str = "Something went wrong. Please try again.";
const HANDOFF: &str =
    "Docs opens its own documents. Word and other Office files can be edited in OnlyOffice.";

/// Word files Docs opens and saves back in their own format (macro and template files open to
/// read only).
pub(crate) const WORD_EXTENSIONS: &[&str] = &["docx", "docm", "dotx"];
/// The most a Word file may weigh to be opened here.
pub(crate) const MAX_OFFICE_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Types that belong to the Office handoff, not to Docs.
const OFFICE_EXTENSIONS: &[&str] = &["doc", "odt", "rtf", "xls", "ods", "pptx", "ppt", "odp"];

static TMP_SEQ: AtomicU32 = AtomicU32::new(0);

struct Session {
    /// Names what this window holds now (see [`next_session`]); 0 until something is opened.
    id: u32,
    /// The file the document lives in; `None` until the first save.
    target: Option<PathBuf>,
    /// Where `DocsSaveAs` chose; becomes `target` once a save succeeds.
    pending: Option<PathBuf>,
    assets: BTreeMap<AssetId, Vec<u8>>,
    uploads: Assembler,
    /// The token and JSON of the body last handed to the page.
    body: Option<(String, Vec<u8>)>,
    /// Set when the document was opened from a Word file: the file itself, kept as it was, and
    /// the document as it read when it was opened or last saved. A save to the same format
    /// changes only what differs from this; a save in Plutos format drops it.
    origin: Option<Origin>,
    /// What this window last read or saved of its file (agent mode only).
    watching: Option<Watching>,
    /// The page was given its window's own kept text, and hasn't said anything
    /// of it since: it may never have arrived.
    resumed: bool,
    used: u64,
}

struct Origin {
    file: DocxFile,
    baseline: Document,
}

impl Session {
    fn new(used: u64) -> Session {
        Session {
            id: next_session(),
            target: None,
            pending: None,
            assets: BTreeMap::new(),
            uploads: Assembler::new(),
            body: None,
            origin: None,
            watching: None,
            resumed: false,
            used,
        }
    }

    fn picture_bytes(&self) -> usize {
        self.assets.values().map(Vec::len).sum()
    }
}

#[derive(Default)]
struct Inner {
    sessions: HashMap<u32, Session>,
    tick: u64,
    /// Windows that are gone for good (see `forget`). Their numbers never come
    /// again, so a call that names one was under way when it closed.
    gone: HashSet<u32>,
    /// The kept text each window was offered last (see `recover_find`):
    /// "Throw it away" there throws away that one only.
    offered: HashMap<u32, Offered>,
}

/// Releases the "one question at a time" flag when dropped.
struct Waiting(Arc<DocsModule>);

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Ok(mut w) = self.0.waiting.lock() {
            *w = false;
        }
    }
}

/// An approval on the dock that is still to be answered.
pub struct Waiter {
    events: Events,
    id: Uuid,
    agent: AgentClient,
    _guard: Waiting,
}

/// What `docs.create` did at once.
pub enum MakeStart {
    /// Made on this device; the new document's path (the host turns it into a
    /// token and opens it).
    Done {
        path: PathBuf,
        place: Option<&'static str>,
    },
    /// The question is on the dock; call [`DocsModule::make_wait`].
    Waiting(Waiter),
}

pub struct DocsModule {
    inner: Mutex<Inner>,
    state_dir: PathBuf,
    drafts: DraftStore,
    pid: u32,
    pid_start: u64,
    export_program: PathBuf,
    handoff: Handoff,
    /// Set while one approval is waiting on the dock.
    waiting: Mutex<bool>,
    /// The editor lock and the outside-change checks (agent mode design 3.3).
    editors: Editors,
}

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A kept text as it was offered: its name, and when it was kept. The same
/// name kept again later holds another text, one that was never offered.
pub(crate) type Offered = (String, i64);

/// Throws away the kept text of `app` that was `offered`, if it is still there
/// as it was then and its run is gone. Nothing else goes.
pub(crate) fn drop_offered(
    state_dir: &Path,
    app: &str,
    drafts: &DraftStore,
    offered: Option<Offered>,
) {
    let Some((doc, saved_at)) = offered else {
        return;
    };
    let still = scan_orphans(state_dir, &pid_alive)
        .iter()
        .any(|d| d.app == app && d.doc == doc && d.saved_at == saved_at);
    if still {
        let _ = drafts.clear(&doc);
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    m.lock().map_err(|_| GENERIC.to_owned())
}

/// A blank document: one empty paragraph.
pub fn blank() -> Document {
    Document {
        format_version: FORMAT_VERSION,
        title: "Untitled".to_owned(),
        page: Page::A4,
        blocks: vec![Block::Paragraph {
            align: Align::Left,
            runs: Vec::new(),
        }],
    }
}

pub(crate) fn mime_of(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// agentd's words without control characters (newlines and tabs kept), cut to `max` characters.
pub(crate) fn text_of(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(max)
        .collect()
}

/// A one-line message from agentd or a helper, at most 300 characters.
pub(crate) fn plain_or(fallback: &str, s: &str) -> String {
    let c: String = s.chars().filter(|c| !c.is_control()).take(300).collect();
    if c.trim().is_empty() {
        fallback.to_owned()
    } else {
        c
    }
}

fn place_word(w: Where) -> &'static str {
    match w {
        Where::Device => "device",
        Where::Cloud => "cloud",
    }
}

/// The result's `where` key (agentd's tag), else the reply's place.
pub(crate) fn where_of(result: Option<&Value>, place: Option<Where>) -> Option<&'static str> {
    match result.and_then(|r| r.get("where")).and_then(Value::as_str) {
        Some("device") => Some("device"),
        Some("cloud") => Some("cloud"),
        _ => place.map(place_word),
    }
}

pub(crate) fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn chunk_words(e: ChunkError) -> String {
    match e {
        ChunkError::OverCap => TOO_BIG_TO_SAVE.to_owned(),
        other => other.words().to_owned(),
    }
}

/// Why a save was refused: the file is marked read-only.
#[derive(Debug)]
struct ReadOnly;

impl std::fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the file is read-only")
    }
}

impl std::error::Error for ReadOnly {}

/// Writes `bytes` to a temporary file beside `target`, then renames it over.
/// A file marked read-only is refused, not replaced; any other keeps its
/// permissions, owner and attributes (`take_after`). The temporary name is
/// short and does not use the target's, so a name the disk takes can be saved.
pub(crate) fn write_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| io::Error::other("no folder"))?;
    if std::fs::metadata(target).is_ok_and(|m| m.permissions().readonly()) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, ReadOnly));
    }
    let old = match std::fs::File::open(target) {
        Ok(f) => Some(f),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let mode = if old.is_some() { 0o600 } else { 0o666 };
    // A name another program left (a crashed one's, with this number) is not
    // ours: it is skipped, never written over or removed.
    let mut tries = 0;
    let (tmp, mut f) = loop {
        let tmp = dir.join(format!(
            ".pikko-save-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
        {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 1000 => tries += 1,
            Err(e) => return Err(e),
        }
    };
    // From here the file is ours.
    let done = (|| {
        f.write_all(bytes)?;
        if let Some(old) = &old {
            take_after(&f, old)?;
        }
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, target)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return done;
    }
    // Best effort: make the rename itself durable.
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

pub(crate) fn save_words(e: &io::Error) -> String {
    if e.get_ref().is_some_and(|i| i.is::<ReadOnly>()) {
        return "That file is read-only, so I left it as it is. Save it under another name."
            .to_owned();
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied => {
            "I'm not allowed to save there, so nothing was changed.".to_owned()
        }
        io::ErrorKind::StorageFull => {
            "There isn't enough room to save this, so nothing was changed.".to_owned()
        }
        _ => SAVE_FAILED.to_owned(),
    }
}

/// Image blocks whose picture is not in `assets` become a line of text, so
/// text kept without its pictures can still be opened. Returns how many.
fn drop_missing_pictures(d: &mut Document, assets: &BTreeMap<AssetId, Vec<u8>>) -> usize {
    let mut dropped = 0;
    for b in &mut d.blocks {
        let missing = matches!(b, Block::Image { asset, .. } if !assets.contains_key(asset));
        if missing {
            let alt = match b {
                Block::Image { alt, .. } => alt.clone(),
                _ => String::new(),
            };
            let text = if alt.is_empty() {
                "(a picture that couldn't be kept)".to_owned()
            } else {
                format!("(picture: {alt})")
            };
            *b = Block::Paragraph {
                align: Align::Left,
                runs: vec![pikko_doc::Run::plain(&text)],
            };
            dropped += 1;
        }
    }
    dropped
}

/// Reads one of the templates shipped in the package: a file of Plutos's own
/// in a fixed folder, so it is not checked against a window's roots. It is
/// loaded and validated exactly as a file the person opened would be.
pub(crate) fn read_template(path: &Path, want: Kind) -> Result<Container, String> {
    let gone = || "That template isn't available. Plutos may need repairing.".to_owned();
    let len = std::fs::metadata(path).map_err(|_| gone())?.len();
    if len > (MAX_UNPACKED_BYTES as u64) + 1024 * 1024 {
        return Err(gone());
    }
    let bytes = std::fs::read(path).map_err(|_| gone())?;
    let c = load(&bytes).map_err(|e| e.to_string())?;
    validate(&c).map_err(|e| e.to_string())?;
    if c.kind != want {
        return Err("That template belongs in another editor.".to_owned());
    }
    Ok(c)
}

impl DocsModule {
    /// `state_dir` is the drafts folder (`$XDG_STATE_HOME/pikko/drafts`);
    /// `pid` and `pid_start` name this process as the owner of its drafts.
    pub fn new(
        state_dir: PathBuf,
        pid: u32,
        pid_start: u64,
        export_program: PathBuf,
    ) -> Arc<DocsModule> {
        Self::new_with_agent_mode(
            state_dir,
            pid,
            pid_start,
            export_program,
            watch::agent_mode_from_env(),
        )
    }

    /// [`DocsModule::new`] with agent mode named: on, the module watches each open file and
    /// keeps the editor lock; off, nothing is watched or written.
    pub fn new_with_agent_mode(
        state_dir: PathBuf,
        pid: u32,
        pid_start: u64,
        export_program: PathBuf,
        agent_mode: bool,
    ) -> Arc<DocsModule> {
        // The editor records sit beside the drafts folder, in `$XDG_STATE_HOME/pikko`.
        let pikko_state = state_dir.parent().unwrap_or(&state_dir).to_path_buf();
        Arc::new(DocsModule {
            inner: Mutex::new(Inner::default()),
            drafts: DraftStore::new(&state_dir, "docs", pid, pid_start),
            pid_start,
            state_dir,
            pid,
            handoff: Handoff::new(export_program.clone()),
            export_program,
            waiting: Mutex::new(false),
            editors: Editors::new(&pikko_state, pid, pid_start, agent_mode),
        })
    }

    /// Where this process keeps unsaved work, and who it is: Slides keeps its
    /// own drafts in the same folder, under its own name.
    pub(crate) fn draft_home(&self) -> (PathBuf, u32, u64) {
        (self.state_dir.clone(), self.pid, self.pid_start)
    }

    /// Starts window `win`'s session over for another document: it lets go of
    /// the file it had and of the text kept for it. That text is the last
    /// document's; a page that starts again would be given it as this one's.
    /// Text the page may never have shown isn't given up: it is set aside.
    fn reset(&self, win: u32, s: &mut Session) {
        if let Some(w) = s.watching.take() {
            self.editors.close(win, &w);
        }
        match self.own_draft(win) {
            Some(d) if s.resumed => self.set_aside(win, &d),
            _ => {
                let _ = self.drafts.clear(&self.draft_key(win));
            }
        }
        let used = s.used;
        *s = Session::new(used);
    }

    /// Window `win` is gone for good (its tab or window closed; a page that
    /// only starts again keeps its number). Its session, its watcher and its
    /// kept text go, and a call for it that is still under way brings none of
    /// them back. `keep_draft`: the person wasn't asked about that text, so it
    /// waits for a later run.
    pub fn forget(&self, win: u32, keep_draft: bool) {
        let Ok(mut inner) = lock(&self.inner) else {
            return;
        };
        inner.gone.insert(win);
        inner.offered.remove(&win);
        if let Some(w) = inner.sessions.remove(&win).and_then(|s| s.watching) {
            self.editors.close(win, &w);
        }
        if !keep_draft {
            let _ = self.drafts.clear(&self.draft_key(win));
        }
    }

    /// Moves the window's kept text out of its slot, which the next document
    /// takes. A later run offers it as any kept text.
    fn set_aside(&self, win: u32, draft: &pikko_apps_core::drafts::Draft) {
        let aside = format!("{}-unread", self.draft_key(win));
        let moved = self.drafts.write(&aside, &draft.text, draft.saved_at);
        if moved.is_ok() {
            let _ = self.drafts.clear(&self.draft_key(win));
        }
    }

    fn draft_key(&self, win: u32) -> String {
        format!("w{}-{}", self.pid, win)
    }

    /// Runs `f` on window `win`'s session, making it (and dropping the least
    /// recently used one past [`MAX_SESSIONS`]) when there is none.
    fn with<T>(
        &self,
        win: u32,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut inner = lock(&self.inner)?;
        if inner.gone.contains(&win) {
            return Err(CLOSED.to_owned());
        }
        inner.tick += 1;
        let tick = inner.tick;
        if !inner.sessions.contains_key(&win) {
            if inner.sessions.len() >= MAX_SESSIONS
                && let Some(oldest) = inner
                    .sessions
                    .iter()
                    .min_by_key(|(_, s)| s.used)
                    .map(|(k, _)| *k)
            {
                inner.sessions.remove(&oldest);
            }
            // Nothing was opened in it yet (or it was dropped): it has no name.
            let s = Session {
                id: 0,
                ..Session::new(tick)
            };
            inner.sessions.insert(win, s);
        }
        let s = inner
            .sessions
            .get_mut(&win)
            .ok_or_else(|| GENERIC.to_owned())?;
        s.used = tick;
        f(s)
    }

    /// [`DocsModule::with`], for a call about the document `doc` names (the
    /// `doc` of the reply that opened it): refused once the window holds
    /// another one.
    fn with_doc<T>(
        &self,
        win: u32,
        doc: u32,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_doc_or(win, doc, ANOTHER_DOC, f)
    }

    /// [`DocsModule::with_doc`], refusing with `words`.
    fn with_doc_or<T>(
        &self,
        win: u32,
        doc: u32,
        words: &str,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with(win, |s| {
            // Its session was dropped: the page still has the document, and Save
            // As can still keep it (there is no file to write over).
            if s.id == 0 {
                s.id = doc;
            }
            if s.id != doc {
                return Err(words.to_owned());
            }
            f(s)
        })
    }

    /// Refuses, before a dialog is shown for it, a document that isn't open any more.
    pub fn still_open(&self, win: u32, doc: u32) -> Result<(), String> {
        self.with_doc(win, doc, |_| Ok(()))
    }

    /// The file the document `doc` names is in, when it has one and that is
    /// still there.
    pub fn file_of(&self, win: u32, doc: u32, roots: &Roots) -> Option<PathBuf> {
        let file = self.with_doc(win, doc, |s| Ok(s.target.clone())).ok()??;
        existing_file(roots, &file).ok()
    }

    /// A file for the dynamic resolver: `docs/body/<token>` or
    /// `docs/asset/<sha256>`.
    pub fn content(&self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        let inner = self.inner.lock().ok()?;
        if let Some(token) = key.strip_prefix("docs/body/") {
            return inner.sessions.values().find_map(|s| {
                s.body
                    .as_ref()
                    .filter(|(t, _)| t == token)
                    .map(|(_, b)| (b.clone(), "text/javascript"))
            });
        }
        if let Some(hex) = key.strip_prefix("docs/asset/") {
            let id = AssetId(hex.to_owned());
            if !id.is_well_formed() {
                return None;
            }
            return inner.sessions.values().find_map(|s| {
                let bytes = s.assets.get(&id)?;
                Some((bytes.clone(), mime_of(bytes)?))
            });
        }
        None
    }

    // ------------------------------------------------------ open and new

    /// `doc` as the page loads it. Made before the window lets go of what it
    /// holds, so a document that can't be shown never takes its place.
    fn script_of(doc: &Document) -> Result<Vec<u8>, String> {
        let body = serde_json::to_vec(doc).map_err(|_| GENERIC.to_owned())?;
        if body.len() > MAX_BODY_BYTES {
            return Err("That document is too big to open.".to_owned());
        }
        // The page may not fetch (its policy has `connect-src 'none'`), so the
        // body is served as a script that hands the text to `JSON.parse`: a
        // string literal can't end early, whatever the document says.
        let text = String::from_utf8(body).map_err(|_| GENERIC.to_owned())?;
        let literal = serde_json::to_string(&text).map_err(|_| GENERIC.to_owned())?;
        Ok(format!("window.__pikkoDocsBody=JSON.parse({literal});").into_bytes())
    }

    /// The reply for a document now open in a window. Its `doc` names it: the
    /// calls that write carry it back.
    fn hand_over(s: &mut Session, script: Vec<u8>, name: &str, saved: bool) -> Value {
        let token = Uuid::new_v4().simple().to_string();
        let url = format!("pikko://app/docs/body/{token}");
        s.body = Some((token, script));
        json!({ "doc": s.id, "body_url": url, "name": name, "saved": saved })
    }

    /// A new, blank, unsaved document.
    pub fn new_doc(&self, win: u32) -> Result<Value, String> {
        let script = Self::script_of(&blank())?;
        self.with(win, |s| {
            self.reset(win, s);
            Ok(Self::hand_over(s, script, "Untitled", false))
        })
    }

    /// A new, unsaved document that starts as a copy of a template from the
    /// package (`path` is the package's own file, never a page's). It has no
    /// file behind it, so Save asks where to keep it.
    pub fn new_from_template(&self, win: u32, path: &Path, title: &str) -> Result<Value, String> {
        let c = read_template(path, Kind::Doc)?;
        let Body::Doc(doc) = c.body else {
            return Err("That template isn't a document.".to_owned());
        };
        let script = Self::script_of(&doc)?;
        self.with(win, |s| {
            self.reset(win, s);
            s.assets = c.assets;
            Ok(Self::hand_over(s, script, title, false))
        })
    }

    /// Opens a file the person chose. `path` came from a token the host
    /// resolved; it is checked against `roots` again here. A Word or other
    /// Office file is not imported: the reply says so (`handoff`).
    pub fn open(&self, win: u32, path: &Path, roots: &Roots) -> Result<Value, String> {
        let path = existing_file(roots, path)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if WORD_EXTENSIONS.contains(&ext.as_str()) {
            return self.open_word(win, &path);
        }
        if OFFICE_EXTENSIONS.contains(&ext.as_str()) {
            return Ok(
                json!({ "handoff": "onlyoffice", "message": HANDOFF, "name": file_name(&path) }),
            );
        }
        match ext.as_str() {
            EXTENSION => {}
            "pikkosheet" | "xlsx" | "xlsm" | "xltx" => {
                return Err("That's a spreadsheet. Open it in Sheets.".to_owned());
            }
            "pikkoslides" => return Err("That's a slide deck. Open it in Slides.".to_owned()),
            _ => return Err("Docs can't open that kind of file.".to_owned()),
        }
        let len = std::fs::metadata(&path)
            .map_err(|_| "That file isn't available any more.".to_owned())?
            .len();
        if len > (MAX_UNPACKED_BYTES as u64) + 1024 * 1024 {
            return Err("That document is too big to open.".to_owned());
        }
        let before = watch::mtime_before_read(&path);
        let bytes = std::fs::read(&path).map_err(|_| "I couldn't read that file.".to_owned())?;
        let c = load(&bytes).map_err(|e| e.to_string())?;
        validate(&c).map_err(|e| e.to_string())?;
        let Body::Doc(doc) = c.body else {
            return Err("That file isn't a document.".to_owned());
        };
        let name = stem(&path);
        let script = Self::script_of(&doc)?;
        self.with(win, |s| {
            self.reset(win, s);
            s.assets = c.assets;
            s.watching = self.editors.opened(win, &path, before, &bytes);
            s.target = Some(path);
            Ok(Self::hand_over(s, script, &name, true))
        })
    }

    /// Opens a Word file: read into a Plutos document for the page, with the file itself kept
    /// untouched behind it. A macro file or a template opens to read only.
    fn open_word(&self, win: u32, path: &Path) -> Result<Value, String> {
        let len = std::fs::metadata(path)
            .map_err(|_| "That file isn't available any more.".to_owned())?
            .len();
        if len > MAX_OFFICE_FILE_BYTES {
            return Err("That Word file is too big to open here.".to_owned());
        }
        let before = watch::mtime_before_read(path);
        let bytes = std::fs::read(path).map_err(|_| "I couldn't read that file.".to_owned())?;
        let mut file = DocxFile::open(&bytes).map_err(|e| e.to_string())?;
        let (doc, assets) = file.view().map_err(|e| e.to_string())?;
        validate(&Container {
            kind: Kind::Doc,
            body: Body::Doc(doc.clone()),
            assets: assets.clone(),
        })
        .map_err(|e| format!("This Word file can't be opened here: {e}"))?;
        let mut notes: Vec<String> = Vec::new();
        if let Some(r) = file.read_only() {
            notes.push(r.words().to_owned());
        }
        if let Ok(info) = file.info() {
            let mut extra = Vec::new();
            if !info.headers.is_empty() || !info.footers.is_empty() {
                extra.push("headers and footers".to_owned());
            }
            if !info.comments.is_empty() {
                extra.push(format!("{} comments", info.comments.len()));
            }
            if !extra.is_empty() {
                notes.push(format!(
                    "This file also has {}. They stay in the file as they are.",
                    extra.join(" and ")
                ));
            }
        }
        let name = file_name(path);
        let read_only = file.read_only().is_some();
        let script = Self::script_of(&doc)?;
        self.with(win, |s| {
            self.reset(win, s);
            s.assets = assets;
            s.watching = self.editors.opened(win, path, before, &bytes);
            s.target = Some(path.to_path_buf());
            s.origin = Some(Origin {
                file,
                baseline: doc,
            });
            let mut r = Self::hand_over(s, script, &name, true);
            r["format"] = json!("docx");
            r["read_only"] = json!(read_only);
            if !notes.is_empty() {
                r["notice"] = json!(notes.join(" "));
            }
            Ok(r)
        })
    }

    // ------------------------------------------------- the file changing outside

    /// Run on every window focus and every two seconds while the window shows. `unsaved` is
    /// whether the page holds edits the file does not. The reply's `state` is `off` (agent mode
    /// is off or nothing is watched), `same`, `reloaded` (the document as the file now is, in
    /// the shape of an open), `ask` (the page asks which to keep) or `gone`.
    pub fn look(&self, win: u32, unsaved: bool, roots: &Roots) -> Result<Value, String> {
        let outside = self.with(win, |s| {
            let Some(w) = s.watching.as_mut() else {
                return Ok((Outside::Unchanged, None));
            };
            Ok((
                self.editors.look(win, w, unsaved),
                Some(w.file().to_path_buf()),
            ))
        })?;
        match outside {
            (_, None) if !self.editors.enabled() => Ok(json!({ "state": "off" })),
            (_, None) => Ok(json!({ "state": "same" })),
            (Outside::Unchanged, _) => Ok(json!({ "state": "same" })),
            (Outside::Gone, _) => Ok(json!({ "state": "gone" })),
            (Outside::Ask, _) => Ok(json!({ "state": "ask" })),
            (Outside::Reload, Some(path)) => {
                let mut r = self.open(win, &path, roots)?;
                r["state"] = json!("reloaded");
                r["notice"] = json!("Updated: something else changed this file.");
                Ok(r)
            }
        }
    }

    /// The person chose to keep their edits of the document `doc` names over
    /// its file's change.
    pub fn keep_mine(&self, win: u32, doc: u32) -> Result<Value, String> {
        self.with_doc(win, doc, |s| {
            if let Some(w) = s.watching.as_mut() {
                self.editors.keep_mine(win, w);
            }
            Ok(json!({ "state": "kept" }))
        })
    }

    /// The person chose the file as it now is over their unsaved edits.
    pub fn take_theirs(&self, win: u32, roots: &Roots) -> Result<Value, String> {
        let path = self
            .with(win, |s| {
                Ok(s.watching.as_ref().map(|w| w.file().to_path_buf()))
            })?
            .ok_or_else(|| GENERIC.to_owned())?;
        let mut r = self.open(win, &path, roots)?;
        r["state"] = json!("reloaded");
        Ok(r)
    }

    // ------------------------------------------------------------- uploads

    /// Opens an upload of exactly `total` bytes of the document `doc` names; `{ upload }`.
    pub fn save_begin(&self, win: u32, doc: u32, total: u32) -> Result<Value, String> {
        self.with_doc(win, doc, |s| {
            let id = s
                .uploads
                .begin(total as usize, MAX_BODY_BYTES)
                .map_err(chunk_words)?;
            Ok(json!({ "upload": id.0 }))
        })
    }

    pub fn save_chunk(
        &self,
        win: u32,
        doc: u32,
        upload: u32,
        seq: u32,
        text: &str,
    ) -> Result<Value, String> {
        self.with_doc(win, doc, |s| {
            s.uploads
                .put(UploadId(upload), seq, text)
                .map_err(chunk_words)?;
            Ok(Value::Null)
        })
    }

    /// The upload is whole: parse, validate and write the document's file. `id` names the
    /// document it was made from; the file to write is taken in the same step that checks it is
    /// still the one open, so the write can't go to the file of one opened later. One opened
    /// from a Word file goes back into that file, changing only what was changed; Save As in
    /// Plutos format writes a Plutos document and the Word file is left as it was.
    pub fn save_end(&self, win: u32, id: u32, upload: u32, roots: &Roots) -> Result<Value, String> {
        self.save_end_then(win, id, upload, roots, || {})
    }

    /// `save_end`, with `written` run once the file is on disk and before the
    /// window's document hears of it (tests put an open there).
    fn save_end_then(
        &self,
        win: u32,
        id: u32,
        upload: u32,
        roots: &Roots,
        written: impl FnOnce(),
    ) -> Result<Value, String> {
        let (target, bytes, word) = self.with_doc(win, id, |s| {
            let text = s.uploads.finish(UploadId(upload)).map_err(chunk_words)?;
            let doc: Document =
                serde_json::from_str(&text).map_err(|_| NOT_UNDERSTOOD.to_owned())?;
            let target = s
                .pending
                .clone()
                .or_else(|| s.target.clone())
                .ok_or_else(|| CHOOSE_FIRST.to_owned())?;
            // A file that changed from outside and was not answered is never written over.
            if let Some(w) = s.watching.as_ref().filter(|w| w.file() == target) {
                self.editors.allow_save(w)?;
            }
            let target_ext = target
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if s.origin.is_some() && WORD_EXTENSIONS.contains(&target_ext.as_str()) {
                let c = container_of(s, doc.clone());
                validate(&c).map_err(|e| e.to_string())?;
                let origin = s.origin.as_mut().ok_or_else(|| GENERIC.to_owned())?;
                if let Some(r) = origin.file.read_only() {
                    return Err(r.words().to_owned());
                }
                origin
                    .file
                    .apply_view(&origin.baseline, &doc)
                    .map_err(|e| e.to_string())?;
                let bytes = origin.file.save().map_err(|e: OoxmlError| e.to_string())?;
                origin.baseline = origin.file.view().map_err(|e| e.to_string())?.0;
                return Ok((target, bytes, true));
            }
            let c = container_of(s, doc);
            validate(&c).map_err(|e| e.to_string())?;
            let bytes = save(&c).map_err(|e| e.to_string())?;
            Ok((target, bytes, false))
        })?;
        // Checked again just before writing: inside the roots, a plain name, the document's
        // own extension, and not a link or a folder.
        let ext = if word {
            target
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("docx")
                .to_ascii_lowercase()
        } else {
            EXTENSION.to_owned()
        };
        let target = save_target(roots, &target, &ext)?;
        write_atomic(&target, &bytes).map_err(|e| save_words(&e))?;
        written();
        let name = file_name(&target);
        self.with(win, |s| {
            // Another document was opened meanwhile: neither this file nor the
            // window's draft is this one's.
            if s.id != id {
                return Ok(());
            }
            if let Some(old) = s.watching.take() {
                self.editors.close(win, &old);
            }
            s.watching = self.editors.saved(win, &target, &bytes);
            s.target = Some(target);
            s.pending = None;
            if !word {
                // Saved in Plutos format: from here the document is a Plutos document.
                s.origin = None;
            }
            let _ = self.drafts.clear(&self.draft_key(win));
            Ok(())
        })?;
        Ok(json!({ "name": name, "saved": true }))
    }

    /// Keeps a place chosen by the Save As dialog for the next save of the
    /// document `doc` names. `path` came from a save token the host resolved.
    pub fn choose_target(&self, win: u32, doc: u32, path: PathBuf) -> Result<Value, String> {
        let name = file_name(&path);
        self.with_doc(win, doc, |s| {
            s.pending = Some(path);
            Ok(json!({ "name": name }))
        })
    }

    // -------------------------------------------------------------- drafts

    /// The upload is the autosave text; it goes to this window's draft slot.
    /// Text over the draft journal's cap is not kept, and says so. The slot is
    /// the window's, whatever it holds, so it is written while `doc` can't be
    /// replaced, and emptied in the step that replaces it (see
    /// [`DocsModule::reset`]): a later document never finds this one's text there.
    pub fn draft_end(&self, win: u32, doc: u32, upload: u32) -> Result<Value, String> {
        self.with_doc(win, doc, |s| {
            let text = s.uploads.finish(UploadId(upload)).map_err(chunk_words)?;
            if text.len() > MAX_DRAFT_BYTES {
                return Err(AUTOSAVE_OFF.to_owned());
            }
            self.drafts
                .write(&self.draft_key(win), &text, now_unix())
                .map_err(|_| "I couldn't keep your changes just now.".to_owned())?;
            s.resumed = false;
            Ok(Value::Null)
        })
    }

    pub fn draft_clear(&self, win: u32, doc: u32) -> Result<Value, String> {
        self.with_doc(win, doc, |_| {
            let _ = self.drafts.clear(&self.draft_key(win));
            Ok(Value::Null)
        })
    }

    /// The newest draft of ours whose owner is gone.
    fn newest_orphan(&self) -> Option<pikko_apps_core::drafts::Draft> {
        scan_orphans(&self.state_dir, &pid_alive)
            .into_iter()
            .filter(|d| d.app == "docs")
            .max_by_key(|d| d.saved_at)
    }

    /// This window's own autosave draft, when this process still holds it
    /// (the page was released while hidden and has started again).
    fn own_draft(&self, win: u32) -> Option<pikko_apps_core::drafts::Draft> {
        self.drafts.read(&self.draft_key(win))
    }

    /// Whether text from an earlier run was kept (`{ found, message }`), or
    /// whether this window already holds unsaved text of its own (`{ own }`).
    pub fn recover_find(&self, win: u32) -> Value {
        if self.own_draft(win).is_some() {
            return json!({ "found": false, "own": true });
        }
        match self.newest_orphan() {
            Some(d) => {
                if let Ok(mut inner) = lock(&self.inner) {
                    inner.offered.insert(win, (d.doc, d.saved_at));
                }
                json!({ "found": true, "message": KEPT_TEXT })
            }
            None => json!({ "found": false }),
        }
    }

    /// Opens the kept text as a new, unsaved document. The draft goes only
    /// once the text is open; pictures were never in a draft and are replaced
    /// by a line saying so.
    pub fn recover_take(&self, win: u32) -> Result<Value, String> {
        if let Some(draft) = self.own_draft(win) {
            return self.resume(win, &draft);
        }
        let Some(draft) = self.newest_orphan() else {
            return Err("There's no kept text to open.".to_owned());
        };
        let mut doc: Document = serde_json::from_str(&draft.text)
            .map_err(|_| "The kept text couldn't be read, so I left it where it is.".to_owned())?;
        let dropped = drop_missing_pictures(&mut doc, &BTreeMap::new());
        validate(&container_of_blank(doc.clone()))
            .map_err(|_| "The kept text couldn't be read, so I left it where it is.".to_owned())?;
        let script = Self::script_of(&doc)?;
        let reply = self.with(win, |s| {
            self.reset(win, s);
            let mut r = Self::hand_over(s, script, "Recovered text", false);
            r["pictures_lost"] = json!(dropped);
            Ok(r)
        })?;
        let _ = self.drafts.clear(&draft.doc);
        Ok(reply)
    }

    /// [`DocsModule::resume_own`], with nothing lost though it can't be read.
    fn resume(&self, win: u32, draft: &pikko_apps_core::drafts::Draft) -> Result<Value, String> {
        self.resume_own(win, &draft.text).inspect_err(|_| {
            // Unless its window has closed: what becomes of it is settled.
            if let Ok(inner) = lock(&self.inner)
                && !inner.gone.contains(&win)
            {
                self.set_aside(win, draft);
            }
        })
    }

    /// Puts back this window's own unsaved text. The session (file, Save As
    /// choice, pictures) is kept, and so is the draft until a save clears it.
    fn resume_own(&self, win: u32, text: &str) -> Result<Value, String> {
        let unreadable =
            || "Your unsaved text couldn't be read, so I left it where it is.".to_owned();
        let mut doc: Document = serde_json::from_str(text).map_err(|_| unreadable())?;
        self.with(win, |s| {
            let lost = drop_missing_pictures(&mut doc, &s.assets);
            let c = Container {
                kind: Kind::Doc,
                body: Body::Doc(doc.clone()),
                assets: s.assets.clone(),
            };
            validate(&c).map_err(|_| unreadable())?;
            let (name, has_file) = match &s.target {
                Some(p) => (stem(p), true),
                None => ("Untitled".to_owned(), false),
            };
            let mut r = Self::hand_over(s, Self::script_of(&doc)?, &name, has_file);
            r["pictures_lost"] = json!(lost);
            r["resumed"] = json!(true);
            s.resumed = true;
            Ok(r)
        })
    }

    /// Throws away the kept text window `win` was offered (the person said
    /// so). Any other kept text stays, and is offered next.
    pub fn recover_drop(&self, win: u32) -> Value {
        let offered = lock(&self.inner)
            .ok()
            .and_then(|mut inner| inner.offered.remove(&win));
        drop_offered(&self.state_dir, "docs", &self.drafts, offered);
        Value::Null
    }

    // ------------------------------------------------------------ pictures

    /// Keeps a PNG or JPEG the person chose for the document `doc` names.
    /// `path` came from a token the host resolved. The picture is checked the
    /// way a save would check it.
    pub fn add_image(
        &self,
        win: u32,
        doc: u32,
        path: &Path,
        roots: &Roots,
    ) -> Result<Value, String> {
        let path = existing_file(roots, path)?;
        let len = std::fs::metadata(&path)
            .map_err(|_| "That file isn't available any more.".to_owned())?
            .len();
        if len > MAX_ASSET_BYTES as u64 {
            return Err("That picture is over 20 MB.".to_owned());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .and_then(|f| f.take(MAX_ASSET_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| "I couldn't read that picture.".to_owned())?;
        if bytes.len() > MAX_ASSET_BYTES {
            return Err("That picture is over 20 MB.".to_owned());
        }
        if mime_of(&bytes).is_none() {
            return Err("Docs can use PNG and JPEG pictures.".to_owned());
        }
        let id = AssetId::of(&bytes);
        // The same check a save makes (size in pixels, header), on its own.
        let mut probe = container_of_blank(blank());
        if let Body::Doc(d) = &mut probe.body {
            d.blocks.push(Block::Image {
                asset: id.clone(),
                alt: String::new(),
                width_pct: 100,
            });
        }
        probe.assets.insert(id.clone(), bytes.clone());
        validate(&probe).map_err(|e| e.to_string())?;
        self.with_doc_or(win, doc, NOT_ITS_PICTURE, |s| {
            if !s.assets.contains_key(&id) && s.picture_bytes() + bytes.len() > MAX_PICTURE_BYTES {
                return Err("This document already holds as many pictures as it can.".to_owned());
            }
            s.assets.insert(id.clone(), bytes);
            Ok(json!({ "asset": id.0, "url": format!("pikko://app/docs/asset/{}", id.0) }))
        })
    }

    // -------------------------------------------------------------- export

    /// Writes a Word or PDF copy beside the saved document `doc` names. Never
    /// over another file: a taken name gets a number. No assistant is involved.
    pub async fn export(
        &self,
        win: u32,
        doc: u32,
        format: ExportFormat,
        roots: &Roots,
    ) -> Result<Value, String> {
        let target = self.with_doc(win, doc, |s| {
            s.target.clone().ok_or_else(|| SAVE_FIRST.to_owned())
        })?;
        let input = existing_file(roots, &target).map_err(|_| SAVE_FIRST.to_owned())?;
        let (word, ext) = match format {
            ExportFormat::Docx => ("docx", "docx"),
            ExportFormat::Pdf => ("pdf", "pdf"),
        };
        let dir = input
            .parent()
            .ok_or_else(|| GENERIC.to_owned())?
            .to_path_buf();
        let base = stem(&input);
        let mut out = None;
        for n in 1..=MAX_EXPORT_NAMES {
            let name = if n == 1 {
                format!("{base}.{ext}")
            } else {
                format!("{base} ({n}).{ext}")
            };
            let candidate = dir.join(&name);
            if std::fs::symlink_metadata(&candidate).is_err() {
                out = Some((candidate, name));
                break;
            }
        }
        let Some((out, name)) = out else {
            return Err(
                "There are too many copies of this document in that folder already.".to_owned(),
            );
        };
        // Fixed command line: input, format word, output. No `--replace`.
        let mut child = tokio::process::Command::new(&self.export_program)
            .arg(&input)
            .arg(word)
            .arg(&out)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Exporting isn't installed on this computer.".to_owned())?;
        let status = tokio::time::timeout(EXPORT_TIMEOUT, child.wait())
            .await
            .map_err(|_| "That took too long, so I stopped. Nothing was changed.".to_owned())?
            .map_err(|_| GENERIC.to_owned())?;
        if !status.success() {
            return Err("I couldn't make that copy. Your document wasn't changed.".to_owned());
        }
        Ok(json!({ "name": name, "format": word }))
    }

    // ------------------------------------------------------- OnlyOffice

    /// Heavy editing in OnlyOffice, on a copy of the saved document. The page
    /// saves first; the copy is not synced back.
    pub async fn edit_in_onlyoffice(
        &self,
        win: u32,
        step: HandoffStep,
        roots: &Roots,
    ) -> Result<Value, String> {
        match step {
            HandoffStep::Check => Ok(self.handoff.check().await),
            HandoffStep::Install => self.handoff.install(),
            HandoffStep::Open => {
                let target = self.with(win, |s| {
                    s.target.clone().ok_or_else(|| SAVE_FIRST.to_owned())
                })?;
                let input = existing_file(roots, &target).map_err(|_| SAVE_FIRST.to_owned())?;
                self.handoff.open(&input, "docx").await
            }
        }
    }

    // --------------------------------------------------------------- the ask

    /// Asks agentd to rewrite `selection` as `instruction` says (`docs.rewrite`,
    /// kind `doc`). Only text the person selected and typed is sent, never a
    /// path. The reply is `{ text, where }`, or `{ refused }` with agentd's
    /// plain words (no model, offline, over the cap).
    pub async fn ask(
        &self,
        agent: &AgentClient,
        instruction: &str,
        selection: &str,
    ) -> Result<Value, String> {
        let args = docs_rewrite_args(DocKind::Doc, selection, instruction)?;
        let reply = Invoker::docs(agent.clone())
            .call("docs.rewrite", args)
            .await
            .map_err(|e| e.words().to_owned())?;
        match reply {
            InvokeReply::Done { result, place } => {
                let place = where_of(result.as_ref(), place);
                let text = result
                    .as_ref()
                    .and_then(|r| r.get("text"))
                    .and_then(Value::as_str);
                match text {
                    Some(t) if !t.trim().is_empty() => {
                        Ok(json!({ "text": text_of(t, MAX_SUGGESTION_CHARS), "where": place }))
                    }
                    _ => Err("The assistant didn't give any text back.".to_owned()),
                }
            }
            InvokeReply::Refused(m) => {
                Ok(json!({ "refused": plain_or("The assistant couldn't do that right now.", &m) }))
            }
            InvokeReply::NeedsApproval(na) => {
                // `docs.rewrite` never asks; if it does, nobody can answer, so decline.
                let _ = agent.call(Request::Decline { id: na.id }).await;
                Err(
                    "The assistant asked for something unexpected, so nothing was changed."
                        .to_owned(),
                )
            }
        }
    }

    // ------------------------------------------------------ make from a prompt

    fn take_waiting(self: &Arc<Self>) -> Result<Waiting, String> {
        let mut w = lock(&self.waiting)?;
        if *w {
            return Err("Another question is waiting in your dock. Answer it first.".to_owned());
        }
        *w = true;
        Ok(Waiting(self.clone()))
    }

    /// Sends `docs.create` with `args` (built by the host from the prompt and
    /// the files' tokens, so the paths exist only inside this call). Made on
    /// this device at once, or the question is on the dock.
    pub async fn make_start(
        self: &Arc<Self>,
        agent: &AgentClient,
        args: Value,
    ) -> Result<MakeStart, String> {
        let guard = self.take_waiting()?;
        // The event connection is open before Invoke, so the outcome can't be missed.
        let events = approval::open_events(agent, Duration::from_secs(3))
            .await
            .map_err(|e| e.words().to_owned())?;
        let reply = Invoker::docs(agent.clone())
            .call("docs.create", args)
            .await
            .map_err(|e| e.words().to_owned())?;
        match reply {
            InvokeReply::Refused(m) => {
                Err(plain_or("The assistant couldn't make that document.", &m))
            }
            InvokeReply::Done { result, place } => {
                let path = created_path(result.as_ref())?;
                Ok(MakeStart::Done {
                    path,
                    place: where_of(result.as_ref(), place),
                })
            }
            InvokeReply::NeedsApproval(na) => {
                if let Err(e) = approval::present(&na).await {
                    // Nobody can answer a question that isn't shown: decline it.
                    let _ = agent.call(Request::Decline { id: na.id }).await;
                    return Err(e.words().to_owned());
                }
                Ok(MakeStart::Waiting(Waiter {
                    events,
                    id: na.id,
                    agent: agent.clone(),
                    _guard: guard,
                }))
            }
        }
    }

    /// Waits for how the approval ended. On approval, the new document's path
    /// (from `ApprovalSettled.result`) and where it was made.
    pub async fn make_wait(
        &self,
        mut w: Waiter,
    ) -> Result<(PathBuf, Option<&'static str>), String> {
        let waited =
            tokio::time::timeout(SETTLE_MAX, approval::wait_settled(&mut w.events, w.id)).await;
        let s = match waited {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return Err(e.words().to_owned()),
            Err(_) => {
                let _ = w.agent.call(Request::Decline { id: w.id }).await;
                return Err(
                    "That took too long, so I stopped waiting. Nothing was sent.".to_owned(),
                );
            }
        };
        match s.how {
            Settled::Approved => {
                let place = where_of(s.result.as_ref(), None);
                Ok((created_path(s.result.as_ref())?, place))
            }
            Settled::Declined => Err("Not made. Nothing was sent.".to_owned()),
            Settled::Expired => {
                Err("That wasn't answered in time, so nothing was made or sent.".to_owned())
            }
            Settled::Failed => Err(plain_or(
                "Something went wrong, so nothing was made.",
                &s.message,
            )),
        }
    }
}

/// The new document's path in a `docs.create` result.
fn created_path(result: Option<&Value>) -> Result<PathBuf, String> {
    result
        .and_then(|r| r.get("path"))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            "It was made, but I couldn't find where it was saved. Look in your Documents folder."
                .to_owned()
        })
}

/// `doc` with the pictures of session `s` it uses.
fn container_of(s: &Session, doc: Document) -> Container {
    let used: Vec<&AssetId> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Image { asset, .. } => Some(asset),
            _ => None,
        })
        .collect();
    let assets = s
        .assets
        .iter()
        .filter(|(id, _)| used.contains(id))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Container {
        kind: Kind::Doc,
        body: Body::Doc(doc),
        assets,
    }
}

fn container_of_blank(doc: Document) -> Container {
    Container {
        kind: Kind::Doc,
        body: Body::Doc(doc),
        assets: BTreeMap::new(),
    }
}

/// The next name for what a window holds: a file opened or made later never has
/// the name of one before it, whichever window or editor it is in.
pub(crate) fn next_session() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_only_file_is_refused_and_left_as_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("kept.pikkodoc");
        std::fs::write(&file, b"old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        let e = write_atomic(&file, b"new").expect_err("refused");
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        let words = save_words(&e);
        assert!(words.contains("read-only"), "{words}");
        // A file that can be written still can, and nothing is left beside it.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic(&file, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A save leaves the file's permissions as the person set them, open or
    /// closed; a new file gets the usual ones.
    #[test]
    fn a_saved_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pikkodoc");
        for set in [0o600, 0o640, 0o664, 0o666] {
            std::fs::write(&file, b"old").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(set)).unwrap();
            write_atomic(&file, b"new").unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"new");
            assert_eq!(mode(&file), set, "{set:o}");
        }
        let usual = dir.path().join("usual");
        std::fs::write(&usual, b"").unwrap();
        let fresh = dir.path().join("b.pikkodoc");
        write_atomic(&fresh, b"new").unwrap();
        assert_eq!(mode(&fresh), mode(&usual));
    }

    /// A temporary file left by a program that crashed, under a name this one
    /// would pick next, is another's: it is not written over or deleted.
    #[test]
    fn a_leftover_temporary_file_is_skipped_and_not_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pikkodoc");
        // Every name the next saves could pick (other tests take numbers too).
        let first = TMP_SEQ.load(Ordering::Relaxed);
        let stale: Vec<PathBuf> = (first..first + 200)
            .map(|n| {
                dir.path()
                    .join(format!(".pikko-save-{}-{n}", std::process::id()))
            })
            .collect();
        for p in &stale {
            std::fs::write(p, b"theirs").unwrap();
        }
        write_atomic(&file, b"mine").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        for p in &stale {
            assert_eq!(std::fs::read(p).unwrap(), b"theirs", "{p:?}");
        }
    }

    /// A save that fails after its temporary file was made takes only that file away.
    #[test]
    fn a_failed_save_removes_its_own_temporary_file_only() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should go: the rename can't replace it.
        let file = dir.path().join("a.pikkodoc");
        std::fs::create_dir(&file).unwrap();
        write_atomic(&file, b"mine").expect_err("a folder is in the way");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("a.pikkodoc")]);
    }

    #[test]
    fn a_name_the_disk_takes_can_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        // 251 bytes: the disk takes it, but a temporary name built from it would not fit.
        let name = format!("{}.pikkodoc", "a".repeat(241));
        assert_eq!(name.len(), 250);
        let file = dir.path().join(&name);
        write_atomic(&file, b"hello").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"hello");
    }

    #[test]
    fn a_document_opened_while_a_save_runs_keeps_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let roots = Roots {
            home: home.clone(),
            drives: vec![],
        };
        let m = DocsModule::new_with_agent_mode(
            home.join("state/drafts"),
            std::process::id(),
            0,
            PathBuf::from("/nonexistent"),
            false,
        );
        let body = serde_json::to_string(&blank()).unwrap();
        let id = |r: Value| r["doc"].as_u64().unwrap() as u32;
        let upload = |doc: u32| {
            let u = m.save_begin(1, doc, body.len() as u32).unwrap()["upload"]
                .as_u64()
                .unwrap() as u32;
            m.save_chunk(1, doc, u, 0, &body).unwrap();
            u
        };
        let (a, b) = (home.join("a.pikkodoc"), home.join("b.pikkodoc"));
        let mut shown = 0;
        for f in [&b, &a] {
            shown = id(m.new_doc(1).unwrap());
            m.choose_target(1, shown, f.clone()).unwrap();
            m.save_end(1, shown, upload(shown), &roots).unwrap();
        }
        let mut next = 0;
        m.save_end_then(1, shown, upload(shown), &roots, || {
            next = id(m.open(1, &b, &roots).unwrap());
        })
        .unwrap();
        // The next save is of the document that is open now, in its own file.
        assert_eq!(
            m.save_end(1, next, upload(next), &roots).unwrap()["name"],
            "b.pikkodoc"
        );
    }

    /// Every file kept under `dir` (drafts, and who has which file open).
    fn kept(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                out.extend(kept(&e.path()));
            } else {
                out.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        out
    }

    /// What was still under way for a tab when it closed brings nothing back.
    #[test]
    fn a_call_that_ends_after_the_close_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let roots = Roots {
            home: home.clone(),
            drives: vec![],
        };
        let body = serde_json::to_string(&blank()).unwrap();
        let f = home.join("a.pikkodoc");
        let mut left = Vec::new();
        for late in ["nothing", "draft", "save", "open", "new", "look", "resume"] {
            // Agent mode, so each also has a watcher (its record of who has the file).
            let m = DocsModule::new_with_agent_mode(
                home.join(late).join("drafts"),
                std::process::id(),
                0,
                PathBuf::from("/nonexistent"),
                true,
            );
            let upload = |doc: u32, text: &str| {
                let u = m.save_begin(1, doc, text.len() as u32)?["upload"]
                    .as_u64()
                    .unwrap() as u32;
                m.save_chunk(1, doc, u, 0, text)?;
                Ok::<u32, String>(u)
            };
            let doc = m.new_doc(1).unwrap()["doc"].as_u64().unwrap() as u32;
            m.choose_target(1, doc, f.clone()).unwrap();
            m.save_end(1, doc, upload(doc, &body).unwrap(), &roots)
                .unwrap();
            m.draft_end(1, doc, upload(doc, &body).unwrap()).unwrap();
            let close = || m.forget(1, false);
            let _ = match late {
                "save" => {
                    let u = upload(doc, &body).unwrap();
                    m.save_end_then(1, doc, u, &roots, close)
                }
                // Its own text, taken up as it closes, and not readable either.
                "resume" => {
                    let draft = m.own_draft(1).unwrap();
                    close();
                    m.resume(1, &draft)
                }
                _ => {
                    close();
                    match late {
                        "nothing" => Ok(Value::Null),
                        "draft" => upload(doc, &body).and_then(|u| m.draft_end(1, doc, u)),
                        "open" => m.open(1, &f, &roots),
                        "new" => m.new_doc(1),
                        _ => m.look(1, false, &roots),
                    }
                }
            };
            if m.inner.lock().unwrap().sessions.contains_key(&1) {
                left.push(format!("{late}: the document"));
            }
            left.extend(kept(&home.join(late)));
        }
        assert_eq!(left, Vec::<String>::new());
    }

    /// A tab that closed before the student was asked: the text waits for a later run.
    #[test]
    fn a_draft_nobody_was_asked_about_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let m = DocsModule::new_with_agent_mode(
            dir.path().join("drafts"),
            std::process::id(),
            0,
            PathBuf::from("/nonexistent"),
            false,
        );
        let body = serde_json::to_string(&blank()).unwrap();
        let doc = m.new_doc(1).unwrap()["doc"].as_u64().unwrap() as u32;
        let u = m.save_begin(1, doc, body.len() as u32).unwrap()["upload"]
            .as_u64()
            .unwrap() as u32;
        m.save_chunk(1, doc, u, 0, &body).unwrap();
        m.draft_end(1, doc, u).unwrap();
        m.forget(1, true);
        assert!(m.inner.lock().unwrap().sessions.is_empty());
        assert!(m.own_draft(1).is_some());
    }
}
