//! Excel files. Each worksheet is read into a tree that keeps everything, the cells that change
//! are rewritten in place, and the part is written back. Everything else in the package (themes,
//! charts, drawings, pivot tables, custom XML, macros-free extras) is carried through untouched.

use crate::a1::{self, cell_name, parse_cell};
use crate::dom::{Elem, Node, Xml, escape_text, unescape};
use crate::ops::{Edit, SheetChanges, SheetOp, SheetRunner, op_err};
use crate::package::{
    Package, add_override, kind_is, main_part, next_rel_id, parse_rels, rels_name, resolve,
};
use crate::{OoxmlError, ReadOnlyReason};
use pikko_calc::Value;
use pikko_doc::{CellEntry, FORMAT_VERSION, MAX_CELLS, NumFmt, Sheet, Workbook};
use std::collections::{BTreeMap, HashMap};

const MAX_XML_BYTES: usize = 24 * 1024 * 1024;

const WB_ORDER: &[&str] = &[
    "fileVersion",
    "fileSharing",
    "workbookPr",
    "workbookProtection",
    "bookViews",
    "sheets",
    "functionGroups",
    "externalReferences",
    "definedNames",
    "calcPr",
    "oleSize",
    "customWorkbookViews",
    "pivotCaches",
    "smartTagPr",
    "smartTagTypes",
    "webPublishing",
    "fileRecoveryPr",
    "webPublishObjects",
    "extLst",
];
const SHEET_ORDER: &[&str] = &[
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];
const REL_STYLES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
const CT_STYLES: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";
/// The smallest styles part Excel takes: one font, the two fills it expects, one border, and
/// the Normal style. A file with no styles part gets this one when a cell is given a format.
const MINIMAL_STYLES: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n",
    "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    "<fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/>",
    "</font></fonts>",
    "<fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill>",
    "<fill><patternFill patternType=\"gray125\"/></fill></fills>",
    "<borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>",
    "<cellStyleXfs count=\"1\">",
    "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>",
    "<cellXfs count=\"1\">",
    "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs>",
    "<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>",
    "</styleSheet>"
);
const STYLES_ORDER: &[&str] = &[
    "numFmts",
    "fonts",
    "fills",
    "borders",
    "cellStyleXfs",
    "cellXfs",
    "cellStyles",
    "dxfs",
    "tableStyles",
    "colors",
    "extLst",
];

/// What is in the file that the Plutos workbook does not hold. Read only.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XlsxInfo {
    /// `(sheet, range)` for every merged range.
    pub merges: Vec<(String, String)>,
    /// Things the file has that Plutos keeps but does not show (charts, pivot tables, ...).
    pub kept_untouched: Vec<String>,
    pub read_only: Option<ReadOnlyReason>,
}

struct SheetPart {
    name: String,
    part: String,
    xml: Xml,
    dirty: bool,
}

#[derive(Clone)]
struct State {
    wb: Xml,
    wb_dirty: bool,
    sheets: Vec<SheetPartState>,
    styles: Option<Xml>,
    styles_dirty: bool,
    /// Other parts changed by a rename (charts, app properties): part -> tree.
    extra: BTreeMap<String, Xml>,
    drop_calc_chain: bool,
}

#[derive(Clone)]
struct SheetPartState {
    name: String,
    part: String,
    xml: Xml,
    dirty: bool,
}

impl From<SheetPart> for SheetPartState {
    fn from(s: SheetPart) -> Self {
        SheetPartState {
            name: s.name,
            part: s.part,
            xml: s.xml,
            dirty: s.dirty,
        }
    }
}

pub struct XlsxFile {
    pkg: Package,
    main: String,
    wb_rels: Xml,
    sst: Vec<String>,
    st: State,
    read_only: Option<ReadOnlyReason>,
}

// ---------------------------------------------------------------- number formats

fn kind_of_code(code: &str) -> NumFmt {
    // Drop quoted text, bracketed conditions and escaped characters.
    let mut plain = String::new();
    let mut chars = code.chars().peekable();
    let mut rupee = code.contains('\u{20B9}');
    // [h], [mm] and [ss] count hours, minutes or seconds past their usual end.
    let mut elapsed = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for d in chars.by_ref() {
                    if d == '"' {
                        break;
                    }
                }
            }
            '[' => {
                let mut inner = String::new();
                for d in chars.by_ref() {
                    if d == ']' {
                        break;
                    }
                    inner.push(d);
                }
                if inner.contains('$') && inner.contains('\u{20B9}') {
                    rupee = true;
                }
                let low = inner.to_ascii_lowercase();
                if !low.is_empty() && low.chars().all(|d| matches!(d, 'h' | 'm' | 's')) {
                    elapsed = true;
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            c => plain.push(c),
        }
    }
    let low = plain.to_ascii_lowercase();
    if low == "general" || low.is_empty() {
        return NumFmt::General;
    }
    if rupee {
        return if code.contains("##\\,##") || code.contains("##,##,") {
            NumFmt::RupeeLakh
        } else {
            NumFmt::Rupee
        };
    }
    if low.contains('%') {
        return NumFmt::Percent;
    }
    // A time of day (h:mm, h:mm:ss, [h]:mm, h:mm AM/PM, mm:ss) is not a date. There is no format for
    // it yet, so it reads as a plain number: 0.4375, never a day in 1899. A date with a time stays a date.
    let day_or_year = low.contains('y') || low.contains('d');
    let time_of_day = low.contains('h')
        || elapsed
        || low.contains("am/pm")
        || low.contains("a/p")
        || (low.contains('s') && low.contains('m'));
    if time_of_day && !day_or_year {
        return NumFmt::General;
    }
    if low.contains('y')
        || low.contains('d')
        || (low.contains('m') && !low.contains('0') && !low.contains('#'))
    {
        return NumFmt::Date;
    }
    if low.contains("0.00") {
        return NumFmt::Number2;
    }
    NumFmt::General
}

/// The input for a cell the file holds as text. Text the engine would take for something else
/// (00123, =1+1, 3E5, TRUE, 5%) gets a leading apostrophe, which is how a person types "this is text".
fn as_typed_text(t: String, probe: &mut Option<pikko_calc::Engine>) -> String {
    if t.is_empty() {
        return t;
    }
    let marked = format!("'{t}");
    if t.starts_with('=') || t.starts_with('\'') {
        return marked;
    }
    // Only text with a digit, or yes and no, can be taken for another kind of value.
    let maybe = t.chars().any(|c| c.is_ascii_digit())
        || t.eq_ignore_ascii_case("true")
        || t.eq_ignore_ascii_case("false");
    if !maybe {
        return t;
    }
    let engine = probe.get_or_insert_with(|| {
        let wb = Workbook {
            format_version: FORMAT_VERSION,
            title: String::new(),
            sheets: vec![Sheet {
                name: "Sheet1".into(),
                col_widths: Vec::new(),
                cells: Vec::new(),
                charts: Vec::new(),
            }],
        };
        pikko_calc::Engine::new(&wb, 0)
    });
    match engine.set(0, 0, 0, &t) {
        Ok(_) if engine.value(0, 0, 0) == Value::Text(t.clone()) => t,
        // A value, or text the engine would not take as typed: marked, so it stays text.
        _ => marked,
    }
}

