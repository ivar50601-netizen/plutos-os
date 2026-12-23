//! The text editor: each window's text, its draft and its file.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::{
    AppCall, EditorAnswer, EditorChanged, EditorDisk, EditorEvent, EditorFile, EditorFound,
    EditorLines, EditorReplaced, EditorSaved, EditorView,
};
use pikko_apps_core::drafts::{DraftStore, current_pid_start, pid_alive, scan_orphans};
use pikko_apps_core::editor::{
    self, FindOptions, Format, LineEnding, MAX_EDIT, Opened, Origin, SaveError, Stamp, stamp,
};
use pikko_apps_core::files::display_name;
use serde_json::Value;
use uuid::Uuid;

use crate::apps::notes::drafts_dir;
use crate::apps::viewer::{CANT_OPEN, launched_path, open_limited};
use crate::backend::{AppBackend, AppCtx, TokenTarget};
use crate::pick::{self, PickKind};
use crate::window::{AppEnv, Launch};

/// The longest text, in bytes of UTF-8. The page has the same, and a test that measures it.
const MAX_TEXT: usize = 10 * 1024 * 1024;
/// The longest line, in UTF-16 units; also the page's.
const MAX_LINE: usize = 100_000;
/// The most lines; also the page's.
const MAX_LINES: usize = 500_000;
/// The page puts a new text beside the old one before it takes that out.
const MAX_HELD: usize = 8 * MAX_TEXT;
const MAX_FOUND: usize = 100_000;
const DRAFT_AFTER: Duration = Duration::from_millis(500);

const DRAFTS: &str = "editor";
const UNTITLED: &str = "Untitled";
const TOO_BIG: &str =
    "That file is too big to edit here. The most is 10 MB. You can still read it in Viewer.";
const LONG_LINE: &str =
    "That file has a line that is too long to edit here. You can still read it in Viewer.";
const MANY_LINES: &str = "That file has too many lines to edit here. The most is 500,000. You can still read it in Viewer.";
const TOO_MANY: &str = "That would make too many lines. The most is 500,000.";
const TOO_LONG: &str = "That would make the text too long. The most is 10 MB.";
const LINE_TOO_LONG: &str =
    "That would make a line too long. The most is 100,000 characters in a line.";
const BROKE: &str = "Something went wrong. Your text is still here, so try again.";
const NOT_A_PLACE: &str = "I can't save there. Choose another place.";
const FULL: &str = "There isn't enough room to save this. Make some room, then save again.";
const NO_FOLDER: &str = "That folder isn't there any more. Use Save as to choose another place.";
const NOT_SAVED: &str = "I couldn't save this. Try again, or use Save as to choose another place.";

/// `path` without links: a file has one window, whatever it is called by. Slow, or worse, on a network.
fn real(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    gio::spawn_blocking(work).await.map_err(|_| BROKE.into())
}

/// The file at `path`, or the words for why it can't be edited.
fn read(path: &Path) -> Result<(PathBuf, Opened), String> {
    let (file, path, _) = open_limited(path, MAX_EDIT, TOO_BIG)?;
    let mut bytes = Vec::new();
    file.take(MAX_EDIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CANT_OPEN)?;
    let opened = editor::open(&bytes).map_err(|e| e.words())?;
    if opened.text.len() > MAX_TEXT {
        return Err(TOO_BIG.into());
    }
    if has_long_line(&opened.text) {
        return Err(LONG_LINE.into());
    }
    if has_many_lines(&opened.text) {
        return Err(MANY_LINES.into());
    }
    Ok((path, opened))
}

fn has_many_lines(text: &str) -> bool {
    text.bytes().filter(|b| *b == b'\n').count() >= MAX_LINES
}

fn has_long_line(text: &str) -> bool {
    text.split('\n')
        .any(|l| l.len() > MAX_LINE && editor::utf16_len(l) > MAX_LINE)
}

enum Stop {
    Ask(EditorSaved),
    Failed(&'static str),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Stop {
        match e.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                Stop::Ask(EditorSaved::ReadOnly)
            }
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Stop::Failed(FULL),
            ErrorKind::NotFound => Stop::Failed(NO_FOLDER),
            _ => Stop::Failed(NOT_SAVED),
        }
    }
}

/// Saves if the file still holds `was` (`None`: isn't there), or anyway if `over`.
fn write(
    path: &Path,
    bytes: &[u8],
    was: Option<Stamp>,
    over: bool,
    keep: impl FnOnce() -> io::Result<()>,
) -> Result<Stamp, Stop> {
    let there = match fs::metadata(path) {
        Ok(m) if m.is_file() => true,
        Ok(_) => return Err(Stop::Failed(NOT_A_PLACE)),
        Err(e) if e.kind() == ErrorKind::NotFound && fs::symlink_metadata(path).is_err() => false,
        Err(e) => return Err(e.into()),
    };
    if there {
        // The save itself would also replace a file the person may not change.
        OpenOptions::new().write(true).open(path)?;
    }
    let was = match (over, there) {
        (false, _) => was,
        (true, true) => Some(stamp(&fs::read(path)?)),
        (true, false) => None,
    };
    editor::save(path, bytes, was, keep).map_err(|e| match e {
        SaveError::ChangedOnDisk if path.exists() => Stop::Ask(EditorSaved::Changed),
        SaveError::ChangedOnDisk => Stop::Ask(EditorSaved::Gone),
        SaveError::Io(e) => e.into(),
    })
}

struct Draft {
    name: String,
    rev: u64,
    /// `None`: nothing to keep.
    text: Option<(Origin, String)>,
}

struct Journal {
    store: DraftStore,
    /// Each draft's last revision: an older write that comes late is dropped.
    newest: Mutex<HashMap<String, u64>>,
}

impl Journal {
    fn keep(&self, draft: &Draft) -> io::Result<()> {
        let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        let last = newest.entry(draft.name.clone()).or_default();
        if draft.rev < *last {
            return Ok(());
        }
        *last = draft.rev;
        match &draft.text {
            Some((origin, text)) => {
                let now = chrono::Utc::now().timestamp();
                self.store
                    .write(&draft.name, &editor::pack(origin, text)?, now)
            }
            None => self.store.clear(&draft.name),
        }
    }
}

/// An unsaved text that is in no window.
pub struct Kept {
    draft: String,
    rev: u64,
    drafted: u64,
    origin: Origin,
    text: String,
}

