//! Calculator engine: expression parser, number formatting, unit conversion, history.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcMode {
    Standard,
    Scientific,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngleMode {
    Degrees,
    Radians,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcError {
    DivideByZero,
    Syntax,
    Domain,
    TooLong,
}

impl CalcError {
    pub fn words(&self) -> &'static str {
        match self {
            CalcError::DivideByZero => "Cannot divide by zero",
            CalcError::Syntax => "That isn't a sum I can read",
            CalcError::Domain => "That has no answer",
            CalcError::TooLong => "That is too long",
        }
    }
}

const MAX_LEN: usize = 200;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Plus,
    Minus,
    Mul,
    Div,
    Pow,
    LParen,
    RParen,
    Bang,
    Percent,
    Ident(String),
}

fn lex(s: &str) -> Result<Vec<Tok>, CalcError> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        match c {
            ' ' | '\t' => i += 1,
            '+' => {
                out.push(Tok::Plus);
                i += 1
            }
            '-' | '−' => {
                out.push(Tok::Minus);
                i += 1
            }
            '*' | '×' => {
                out.push(Tok::Mul);
                i += 1
            }
            '/' | '÷' => {
                out.push(Tok::Div);
                i += 1
            }
            '^' => {
                out.push(Tok::Pow);
                i += 1
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1
            }
            '!' => {
                out.push(Tok::Bang);
                i += 1
            }
            '%' => {
                out.push(Tok::Percent);
                i += 1
            }
            'π' => {
                out.push(Tok::Ident("pi".into()));
                i += 1
            }
            c if c.is_ascii_digit() || c == '.' => {
                let st = i;
                while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                    i += 1;
                }
                let t: String = cs[st..i].iter().collect();
                let v: f64 = t.parse().map_err(|_| CalcError::Syntax)?;
                out.push(Tok::Num(v));
            }
            c if c.is_ascii_alphabetic() => {
                let st = i;
                while i < cs.len() && cs[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let t: String = cs[st..i].iter().collect();
                out.push(Tok::Ident(t.to_ascii_lowercase()));
            }
            _ => return Err(CalcError::Syntax),
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    mode: CalcMode,
    angle: AngleMode,
    depth: usize,
}

/// A parsed value, and whether it ended in a bare `%` (for the Standard-mode rule).
type Val = (f64, bool);

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == Some(t) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Result<f64, CalcError> {
        let (mut l, _) = self.term()?;
        loop {
            let add = if self.eat(&Tok::Plus) {
                true
            } else if self.eat(&Tok::Minus) {
                false
            } else {
                break;
            };
            let (mut r, pct) = self.term()?;
            if pct && self.mode == CalcMode::Standard {
                r *= l;
            }
            l = if add { l + r } else { l - r };
        }
        Ok(l)
    }

    fn term(&mut self) -> Result<Val, CalcError> {
        let (mut l, mut pct) = self.unary()?;
        loop {
            let mul = if self.eat(&Tok::Mul) {
                true
            } else if self.eat(&Tok::Div) {
                false
            } else {
                break;
            };
            let (r, _) = self.unary()?;
            if mul {
                l *= r;
            } else {
                if r == 0.0 {
                    return Err(CalcError::DivideByZero);
                }
                l /= r;
            }
            pct = false;
        }
        Ok((l, pct))
    }

    fn unary(&mut self) -> Result<Val, CalcError> {
        if self.eat(&Tok::Minus) {
            let (v, p) = self.unary()?;
            return Ok((-v, p));
        }
        if self.eat(&Tok::Plus) {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Result<Val, CalcError> {
        let (b, pct) = self.postfix()?;
        if self.eat(&Tok::Pow) {
            self.depth += 1;
            if self.depth > 64 {
                return Err(CalcError::Syntax);
            }
            let (e, _) = self.unary()?;
            self.depth -= 1;
            let v = b.powf(e);
            return Ok((check(v)?, false));
        }
        Ok((b, pct))
    }

    fn postfix(&mut self) -> Result<Val, CalcError> {
        let mut v = self.atom()?;
        let mut pct = false;
        loop {
            if self.eat(&Tok::Bang) {
                v = factorial(v)?;
                pct = false;
            } else if self.eat(&Tok::Percent) {
                v /= 100.0;
                pct = true;
            } else {
                break;
            }
        }
        Ok((v, pct))
    }

    fn atom(&mut self) -> Result<f64, CalcError> {
        match self.toks.get(self.pos).cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                check(n)
            }
            Some(Tok::LParen) => {
                self.pos += 1;
                self.depth += 1;
                if self.depth > 64 {
                    return Err(CalcError::Syntax);
                }
                let v = self.expr()?;
                self.depth -= 1;
                if !self.eat(&Tok::RParen) {
                    return Err(CalcError::Syntax);
                }
                Ok(v)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "pi" => Ok(std::f64::consts::PI),
                    "e" => Ok(std::f64::consts::E),
                    "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "ln" | "log" | "exp"
                    | "sqrt" => {
                        if !self.eat(&Tok::LParen) {
                            return Err(CalcError::Syntax);
                        }
                        self.depth += 1;
                        if self.depth > 64 {
                            return Err(CalcError::Syntax);
                        }
                        let a = self.expr()?;
                        self.depth -= 1;
                        if !self.eat(&Tok::RParen) {
                            return Err(CalcError::Syntax);
                        }
                        self.call(&name, a)
                    }
                    _ => Err(CalcError::Syntax),
                }
            }
            _ => Err(CalcError::Syntax),
        }
    }

    fn call(&self, name: &str, a: f64) -> Result<f64, CalcError> {
        let deg = self.angle == AngleMode::Degrees;
        let to_rad = |x: f64| if deg { x.to_radians() } else { x };
        let from_rad = |x: f64| if deg { x.to_degrees() } else { x };
        if deg && matches!(name, "sin" | "cos" | "tan") {
            return right_angle_or(name, a);
        }
        let v = match name {
            "sin" => to_rad(a).sin(),
            "cos" => to_rad(a).cos(),
            "tan" => to_rad(a).tan(),
            "asin" => from_rad(a.asin()),
            "acos" => from_rad(a.acos()),
            "atan" => from_rad(a.atan()),
            "ln" => a.ln(),
            "log" => a.log10(),
            "exp" => a.exp(),
            "sqrt" => a.sqrt(),
            _ => return Err(CalcError::Syntax),
        };
        check(v)
    }
}

