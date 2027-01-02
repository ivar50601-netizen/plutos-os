//! The command bar's calculator (design 9.2.8): arithmetic with `%` and
//! `% of`, units (length, mass, temperature, data size), `days until
//! <date>`, and `<time> <place> in <place>`. Anything else is not a
//! calculation, so it never shows an answer. Nothing here is evaluated as
//! code: input goes through a small parser of its own, and everything is
//! computed on the device. **Ruling:** no currency until agentd publishes
//! rates.

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike};
use chrono_tz::Tz;

/// The longest input looked at, in bytes.
pub const MAX_INPUT: usize = 200;

/// The answer to `input` as the command bar shows it (and copies it), or
/// `None` when it isn't a calculation. `now` is the moment "today" and
/// "this year" are read from.
pub fn evaluate(input: &str, now: DateTime<Local>) -> Option<String> {
    let s = input.trim();
    if s.is_empty() || s.len() > MAX_INPUT {
        return None;
    }
    let lower = s.to_lowercase();
    if let Some(rest) = lower.strip_prefix("days until ") {
        return days_until(rest.trim(), now.date_naive());
    }
    convert_units(&lower)
        .or_else(|| time_in_place(&lower, now))
        .or_else(|| arithmetic(&lower))
}

// ----------------------------------------------------------- numbers

/// The most decimals an answer is shown with, and the significant digits of
/// a very small one.
const MOST_DECIMALS: usize = 10;

/// `x` with at most `decimals` decimals, trailing zeros dropped; `None`
/// when it isn't a finite number. A number that isn't 0 is never shown as
/// 0: one under a millionth is in scientific form (`1e-11`), as a very
/// large one is, and one that `decimals` would round to 0 gets up to
/// [`MOST_DECIMALS`].
fn show(x: f64, decimals: usize) -> Option<String> {
    if !x.is_finite() {
        return None;
    }
    if x.abs() >= 1e15 {
        return Some(format!("{x:e}"));
    }
    if x != 0.0 && x.abs() < 1e-6 {
        // Rounded to ten significant digits, so 0.00001*0.000001 is 1e-11,
        // not 1.0000000000000001e-11.
        let s = format!("{x:.prec$e}", prec = MOST_DECIMALS - 1);
        let (digits, exp) = s.split_once('e')?;
        let digits = digits.trim_end_matches('0').trim_end_matches('.');
        return Some(format!("{digits}e{exp}"));
    }
    let fixed = |decimals: usize| {
        let mut s = format!("{x:.decimals$}");
        if s.contains('.') {
            s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
        }
        if s == "-0" {
            s = "0".to_owned();
        }
        s
    };
    let s = fixed(decimals);
    if s == "0" && x != 0.0 {
        return Some(fixed(MOST_DECIMALS.max(decimals)));
    }
    Some(s)
}

// -------------------------------------------------------- arithmetic

/// The significant digits a sum keeps, counted from its larger operand:
/// what an `f64` holds, less one for the rounding of binary fractions.
const SUM_DIGITS: i32 = 15;

/// The largest whole number below which every whole `f64` is exact (2^53).
const EXACT_WHOLE: f64 = 9_007_199_254_740_992.0;

/// `a + b` without the rounding noise of binary fractions: without this
/// `0.1 + 0.2 - 0.3` is about 5.6e-17, not 0, and `1.000001 - 1` is
/// 9.99999999917733e-7, not 0.000001. Whole numbers an `f64` holds exactly
/// are added exactly. Otherwise the sum is rounded to [`SUM_DIGITS`] digits
/// of the larger operand, or to the decimals the operands have, when they
/// have more (`1234567890.123456 - 1234567890` is 0.123456), up to one
/// digit more than that.
fn sum(a: f64, b: f64) -> f64 {
    let v = a + b;
    let big = a.abs().max(b.abs());
    if v == 0.0 || !v.is_finite() || big == 0.0 {
        return v;
    }
    let whole = |x: f64| x.fract() == 0.0 && x.abs() < EXACT_WHOLE;
    if whole(a) && whole(b) && whole(v) {
        return v;
    }
    let digits = big.log10().floor() as i32;
    let fewest = SUM_DIGITS - 1 - digits;
    let most = fewest + 1;
    let typed = decimals(a, most).max(decimals(b, most));
    round_to(v, fewest.max(typed.min(most)))
}

