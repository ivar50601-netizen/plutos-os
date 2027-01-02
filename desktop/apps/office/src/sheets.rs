//! Sheets' module: one `SheetsModule` per `pikko-app sheets` process, with one
//! small session per window.
//!
//! The workbook lives here, not in the page. A session holds the cells (the
//! text exactly as the person typed it), their number formats, the charts, the
//! formula engine (`pikko-calc`) and the file the workbook lives in. The page
//! asks for the shown values of the window of cells it draws (at most 60 rows
//! by 30 columns), so no chunked upload is needed.
//!
//! Safety rules this file keeps:
//! - every cell input is checked with the format's own `validate_cell_input`
//!   before the engine sees it, and again for anything the assistant suggests;
//!   a refused edit changes nothing (an apply is all or none);
//! - a save builds the workbook, `validate`s it, writes a temporary file beside
//!   the target and renames it over, so a power cut leaves the old file or the
//!   new one, never half of one;
//! - an export never overwrites (a numbered name is used instead), only runs on
//!   a saved workbook so the copy has everything on screen, and runs
//!   `pikko-export` with a fixed command line, no shell, no agentd;
//! - the assistant sees only the cells the person pointed at and the words
//!   they typed (at most 20 KB), and nothing else leaves the device.
//! - a window with unsaved changes is never dropped to make room for another.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::{HandoffStep, SheetChartKind, SheetEdit, SheetExportFormat, SheetFormat};
use pikko_apps_common::invoker::{
    DocKind, InvokeReply, Invoker, MAX_SELECTION_BYTES, docs_rewrite_args,
};
use pikko_apps_common::tokens::{existing_file, save_target};
use pikko_apps_core::drafts::{DraftStore, MAX_DRAFT_BYTES, pid_alive, scan_orphans};
use pikko_calc::{CalcError, Changed, DateOrder, Engine, Value as CalcValue};
use pikko_doc::{
    Body, CellEntry, Chart, ChartKind, Container, FORMAT_VERSION, Kind, MAX_BODY_BYTES,
    MAX_UNPACKED_BYTES, NumFmt, Series, Sheet, Workbook, free_chart_spot, load, save,
    settle_charts, validate, validate_cell_input,
};
use pikko_ipc::Request;
use pikko_ooxml::XlsxFile;
use pikko_shell_core::agent::AgentClient;
use serde_json::{Value, json};

use crate::docs::{
    CHOOSE_FIRST, CLOSED, GENERIC, Offered, SAVE_FIRST, drop_offered, file_name, lock,
    next_session, now_unix, plain_or, save_words, stem, text_of, where_of, write_atomic,
};
use crate::onlyoffice::Handoff;
use crate::watch::{self, Editors, Watching};
pub use pikko_doc::ChartSpot;
use pikko_doc::editing::Outside;

/// The extension of Pikko's own workbook files.
pub const EXTENSION: &str = "pikkosheet";
/// Where the installed export helper is (fixed; the module never searches).
pub const EXPORT_PROGRAM: &str = "/usr/libexec/pikko/pikko-export";
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);
/// Windows whose sessions are kept.
const MAX_SESSIONS: usize = 16;
/// The most cells one window call returns: 60 rows by 30 columns.
pub const MAX_WINDOW_ROWS: u32 = 60;
pub const MAX_WINDOW_COLS: u32 = 30;
/// The most cell edits one suggestion or apply may carry (the tool's limit).
pub const MAX_EDITS: usize = 500;
/// The sheet's size (the format's own limits).
const MAX_ROWS: u32 = 1_048_576;
const MAX_COLS: u32 = 16_384;
/// The most cells one chart reads from a range.
const MAX_CHART_CELLS: u64 = 10_000;
/// The most charts on a sheet (the format's limit).
const MAX_CHARTS: usize = 50;
/// The most charts taken off that are kept: more than the page can undo.
const MAX_REMOVED: usize = 200;
/// The longest suggested cell text kept, in characters.
const MAX_INPUT_CHARS: usize = 32_767;
const MAX_EXPORT_NAMES: u32 = 99;

pub const AUTOSAVE_OFF: &str = "Autosave is off for this large workbook.";
pub const KEPT_TEXT: &str = "I kept your unsaved workbook.";
const CYCLE: &str = "That would make a cell depend on itself, so I left it as it was.";
const NO_SUCH_CELL: &str = "That cell doesn't exist.";
/// Said (and matched by the page) when edits name a workbook the window no longer holds.
const ANOTHER_BOOK: &str = "Another workbook is open in this window now, so I left it as it is.";
const NO_SUCH_SHEET: &str = "That sheet doesn't exist.";
const NO_SUCH_CHART: &str = "That chart isn't there any more.";
const TOO_BIG_TO_SAVE: &str =
    "This workbook is too big to save. Remove some of it or split it into two workbooks.";
const HANDOFF: &str =
    "Sheets opens its own workbooks. Excel and other Office files can be edited in OnlyOffice.";
const TOO_MANY_OPEN: &str = "Too many workbooks have unsaved changes. Save one and try again.";

/// Excel files Sheets opens and saves back in their own format (macro and template files open
/// to read only).
pub(crate) const EXCEL_EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xltx"];

/// Types that belong to the Office handoff, not to Sheets.
const OFFICE_EXTENSIONS: &[&str] = &[
    "xls", "ods", "csv", "doc", "odt", "rtf", "pptx", "ppt", "odp",
];

fn fmt_of(f: SheetFormat) -> NumFmt {
    match f {
        SheetFormat::General => NumFmt::General,
        SheetFormat::Number2 => NumFmt::Number2,
        SheetFormat::Percent => NumFmt::Percent,
        SheetFormat::Rupee => NumFmt::Rupee,
        SheetFormat::RupeeLakh => NumFmt::RupeeLakh,
        SheetFormat::Date => NumFmt::Date,
    }
}

fn fmt_word(f: NumFmt) -> &'static str {
    match f {
        NumFmt::General => "general",
        NumFmt::Number2 => "number2",
        NumFmt::Percent => "percent",
        NumFmt::Rupee => "rupee",
        NumFmt::RupeeLakh => "rupee_lakh",
        NumFmt::Date => "date",
    }
}

/// What one cell holds besides its value.
#[derive(Clone)]
struct Cell {
    input: String,
    fmt: NumFmt,
    bold: bool,
}

impl Cell {
    fn is_default(&self) -> bool {
        self.input.is_empty() && self.fmt == NumFmt::General && !self.bold
    }
}

struct SheetData {
    name: String,
    col_widths: Vec<u16>,
    cells: BTreeMap<(u32, u32), Cell>,
    /// Each with its number, which stays the same while the workbook is open.
    charts: Vec<(u32, Chart)>,
}

/// A chart taken off its sheet, kept so that it can be put back.
struct Removed {
    sheet: u32,
    /// Its place among the sheet's charts.
    at: usize,
    id: u32,
    chart: Chart,
}

struct Session {
    /// Names the workbook this window holds now.
    id: u32,
    title: String,
    sheets: Vec<SheetData>,
    engine: Engine,
    /// The number the next chart gets.
    next_chart: u32,
    removed: Vec<Removed>,
    /// The file the workbook lives in; `None` until the first save.
    target: Option<PathBuf>,
    /// Where `SheetsSaveAs` chose; becomes `target` once a save succeeds.
    pending: Option<PathBuf>,
    /// Changed since the last save or open.
    dirty: bool,
    /// Counts its changes: a save tells by it whether one landed meanwhile.
    edits: u64,
    /// Set when the workbook was opened from an Excel file: the file itself, kept as it was,
    /// and the workbook as it read when it was opened or last saved.
    origin: Option<Origin>,
    /// What this window last read or saved of its file (agent mode only).
    watching: Option<Watching>,
    used: u64,
}

struct Origin {
    file: XlsxFile,
    baseline: Workbook,
}

/// The day number of `unix` seconds on a clock `offset` seconds ahead of UTC.
fn today_days_at(unix: i64, offset: i32) -> i32 {
    ((unix + i64::from(offset)).div_euclid(86_400)) as i32
}

/// Today by the computer's own clock (its time zone), not UTC's.
pub(crate) fn today_days() -> i32 {
    use chrono::Offset;
    let offset = chrono::Local::now().offset().fix().local_minus_utc();
    today_days_at(now_unix(), offset)
}

impl Session {
    fn from_workbook(wb: &Workbook, title: &str) -> Session {
        let engine = Engine::new(wb, today_days());
        let mut next_chart = 0;
        let sheets = wb
            .sheets
            .iter()
            .map(|s| SheetData {
                name: s.name.clone(),
                col_widths: s.col_widths.clone(),
                cells: s
                    .cells
                    .iter()
                    .map(|c| {
                        (
                            (c.row, c.col),
                            Cell {
                                input: c.input.clone(),
                                fmt: c.fmt,
                                bold: c.bold,
                            },
                        )
                    })
                    .collect(),
                charts: {
                    let mut charts = s.charts.clone();
                    settle_charts(&s.cells, &mut charts);
                    charts
                        .into_iter()
                        .map(|c| {
                            next_chart += 1;
                            (next_chart, c)
                        })
                        .collect()
                },
            })
            .collect();
        Session {
            id: next_session(),
            title: title.to_owned(),
            sheets,
            engine,
            next_chart: next_chart + 1,
            removed: Vec::new(),
            target: None,
            pending: None,
            dirty: false,
            edits: 0,
            origin: None,
            watching: None,
            used: 0,
        }
    }

