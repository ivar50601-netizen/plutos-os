//! `.vcf` files for Contacts: vCard 2.1, 3.0 and 4.0 in, 3.0 out.
//!
//! Phones write these files in many ways, so reading is lenient: a line it doesn't understand
//! is kept as an [`Extra`] and written back on export, and a card that can't be read is
//! skipped and counted, never the whole file.

use crate::contacts::{Address, Contact, Extra, Labeled, Name};
use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};

/// What [`read`] found.
#[derive(Debug, Default)]
pub struct Read {
    pub people: Vec<Contact>,
    /// Cards that couldn't be read: cut off before their end, or with nothing in them.
    pub skipped: usize,
}

/// Every card in `bytes`, as new people created at `now`.
pub fn read(bytes: &[u8], now: i64) -> Read {
    let text = decode_file(bytes);
    let lines = unfold(&text);
    let mut out = Read::default();
    let mut card: Option<Vec<Prop>> = None;
    for line in lines {
        let Some(p) = Prop::parse(&line) else {
            continue;
        };
        let is = |name: &str, value: &str| p.name == name && p.value.eq_ignore_ascii_case(value);
        if is("BEGIN", "VCARD") {
            // A card that never ended: count it, and read on from this one.
            if card.replace(Vec::new()).is_some() {
                out.skipped += 1;
            }
        } else if is("END", "VCARD") {
            if let Some(props) = card.take() {
                match to_contact(props, now) {
                    Some(c) => out.people.push(c),
                    None => out.skipped += 1,
                }
            }
        } else if let Some(props) = card.as_mut() {
            props.push(p);
        }
    }
    if card.is_some() {
        out.skipped += 1;
    }
    out
}

/// `people` as one vCard 3.0 file, with CRLF line ends as the standard asks.
pub fn write(people: &[Contact]) -> String {
    let mut out = String::new();
    for c in people {
        write_card(c, &mut out);
    }
    out
}

/// UTF-8 (with or without a byte order mark), else the best guess: old phones and Outlook
/// often wrote Windows-1252 or Shift_JIS.
fn decode_file(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let mut det = EncodingDetector::new(Iso2022JpDetection::Deny);
    det.feed(bytes, true);
    det.guess(None, Utf8Detection::Deny)
        .decode(bytes)
        .0
        .into_owned()
}

/// Joins folded lines. A line that starts with a space or a tab goes on the one before it
/// (RFC 6350 3.2). A quoted-printable value that ends in `=` goes on with the next line,
/// whatever it starts with (vCard 2.1).
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut qp_open = false;
    for raw in text.split(['\n', '\r']) {
        // CRLF gives an empty piece between the two; a blank line ends nothing.
        if raw.is_empty() {
            continue;
        }
        if qp_open && let Some(last) = out.last_mut() {
            last.pop(); // the soft line break's `=`
            last.push_str(raw.trim_start_matches([' ', '\t']));
        } else if raw.starts_with([' ', '\t']) && !out.is_empty() {
            out.last_mut().unwrap().push_str(&raw[1..]);
        } else {
            out.push(raw.to_string());
        }
        let last = out.last().unwrap();
        qp_open = last.ends_with('=') && is_qp(last);
    }
    out
}

fn is_qp(line: &str) -> bool {
    let head = before_colon(line).unwrap_or(line);
    head.to_ascii_uppercase().contains("QUOTED-PRINTABLE")
}

/// The part before the first `:` that isn't inside double quotes.
fn before_colon(line: &str) -> Option<&str> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(&line[..i]),
            _ => {}
        }
    }
    None
}

/// Splits on `sep` outside double quotes.
fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            out.push(&s[start..i]);
            start = i + 1;
        }
    }
    out.push(&s[start..]);
    out
}

/// One content line: `[group.]NAME[;param...]:value`.
#[derive(Debug, Clone)]
struct Prop {
    group: Option<String>,
    name: String,
    params: Vec<(String, Vec<String>)>,
    /// Quoted-printable and character sets decoded; vCard escapes still in.
    value: String,
}

