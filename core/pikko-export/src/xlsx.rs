//! Excel export. Formulas are written with the value the engine worked out, so a viewer that
//! never recalculates still shows the right numbers; charts are native chart parts; column
//! widths are kept.

use crate::{CT_CORE, ExportError, Package, core_props, esc, root_rels};
use pikko_calc::{Engine, Value};
use pikko_doc::{
    CellEntry, Chart, ChartKind, NumFmt, Sheet, Workbook, normalize_formula, settle_charts,
};
use std::collections::{BTreeMap, HashMap};

const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// Exactly as the founder specified: crore and lakh grouping, three tiers.
const RUPEE_LAKH: &str =
    "[>=10000000]\"₹\"##\\,##\\,##\\,##0.00;[>=100000]\"₹\"##\\,##\\,##0.00;\"₹\"##,##0.00";
const RUPEE: &str = "\"₹\"#,##0.00";
const DATE: &str = "yyyy\\-mm\\-dd";

const FMT_RUPEE: u32 = 164;
const FMT_RUPEE_LAKH: u32 = 165;
const FMT_DATE: u32 = 166;

fn fmt_id(f: NumFmt) -> u32 {
    match f {
        NumFmt::General => 0,
        NumFmt::Number2 => 2,
        NumFmt::Percent => 10,
        NumFmt::Rupee => FMT_RUPEE,
        NumFmt::RupeeLakh => FMT_RUPEE_LAKH,
        NumFmt::Date => FMT_DATE,
    }
}

fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn cell_ref(row: u32, col: u32) -> String {
    format!("{}{}", col_name(col), row + 1)
}

/// `A1`, `$B$2` to (row, col), both 0-based.
fn parse_cell(s: &str) -> Option<(u32, u32)> {
    let s = s.replace('$', "");
    let letters = s.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    if letters == 0 || letters > 3 {
        return None;
    }
    let col = s[..letters]
        .to_ascii_uppercase()
        .bytes()
        .fold(0u32, |a, b| a * 26 + u32::from(b - b'A') + 1)
        - 1;
    let row: u32 = s[letters..].parse().ok()?;
    if row == 0 {
        return None;
    }
    Some((row - 1, col))
}

struct Area {
    sheet: usize,
    r1: u32,
    c1: u32,
    r2: u32,
    c2: u32,
}

fn parse_area(range: &str, home: usize, names: &[&str]) -> Option<Area> {
    let (sheet, area) = match range.rsplit_once('!') {
        Some((s, a)) => {
            let s = s.trim_matches('\'');
            (names.iter().position(|n| n.eq_ignore_ascii_case(s))?, a)
        }
        None => (home, range),
    };
    let (a, b) = area.split_once(':').unwrap_or((area, area));
    let (r1, c1) = parse_cell(a)?;
    let (r2, c2) = parse_cell(b)?;
    Some(Area {
        sheet,
        r1: r1.min(r2),
        c1: c1.min(c2),
        r2: r1.max(r2),
        c2: c1.max(c2),
    })
}

fn abs_ref(a: &Area, names: &[&str]) -> String {
    let name = names[a.sheet].replace('\'', "''");
    let one = |r: u32, c: u32| format!("${}${}", col_name(c), r + 1);
    if a.r1 == a.r2 && a.c1 == a.c2 {
        format!("'{name}'!{}", one(a.r1, a.c1))
    } else {
        format!("'{name}'!{}:{}", one(a.r1, a.c1), one(a.r2, a.c2))
    }
}

/// Cells of an area, row by row, capped so a mistaken range cannot make a huge part.
fn area_cells(a: &Area) -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    'outer: for r in a.r1..=a.r2 {
        for c in a.c1..=a.c2 {
            if v.len() >= 5000 {
                break 'outer;
            }
            v.push((r, c));
        }
    }
    v
}

/// The strict "plain number" rule (also what the fidelity extractor uses): digits with an
/// optional minus and fraction. Leading zeros and very long digit strings stay text so
/// phone numbers and codes are not damaged.
fn plain_number(s: &str) -> Option<f64> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(f) = frac
        && (f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    if (int.len() > 1 && int.starts_with('0')) || int.len() + frac.map_or(0, str::len) > 15 {
        return None;
    }
    s.parse().ok()
}

/// The number the engine reads in a typed input that is not a plain number (5%, 1,000, +5, a date).
/// Digits with a leading zero stay text (see [`plain_number`]), so only inputs with another
/// character in them are asked.
fn typed_number(engine: &Engine, sheet: usize, row: u32, col: u32, input: &str) -> Option<f64> {
    let digits = input.strip_prefix('-').unwrap_or(input);
    if input.starts_with('\'') || digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    match engine.value(sheet, row, col) {
        Value::Number(n) if n.is_finite() => Some(n),
        _ => None,
    }
}