    /// Its contents changed.
    fn changed(&mut self) {
        self.dirty = true;
        self.edits += 1;
    }

    fn workbook(&self) -> Workbook {
        Workbook {
            format_version: FORMAT_VERSION,
            title: self.title.clone(),
            sheets: self
                .sheets
                .iter()
                .map(|s| Sheet {
                    name: s.name.clone(),
                    col_widths: s.col_widths.clone(),
                    cells: s
                        .cells
                        .iter()
                        .map(|((row, col), c)| CellEntry {
                            row: *row,
                            col: *col,
                            input: c.input.clone(),
                            fmt: c.fmt,
                            bold: c.bold,
                        })
                        .collect(),
                    charts: s.charts.iter().map(|(_, c)| c.clone()).collect(),
                })
                .collect(),
        }
    }

    fn container(&self) -> Container {
        Container {
            kind: Kind::Sheet,
            body: Body::Sheet(self.workbook()),
            assets: BTreeMap::new(),
        }
    }

    fn sheet(&self, i: u32) -> Result<&SheetData, String> {
        self.sheets
            .get(i as usize)
            .ok_or_else(|| NO_SUCH_SHEET.to_owned())
    }

    fn names(&self) -> Vec<&str> {
        self.sheets.iter().map(|s| s.name.as_str()).collect()
    }

    fn input_at(&self, sheet: u32, row: u32, col: u32) -> String {
        self.sheets
            .get(sheet as usize)
            .and_then(|s| s.cells.get(&(row, col)))
            .map(|c| c.input.clone())
            .unwrap_or_default()
    }

    fn fmt_at(&self, sheet: u32, row: u32, col: u32) -> NumFmt {
        self.sheets
            .get(sheet as usize)
            .and_then(|s| s.cells.get(&(row, col)))
            .map_or(NumFmt::General, |c| c.fmt)
    }

    /// Keeps `input` for a cell in the session's own table (the engine has it already).
    fn store(&mut self, sheet: u32, row: u32, col: u32, input: &str) {
        let Some(s) = self.sheets.get_mut(sheet as usize) else {
            return;
        };
        let cell = s.cells.entry((row, col)).or_insert(Cell {
            input: String::new(),
            fmt: NumFmt::General,
            bold: false,
        });
        cell.input = input.to_owned();
        if cell.is_default() {
            s.cells.remove(&(row, col));
        }
    }

    /// Keeps `input` for a cell (the engine has it already) and gives the cell its format:
    /// `fmt` when there is one (as Undo puts a cell back), else the Date format when a date
    /// goes into a cell with no format of its own. Typed or put in with other cells, it is
    /// the same.
    fn store_with_format(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        input: &str,
        fmt: Option<NumFmt>,
    ) {
        self.store(sheet, row, col, input);
        let fmt = fmt.or_else(|| {
            let value = self.engine.value(sheet as usize, row, col);
            (self.fmt_at(sheet, row, col) == NumFmt::General && typed_a_date(input, &value))
                .then_some(NumFmt::Date)
        });
        let (Some(fmt), Some(data)) = (fmt, self.sheets.get_mut(sheet as usize)) else {
            return;
        };
        let cell = data.cells.entry((row, col)).or_insert(Cell {
            input: String::new(),
            fmt: NumFmt::General,
            bold: false,
        });
        cell.fmt = fmt;
        if cell.is_default() {
            data.cells.remove(&(row, col));
        }
    }

    /// What a cell holds now, as an edit that puts it back so: the page's Undo step.
    fn was_json(&self, sheet: u32, row: u32, col: u32) -> Value {
        json!({
            "row": row,
            "col": col,
            "input": self.input_at(sheet, row, col),
            "fmt": fmt_word(self.fmt_at(sheet, row, col)),
        })
    }

    /// One cell as the page draws it.
    fn cell_json(&self, sheet: u32, row: u32, col: u32) -> Value {
        let fmt = self.fmt_at(sheet, row, col);
        let value = self.engine.value(sheet as usize, row, col);
        let kind = match value {
            CalcValue::Empty => "empty",
            CalcValue::Number(_) => "num",
            CalcValue::Text(_) => "text",
            CalcValue::Bool(_) => "bool",
            CalcValue::Error(_) => "error",
        };
        let bold = self
            .sheets
            .get(sheet as usize)
            .and_then(|s| s.cells.get(&(row, col)))
            .is_some_and(|c| c.bold);
        json!({
            "sheet": sheet,
            "row": row,
            "col": col,
            "shown": self.engine.shown(sheet as usize, row, col, fmt),
            "input": self.input_at(sheet, row, col),
            "fmt": fmt_word(fmt),
            "bold": bold,
            "kind": kind,
        })
    }

    /// The cells named by `changed`, once each, in order, as the page draws them.
    fn changed_json(&self, changed: &[Changed]) -> Vec<Value> {
        let mut seen = BTreeSet::new();
        changed
            .iter()
            .filter(|c| seen.insert((c.sheet, c.row, c.col)))
            .map(|c| self.cell_json(c.sheet as u32, c.row, c.col))
            .collect()
    }

    fn info(&self, name: &str, saved: bool) -> Value {
        let sheets: Vec<Value> = self
            .sheets
            .iter()
            .map(|s| {
                let rows = s.cells.keys().map(|k| k.0 + 1).max().unwrap_or(0);
                let cols = s.cells.keys().map(|k| k.1 + 1).max().unwrap_or(0);
                json!({ "name": s.name, "rows": rows, "cols": cols })
            })
            .collect();
        json!({ "open": true, "book": self.id, "name": name, "saved": saved, "dirty": self.dirty, "sheets": sheets })
    }

    fn display_name(&self) -> String {
        match &self.target {
            Some(p) if self.origin.is_some() => file_name(p),
            Some(p) => stem(p),
            None => "Untitled".to_owned(),
        }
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

pub struct SheetsModule {
    inner: Mutex<Inner>,
    /// Held while a window's draft slot is written or emptied, and taken before
    /// `inner`: the disk is written without `inner`, which the window's own
    /// thread waits for.
    drafting: Mutex<()>,
    state_dir: PathBuf,
    drafts: DraftStore,
    pid: u32,
    export_program: PathBuf,
    handoff: Handoff,
    /// The editor lock and the outside-change checks (agent mode design 3.3).
    editors: Editors,
    /// The order typed dates such as 5/1/2026 are read in (see [`SheetsModule::set_region`]).
    date_order: Mutex<DateOrder>,
}

fn blank_workbook() -> Workbook {
    Workbook {
        format_version: FORMAT_VERSION,
        title: "Untitled".to_owned(),
        sheets: vec![Sheet {
            name: "Sheet1".to_owned(),
            col_widths: Vec::new(),
            cells: Vec::new(),
            charts: Vec::new(),
        }],
    }
}

/// Words for a refused cell input.
fn calc_words(e: CalcError) -> Value {
    match e {
        CalcError::Cycle => json!(CYCLE),
        CalcError::Unsupported(name) => {
            let name: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
                .take(40)
                .collect();
            json!({
                "unsupported": name,
                "message": format!("Plutos Sheets doesn't know {name} yet"),
            })
        }
        CalcError::BadFormula(m) => {
            let m: String = m.chars().filter(|c| !c.is_control()).take(200).collect();
            json!(format!("I couldn't use that formula. {m}"))
        }
    }
}

/// A cell range of one sheet: sheet index and inclusive 0-based corners.
pub(crate) struct Area {
    pub sheet: usize,
    pub r0: u32,
    pub c0: u32,
    pub r1: u32,
    pub c1: u32,
}

/// `A1` as (row, col), 0-based.
fn parse_ref(s: &str) -> Option<(u32, u32)> {
    let s: String = s.chars().filter(|c| *c != '$').collect();
    let letters = s.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    if !(1..=3).contains(&letters) {
        return None;
    }
    let (l, d) = s.split_at(letters);
    if d.is_empty() || d.len() > 7 || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let col = l.bytes().fold(0u32, |a, b| {
        a * 26 + (b.to_ascii_uppercase() - b'A') as u32 + 1
    }) - 1;
    let row: u32 = d.parse().ok()?;
    ((1..=MAX_ROWS).contains(&row) && col < MAX_COLS).then(|| (row - 1, col))
}

/// `A1:B9`, `B2` or `Sheet2!A1:A9` (a quoted sheet name too).
pub(crate) fn parse_area(range: &str, names: &[&str], here: usize) -> Option<Area> {
    let (sheet, area) = match range.rsplit_once('!') {
        Some((s, a)) => {
            let s = s.trim_matches('\'');
            (names.iter().position(|n| n.eq_ignore_ascii_case(s))?, a)
        }
        None => (here, range),
    };
    let (a, b) = area.split_once(':').unwrap_or((area, area));
    let (ra, ca) = parse_ref(a)?;
    let (rb, cb) = parse_ref(b)?;
    Some(Area {
        sheet,
        r0: ra.min(rb),
        c0: ca.min(cb),
        r1: ra.max(rb),
        c1: ca.max(cb),
    })
}

fn kind_of(k: SheetChartKind) -> ChartKind {
    match k {
        SheetChartKind::Bar => ChartKind::Bar,
        SheetChartKind::Line => ChartKind::Line,
        SheetChartKind::Pie => ChartKind::Pie,
    }
}

pub(crate) fn kind_word(k: ChartKind) -> &'static str {
    match k {
        ChartKind::Bar => "bar",
        ChartKind::Line => "line",
        ChartKind::Pie => "pie",
    }
}

/// A line of the assistant's view of the cells: control characters become spaces.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl SheetsModule {
    /// `state_dir` is the drafts folder; `pid` and `pid_start` name this
    /// process as the owner of its drafts.
    pub fn new(
        state_dir: PathBuf,
        pid: u32,
        pid_start: u64,
        export_program: PathBuf,
    ) -> Arc<SheetsModule> {
        Self::new_with_agent_mode(
            state_dir,
            pid,
            pid_start,
            export_program,
            watch::agent_mode_from_env(),
        )
    }

