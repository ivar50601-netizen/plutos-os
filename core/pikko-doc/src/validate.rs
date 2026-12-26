use crate::container::{Body, Container, Kind};
use crate::deck::Deck;
use crate::doc::{AssetId, Block, Document, Run};
use crate::sheet::Workbook;
use crate::{
    DocError, FORMAT_VERSION, MAX_ASSET_BYTES, MAX_BLOCKS, MAX_CELLS, MAX_IMAGE_PIXELS, MAX_SLIDES,
    MAX_TABLE_CELLS,
};

/// The only function list in the repo. `pikko-calc` re-exports it.
pub const ALLOWED_FUNCTIONS: &[&str] = &[
    "SUM", "AVERAGE", "MIN", "MAX", "COUNT", "COUNTA", "IF", "AND", "OR", "ROUND", "ABS",
    "VLOOKUP", "SUMIF", "COUNTIF", "CONCAT", "LEFT", "RIGHT", "LEN", "TODAY",
];

const REFUSED_WORDS: &[&str] = &[
    "WEBSERVICE",
    "HYPERLINK",
    "CALL",
    "REGISTER",
    "EXEC",
    "INDIRECT",
];

const MAX_FORMULA_CHARS: usize = 8192;
const MAX_INPUT_CHARS: usize = 32_767;
pub(crate) const MAX_ROWS: u32 = 1_048_576;
pub(crate) const MAX_COLS: u32 = 16_384;

fn refused(why: impl Into<String>) -> DocError {
    DocError::Refused(why.into())
}
fn malformed(why: impl Into<String>) -> DocError {
    DocError::Malformed(why.into())
}

// ---------- formulas ----------

enum Tok {
    Str(String),
    Quoted(String, String), // raw, unquoted name
    Word(String),
    Other(char),
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

fn lex(src: &str) -> Result<Vec<Tok>, DocError> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let mut raw = String::from(c);
            let mut inner = String::new();
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                raw.push(chars[i]);
                if chars[i] == c {
                    if i + 1 < chars.len() && chars[i + 1] == c {
                        inner.push(c);
                        raw.push(c);
                        i += 2;
                        continue;
                    }
                    closed = true;
                    i += 1;
                    break;
                }
                inner.push(chars[i]);
                i += 1;
            }
            if !closed {
                return Err(malformed("a quote in a formula is not closed"));
            }
            toks.push(if c == '"' {
                Tok::Str(raw)
            } else {
                Tok::Quoted(raw, inner)
            });
        } else if is_word_char(c) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            toks.push(Tok::Word(chars[start..i].iter().collect()));
        } else {
            toks.push(Tok::Other(c));
            i += 1;
        }
    }
    Ok(toks)
}

fn sheet_exists(name: &str, sheet_names: &[&str]) -> bool {
    sheet_names.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// The next token after `from` that is not whitespace.
fn next_significant(toks: &[Tok], from: usize) -> Option<&Tok> {
    toks[from..]
        .iter()
        .find(|t| !matches!(t, Tok::Other(c) if c.is_whitespace()))
}

/// A refused word found in `up` (already upper-case): the whole word, any dot or
/// underscore-separated part, or the word with an `_XLFN.` / `_XLWS.` prefix stripped.
fn refused_word_in(up: &str) -> Option<&'static str> {
    let stripped = up
        .strip_prefix("_XLFN.")
        .or_else(|| up.strip_prefix("_XLWS."))
        .unwrap_or(up);
    REFUSED_WORDS
        .iter()
        .copied()
        .find(|r| up == *r || stripped == *r || up.split(['.', '_']).any(|part| part == *r))
}

