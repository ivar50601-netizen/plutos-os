//! The small picture of a recent file on Office's Home.
//!
//! A picture is shapes: how long the lines of a document are, which cells of a
//! sheet hold words or numbers, how high a chart's bars are, how a first slide
//! is laid out. No text of the file is in it, so none reaches the page, a log
//! or a cache.
//!
//! Nobody asked to open these files, so each look is small: only the text part
//! of the file is unpacked and only up to [`MAX_BODY`], and a workbook is
//! calculated for its chart only up to [`MAX_CALC_CELLS`]. The caller keeps the
//! time.

use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

use pikko_calc::{Engine, Value as CalcValue};
use pikko_doc::{
    Align, Block, Body, Deck, DocError, Document, Kind, MAX_UNPACKED_BYTES, Run, Sheet, Workbook,
    load_body,
};
use serde_json::{Value, json};

/// What the file's name says it is.
pub use pikko_doc::Kind as FileKind;

use crate::sheets::{kind_word, parse_area, today_days};

/// The most text of a file that is looked at.
pub const MAX_BODY: usize = 1024 * 1024;
/// The most cells of a workbook that is calculated, for its chart.
const MAX_CALC_CELLS: usize = 2000;

/// Lines of a document, more than its small page shows.
const LINES: usize = 14;
/// Characters of a line across the page, of a heading, and on a slide.
const LINE_CHARS: usize = 80;
const HEADING_CHARS: usize = 34;
const SLIDE_CHARS: usize = 50;
const SLIDE_TITLE_CHARS: usize = 30;
const SLIDE_LINES: usize = 5;
const GRID_ROWS: u32 = 8;
const GRID_COLS: u32 = 4;
const POINTS: usize = 8;

/// Why there is no picture. The page has the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// More than is worth reading for a small picture.
    Big,
    /// Moved, renamed or deleted since it was listed.
    Gone,
    /// Protected with a password.
    Locked,
    /// Damaged, not what its name says, or not allowed to be read.
    Broken,
}

impl Why {
    pub fn reply(self) -> Value {
        let why = match self {
            Why::Big => "big",
            Why::Gone => "gone",
            Why::Locked => "locked",
            Why::Broken => "broken",
        };
        json!({ "state": "none", "why": why })
    }
}

/// The picture of the file at `path`, which its name says is a `kind`, or why
/// there is none.
pub fn reply(path: &Path, kind: Kind) -> Value {
    match picture(path, kind) {
        Ok(picture) => json!({ "state": "shown", "picture": picture }),
        Err(why) => why.reply(),
    }
}

fn picture(path: &Path, kind: Kind) -> Result<Value, Why> {
    let io = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => Why::Gone,
        _ => Why::Broken,
    };
    let mut file = File::open(path).map_err(io)?;
    let len = file.metadata().map_err(io)?.len();
    if len > MAX_UNPACKED_BYTES as u64 + 1024 * 1024 {
        return Err(Why::Big);
    }
    if is_locked(&mut file).map_err(io)? {
        return Err(Why::Locked);
    }
    let (is, body) = load_body(BufReader::new(file), MAX_BODY).map_err(|e| match e {
        DocError::TooBig(_) => Why::Big,
        _ => Why::Broken,
    })?;
    if is != kind {
        return Err(Why::Broken);
    }
    Ok(match &body {
        Body::Doc(d) => document(d),
        Body::Sheet(wb) => workbook(wb),
        Body::Deck(d) => deck(d),
    })
}

/// Whether the first part of the zip is encrypted. Plutos writes no such file;
/// another program can make one of it.
fn is_locked(file: &mut File) -> std::io::Result<bool> {
    let mut head = Vec::new();
    file.by_ref().take(8).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(head.len() == 8 && head.starts_with(b"PK\x03\x04") && head[6] & 1 == 1)
}

/// `chars` as a share of a line of `full`, in per cent; never too short to see.
fn share(chars: usize, full: usize) -> usize {
    (chars * 100 / full).clamp(8, 100)
}

fn chars(runs: &[Run]) -> usize {
    runs.iter().map(|r| r.text.trim().chars().count()).sum()
}

// ---- a document: the start of its first page ------------------------------