    /// [`SheetsModule::new`] with agent mode named: on, the module watches each open file and
    /// keeps the editor lock; off, nothing is watched or written.
    pub fn new_with_agent_mode(
        state_dir: PathBuf,
        pid: u32,
        pid_start: u64,
        export_program: PathBuf,
        agent_mode: bool,
    ) -> Arc<SheetsModule> {
        // The editor records sit beside the drafts folder, in `$XDG_STATE_HOME/pikko`.
        let pikko_state = state_dir.parent().unwrap_or(&state_dir).to_path_buf();
        Arc::new(SheetsModule {
            inner: Mutex::new(Inner::default()),
            drafting: Mutex::new(()),
            drafts: DraftStore::new(&state_dir, "sheets", pid, pid_start),
            state_dir,
            pid,
            handoff: Handoff::new(export_program.clone()),
            export_program,
            editors: Editors::new(&pikko_state, pid, pid_start, agent_mode),
            date_order: Mutex::new(DateOrder::default()),
        })
    }

    /// Typed dates are read in the date order of `locale` (a locale name such as `en_IN.UTF-8`,
    /// see [`region_locale`]). Until this is called they are read month first.
    pub fn set_region(&self, locale: &str) {
        if let Ok(mut order) = self.date_order.lock() {
            *order = pikko_calc::date_order_for_locale(locale);
        }
    }

    /// `input` as a cell keeps it, when that is not what was typed: a date typed with the day
    /// and the month (5/1/2026) becomes yyyy-mm-dd, read in the region's order. Kept that way,
    /// it is the same day in a file opened in another region, and in the formula bar it reads
    /// back as the same day.
    fn kept_input(&self, input: &str) -> Option<String> {
        let order = self.date_order.lock().map(|o| *o).unwrap_or_default();
        pikko_calc::typed_date_as_iso(input, order)
    }

    /// Window `win` is gone for good: see [`DocsModule::forget`](crate::DocsModule::forget).
    pub fn forget(&self, win: u32, keep_draft: bool) {
        // An autosave under way writes its draft first; then it goes too.
        let Ok(_drafting) = lock(&self.drafting) else {
            return;
        };
        let Ok(mut inner) = lock(&self.inner) else {
            return;
        };
        inner.gone.insert(win);
        inner.offered.remove(&win);
        if let Some(w) = inner.sessions.remove(&win).and_then(|s| s.watching) {
            self.editors.close(win, &w);
        }
        drop(inner);
        if !keep_draft {
            let _ = self.drafts.clear(&self.draft_key(win));
        }
    }

    /// Window `win` lets go of the file it had (it is about to hold another, or none).
    fn release(&self, win: u32) {
        if let Ok(mut inner) = lock(&self.inner)
            && let Some(w) = inner.sessions.get_mut(&win).and_then(|s| s.watching.take())
        {
            self.editors.close(win, &w);
        }
    }

    fn draft_key(&self, win: u32) -> String {
        format!("w{}-{}", self.pid, win)
    }

    /// Runs `f` on window `win`'s session, which must exist.
    fn with<T>(
        &self,
        win: u32,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut inner = lock(&self.inner)?;
        inner.tick += 1;
        let tick = inner.tick;
        let s = inner
            .sessions
            .get_mut(&win)
            .ok_or_else(|| "Open or start a workbook first.".to_owned())?;
        s.used = tick;
        f(s)
    }

    /// [`SheetsModule::with`], for a change made to the workbook `book` names
    /// (`info`'s): refused once the window holds another one.
    fn with_book<T>(
        &self,
        win: u32,
        book: u32,
        f: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with(win, |s| {
            if s.id != book {
                return Err(ANOTHER_BOOK.to_owned());
            }
            f(s)
        })
    }

    /// Puts `session` in window `win`, replacing what it held. When the table
    /// is full the least recently used session *without* unsaved changes is
    /// dropped; one with unsaved changes is never dropped.
    fn install(&self, win: u32, mut session: Session) -> Result<(), String> {
        let mut inner = lock(&self.inner)?;
        if inner.gone.contains(&win) {
            // Opened for a window that has closed meanwhile.
            if let Some(w) = &session.watching {
                self.editors.close(win, w);
            }
            return Err(CLOSED.to_owned());
        }
        inner.tick += 1;
        session.used = inner.tick;
        if !inner.sessions.contains_key(&win) && inner.sessions.len() >= MAX_SESSIONS {
            let oldest = inner
                .sessions
                .iter()
                .filter(|(_, s)| !s.dirty)
                .min_by_key(|(_, s)| s.used)
                .map(|(k, _)| *k);
            match oldest {
                Some(k) => {
                    if let Some(w) = inner.sessions.remove(&k).and_then(|o| o.watching) {
                        self.editors.close(k, &w);
                    }
                }
                None => return Err(TOO_MANY_OPEN.to_owned()),
            }
        }
        inner.sessions.insert(win, session);
        drop(inner);
        // What was kept for the last workbook isn't this one's. An autosave of
        // that one is either done by now or refused.
        let _drafting = lock(&self.drafting)?;
        let _ = self.drafts.clear(&self.draft_key(win));
        Ok(())
    }

    // ------------------------------------------------------ open and new

    /// A new, blank, unsaved workbook.
    pub fn new_book(&self, win: u32) -> Result<Value, String> {
        let s = Session::from_workbook(&blank_workbook(), "Untitled");
        let info = s.info("Untitled", false);
        self.release(win);
        self.install(win, s)?;
        Ok(info)
    }

    /// A new, unsaved workbook that starts as a copy of a template from the
    /// package (`path` is the package's own file, never a page's). It has no
    /// file behind it, so Save asks where to keep it.
    pub fn new_from_template(&self, win: u32, path: &Path, title: &str) -> Result<Value, String> {
        let c = crate::docs::read_template(path, Kind::Sheet)?;
        let Body::Sheet(wb) = c.body else {
            return Err("That template isn't a workbook.".to_owned());
        };
        let s = Session::from_workbook(&wb, title);
        let info = s.info(title, false);
        self.release(win);
        self.install(win, s)?;
        Ok(info)
    }

    /// Opens a file the person chose. `path` came from a token the host
    /// resolved; it is checked against `roots` again here. An Excel or other
    /// Office file is not imported: the reply says so (`handoff`).
    pub fn open(&self, win: u32, path: &Path, roots: &Roots) -> Result<Value, String> {
        let path = existing_file(roots, path)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if EXCEL_EXTENSIONS.contains(&ext.as_str()) {
            return self.open_excel(win, &path);
        }
        if OFFICE_EXTENSIONS.contains(&ext.as_str()) {
            return Ok(
                json!({ "handoff": "onlyoffice", "message": HANDOFF, "name": file_name(&path) }),
            );
        }
        match ext.as_str() {
            EXTENSION => {}
            "pikkodoc" | "docx" | "docm" | "dotx" => {
                return Err("That's a document. Open it in Docs.".to_owned());
            }
            "pikkoslides" => return Err("That's a slide deck. Open it in Slides.".to_owned()),
            _ => return Err("Sheets can't open that kind of file.".to_owned()),
        }
        let len = std::fs::metadata(&path)
            .map_err(|_| "That file isn't available any more.".to_owned())?
            .len();
        if len > (MAX_UNPACKED_BYTES as u64) + 1024 * 1024 {
            return Err("That workbook is too big to open.".to_owned());
        }
        let before = watch::mtime_before_read(&path);
        let bytes = std::fs::read(&path).map_err(|_| "I couldn't read that file.".to_owned())?;
        let c = load(&bytes).map_err(|e| e.to_string())?;
        validate(&c).map_err(|e| e.to_string())?;
        let Body::Sheet(wb) = c.body else {
            return Err("That file isn't a workbook.".to_owned());
        };
        let mut s = Session::from_workbook(&wb, &wb.title);
        self.release(win);
        s.watching = self.editors.opened(win, &path, before, &bytes);
        s.target = Some(path);
        let info = s.info(&s.display_name(), true);
        self.install(win, s)?;
        Ok(info)
    }