/// Check one cell's input. Plain text and numbers pass; formulas follow the strict rules.
pub fn validate_cell_input(input: &str, sheet_names: &[&str]) -> Result<(), DocError> {
    if input.chars().count() > MAX_INPUT_CHARS {
        return Err(DocError::TooBig("a cell holds too much text"));
    }
    if !input.starts_with('=') {
        return Ok(());
    }
    if input.chars().count() > MAX_FORMULA_CHARS {
        return Err(DocError::TooBig("a formula is too long"));
    }
    if input.contains('|') {
        return Err(refused(
            "a formula uses a pipe character, which can run programs in other apps",
        ));
    }
    if input.contains('[') || input.contains(']') {
        return Err(refused("a formula points at another workbook"));
    }
    let toks = lex(&input[1..])?;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Word(w) => {
                let up = w.to_ascii_uppercase();
                if let Some(bad) = refused_word_in(&up) {
                    return Err(refused(format!(
                        "a formula uses {bad}, which is not allowed"
                    )));
                }
                match next_significant(&toks, i + 1) {
                    Some(Tok::Other('(')) if !ALLOWED_FUNCTIONS.contains(&up.as_str()) => {
                        return Err(refused(format!(
                            "a formula uses {up}, which is not supported"
                        )));
                    }
                    Some(Tok::Other('!')) if !sheet_exists(w, sheet_names) => {
                        return Err(refused(format!(
                            "a formula points at a sheet called {w}, which does not exist"
                        )));
                    }
                    _ => {}
                }
            }
            Tok::Quoted(_, name) => {
                if matches!(toks.get(i + 1), Some(Tok::Other('!'))) {
                    if !sheet_exists(name, sheet_names) {
                        return Err(refused(format!(
                            "a formula points at a sheet called {name}, which does not exist"
                        )));
                    }
                } else {
                    return Err(malformed("a formula has stray single quotes"));
                }
            }
            Tok::Other('!') => {
                let prev_ok = i > 0 && matches!(toks[i - 1], Tok::Word(_) | Tok::Quoted(..));
                if !prev_ok {
                    return Err(refused("a formula has a sheet mark with no sheet name"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Upper-case function names (`=sum(a1)` becomes `=SUM(a1)`); text and strings are untouched.
pub fn normalize_formula(input: &str) -> String {
    if !input.starts_with('=') {
        return input.to_string();
    }
    let Ok(toks) = lex(&input[1..]) else {
        return input.to_string();
    };
    let mut out = String::from("=");
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Str(raw) | Tok::Quoted(raw, _) => out.push_str(raw),
            Tok::Word(w) => {
                let is_fn = matches!(toks.get(i + 1), Some(Tok::Other('(')))
                    && w.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                if is_fn {
                    out.push_str(&w.to_ascii_uppercase());
                } else {
                    out.push_str(w);
                }
            }
            Tok::Other(c) => out.push(*c),
        }
    }
    out
}

// ---------- ranges ----------

fn is_cell_ref(s: &str) -> bool {
    let s = s.replace('$', "");
    let letters = s.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    let digits = &s[letters..];
    (1..=3).contains(&letters)
        && !digits.is_empty()
        && digits.len() <= 7
        && digits.chars().all(|c| c.is_ascii_digit())
}

fn check_range(range: &str, sheet_names: &[&str]) -> Result<(), DocError> {
    let (sheet, area) = match range.rsplit_once('!') {
        Some((s, a)) => (Some(s.trim_matches('\'')), a),
        None => (None, range),
    };
    if let Some(s) = sheet
        && !sheet_exists(s, sheet_names)
    {
        return Err(refused(format!(
            "a chart points at a sheet called {s}, which does not exist"
        )));
    }
    let ok = match area.split_once(':') {
        Some((a, b)) => is_cell_ref(a) && is_cell_ref(b),
        None => is_cell_ref(area),
    };
    if ok {
        Ok(())
    } else {
        Err(malformed("a chart has a range that is not a cell range"))
    }
}

// ---------- links, runs, assets ----------

fn check_link(link: &str) -> Result<(), DocError> {
    let lower = link.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https:")
        .or_else(|| lower.strip_prefix("mailto:"));
    match rest {
        Some(r) if !r.is_empty() && !link.chars().any(|c| c.is_control() || c.is_whitespace()) => {
            Ok(())
        }
        _ => Err(refused(
            "a link is not a web address (https) or an email address (mailto)",
        )),
    }
}

fn check_runs(runs: &[Run]) -> Result<(), DocError> {
    for r in runs {
        if let Some(l) = &r.link {
            check_link(l)?;
        }
        if r.size_pt == Some(0) {
            return Err(malformed("some text has a size of zero"));
        }
    }
    Ok(())
}

fn check_paragraphs(ps: &[Vec<Run>]) -> Result<(), DocError> {
    ps.iter().try_for_each(|p| check_runs(p))
}

/// (width, height) of a PNG or JPEG, sniffed from magic bytes only.
fn sniff_image(bytes: &[u8]) -> Result<(u32, u32), DocError> {
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.starts_with(PNG) {
        if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
            return Err(malformed("a PNG picture has no header"));
        }
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Ok((w, h));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let mut i = 2;
        while i + 4 <= bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = bytes[i + 1];
            if m == 0xFF {
                i += 1;
                continue;
            }
            if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
                if i + 9 > bytes.len() {
                    break;
                }
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                return Ok((w, h));
            }
            i += 2 + len;
        }
        return Err(malformed("a JPEG picture has no size"));
    }
    Err(refused(
        "a picture is not PNG or JPEG (SVG and other types are not allowed)",
    ))
}

fn check_assets(c: &Container) -> Result<(), DocError> {
    for (id, bytes) in &c.assets {
        if !id.is_well_formed() {
            return Err(malformed("a picture has a bad name"));
        }
        if bytes.len() > MAX_ASSET_BYTES {
            return Err(DocError::TooBig("a picture is over 20 MB"));
        }
        if AssetId::of(bytes) != *id {
            return Err(malformed("a picture does not match its name"));
        }
        let (w, h) = sniff_image(bytes)?;
        if w == 0 || h == 0 {
            return Err(malformed("a picture has no size"));
        }
        if (w as u64) * (h as u64) > MAX_IMAGE_PIXELS {
            return Err(DocError::TooBig(
                "a picture has more than 20 million pixels",
            ));
        }
    }
    Ok(())
}

