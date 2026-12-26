//! Pikko spreadsheet formula engine: a small wrapper around `ironcalc_base`.
//!
//! Rules the wrapper adds on top of the engine:
//! - only functions in [`SUPPORTED`] ever reach the engine (checked with `pikko-doc`'s validator);
//! - `TODAY()` reads the date injected at construction, never the clock;
//! - a formula that would make a cycle is refused and the cell keeps its old input.
//!
//! Rows and columns are 0-based, like `pikko_doc::CellEntry`.

use ironcalc_base::Model;
use ironcalc_base::types::CellType;
use pikko_doc::{DocError, NumFmt, Workbook, normalize_formula, validate_cell_input};
use std::collections::HashMap;

/// A re-export of the one function list, never a copy.
pub const SUPPORTED: &[&str] = pikko_doc::ALLOWED_FUNCTIONS;

/// Days between 1899-12-30 (spreadsheet day 0) and 1970-01-01.
const SERIAL_OFFSET: i32 = 25_569;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    pub sheet: usize,
    pub row: u32,
    pub col: u32,
    pub shown: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalcError {
    Cycle,
    BadFormula(String),
    Unsupported(String),
}

type Key = (usize, u32, u32);

pub struct Engine {
    model: Model<'static>,
    today_days: i32,
    /// Every non-empty cell's input, as the person typed it (for reverting and diffing).
    inputs: HashMap<Key, String>,
    /// Formulas the validator refused at load; they read as an error value.
    rejected: HashMap<Key, &'static str>,
    sheets: usize,
}

const ERRORS: &[&str] = &[
    "#REF!", "#NAME?", "#VALUE!", "#DIV/0!", "#N/A", "#NUM!", "#ERROR!", "#NIMPL!", "#SPILL!",
    "#CALC!", "#CIRC!", "#NULL!",
];

fn static_error(s: &str) -> &'static str {
    ERRORS
        .iter()
        .copied()
        .find(|e| *e == s)
        .unwrap_or("#ERROR!")
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.'
}

