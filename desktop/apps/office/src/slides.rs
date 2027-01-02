//! Slides' module: one `SlidesModule` per `pikko-app slides` process, with one
//! small session per window.
//!
//! A deck lives in Pikko's own format (`pikko-doc`, extension `.pikkoslides`).
//! The page holds the editor and the show; the module opens, validates and
//! writes files, runs `pikko-export` with a fixed command line, and is the
//! only thing that asks agentd for `docs.create` (through the locked-down
//! `Invoker`, in the Docs module that this one borrows for the dock flow).
//!
//! Safety rules this file keeps:
//! - a save writes a temporary file beside the target and renames it over, so
//!   a power cut leaves the old file or the new one, never half of one;
//! - a body is parsed with the format's strict parser and `validate`d before
//!   anything is written; a refused body changes nothing;
//! - an export never overwrites (a numbered name is used instead) and runs
//!   `pikko-export` with a fixed command line, no shell, no agentd;
//! - nothing leaves the device unless the person asks: the only request to
//!   the assistant is "make a deck from this document", and a cloud one asks
//!   first, on the shell's dock, never in this window (ruling P35). The
//!   document's path exists only inside that one request;
//! - while a slideshow runs the module holds the shell's notifications
//!   (`Shell1.SetPresenting`), through one lasting bus connection so the shell
//!   can drop the hold if this process dies.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::{HandoffStep, SlideExportFormat};
use pikko_apps_common::chunks::{Assembler, ChunkError, UploadId};
use pikko_apps_common::tokens::{existing_file, save_target};
use pikko_apps_core::drafts::{DraftStore, MAX_DRAFT_BYTES, pid_alive, scan_orphans};
use pikko_doc::{
    AssetId, Body, Container, Deck, FORMAT_VERSION, Kind, Layout, MAX_ASSET_BYTES, MAX_BODY_BYTES,
    MAX_SLIDES, MAX_UNPACKED_BYTES, Run, Slide, Theme, load, save, validate,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::onlyoffice::Handoff;

use crate::docs::{
    CLOSED, DocsModule, GENERIC, MakeStart, Offered, Waiter, drop_offered, file_name, lock,
    mime_of, next_session, now_unix, save_words, stem, write_atomic,
};

/// The extension of Pikko's own deck files.
pub const EXTENSION: &str = "pikkoslides";
/// Where the installed export helper is (fixed; the module never searches).
pub use crate::docs::EXPORT_PROGRAM;
/// The words sent with a document when a deck is made from it. Fixed: the
/// page chooses the document, never the request.
pub const FROM_DOCUMENT_PROMPT: &str = "Make a slide deck from this document.";

const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_SESSIONS: usize = 16;
const MAX_PICTURE_BYTES: usize = MAX_UNPACKED_BYTES - MAX_BODY_BYTES - 1024 * 1024;
const MAX_EXPORT_NAMES: u32 = 99;

/// Said to a call for a deck this window no longer holds: nothing was written.
const ANOTHER_DECK: &str = "Another deck is open here now, so nothing was saved.";
const NOT_ITS_PICTURE: &str = "Another deck is open here now, so the picture wasn't added.";
const TOO_BIG_TO_SAVE: &str = "This deck is too big to save. The limit is 5 MB of text, so remove some slides or split it into two decks.";
const SAVE_FIRST: &str = "Save the deck first.";
const CHOOSE_FIRST: &str = "Choose where to save first.";
const NOT_UNDERSTOOD: &str = "That deck couldn't be understood, so nothing was saved.";
/// Said when a deck is too big for the draft journal (never cut).
pub const AUTOSAVE_OFF: &str = "Autosave is off for this large deck.";
/// Said when an earlier run's unsaved deck is on offer.
pub const KEPT_DECK: &str = "I kept your unsaved deck.";
const HANDOFF: &str =
    "Slides opens its own decks. PowerPoint and other Office files can be edited in OnlyOffice.";
const OFFICE_EXTENSIONS: &[&str] = &[
    "pptx", "ppt", "potx", "odp", "docx", "doc", "odt", "rtf", "xlsx", "xls", "ods",
];

/// The shell's notification hold for a slideshow. The real one calls
/// `Shell1.SetPresenting` on one lasting session-bus connection; tests give a
/// fake that records the calls.
pub trait PresentingHold: Send + Sync + 'static {
    fn set_presenting(
        &self,
        on: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;
}

/// The real hold: `Shell1.SetPresenting` over a session-bus connection that
/// lives as long as this value. The shell records this connection's name and
/// also drops the hold if the name disappears (a crash).
#[derive(Default)]
pub struct ShellHold {
    conn: Mutex<Option<zbus::Connection>>,
}

impl PresentingHold for ShellHold {
    fn set_presenting(
        &self,
        on: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move {
            const FAIL: &str = "I couldn't reach the desktop to hold notifications.";
            let cached = self.conn.lock().map_err(|_| FAIL.to_owned())?.clone();
            let conn = match cached {
                Some(c) => c,
                None => {
                    let c = zbus::Connection::session()
                        .await
                        .map_err(|_| FAIL.to_owned())?;
                    if let Ok(mut slot) = self.conn.lock() {
                        *slot = Some(c.clone());
                    }
                    c
                }
            };
            conn.call_method(
                Some(pikko_shell_core::shellctl::BUS_NAME),
                pikko_shell_core::shellctl::PATH,
                Some(pikko_shell_core::shellctl::INTERFACE),
                pikko_shell_core::shellctl::SET_PRESENTING,
                &(on,),
            )
            .await
            .map(|_| ())
            .map_err(|_| FAIL.to_owned())
        })
    }
}