fn need_asset(c: &Container, id: &AssetId) -> Result<(), DocError> {
    if c.assets.contains_key(id) {
        Ok(())
    } else {
        Err(malformed("a picture is missing from the file"))
    }
}

// ---------- bodies ----------

fn check_doc(c: &Container, d: &Document) -> Result<(), DocError> {
    if d.blocks.len() > MAX_BLOCKS {
        return Err(DocError::TooBig("it has more than 5000 blocks"));
    }
    for b in &d.blocks {
        match b {
            Block::Heading { level, runs } => {
                if !(1..=3).contains(level) {
                    return Err(malformed("a heading level is not 1, 2 or 3"));
                }
                check_runs(runs)?;
            }
            Block::Paragraph { runs, .. } => check_runs(runs)?,
            Block::List { items, .. } => check_paragraphs(items)?,
            Block::Table { header_rows, rows } => {
                let cells: usize = rows.iter().map(|r| r.len()).sum();
                if cells > MAX_TABLE_CELLS {
                    return Err(DocError::TooBig("a table has more than 10,000 cells"));
                }
                if *header_rows as usize > rows.len() {
                    return Err(malformed("a table has more header rows than rows"));
                }
                for row in rows {
                    check_paragraphs(row)?;
                }
            }
            Block::Image {
                asset, width_pct, ..
            } => {
                if !(1..=100).contains(width_pct) {
                    return Err(malformed(
                        "a picture width is not between 1 and 100 percent",
                    ));
                }
                need_asset(c, asset)?;
            }
            Block::PageBreak => {}
        }
    }
    Ok(())
}

fn check_book(w: &Workbook) -> Result<(), DocError> {
    if w.sheets.is_empty() || w.sheets.len() > 255 {
        return Err(malformed("a workbook needs between 1 and 255 sheets"));
    }
    let names: Vec<&str> = w.sheets.iter().map(|s| s.name.as_str()).collect();
    for (i, n) in names.iter().enumerate() {
        if n.is_empty()
            || n.chars().count() > 31
            || n.chars()
                .any(|c| c.is_control() || "[]:*?/\\'!".contains(c))
        {
            return Err(malformed(
                "a sheet name is empty, too long, or has a character that is not allowed",
            ));
        }
        if names[..i].iter().any(|o| o.eq_ignore_ascii_case(n)) {
            return Err(malformed("two sheets have the same name"));
        }
    }
    let total: usize = w.sheets.iter().map(|s| s.cells.len()).sum();
    if total > MAX_CELLS {
        return Err(DocError::TooBig("it has more than 200,000 cells"));
    }
    for s in &w.sheets {
        if s.col_widths.len() as u32 > MAX_COLS {
            return Err(malformed("a sheet has too many column widths"));
        }
        for cell in &s.cells {
            if cell.row >= MAX_ROWS || cell.col >= MAX_COLS {
                return Err(malformed("a cell is outside the sheet"));
            }
            validate_cell_input(&cell.input, &names)?;
        }
        if s.charts.len() > 50 {
            return Err(DocError::TooBig("a sheet has more than 50 charts"));
        }
        for ch in &s.charts {
            if ch.series.is_empty() || ch.series.len() > 20 {
                return Err(malformed("a chart needs between 1 and 20 series"));
            }
            for se in &ch.series {
                check_range(&se.values, &names)?;
                if let Some(l) = &se.labels {
                    check_range(l, &names)?;
                }
            }
        }
    }
    Ok(())
}

fn check_deck(c: &Container, d: &Deck) -> Result<(), DocError> {
    if d.slides.len() > MAX_SLIDES {
        return Err(DocError::TooBig("it has more than 200 slides"));
    }
    for s in &d.slides {
        check_runs(&s.title)?;
        check_paragraphs(&s.body)?;
        check_paragraphs(&s.right)?;
        if let Some(id) = &s.image {
            need_asset(c, id)?;
        }
    }
    Ok(())
}

/// Check a whole container: version, kind, limits, links, formulas and pictures.
pub fn validate(c: &Container) -> Result<(), DocError> {
    let (version, kind_matches) = match &c.body {
        Body::Doc(d) => (d.format_version, c.kind == Kind::Doc),
        Body::Sheet(w) => (w.format_version, c.kind == Kind::Sheet),
        Body::Deck(d) => (d.format_version, c.kind == Kind::Deck),
    };
    if version != FORMAT_VERSION {
        return Err(refused(format!(
            "it was made with format version {version}, and this Plutos understands version {FORMAT_VERSION}"
        )));
    }
    if !kind_matches {
        return Err(malformed("its kind does not match its content"));
    }
    check_assets(c)?;
    match &c.body {
        Body::Doc(d) => check_doc(c, d),
        Body::Sheet(w) => check_book(w),
        Body::Deck(d) => check_deck(c, d),
    }
}