/// `sin`, `cos` or `tan` of an angle in degrees. A multiple of 90 degrees has an
/// exact answer (sin(180) is 0, not the 1.2e-16 that radians leave behind), and
/// tan of 90 or 270 has none. Other angles go through radians as before.
fn right_angle_or(name: &str, deg: f64) -> Result<f64, CalcError> {
    // The angle itself is tested: moving a negative one into 0..360 first
    // would round a tiny one (-1e-14) up to exactly 360.
    if deg % 90.0 == 0.0 {
        let quarter = (deg / 90.0).rem_euclid(4.0) as u8;
        let exact = match (name, quarter) {
            ("sin", 0 | 2) | ("cos", 1 | 3) | ("tan", 0 | 2) => 0.0,
            ("sin", 1) | ("cos", 0) => 1.0,
            ("sin", 3) | ("cos", 2) => -1.0,
            _ => return Err(CalcError::Domain),
        };
        return Ok(exact);
    }
    let r = deg.to_radians();
    check(match name {
        "sin" => r.sin(),
        "cos" => r.cos(),
        _ => r.tan(),
    })
}

/// NaN and infinity have no answer.
fn check(v: f64) -> Result<f64, CalcError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CalcError::Domain)
    }
}

fn factorial(v: f64) -> Result<f64, CalcError> {
    if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
        return Err(CalcError::Domain);
    }
    let mut r = 1.0_f64;
    for i in 2..=(v as u32) {
        r *= f64::from(i);
    }
    check(r)
}

pub fn eval(expr: &str, mode: CalcMode, angle: AngleMode) -> Result<f64, CalcError> {
    if expr.chars().count() > MAX_LEN {
        return Err(CalcError::TooLong);
    }
    let toks = lex(expr)?;
    if toks.is_empty() {
        return Err(CalcError::Syntax);
    }
    let mut p = Parser {
        toks,
        pos: 0,
        mode,
        angle,
        depth: 0,
    };
    let v = p.expr()?;
    if p.pos != p.toks.len() {
        return Err(CalcError::Syntax);
    }
    check(v)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    Western,
    Indian,
}

pub fn grouping_for_locale(lc: &str) -> Grouping {
    const IN: [&str; 10] = [
        "en_IN", "ta_IN", "hi_IN", "te_IN", "kn_IN", "ml_IN", "mr_IN", "bn_IN", "gu_IN", "pa_IN",
    ];
    if IN.iter().any(|p| lc.starts_with(p)) {
        Grouping::Indian
    } else {
        Grouping::Western
    }
}

fn group(int: &str, g: Grouping) -> String {
    let n = int.len();
    let mut out = String::new();
    for (i, ch) in int.chars().enumerate() {
        let rem = n - i;
        if i > 0 {
            let sep = match g {
                Grouping::Western => rem.is_multiple_of(3),
                Grouping::Indian => rem == 3 || (rem > 3 && (rem - 3).is_multiple_of(2)),
            };
            if sep {
                out.push(',');
            }
        }
        out.push(ch);
    }
    out
}