impl Kept {
    fn path(&self) -> Option<PathBuf> {
        let bytes = self.origin.path.as_deref()?;
        Some(OsStr::from_bytes(bytes).into())
    }
}

/// What a window opens with.
#[derive(Clone)]
pub enum Start {
    File(PathBuf),
    Kept(Rc<Kept>),
    Problem(String),
}

impl Start {
    fn path(&self) -> Option<PathBuf> {
        match self {
            Start::File(path) => Some(path.clone()),
            Start::Kept(kept) => kept.path(),
            Start::Problem(_) => None,
        }
    }
}

struct Doc {
    /// `None` until a new text is saved.
    path: Option<PathBuf>,
    text: String,
    /// How long `text` is in UTF-16 units.
    units: usize,
    format: Format,
    lossy: bool,
    /// The file as it was last read or written.
    stamp: Option<Stamp>,
    /// The text as it was last saved; `None` when no file has it.
    clean: Option<Stamp>,
    /// Goes up when the journal may need to change; `drafted` is where that is.
    rev: u64,
    drafted: u64,
    draft: String,
    draft_waits: bool,
    draft_ok: bool,
    kept: bool,
    keep_encoding: bool,
    problem: Option<String>,
    /// The page may have something to undo.
    edited: bool,
    /// The file as it is now, until the page shows it.
    theirs: Option<Box<Doc>>,
}

impl Doc {
    fn new(path: Option<PathBuf>, text: String, format: Format) -> Doc {
        Doc {
            path,
            units: editor::utf16_len(&text),
            clean: Some(stamp(text.as_bytes())),
            text,
            format,
            lossy: false,
            stamp: None,
            rev: 0,
            draft: Uuid::new_v4().simple().to_string(),
            drafted: 0,
            draft_waits: false,
            draft_ok: true,
            kept: false,
            keep_encoding: false,
            problem: None,
            edited: false,
            theirs: None,
        }
    }

    fn blank() -> Doc {
        Doc::new(None, String::new(), Format::new_file())
    }

    fn opened(path: PathBuf, o: Opened) -> Doc {
        Doc {
            lossy: o.lossy,
            stamp: Some(o.stamp),
            ..Doc::new(Some(path), o.text, o.format)
        }
    }

    /// `file`: its file as it is now.
    fn kept(kept: &Kept, file: Option<(PathBuf, Opened)>) -> Doc {
        let origin = &kept.origin;
        if let Some((path, o)) = file.as_ref()
            && o.text == kept.text
        {
            // It was saved after all, so the draft can go.
            return Doc {
                rev: kept.rev + 1,
                draft: kept.draft.clone(),
                drafted: kept.drafted,
                ..Doc::opened(path.clone(), o.clone())
            };
        }
        let clean = match file {
            Some((_, o)) if Some(o.stamp) == origin.stamp => Some(stamp(o.text.as_bytes())),
            None if origin.path.is_none() => Some(stamp(b"")),
            _ => None,
        };
        Doc {
            lossy: origin.lossy,
            stamp: origin.stamp,
            clean,
            rev: kept.rev,
            draft: kept.draft.clone(),
            drafted: kept.drafted,
            kept: true,
            ..Doc::new(kept.path(), kept.text.clone(), origin.format)
        }
    }

    fn into_kept(self) -> Kept {
        Kept {
            origin: self.origin(),
            draft: self.draft,
            rev: self.rev,
            drafted: self.drafted,
            text: self.text,
        }
    }

    /// Goes on with `other`, and the same draft.
    fn go_on_with(&mut self, other: Doc) {
        *self = Doc {
            rev: self.rev + 1,
            drafted: self.drafted,
            draft: std::mem::take(&mut self.draft),
            draft_waits: self.draft_waits,
            draft_ok: self.draft_ok,
            edited: self.edited,
            ..other
        };
    }

    fn view(&mut self) -> EditorView {
        EditorView {
            file: self.file(),
            text: self.text.clone(),
            unsaved: self.unsaved(),
            kept: std::mem::take(&mut self.kept),
            problem: self.problem.clone(),
        }
    }

    fn unsaved(&self) -> bool {
        !self.clean.is_some_and(|c| c.is_of(self.text.as_bytes()))
    }

    fn name(&self) -> String {
        let name = self.path.as_deref().and_then(Path::file_name);
        name.map_or_else(|| UNTITLED.to_owned(), display_name)
    }

    fn file(&self) -> EditorFile {
        EditorFile {
            name: self.name(),
            saved: self.path.is_some(),
            encoding: self.format.encoding().to_owned(),
            lines: match self.format.line_ending {
                LineEnding::Lf => EditorLines::Unix,
                LineEnding::CrLf => EditorLines::Windows,
                LineEnding::Cr => EditorLines::OldMac,
            },
            mixed: self.format.mixed_endings,
            lossy: self.lossy,
        }
    }

    fn origin(&self) -> Origin {
        let bytes = |p: &PathBuf| p.as_os_str().as_bytes().to_vec();
        Origin {
            path: self.path.as_ref().map(bytes),
            stamp: self.stamp,
            format: self.format,
            lossy: self.lossy,
        }
    }
}

pub struct EditorCore {
    docs: RefCell<HashMap<u32, Doc>>,
    /// For windows whose page hasn't asked for its text yet.
    starts: RefCell<HashMap<u32, Start>>,
    /// Not in a window yet.
    kept: RefCell<Vec<Rc<Kept>>>,
    journal: Arc<Journal>,
}

impl EditorCore {
    /// `alive(pid, start)` says whether a draft's writer still runs.
    pub fn open(
        drafts: &Path,
        pid: u32,
        pid_start: u64,
        alive: &dyn Fn(u32, u64) -> bool,
    ) -> EditorCore {
        let store = DraftStore::new(drafts, DRAFTS, pid, pid_start).up_to(usize::MAX);
        let mut orphans = scan_orphans(drafts, alive);
        orphans.retain(|d| d.app == DRAFTS);
        orphans.sort_by_key(|d| d.saved_at);
        let mut kept = Vec::new();
        for d in orphans {
            let Some((origin, text)) = editor::unpack(&d.text) else {
                continue;
            };
            kept.push(Rc::new(Kept {
                draft: d.doc,
                rev: 1,
                drafted: 1,
                origin,
                text: text.to_owned(),
            }));
        }
        EditorCore {
            docs: RefCell::default(),
            starts: RefCell::default(),
            kept: RefCell::new(kept),
            journal: Arc::new(Journal {
                store,
                newest: Mutex::default(),
            }),
        }
    }