fn document(d: &Document) -> Value {
    let mut rows: Vec<Value> = Vec::new();
    let text = |rows: &mut Vec<Value>, look: &str, n: usize| {
        if n == 0 {
            rows.push(json!(["gap", 0]));
            return;
        }
        for _ in 0..(n / LINE_CHARS).min(LINES) {
            rows.push(json!([look, 100]));
        }
        if !n.is_multiple_of(LINE_CHARS) {
            rows.push(json!([look, share(n % LINE_CHARS, LINE_CHARS)]));
        }
    };
    for b in &d.blocks {
        if rows.len() >= LINES {
            break;
        }
        match b {
            Block::Heading { level, runs } => {
                let look = if *level <= 1 { "title" } else { "heading" };
                rows.push(json!([look, share(chars(runs), HEADING_CHARS)]));
            }
            Block::Paragraph { align, runs } => {
                let look = match align {
                    Align::Left | Align::Justify => "text",
                    Align::Center => "center",
                    Align::Right => "right",
                };
                text(&mut rows, look, chars(runs));
            }
            Block::List { items, .. } => {
                for i in items.iter().take(LINES) {
                    rows.push(json!(["item", share(chars(i), LINE_CHARS)]));
                }
            }
            Block::Table { rows: table, .. } => rows.push(json!(["table", table.len().min(4)])),
            Block::Image { width_pct, .. } => {
                rows.push(json!(["picture", (*width_pct).clamp(20, 100)]));
            }
            Block::PageBreak => break,
        }
    }
    rows.truncate(LINES);
    json!({ "shape": "doc", "rows": rows })
}

// ---- a workbook: its first chart, else the corner of its first sheet --------

fn workbook(wb: &Workbook) -> Value {
    let filled = |s: &Sheet| s.cells.iter().any(|c| !c.input.trim().is_empty());
    let Some(at) = wb.sheets.iter().position(filled) else {
        return json!({ "shape": "grid", "rows": [] });
    };
    chart(wb, at).unwrap_or_else(|| grid(&wb.sheets[at]))
}

/// The first numbers of the sheet's first chart, as shares of the biggest.
fn chart(wb: &Workbook, at: usize) -> Option<Value> {
    let ch = wb.sheets[at].charts.first()?;
    if wb.sheets.iter().map(|s| s.cells.len()).sum::<usize>() > MAX_CALC_CELLS {
        return None;
    }
    let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
    let area = parse_area(&ch.series.first()?.values, &names, at)?;
    let engine = Engine::new(wb, today_days());
    let mut numbers: Vec<f64> = Vec::new();
    'cells: for r in area.r0..=area.r1 {
        for c in area.c0..=area.c1 {
            if numbers.len() == POINTS {
                break 'cells;
            }
            numbers.push(match engine.value(area.sheet, r, c) {
                CalcValue::Number(n) if n.is_finite() && n > 0.0 => n,
                _ => 0.0,
            });
        }
    }
    let most = numbers.iter().copied().fold(0.0, f64::max);
    if most <= 0.0 {
        return None;
    }
    let shares: Vec<u32> = numbers
        .iter()
        .map(|n| (n / most * 100.0).round() as u32)
        .collect();
    Some(json!({ "shape": "chart", "kind": kind_word(ch.kind), "values": shares }))
}

/// The first rows from the first cell with something in it, a letter for each
/// cell: `b` bold, `n` a number or a sum, `t` words, `.` nothing.
fn grid(s: &Sheet) -> Value {
    let cells = || s.cells.iter().filter(|c| !c.input.trim().is_empty());
    let r0 = cells().map(|c| c.row).min().unwrap_or(0);
    let c0 = cells().map(|c| c.col).min().unwrap_or(0);
    let mut rows = vec![vec!['.'; GRID_COLS as usize]; GRID_ROWS as usize];
    for c in cells() {
        let (r, col) = (c.row - r0, c.col - c0);
        if r >= GRID_ROWS || col >= GRID_COLS {
            continue;
        }
        let input = c.input.trim();
        rows[r as usize][col as usize] = if c.bold {
            'b'
        } else if input.starts_with('=') || input.parse::<f64>().is_ok() {
            'n'
        } else {
            't'
        };
    }
    while rows.last().is_some_and(|r| r.iter().all(|c| *c == '.')) {
        rows.pop();
    }
    let rows: Vec<String> = rows.into_iter().map(String::from_iter).collect();
    json!({ "shape": "grid", "rows": rows })
}

// ---- a deck: its first slide ------------------------------------------------

fn deck(d: &Deck) -> Value {
    let lines = |body: &[Vec<Run>]| -> Vec<usize> {
        body.iter()
            .take(SLIDE_LINES)
            .map(|p| share(chars(p), SLIDE_CHARS))
            .collect()
    };
    let Some(s) = d.slides.first() else {
        return json!({ "shape": "slide", "theme": d.theme, "layout": "Title", "title": 0,
            "body": [], "right": [], "picture": false });
    };
    let title = match chars(&s.title) {
        0 => 0,
        n => share(n, SLIDE_TITLE_CHARS),
    };
    json!({
        "shape": "slide",
        "theme": d.theme,
        "layout": s.layout,
        "title": title,
        "body": lines(&s.body),
        "right": lines(&s.right),
        "picture": s.image.is_some(),
    })
}