/// 12 significant digits (like `toPrecision(12)`), trailing zeros trimmed, grouped.
/// Non-finite input gives "0"; callers show `CalcError::words` instead.
pub fn format_number(v: f64, g: Grouping) -> String {
    if !v.is_finite() || v == 0.0 {
        return "0".into();
    }
    let neg = v < 0.0;
    let s = format!("{:.11e}", v.abs());
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let sign = if neg { "-" } else { "" };
    if !(-6..12).contains(&exp) {
        let frac = digits[1..].trim_end_matches('0');
        let m = if frac.is_empty() {
            digits[..1].to_string()
        } else {
            format!("{}.{}", &digits[..1], frac)
        };
        let es = if exp >= 0 { "+" } else { "-" };
        return format!("{sign}{m}e{es}{}", exp.abs());
    }
    let (int, frac) = if exp >= 0 {
        let k = exp as usize + 1;
        (digits[..k].to_string(), digits[k..].to_string())
    } else {
        (
            "0".to_string(),
            format!("{}{}", "0".repeat((-exp - 1) as usize), digits),
        )
    };
    let frac = frac.trim_end_matches('0');
    let int = group(&int, g);
    if frac.is_empty() {
        format!("{sign}{int}")
    } else {
        format!("{sign}{int}.{frac}")
    }
}

/// `eval`, then the answer as the person reads it (12 digits, grouped).
pub fn eval_text(
    expr: &str,
    mode: CalcMode,
    angle: AngleMode,
    g: Grouping,
) -> Result<String, CalcError> {
    eval(expr, mode, angle).map(|v| format_number(v, g))
}

/// A number as typed into a conversion field: optional sign, digits, one
/// point; commas (grouping) are ignored. Nothing but spaces is `None`.
fn parse_typed(text: &str) -> Result<Option<f64>, CalcError> {
    let t: String = text.chars().filter(|c| *c != ',' && *c != ' ').collect();
    if t.is_empty() {
        return Ok(None);
    }
    let body = t.strip_prefix('-').unwrap_or(&t);
    let digits = body.chars().filter(char::is_ascii_digit).count();
    let points = body.matches('.').count();
    if digits == 0 || points > 1 || body.chars().any(|c| !(c.is_ascii_digit() || c == '.')) {
        return Err(CalcError::Syntax);
    }
    let v: f64 = t.parse().map_err(|_| CalcError::Syntax)?;
    if v.is_finite() {
        Ok(Some(v))
    } else {
        Err(CalcError::Syntax)
    }
}