    /// `path` as [`real`] gives it, here and in [`Self::start_for`].
    pub fn window_of(&self, path: &Path) -> Option<u32> {
        let path = Some(path.to_path_buf());
        let docs = self.docs.borrow();
        let starts = self.starts.borrow();
        docs.iter()
            .find(|(_, d)| d.path == path)
            .map(|(win, _)| *win)
            .or_else(|| {
                let mut starts = starts.iter();
                starts.find(|(_, s)| s.path() == path).map(|(win, _)| *win)
            })
    }

    /// The text kept for the file at `path`, or the file.
    pub fn start_for(&self, path: PathBuf) -> Start {
        let mut kept = self.kept.borrow_mut();
        match kept.iter().position(|k| k.path().as_ref() == Some(&path)) {
            Some(i) => Start::Kept(kept.remove(i)),
            None => Start::File(path),
        }
    }

    pub fn take_kept(&self) -> Vec<Start> {
        self.kept.take().into_iter().map(Start::Kept).collect()
    }

    pub fn start(&self, win: u32, start: Start) {
        self.starts.borrow_mut().insert(win, start);
    }

    pub async fn view(&self, win: u32) -> Result<EditorView, String> {
        if !self.docs.borrow().contains_key(&win) {
            let start = self.starts.borrow().get(&win).cloned();
            let file = match start.as_ref().and_then(Start::path) {
                Some(path) => Some(off_thread(move || read(&path)).await?),
                None => None,
            };
            // Closed meanwhile.
            if start.is_some() && !self.starts.borrow().contains_key(&win) {
                self.with(win, |_| ())?;
            }
            let doc = match (start, file) {
                (Some(Start::Kept(kept)), file) => Doc::kept(&kept, file.and_then(Result::ok)),
                (_, Some(Ok((path, o)))) => Doc::opened(path, o),
                (_, Some(Err(words))) | (Some(Start::Problem(words)), _) => Doc {
                    problem: Some(words),
                    ..Doc::blank()
                },
                _ => Doc::blank(),
            };
            self.docs.borrow_mut().entry(win).or_insert(doc);
            self.starts.borrow_mut().remove(&win);
        }
        self.with(win, Doc::view)
    }

    fn with<T>(&self, win: u32, f: impl FnOnce(&mut Doc) -> T) -> Result<T, String> {
        let mut docs = self.docs.borrow_mut();
        docs.get_mut(&win).map(f).ok_or_else(|| BROKE.into())
    }

    /// Nothing is in the window yet, so it can take a file.
    pub fn is_empty(&self, win: u32) -> bool {
        self.with(win, |doc| doc.path.is_none() && doc.text.is_empty())
            .unwrap_or(false)
    }

    fn put(&self, win: u32, path: PathBuf, opened: Opened) -> Result<(), String> {
        self.with(win, |doc| doc.go_on_with(Doc::opened(path, opened)))
    }

    pub fn unsaved(&self, win: u32) -> bool {
        self.with(win, |doc| doc.unsaved()).unwrap_or(false)
    }

    /// Some page has something to undo, which goes with the page.
    pub fn edited(&self) -> bool {
        self.docs.borrow().values().any(|d| d.edited)
    }

    pub fn change(&self, win: u32, at: u32, del: u32, text: &str) -> Result<EditorChanged, String> {
        self.with(win, |doc| {
            if doc.text.len() + text.len() > MAX_HELD {
                return Err(TOO_LONG.into());
            }
            if !editor::splice(&mut doc.text, at as usize, del as usize, text) {
                return Err(BROKE.into());
            }
            doc.units = doc.units + editor::utf16_len(text) - del as usize;
            doc.rev += 1;
            doc.edited = true;
            doc.theirs = None;
            doc.problem = None;
            Ok(EditorChanged {
                len: doc.units as u32,
                unsaved: doc.unsaved(),
            })
        })?
    }