/// The decimals `x` has, as it was typed: the fewest that give it back to
/// within its own rounding (0.30000000000000004 has 1), at most `most`.
fn decimals(x: f64, most: i32) -> i32 {
    if x == 0.0 || most <= 0 || most > 300 {
        return 0;
    }
    (0..most)
        .find(|&d| (round_to(x, d) - x).abs() <= 1e-15 * x.abs())
        .unwrap_or(most)
}

/// `v` rounded to `places` decimals (a negative number of them rounds to
/// tens, hundreds…); `v` itself when that can't be done in an `f64`.
fn round_to(v: f64, places: i32) -> f64 {
    if !(-300..=300).contains(&places) {
        return v;
    }
    let scale = 10f64.powi(places.abs());
    let r = if places >= 0 {
        (v * scale).round() / scale
    } else {
        (v / scale).round() * scale
    };
    if r.is_finite() { r } else { v }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok {
    Num(f64),
    Plus,
    Minus,
    Times,
    Divide,
    Power,
    Percent,
    Of,
    Open,
    Close,
}

fn tokens(s: &str) -> Option<Vec<Tok>> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' => {}
            '0'..='9' | '.' => {
                let start = i;
                while i + 1 < chars.len() && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '.')
                {
                    i += 1;
                }
                let text: String = chars[start..=i].iter().collect();
                out.push(Tok::Num(text.parse().ok()?));
            }
            '+' => out.push(Tok::Plus),
            '-' | '−' => out.push(Tok::Minus),
            '*' | '×' => out.push(Tok::Times),
            '/' | '÷' => out.push(Tok::Divide),
            '^' => out.push(Tok::Power),
            '%' => out.push(Tok::Percent),
            '(' => out.push(Tok::Open),
            ')' => out.push(Tok::Close),
            'o' if chars.get(i + 1) == Some(&'f') => {
                out.push(Tok::Of);
                i += 1;
            }
            _ => return None,
        }
        i += 1;
    }
    Some(out)
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
    /// Operators seen: a bare number is not a calculation.
    ops: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<Tok> {
        self.toks.get(self.at).copied()
    }

    fn eat(&mut self, t: Tok) -> bool {
        if self.peek() == Some(t) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// expr := term (('+' | '-') term)*
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat(Tok::Plus) {
                self.ops += 1;
                let t = self.term()?;
                v = sum(v, t);
            } else if self.eat(Tok::Minus) {
                self.ops += 1;
                let t = self.term()?;
                v = sum(v, -t);
            } else {
                return Some(v);
            }
        }
    }

    /// term := unary (('*' | '/' | 'of') unary)*
    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat(Tok::Times) || self.eat(Tok::Of) {
                self.ops += 1;
                v *= self.unary()?;
            } else if self.eat(Tok::Divide) {
                self.ops += 1;
                v /= self.unary()?;
            } else {
                return Some(v);
            }
        }
    }

    /// unary := ('-' | '+') unary | power
    fn unary(&mut self) -> Option<f64> {
        if self.eat(Tok::Minus) {
            return Some(-self.unary()?);
        }
        if self.eat(Tok::Plus) {
            return self.unary();
        }
        self.power()
    }

    /// power := postfix ('^' unary)?   (right to left)
    fn power(&mut self) -> Option<f64> {
        let base = self.postfix()?;
        if self.eat(Tok::Power) {
            self.ops += 1;
            let exp = self.unary()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    /// postfix := primary '%'*
    fn postfix(&mut self) -> Option<f64> {
        let mut v = self.primary()?;
        while self.eat(Tok::Percent) {
            self.ops += 1;
            v /= 100.0;
        }
        Some(v)
    }

    /// primary := number | '(' expr ')'
    fn primary(&mut self) -> Option<f64> {
        match self.peek()? {
            Tok::Num(n) => {
                self.at += 1;
                Some(n)
            }
            Tok::Open => {
                self.at += 1;
                self.depth += 1;
                if self.depth > 32 {
                    return None;
                }
                let v = self.expr()?;
                self.depth -= 1;
                self.eat(Tok::Close).then_some(v)
            }
            _ => None,
        }
    }
}

fn arithmetic(s: &str) -> Option<String> {
    let toks = tokens(s)?;
    let mut p = Parser {
        toks,
        at: 0,
        ops: 0,
        depth: 0,
    };
    let v = p.expr()?;
    if p.at != p.toks.len() || p.ops == 0 {
        return None;
    }
    show(v, MOST_DECIMALS)
}

// -------------------------------------------------------------- units

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dim {
    Length,
    Mass,
    Temperature,
    Data,
}

struct Unit {
    names: &'static [&'static str],
    dim: Dim,
    /// How many of the dimension's base unit (metre, gram, byte) one is;
    /// unused for temperatures.
    factor: f64,
    one: &'static str,
    many: &'static str,
}