impl Prop {
    fn parse(line: &str) -> Option<Prop> {
        let head = before_colon(line)?;
        let raw_value = &line[head.len() + 1..];
        let mut parts = split_unquoted(head, ';').into_iter();
        let full_name = parts.next()?.trim();
        let (group, name) = match full_name.rsplit_once('.') {
            Some((g, n)) => (Some(g.to_string()), n),
            None => (None, full_name),
        };
        if name.is_empty() {
            return None;
        }
        let mut params: Vec<(String, Vec<String>)> = Vec::new();
        for p in parts {
            let p = p.trim();
            if p.is_empty() {
                continue;
            }
            // vCard 2.1 writes types bare: `TEL;HOME;VOICE:`.
            let (k, v) = p.split_once('=').unwrap_or(("TYPE", p));
            let k = k.trim().to_ascii_uppercase();
            let values: Vec<String> = split_unquoted(v, ',')
                .into_iter()
                .map(|v| v.trim().trim_matches('"').to_string())
                .filter(|v| !v.is_empty())
                .collect();
            match params.iter_mut().find(|(have, _)| *have == k) {
                Some((_, vs)) => vs.extend(values),
                None => params.push((k, values)),
            }
        }
        let mut prop = Prop {
            group,
            name: name.to_ascii_uppercase(),
            params,
            value: raw_value.to_string(),
        };
        if prop.has("ENCODING", "QUOTED-PRINTABLE") {
            let bytes = qp_decode(raw_value);
            prop.value = decode_charset(&bytes, prop.param("CHARSET"))
                .replace("\r\n", "\\n")
                .replace(['\r', '\n'], "\\n");
            // The value is plain text now.
            prop.params
                .retain(|(k, _)| k != "ENCODING" && k != "CHARSET");
        } else {
            prop.params.retain(|(k, _)| k != "CHARSET");
        }
        // 2.1 says BASE64 where 3.0 says b: keep the 3.0 word, as it's written back.
        for (k, vs) in &mut prop.params {
            if k == "ENCODING" {
                for v in vs.iter_mut().filter(|v| v.eq_ignore_ascii_case("BASE64")) {
                    *v = "b".into();
                }
            }
        }
        Some(prop)
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.first())
            .map(String::as_str)
    }

    fn has(&self, key: &str, value: &str) -> bool {
        self.params
            .iter()
            .any(|(k, vs)| k == key && vs.iter().any(|v| v.eq_ignore_ascii_case(value)))
    }

    /// The `TYPE`s in lower case, with 4.0's `PREF=1` as `pref`. `internet` and `voice` say
    /// nothing, so they're left out.
    fn kinds(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (k, vs) in &self.params {
            let add: Vec<String> = match k.as_str() {
                // 4.0 also writes the list quoted, as one value: `TYPE="cell,text"`.
                "TYPE" => vs
                    .iter()
                    .flat_map(|v| v.split(','))
                    .map(|v| v.trim().to_ascii_lowercase())
                    .filter(|v| !v.is_empty())
                    .collect(),
                "PREF" => vec!["pref".into()],
                _ => continue,
            };
            for kind in add {
                if !["internet", "voice", "x400"].contains(&kind.as_str()) && !out.contains(&kind) {
                    out.push(kind);
                }
            }
        }
        out
    }

    fn text(&self) -> String {
        unescape(&self.value)
    }

    fn components(&self) -> Vec<String> {
        split_escaped(&self.value, ';')
            .iter()
            .map(|s| unescape(s))
            .collect()
    }

    fn into_extra(self) -> Extra {
        Extra {
            group: self.group,
            name: self.name,
            params: self.params,
            value: self.value,
        }
    }
}

fn qp_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'='
            && let (Some(hi), Some(lo)) = (hex(b.get(i + 1)), hex(b.get(i + 2)))
        {
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex(b: Option<&u8>) -> Option<u8> {
    (*b? as char).to_digit(16).map(|d| d as u8)
}

fn decode_charset(bytes: &[u8], charset: Option<&str>) -> String {
    let named = charset.and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()));
    match named {
        Some(enc) => enc.decode_without_bom_handling(bytes).0.into_owned(),
        None => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
        },
    }
}

/// Splits on `sep` where it isn't escaped with a backslash; the pieces keep their escapes.
fn split_escaped(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.last_mut().unwrap().push(c);
            if let Some(n) = chars.next() {
                out.last_mut().unwrap().push(n);
            }
        } else if c == sep {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            c => out.push(c),
        }
    }
    out
}

fn labeled(p: &Prop) -> Labeled {
    let mut value = p.text().trim().to_string();
    // 4.0 can write a number as a link: `TEL;VALUE=uri:tel:+1-555-0100`.
    if p.name == "TEL"
        && let Some(rest) = value.strip_prefix("tel:")
    {
        value = rest.to_string();
    }
    if p.name == "EMAIL"
        && let Some(rest) = value.strip_prefix("mailto:")
    {
        value = rest.to_string();
    }
    Labeled {
        value,
        kinds: p.kinds(),
    }
}