    /// `choose` asks for a place, with a name to suggest.
    pub async fn save(
        &self,
        win: u32,
        copy: bool,
        answers: &[EditorAnswer],
        choose: impl AsyncFnOnce(String) -> Option<PathBuf>,
    ) -> Result<EditorSaved, String> {
        let said = |a| answers.contains(&a);
        let (text, mut format, place, name, draft, question) = self.with(win, |doc| {
            let place = doc.path.clone().filter(|_| !copy);
            let question = if doc.lossy && place.is_some() && !said(EditorAnswer::LoseBytes) {
                Some(EditorSaved::Lossy)
            } else if doc.format.unusual()
                && !doc.keep_encoding
                && !said(EditorAnswer::KeepEncoding)
                && !said(EditorAnswer::Utf8)
            {
                Some(EditorSaved::Encoding {
                    encoding: doc.format.encoding().to_owned(),
                })
            } else {
                None
            };
            let place = place.map(|p| (p, doc.stamp));
            let draft = (doc.draft.clone(), doc.rev, doc.origin());
            (
                doc.text.clone(),
                doc.format,
                place,
                doc.name(),
                draft,
                question,
            )
        })?;
        if let Some(question) = question {
            return Ok(question);
        }
        if said(EditorAnswer::Utf8) {
            format = format.as_utf8();
        }
        let clean = stamp(text.as_bytes());
        let encoded = off_thread(move || {
            let bytes = editor::encode(&text, &format);
            (text, bytes)
        });
        let (text, bytes) = encoded.await?;
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(no) => {
                return Ok(EditorSaved::Character {
                    ch: no.ch.to_string(),
                    line: no.line as u32,
                    encoding: format.encoding().to_owned(),
                });
            }
        };
        let (path, was, over) = match place {
            Some((path, was)) => (path, was, said(EditorAnswer::Replace)),
            // The dialog has asked about a file that is there already.
            None => match choose(name).await {
                Some(path) => (path, None, true),
                None => return Ok(EditorSaved::Cancelled),
            },
        };
        let journal = self.journal.clone();
        let written = off_thread(move || {
            let (name, rev, origin) = draft;
            let mut draft = Draft {
                name,
                rev,
                text: Some((origin, text)),
            };
            let stamp = write(&path, &bytes, was, over, || {
                journal.keep(&draft).map_err(|e| match e.kind() {
                    ErrorKind::StorageFull | ErrorKind::QuotaExceeded => e,
                    // Not about the file.
                    _ => io::Error::other(e),
                })
            })?;
            // Text typed since then has a later draft, which stays.
            draft.text = None;
            let _ = journal.keep(&draft);
            Ok((real(path), stamp))
        });
        let (path, stamp) = match written.await? {
            Ok(written) => written,
            Err(Stop::Ask(question)) => return Ok(question),
            Err(Stop::Failed(words)) => return Err(words.into()),
        };
        format.mixed_endings = false;
        self.with(win, |doc| {
            doc.path = Some(path);
            doc.stamp = Some(stamp);
            doc.clean = Some(clean);
            doc.format = format;
            doc.lossy = false;
            doc.keep_encoding = true;
            doc.theirs = None;
            doc.rev += 1;
            EditorSaved::Saved {
                file: doc.file(),
                unsaved: doc.unsaved(),
            }
        })
    }

    pub async fn find(
        &self,
        win: u32,
        needle: String,
        how: FindOptions,
    ) -> Result<EditorFound, String> {
        let text = self.with(win, |doc| doc.text.clone())?;
        off_thread(move || {
            let found = editor::find_all(&text, &needle, how);
            let shown = &found[..found.len().min(MAX_FOUND)];
            let at = editor::in_utf16(&text, shown);
            EditorFound {
                count: found.len() as u32,
                at: at.into_iter().map(|n| n as u32).collect(),
            }
        })
        .await
    }

    pub async fn replace_all(
        &self,
        win: u32,
        needle: String,
        with: String,
        how: FindOptions,
    ) -> Result<EditorReplaced, String> {
        let (rev, text) = self.with(win, |doc| (doc.rev, doc.text.clone()))?;
        let replaced = off_thread(move || {
            let found = editor::find_all(&text, &needle, how);
            let gone: usize = found.iter().map(|r| r.len()).sum();
            if text.len() - gone + found.len() * with.len() > MAX_TEXT {
                return Err(TOO_LONG);
            }
            let text = editor::replace(&text, &found, &with);
            if has_long_line(&text) {
                return Err(LINE_TOO_LONG);
            }
            if has_many_lines(&text) {
                return Err(TOO_MANY);
            }
            Ok((text, found.len()))
        });
        let (text, count) = replaced.await??;
        self.with(win, |doc| {
            if doc.rev != rev {
                return Err(BROKE.into());
            }
            if count > 0 {
                doc.text.clone_from(&text);
                doc.units = editor::utf16_len(&text);
                doc.rev += 1;
                doc.edited = true;
                doc.theirs = None;
            }
            Ok(EditorReplaced {
                count: count as u32,
                text,
            })
        })?
    }

    pub async fn check(&self, win: u32) -> Result<EditorDisk, String> {
        let Some((path, was)) = self.with(win, |doc| doc.path.clone().zip(doc.stamp))? else {
            return Ok(EditorDisk::Same);
        };
        let still = off_thread(move || was.is_still(&path)).await?;
        self.with(win, |doc| match still {
            // It was saved meanwhile.
            _ if doc.stamp != Some(was) => EditorDisk::Same,
            Ok(false) => EditorDisk::Changed,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                doc.stamp = None;
                doc.clean = None;
                doc.rev += 1;
                EditorDisk::Gone
            }
            _ => EditorDisk::Same,
        })
    }

    /// With the file (not `mine`), nothing changes here until [`Self::take`]: the person may be typing.
    pub async fn settle(&self, win: u32, mine: bool) -> Result<Option<EditorView>, String> {
        let Some(path) = self.with(win, |doc| doc.path.clone())? else {
            return Ok(None);
        };
        if mine {
            let now = off_thread(move || fs::read(&path).map(|b| stamp(&b)).ok()).await?;
            self.with(win, |doc| {
                doc.stamp = now;
                doc.clean = None;
                doc.theirs = None;
                doc.rev += 1;
            })?;
            return Ok(None);
        }
        let (path, opened) = off_thread(move || read(&path)).await??;
        self.with(win, |doc| {
            let mut theirs = Doc::opened(path, opened);
            let view = theirs.view();
            doc.theirs = Some(Box::new(theirs));
            Some(view)
        })
    }

    /// The page shows the file as [`Self::settle`] gave it.
    pub fn take(&self, win: u32) -> Result<(), String> {
        self.with(win, |doc| {
            let theirs = doc.theirs.take().ok_or(BROKE)?;
            doc.go_on_with(*theirs);
            doc.edited = true;
            Ok(())
        })?
    }

    pub fn discard(&self, win: u32) {
        let _ = self.with(win, |doc| {
            doc.clean = Some(stamp(doc.text.as_bytes()));
            doc.rev += 1;
        });
        self.keep_now(win);
    }

    /// Unsaved text stays in the journal, and here for the next window.
    pub fn close(&self, win: u32) {
        self.keep_now(win);
        let doc = self.docs.borrow_mut().remove(&win);
        let start = self.starts.borrow_mut().remove(&win);
        let kept = match (doc, start) {
            (Some(doc), _) if doc.unsaved() => Rc::new(doc.into_kept()),
            (None, Some(Start::Kept(kept))) => kept,
            _ => return,
        };
        self.kept.borrow_mut().push(kept);
    }

    pub fn flush(&self) {
        let wins: Vec<u32> = self.docs.borrow().keys().copied().collect();
        for win in wins {
            self.keep_now(win);
        }
    }

    /// When to write the draft: later for a big text, never if nothing changed.
    fn draft_in(&self, win: u32) -> Option<Duration> {
        let when = self.with(win, |doc| {
            if doc.draft_waits || doc.drafted == doc.rev {
                return None;
            }
            doc.draft_waits = true;
            Some(DRAFT_AFTER + Duration::from_micros(doc.text.len() as u64 / 2))
        });
        when.ok().flatten()
    }

    fn draft(&self, win: u32) -> Option<Draft> {
        let draft = self.with(win, |doc| {
            doc.draft_waits = false;
            if doc.drafted == doc.rev {
                return None;
            }
            doc.drafted = doc.rev;
            let text = doc.unsaved().then(|| (doc.origin(), doc.text.clone()));
            Some(Draft {
                name: doc.draft.clone(),
                rev: doc.rev,
                text,
            })
        });
        draft.ok().flatten()
    }

    fn keep_now(&self, win: u32) {
        if let Some(draft) = self.draft(win) {
            let ok = self.journal.keep(&draft).is_ok();
            self.kept_draft(win, ok);
        }
    }

    /// Writes the draft. `Some` when that works again, or no longer does.
    async fn keep(&self, win: u32) -> Option<bool> {
        let draft = self.draft(win)?;
        let journal = self.journal.clone();
        let ok = off_thread(move || journal.keep(&draft).is_ok()).await;
        self.kept_draft(win, ok == Ok(true))
    }

    fn kept_draft(&self, win: u32, ok: bool) -> Option<bool> {
        let was = self.with(win, |doc| {
            if !ok {
                doc.drafted = 0;
            }
            std::mem::replace(&mut doc.draft_ok, ok)
        });
        (was.ok()? != ok).then_some(ok)
    }
}