const fn unit(
    names: &'static [&'static str],
    dim: Dim,
    factor: f64,
    one: &'static str,
    many: &'static str,
) -> Unit {
    Unit {
        names,
        dim,
        factor,
        one,
        many,
    }
}

const UNITS: &[Unit] = &[
    unit(
        &[
            "mm",
            "millimeter",
            "millimeters",
            "millimetre",
            "millimetres",
        ],
        Dim::Length,
        0.001,
        "mm",
        "mm",
    ),
    unit(
        &[
            "cm",
            "centimeter",
            "centimeters",
            "centimetre",
            "centimetres",
        ],
        Dim::Length,
        0.01,
        "cm",
        "cm",
    ),
    unit(
        &["m", "meter", "meters", "metre", "metres"],
        Dim::Length,
        1.0,
        "m",
        "m",
    ),
    unit(
        &["km", "kilometer", "kilometers", "kilometre", "kilometres"],
        Dim::Length,
        1000.0,
        "km",
        "km",
    ),
    unit(
        &["in", "inch", "inches"],
        Dim::Length,
        0.0254,
        "inch",
        "inches",
    ),
    unit(&["ft", "foot", "feet"], Dim::Length, 0.3048, "foot", "feet"),
    unit(
        &["yd", "yard", "yards"],
        Dim::Length,
        0.9144,
        "yard",
        "yards",
    ),
    unit(
        &["mi", "mile", "miles"],
        Dim::Length,
        1609.344,
        "mile",
        "miles",
    ),
    unit(
        &["mg", "milligram", "milligrams"],
        Dim::Mass,
        0.001,
        "mg",
        "mg",
    ),
    unit(&["g", "gram", "grams"], Dim::Mass, 1.0, "g", "g"),
    unit(
        &["kg", "kilo", "kilos", "kilogram", "kilograms"],
        Dim::Mass,
        1000.0,
        "kg",
        "kg",
    ),
    unit(&["t", "tonne", "tonnes"], Dim::Mass, 1_000_000.0, "t", "t"),
    unit(
        &["oz", "ounce", "ounces"],
        Dim::Mass,
        28.349_523_125,
        "oz",
        "oz",
    ),
    unit(
        &["lb", "lbs", "pound", "pounds"],
        Dim::Mass,
        453.592_37,
        "lb",
        "lb",
    ),
    unit(
        &["st", "stone", "stones"],
        Dim::Mass,
        6_350.293_18,
        "st",
        "st",
    ),
    unit(
        &["c", "°c", "celsius", "degc"],
        Dim::Temperature,
        0.0,
        "°C",
        "°C",
    ),
    unit(
        &["f", "°f", "fahrenheit", "degf"],
        Dim::Temperature,
        0.0,
        "°F",
        "°F",
    ),
    unit(&["k", "kelvin"], Dim::Temperature, 0.0, "K", "K"),
    unit(&["b", "byte", "bytes"], Dim::Data, 1.0, "B", "B"),
    unit(&["kb", "kilobyte", "kilobytes"], Dim::Data, 1e3, "KB", "KB"),
    unit(&["mb", "megabyte", "megabytes"], Dim::Data, 1e6, "MB", "MB"),
    unit(&["gb", "gigabyte", "gigabytes"], Dim::Data, 1e9, "GB", "GB"),
    unit(
        &["tb", "terabyte", "terabytes"],
        Dim::Data,
        1e12,
        "TB",
        "TB",
    ),
    unit(
        &["kib", "kibibyte", "kibibytes"],
        Dim::Data,
        1024.0,
        "KiB",
        "KiB",
    ),
    unit(
        &["mib", "mebibyte", "mebibytes"],
        Dim::Data,
        1_048_576.0,
        "MiB",
        "MiB",
    ),
    unit(
        &["gib", "gibibyte", "gibibytes"],
        Dim::Data,
        1_073_741_824.0,
        "GiB",
        "GiB",
    ),
    unit(
        &["tib", "tebibyte", "tebibytes"],
        Dim::Data,
        1_099_511_627_776.0,
        "TiB",
        "TiB",
    ),
];