    /// Opens an Excel file: read into a Plutos workbook for the page, with the file itself kept
    /// untouched behind it. Formulas stay formulas. A macro file or a template opens to read only.
    fn open_excel(&self, win: u32, path: &Path) -> Result<Value, String> {
        let len = std::fs::metadata(path)
            .map_err(|_| "That file isn't available any more.".to_owned())?
            .len();
        if len > crate::docs::MAX_OFFICE_FILE_BYTES {
            return Err("That Excel file is too big to open here.".to_owned());
        }
        let before = watch::mtime_before_read(path);
        let bytes = std::fs::read(path).map_err(|_| "I couldn't read that file.".to_owned())?;
        let mut file = XlsxFile::open(&bytes).map_err(|e| e.to_string())?;
        let wb = file.view().map_err(|e| e.to_string())?;
        let mut notes: Vec<String> = Vec::new();
        if let Some(r) = file.read_only() {
            notes.push(r.words().to_owned());
        }
        // Formulas Plutos cannot calculate stay in the file; they show as errors here.
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        let unsupported = wb
            .sheets
            .iter()
            .flat_map(|s| s.cells.iter())
            .filter(|c| validate_cell_input(&c.input, &names).is_err())
            .count();
        if unsupported > 0 {
            notes.push(format!(
                "{unsupported} formulas use things Plutos can't calculate yet. They stay in the file as they are."
            ));
        }
        if let Ok(info) = file.info() {
            let mut extra: Vec<String> = Vec::new();
            if !info.merges.is_empty() {
                extra.push("merged cells".to_owned());
            }
            extra.extend(info.kept_untouched.iter().cloned());
            if !extra.is_empty() {
                notes.push(format!(
                    "This file also has {}. They stay in the file as they are.",
                    extra.join(", ")
                ));
            }
        }
        let read_only = file.read_only().is_some();
        let mut s = Session::from_workbook(&wb, &wb.title);
        self.release(win);
        s.watching = self.editors.opened(win, path, before, &bytes);
        s.target = Some(path.to_path_buf());
        s.origin = Some(Origin { file, baseline: wb });
        let mut info = s.info(&s.display_name(), true);
        info["format"] = json!("xlsx");
        info["read_only"] = json!(read_only);
        if !notes.is_empty() {
            info["notice"] = json!(notes.join(" "));
        }
        self.install(win, s)?;
        Ok(info)
    }

    /// The workbook this window already holds (the page started again after
    /// being hidden), or `{ open: false }`.
    pub fn current(&self, win: u32) -> Result<Value, String> {
        let inner = lock(&self.inner)?;
        Ok(match inner.sessions.get(&win) {
            Some(s) => s.info(&s.display_name(), s.target.is_some() && !s.dirty),
            None => json!({ "open": false }),
        })
    }

    /// The file the workbook `book` names is in, when it has one and that is
    /// still there.
    pub fn file_of(&self, win: u32, book: u32, roots: &Roots) -> Option<PathBuf> {
        let file = self.with_book(win, book, |s| Ok(s.target.clone())).ok()??;
        existing_file(roots, &file).ok()
    }

    // ------------------------------------------------------------- editing