fn comp(parts: &[String], i: usize) -> String {
    parts
        .get(i)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// A card's lines as a person, or `None` when there's nothing in it.
fn to_contact(props: Vec<Prop>, now: i64) -> Option<Contact> {
    let mut c = Contact::new(now);
    let mut seen_n = false;
    for p in props {
        match p.name.as_str() {
            "VERSION" | "PRODID" | "REV" => {}
            "FN" if c.display.is_empty() => c.display = p.text().trim().to_string(),
            "N" if !seen_n => {
                seen_n = true;
                let parts = p.components();
                c.name = Name {
                    family: comp(&parts, 0),
                    given: comp(&parts, 1),
                    additional: comp(&parts, 2),
                    prefix: comp(&parts, 3),
                    suffix: comp(&parts, 4),
                };
            }
            "TEL" => {
                let l = labeled(&p);
                if !l.value.is_empty() {
                    c.phones.push(l);
                }
            }
            "EMAIL" => {
                let l = labeled(&p);
                if !l.value.is_empty() {
                    c.emails.push(l);
                }
            }
            "URL" => {
                // A link is a URI, not text: commas in it aren't escapes.
                let value = p.value.trim().replace("\\:", ":").to_string();
                if !value.is_empty() {
                    c.urls.push(Labeled {
                        value,
                        kinds: p.kinds(),
                    });
                }
            }
            "ADR" => {
                let parts = p.components();
                let a = Address {
                    po_box: comp(&parts, 0),
                    extended: comp(&parts, 1),
                    street: comp(&parts, 2),
                    locality: comp(&parts, 3),
                    region: comp(&parts, 4),
                    postal_code: comp(&parts, 5),
                    country: comp(&parts, 6),
                    kinds: p.kinds(),
                };
                if !a.is_empty() {
                    c.addresses.push(a);
                }
            }
            "ORG" if c.org.is_empty() => {
                c.org = p
                    .components()
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .collect();
                while c.org.last().is_some_and(String::is_empty) {
                    c.org.pop();
                }
            }
            "TITLE" if c.title.is_empty() => c.title = p.text().trim().to_string(),
            "BDAY" if c.birthday.is_empty() => c.birthday = p.text().trim().to_string(),
            "NOTE" if c.note.is_empty() => c.note = p.text().trim().to_string(),
            _ => c.extras.push(p.into_extra()),
        }
    }
    (!c.is_empty()).then_some(c)
}

/// Writes `NAME;params:value` and folds it at 75 bytes, never inside a character.
fn line(out: &mut String, head: &str, value: &str) {
    let full = format!("{head}:{value}");
    let mut width = 0;
    for ch in full.chars() {
        let len = ch.len_utf8();
        if width + len > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += len;
    }
    out.push_str("\r\n");
}

fn type_param(kinds: &[String]) -> String {
    let kinds: Vec<String> = kinds
        .iter()
        .map(|k| {
            k.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect::<String>()
        })
        .filter(|k| !k.is_empty())
        .collect();
    if kinds.is_empty() {
        String::new()
    } else {
        format!(";TYPE={}", kinds.join(","))
    }
}

fn param_value(v: &str) -> String {
    let v = v.replace(['"', '\r', '\n'], "");
    if v.contains([':', ';', ',']) {
        format!("\"{v}\"")
    } else {
        v
    }
}

fn write_card(c: &Contact, out: &mut String) {
    out.push_str("BEGIN:VCARD\r\nVERSION:3.0\r\n");
    line(out, "FN", &escape(&c.display_name()));
    let n = &c.name;
    let n_value = [&n.family, &n.given, &n.additional, &n.prefix, &n.suffix]
        .map(|s| escape(s))
        .join(";");
    line(out, "N", &n_value);
    for p in &c.phones {
        line(
            out,
            &format!("TEL{}", type_param(&p.kinds)),
            &escape(&p.value),
        );
    }
    for e in &c.emails {
        line(
            out,
            &format!("EMAIL{}", type_param(&e.kinds)),
            &escape(&e.value),
        );
    }
    for a in &c.addresses {
        let value = [
            &a.po_box,
            &a.extended,
            &a.street,
            &a.locality,
            &a.region,
            &a.postal_code,
            &a.country,
        ]
        .map(|s| escape(s))
        .join(";");
        line(out, &format!("ADR{}", type_param(&a.kinds)), &value);
    }
    if !c.org.is_empty() {
        let value: Vec<String> = c.org.iter().map(|s| escape(s)).collect();
        line(out, "ORG", &value.join(";"));
    }
    for (name, value) in [
        ("TITLE", &c.title),
        ("BDAY", &c.birthday),
        ("NOTE", &c.note),
    ] {
        if !value.trim().is_empty() {
            line(out, name, &escape(value));
        }
    }
    for u in &c.urls {
        line(out, &format!("URL{}", type_param(&u.kinds)), &u.value);
    }
    for x in &c.extras {
        let mut head = String::new();
        if let Some(g) = &x.group {
            head.push_str(g);
            head.push('.');
        }
        head.push_str(&x.name);
        for (k, vs) in &x.params {
            let vs: Vec<String> = vs.iter().map(|v| param_value(v)).collect();
            head.push_str(&format!(";{k}={}", vs.join(",")));
        }
        line(out, &head, &x.value);
    }
    out.push_str("END:VCARD\r\n");
}