fn find_unit(name: &str) -> Option<&'static Unit> {
    let name = name.trim();
    UNITS.iter().find(|u| u.names.contains(&name))
}

/// The last " in " or " to " in `s`: (before, after).
fn split_target(s: &str) -> Option<(&str, &str)> {
    let at = [" in ", " to "]
        .iter()
        .filter_map(|sep| s.rfind(sep).map(|i| (i, sep.len())))
        .max_by_key(|(i, _)| *i)?;
    Some((&s[..at.0], &s[at.0 + at.1..]))
}

/// A number and what follows it ("5 km", "5km", "-3.5 c").
fn number_and_rest(s: &str) -> Option<(f64, &str)> {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+'))))
        .map_or(s.len(), |(i, _)| i);
    let n: f64 = s[..end].parse().ok()?;
    Some((n, s[end..].trim()))
}

fn to_kelvin(v: f64, u: &Unit) -> f64 {
    match u.one {
        "°C" => v + 273.15,
        "°F" => (v - 32.0) * 5.0 / 9.0 + 273.15,
        _ => v,
    }
}

fn from_kelvin(k: f64, u: &Unit) -> f64 {
    match u.one {
        "°C" => k - 273.15,
        "°F" => (k - 273.15) * 9.0 / 5.0 + 32.0,
        _ => k,
    }
}

fn convert_units(s: &str) -> Option<String> {
    let (from, to) = split_target(s)?;
    let (n, from_unit) = number_and_rest(from)?;
    let a = find_unit(from_unit)?;
    let b = find_unit(to)?;
    if a.dim != b.dim {
        return None;
    }
    let v = if a.dim == Dim::Temperature {
        from_kelvin(to_kelvin(n, a), b)
    } else {
        n * a.factor / b.factor
    };
    let shown = show(v, 2)?;
    let name = if shown == "1" { b.one } else { b.many };
    Some(format!("{shown} {name}"))
}

// ------------------------------------------------------- days until

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn month(word: &str) -> Option<u32> {
    let w = word.trim_end_matches(['.', ',']);
    if w.len() < 3 {
        return None;
    }
    let i = MONTHS.iter().position(|m| w.starts_with(m))?;
    // "january", "sept": a month's name or a short form of it, nothing else.
    const FULL: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    FULL[i].starts_with(w).then_some(i as u32 + 1)
}