fn builtin_fmt(id: u32) -> NumFmt {
    match id {
        2 | 4 => NumFmt::Number2,
        9 | 10 => NumFmt::Percent,
        14..=17 | 22 => NumFmt::Date,
        _ => NumFmt::General,
    }
}

fn fmt_code(f: NumFmt) -> Option<&'static str> {
    match f {
        NumFmt::General | NumFmt::Number2 | NumFmt::Percent => None,
        NumFmt::Rupee => Some("\"\u{20B9}\"#,##0.00"),
        NumFmt::RupeeLakh => Some(
            "[>=10000000]\"\u{20B9}\"##\\,##\\,##\\,##0.00;[>=100000]\"\u{20B9}\"##\\,##\\,##0.00;\"\u{20B9}\"##,##0.00",
        ),
        NumFmt::Date => Some("yyyy\\-mm\\-dd"),
    }
}

fn fmt_builtin_id(f: NumFmt) -> Option<u32> {
    match f {
        NumFmt::General => Some(0),
        NumFmt::Number2 => Some(2),
        NumFmt::Percent => Some(10),
        _ => None,
    }
}

// ------------------------------------------------------------------ the file

thread_local! {
    /// One engine kept for asking what a typed input is worth (see [`typed_number`]).
    static PROBE: std::cell::RefCell<Option<pikko_calc::Engine>> = const { std::cell::RefCell::new(None) };
}

/// The number the calculation engine reads in a typed input (5%, 1,000, +5, 2026-12-25), if it
/// reads one. The file holds that number, as the cell shows it, not the text that was typed.
pub(crate) fn typed_number(input: &str) -> Option<f64> {
    if !input.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        let engine = p.get_or_insert_with(|| {
            let wb = Workbook {
                format_version: FORMAT_VERSION,
                title: String::new(),
                sheets: vec![Sheet {
                    name: "Sheet1".into(),
                    col_widths: Vec::new(),
                    cells: Vec::new(),
                    charts: Vec::new(),
                }],
            };
            pikko_calc::Engine::new(&wb, 0)
        });
        engine.set(0, 0, 0, input).ok()?;
        match engine.value(0, 0, 0) {
            Value::Number(n) if n.is_finite() => Some(n),
            _ => None,
        }
    })
}