fn num(n: f64) -> String {
    format!("{n}")
}

/// `CONCAT` needs its `_xlfn.` prefix in the file format; everything else is written as typed.
fn file_formula(input: &str) -> String {
    let norm = normalize_formula(input);
    let f: Vec<char> = norm.strip_prefix('=').unwrap_or(&norm).chars().collect();
    let mut out = String::with_capacity(f.len() + 8);
    let mut i = 0;
    while i < f.len() {
        let c = f[i];
        if c == '"' || c == '\'' {
            out.push(c);
            i += 1;
            while i < f.len() {
                out.push(f[i]);
                if f[i] == c {
                    if f.get(i + 1) == Some(&c) {
                        out.push(c);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        let start_ok =
            i == 0 || !(f[i - 1].is_alphanumeric() || f[i - 1] == '_' || f[i - 1] == '.');
        if start_ok && c.is_ascii_alphabetic() {
            let mut j = i;
            while j < f.len() && (f[j].is_alphanumeric() || f[j] == '_' || f[j] == '.') {
                j += 1;
            }
            let word: String = f[i..j].iter().collect();
            if word == "CONCAT" && f.get(j) == Some(&'(') {
                out.push_str("_xlfn.");
            }
            out.push_str(&word);
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

struct Strings {
    list: Vec<String>,
    index: HashMap<String, usize>,
}

impl Strings {
    fn id(&mut self, s: &str) -> usize {
        if let Some(i) = self.index.get(s) {
            return *i;
        }
        let i = self.list.len();
        self.list.push(s.to_string());
        self.index.insert(s.to_string(), i);
        i
    }
}

struct Styles {
    /// (number format id, bold) to cellXfs index. Index 0 is always the plain default.
    map: BTreeMap<(u32, bool), usize>,
}

impl Styles {
    fn of(&self, c: &CellEntry) -> usize {
        self.map.get(&(fmt_id(c.fmt), c.bold)).copied().unwrap_or(0)
    }
}

fn value_cached(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_finite() => format!("<v>{}</v>", num(*n)),
        Value::Number(_) => String::new(),
        Value::Text(t) => format!("<v>{}</v>", esc(t)),
        Value::Bool(b) => format!("<v>{}</v>", u8::from(*b)),
        Value::Error(e) => format!("<v>{}</v>", esc(e)),
        Value::Empty => String::new(),
    }
}

fn formula_cell(r: &str, s: usize, formula: &str, v: &Value) -> String {
    let t = match v {
        Value::Text(_) => " t=\"str\"",
        Value::Bool(_) => " t=\"b\"",
        Value::Error(_) => " t=\"e\"",
        Value::Number(n) if !n.is_finite() => " t=\"e\"",
        _ => "",
    };
    let st = if s == 0 {
        String::new()
    } else {
        format!(" s=\"{s}\"")
    };
    let cached = match v {
        Value::Number(n) if !n.is_finite() => "<v>#NUM!</v>".to_string(),
        other => value_cached(other),
    };
    format!("<c r=\"{r}\"{st}{t}><f>{}</f>{cached}</c>", esc(formula))
}

fn sheet_xml(
    si: usize,
    sh: &Sheet,
    engine: &Engine,
    strings: &mut Strings,
    styles: &Styles,
    has_drawing: bool,
) -> String {
    // Later entries for the same cell win, like typing over it.
    let mut cells: BTreeMap<(u32, u32), &CellEntry> = BTreeMap::new();
    for c in &sh.cells {
        if !c.input.is_empty() {
            cells.insert((c.row, c.col), c);
        }
    }
    let mut out = format!("<worksheet xmlns=\"{MAIN_NS}\" xmlns:r=\"{REL_NS}\">");
    match (cells.keys().next(), cells.keys().next_back()) {
        (Some(_), Some(_)) => {
            let (r1, r2) = (
                cells.keys().map(|k| k.0).min().unwrap_or(0),
                cells.keys().map(|k| k.0).max().unwrap_or(0),
            );
            let (c1, c2) = (
                cells.keys().map(|k| k.1).min().unwrap_or(0),
                cells.keys().map(|k| k.1).max().unwrap_or(0),
            );
            out.push_str(&format!(
                "<dimension ref=\"{}:{}\"/>",
                cell_ref(r1, c1),
                cell_ref(r2, c2)
            ));
        }
        _ => out.push_str("<dimension ref=\"A1\"/>"),
    }
    out.push_str("<sheetFormatPr defaultRowHeight=\"15\"/>");
    let widths: Vec<String> = sh
        .col_widths
        .iter()
        .enumerate()
        .filter(|(_, w)| **w > 0)
        .map(|(i, w)| {
            format!(
                "<col min=\"{0}\" max=\"{0}\" width=\"{1}\" customWidth=\"1\"/>",
                i + 1,
                (*w).min(255)
            )
        })
        .collect();
    if !widths.is_empty() {
        out.push_str(&format!("<cols>{}</cols>", widths.concat()));
    }
    out.push_str("<sheetData>");
    let mut current: Option<u32> = None;
    for ((row, col), c) in &cells {
        if current != Some(*row) {
            if current.is_some() {
                out.push_str("</row>");
            }
            out.push_str(&format!("<row r=\"{}\">", row + 1));
            current = Some(*row);
        }
        let r = cell_ref(*row, *col);
        let s = styles.of(c);
        let st = if s == 0 {
            String::new()
        } else {
            format!(" s=\"{s}\"")
        };
        if c.input.starts_with('=') {
            let v = engine.value(si, *row, *col);
            out.push_str(&formula_cell(&r, s, &file_formula(&c.input), &v));
        } else if let Some(n) = plain_number(&c.input) {
            out.push_str(&format!("<c r=\"{r}\"{st}><v>{}</v></c>", num(n)));
        } else if let Some(n) = typed_number(engine, si, *row, *col, &c.input) {
            out.push_str(&format!("<c r=\"{r}\"{st}><v>{}</v></c>", num(n)));
        } else {
            // A leading apostrophe only says "this is text"; the file holds the text without it.
            let id = strings.id(c.input.strip_prefix('\'').unwrap_or(&c.input));
            out.push_str(&format!("<c r=\"{r}\"{st} t=\"s\"><v>{id}</v></c>"));
        }
    }
    if current.is_some() {
        out.push_str("</row>");
    }
    out.push_str("</sheetData>");
    out.push_str(
        "<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>",
    );
    if has_drawing {
        out.push_str("<drawing r:id=\"rId1\"/>");
    }
    out.push_str("</worksheet>");
    out
}

fn str_cache(a: &Area, engine: &Engine) -> String {
    let cells = area_cells(a);
    let mut s = format!("<c:strCache><c:ptCount val=\"{}\"/>", cells.len());
    for (i, (r, c)) in cells.iter().enumerate() {
        let t = engine.shown(a.sheet, *r, *c, NumFmt::General);
        s.push_str(&format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(&t)));
    }
    s.push_str("</c:strCache>");
    s
}

fn num_cache(a: &Area, engine: &Engine) -> String {
    let cells = area_cells(a);
    let mut s = format!(
        "<c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>",
        cells.len()
    );
    for (i, (r, c)) in cells.iter().enumerate() {
        if let Value::Number(n) = engine.value(a.sheet, *r, *c)
            && n.is_finite()
        {
            s.push_str(&format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", num(n)));
        }
    }
    s.push_str("</c:numCache>");
    s
}

fn chart_xml(ch: &Chart, home: usize, names: &[&str], engine: &Engine) -> String {
    let mut sers = String::new();
    for (i, se) in ch.series.iter().enumerate() {
        let mut s = format!(
            "<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx><c:v>{}</c:v></c:tx>",
            esc(&se.name)
        );
        if ch.kind == ChartKind::Line {
            s.push_str("<c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/></c:marker>");
        }
        if let Some(l) = se
            .labels
            .as_deref()
            .and_then(|l| parse_area(l, home, names))
        {
            s.push_str(&format!(
                "<c:cat><c:strRef><c:f>{}</c:f>{}</c:strRef></c:cat>",
                esc(&abs_ref(&l, names)),
                str_cache(&l, engine)
            ));
        }
        if let Some(v) = parse_area(&se.values, home, names) {
            s.push_str(&format!(
                "<c:val><c:numRef><c:f>{}</c:f>{}</c:numRef></c:val>",
                esc(&abs_ref(&v, names)),
                num_cache(&v, engine)
            ));
        }
        if ch.kind == ChartKind::Line {
            s.push_str("<c:smooth val=\"0\"/>");
        }
        s.push_str("</c:ser>");
        sers.push_str(&s);
    }
    let plot = match ch.kind {
        ChartKind::Bar => format!(
            "<c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/><c:varyColors val=\"0\"/>{sers}<c:gapWidth val=\"150\"/><c:axId val=\"111111\"/><c:axId val=\"222222\"/></c:barChart>"
        ),
        ChartKind::Line => format!(
            "<c:lineChart><c:grouping val=\"standard\"/><c:varyColors val=\"0\"/>{sers}<c:marker val=\"1\"/><c:axId val=\"111111\"/><c:axId val=\"222222\"/></c:lineChart>"
        ),
        ChartKind::Pie => format!(
            "<c:pieChart><c:varyColors val=\"1\"/>{sers}<c:firstSliceAng val=\"0\"/></c:pieChart>"
        ),
    };
    let axes = if ch.kind == ChartKind::Pie {
        ""
    } else {
        "<c:catAx><c:axId val=\"111111\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/>\
<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/>\
<c:crossAx val=\"222222\"/><c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>\
<c:valAx><c:axId val=\"222222\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"l\"/><c:majorGridlines/>\
<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/>\
<c:crossAx val=\"111111\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"between\"/></c:valAx>"
    };
    let title = if ch.title.is_empty() {
        "<c:autoTitleDeleted val=\"1\"/>".to_string()
    } else {
        format!(
            "<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:rPr lang=\"en-IN\"/><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title><c:autoTitleDeleted val=\"0\"/>",
            esc(&ch.title)
        )
    };
    let legend = if ch.kind == ChartKind::Pie || ch.series.len() > 1 {
        "<c:legend><c:legendPos val=\"r\"/><c:overlay val=\"0\"/></c:legend>"
    } else {
        ""
    };
    format!(
        "<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" \
xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"{REL_NS}\">\
<c:roundedCorners val=\"0\"/><c:chart>{title}<c:plotArea><c:layout/>{plot}{axes}</c:plotArea>{legend}\
<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>"
    )
}

fn drawing_xml(charts: &[Chart]) -> String {
    let mut s = String::from(
        "<xdr:wsDr xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" \
xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">",
    );
    for (i, ch) in charts.iter().enumerate() {
        // The cells it covers on the grid in Sheets.
        let at = ch.spot();
        let (row, col) = (at.row, at.col);
        s.push_str(&format!(
            "<xdr:twoCellAnchor><xdr:from><xdr:col>{col}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>\
<xdr:to><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>\
<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{}\" name=\"Chart {}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>\
<xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm>\
<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\">\
<c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:r=\"{REL_NS}\" r:id=\"rId{}\"/>\
</a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>",
            col + at.cols,
            row + at.rows,
            i + 2,
            i + 1,
            i + 1
        ));
    }
    s.push_str("</xdr:wsDr>");
    s
}

fn styles_xml(styles: &Styles) -> String {
    let mut s = format!(
        "<styleSheet xmlns=\"{MAIN_NS}\"><numFmts count=\"3\">\
<numFmt numFmtId=\"{FMT_RUPEE}\" formatCode=\"{}\"/>\
<numFmt numFmtId=\"{FMT_RUPEE_LAKH}\" formatCode=\"{}\"/>\
<numFmt numFmtId=\"{FMT_DATE}\" formatCode=\"{}\"/></numFmts>\
<fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font>\
<font><b/><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font></fonts>\
<fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
<borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>",
        esc(RUPEE),
        esc(RUPEE_LAKH),
        esc(DATE)
    );
    // Index order follows the map's sorted keys, with the default first.
    let mut ordered: Vec<(&(u32, bool), &usize)> = styles.map.iter().collect();
    ordered.sort_by_key(|(_, i)| **i);
    s.push_str(&format!("<cellXfs count=\"{}\">", ordered.len() + 1));
    s.push_str("<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>");
    for ((nf, bold), _) in ordered {
        s.push_str(&format!(
            "<xf numFmtId=\"{nf}\" fontId=\"{}\" fillId=\"0\" borderId=\"0\" xfId=\"0\"{}{}/>",
            u8::from(*bold),
            if *nf != 0 {
                " applyNumberFormat=\"1\""
            } else {
                ""
            },
            if *bold { " applyFont=\"1\"" } else { "" }
        ));
    }
    s.push_str(
        "</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles><dxfs count=\"0\"/></styleSheet>",
    );
    s
}

pub(crate) fn write(w: &Workbook, today_days: i32) -> Result<Vec<u8>, ExportError> {
    let engine = Engine::new(w, today_days);
    let names: Vec<&str> = w.sheets.iter().map(|s| s.name.as_str()).collect();

    let mut styles = Styles {
        map: BTreeMap::new(),
    };
    for c in w.sheets.iter().flat_map(|s| s.cells.iter()) {
        let key = (fmt_id(c.fmt), c.bold);
        if key != (0, false) {
            styles.map.entry(key).or_insert(0);
        }
    }
    for (i, v) in styles.map.values_mut().enumerate() {
        *v = i + 1;
    }

    let mut strings = Strings {
        list: Vec::new(),
        index: HashMap::new(),
    };
    let mut pkg = Package::new();
    let mut overrides = String::new();
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut chart_no = 0usize;
    let mut drawing_no = 0usize;

    for (si, sh) in w.sheets.iter().enumerate() {
        let mut charts = sh.charts.clone();
        settle_charts(&sh.cells, &mut charts);
        let sheet = sheet_xml(si, sh, &engine, &mut strings, &styles, !charts.is_empty());
        parts.push((format!("xl/worksheets/sheet{}.xml", si + 1), sheet));
        overrides.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
            si + 1
        ));
        if charts.is_empty() {
            continue;
        }
        drawing_no += 1;
        parts.push((
            format!("xl/worksheets/_rels/sheet{}.xml.rels", si + 1),
            format!(
                "<Relationships xmlns=\"{PKG_RELS}\"><Relationship Id=\"rId1\" Type=\"{REL_NS}/drawing\" Target=\"../drawings/drawing{drawing_no}.xml\"/></Relationships>"
            ),
        ));
        parts.push((
            format!("xl/drawings/drawing{drawing_no}.xml"),
            drawing_xml(&charts),
        ));
        overrides.push_str(&format!(
            "<Override PartName=\"/xl/drawings/drawing{drawing_no}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>"
        ));
        let mut drels = format!("<Relationships xmlns=\"{PKG_RELS}\">");
        for (k, ch) in charts.iter().enumerate() {
            chart_no += 1;
            drels.push_str(&format!(
                "<Relationship Id=\"rId{}\" Type=\"{REL_NS}/chart\" Target=\"../charts/chart{chart_no}.xml\"/>",
                k + 1
            ));
            parts.push((
                format!("xl/charts/chart{chart_no}.xml"),
                chart_xml(ch, si, &names, &engine),
            ));
            overrides.push_str(&format!(
                "<Override PartName=\"/xl/charts/chart{chart_no}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/>"
            ));
        }
        drels.push_str("</Relationships>");
        parts.push((
            format!("xl/drawings/_rels/drawing{drawing_no}.xml.rels"),
            drels,
        ));
    }

    let n = w.sheets.len();
    let mut wb = format!(
        "<workbook xmlns=\"{MAIN_NS}\" xmlns:r=\"{REL_NS}\"><bookViews><workbookView/></bookViews><sheets>"
    );
    let mut wbrels = format!("<Relationships xmlns=\"{PKG_RELS}\">");
    for (i, s) in w.sheets.iter().enumerate() {
        wb.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
            esc(&s.name),
            i + 1,
            i + 1
        ));
        wbrels.push_str(&format!(
            "<Relationship Id=\"rId{0}\" Type=\"{REL_NS}/worksheet\" Target=\"worksheets/sheet{0}.xml\"/>",
            i + 1
        ));
    }
    wb.push_str("</sheets><calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>");
    wbrels.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"{REL_NS}/styles\" Target=\"styles.xml\"/>\
<Relationship Id=\"rId{}\" Type=\"{REL_NS}/sharedStrings\" Target=\"sharedStrings.xml\"/></Relationships>",
        n + 1,
        n + 2
    ));

    let mut sst = format!(
        "<sst xmlns=\"{MAIN_NS}\" count=\"{0}\" uniqueCount=\"{0}\">",
        strings.list.len()
    );
    for t in &strings.list {
        sst.push_str(&format!(
            "<si><t xml:space=\"preserve\">{}</t></si>",
            esc(t)
        ));
    }
    sst.push_str("</sst>");

    let content_types = format!(
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>\
<Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/>\
{overrides}{CT_CORE}</Types>"
    );

    pkg.add_xml("[Content_Types].xml", &content_types)?;
    pkg.add_xml("_rels/.rels", &root_rels("xl/workbook.xml"))?;
    pkg.add_xml("docProps/core.xml", &core_props(&w.title))?;
    pkg.add_xml("xl/workbook.xml", &wb)?;
    pkg.add_xml("xl/_rels/workbook.xml.rels", &wbrels)?;
    pkg.add_xml("xl/styles.xml", &styles_xml(&styles))?;
    pkg.add_xml("xl/sharedStrings.xml", &sst)?;
    for (name, xml) in &parts {
        pkg.add_xml(name, xml)?;
    }
    pkg.finish()
}