    /// Sets one cell of the workbook `book` names. The reply is `{ cells: [...], was: [...] }`
    /// (the cell first, then every cell whose value changed because of it; `was` is the cell
    /// as it was, an edit for [`apply`](Self::apply) that puts it back), `{ unsupported, message }`
    /// for a function Sheets doesn't know, or an error in plain words. A
    /// refused input changes nothing.
    pub fn set_cell(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        row: u32,
        col: u32,
        input: &str,
    ) -> Result<Value, String> {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return Err(NO_SUCH_CELL.to_owned());
        }
        let kept = self.kept_input(input);
        let input = kept.as_deref().unwrap_or(input);
        self.with_book(win, book, |s| {
            s.sheet(sheet)?;
            let was = s.was_json(sheet, row, col);
            match s.engine.set(sheet as usize, row, col, input) {
                Ok(changed) => {
                    s.store_with_format(sheet, row, col, input, None);
                    s.changed();
                    Ok(json!({ "cells": s.changed_json(&changed), "was": [was] }))
                }
                Err(e) => match calc_words(e) {
                    Value::String(words) => Err(words),
                    other => Ok(other),
                },
            }
        })
    }

    /// How a cell's number is shown.
    pub fn set_format(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        row: u32,
        col: u32,
        fmt: SheetFormat,
    ) -> Result<Value, String> {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return Err(NO_SUCH_CELL.to_owned());
        }
        self.with_book(win, book, |s| {
            let data = s
                .sheets
                .get_mut(sheet as usize)
                .ok_or_else(|| NO_SUCH_SHEET.to_owned())?;
            let cell = data.cells.entry((row, col)).or_insert(Cell {
                input: String::new(),
                fmt: NumFmt::General,
                bold: false,
            });
            cell.fmt = fmt_of(fmt);
            if cell.is_default() {
                data.cells.remove(&(row, col));
            }
            s.changed();
            Ok(json!({ "cells": [s.cell_json(sheet, row, col)] }))
        })
    }

    /// The cells of one window that hold something (at most 60 by 30 cells
    /// are looked at), as the page draws them.
    pub fn window(
        &self,
        win: u32,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    ) -> Result<Value, String> {
        let rows = rows.min(MAX_WINDOW_ROWS);
        let cols = cols.min(MAX_WINDOW_COLS);
        self.with(win, |s| {
            let data = s.sheet(sheet)?;
            let mut cells = Vec::new();
            // A start past the grid is an empty window; an inverted range
            // would panic while the session lock is held.
            let (row0, col0) = (row0.min(MAX_ROWS), col0.min(MAX_COLS));
            for row in row0..row0.saturating_add(rows).min(MAX_ROWS) {
                let end = col0.saturating_add(cols).min(MAX_COLS);
                for (&(r, c), _) in data.cells.range((row, col0)..(row, end)) {
                    cells.push(s.cell_json(sheet, r, c));
                }
            }
            Ok(json!({ "sheet": sheet, "row0": row0, "col0": col0, "cells": cells }))
        })
    }

    /// Applies a checked list of edits as one step: all of them or none.
    /// `old` values are put back when one of them is refused. They are for the
    /// workbook `book` names (`info`'s), and never land in another one. An edit with a `fmt`
    /// gives the cell that format; one without keeps the cell's own, and a date put into a
    /// cell with none shows as a date, as when it is typed. The reply is
    /// `{ cells: [...], was: [...] }`: `was` is what the cells held before, one edit for each
    /// of `edits` (in the same order), which put back undo this step.
    pub fn apply(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        edits: &[SheetEdit],
    ) -> Result<Value, String> {
        if edits.len() > MAX_EDITS {
            return Err("That is too many changes at once.".to_owned());
        }
        let inputs: Vec<String> = edits
            .iter()
            .map(|e| self.kept_input(&e.input).unwrap_or_else(|| e.input.clone()))
            .collect();
        self.with_book(win, book, |s| {
            s.sheet(sheet)?;
            let names: Vec<String> = s.sheets.iter().map(|d| d.name.clone()).collect();
            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            for (e, input) in edits.iter().zip(&inputs) {
                if e.row >= MAX_ROWS || e.col >= MAX_COLS {
                    return Err(NO_SUCH_CELL.to_owned());
                }
                validate_cell_input(input, &name_refs).map_err(|e| e.to_string())?;
            }
            // Before any of them: a cell edited twice is put back as it was before both.
            let was: Vec<Value> = edits
                .iter()
                .map(|e| s.was_json(sheet, e.row, e.col))
                .collect();
            let mut undo: Vec<(u32, u32, String, NumFmt)> = Vec::new();
            let mut touched: Vec<Changed> = Vec::new();
            for (e, input) in edits.iter().zip(&inputs) {
                let old = s.input_at(sheet, e.row, e.col);
                let old_fmt = s.fmt_at(sheet, e.row, e.col);
                match s.engine.set(sheet as usize, e.row, e.col, input) {
                    Ok(changed) => {
                        s.store_with_format(sheet, e.row, e.col, input, e.fmt.map(fmt_of));
                        undo.push((e.row, e.col, old, old_fmt));
                        touched.extend(changed);
                    }
                    Err(err) => {
                        for (row, col, old, fmt) in undo.into_iter().rev() {
                            if s.engine.set(sheet as usize, row, col, &old).is_ok() {
                                s.store_with_format(sheet, row, col, &old, Some(fmt));
                            }
                        }
                        return Err(match calc_words(err) {
                            Value::String(w) => w,
                            Value::Object(o) => o
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or(GENERIC)
                                .to_owned(),
                            _ => GENERIC.to_owned(),
                        });
                    }
                }
            }
            s.changed();
            Ok(json!({ "cells": s.changed_json(&touched), "was": was }))
        })
    }

    // ------------------------------------------------------------- charts

    /// The charts of one sheet with their numbers worked out.
    pub fn charts(&self, win: u32, sheet: u32) -> Result<Value, String> {
        self.with(win, |s| {
            let data = s.sheet(sheet)?;
            let names = s.names();
            let read = |range: &str| -> Option<Vec<Value>> {
                let a = parse_area(range, &names, sheet as usize)?;
                let count = (a.r1 - a.r0 + 1) as u64 * (a.c1 - a.c0 + 1) as u64;
                if count > MAX_CHART_CELLS {
                    return None;
                }
                let mut out = Vec::new();
                for r in a.r0..=a.r1 {
                    for c in a.c0..=a.c1 {
                        out.push(match s.engine.value(a.sheet, r, c) {
                            CalcValue::Number(n) if n.is_finite() => json!(n),
                            CalcValue::Number(_) | CalcValue::Empty => Value::Null,
                            CalcValue::Text(t) => json!(t),
                            CalcValue::Bool(b) => json!(b),
                            CalcValue::Error(e) => json!(e),
                        });
                    }
                }
                Some(out)
            };
            let charts: Vec<Value> = data
                .charts
                .iter()
                .map(|(id, ch)| {
                    let series: Vec<Value> = ch
                        .series
                        .iter()
                        .map(|se| {
                            let values: Vec<Value> = read(&se.values)
                                .unwrap_or_default()
                                .into_iter()
                                .map(|v| if v.is_number() { v } else { Value::Null })
                                .collect();
                            let labels = se
                                .labels
                                .as_deref()
                                .and_then(read)
                                .map(|l| {
                                    l.into_iter()
                                        .map(|v| match v {
                                            Value::String(t) => t,
                                            Value::Null => String::new(),
                                            other => other.to_string(),
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            json!({ "name": se.name, "range": se.values, "values": values, "labels": labels })
                        })
                        .collect();
                    let at = ch.spot();
                    json!({
                        "id": id,
                        "kind": kind_word(ch.kind),
                        "title": ch.title,
                        "anchor": [at.row, at.col],
                        "size": [at.rows, at.cols],
                        "series": series,
                    })
                })
                .collect();
            Ok(json!({ "charts": charts }))
        })
    }

    /// Adds a chart made from A1 ranges the person typed, to the workbook
    /// `book` names. The new chart is checked with the format's own validator.
    #[allow(clippy::too_many_arguments)]
    pub fn chart_add(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        kind: SheetChartKind,
        title: &str,
        values: &str,
        labels: Option<&str>,
    ) -> Result<Value, String> {
        let bad = "That isn't a cell range. Try something like B2:B10.".to_owned();
        let title: String = title
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        self.with_book(win, book, |s| {
            let data = s.sheet(sheet)?;
            let names = s.names();
            for r in std::iter::once(values).chain(labels) {
                if parse_area(r.trim(), &names, sheet as usize).is_none() {
                    return Err(bad.clone());
                }
            }
            let cells: Vec<CellEntry> = data
                .cells
                .iter()
                .map(|((row, col), c)| CellEntry {
                    row: *row,
                    col: *col,
                    input: c.input.clone(),
                    fmt: c.fmt,
                    bold: c.bold,
                })
                .collect();
            let taken: Vec<ChartSpot> = data.charts.iter().map(|(_, c)| c.spot()).collect();
            let at = free_chart_spot(&cells, &taken);
            let chart = Chart {
                kind: kind_of(kind),
                title: if title.trim().is_empty() {
                    "Chart".to_owned()
                } else {
                    title.clone()
                },
                series: vec![Series {
                    name: if title.trim().is_empty() {
                        "Series 1".to_owned()
                    } else {
                        title.clone()
                    },
                    values: values.trim().to_owned(),
                    labels: labels
                        .map(|l| l.trim().to_owned())
                        .filter(|l| !l.is_empty()),
                }],
                anchor: (at.row, at.col),
                size: Some((at.rows, at.cols)),
            };
            // The format's own check, on a small workbook with the same sheet names.
            let probe = Workbook {
                format_version: FORMAT_VERSION,
                title: String::new(),
                sheets: s
                    .sheets
                    .iter()
                    .map(|d| Sheet {
                        name: d.name.clone(),
                        col_widths: Vec::new(),
                        cells: Vec::new(),
                        charts: if d.name == data.name {
                            let mut c: Vec<Chart> =
                                d.charts.iter().map(|(_, c)| c.clone()).collect();
                            c.push(chart.clone());
                            c
                        } else {
                            Vec::new()
                        },
                    })
                    .collect(),
            };
            validate(&Container {
                kind: Kind::Sheet,
                body: Body::Sheet(probe),
                assets: BTreeMap::new(),
            })
            .map_err(|e| e.to_string())?;
            let id = s.next_chart;
            s.next_chart += 1;
            s.sheets[sheet as usize].charts.push((id, chart));
            s.changed();
            Ok(id)
        })
        .and_then(|id| {
            let mut r = self.charts(win, sheet)?;
            r["added"] = json!(id);
            Ok(r)
        })
    }

    /// Moves or resizes a chart: it covers the cells `spot` names, or the nearest it may.
    pub fn chart_place(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        chart: u32,
        spot: ChartSpot,
    ) -> Result<Value, String> {
        self.with_book(win, book, |s| {
            s.sheet(sheet)?;
            let ch = s.sheets[sheet as usize]
                .charts
                .iter_mut()
                .find(|(id, _)| *id == chart)
                .map(|(_, c)| c)
                .ok_or_else(|| NO_SUCH_CHART.to_owned())?;
            let at = spot.fitted();
            ch.anchor = (at.row, at.col);
            ch.size = Some((at.rows, at.cols));
            s.changed();
            Ok(Value::Null)
        })
    }

    /// Takes a chart off its sheet. It is kept, for [`Self::chart_restore`], while the workbook
    /// is open.
    pub fn chart_remove(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        chart: u32,
    ) -> Result<Value, String> {
        self.with_book(win, book, |s| {
            s.sheet(sheet)?;
            let charts = &mut s.sheets[sheet as usize].charts;
            let at = charts
                .iter()
                .position(|(id, _)| *id == chart)
                .ok_or_else(|| NO_SUCH_CHART.to_owned())?;
            let (id, chart) = charts.remove(at);
            if s.removed.len() >= MAX_REMOVED {
                s.removed.remove(0);
            }
            s.removed.push(Removed {
                sheet,
                at,
                id,
                chart,
            });
            s.changed();
            Ok(Value::Null)
        })
    }

    /// Puts back a chart that was taken off, as it was: in its place among the others too.
    pub fn chart_restore(
        &self,
        win: u32,
        book: u32,
        sheet: u32,
        chart: u32,
    ) -> Result<Value, String> {
        self.with_book(win, book, |s| {
            if s.sheet(sheet)?.charts.len() >= MAX_CHARTS {
                return Err("This sheet has as many charts as it can hold.".to_owned());
            }
            let i = s
                .removed
                .iter()
                .position(|r| r.id == chart && r.sheet == sheet)
                .ok_or_else(|| NO_SUCH_CHART.to_owned())?;
            let r = s.removed.remove(i);
            let charts = &mut s.sheets[sheet as usize].charts;
            charts.insert(r.at.min(charts.len()), (r.id, r.chart));
            s.changed();
            Ok(Value::Null)
        })
    }

    // ------------------------------------------------- the file changing outside

    /// Run on every window focus and every two seconds while the window shows. The reply's
    /// `state` is `off` (agent mode is off or nothing is watched), `same`, `reloaded` (the
    /// workbook as the file now is, in the shape of an open), `ask` (unsaved edits: the page asks
    /// which to keep) or `gone`.
    pub fn look(&self, win: u32, roots: &Roots) -> Result<Value, String> {
        let (outside, path) = self.with(win, |s| {
            let unsaved = s.dirty;
            let Some(w) = s.watching.as_mut() else {
                return Ok((Outside::Unchanged, None));
            };
            Ok((
                self.editors.look(win, w, unsaved),
                Some(w.file().to_path_buf()),
            ))
        })?;
        match (outside, path) {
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

    /// The person chose to keep their edits of the workbook `book` names over
    /// its file's change.
    pub fn keep_mine(&self, win: u32, book: u32) -> Result<Value, String> {
        self.with_book(win, book, |s| {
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

    // ---------------------------------------------------------------- save

    /// Refuses, before a dialog is shown for it, a workbook that isn't open any more.
    pub fn still_open(&self, win: u32, book: u32) -> Result<(), String> {
        self.with_book(win, book, |_| Ok(()))
    }

    /// Keeps a place chosen by the Save As dialog for the next save of the
    /// workbook `book` names. `path` came from a save token the host resolved.
    pub fn choose_target(&self, win: u32, book: u32, path: PathBuf) -> Result<Value, String> {
        let name = file_name(&path);
        self.with_book(win, book, |s| {
            s.pending = Some(path);
            Ok(json!({ "name": name }))
        })
    }

    /// Whether a save would need Save As first.
    pub fn needs_target(&self, win: u32) -> Result<bool, String> {
        self.with(win, |s| Ok(s.pending.is_none() && s.target.is_none()))
    }

    /// Writes the workbook `book` names: validated, a temporary file beside, renamed over. A workbook opened
    /// from an Excel file goes back into that file, changing only what was changed; Save As in
    /// Plutos format writes a Plutos workbook and the Excel file is left as it was. The reply's
    /// `dirty` says whether a change landed while it ran: that change isn't in the file.
    pub fn save(&self, win: u32, book: u32, roots: &Roots) -> Result<Value, String> {
        self.save_then(win, book, roots, || {})
    }

    /// [`SheetsModule::save`], with `written` run once the file is on disk and
    /// before the window's workbook hears of it (tests put an edit there).
    fn save_then(
        &self,
        win: u32,
        book: u32,
        roots: &Roots,
        written: impl FnOnce(),
    ) -> Result<Value, String> {
        let mut edits = 0;
        let (target, bytes, excel) = self.with_book(win, book, |s| {
            edits = s.edits;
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
            if s.origin.is_some() && EXCEL_EXTENSIONS.contains(&target_ext.as_str()) {
                let now = s.workbook();
                let origin = s.origin.as_mut().ok_or_else(|| GENERIC.to_owned())?;
                if let Some(r) = origin.file.read_only() {
                    return Err(r.words().to_owned());
                }
                origin
                    .file
                    .apply_view(&origin.baseline, &now, today_days())
                    .map_err(|e| e.to_string())?;
                let bytes = origin.file.save().map_err(|e| e.to_string())?;
                origin.baseline = origin.file.view().map_err(|e| e.to_string())?;
                return Ok((target, bytes, true));
            }
            let c = s.container();
            validate(&c).map_err(|e| e.to_string())?;
            let bytes = save(&c).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_BODY_BYTES * 4 {
                return Err(TOO_BIG_TO_SAVE.to_owned());
            }
            Ok((target, bytes, false))
        })?;
        // Checked again just before writing: inside the roots, a plain name,
        // the workbook's own extension, and not a link or a folder.
        let ext = if excel {
            target
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("xlsx")
                .to_ascii_lowercase()
        } else {
            EXTENSION.to_owned()
        };
        let target = save_target(roots, &target, &ext)?;
        write_atomic(&target, &bytes).map_err(|e| save_words(&e))?;
        written();
        let name = file_name(&target);
        let _drafting = lock(&self.drafting)?;
        let dirty = self.with(win, |s| {
            // Another workbook was opened meanwhile: neither this file nor the
            // window's draft is this one's.
            if s.id != book {
                return Ok(None);
            }
            if let Some(old) = s.watching.take() {
                self.editors.close(win, &old);
            }
            s.watching = self.editors.saved(win, &target, &bytes);
            s.target = Some(target);
            s.pending = None;
            // A change that landed since the bytes were taken isn't in the file.
            s.dirty = s.edits != edits;
            if !excel {
                // Saved in Plutos format: from here the workbook is a Plutos workbook.
                s.origin = None;
            }
            Ok(Some(s.dirty))
        })?;
        // The draft may be all that has a change made meanwhile.
        if dirty == Some(false) {
            let _ = self.drafts.clear(&self.draft_key(win));
        }
        Ok(json!({ "name": name, "saved": true, "dirty": dirty == Some(true) }))
    }

    // -------------------------------------------------------------- drafts

    /// Keeps the unsaved workbook `book` names in this window's draft slot. A
    /// workbook over the journal's cap is not kept, and says so (never cut).
    pub fn autosave(&self, win: u32, book: u32) -> Result<Value, String> {
        self.autosave_then(win, book, || {})
    }

    /// [`SheetsModule::autosave`], with `taken` run once the workbook's text is
    /// in hand and before it is kept (tests close the tab there).
    fn autosave_then(&self, win: u32, book: u32, taken: impl FnOnce()) -> Result<Value, String> {
        let _drafting = lock(&self.drafting)?;
        let text = self.with_book(win, book, |s| {
            if !s.dirty {
                return Ok(None);
            }
            serde_json::to_string(&s.workbook())
                .map(Some)
                .map_err(|_| GENERIC.to_owned())
        })?;
        let Some(text) = text else {
            return Ok(Value::Null);
        };
        if text.len() > MAX_DRAFT_BYTES {
            return Err(AUTOSAVE_OFF.to_owned());
        }
        taken();
        self.drafts
            .write(&self.draft_key(win), &text, now_unix())
            .map_err(|_| "I couldn't keep your changes just now.".to_owned())?;
        Ok(Value::Null)
    }

    fn newest_orphan(&self) -> Option<pikko_apps_core::drafts::Draft> {
        scan_orphans(&self.state_dir, &pid_alive)
            .into_iter()
            .filter(|d| d.app == "sheets")
            .max_by_key(|d| d.saved_at)
    }

    /// Whether a workbook was kept from an earlier run whose owner is gone.
    pub fn recover_find(&self, win: u32) -> Value {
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

    /// Opens the kept workbook as a new, unsaved one. The draft goes only once
    /// it is open.
    pub fn recover_take(&self, win: u32) -> Result<Value, String> {
        let unreadable =
            || "The kept workbook couldn't be read, so I left it where it is.".to_owned();
        let Some(draft) = self.newest_orphan() else {
            return Err("There's no kept workbook to open.".to_owned());
        };
        let wb: Workbook = serde_json::from_str(&draft.text).map_err(|_| unreadable())?;
        // The size and shape rules still apply. A formula Plutos cannot calculate, and a sheet
        // name with a character the Plutos format does not allow, came from an Excel file and are
        // kept: the kept copy is checked with those two things set aside.
        let mut probe = wb.clone();
        let names: Vec<String> = wb.sheets.iter().map(|s| s.name.clone()).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        // Formulas that name a sheet can't be checked once the sheets are renamed.
        let renamed = |n: &str| n.chars().any(|c| "[]:*?/\\'!".contains(c));
        let any_renamed = names.iter().any(|n| renamed(n));
        for sheet in &mut probe.sheets {
            for cell in &mut sheet.cells {
                if validate_cell_input(&cell.input, &name_refs).is_err()
                    || (any_renamed && cell.input.starts_with('='))
                {
                    cell.input.clear();
                }
            }
        }
        if any_renamed {
            for (i, sheet) in probe.sheets.iter_mut().enumerate() {
                sheet.name = format!("Sheet{}", i + 1);
            }
        }
        validate(&Container {
            kind: Kind::Sheet,
            body: Body::Sheet(probe),
            assets: BTreeMap::new(),
        })
        .map_err(|_| unreadable())?;
        let mut s = Session::from_workbook(&wb, "Recovered workbook");
        s.dirty = true;
        let info = s.info("Recovered workbook", false);
        self.release(win);
        self.install(win, s)?;
        let _ = self.drafts.clear(&draft.doc);
        Ok(info)
    }

    /// Throws away the kept workbook window `win` was offered (the person said
    /// so). Any other kept workbook stays, and is offered next.
    pub fn recover_drop(&self, win: u32) -> Value {
        let offered = lock(&self.inner)
            .ok()
            .and_then(|mut inner| inner.offered.remove(&win));
        drop_offered(&self.state_dir, "sheets", &self.drafts, offered);
        Value::Null
    }

    // ------------------------------------------------------- OnlyOffice

    /// Heavy editing in OnlyOffice, on a copy of the saved workbook. The page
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
                let (target, dirty) = self.with(win, |s| Ok((s.target.clone(), s.dirty)))?;
                let target = target.ok_or_else(|| SAVE_FIRST.to_owned())?;
                if dirty {
                    return Err(
                        "Save the workbook first, so the copy has everything you changed."
                            .to_owned(),
                    );
                }
                let input = existing_file(roots, &target).map_err(|_| SAVE_FIRST.to_owned())?;
                self.handoff.open(&input, "xlsx").await
            }
        }
    }

    // -------------------------------------------------------------- export

    /// Writes an Excel or PDF copy beside the saved workbook `book` names. Never over
    /// another file: a taken name gets a number. No assistant is involved.
    pub async fn export(
        &self,
        win: u32,
        book: u32,
        format: SheetExportFormat,
        roots: &Roots,
    ) -> Result<Value, String> {
        let (target, dirty, charts) = self.with_book(win, book, |s| {
            let charts = s.sheets.iter().any(|d| !d.charts.is_empty());
            Ok((s.target.clone(), s.dirty, charts))
        })?;
        let target = target.ok_or_else(|| SAVE_FIRST.to_owned())?;
        if dirty {
            return Err(
                "Save the workbook first, so the copy has everything you changed.".to_owned(),
            );
        }
        let input = existing_file(roots, &target).map_err(|_| SAVE_FIRST.to_owned())?;
        let (word, ext) = match format {
            SheetExportFormat::Xlsx => ("xlsx", "xlsx"),
            SheetExportFormat::Pdf => ("pdf", "pdf"),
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
                "There are too many copies of this workbook in that folder already.".to_owned(),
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
            return Err("I couldn't make that copy. Your workbook wasn't changed.".to_owned());
        }
        // The PDF has the cells only: the page says so when there are charts.
        let left_out = charts && word == "pdf";
        Ok(json!({ "name": name, "format": word, "charts_left_out": left_out }))
    }

    // --------------------------------------------------------------- the ask

    /// The range as `row,col: input` lines (0-based), at most
    /// [`MAX_SELECTION_BYTES`]: whole lines only, and whether any were left out.
    fn render_range(
        s: &Session,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    ) -> Result<(String, bool), String> {
        let data = s.sheet(sheet)?;
        if rows == 0 || cols == 0 || row0 >= MAX_ROWS || col0 >= MAX_COLS {
            return Err("Select some cells first.".to_owned());
        }
        let row_end = row0.saturating_add(rows).min(MAX_ROWS);
        let col_end = col0.saturating_add(cols).min(MAX_COLS);
        let mut text = String::new();
        let mut truncated = false;
        'rows: for (&(r, c), cell) in data.cells.range((row0, 0)..(row_end, 0)) {
            if c < col0 || c >= col_end || cell.input.is_empty() {
                continue;
            }
            let line = format!("{r},{c}: {}\n", one_line(&cell.input));
            if text.len() + line.len() > MAX_SELECTION_BYTES {
                truncated = true;
                break 'rows;
            }
            text.push_str(&line);
        }
        if text.is_empty() {
            return Err("Select some cells with something in them first.".to_owned());
        }
        Ok((text, truncated))
    }

    /// Asks agentd to change cells as `instruction` says (`docs.rewrite`,
    /// kind `sheet`). Only the chosen cells and the typed words are sent. The
    /// reply is `{ edits: [{ row, col, input, before }], dropped, where }`, or
    /// `{ refused }` with agentd's plain words (no model, offline).
    ///
    /// Every edit that comes back is checked here again with
    /// `validate_cell_input`; one that fails (or points outside the sheet) is
    /// dropped and counted, and more than 500 refuses the lot.
    #[allow(clippy::too_many_arguments)]
    pub async fn ask(
        &self,
        agent: &AgentClient,
        win: u32,
        instruction: &str,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    ) -> Result<Value, String> {
        let (selection, truncated) = self.with(win, |s| {
            Self::render_range(s, sheet, row0, rows, col0, cols)
        })?;
        let args = docs_rewrite_args(DocKind::Sheet, &selection, instruction)?;
        let reply = Invoker::docs(agent.clone())
            .call("docs.rewrite", args)
            .await
            .map_err(|e| e.words().to_owned())?;
        match reply {
            InvokeReply::Done { result, place } => {
                let place = where_of(result.as_ref(), place);
                let list = result
                    .as_ref()
                    .and_then(|r| r.get("edits"))
                    .and_then(Value::as_array)
                    .ok_or_else(|| "The assistant didn't give any changes back.".to_owned())?;
                if list.len() > MAX_EDITS {
                    return Ok(json!({
                        "refused": "The assistant suggested too many changes at once, so I dropped them all. Try a smaller range."
                    }));
                }
                self.with(win, |s| {
                    s.sheet(sheet)?;
                    let names: Vec<String> = s.sheets.iter().map(|d| d.name.clone()).collect();
                    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
                    let mut edits = Vec::new();
                    let mut dropped = 0u32;
                    for e in list {
                        let row = e.get("row").and_then(Value::as_u64);
                        let col = e.get("col").and_then(Value::as_u64);
                        let input = e.get("input").and_then(Value::as_str);
                        let (Some(row), Some(col), Some(input)) = (row, col, input) else {
                            dropped += 1;
                            continue;
                        };
                        let input = text_of(input, MAX_INPUT_CHARS);
                        let input = input.replace(['\n', '\t'], " ");
                        if row >= MAX_ROWS as u64
                            || col >= MAX_COLS as u64
                            || validate_cell_input(&input, &name_refs).is_err()
                        {
                            dropped += 1;
                            continue;
                        }
                        let (row, col) = (row as u32, col as u32);
                        edits.push(json!({
                            "row": row,
                            "col": col,
                            "input": input,
                            "before": s.input_at(sheet, row, col),
                        }));
                    }
                    if edits.is_empty() {
                        return Ok(json!({
                            "refused": "The assistant's suggestion couldn't be used, so nothing was changed."
                        }));
                    }
                    Ok(json!({
                        "edits": edits,
                        "dropped": dropped,
                        "truncated": truncated,
                        "where": place,
                    }))
                })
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
}

/// The locale Sheets reads typed dates by: the region chosen in Settings (`region`; empty
/// or `None` when there is none), else the first of `LC_ALL`, `LC_TIME` and `LANG` that `env`
/// has, else nothing (read month first).
pub fn region_locale(region: Option<&str>, env: impl Fn(&str) -> Option<String>) -> String {
    region
        .filter(|r| !r.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            ["LC_ALL", "LC_TIME", "LANG"]
                .iter()
                .find_map(|k| env(k).filter(|v| !v.is_empty()))
        })
        .unwrap_or_default()
}

/// Is `input` a date a person typed (2026-12-25, 12/25/2026) or `=TODAY()`, which the engine reads
/// as a day number (`value`)? Only then does the cell get the Date format.
fn typed_a_date(input: &str, value: &CalcValue) -> bool {
    if !matches!(value, CalcValue::Number(_)) {
        return false;
    }
    let t = input.trim();
    if t.eq_ignore_ascii_case("=TODAY()") {
        return true;
    }
    ['-', '/'].iter().any(|sep| {
        let parts: Vec<&str> = t.split(*sep).collect();
        parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
            && parts.iter().any(|p| p.len() == 4)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn today_is_the_day_on_the_computers_clock() {
        // 2026-12-25 20:30 UTC.
        let at = 1798230600_i64;
        let utc_day = (at / 86_400) as i32;
        // India, 5.5 hours ahead: it is already 02:00 the next day.
        assert_eq!(today_days_at(at, 5 * 3600 + 1800), utc_day + 1);
        // New York, 5 hours behind: still the same day at 15:30,
        assert_eq!(today_days_at(at, -5 * 3600), utc_day);
        // and at 02:00 UTC the next morning it is still the evening before.
        assert_eq!(today_days_at(at + 5 * 3600 + 1800, -5 * 3600), utc_day);
        assert_eq!(today_days_at(at, 0), utc_day);
    }

    /// A home with one saved workbook (A1 "1"), open in window 1.
    fn saved(dir: &Path) -> (Arc<SheetsModule>, Roots, PathBuf) {
        let home = std::fs::canonicalize(dir).unwrap();
        let roots = Roots {
            home: home.clone(),
            drives: vec![],
        };
        let m = SheetsModule::new_with_agent_mode(
            home.join("state/drafts"),
            std::process::id(),
            0,
            PathBuf::from("/nonexistent"),
            false,
        );
        let f = home.join("a.pikkosheet");
        let book = m.new_book(1).unwrap()["book"].as_u64().unwrap() as u32;
        m.set_cell(1, book, 0, 0, 0, "1").unwrap();
        m.choose_target(1, book, f.clone()).unwrap();
        m.save(1, book, &roots).unwrap();
        (m, roots, f)
    }

    /// What window 1's workbook is called now.
    fn shown(m: &SheetsModule) -> u32 {
        m.current(1).unwrap()["book"].as_u64().unwrap() as u32
    }

    /// What A1 and A2 hold in the file.
    fn in_file(roots: &Roots, f: &Path) -> Vec<String> {
        let m = SheetsModule::new_with_agent_mode(
            roots.home.join("other/drafts"),
            std::process::id(),
            0,
            PathBuf::from("/nonexistent"),
            false,
        );
        m.open(9, f, roots).unwrap();
        m.with(9, |s| Ok(vec![s.input_at(0, 0, 0), s.input_at(0, 1, 0)]))
            .unwrap()
    }

    #[test]
    fn an_edit_made_while_a_save_runs_is_still_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let (m, roots, f) = saved(dir.path());
        m.set_cell(1, shown(&m), 0, 0, 0, "2").unwrap();
        // Autosave keeps the edit too, before the save ends.
        let r = m
            .save_then(1, shown(&m), &roots, || {
                m.set_cell(1, shown(&m), 0, 1, 0, "late").unwrap();
                m.autosave(1, shown(&m)).unwrap();
            })
            .unwrap();
        assert_eq!(r["dirty"], true, "the page hears it too");
        assert_eq!(m.current(1).unwrap()["dirty"], true);
        assert_eq!(in_file(&roots, &f), ["2", ""]);
        // Its draft is kept: nothing else has the edit.
        let draft = m.drafts.read(&m.draft_key(1)).unwrap();
        assert!(draft.text.contains("late"));
        // Saved again, it is in the file and nothing is unsaved.
        assert_eq!(m.save(1, shown(&m), &roots).unwrap()["dirty"], false);
        assert_eq!(m.current(1).unwrap()["dirty"], false);
        assert_eq!(in_file(&roots, &f), ["2", "late"]);
    }

    #[test]
    fn a_workbook_opened_while_a_save_runs_keeps_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let (m, roots, f) = saved(dir.path());
        let other = roots.home.join("b.pikkosheet");
        std::fs::copy(&f, &other).unwrap();
        m.set_cell(1, shown(&m), 0, 0, 0, "2").unwrap();
        m.save_then(1, shown(&m), &roots, || {
            m.open(1, &other, &roots).unwrap();
            m.set_cell(1, shown(&m), 0, 0, 0, "other").unwrap();
            m.autosave(1, shown(&m)).unwrap();
        })
        .unwrap();
        assert_eq!(m.current(1).unwrap()["name"], "b");
        assert_eq!(m.current(1).unwrap()["dirty"], true);
        // The save that ended didn't take what is kept for this one.
        assert!(m.drafts.read(&m.draft_key(1)).is_some());
        m.save(1, shown(&m), &roots).unwrap();
        assert_eq!(in_file(&roots, &f), ["2", ""], "the first file is as saved");
        assert_eq!(in_file(&roots, &other), ["other", ""]);
    }

    #[test]
    fn edits_for_the_last_workbook_never_land_in_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let (m, roots, f) = saved(dir.path());
        let book = |r: Value| r["book"].as_u64().unwrap() as u32;
        let edit = |input: &str| SheetEdit {
            row: 0,
            col: 0,
            input: input.into(),
            fmt: None,
        };
        let first = book(m.current(1).unwrap());
        m.apply(1, first, 0, &[edit("2")]).unwrap();
        // The same file opened again is another workbook: what it held went.
        let again = book(m.open(1, &f, &roots).unwrap());
        assert_ne!(first, again);
        let e = m.apply(1, first, 0, &[edit("3")]).unwrap_err();
        assert_eq!(e, ANOTHER_BOOK);
        // Nor does what the student typed or formatted in it.
        assert_eq!(m.set_cell(1, first, 0, 0, 0, "3").unwrap_err(), e);
        let percent = SheetFormat::Percent;
        assert_eq!(m.set_format(1, first, 0, 0, 0, percent).unwrap_err(), e);
        // Nor is the next one saved, kept, copied or given a place as this one.
        let elsewhere = roots.home.join("elsewhere.pikkosheet");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let copy = m.export(1, first, SheetExportFormat::Pdf, &roots);
        let refused = [
            ("save", m.save(1, first, &roots)),
            ("save as", m.choose_target(1, first, elsewhere)),
            (
                "before save as",
                m.still_open(1, first).map(|()| Value::Null),
            ),
            ("autosave", m.autosave(1, first)),
            ("keep mine", m.keep_mine(1, first)),
            (
                "chart",
                m.chart_add(1, first, 0, SheetChartKind::Bar, "", "A1:A1", None),
            ),
            ("export", rt.block_on(copy)),
        ];
        for (what, r) in refused {
            assert_eq!(r.unwrap_err(), e, "{what}");
        }
        assert_eq!(m.current(1).unwrap()["dirty"], false);
        assert_eq!(m.with(1, |s| Ok(s.input_at(0, 0, 0))).unwrap(), "1");
        // The one it holds now takes them, under any later look at it.
        assert_eq!(book(m.current(1).unwrap()), again);
        m.apply(1, again, 0, &[edit("3")]).unwrap();
        m.set_cell(1, again, 0, 1, 0, "4").unwrap();
        m.set_format(1, again, 0, 0, 0, percent).unwrap();
        m.save(1, again, &roots).unwrap();
        assert_eq!(in_file(&roots, &f), ["3", "4"], "in its own file");
        // Another window's workbook has another name.
        assert_ne!(book(m.new_book(2).unwrap()), again);
    }

    /// Every tab closed with "Don't save" makes room for another.
    #[test]
    fn workbooks_closed_unsaved_dont_fill_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let (m, roots, f) = saved(dir.path());
        for win in 2..19 {
            let book = m.new_book(win).unwrap()["book"].as_u64().unwrap() as u32;
            m.set_cell(win, book, 0, 0, 0, "1").unwrap();
            m.autosave(win, book).unwrap();
            m.forget(win, false);
        }
        assert_eq!(m.open(19, &f, &roots).unwrap()["name"], "a");
        assert_eq!(kept(&m.state_dir), Vec::<String>::new());
        // The one that stayed open is as it was.
        assert_eq!(m.current(1).unwrap()["open"], true);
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
        let (_, roots, f) = saved(dir.path());
        let mut left = Vec::new();
        for late in ["autosave", "save", "open", "new", "recovered"] {
            // Agent mode, so each also has a watcher (its record of who has the file).
            let m = SheetsModule::new_with_agent_mode(
                home.join(late).join("drafts"),
                std::process::id(),
                0,
                PathBuf::from("/nonexistent"),
                true,
            );
            let book = m.open(1, &f, &roots).unwrap()["book"].as_u64().unwrap() as u32;
            m.set_cell(1, book, 0, 0, 0, "2").unwrap();
            m.autosave(1, book).unwrap();
            std::thread::scope(|s| {
                let (m, close) = (&m, || m.forget(1, false));
                let _ = match late {
                    "autosave" => m.autosave_then(1, book, || {
                        s.spawn(close);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }),
                    "save" => m.save_then(1, book, &roots, close),
                    _ => {
                        close();
                        match late {
                            "open" => m.open(1, &f, &roots),
                            "new" => m.new_book(1),
                            _ => {
                                let text = serde_json::to_string(&blank_workbook()).unwrap();
                                DraftStore::new(&m.state_dir, "sheets", u32::MAX - 1, 1)
                                    .write("w0-1", &text, 1)
                                    .unwrap();
                                let r = m.recover_take(1);
                                // Not shown to anyone: still there to be taken.
                                assert!(m.newest_orphan().is_some());
                                r
                            }
                        }
                    }
                };
            });
            if m.current(1).unwrap()["open"] != false {
                left.push(format!("{late}: the workbook"));
            }
            let files = kept(&home.join(late)).into_iter();
            // (The lost workbook of a run that is gone isn't this one's.)
            left.extend(files.filter(|f| f != "w0-1.json"));
        }
        assert_eq!(left, Vec::<String>::new());
    }

    /// A tab that closed before the student was asked: the text waits for a later run.
    #[test]
    fn a_draft_nobody_was_asked_about_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (m, _, _) = saved(dir.path());
        m.set_cell(1, shown(&m), 0, 0, 0, "2").unwrap();
        m.autosave(1, shown(&m)).unwrap();
        m.forget(1, true);
        assert_eq!(m.current(1).unwrap()["open"], false);
        assert!(m.drafts.read(&m.draft_key(1)).is_some());
    }

    /// Unsaved work the person left behind isn't offered to them later as if
    /// it had been lost, whatever took its place.
    #[test]
    fn what_was_kept_for_one_workbook_goes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let (m, roots, f) = saved(dir.path());
        // A workbook kept by a run that is gone.
        let text = serde_json::to_string(&blank_workbook()).unwrap();
        DraftStore::new(&m.state_dir, "sheets", u32::MAX - 1, 1)
            .write("w0-1", &text, 1)
            .unwrap();
        let mut left = Vec::new();
        for next in ["open", "new", "template", "recovered"] {
            m.open(1, &f, &roots).unwrap();
            m.set_cell(1, shown(&m), 0, 0, 0, "2").unwrap();
            m.autosave(1, shown(&m)).unwrap();
            assert!(m.drafts.read(&m.draft_key(1)).is_some());
            match next {
                "open" => m.open(1, &f, &roots),
                "new" => m.new_book(1),
                "template" => m.new_from_template(1, &f, "Budget"),
                _ => m.recover_take(1),
            }
            .unwrap();
            if m.drafts.read(&m.draft_key(1)).is_some() {
                left.push(next);
            }
        }
        assert_eq!(left, Vec::<&str>::new());
    }
}