/// `convert` on a typed number, with the answer as the person reads it.
/// Nothing typed gives "" (not an error).
pub fn convert_text(
    c: Category,
    from: &str,
    to: &str,
    typed: &str,
    g: Grouping,
) -> Result<String, CalcError> {
    match parse_typed(typed)? {
        None => {
            // Still say if the units are wrong.
            convert(c, from, to, 0.0)?;
            Ok(String::new())
        }
        Some(v) => convert(c, from, to, v).map(|r| format_number(r, g)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Length,
    Mass,
    Temperature,
    Volume,
    Area,
    Speed,
    Data,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unit {
    pub id: &'static str,
    pub label: &'static str,
}

const fn u(id: &'static str, label: &'static str) -> Unit {
    Unit { id, label }
}

static LENGTH: [Unit; 7] = [
    u("mm", "Millimetres"),
    u("cm", "Centimetres"),
    u("m", "Metres"),
    u("km", "Kilometres"),
    u("in", "Inches"),
    u("ft", "Feet"),
    u("mi", "Miles"),
];
static MASS: [Unit; 5] = [
    u("g", "Grams"),
    u("kg", "Kilograms"),
    u("t", "Tonnes"),
    u("oz", "Ounces"),
    u("lb", "Pounds"),
];
static TEMP: [Unit; 3] = [u("C", "Celsius"), u("F", "Fahrenheit"), u("K", "Kelvin")];
static VOLUME: [Unit; 6] = [
    u("ml", "Millilitres"),
    u("l", "Litres"),
    u("m3", "Cubic metres"),
    u("tsp", "Teaspoons"),
    u("cup", "Cups"),
    u("gal", "US gallons"),
];
static AREA: [Unit; 6] = [
    u("cm2", "Square centimetres"),
    u("m2", "Square metres"),
    u("km2", "Square kilometres"),
    u("ft2", "Square feet"),
    u("ac", "Acres"),
    u("ha", "Hectares"),
];
static SPEED: [Unit; 4] = [
    u("m/s", "Metres per second"),
    u("km/h", "Kilometres per hour"),
    u("mph", "Miles per hour"),
    u("kn", "Knots"),
];
static DATA: [Unit; 9] = [
    u("B", "Bytes"),
    u("kB", "Kilobytes"),
    u("MB", "Megabytes"),
    u("GB", "Gigabytes"),
    u("TB", "Terabytes"),
    u("KiB", "Kibibytes"),
    u("MiB", "Mebibytes"),
    u("GiB", "Gibibytes"),
    u("TiB", "Tebibytes"),
];

pub fn units(c: Category) -> &'static [Unit] {
    match c {
        Category::Length => &LENGTH,
        Category::Mass => &MASS,
        Category::Temperature => &TEMP,
        Category::Volume => &VOLUME,
        Category::Area => &AREA,
        Category::Speed => &SPEED,
        Category::Data => &DATA,
    }
}

/// (id, factor to the category's base unit).
fn factors(c: Category) -> &'static [(&'static str, f64)] {
    match c {
        Category::Length => &[
            ("mm", 0.001),
            ("cm", 0.01),
            ("m", 1.0),
            ("km", 1000.0),
            ("in", 0.0254),
            ("ft", 0.3048),
            ("mi", 1609.344),
        ],
        Category::Mass => &[
            ("g", 0.001),
            ("kg", 1.0),
            ("t", 1000.0),
            ("oz", 0.028_349_523_125),
            ("lb", 0.453_592_37),
        ],
        Category::Temperature => &[],
        Category::Volume => &[
            ("ml", 0.001),
            ("l", 1.0),
            ("m3", 1000.0),
            ("tsp", 0.004_928_921_593_75),
            ("cup", 0.236_588_236_5),
            ("gal", 3.785_411_784),
        ],
        Category::Area => &[
            ("cm2", 0.0001),
            ("m2", 1.0),
            ("km2", 1e6),
            ("ft2", 0.092_903_04),
            ("ac", 4_046.856_422_4),
            ("ha", 10_000.0),
        ],
        Category::Speed => &[
            ("m/s", 1.0),
            ("km/h", 1.0 / 3.6),
            ("mph", 0.447_04),
            ("kn", 1852.0 / 3600.0),
        ],
        Category::Data => &[
            ("B", 1.0),
            ("kB", 1e3),
            ("MB", 1e6),
            ("GB", 1e9),
            ("TB", 1e12),
            ("KiB", 1024.0),
            ("MiB", 1_048_576.0),
            ("GiB", 1_073_741_824.0),
            ("TiB", 1_099_511_627_776.0),
        ],
    }
}

pub fn convert(c: Category, from: &str, to: &str, v: f64) -> Result<f64, CalcError> {
    if c == Category::Temperature {
        let kelvin = match from {
            "C" => v + 273.15,
            "F" => (v - 32.0) * 5.0 / 9.0 + 273.15,
            "K" => v,
            _ => return Err(CalcError::Syntax),
        };
        let r = match to {
            "C" => kelvin - 273.15,
            "F" => (kelvin - 273.15) * 9.0 / 5.0 + 32.0,
            "K" => kelvin,
            _ => return Err(CalcError::Syntax),
        };
        // Round away binary noise from the K round trip (e.g. 211.99999999999997).
        return Ok((r * 1e9).round() / 1e9);
    }
    let f = factors(c);
    let find = |id: &str| f.iter().find(|(n, _)| *n == id).map(|(_, x)| *x);
    let (a, b) = (
        find(from).ok_or(CalcError::Syntax)?,
        find(to).ok_or(CalcError::Syntax)?,
    );
    check(v * a / b)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub expr: String,
    pub result: String,
}

#[derive(Clone, Debug)]
pub struct History {
    cap: usize,
    rows: Vec<HistoryRow>,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        Self {
            cap: 30,
            rows: Vec::new(),
        }
    }

    /// A history read back from saved rows (newest first, as `rows` gives
    /// them), kept to the cap.
    pub fn from_rows(mut rows: Vec<HistoryRow>) -> Self {
        let mut h = Self::new();
        rows.truncate(h.cap);
        h.rows = rows;
        h
    }

    pub fn clear(&mut self) {
        self.rows.clear();
    }

    pub fn push(&mut self, expr: &str, result: &str) {
        self.rows.insert(
            0,
            HistoryRow {
                expr: expr.into(),
                result: result.into(),
            },
        );
        self.rows.truncate(self.cap);
    }

    /// Newest first.
    pub fn rows(&self) -> &[HistoryRow] {
        &self.rows
    }
}