/// What it takes to open a window.
#[derive(Clone)]
struct Host {
    core: Rc<EditorCore>,
    app: glib::WeakRef<gtk4::Application>,
    env: Weak<AppEnv>,
}

impl Host {
    fn open_window(&self, start: Option<Start>) -> Option<()> {
        let env = self.env.upgrade()?;
        let win = env.open_window(&self.app.upgrade()?, Launch::default());
        if let Some(start) = start {
            self.core.start(win.id, start);
        }
        Some(())
    }

    /// `path` as [`real`] gives it.
    fn open_file(&self, path: PathBuf) -> Option<()> {
        let Some(id) = self.core.window_of(&path) else {
            return self.open_window(Some(self.core.start_for(path)));
        };
        let env = self.env.upgrade()?;
        let win = env.windows.borrow().iter().find(|w| w.id == id).cloned();
        win?.window.present();
        Some(())
    }

    fn open_launched(&self, path: PathBuf) {
        // There may be no window yet to keep the app going.
        let hold = self.app.upgrade().map(|app| app.hold());
        let host = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(path) = off_thread(move || real(path)).await {
                host.open_file(path);
            }
            drop(hold);
        });
    }
}

pub struct TextEditor {
    core: Rc<EditorCore>,
    host: OnceCell<Host>,
}

impl TextEditor {
    pub fn new() -> TextEditor {
        let state = std::env::var("XDG_STATE_HOME").ok();
        let drafts = drafts_dir(state.as_deref(), &glib::home_dir());
        let core = EditorCore::open(&drafts, std::process::id(), current_pid_start(), &pid_alive);
        TextEditor {
            core: Rc::new(core),
            host: OnceCell::new(),
        }
    }

    async fn pick(&self, win: u32) -> Result<Option<EditorView>, String> {
        let Some(path) = pick::pick_file(PickKind::Any).await else {
            return Ok(None);
        };
        let found = off_thread(move || {
            let path = real(path);
            (read(&path), path)
        });
        let (file, path) = found.await?;
        if self.core.window_of(&path).is_none() {
            let (path, opened) = file?;
            if self.core.is_empty(win) {
                self.core.put(win, path, opened)?;
                return self.core.view(win).await.map(Some);
            }
        }
        let host = self.host.get().ok_or(BROKE)?;
        host.open_file(path).ok_or(BROKE)?;
        Ok(None)
    }