/// Replace `TODAY()` (outside string literals and quoted sheet names) by the serial number.
fn inject_today(formula: &str, serial: i32) -> String {
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::with_capacity(formula.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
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
        let word_start = i == 0 || !is_word_char(chars[i - 1]);
        if word_start && c.is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && is_word_char(chars[j]) {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            if word.eq_ignore_ascii_case("TODAY") {
                let mut k = j;
                let skip = |k: &mut usize| {
                    while *k < chars.len() && chars[*k].is_whitespace() {
                        *k += 1;
                    }
                };
                skip(&mut k);
                if chars.get(k) == Some(&'(') {
                    k += 1;
                    skip(&mut k);
                    if chars.get(k) == Some(&')') {
                        out.push_str(&format!("({serial})"));
                        i = k + 1;
                        continue;
                    }
                }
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

fn doc_error(e: DocError) -> CalcError {
    if let DocError::Refused(msg) = &e
        && let Some(rest) = msg.strip_prefix("a formula uses ")
        && let Some(name) = rest.strip_suffix(", which is not supported")
    {
        return CalcError::Unsupported(name.to_string());
    }
    CalcError::BadFormula(e.to_string())
}

impl Engine {
    /// Build an engine from a workbook. `today_days` is days since 1970-01-01.
    /// Cells whose formula the validator refuses read as an error value.
    pub fn new(wb: &Workbook, today_days: i32) -> Engine {
        let mut model = Model::new_empty("pikko", "en", "UTC", "en").expect("engine starts");
        for (i, s) in wb.sheets.iter().enumerate() {
            if i > 0 {
                model.new_sheet();
            }
            let _ = model.rename_sheet_by_index(i as u32, &s.name);
        }
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        let mut e = Engine {
            model,
            today_days,
            inputs: HashMap::new(),
            rejected: HashMap::new(),
            sheets: wb.sheets.len().max(1),
        };
        for (si, s) in wb.sheets.iter().enumerate() {
            for c in &s.cells {
                let key = (si, c.row, c.col);
                match validate_cell_input(&c.input, &names) {
                    Ok(()) => {
                        if e.put(key, &c.input).is_ok() {
                            e.inputs.insert(key, c.input.clone());
                        }
                    }
                    Err(err) => {
                        let tag = match doc_error(err) {
                            CalcError::Unsupported(_) => "#NAME?",
                            _ => "#ERROR!",
                        };
                        e.rejected.insert(key, tag);
                    }
                }
            }
        }
        e.model.evaluate();
        e
    }

    fn put(&mut self, (s, r, c): Key, input: &str) -> Result<(), CalcError> {
        if s >= self.sheets || r >= i32::MAX as u32 - 1 || c >= i32::MAX as u32 - 1 {
            return Err(CalcError::BadFormula("that cell does not exist".into()));
        }
        let text = if input.starts_with('=') {
            inject_today(&normalize_formula(input), self.today_days + SERIAL_OFFSET)
        } else {
            input.to_string()
        };
        self.model
            .set_user_input(s as u32, r as i32 + 1, c as i32 + 1, text)
            .map_err(CalcError::BadFormula)
    }

    fn sheet_names(&self) -> Vec<String> {
        (0..self.sheets)
            .map(|i| {
                self.model
                    .workbook
                    .worksheet(i as u32)
                    .map(|w| w.get_name())
                    .unwrap_or_default()
            })
            .collect()
    }

    fn snapshot(&self) -> HashMap<Key, Value> {
        self.inputs
            .iter()
            .filter(|(_, v)| v.starts_with('='))
            .map(|(k, _)| (*k, self.value(k.0, k.1, k.2)))
            .collect()
    }

    /// Set one cell. Returns the cell itself and every cell whose value changed because of it.
    pub fn set(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        input: &str,
    ) -> Result<Vec<Changed>, CalcError> {
        let names = self.sheet_names();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        validate_cell_input(input, &name_refs).map_err(doc_error)?;
        let key = (sheet, row, col);
        let before = self.snapshot();
        let old_input = self.inputs.get(&key).cloned();
        let old_rejected = self.rejected.remove(&key);
        self.put(key, input)?;
        self.model.evaluate();
        if input.starts_with('=') && matches!(self.value(sheet, row, col), Value::Error("#CIRC!")) {
            // Refuse the edit and put everything back.
            let _ = self.put(key, old_input.as_deref().unwrap_or(""));
            self.model.evaluate();
            if let Some(t) = old_rejected {
                self.rejected.insert(key, t);
            }
            return Err(CalcError::Cycle);
        }
        if input.is_empty() {
            self.inputs.remove(&key);
        } else {
            self.inputs.insert(key, input.to_string());
        }
        let mut changed = vec![self.changed(key)];
        let mut others: Vec<Key> = self
            .snapshot()
            .into_iter()
            .filter(|(k, v)| *k != key && before.get(k) != Some(v))
            .map(|(k, _)| k)
            .collect();
        others.sort();
        changed.extend(others.into_iter().map(|k| self.changed(k)));
        Ok(changed)
    }

    fn changed(&self, (sheet, row, col): Key) -> Changed {
        Changed {
            sheet,
            row,
            col,
            shown: self.shown(sheet, row, col, self.fmt_of(sheet, row, col)),
            value: self.value(sheet, row, col),
        }
    }

    /// The display format is the caller's; the engine reports General for changed cells.
    fn fmt_of(&self, _sheet: usize, _row: u32, _col: u32) -> NumFmt {
        NumFmt::General
    }

    pub fn value(&self, sheet: usize, row: u32, col: u32) -> Value {
        if let Some(e) = self.rejected.get(&(sheet, row, col)) {
            return Value::Error(e);
        }
        if sheet >= self.sheets || row >= i32::MAX as u32 - 1 || col >= i32::MAX as u32 - 1 {
            return Value::Empty;
        }
        let (s, r, c) = (sheet as u32, row as i32 + 1, col as i32 + 1);
        let Ok(v) = self.model.get_cell_value_by_index(s, r, c) else {
            return Value::Empty;
        };
        use ironcalc_base::cell::CellValue;
        match v {
            CellValue::None => Value::Empty,
            CellValue::Number(n) => Value::Number(n),
            CellValue::Boolean(b) => Value::Bool(b),
            CellValue::String(t) => {
                if matches!(self.model.get_cell_type(s, r, c), Ok(CellType::ErrorValue)) {
                    Value::Error(static_error(&t))
                } else {
                    Value::Text(t)
                }
            }
        }
    }

    pub fn shown(&self, sheet: usize, row: u32, col: u32, fmt: NumFmt) -> String {
        match self.value(sheet, row, col) {
            Value::Empty => String::new(),
            Value::Text(t) => t,
            Value::Bool(b) => if b { "TRUE" } else { "FALSE" }.to_string(),
            Value::Error(e) => e.to_string(),
            Value::Number(n) => format_number(n, fmt),
        }
    }
}

fn general(n: f64) -> String {
    if !n.is_finite() {
        return "#NUM!".into();
    }
    let rounded: f64 = format!("{n:.14e}").parse().unwrap_or(n);
    let r = if rounded == 0.0 { 0.0 } else { rounded };
    format!("{r}")
}

fn fixed2(abs: f64) -> String {
    // 1.005 * 100 is 100.49999999999999 in binary, so rounding it directly gives
    // 1.00. Cut the float noise at 12 decimals first, so halves round up as ROUND does.
    let cents: f64 = format!("{:.12}", abs * 100.0)
        .parse()
        .unwrap_or(abs * 100.0);
    format!("{:.2}", cents.round() / 100.0)
}

fn group(int_part: &str, lakh: bool) -> String {
    let d: Vec<char> = int_part.chars().collect();
    if d.len() <= 3 {
        return int_part.to_string();
    }
    let (head, tail) = d.split_at(d.len() - 3);
    let step = if lakh { 2 } else { 3 };
    let mut groups: Vec<String> = vec![];
    let mut end = head.len();
    while end > 0 {
        let start = end.saturating_sub(step);
        groups.push(head[start..end].iter().collect());
        end = start;
    }
    groups.reverse();
    format!("{},{}", groups.join(","), tail.iter().collect::<String>())
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_number(n: f64, fmt: NumFmt) -> String {
    if !n.is_finite() {
        return "#NUM!".into();
    }
    // The sign is kept when the shown digits are not all zero. Percent shows
    // the number times 100, so the test has to use that value.
    let shown = if fmt == NumFmt::Percent {
        n.abs() * 100.0
    } else {
        n.abs()
    };
    let sign = if n < 0.0 && (shown * 100.0).round() > 0.0 {
        "-"
    } else {
        ""
    };
    match fmt {
        NumFmt::General => general(n),
        NumFmt::Number2 => format!("{sign}{}", fixed2(n.abs())),
        NumFmt::Percent => format!("{sign}{}%", fixed2(shown)),
        NumFmt::Rupee | NumFmt::RupeeLakh => {
            let s = fixed2(n.abs());
            let (int_part, frac) = s.split_once('.').unwrap_or((&s, "00"));
            format!(
                "{sign}₹{}.{frac}",
                group(int_part, fmt == NumFmt::RupeeLakh)
            )
        }
        NumFmt::Date => {
            let (y, m, d) = civil_from_days(n.floor() as i64 - SERIAL_OFFSET as i64);
            format!("{y:04}-{m:02}-{d:02}")
        }
    }
}