fn num_text(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn strip_xlfn(f: &str) -> String {
    f.replace("_xlfn.", "").replace("_xlws.", "")
}

fn add_xlfn(f: &str) -> String {
    // Newer functions are stored with a prefix; only CONCAT is on the allowed list.
    let mut out = String::new();
    let chars: Vec<char> = f.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            in_str = !in_str;
        }
        if !in_str
            && (i == 0
                || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_' || chars[i - 1] == '.'))
            && chars[i..]
                .iter()
                .take(7)
                .collect::<String>()
                .eq_ignore_ascii_case("CONCAT(")
        {
            out.push_str("_xlfn.CONCAT(");
            i += 7;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

struct StyleInfo {
    /// numFmtId per xf index, and whether its font is bold.
    xfs: Vec<(u32, bool)>,
    codes: HashMap<u32, String>,
}

fn style_info(styles: &Option<Xml>) -> StyleInfo {
    let mut info = StyleInfo {
        xfs: Vec::new(),
        codes: HashMap::new(),
    };
    let Some(root) = styles.as_ref().and_then(|s| s.root()) else {
        return info;
    };
    if let Some(nf) = root.child("numFmts") {
        for e in nf.elems().filter(|e| e.is("numFmt")) {
            if let (Some(id), Some(code)) = (e.attr("numFmtId"), e.attr("formatCode")) {
                if let Ok(id) = id.parse::<u32>() {
                    info.codes.insert(id, code);
                }
            }
        }
    }
    let fonts: Vec<bool> = root
        .child("fonts")
        .map(|f| {
            f.elems()
                .filter(|e| e.is("font"))
                .map(|e| {
                    e.child("b").is_some_and(|b| {
                        !matches!(b.attr("val").as_deref(), Some("0") | Some("false"))
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(xfs) = root.child("cellXfs") {
        for x in xfs.elems().filter(|e| e.is("xf")) {
            let nf = x.attr("numFmtId").and_then(|v| v.parse().ok()).unwrap_or(0);
            let fid: usize = x.attr("fontId").and_then(|v| v.parse().ok()).unwrap_or(0);
            info.xfs
                .push((nf, fonts.get(fid).copied().unwrap_or(false)));
        }
    }
    info
}

fn fmt_for(info: &StyleInfo, s: usize) -> (NumFmt, bool) {
    let Some((nf, bold)) = info.xfs.get(s) else {
        return (NumFmt::General, false);
    };
    let fmt = match info.codes.get(nf) {
        Some(code) => kind_of_code(code),
        None => builtin_fmt(*nf),
    };
    (fmt, *bold)
}

fn sst_from(x: &Xml) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(root) = x.root() {
        for si in root.elems().filter(|e| e.is("si")) {
            let mut s = String::new();
            for c in si.elems() {
                match c.local() {
                    "t" => s.push_str(&c.deep_text()),
                    "r" => {
                        for t in c.elems().filter(|t| t.is("t")) {
                            s.push_str(&t.deep_text());
                        }
                    }
                    _ => {}
                }
            }
            out.push(s);
        }
    }
    out
}

fn cell_pos(c: &Elem, row: u32, next_col: u32) -> (u32, u32) {
    match c.attr("r").and_then(|r| parse_cell(&r)) {
        Some((r, col)) => (r, col),
        None => (row, next_col),
    }
}

impl XlsxFile {
    pub fn open(bytes: &[u8]) -> Result<XlsxFile, OoxmlError> {
        let mut pkg = Package::open(bytes)?;
        let read_only = pkg.read_only_reason()?;
        let main = main_part(&mut pkg)?;
        let raw = pkg.read_capped(&main, MAX_XML_BYTES)?;
        let wb = Xml::parse(&raw)?;
        let root = wb
            .root()
            .ok_or_else(|| OoxmlError::Malformed("the workbook is empty".into()))?;
        if root.local() != "workbook" || root.child("sheets").is_none() {
            return Err(OoxmlError::Malformed("it is not an Excel workbook".into()));
        }
        let wb_rels = pkg
            .read_xml_opt(&rels_name(&main))?
            .ok_or_else(|| OoxmlError::Malformed("the workbook has no relationships".into()))?;
        let rels = parse_rels(&wb_rels);
        let mut sheets = Vec::new();
        let mut total_cells = 0usize;
        for s in root.child("sheets").into_iter().flat_map(|s| s.elems()) {
            if !s.is("sheet") {
                continue;
            }
            let name = s.attr("name").unwrap_or_default();
            let rid = s
                .attrs
                .iter()
                .find(|(k, _)| crate::dom::local(k) == "id")
                .map(|(_, v)| unescape(v))
                .unwrap_or_default();
            let Some(rel) = rels.iter().find(|r| r.id == rid && !r.external) else {
                return Err(OoxmlError::Malformed(format!("sheet {name} has no part")));
            };
            if !kind_is(&rel.kind, "worksheet") {
                continue; // a chart sheet: carried through, not shown
            }
            let part = resolve(&main, &rel.target);
            let b = pkg.read_capped(&part, MAX_XML_BYTES)?;
            let xml = Xml::parse(&b)?;
            total_cells += count_cells(&xml);
            if total_cells > MAX_CELLS {
                return Err(OoxmlError::TooBig("it has more than 200,000 cells"));
            }
            sheets.push(SheetPart {
                name,
                part,
                xml,
                dirty: false,
            });
        }
        if sheets.is_empty() {
            return Err(OoxmlError::Malformed("the workbook has no sheets".into()));
        }
        let sst = match rels
            .iter()
            .find(|r| kind_is(&r.kind, "sharedStrings") && !r.external)
        {
            Some(r) => {
                let part = resolve(&main, &r.target);
                if pkg.has(&part) {
                    sst_from(&Xml::parse(&pkg.read_capped(&part, MAX_XML_BYTES)?)?)
                } else {
                    Vec::new()
                }
            }
            None => Vec::new(),
        };
        let styles = match rels
            .iter()
            .find(|r| kind_is(&r.kind, "styles") && !r.external)
        {
            Some(r) => {
                let part = resolve(&main, &r.target);
                if pkg.has(&part) {
                    Some(Xml::parse(&pkg.read_capped(&part, MAX_XML_BYTES)?)?)
                } else {
                    None
                }
            }
            None => None,
        };
        Ok(XlsxFile {
            pkg,
            main,
            wb_rels,
            sst,
            st: State {
                wb,
                wb_dirty: false,
                sheets: sheets.into_iter().map(Into::into).collect(),
                styles,
                styles_dirty: false,
                extra: BTreeMap::new(),
                drop_calc_chain: false,
            },
            read_only,
        })
    }

    pub fn read_only(&self) -> Option<ReadOnlyReason> {
        self.read_only
    }

    pub fn is_edited(&self) -> bool {
        self.st.wb_dirty
            || self.st.styles_dirty
            || self.st.drop_calc_chain
            || !self.st.extra.is_empty()
            || self.st.sheets.iter().any(|s| s.dirty)
    }

    pub fn sheet_names(&self) -> Vec<String> {
        self.st.sheets.iter().map(|s| s.name.clone()).collect()
    }

    fn style_part(&self) -> Option<String> {
        parse_rels(&self.wb_rels)
            .into_iter()
            .find(|r| kind_is(&r.kind, "styles") && !r.external)
            .map(|r| resolve(&self.main, &r.target))
    }

    pub fn info(&mut self) -> Result<XlsxInfo, OoxmlError> {
        let mut info = XlsxInfo {
            read_only: self.read_only,
            ..XlsxInfo::default()
        };
        for s in &self.st.sheets {
            if let Some(m) = s.xml.root().and_then(|r| r.child("mergeCells")) {
                for c in m.elems().filter(|c| c.is("mergeCell")) {
                    if let Some(r) = c.attr("ref") {
                        info.merges.push((s.name.clone(), r));
                    }
                }
            }
        }
        let names = self.pkg.names();
        let has = |needle: &str| names.iter().any(|n| n.contains(needle));
        for (needle, what) in [
            ("/charts/", "charts"),
            ("/pivotTables/", "pivot tables"),
            ("/media/", "pictures"),
            ("/tables/", "tables"),
            ("customXml/", "custom data"),
        ] {
            if has(needle) {
                info.kept_untouched.push(what.to_string());
            }
        }
        if self.st.sheets.iter().any(|s| {
            s.xml
                .root()
                .is_some_and(|r| r.child("conditionalFormatting").is_some())
        }) {
            info.kept_untouched.push("conditional formatting".into());
        }
        if self.st.sheets.iter().any(|s| {
            s.xml
                .root()
                .is_some_and(|r| r.child("dataValidations").is_some())
        }) {
            info.kept_untouched.push("data validation".into());
        }
        Ok(info)
    }

    /// The workbook as a Plutos `Workbook`.
    pub fn view(&mut self) -> Result<Workbook, OoxmlError> {
        let info = style_info(&self.st.styles);
        let mut probe: Option<pikko_calc::Engine> = None;
        let mut sheets = Vec::new();
        for sp in &self.st.sheets {
            let root = sp
                .xml
                .root()
                .ok_or_else(|| OoxmlError::Malformed("a sheet is empty".into()))?;
            let mut cells: Vec<CellEntry> = Vec::new();
            // Shared formula masters: si -> (row, col, text)
            let mut masters: HashMap<String, (u32, u32, String)> = HashMap::new();
            let mut next_row = 0u32;
            if let Some(data) = root.child("sheetData") {
                for row in data.elems().filter(|r| r.is("row")) {
                    let r = row
                        .attr("r")
                        .and_then(|v| v.parse::<u32>().ok())
                        .map_or(next_row, |v| v.saturating_sub(1));
                    next_row = r + 1;
                    let mut next_col = 0u32;
                    for c in row.elems().filter(|c| c.is("c")) {
                        let (cr, cc) = cell_pos(c, r, next_col);
                        next_col = cc + 1;
                        let s: usize = c.attr("s").and_then(|v| v.parse().ok()).unwrap_or(0);
                        let (fmt, bold) = fmt_for(&info, s);
                        let input = self.cell_input(c, cr, cc, &mut masters, &mut probe);
                        if input.is_empty() && fmt == NumFmt::General && !bold {
                            continue;
                        }
                        if cells.len() >= MAX_CELLS {
                            return Err(OoxmlError::TooBig("it has more than 200,000 cells"));
                        }
                        cells.push(CellEntry {
                            row: cr,
                            col: cc,
                            input,
                            fmt,
                            bold,
                        });
                    }
                }
            }
            let mut col_widths: Vec<u16> = Vec::new();
            if let Some(cols) = root.child("cols") {
                for c in cols.elems().filter(|c| c.is("col")) {
                    let (Some(min), Some(max), Some(w)) = (
                        c.attr("min").and_then(|v| v.parse::<usize>().ok()),
                        c.attr("max").and_then(|v| v.parse::<usize>().ok()),
                        c.attr("width").and_then(|v| v.parse::<f64>().ok()),
                    ) else {
                        continue;
                    };
                    if min == 0 || max < min || max > 16_384 || w <= 0.0 {
                        continue;
                    }
                    let w = w.round().clamp(1.0, 255.0) as u16;
                    if col_widths.len() < max {
                        col_widths.resize(max, 0);
                    }
                    for i in min..=max {
                        col_widths[i - 1] = w;
                    }
                }
            }
            sheets.push(Sheet {
                name: sp.name.clone(),
                col_widths,
                cells,
                charts: Vec::new(),
            });
        }
        let title = self
            .pkg
            .read_xml_opt("docProps/core.xml")
            .ok()
            .flatten()
            .and_then(|x| {
                x.root()
                    .and_then(|r| r.elems().find(|e| e.is("title")).map(|t| t.deep_text()))
            })
            .unwrap_or_default();
        Ok(Workbook {
            format_version: FORMAT_VERSION,
            title: if title.is_empty() {
                "Untitled".into()
            } else {
                title
            },
            sheets,
        })
    }

    fn cell_input(
        &self,
        c: &Elem,
        row: u32,
        col: u32,
        masters: &mut HashMap<String, (u32, u32, String)>,
        probe: &mut Option<pikko_calc::Engine>,
    ) -> String {
        let mut text = |t: String| as_typed_text(t, probe);
        if let Some(f) = c.child("f") {
            let text = strip_xlfn(&f.deep_text());
            if f.attr("t").as_deref() == Some("shared") {
                if let Some(si) = f.attr("si") {
                    if !text.is_empty() {
                        masters.insert(si, (row, col, text.clone()));
                        return format!("={text}");
                    }
                    if let Some((mr, mc, mt)) = masters.get(&si) {
                        return format!(
                            "={}",
                            a1::shift_formula(mt, row as i64 - *mr as i64, col as i64 - *mc as i64)
                        );
                    }
                }
            } else if !text.is_empty() {
                return format!("={text}");
            }
        }
        let v = c.child("v").map(|v| v.deep_text()).unwrap_or_default();
        match c.attr("t").as_deref() {
            Some("s") => text(
                v.trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.sst.get(i).cloned())
                    .unwrap_or_default(),
            ),
            Some("inlineStr") => text(
                c.child("is")
                    .map(|is| {
                        let mut s = String::new();
                        for e in is.elems() {
                            match e.local() {
                                "t" => s.push_str(&e.deep_text()),
                                "r" => {
                                    for t in e.elems().filter(|t| t.is("t")) {
                                        s.push_str(&t.deep_text());
                                    }
                                }
                                _ => {}
                            }
                        }
                        s
                    })
                    .unwrap_or_default(),
            ),
            Some("b") => if v.trim() == "1" { "TRUE" } else { "FALSE" }.to_string(),
            Some("str") => text(v),
            Some("e") => v,
            _ => v.trim().to_string(),
        }
    }

    // -------------------------------------------------------------- editing

    fn ensure_writable(&self) -> Result<(), OoxmlError> {
        match self.read_only {
            Some(r) => Err(OoxmlError::ReadOnly(r)),
            None => Ok(()),
        }
    }

    /// Apply operations. All or none. `today_days` is days since 1970-01-01, for `TODAY()`.
    pub fn apply_ops(
        &mut self,
        ops: &[SheetOp],
        today_days: i32,
    ) -> Result<SheetChanges, OoxmlError> {
        self.ensure_writable()?;
        if ops.len() > crate::ops::MAX_OPS {
            return Err(op_err("more than 200 operations at once"));
        }
        let backup = self.st.clone();
        match self.apply_inner(ops, today_days) {
            Ok(c) => Ok(c),
            Err(e) => {
                self.st = backup;
                Err(e)
            }
        }
    }

    fn apply_inner(
        &mut self,
        ops: &[SheetOp],
        today_days: i32,
    ) -> Result<SheetChanges, OoxmlError> {
        let mut wb = self.view()?;
        let mut run = SheetRunner::new(&mut wb, today_days);
        for (i, op) in ops.iter().enumerate() {
            run.apply(i, op)?;
        }
        let edits = std::mem::take(&mut run.edits);
        let changes = std::mem::take(&mut run.changes);
        let renames = std::mem::take(&mut run.renames);
        // Writes, in order. A cell's final saved value is what the engine says at the end.
        let mut touched_cells = false;
        for e in &edits {
            match e {
                Edit::Cell(c) => {
                    touched_cells = true;
                    let cached = run.value(c.sheet, c.row, c.col);
                    self.write_cell(c.sheet, c.row, c.col, &c.input, Some(&cached))?;
                }
                Edit::Format {
                    sheet,
                    row,
                    col,
                    fmt,
                    bold,
                } => {
                    self.write_format(*sheet, *row, *col, *fmt, *bold)?;
                }
                Edit::Width { sheet, col, width } => self.write_width(*sheet, *col, *width)?,
            }
        }
        // Cells that only recalculated get a fresh saved value.
        for ch in changes.cells.iter().filter(|c| c.recalculated) {
            let Some(si) = self.st.sheets.iter().position(|s| s.name == ch.sheet) else {
                continue;
            };
            let Some((r, c)) = parse_cell(&ch.cell) else {
                continue;
            };
            // The name may have been renamed later in the run; positions are by name before renames.
            let v = run.value(si, r, c);
            self.write_cached(si, r, c, &v);
            touched_cells = true;
        }
        drop(run);
        for (from, to) in &renames {
            self.rename_sheet(from, to)?;
        }
        if touched_cells {
            self.set_full_calc()?;
        }
        Ok(changes)
    }

    fn set_full_calc(&mut self) -> Result<(), OoxmlError> {
        let root = self
            .st
            .wb
            .root_mut()
            .ok_or_else(|| OoxmlError::Malformed("the workbook is empty".into()))?;
        let p = crate::dom::prefix(&root.name).to_string();
        let name = if p.is_empty() {
            "calcPr".to_string()
        } else {
            format!("{p}:calcPr")
        };
        if let Some(c) = root.child_mut("calcPr") {
            c.set_attr("fullCalcOnLoad", &p, "1");
        } else {
            let mut c = Elem::new(&name);
            c.attrs.push(("fullCalcOnLoad".into(), "1".into()));
            insert_ordered(root, c, WB_ORDER);
        }
        self.st.wb_dirty = true;
        Ok(())
    }

    fn sheet_root(&mut self, si: usize) -> Result<&mut Elem, OoxmlError> {
        self.st
            .sheets
            .get_mut(si)
            .and_then(|s| {
                s.dirty = true;
                s.xml.root_mut()
            })
            .ok_or_else(|| op_err("that sheet is gone"))
    }

    fn write_cached(&mut self, si: usize, row: u32, col: u32, v: &Value) {
        let Ok(root) = self.sheet_root(si) else {
            return;
        };
        let Some(data) = root.child_mut("sheetData") else {
            return;
        };
        let target = cell_name(row, col);
        for r in data.elems_mut().filter(|r| r.is("row")) {
            for c in r.elems_mut().filter(|c| c.is("c")) {
                if c.attr("r").as_deref() == Some(target.as_str()) && c.child("f").is_some() {
                    set_cached(c, v);
                    return;
                }
            }
        }
    }

    fn expand_shared(&mut self, si: usize, si_id: &str) -> Result<(), OoxmlError> {
        // Turn one shared formula group into plain formulas, so one of its cells can change.
        let root = self.sheet_root(si)?;
        let Some(data) = root.child_mut("sheetData") else {
            return Ok(());
        };
        let mut master: Option<(u32, u32, String)> = None;
        let mut next_row = 0u32;
        for r in data.elems().filter(|r| r.is("row")) {
            let rr = r
                .attr("r")
                .and_then(|v| v.parse::<u32>().ok())
                .map_or(next_row, |v| v - 1);
            next_row = rr + 1;
            let mut nc = 0;
            for c in r.elems().filter(|c| c.is("c")) {
                let (cr, cc) = cell_pos(c, rr, nc);
                nc = cc + 1;
                if let Some(f) = c.child("f") {
                    if f.attr("t").as_deref() == Some("shared")
                        && f.attr("si").as_deref() == Some(si_id)
                        && !f.deep_text().is_empty()
                    {
                        master = Some((cr, cc, f.deep_text()));
                    }
                }
            }
        }
        let Some((mr, mc, text)) = master else {
            return Ok(());
        };
        let mut next_row = 0u32;
        for r in data.elems_mut().filter(|r| r.is("row")) {
            let rr = r
                .attr("r")
                .and_then(|v| v.parse::<u32>().ok())
                .map_or(next_row, |v| v - 1);
            next_row = rr + 1;
            let mut nc = 0;
            for c in r.elems_mut().filter(|c| c.is("c")) {
                let (cr, cc) = cell_pos(c, rr, nc);
                nc = cc + 1;
                if let Some(f) = c.child_mut("f") {
                    if f.attr("t").as_deref() == Some("shared")
                        && f.attr("si").as_deref() == Some(si_id)
                    {
                        let t =
                            a1::shift_formula(&text, cr as i64 - mr as i64, cc as i64 - mc as i64);
                        f.remove_attr("t");
                        f.remove_attr("si");
                        f.remove_attr("ref");
                        f.children = vec![Node::Text(escape_text(&t))];
                        f.self_closed = false;
                    }
                }
            }
        }
        Ok(())
    }

    fn write_cell(
        &mut self,
        si: usize,
        row: u32,
        col: u32,
        input: &str,
        cached: Option<&Value>,
    ) -> Result<(), OoxmlError> {
        // A cell in a shared formula group: make the group plain first.
        let shared = {
            let root = self.sheet_root(si)?;
            let target = cell_name(row, col);
            root.child("sheetData")
                .into_iter()
                .flat_map(|d| d.elems())
                .filter(|r| r.is("row"))
                .flat_map(|r| r.elems())
                .filter(|c| c.is("c") && c.attr("r").as_deref() == Some(target.as_str()))
                .find_map(|c| {
                    c.child("f")
                        .filter(|f| f.attr("t").as_deref() == Some("shared"))
                        .and_then(|f| f.attr("si"))
                })
        };
        if let Some(id) = shared {
            self.expand_shared(si, &id)?;
        }
        let root = self.sheet_root(si)?;
        let wp = crate::dom::prefix(&root.name).to_string();
        let w = |l: &str| {
            if wp.is_empty() {
                l.to_string()
            } else {
                format!("{wp}:{l}")
            }
        };
        let data_idx = match root.child_index("sheetData") {
            Some(i) => i,
            None => {
                insert_ordered(root, Elem::new(&w("sheetData")), SHEET_ORDER);
                root.child_index("sheetData").unwrap_or(0)
            }
        };
        let Node::Elem(data) = &mut root.children[data_idx] else {
            return Err(op_err("the sheet has no data"));
        };
        data.self_closed = false;
        // Find or make the row.
        let mut row_pos = None;
        let mut insert_at = data.children.len();
        let mut next_row = 0u32;
        for (i, n) in data.children.iter().enumerate() {
            let Node::Elem(r) = n else { continue };
            if !r.is("row") {
                continue;
            }
            let rr = r
                .attr("r")
                .and_then(|v| v.parse::<u32>().ok())
                .map_or(next_row, |v| v - 1);
            next_row = rr + 1;
            if rr == row {
                row_pos = Some(i);
                break;
            }
            if rr > row {
                insert_at = i;
                break;
            }
        }
        let empty_input = input.is_empty();
        let ri = match row_pos {
            Some(i) => i,
            None => {
                if empty_input {
                    return Ok(());
                }
                let mut r = Elem::new(&w("row"));
                r.attrs.push(("r".into(), (row + 1).to_string()));
                r.self_closed = false;
                data.children.insert(insert_at, Node::Elem(r));
                insert_at
            }
        };
        let Node::Elem(r) = &mut data.children[ri] else {
            return Err(op_err("the row is gone"));
        };
        r.remove_attr("spans");
        r.self_closed = false;
        let target = cell_name(row, col);
        let mut cell_pos_i = None;
        let mut ins = r.children.len();
        let mut nc = 0u32;
        for (i, n) in r.children.iter().enumerate() {
            let Node::Elem(c) = n else { continue };
            if !c.is("c") {
                continue;
            }
            let (_, cc) = cell_pos(c, row, nc);
            nc = cc + 1;
            if cc == col {
                cell_pos_i = Some(i);
                break;
            }
            if cc > col {
                ins = i;
                break;
            }
        }
        let style = cell_pos_i.and_then(|i| match &r.children[i] {
            Node::Elem(c) => c.attr("s"),
            _ => None,
        });
        let had_formula = cell_pos_i.is_some_and(|i| match &r.children[i] {
            Node::Elem(c) => c.child("f").is_some(),
            _ => false,
        });
        if had_formula && !input.starts_with('=') {
            self.st.drop_calc_chain = true;
        }
        let new_cell = build_cell(&w, &target, style.as_deref(), input, cached);
        // Re-borrow after the calc chain flag.
        let root = self.sheet_root(si)?;
        let Some(data) = root.child_mut("sheetData") else {
            return Err(op_err("the sheet has no data"));
        };
        let Some(Node::Elem(r)) = data.children.get_mut(ri) else {
            return Err(op_err("the row is gone"));
        };
        match (cell_pos_i, new_cell) {
            (Some(i), Some(c)) => r.children[i] = Node::Elem(c),
            (Some(i), None) => {
                r.children.remove(i);
            }
            (None, Some(c)) => r.children.insert(ins, Node::Elem(c)),
            (None, None) => {}
        }
        self.grow_dimension(si, row, col)?;
        Ok(())
    }

    fn grow_dimension(&mut self, si: usize, row: u32, col: u32) -> Result<(), OoxmlError> {
        let root = self.sheet_root(si)?;
        let Some(d) = root.child_mut("dimension") else {
            return Ok(());
        };
        let Some(rf) = d.attr("ref") else {
            return Ok(());
        };
        let (a, b) = rf.split_once(':').unwrap_or((rf.as_str(), rf.as_str()));
        let (Some((r0, c0)), Some((r1, c1))) = (parse_cell(a), parse_cell(b)) else {
            return Ok(());
        };
        let (nr0, nc0, nr1, nc1) = (r0.min(row), c0.min(col), r1.max(row), c1.max(col));
        if (nr0, nc0, nr1, nc1) != (r0, c0, r1, c1) {
            d.set_attr(
                "ref",
                "",
                &format!("{}:{}", cell_name(nr0, nc0), cell_name(nr1, nc1)),
            );
        }
        Ok(())
    }

    fn write_width(&mut self, si: usize, col: u32, width: u16) -> Result<(), OoxmlError> {
        let root = self.sheet_root(si)?;
        let wp = crate::dom::prefix(&root.name).to_string();
        let w = |l: &str| {
            if wp.is_empty() {
                l.to_string()
            } else {
                format!("{wp}:{l}")
            }
        };
        if root.child("cols").is_none() {
            if width == 0 {
                return Ok(());
            }
            let mut c = Elem::new(&w("cols"));
            c.self_closed = false;
            insert_ordered(root, c, SHEET_ORDER);
        }
        let cols = root.child_mut("cols").ok_or_else(|| op_err("no columns"))?;
        let n = col + 1;
        // Split any range that covers this column, then set or drop the single-column entry.
        let mut out: Vec<Node> = Vec::new();
        for node in cols.children.drain(..) {
            match node {
                Node::Elem(e) if e.is("col") => {
                    let min = e
                        .attr("min")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(0);
                    let max = e
                        .attr("max")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(0);
                    if min <= n && n <= max {
                        if min < n {
                            let mut a = e.clone();
                            a.set_attr("max", "", &(n - 1).to_string());
                            out.push(Node::Elem(a));
                        }
                        let mut mid = e.clone();
                        mid.set_attr("min", "", &n.to_string());
                        mid.set_attr("max", "", &n.to_string());
                        if width > 0 {
                            mid.set_attr("width", "", &width.to_string());
                            mid.set_attr("customWidth", "", "1");
                            out.push(Node::Elem(mid));
                        }
                        if n < max {
                            let mut b = e.clone();
                            b.set_attr("min", "", &(n + 1).to_string());
                            out.push(Node::Elem(b));
                        }
                    } else {
                        out.push(Node::Elem(e));
                    }
                }
                other => out.push(other),
            }
        }
        cols.children = out;
        let exists = cols.elems().any(|e| {
            e.attr("min").and_then(|v| v.parse::<u32>().ok()) <= Some(n)
                && e.attr("max").and_then(|v| v.parse::<u32>().ok()) >= Some(n)
        });
        if !exists && width > 0 {
            let mut e = Elem::new(&w("col"));
            e.attrs.push(("min".into(), n.to_string()));
            e.attrs.push(("max".into(), n.to_string()));
            e.attrs.push(("width".into(), width.to_string()));
            e.attrs.push(("customWidth".into(), "1".into()));
            let at = cols
                .children
                .iter()
                .position(|x| {
                    matches!(x, Node::Elem(c) if c.attr("min").and_then(|v| v.parse::<u32>().ok()) > Some(n))
                })
                .unwrap_or(cols.children.len());
            cols.children.insert(at, Node::Elem(e));
        }
        cols.self_closed = false;
        if cols.children.is_empty() {
            let idx = root.child_index("cols");
            if let Some(i) = idx {
                root.children.remove(i);
            }
        }
        Ok(())
    }

    fn write_format(
        &mut self,
        si: usize,
        row: u32,
        col: u32,
        fmt: Option<NumFmt>,
        bold: Option<bool>,
    ) -> Result<(), OoxmlError> {
        // Make sure the cell exists, then give it a style.
        let exists = {
            let root = self.sheet_root(si)?;
            let target = cell_name(row, col);
            root.child("sheetData")
                .into_iter()
                .flat_map(|d| d.elems())
                .filter(|r| r.is("row"))
                .flat_map(|r| r.elems())
                .any(|c| c.is("c") && c.attr("r").as_deref() == Some(target.as_str()))
        };
        if !exists {
            // An empty styled cell: write it as empty text, then clear the value but keep it.
            self.write_cell(si, row, col, "x", None)?;
        }
        let cur_s: usize = {
            let root = self.sheet_root(si)?;
            let target = cell_name(row, col);
            root.child("sheetData")
                .into_iter()
                .flat_map(|d| d.elems())
                .filter(|r| r.is("row"))
                .flat_map(|r| r.elems())
                .find(|c| c.is("c") && c.attr("r").as_deref() == Some(target.as_str()))
                .and_then(|c| c.attr("s"))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };
        let new_s = self.style_for(cur_s, fmt, bold)?;
        let root = self.sheet_root(si)?;
        let target = cell_name(row, col);
        let data = root
            .child_mut("sheetData")
            .ok_or_else(|| op_err("no data"))?;
        for r in data.elems_mut().filter(|r| r.is("row")) {
            for c in r.elems_mut().filter(|c| c.is("c")) {
                if c.attr("r").as_deref() == Some(target.as_str()) {
                    if new_s == 0 {
                        c.remove_attr("s");
                    } else {
                        c.set_attr("s", "", &new_s.to_string());
                    }
                    if !exists {
                        c.children.clear();
                        c.remove_attr("t");
                        c.self_closed = true;
                    }
                }
            }
        }
        Ok(())
    }

    /// The index of a cell style like `cur` with the number format and bold changed.
    fn style_for(
        &mut self,
        cur: usize,
        fmt: Option<NumFmt>,
        bold: Option<bool>,
    ) -> Result<usize, OoxmlError> {
        if fmt.is_none() && bold.is_none() {
            return Ok(cur);
        }
        // The format allows a workbook with no styles part: it gets one (named at save).
        if self.st.styles.is_none() {
            self.st.styles = Some(Xml::parse(MINIMAL_STYLES.as_bytes())?);
        }
        let styles = self
            .st
            .styles
            .as_mut()
            .ok_or_else(|| op_err("this workbook has no styles part to add a format to"))?;
        let root = styles
            .root_mut()
            .ok_or_else(|| op_err("the styles part is empty"))?;
        let sp = crate::dom::prefix(&root.name).to_string();
        let w = |l: &str| {
            if sp.is_empty() {
                l.to_string()
            } else {
                format!("{sp}:{l}")
            }
        };
        // The xf to start from.
        let base: Elem = {
            let xfs = root
                .child("cellXfs")
                .ok_or_else(|| op_err("no cell styles"))?;
            xfs.elems()
                .filter(|e| e.is("xf"))
                .nth(cur)
                .or_else(|| xfs.elems().find(|e| e.is("xf")))
                .cloned()
                .unwrap_or_else(|| Elem::new(&w("xf")))
        };
        let mut xf = base;
        if let Some(f) = fmt {
            let id = match fmt_builtin_id(f) {
                Some(i) => i,
                None => {
                    let code = fmt_code(f).unwrap_or("General");
                    let nf = match root.child_index("numFmts") {
                        Some(i) => i,
                        None => {
                            let mut e = Elem::new(&w("numFmts"));
                            e.self_closed = false;
                            insert_ordered(root, e, STYLES_ORDER);
                            root.child_index("numFmts").unwrap_or(0)
                        }
                    };
                    let Node::Elem(nfe) = &mut root.children[nf] else {
                        return Err(op_err("styles are damaged"));
                    };
                    nfe.self_closed = false;
                    let found = nfe
                        .elems()
                        .find(|e| e.attr("formatCode").as_deref() == Some(code))
                        .and_then(|e| e.attr("numFmtId").and_then(|v| v.parse::<u32>().ok()));
                    match found {
                        Some(i) => i,
                        None => {
                            let next = nfe
                                .elems()
                                .filter_map(|e| {
                                    e.attr("numFmtId").and_then(|v| v.parse::<u32>().ok())
                                })
                                .max()
                                .map_or(164, |m| m.max(163) + 1);
                            let e = Elem::new(&w("numFmt"))
                                .with_attr("numFmtId", &next.to_string())
                                .with_attr("formatCode", code);
                            nfe.children.push(Node::Elem(e));
                            let n = nfe.elems().count();
                            nfe.set_attr("count", "", &n.to_string());
                            next
                        }
                    }
                }
            };
            xf.set_attr("numFmtId", "", &id.to_string());
            xf.set_attr("applyNumberFormat", "", "1");
        }
        if let Some(b) = bold {
            let fonts = root.child_mut("fonts").ok_or_else(|| op_err("no fonts"))?;
            let fid: usize = xf.attr("fontId").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut font = fonts
                .elems()
                .filter(|e| e.is("font"))
                .nth(fid)
                .cloned()
                .unwrap_or_else(|| Elem::new(&w("font")));
            font.children
                .retain(|n| !matches!(n, Node::Elem(c) if c.is("b")));
            font.self_closed = false;
            if b {
                font.children.insert(0, Node::Elem(Elem::new(&w("b"))));
            }
            let target = font.clone();
            let found = fonts
                .elems()
                .filter(|e| e.is("font"))
                .position(|e| *e == target);
            let nid = match found {
                Some(i) => i,
                None => {
                    fonts.children.push(Node::Elem(font));
                    let n = fonts.elems().filter(|e| e.is("font")).count();
                    fonts.set_attr("count", "", &n.to_string());
                    n - 1
                }
            };
            xf.set_attr("fontId", "", &nid.to_string());
            xf.set_attr("applyFont", "", "1");
        }
        let xfs = root
            .child_mut("cellXfs")
            .ok_or_else(|| op_err("no cell styles"))?;
        let found = xfs.elems().filter(|e| e.is("xf")).position(|e| *e == xf);
        let idx = match found {
            Some(i) => i,
            None => {
                xfs.children.push(Node::Elem(xf));
                let n = xfs.elems().filter(|e| e.is("xf")).count();
                xfs.set_attr("count", "", &n.to_string());
                n - 1
            }
        };
        self.st.styles_dirty = true;
        Ok(idx)
    }

    fn rename_sheet(&mut self, from: &str, to: &str) -> Result<(), OoxmlError> {
        let names = self.pkg.names();
        if names
            .iter()
            .any(|n| n.contains("pivotCache") || n.contains("pivotTables"))
        {
            return Err(OoxmlError::Unsupported(
                "This workbook has pivot tables, so renaming a sheet is not supported yet.".into(),
            ));
        }
        // The sheet element.
        let root = self
            .st
            .wb
            .root_mut()
            .ok_or_else(|| op_err("the workbook is empty"))?;
        if let Some(sheets) = root.child_mut("sheets") {
            for s in sheets.elems_mut().filter(|s| s.is("sheet")) {
                if s.attr("name").is_some_and(|n| n.eq_ignore_ascii_case(from)) {
                    s.set_attr("name", "", to);
                }
            }
        }
        // Defined names.
        if let Some(dn) = root.child_mut("definedNames") {
            for d in dn.elems_mut() {
                let t = d.deep_text();
                let n = a1::rename_sheet_in_formula(&t, from, to);
                if n != t {
                    d.children = vec![Node::Text(escape_text(&n))];
                    d.self_closed = false;
                }
            }
        }
        self.st.wb_dirty = true;
        for sp in &mut self.st.sheets {
            if sp.name.eq_ignore_ascii_case(from) {
                sp.name = to.to_string();
            }
        }
        // Formulas, validations and conditional formats in every sheet.
        for sp in &mut self.st.sheets {
            let mut changed = false;
            if let Some(root) = sp.xml.root_mut() {
                rewrite_formulas(root, from, to, &mut changed);
            }
            if changed {
                sp.dirty = true;
            }
        }
        // Charts name sheets in their ranges.
        let chart_parts: Vec<String> = names
            .iter()
            .filter(|n| {
                n.starts_with("xl/charts/") && n.ends_with(".xml") && !n.contains("/_rels/")
            })
            .cloned()
            .collect();
        for part in chart_parts {
            let mut x = match self.st.extra.get(&part) {
                Some(x) => x.clone(),
                None => Xml::parse(&self.pkg.read_capped(&part, MAX_XML_BYTES)?)?,
            };
            let mut changed = false;
            if let Some(r) = x.root_mut() {
                rewrite_chart_refs(r, from, to, &mut changed);
            }
            if changed {
                self.st.extra.insert(part, x);
            }
        }
        // The list of sheet names in the document properties.
        if self.pkg.has("docProps/app.xml") {
            let mut x = match self.st.extra.get("docProps/app.xml") {
                Some(x) => x.clone(),
                None => Xml::parse(&self.pkg.read("docProps/app.xml")?)?,
            };
            let mut changed = false;
            if let Some(r) = x.root_mut() {
                rewrite_titles(r, from, to, &mut changed);
            }
            if changed {
                self.st.extra.insert("docProps/app.xml".into(), x);
            }
        }
        Ok(())
    }

    /// Change the workbook to match `new`, given what `old` was when it was opened.
    pub fn apply_view(
        &mut self,
        old: &Workbook,
        new: &Workbook,
        today_days: i32,
    ) -> Result<SheetChanges, OoxmlError> {
        self.ensure_writable()?;
        let ops = crate::sync::sheet_ops(old, new)?;
        if ops.is_empty() {
            if crate::sync::same_workbook(old, new) {
                return Ok(SheetChanges::default());
            }
            return Err(OoxmlError::Unsupported(
                "Some of these changes can't be saved into an Excel file yet. Use Save as Plutos format to keep them."
                    .into(),
            ));
        }
        let backup = self.st.clone();
        let result = (|| {
            let changes = self.apply_inner(&ops, today_days)?;
            let got = self.view()?;
            if !crate::sync::same_after_save(&got, new) {
                return Err(OoxmlError::Unsupported(
                    "Some of these changes can't be saved into an Excel file yet. Use Save as Plutos format to keep them."
                        .into(),
                ));
            }
            Ok(changes)
        })();
        if result.is_err() {
            self.st = backup;
        }
        result
    }

    /// The file as bytes. With no edit this is the file as it was opened, byte for byte.
    pub fn save(&mut self) -> Result<Vec<u8>, OoxmlError> {
        self.ensure_writable()?;
        if self.st.wb_dirty {
            self.pkg.set_xml(&self.main.clone(), &self.st.wb);
        }
        for s in &self.st.sheets {
            if s.dirty {
                self.pkg.set_xml(&s.part, &s.xml);
            }
        }
        if self.st.styles_dirty && self.st.styles.is_some() {
            let part = match self.style_part() {
                Some(p) => p,
                None => self.add_styles_part()?,
            };
            if let Some(x) = &self.st.styles {
                self.pkg.set_xml(&part, x);
            }
        }
        for (part, x) in &self.st.extra {
            self.pkg.set_xml(part, x);
        }
        if self.st.drop_calc_chain {
            self.remove_calc_chain()?;
        }
        self.pkg.to_bytes()
    }

    /// A new styles part beside the workbook part, for a file that had none: its relationship
    /// from the workbook and its content type. Returns the part's name.
    fn add_styles_part(&mut self) -> Result<String, OoxmlError> {
        let dir = self
            .main
            .rsplit_once('/')
            .map_or("", |(d, _)| d)
            .to_string();
        let full = |t: &str| {
            if dir.is_empty() {
                t.to_string()
            } else {
                format!("{dir}/{t}")
            }
        };
        let mut target = "styles.xml".to_string();
        let mut n = 1;
        while self.pkg.has(&full(&target)) {
            target = format!("styles{n}.xml");
            n += 1;
        }
        let part = full(&target);
        let id = next_rel_id(&self.wb_rels);
        let root = self
            .wb_rels
            .root_mut()
            .ok_or_else(|| OoxmlError::Malformed("the workbook has no relationships".into()))?;
        let p = crate::dom::prefix(&root.name).to_string();
        let name = if p.is_empty() {
            "Relationship".to_string()
        } else {
            format!("{p}:Relationship")
        };
        root.children.push(Node::Elem(
            Elem::new(&name)
                .with_attr("Id", &id)
                .with_attr("Type", REL_STYLES)
                .with_attr("Target", &target),
        ));
        self.pkg.set_xml(&rels_name(&self.main), &self.wb_rels);
        add_override(&mut self.pkg, &part, CT_STYLES)?;
        Ok(part)
    }

    fn remove_calc_chain(&mut self) -> Result<(), OoxmlError> {
        let rels = parse_rels(&self.wb_rels);
        let Some(r) = rels
            .iter()
            .find(|r| kind_is(&r.kind, "calcChain") && !r.external)
        else {
            return Ok(());
        };
        let part = resolve(&self.main, &r.target);
        let id = r.id.clone();
        let mut x = self.wb_rels.clone();
        if let Some(root) = x.root_mut() {
            root.children.retain(
                |n| !matches!(n, Node::Elem(e) if e.attr("Id").as_deref() == Some(id.as_str())),
            );
        }
        self.pkg.set_xml(&rels_name(&self.main), &x);
        let mut ct = self.pkg.read_xml("[Content_Types].xml")?;
        let pn = format!("/{part}");
        if let Some(root) = ct.root_mut() {
            root.children.retain(
                |n| !matches!(n, Node::Elem(e) if e.attr("PartName").as_deref() == Some(pn.as_str())),
            );
        }
        self.pkg.set_xml("[Content_Types].xml", &ct);
        self.pkg.remove(&part);
        Ok(())
    }

    pub fn changed_parts(&self) -> Vec<String> {
        self.pkg.changed_parts()
    }
}

fn count_cells(x: &Xml) -> usize {
    x.root()
        .and_then(|r| r.child("sheetData"))
        .map(|d| {
            d.elems()
                .filter(|r| r.is("row"))
                .map(|r| r.elems().filter(|c| c.is("c")).count())
                .sum()
        })
        .unwrap_or(0)
}

fn insert_ordered(parent: &mut Elem, e: Elem, order: &[&str]) {
    let rank = |n: &str| order.iter().position(|o| *o == n).unwrap_or(usize::MAX);
    let mine = rank(e.local());
    let at = parent
        .children
        .iter()
        .position(|n| matches!(n, Node::Elem(c) if rank(c.local()) > mine))
        .unwrap_or(parent.children.len());
    parent.children.insert(at, Node::Elem(e));
}

fn set_cached(c: &mut Elem, v: &Value) {
    let wp = crate::dom::prefix(&c.name).to_string();
    let w = |l: &str| {
        if wp.is_empty() {
            l.to_string()
        } else {
            format!("{wp}:{l}")
        }
    };
    c.children
        .retain(|n| !matches!(n, Node::Elem(e) if e.is("v") || e.is("is")));
    c.remove_attr("t");
    let (t, text): (Option<&str>, Option<String>) = match v {
        Value::Number(n) => (None, Some(num_text(*n))),
        Value::Text(s) => (Some("str"), Some(s.clone())),
        Value::Bool(b) => (Some("b"), Some(if *b { "1" } else { "0" }.into())),
        Value::Error(e) => (Some("e"), Some((*e).to_string())),
        Value::Empty => (Some("str"), Some(String::new())),
    };
    if let Some(t) = t {
        c.set_attr("t", "", t);
    }
    if let Some(text) = text {
        c.children
            .push(Node::Elem(Elem::new(&w("v")).with_text(&text)));
    }
    c.self_closed = false;
}

/// A new cell element for an input, or none for an empty unstyled cell.
fn build_cell(
    w: &dyn Fn(&str) -> String,
    target: &str,
    style: Option<&str>,
    input: &str,
    cached: Option<&Value>,
) -> Option<Elem> {
    let mut c = Elem::new(&w("c"));
    c.attrs.push(("r".into(), target.to_string()));
    if let Some(s) = style {
        c.attrs.push(("s".into(), s.to_string()));
    }
    if input.is_empty() {
        return style.map(|_| c);
    }
    c.self_closed = false;
    if let Some(f) = input.strip_prefix('=') {
        let mut fe = Elem::new(&w("f"));
        fe.self_closed = false;
        fe.children.push(Node::Text(escape_text(&add_xlfn(f))));
        c.children.push(Node::Elem(fe));
        if let Some(v) = cached {
            if !matches!(
                v,
                Value::Error("#NAME?") | Value::Error("#ERROR!") | Value::Empty
            ) {
                set_cached(&mut c, v);
            }
        }
        return Some(c);
    }
    let t = input.trim();
    if !t.is_empty()
        && t == input
        && t.parse::<f64>().is_ok_and(|n| n.is_finite())
        && !t.starts_with('+')
    {
        c.children
            .push(Node::Elem(Elem::new(&w("v")).with_text(input)));
        return Some(c);
    }
    if !input.starts_with('\'')
        && let Some(n) = typed_number(input)
    {
        c.children
            .push(Node::Elem(Elem::new(&w("v")).with_text(&num_text(n))));
        return Some(c);
    }
    if input.eq_ignore_ascii_case("TRUE") || input.eq_ignore_ascii_case("FALSE") {
        c.attrs.push(("t".into(), "b".into()));
        let v = if input.eq_ignore_ascii_case("TRUE") {
            "1"
        } else {
            "0"
        };
        c.children.push(Node::Elem(Elem::new(&w("v")).with_text(v)));
        return Some(c);
    }
    c.attrs.push(("t".into(), "inlineStr".into()));
    let mut te = Elem::new(&w("t"));
    te.attrs.push(("xml:space".into(), "preserve".into()));
    // A leading apostrophe is how text is marked as text; the file holds the text without it.
    te.children.push(Node::Text(escape_text(
        input.strip_prefix('\'').unwrap_or(input),
    )));
    te.self_closed = false;
    let mut is = Elem::new(&w("is"));
    is.self_closed = false;
    is.children.push(Node::Elem(te));
    c.children.push(Node::Elem(is));
    Some(c)
}

fn rewrite_formulas(e: &mut Elem, from: &str, to: &str, changed: &mut bool) {
    if matches!(e.local(), "f" | "formula" | "formula1" | "formula2") {
        let t = e.deep_text();
        let n = a1::rename_sheet_in_formula(&t, from, to);
        if n != t {
            e.children = vec![Node::Text(escape_text(&n))];
            e.self_closed = false;
            *changed = true;
        }
        return;
    }
    for c in e.elems_mut() {
        rewrite_formulas(c, from, to, changed);
    }
}

fn rewrite_chart_refs(e: &mut Elem, from: &str, to: &str, changed: &mut bool) {
    if e.is("f") {
        let t = e.deep_text();
        let n = a1::rename_sheet_in_formula(&t, from, to);
        if n != t {
            e.children = vec![Node::Text(escape_text(&n))];
            e.self_closed = false;
            *changed = true;
        }
        return;
    }
    for c in e.elems_mut() {
        rewrite_chart_refs(c, from, to, changed);
    }
}

fn rewrite_titles(e: &mut Elem, from: &str, to: &str, changed: &mut bool) {
    if e.is("lpstr") && e.deep_text() == from {
        e.children = vec![Node::Text(escape_text(to))];
        e.self_closed = false;
        *changed = true;
        return;
    }
    for c in e.elems_mut() {
        rewrite_titles(c, from, to, changed);
    }
}