struct Session {
    /// Names what this window holds now; 0 until something is opened.
    id: u32,
    /// The file the deck lives in; `None` until the first save.
    target: Option<PathBuf>,
    /// Where `SlidesSaveAs` chose; becomes `target` once a save succeeds.
    pending: Option<PathBuf>,
    assets: BTreeMap<AssetId, Vec<u8>>,
    uploads: Assembler,
    /// The token and script of the body last handed to the page.
    body: Option<(String, Vec<u8>)>,
    /// The page was given its window's own kept deck, and hasn't kept anything
    /// since: it may never have arrived.
    resumed: bool,
    used: u64,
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

pub struct SlidesModule {
    inner: Mutex<Inner>,
    export_program: PathBuf,
    handoff: Handoff,
    /// The dock flow for `docs.create` (one question at a time) is Docs'.
    maker: Arc<DocsModule>,
    hold: Arc<dyn PresentingHold>,
    /// Windows with a slideshow running.
    presenting: tokio::sync::Mutex<HashSet<u32>>,
    /// Unsaved decks, in the folder Docs keeps its own in (under Slides' name).
    drafts: DraftStore,
    state_dir: PathBuf,
    pid: u32,
}

/// A blank deck: one title slide.
pub fn blank() -> Deck {
    Deck {
        format_version: FORMAT_VERSION,
        title: "Untitled".to_owned(),
        theme: Theme::Pikko,
        slides: vec![Slide {
            layout: Layout::Title,
            title: vec![Run::plain("Untitled")],
            body: Vec::new(),
            right: Vec::new(),
            image: None,
            notes: String::new(),
        }],
    }
}

fn chunk_words(e: ChunkError) -> String {
    match e {
        ChunkError::OverCap => TOO_BIG_TO_SAVE.to_owned(),
        other => other.words().to_owned(),
    }
}

impl SlidesModule {
    /// `maker` is the Docs module that runs the dock flow for a deck made
    /// from a document; `hold` is the shell's notification hold.
    pub fn new(
        maker: Arc<DocsModule>,
        export_program: PathBuf,
        hold: Arc<dyn PresentingHold>,
    ) -> Arc<SlidesModule> {
        let (state_dir, pid, pid_start) = maker.draft_home();
        Arc::new(SlidesModule {
            inner: Mutex::new(Inner::default()),
            drafts: DraftStore::new(&state_dir, "slides", pid, pid_start),
            state_dir,
            pid,
            handoff: Handoff::new(export_program.clone()),
            export_program,
            maker,
            hold,
            presenting: tokio::sync::Mutex::new(HashSet::new()),
        })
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

    /// Window `win` is gone for good: see [`DocsModule::forget`]. A slideshow
    /// still on in it is ended by [`SlidesModule::end_present`].
    pub fn forget(&self, win: u32, keep_draft: bool) {
        if let Ok(mut inner) = lock(&self.inner) {
            inner.gone.insert(win);
            inner.sessions.remove(&win);
            inner.offered.remove(&win);
        }
        if !keep_draft {
            let _ = self.drafts.clear(&self.draft_key(win));
        }
    }

    fn draft_key(&self, win: u32) -> String {
        format!("w{}-{}", self.pid, win)
    }

    /// Starts window `win`'s session over for another deck. What was kept for
    /// the last one goes, unless the page was handed it back and has kept
    /// nothing since: that text may never have been shown, so it is set aside.
    fn reset(&self, win: u32, s: &mut Session) {
        match self.own_draft(win) {
            Some(d) if s.resumed => self.set_aside(win, &d),
            _ => {
                let _ = self.drafts.clear(&self.draft_key(win));
            }
        }
        let used = s.used;
        *s = Session::new(used);
    }

    /// Moves the window's kept deck out of its slot, which the next deck takes.
    /// A later run offers it as any kept deck.
    fn set_aside(&self, win: u32, draft: &pikko_apps_core::drafts::Draft) {
        let aside = format!("{}-unread", self.draft_key(win));
        let moved = self.drafts.write(&aside, &draft.text, draft.saved_at);
        if moved.is_ok() {
            let _ = self.drafts.clear(&self.draft_key(win));
        }
    }

    /// This window's own autosave draft, when this process still holds it (the
    /// page was released while hidden, or its web process died, and has started again).
    fn own_draft(&self, win: u32) -> Option<pikko_apps_core::drafts::Draft> {
        self.drafts.read(&self.draft_key(win))
    }

    /// [`SlidesModule::with`], for a call about the deck `doc` names (the `doc`
    /// of the reply that opened it): refused once the window holds another one.
    fn with_doc<T>(
        &self,
        win: u32,
        doc: u32,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_doc_or(win, doc, ANOTHER_DECK, f)
    }

    /// [`SlidesModule::with_doc`], refusing with `words`.
    fn with_doc_or<T>(
        &self,
        win: u32,
        doc: u32,
        words: &str,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with(win, |s| {
            // Its session was dropped: the page still has the deck, and Save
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

    /// Refuses, before a dialog is shown for it, a deck that isn't open any more.
    pub fn still_open(&self, win: u32, doc: u32) -> Result<(), String> {
        self.with_doc(win, doc, |_| Ok(()))
    }

    /// A file for the dynamic resolver: `slides/body/<token>` or
    /// `slides/asset/<sha256>`.
    pub fn content(&self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        let inner = self.inner.lock().ok()?;
        if let Some(token) = key.strip_prefix("slides/body/") {
            return inner.sessions.values().find_map(|s| {
                s.body
                    .as_ref()
                    .filter(|(t, _)| t == token)
                    .map(|(_, b)| (b.clone(), "text/javascript"))
            });
        }
        if let Some(hex) = key.strip_prefix("slides/asset/") {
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

    /// `deck` as the page loads it: a script that hands the text to
    /// `JSON.parse` (the page may not fetch). Made before the window lets go of
    /// what it holds, so a deck that can't be shown never takes its place.
    fn script_of(deck: &Deck) -> Result<Vec<u8>, String> {
        let body = serde_json::to_vec(deck).map_err(|_| GENERIC.to_owned())?;
        if body.len() > MAX_BODY_BYTES {
            return Err("That deck is too big to open.".to_owned());
        }
        let text = String::from_utf8(body).map_err(|_| GENERIC.to_owned())?;
        let literal = serde_json::to_string(&text).map_err(|_| GENERIC.to_owned())?;
        Ok(format!("window.__pikkoSlidesBody=JSON.parse({literal});").into_bytes())
    }

    /// The reply for a deck now open in a window. Its `doc` names it: the calls
    /// that write carry it back.
    fn hand_over(s: &mut Session, script: Vec<u8>, name: &str, saved: bool) -> Value {
        let token = Uuid::new_v4().simple().to_string();
        let url = format!("pikko://app/slides/body/{token}");
        s.body = Some((token, script));
        json!({ "doc": s.id, "body_url": url, "name": name, "saved": saved })
    }

    /// A new, blank, unsaved deck.
    pub fn new_deck(&self, win: u32) -> Result<Value, String> {
        let script = Self::script_of(&blank())?;
        self.with(win, |s| {
            self.reset(win, s);
            Ok(Self::hand_over(s, script, "Untitled", false))
        })
    }

    /// A new, unsaved deck that starts as a copy of a template from the
    /// package (`path` is the package's own file, never a page's). It has no
    /// file behind it, so Save asks where to keep it.
    pub fn new_from_template(&self, win: u32, path: &Path, title: &str) -> Result<Value, String> {
        let c = crate::docs::read_template(path, Kind::Deck)?;
        let Body::Deck(deck) = c.body else {
            return Err("That template isn't a slide deck.".to_owned());
        };
        let script = Self::script_of(&deck)?;
        self.with(win, |s| {
            self.reset(win, s);
            s.assets = c.assets;
            Ok(Self::hand_over(s, script, title, false))
        })
    }

    /// Opens a file the person chose. `path` came from a token the host
    /// resolved; it is checked against `roots` again here. A PowerPoint or
    /// other Office file is not imported: the reply says so (`handoff`).
    pub fn open(&self, win: u32, path: &Path, roots: &Roots) -> Result<Value, String> {
        let path = existing_file(roots, path)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if OFFICE_EXTENSIONS.contains(&ext.as_str()) {
            return Ok(
                json!({ "handoff": "onlyoffice", "message": HANDOFF, "name": file_name(&path) }),
            );
        }
        match ext.as_str() {
            EXTENSION => {}
            "pikkodoc" => return Err("That's a document. Open it in Docs.".to_owned()),
            "pikkosheet" => return Err("That's a spreadsheet. Open it in Sheets.".to_owned()),
            _ => return Err("Slides can't open that kind of file.".to_owned()),
        }
        let len = std::fs::metadata(&path)
            .map_err(|_| "That file isn't available any more.".to_owned())?
            .len();
        if len > (MAX_UNPACKED_BYTES as u64) + 1024 * 1024 {
            return Err("That deck is too big to open.".to_owned());
        }
        let bytes = std::fs::read(&path).map_err(|_| "I couldn't read that file.".to_owned())?;
        let c = load(&bytes).map_err(|e| e.to_string())?;
        validate(&c).map_err(|e| e.to_string())?;
        let Body::Deck(deck) = c.body else {
            return Err("That file isn't a slide deck.".to_owned());
        };
        let name = stem(&path);
        let script = Self::script_of(&deck)?;
        self.with(win, |s| {
            self.reset(win, s);
            s.assets = c.assets;
            s.target = Some(path);
            Ok(Self::hand_over(s, script, &name, true))
        })
    }

    // ------------------------------------------------------------- uploads

    /// Opens an upload of exactly `total` bytes of the deck `doc` names;
    /// `{ upload }`. Over the cap is refused in plain words and nothing is opened.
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

    /// The upload is whole: parse, validate and write the deck's file. `id`
    /// names the deck it was made from; the file to write is taken in the same
    /// step that checks it is still the one open, so the write can't go to the
    /// file of one opened later.
    pub fn save_end(&self, win: u32, id: u32, upload: u32, roots: &Roots) -> Result<Value, String> {
        self.save_end_then(win, id, upload, roots, || {})
    }

    /// `save_end`, with `written` run once the file is on disk and before the
    /// window's deck hears of it (tests put an open there).
    fn save_end_then(
        &self,
        win: u32,
        id: u32,
        upload: u32,
        roots: &Roots,
        written: impl FnOnce(),
    ) -> Result<Value, String> {
        let (target, bytes) = self.with_doc(win, id, |s| {
            let text = s.uploads.finish(UploadId(upload)).map_err(chunk_words)?;
            let deck: Deck = serde_json::from_str(&text).map_err(|_| NOT_UNDERSTOOD.to_owned())?;
            let c = container_of(s, deck);
            validate(&c).map_err(|e| e.to_string())?;
            let bytes = save(&c).map_err(|e| e.to_string())?;
            let target = s
                .pending
                .clone()
                .or_else(|| s.target.clone())
                .ok_or_else(|| CHOOSE_FIRST.to_owned())?;
            Ok((target, bytes))
        })?;
        // Checked again just before writing: inside the roots, a plain name,
        // our own extension, and not a link or a folder.
        let target = save_target(roots, &target, EXTENSION)?;
        write_atomic(&target, &bytes).map_err(|e| save_words(&e))?;
        written();
        let name = file_name(&target);
        self.with(win, |s| {
            // Another deck was opened meanwhile: this file isn't its.
            if s.id != id {
                return Ok(());
            }
            s.target = Some(target);
            s.pending = None;
            // The file has it now; what was kept for it is not needed.
            let _ = self.drafts.clear(&self.draft_key(win));
            Ok(())
        })?;
        Ok(json!({ "name": name, "saved": true }))
    }

    /// Keeps a place chosen by the Save As dialog for the next save of the
    /// deck `doc` names.
    pub fn choose_target(&self, win: u32, doc: u32, path: PathBuf) -> Result<Value, String> {
        let name = file_name(&path);
        self.with_doc(win, doc, |s| {
            s.pending = Some(path);
            Ok(json!({ "name": name }))
        })
    }

    // -------------------------------------------------------------- drafts

    /// The upload is the autosave text; it goes to this window's draft slot,
    /// never to the deck's file. Text over the draft journal's cap is not kept,
    /// and says so (never cut). It is written while `doc` can't be replaced,
    /// and the slot is emptied in the step that replaces it: a later deck never
    /// finds this one's text there.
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

    /// This window's draft is not needed any more (the person chose not to
    /// keep the changes).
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
            .filter(|d| d.app == "slides")
            .max_by_key(|d| d.saved_at)
    }

    /// Whether a deck was kept from an earlier run whose owner is gone
    /// (`{ found, message }`), or whether this window already holds an unsaved
    /// deck of its own (`{ own }`).
    pub fn recover_find(&self, win: u32) -> Value {
        if self.own_draft(win).is_some() {
            return json!({ "found": false, "own": true });
        }
        match self.newest_orphan() {
            Some(d) => {
                if let Ok(mut inner) = lock(&self.inner) {
                    inner.offered.insert(win, (d.doc, d.saved_at));
                }
                json!({ "found": true, "message": KEPT_DECK })
            }
            None => json!({ "found": false }),
        }
    }

    /// Puts back this window's own unsaved deck, or opens one kept by an
    /// earlier run as a new, unsaved deck. A draft goes only once its deck is
    /// open; a picture that is not in the window's own pictures was never in
    /// a draft, so its slide shows none and is counted in `pictures_lost`.
    pub fn recover_take(&self, win: u32) -> Result<Value, String> {
        if let Some(draft) = self.own_draft(win) {
            return self.resume(win, &draft);
        }
        let unreadable = || "The kept deck couldn't be read, so I left it where it is.".to_owned();
        let Some(draft) = self.newest_orphan() else {
            return Err("There's no kept deck to open.".to_owned());
        };
        let mut deck: Deck = serde_json::from_str(&draft.text).map_err(|_| unreadable())?;
        let lost = drop_missing_pictures(&mut deck, &BTreeMap::new());
        validate(&Container {
            kind: Kind::Deck,
            body: Body::Deck(deck.clone()),
            assets: BTreeMap::new(),
        })
        .map_err(|_| unreadable())?;
        let script = Self::script_of(&deck)?;
        let reply = self.with(win, |s| {
            self.reset(win, s);
            let mut r = Self::hand_over(s, script, "Recovered deck", false);
            r["pictures_lost"] = json!(lost);
            Ok(r)
        })?;
        let _ = self.drafts.clear(&draft.doc);
        Ok(reply)
    }

    /// [`SlidesModule::resume_own`], with nothing lost though it can't be read.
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

    /// Puts back this window's own unsaved deck. The session (file, Save As
    /// choice, pictures) is kept, and so is the draft until a save clears it.
    fn resume_own(&self, win: u32, text: &str) -> Result<Value, String> {
        let unreadable =
            || "Your unsaved deck couldn't be read, so I left it where it is.".to_owned();
        let mut deck: Deck = serde_json::from_str(text).map_err(|_| unreadable())?;
        self.with(win, |s| {
            let lost = drop_missing_pictures(&mut deck, &s.assets);
            let c = Container {
                kind: Kind::Deck,
                body: Body::Deck(deck.clone()),
                assets: s.assets.clone(),
            };
            validate(&c).map_err(|_| unreadable())?;
            let (name, has_file) = match &s.target {
                Some(p) => (stem(p), true),
                None => ("Untitled".to_owned(), false),
            };
            let mut r = Self::hand_over(s, Self::script_of(&deck)?, &name, has_file);
            r["pictures_lost"] = json!(lost);
            r["resumed"] = json!(true);
            s.resumed = true;
            Ok(r)
        })
    }

    /// Throws away the kept deck window `win` was offered (the person said
    /// so). Any other kept deck stays, and is offered next.
    pub fn recover_drop(&self, win: u32) -> Value {
        let offered = lock(&self.inner)
            .ok()
            .and_then(|mut inner| inner.offered.remove(&win));
        drop_offered(&self.state_dir, "slides", &self.drafts, offered);
        Value::Null
    }

    // ------------------------------------------------------------ pictures

    /// Keeps a PNG or JPEG the person chose for the deck `doc` names. `path`
    /// came from a token the host resolved. The picture is checked the way a
    /// save would check it.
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
            return Err("Slides can use PNG and JPEG pictures.".to_owned());
        }
        let id = AssetId::of(&bytes);
        let mut probe_deck = blank();
        probe_deck.slides.push(Slide {
            layout: Layout::Picture,
            title: Vec::new(),
            body: Vec::new(),
            right: Vec::new(),
            image: Some(id.clone()),
            notes: String::new(),
        });
        let mut probe = Container {
            kind: Kind::Deck,
            body: Body::Deck(probe_deck),
            assets: BTreeMap::new(),
        };
        probe.assets.insert(id.clone(), bytes.clone());
        validate(&probe).map_err(|e| e.to_string())?;
        self.with_doc_or(win, doc, NOT_ITS_PICTURE, |s| {
            if !s.assets.contains_key(&id) && s.picture_bytes() + bytes.len() > MAX_PICTURE_BYTES {
                return Err("This deck already holds as many pictures as it can.".to_owned());
            }
            s.assets.insert(id.clone(), bytes);
            Ok(json!({ "asset": id.0, "url": format!("pikko://app/slides/asset/{}", id.0) }))
        })
    }

    // -------------------------------------------------------------- export

    /// Writes a PowerPoint or PDF copy beside the saved deck `doc` names. Never
    /// over another file: a taken name gets a number. No assistant is involved.
    pub async fn export(
        &self,
        win: u32,
        doc: u32,
        format: SlideExportFormat,
        roots: &Roots,
    ) -> Result<Value, String> {
        let target = self.with_doc(win, doc, |s| {
            s.target.clone().ok_or_else(|| SAVE_FIRST.to_owned())
        })?;
        let input = existing_file(roots, &target).map_err(|_| SAVE_FIRST.to_owned())?;
        let word = match format {
            SlideExportFormat::Pptx => "pptx",
            SlideExportFormat::Pdf => "pdf",
        };
        let dir = input
            .parent()
            .ok_or_else(|| GENERIC.to_owned())?
            .to_path_buf();
        let base = stem(&input);
        let mut out = None;
        for n in 1..=MAX_EXPORT_NAMES {
            let name = if n == 1 {
                format!("{base}.{word}")
            } else {
                format!("{base} ({n}).{word}")
            };
            let candidate = dir.join(&name);
            if std::fs::symlink_metadata(&candidate).is_err() {
                out = Some((candidate, name));
                break;
            }
        }
        let Some((out, name)) = out else {
            return Err(
                "There are too many copies of this deck in that folder already.".to_owned(),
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
            return Err("I couldn't make that copy. Your deck wasn't changed.".to_owned());
        }
        Ok(json!({ "name": name, "format": word }))
    }

    // ------------------------------------------------------- OnlyOffice

    /// Heavy editing in OnlyOffice, on a copy of the saved deck. The page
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
                self.handoff.open(&input, "pptx").await
            }
        }
    }

    // ------------------------------------------------- make from a document

    /// Sends `docs.create { kind: "deck" }` with `args` (built by the host
    /// from [`FROM_DOCUMENT_PROMPT`] and the document's token, so the path
    /// exists only inside this call). Made on this device at once (with no
    /// model, the template deck with placeholders), or the question is on the
    /// dock and [`SlidesModule::from_document_wait`] is called next.
    pub async fn from_document_start(
        &self,
        agent: &pikko_shell_core::agent::AgentClient,
        args: Value,
    ) -> Result<MakeStart, String> {
        self.maker.make_start(agent, args).await
    }

    /// Waits for how the approval ended; on approval, the new deck's path.
    pub async fn from_document_wait(
        &self,
        w: Waiter,
    ) -> Result<(PathBuf, Option<&'static str>), String> {
        self.maker.make_wait(w).await
    }

    // ----------------------------------------------------------- presenting

    /// A slideshow starts in `win` at slide `from` (0-based). Notifications
    /// are held first; if the hold can't be made the show does not start, so
    /// nothing private pops up on a projector.
    pub async fn present(&self, win: u32, from: u32) -> Result<Value, String> {
        if from as usize >= MAX_SLIDES {
            return Err("That slide isn't in this deck.".to_owned());
        }
        let mut on = self.presenting.lock().await;
        if lock(&self.inner)?.gone.contains(&win) {
            return Err(CLOSED.to_owned());
        }
        if on.is_empty() {
            self.hold.set_presenting(true).await.map_err(|_| {
                "I couldn't stop notifications from popping up, so I didn't start the slideshow."
                    .to_owned()
            })?;
        }
        on.insert(win);
        Ok(json!({ "presenting": true, "from": from }))
    }

    /// The slideshow in `win` is over. The shell's hold ends with the last one.
    pub async fn end_present(&self, win: u32) -> Result<Value, String> {
        let mut on = self.presenting.lock().await;
        if on.remove(&win) && on.is_empty() {
            self.hold.set_presenting(false).await?;
        }
        Ok(Value::Null)
    }

    /// Every slideshow is over (the app is hidden or its last window closed).
    pub async fn end_all(&self) {
        let mut on = self.presenting.lock().await;
        if !on.is_empty() {
            on.clear();
            let _ = self.hold.set_presenting(false).await;
        }
    }
}

/// `deck` with the pictures of session `s` it uses.
/// Takes the picture off every slide whose picture is not in `assets`. Returns how many.
fn drop_missing_pictures(d: &mut Deck, assets: &BTreeMap<AssetId, Vec<u8>>) -> usize {
    let mut dropped = 0;
    for slide in &mut d.slides {
        if slide
            .image
            .as_ref()
            .is_some_and(|id| !assets.contains_key(id))
        {
            slide.image = None;
            dropped += 1;
        }
    }
    dropped
}

fn container_of(s: &Session, deck: Deck) -> Container {
    let used: Vec<&AssetId> = deck
        .slides
        .iter()
        .filter_map(|sl| sl.image.as_ref())
        .collect();
    let assets = s
        .assets
        .iter()
        .filter(|(id, _)| used.contains(id))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Container {
        kind: Kind::Deck,
        body: Body::Deck(deck),
        assets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHold;
    impl PresentingHold for NoHold {
        fn set_presenting(
            &self,
            _on: bool,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn slides(dir: &Path) -> (Arc<SlidesModule>, PathBuf, Roots) {
        let home = std::fs::canonicalize(dir).unwrap();
        let roots = Roots {
            home: home.clone(),
            drives: vec![],
        };
        let m = SlidesModule::new(
            DocsModule::new_with_agent_mode(
                home.join("state/drafts"),
                std::process::id(),
                0,
                PathBuf::from("/nonexistent"),
                false,
            ),
            PathBuf::from("/nonexistent"),
            Arc::new(NoHold),
        );
        (m, home, roots)
    }

    /// What was still under way for a tab when it closed brings nothing back.
    #[test]
    fn a_call_that_ends_after_the_close_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (m, home, roots) = slides(dir.path());
        let body = serde_json::to_string(&blank()).unwrap();
        let f = home.join("a.pikkoslides");
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut left = Vec::new();
        for (win, late) in ["nothing", "save", "open", "new", "upload", "show"]
            .into_iter()
            .enumerate()
        {
            let win = win as u32;
            let doc = m.new_deck(win).unwrap()["doc"].as_u64().unwrap() as u32;
            m.choose_target(win, doc, f.clone()).unwrap();
            let total = body.len() as u32;
            let u = m.save_begin(win, doc, total).unwrap()["upload"]
                .as_u64()
                .unwrap() as u32;
            m.save_chunk(win, doc, u, 0, &body).unwrap();
            let _ = m.save_end_then(win, doc, u, &roots, || {
                if late == "save" {
                    m.forget(win, false);
                }
            });
            m.forget(win, false);
            let _ = match late {
                "open" => m.open(win, &f, &roots),
                "new" => m.new_deck(win),
                "upload" => m.save_begin(win, doc, total),
                "show" => rt.block_on(m.present(win, 0)),
                _ => Ok(Value::Null),
            };
            if m.inner.lock().unwrap().sessions.contains_key(&win) {
                left.push(format!("{late}: the deck"));
            }
            if rt.block_on(m.presenting.lock()).contains(&win) {
                left.push(format!("{late}: its slideshow"));
            }
        }
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn a_deck_opened_while_a_save_runs_keeps_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let (m, home, roots) = slides(dir.path());
        let body = serde_json::to_string(&blank()).unwrap();
        let id = |r: Value| r["doc"].as_u64().unwrap() as u32;
        let upload = |doc: u32| {
            let u = m.save_begin(1, doc, body.len() as u32).unwrap()["upload"]
                .as_u64()
                .unwrap() as u32;
            m.save_chunk(1, doc, u, 0, &body).unwrap();
            u
        };
        let (a, b) = (home.join("a.pikkoslides"), home.join("b.pikkoslides"));
        let mut shown = 0;
        for f in [&b, &a] {
            shown = id(m.new_deck(1).unwrap());
            m.choose_target(1, shown, f.clone()).unwrap();
            m.save_end(1, shown, upload(shown), &roots).unwrap();
        }
        let mut next = 0;
        m.save_end_then(1, shown, upload(shown), &roots, || {
            next = id(m.open(1, &b, &roots).unwrap());
        })
        .unwrap();
        // The next save is of the deck that is open now, in its own file.
        assert_eq!(
            m.save_end(1, next, upload(next), &roots).unwrap()["name"],
            "b.pikkoslides"
        );
    }
}