fn day(word: &str) -> Option<u32> {
    let w = word
        .trim_end_matches(',')
        .trim_end_matches("st")
        .trim_end_matches("nd")
        .trim_end_matches("rd")
        .trim_end_matches("th");
    (!w.is_empty() && w.len() <= 2 && w.bytes().all(|b| b.is_ascii_digit()))
        .then(|| w.parse().ok())
        .flatten()
}

fn year(word: &str) -> Option<i32> {
    (word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
}

/// The date `s` names, from `today`: "14 jan", "jan 14", "14 january
/// 2027", "jan 14, 2027", "2027-01-14". Without a year, the next one to
/// come (today counts).
fn parse_date(s: &str, today: NaiveDate) -> Option<NaiveDate> {
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d);
    }
    let words: Vec<&str> = s.split_whitespace().collect();
    let (d, m, y) = match words.as_slice() {
        [a, b] => match (day(a), month(b)) {
            (Some(d), Some(m)) => (d, m, None),
            _ => (day(b)?, month(a)?, None),
        },
        [a, b, c] => {
            let y = year(c)?;
            match (day(a), month(b)) {
                (Some(d), Some(m)) => (d, m, Some(y)),
                _ => (day(b)?, month(a)?, Some(y)),
            }
        }
        _ => return None,
    };
    match y {
        Some(y) => NaiveDate::from_ymd_opt(y, m, d),
        None => {
            let this = NaiveDate::from_ymd_opt(today.year(), m, d);
            match this {
                Some(date) if date >= today => Some(date),
                // Gone this year (or 29 February in a short year): the next.
                _ => (1..=8).find_map(|k| NaiveDate::from_ymd_opt(today.year() + k, m, d)),
            }
        }
    }
}

fn days_until(s: &str, today: NaiveDate) -> Option<String> {
    let date = parse_date(s, today)?;
    match (date - today).num_days() {
        n if n < 0 => None,
        0 => Some("Today".to_owned()),
        1 => Some("1 day".to_owned()),
        n => Some(format!("{n} days")),
    }
}

// --------------------------------------------------- times elsewhere

/// Time zones by the abbreviations people type.
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("ist", "Asia/Kolkata"),
    ("gmt", "Etc/GMT"),
    ("utc", "UTC"),
    ("bst", "Europe/London"),
    ("cet", "Europe/Paris"),
    ("cest", "Europe/Paris"),
    ("eet", "Europe/Athens"),
    ("msk", "Europe/Moscow"),
    ("est", "America/New_York"),
    ("edt", "America/New_York"),
    ("cst", "America/Chicago"),
    ("cdt", "America/Chicago"),
    ("mst", "America/Denver"),
    ("mdt", "America/Denver"),
    ("pst", "America/Los_Angeles"),
    ("pdt", "America/Los_Angeles"),
    ("jst", "Asia/Tokyo"),
    ("kst", "Asia/Seoul"),
    ("sgt", "Asia/Singapore"),
    ("hkt", "Asia/Hong_Kong"),
    ("pkt", "Asia/Karachi"),
    ("gst", "Asia/Dubai"),
    ("aest", "Australia/Sydney"),
    ("aedt", "Australia/Sydney"),
    ("nzst", "Pacific/Auckland"),
    ("nzdt", "Pacific/Auckland"),
    ("sast", "Africa/Johannesburg"),
];