    fn draft_soon(&self, ctx: &AppCtx) {
        let win = ctx.win_id;
        let Some(when) = self.core.draft_in(win) else {
            return;
        };
        let (core, window) = (self.core.clone(), ctx.window.clone());
        glib::timeout_add_local_once(when, move || {
            glib::spawn_future_local(async move {
                if let Some(ok) = core.keep(win).await
                    && let Ok(json) = serde_json::to_string(&EditorEvent::EditorDraft { ok })
                {
                    window.emit(&json);
                }
            });
        });
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

#[async_trait(?Send)]
impl AppBackend for TextEditor {
    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        let (core, win) = (&self.core, ctx.win_id);
        let reply = match call {
            AppCall::EditorOpen => to_value(&core.view(win).await?),
            AppCall::EditorChange { at, del, text } => to_value(&core.change(win, at, del, &text)?),
            AppCall::EditorSave { copy, answers } => {
                let choose = async |name: String| pick::save_file(&name).await;
                to_value(&core.save(win, copy, &answers, choose).await?)
            }
            AppCall::EditorFind {
                needle,
                match_case,
                whole_word,
            } => {
                let how = FindOptions {
                    match_case,
                    whole_word,
                };
                to_value(&core.find(win, needle, how).await?)
            }
            AppCall::EditorReplaceAll {
                needle,
                with,
                match_case,
                whole_word,
            } => {
                let how = FindOptions {
                    match_case,
                    whole_word,
                };
                to_value(&core.replace_all(win, needle, with, how).await?)
            }
            AppCall::EditorPick => to_value(&self.pick(win).await?),
            AppCall::EditorNew => self
                .host
                .get()
                .and_then(|host| host.open_window(None))
                .map(|()| Value::Null)
                .ok_or_else(|| BROKE.into()),
            AppCall::EditorCheck => to_value(&core.check(win).await?),
            AppCall::EditorSettle { mine } => to_value(&core.settle(win, mine).await?),
            AppCall::EditorTake => core.take(win).map(|()| Value::Null),
            AppCall::EditorDiscard => {
                core.discard(win);
                ctx.window.close();
                Ok(Value::Null)
            }
            _ => Err("That isn't something the text editor does.".into()),
        };
        self.draft_soon(ctx);
        reply
    }

    fn started(&self, app: &gtk4::Application, env: &Rc<AppEnv>) {
        let _ = self.host.set(Host {
            core: self.core.clone(),
            app: app.downgrade(),
            env: Rc::downgrade(env),
        });
    }

    /// A window for each file, and one for each text kept from last time.
    fn launched(&self, targets: &[TokenTarget]) -> bool {
        let Some(host) = self.host.get() else {
            return false;
        };
        let kept = self.core.take_kept();
        let any = !targets.is_empty() || !kept.is_empty();
        for start in kept {
            host.open_window(Some(start));
        }
        for target in targets {
            match launched_path(std::slice::from_ref(target)) {
                Ok(path) => host.open_launched(path),
                Err(words) => {
                    host.open_window(Some(Start::Problem(words)));
                }
            }
        }
        any
    }

    fn unsaved(&self, win: u32) -> bool {
        self.core.unsaved(win)
    }

    fn keeps_pages(&self) -> bool {
        self.core.edited()
    }

    fn forget(&self, win: u32, _keep_draft: bool) {
        self.core.close(win);
    }

    fn flush(&self, _closing_last: bool) {
        self.core.flush();
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use pikko_apps_core::editor::OpenError;

    use super::*;
    use crate::apps::viewer::NOT_THERE;

    /// A home folder, and the editor in its `run`th run.
    struct Desk {
        dir: tempfile::TempDir,
        main: glib::MainContext,
        run: u32,
        core: EditorCore,
    }

    fn start(dir: &Path, run: u32) -> EditorCore {
        EditorCore::open(&dir.join("drafts"), run, 0, &|pid, _| pid == run)
    }

    impl Desk {
        fn new() -> Desk {
            let dir = tempfile::tempdir().unwrap();
            let core = start(dir.path(), 1);
            Desk {
                dir,
                main: glib::MainContext::new(),
                run: 1,
                core,
            }
        }

        /// The editor stops, just like that, and is started again.
        fn restart(&mut self) {
            self.run += 1;
            self.core = start(self.dir.path(), self.run);
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = fs::canonicalize(self.dir.path()).unwrap().join(name);
            fs::write(&path, bytes).unwrap();
            path
        }

        fn view(&self, win: u32) -> EditorView {
            self.main.block_on(self.core.view(win)).unwrap()
        }

        fn open(&self, win: u32, path: &Path) -> EditorView {
            self.core.start(win, self.core.start_for(real(path.into())));
            self.view(win)
        }

        /// Puts `text` before what is there.
        fn write(&self, win: u32, text: &str) -> EditorChanged {
            self.core.change(win, 0, 0, text).unwrap()
        }

        fn save(&self, win: u32, answers: &[EditorAnswer]) -> Result<EditorSaved, String> {
            let save = self.core.save(win, false, answers, async |_| None);
            self.main.block_on(save)
        }

        fn save_as(&self, win: u32, to: &Path) -> Result<EditorSaved, String> {
            let choose = async |_: String| Some(to.to_path_buf());
            self.main.block_on(self.core.save(win, true, &[], choose))
        }

        fn check(&self, win: u32) -> EditorDisk {
            self.main.block_on(self.core.check(win)).unwrap()
        }

        fn settle(&self, win: u32, mine: bool) -> Option<EditorView> {
            self.main.block_on(self.core.settle(win, mine)).unwrap()
        }

        fn drafts(&self) -> usize {
            self.core.flush();
            fs::read_dir(self.dir.path().join("drafts/editor")).map_or(0, |d| d.count())
        }
    }

    fn is_saved(saved: Result<EditorSaved, String>) -> bool {
        matches!(saved, Ok(EditorSaved::Saved { unsaved: false, .. }))
    }

    #[test]
    fn a_file_is_saved_the_way_it_was() {
        let desk = Desk::new();
        // Windows line endings, and marks that Viewer would take out.
        let path = desk.file("a.txt", "\u{200F}שלום\r\n\u{202B}x\r\n".as_bytes());
        let view = desk.open(1, &path);
        assert_eq!(view.text, "\u{200F}שלום\n\u{202B}x\n");
        assert_eq!(view.file.lines, EditorLines::Windows);
        assert!(view.file.saved && !view.unsaved && !view.kept);
        assert!(!desk.core.edited());

        let after = desk.write(1, "😀\n");
        let len = editor::utf16_len(&view.text) as u32;
        assert_eq!((after.len, after.unsaved), (len + 3, true));
        assert!(is_saved(desk.save(1, &[])));
        let now = "😀\r\n\u{200F}שלום\r\n\u{202B}x\r\n";
        assert_eq!(fs::read(&path).unwrap(), now.as_bytes());

        desk.write(1, "z");
        assert!(desk.core.unsaved(1) && desk.core.edited());
        assert!(!desk.core.change(1, 0, 1, "").unwrap().unsaved);
        assert!(desk.core.change(1, 1, 0, "in the emoji").is_err());
        assert!(desk.core.change(1, 0, 900, "").is_err());
        assert!(!desk.core.unsaved(1));
    }

    #[test]
    fn unsaved_text_comes_back() {
        let mut desk = Desk::new();
        let path = desk.file("a.txt", b"tea\r\n");
        desk.open(1, &path);
        desk.write(1, "green ");
        desk.view(2);
        desk.write(2, "no file yet");
        desk.open(3, &desk.file("b.txt", b"not changed"));
        assert_eq!(desk.drafts(), 2);

        desk.restart();
        let view = desk.open(1, &path);
        assert_eq!(view.text, "green tea\n");
        assert!(view.kept && view.unsaved && view.file.saved);
        assert!(!desk.view(1).kept, "it is said once");
        let rest = desk.core.take_kept();
        assert_eq!(rest.len(), 1);
        desk.core.start(2, rest[0].clone());
        let view = desk.view(2);
        assert_eq!(view.text, "no file yet");
        assert!(view.kept && view.unsaved && !view.file.saved);

        assert!(is_saved(desk.save(1, &[])));
        assert_eq!(fs::read(&path).unwrap(), b"green tea\r\n");
        desk.core.discard(2);
        assert!(!desk.core.unsaved(2));
        assert_eq!(desk.drafts(), 0);
    }

    #[test]
    fn text_whose_window_closed_unasked_comes_back_in_the_next() {
        let mut desk = Desk::new();
        let path = desk.file("a.txt", b"tea");
        desk.open(1, &path);
        for c in ["d", "c", "b"] {
            desk.write(1, c);
            desk.core.flush();
        }
        desk.core.close(1);
        let view = desk.open(2, &path);
        assert_eq!((view.text.as_str(), view.kept), ("bcdtea", true));
        desk.write(2, "a");
        assert_eq!(desk.drafts(), 1);
        // Closed before its page asked for the text.
        desk.core.close(2);
        desk.core.start(3, desk.core.start_for(path.clone()));
        desk.core.close(3);
        desk.restart();
        assert_eq!(desk.open(1, &path).text, "abcdtea");
    }

    #[test]
    fn a_save_leaves_no_draft_behind() {
        let desk = Desk::new();
        let path = desk.file("a.txt", b"one");
        desk.open(1, &path);
        desk.write(1, "older ");
        assert_eq!(desk.drafts(), 1);
        desk.write(1, "newer ");
        assert!(is_saved(desk.save(1, &[])));
        let drafts = desk.dir.path().join("drafts/editor");
        assert_eq!(fs::read_dir(drafts).unwrap().count(), 0);
    }

    #[test]
    fn text_typed_while_the_file_is_read_again_does_not_replace_it_unasked() {
        let desk = Desk::new();
        let path = desk.file("a.txt", b"one");
        desk.open(1, &path);
        fs::write(&path, "theirs").unwrap();
        assert_eq!(desk.settle(1, false).unwrap().text, "theirs");
        desk.write(1, "mine ");
        assert_eq!(desk.save(1, &[]), Ok(EditorSaved::Changed));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
    }

    #[test]
    fn a_kept_text_knows_what_its_file_was() {
        let mut desk = Desk::new();
        let path = desk.file("a.txt", b"one");
        desk.open(1, &path);
        desk.write(1, "mine ");
        assert_eq!(desk.drafts(), 1);
        fs::write(&path, "theirs").unwrap();
        desk.restart();
        assert_eq!(desk.open(1, &path).text, "mine one");
        assert_eq!(desk.save(1, &[]), Ok(EditorSaved::Changed));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");

        // Saved just before the end: there is nothing to bring back.
        fs::write(&path, "mine one").unwrap();
        desk.restart();
        let view = desk.open(1, &path);
        assert!(!view.kept && !view.unsaved);
        assert_eq!(desk.drafts(), 0);
    }

    #[test]
    fn a_draft_written_late_does_not_bring_the_text_back() {
        let desk = Desk::new();
        desk.view(1);
        desk.write(1, "a");
        let late = desk.core.draft(1).unwrap();
        desk.core.discard(1);
        desk.core.journal.keep(&late).unwrap();
        assert_eq!(desk.drafts(), 0);
    }

    #[test]
    fn it_is_said_when_no_draft_can_be_kept() {
        let desk = Desk::new();
        let in_the_way = desk.file("drafts", b"");
        desk.view(1);
        desk.write(1, "a");
        assert!(desk.core.draft_in(1).is_some());
        assert!(desk.core.draft_in(1).is_none(), "one at a time");
        let keep = || desk.main.block_on(desk.core.keep(1));
        assert_eq!(keep(), Some(false));
        assert_eq!(keep(), None);
        fs::remove_file(in_the_way).unwrap();
        assert_eq!(keep(), Some(true));
        assert_eq!(desk.drafts(), 1);
        assert!(desk.core.draft_in(1).is_none(), "nothing changed");
    }

    #[test]
    fn a_file_that_changed_is_never_written_over_unasked() {
        let desk = Desk::new();
        let path = desk.file("a.txt", b"one");
        desk.open(1, &path);
        desk.write(1, "mine ");
        assert_eq!(desk.check(1), EditorDisk::Same);
        fs::write(&path, "theirs").unwrap();
        assert_eq!(desk.check(1), EditorDisk::Changed);
        assert_eq!(desk.save(1, &[]), Ok(EditorSaved::Changed));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
        assert!(is_saved(desk.save(1, &[EditorAnswer::Replace])));
        assert_eq!(fs::read(&path).unwrap(), b"mine one");

        fs::remove_file(&path).unwrap();
        assert_eq!(desk.save(1, &[]), Ok(EditorSaved::Gone));
        assert!(!path.exists());
        assert_eq!(desk.check(1), EditorDisk::Gone);
        assert!(desk.core.unsaved(1), "no file has it any more");
        assert!(is_saved(desk.save(1, &[EditorAnswer::Replace])));
        assert_eq!(fs::read(&path).unwrap(), b"mine one");
    }

    #[test]
    fn going_on_with_this_text_or_with_the_file() {
        let desk = Desk::new();
        let path = desk.file("a.txt", b"one");
        desk.open(1, &path);
        fs::write(&path, "theirs").unwrap();
        assert_eq!(desk.settle(1, true), None);
        assert_eq!(desk.check(1), EditorDisk::Same);
        assert!(desk.core.unsaved(1));
        assert!(is_saved(desk.save(1, &[])));
        assert_eq!(fs::read(&path).unwrap(), b"one");

        desk.write(1, "mine ");
        assert_eq!(desk.drafts(), 1);
        fs::write(&path, "theirs").unwrap();
        let view = desk.settle(1, false).unwrap();
        assert_eq!((view.text.as_str(), view.unsaved), ("theirs", false));
        assert_eq!(desk.view(1).text, "mine one", "until the page shows it");
        desk.core.take(1).unwrap();
        assert_eq!(desk.view(1).text, "theirs");
        assert_eq!(desk.drafts(), 0);
        desk.settle(1, false);
        desk.write(1, "more ");
        assert!(desk.core.take(1).is_err(), "nothing typed is dropped");
    }

    #[test]
    fn an_unusual_encoding_is_said_before_saving() {
        let desk = Desk::new();
        let text = "Le café et la crème brûlée sont très appréciés à Noël.\n".repeat(20);
        let latin: Vec<u8> = text.chars().map(|c| c as u8).collect();
        let path = desk.file("a.txt", &latin);
        let encoding = "windows-1252".to_owned();
        let view = desk.open(1, &path);
        assert_eq!((&view.file.encoding, &view.text), (&encoding, &text));
        desk.write(1, "\n");
        let asks = EditorSaved::Encoding {
            encoding: encoding.clone(),
        };
        assert_eq!(desk.save(1, &[]), Ok(asks));
        assert_eq!(fs::read(&path).unwrap(), latin);
        assert!(is_saved(desk.save(1, &[EditorAnswer::KeepEncoding])));
        assert_eq!(fs::read(&path).unwrap(), [&b"\n"[..], &latin].concat());

        desk.core.change(1, 1, 0, "中").unwrap();
        let asks = EditorSaved::Character {
            ch: "中".into(),
            line: 2,
            encoding,
        };
        assert_eq!(desk.save(1, &[]), Ok(asks));
        let saved = desk.save(1, &[EditorAnswer::Utf8]).unwrap();
        let EditorSaved::Saved { file, .. } = &saved else {
            panic!("{saved:?}");
        };
        assert_eq!(file.encoding, "UTF-8");
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("\n中{text}"));
    }

    #[test]
    fn what_could_not_be_read_is_not_lost_unasked() {
        let desk = Desk::new();
        let bytes = b"\xEF\xBB\xBFok \xFF\n";
        let path = desk.file("a.txt", bytes);
        assert!(desk.open(1, &path).file.lossy);
        assert_eq!(desk.save(1, &[]), Ok(EditorSaved::Lossy));
        assert_eq!(fs::read(&path).unwrap(), bytes);

        // The file itself is safe when a copy is saved, and the copy is what is open then.
        let copy = path.with_file_name("copy.txt");
        assert!(is_saved(desk.save_as(1, &copy)));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let file = desk.view(1).file;
        assert_eq!((file.name.as_str(), file.lossy), ("copy.txt", false));

        desk.open(2, &path);
        assert!(is_saved(desk.save(2, &[EditorAnswer::LoseBytes])));
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{FEFF}ok \u{FFFD}\n");
    }

    #[test]
    fn a_new_text_is_saved_where_the_person_chooses() {
        let desk = Desk::new();
        desk.view(1);
        desk.write(1, "hello");
        assert_eq!(desk.save(1, &[]), Ok(EditorSaved::Cancelled));
        let home = desk.dir.path();
        let to = home.join("nowhere/a.txt");
        assert_eq!(desk.save_as(1, &to), Err(NO_FOLDER.into()));
        assert_eq!(desk.save_as(1, home), Err(NOT_A_PLACE.into()));
        assert!(desk.core.unsaved(1));
        assert!(is_saved(desk.save_as(1, &home.join("a.txt"))));
        assert_eq!(fs::read(home.join("a.txt")).unwrap(), b"hello");
        assert_eq!(desk.drafts(), 0);
    }

    #[test]
    fn a_file_that_cannot_be_edited_says_why() {
        let desk = Desk::new();
        let big = format!("{}\n", "a".repeat(63)).repeat(MAX_TEXT / 64);
        let line = "ழ".repeat(MAX_LINE);
        assert_eq!(desk.open(1, &desk.file("most", big.as_bytes())).text, big);
        assert_eq!(desk.open(2, &desk.file("long", line.as_bytes())).text, line);
        for (name, bytes, words) in [
            ("big", format!("{big}a"), TOO_BIG),
            ("line", format!("{line}a"), LONG_LINE),
            ("zip", "PK\u{3}\u{4}\0".into(), OpenError::Binary.words()),
        ] {
            let view = desk.open(3, &desk.file(name, bytes.as_bytes()));
            assert_eq!(view.problem.as_deref(), Some(words), "{name}");
            assert!(view.text.is_empty() && !view.file.saved && desk.core.is_empty(3));
            desk.core.close(3);
        }
        let gone = desk.open(4, Path::new("/nonexistent/a.txt"));
        assert_eq!(gone.problem.as_deref(), Some(NOT_THERE));
        desk.write(4, "a new text");
        assert_eq!(desk.view(4).problem, None);
    }

    #[test]
    fn find_and_replace_count_as_the_page_does() {
        let desk = Desk::new();
        desk.view(1);
        desk.write(1, "😀 tea, Tea\n");
        let find = desk.core.find(1, "tea".into(), FindOptions::default());
        let found = desk.main.block_on(find).unwrap();
        assert_eq!((found.count, found.at), (2, vec![3, 6, 8, 11]));

        let how = FindOptions {
            match_case: true,
            whole_word: true,
        };
        let replace = |with: &str| {
            let all = desk.core.replace_all(1, "tea".into(), with.into(), how);
            desk.main.block_on(all)
        };
        assert_eq!(replace(&"x".repeat(MAX_LINE)), Err(LINE_TOO_LONG.into()));
        assert_eq!(replace(&"x\n".repeat(MAX_TEXT)), Err(TOO_LONG.into()));
        let done = replace("coffee").unwrap();
        assert_eq!((done.count, &*done.text), (1, "😀 coffee, Tea\n"));
        assert_eq!(desk.view(1).text, done.text);
        let len = editor::utf16_len(&done.text) as u32;
        assert_eq!(desk.write(1, "!").len, len + 1);
    }

    #[test]
    fn a_file_has_one_window_and_an_empty_one_takes_it() {
        let desk = Desk::new();
        let path = desk.file("a.txt", b"x");
        let link = path.with_file_name("link.txt");
        symlink(&path, &link).unwrap();
        desk.core.start(4, desk.core.start_for(real(link.clone())));
        assert_eq!(desk.core.window_of(&path), Some(4), "before its page asks");
        desk.view(4);
        assert_eq!(desk.core.window_of(&real(link)), Some(4));
        assert!(!desk.core.is_empty(4));
        desk.core.close(4);
        assert_eq!(desk.core.window_of(&path), None);

        desk.view(5);
        desk.write(5, "a");
        assert_eq!(desk.drafts(), 1);
        desk.core.change(5, 0, 1, "").unwrap();
        assert!(desk.core.is_empty(5));
        let (path, opened) = read(&path).unwrap();
        desk.core.put(5, path, opened).unwrap();
        assert_eq!((desk.view(5).text.as_str(), desk.drafts()), ("x", 0));
    }

    #[test]
    fn a_file_the_person_may_not_change_is_asked_about() {
        for kind in [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem] {
            assert!(matches!(
                Stop::from(io::Error::from(kind)),
                Stop::Ask(EditorSaved::ReadOnly)
            ));
        }
        assert!(matches!(
            Stop::from(io::Error::from(ErrorKind::StorageFull)),
            Stop::Failed(FULL)
        ));
    }

    #[test]
    fn the_page_has_the_same_limits() {
        let page = include_str!("../../../ui/src/apps/editor/limits.ts");
        assert!(page.contains("MAX_TEXT = 10 * 1024 * 1024;"));
        assert!(page.contains("MAX_LINE = 100_000;"));
        assert!(page.contains("MAX_LINES = 500_000;"));
        assert_eq!(
            (MAX_TEXT, MAX_LINE, MAX_LINES),
            (10 * 1024 * 1024, 100_000, 500_000)
        );
    }

    #[test]
    fn a_file_with_too_many_lines_is_refused() {
        let desk = Desk::new();
        let most = desk.file("most.txt", "\n".repeat(MAX_LINES - 1).as_bytes());
        assert!(read(&most).is_ok());
        let more = desk.file("more.txt", "\n".repeat(MAX_LINES).as_bytes());
        assert_eq!(read(&more).err().unwrap(), MANY_LINES);
    }
}