/// Cities that aren't the name of a time zone themselves.
const CITIES: &[(&str, &str)] = &[
    ("chennai", "Asia/Kolkata"),
    ("madras", "Asia/Kolkata"),
    ("mumbai", "Asia/Kolkata"),
    ("bombay", "Asia/Kolkata"),
    ("delhi", "Asia/Kolkata"),
    ("new delhi", "Asia/Kolkata"),
    ("bangalore", "Asia/Kolkata"),
    ("bengaluru", "Asia/Kolkata"),
    ("hyderabad", "Asia/Kolkata"),
    ("coimbatore", "Asia/Kolkata"),
    ("madurai", "Asia/Kolkata"),
    ("pune", "Asia/Kolkata"),
    ("india", "Asia/Kolkata"),
    ("san francisco", "America/Los_Angeles"),
    ("seattle", "America/Los_Angeles"),
    ("boston", "America/New_York"),
    ("washington", "America/New_York"),
    ("miami", "America/New_York"),
    ("beijing", "Asia/Shanghai"),
    ("abu dhabi", "Asia/Dubai"),
    ("munich", "Europe/Berlin"),
    ("frankfurt", "Europe/Berlin"),
    ("milan", "Europe/Rome"),
    ("barcelona", "Europe/Madrid"),
    ("geneva", "Europe/Zurich"),
    ("kyoto", "Asia/Tokyo"),
    ("osaka", "Asia/Tokyo"),
    ("melbourne", "Australia/Melbourne"),
];

/// The time zone a place names: an abbreviation, a city, or a time zone's
/// own name ("Europe/London", or its last part: "london", "new york").
fn zone(place: &str) -> Option<Tz> {
    let place = place.trim();
    if place.is_empty() || place.len() > 40 {
        return None;
    }
    let by_table = |table: &[(&str, &str)]| {
        table
            .iter()
            .find(|(k, _)| *k == place)
            .and_then(|(_, v)| v.parse::<Tz>().ok())
    };
    by_table(ABBREVIATIONS)
        .or_else(|| by_table(CITIES))
        .or_else(|| {
            chrono_tz::TZ_VARIANTS.iter().copied().find(|tz| {
                let name = tz.name().to_lowercase();
                let last = name
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .replace('_', " ");
                name == place || (name.contains('/') && last == place)
            })
        })
}

/// "10", "10am", "10:30", "10:30pm" with an optional following "am"/"pm":
/// (hour, minute, words used).
fn clock(words: &[&str]) -> Option<(u32, u32, usize)> {
    let first = *words.first()?;
    let (body, mut half) = match first.strip_suffix("am") {
        Some(b) => (b, Some(false)),
        None => match first.strip_suffix("pm") {
            Some(b) => (b, Some(true)),
            None => (first, None),
        },
    };
    let mut used = 1;
    if half.is_none() {
        match words.get(1) {
            Some(&"am") | Some(&"a.m.") => {
                half = Some(false);
                used = 2;
            }
            Some(&"pm") | Some(&"p.m.") => {
                half = Some(true);
                used = 2;
            }
            _ => {}
        }
    }
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h, m),
        None => (body, "0"),
    };
    let digits = |s: &str| !s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) {
        return None;
    }
    let (mut h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    if m > 59 {
        return None;
    }
    match half {
        Some(pm) => {
            if !(1..=12).contains(&h) {
                return None;
            }
            h = (h % 12) + if pm { 12 } else { 0 };
        }
        None if h > 23 => return None,
        None => {}
    }
    Some((h, m, used))
}

fn time_in_place(s: &str, now: DateTime<Local>) -> Option<String> {
    let (from, to) = s.rsplit_once(" in ")?;
    let words: Vec<&str> = from.split_whitespace().collect();
    let (h, m, used) = clock(&words)?;
    let src = zone(&words[used..].join(" "))?;
    let dst = zone(to)?;
    let date = now.with_timezone(&src).date_naive();
    let there = src
        .from_local_datetime(&date.and_hms_opt(h, m, 0)?)
        .earliest()?;
    let here = there.with_timezone(&dst);
    let when = match (here.date_naive() - date).num_days() {
        1 => " tomorrow",
        -1 => " yesterday",
        _ => "",
    };
    let (pm, hour) = here.hour12();
    Some(format!(
        "{hour}:{:02} {} {}{when}",
        here.minute(),
        if pm { "pm" } else { "am" },
        here.format("%Z")
    ))
}

/// [`evaluate`] now.
pub fn evaluate_now(input: &str) -> Option<String> {
    evaluate(input, Local::now())
}
