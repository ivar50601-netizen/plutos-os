//! Podcasts: reading show feeds and lists of shows, the shows someone follows, and when to check
//! them. No network here: the host fetches what [`library::Library::due`] asks for and hands the
//! answer to [`library::Library::refreshed`].

pub mod feed;
pub mod library;
pub mod opml;
pub mod refresh;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// The longest feed or list read. The host should stop downloading well before this.
pub const MAX_XML_BYTES: usize = 64 << 20;
/// The longest description kept, in characters.
pub const MAX_TEXT: usize = 20_000;
/// The most of a text with tags that is looked at, in bytes.
const MAX_SOURCE: usize = 1 << 20;
/// The most attributes of a tag, and names of namespaces in use at one place. `roxmltree` compares
/// or copies all of them again and again.
const MAX_NAMES: usize = 64;
/// The longest title kept, in characters.
pub const MAX_TITLE: usize = 500;

/// Text without accents, in lower case and with single spaces, for searching.
pub fn fold(s: &str) -> String {
    let lower: String = s
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A feed's address in one form: `http` or `https` only, the scheme and host in lower case,
/// without a `#fragment`. The `feed:`, `itpc:` and `pcast:` forms some pages link to become
/// `http`. Anything else is `None`.
pub fn normalise_url(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 2048 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let mut s = s.to_string();
    for (from, to) in [
        ("feed://", "http://"),
        ("itpc://", "http://"),
        ("pcast://", "http://"),
        ("podcast://", "http://"),
        ("feed:", ""),
    ] {
        if s.get(..from.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(from))
        {
            s = format!("{to}{}", &s[from.len()..]);
            break;
        }
    }
    let (scheme, rest) = s.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or_default();
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let host = match host.rsplit_once('@') {
        Some((user, h)) => format!("{user}@{}", h.to_ascii_lowercase()),
        None => host.to_ascii_lowercase(),
    };
    if host.is_empty() || host.ends_with('@') {
        return None;
    }
    Some(format!("{scheme}://{host}{path}"))
}

/// A date as feeds write it, as seconds since 1970: RFC 822 (`Tue, 03 Jun 2025 08:00:00 GMT`,
/// with the slips feeds make: a wrong weekday, two-digit years, no seconds, zone names), RFC 3339,
/// or a plain ISO date. A zone it doesn't know counts as UTC.
pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let t = if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        d.timestamp()
    } else if let Ok(d) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        d.and_utc().timestamp()
    } else if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        d.and_hms_opt(0, 0, 0)?.and_utc().timestamp()
    } else {
        rfc822(s)?
    };
    // 1970 to 2200: anything else is a mistake in the feed.
    (0..=7_258_118_400).contains(&t).then_some(t)
}

fn rfc822(s: &str) -> Option<i64> {
    // The weekday is often wrong, so it's ignored.
    let s = match s.find(',') {
        Some(i) if i < 12 => &s[i + 1..],
        _ => s,
    };
    let mut t = s.split_whitespace();
    let day: u32 = t.next()?.parse().ok()?;
    let month = month(t.next()?)?;
    let y = t.next()?;
    let mut year: i32 = y.parse().ok()?;
    if y.len() == 2 {
        year += if year >= 70 { 1900 } else { 2000 };
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let (mut h, mut m, mut sec) = (0, 0, 0);
    let mut zone = None;
    if let Some(time) = t.next() {
        let mut parts = time.split(':');
        h = parts.next()?.parse().ok()?;
        m = parts.next()?.parse().ok()?;
        if let Some(x) = parts.next() {
            sec = x.split('.').next()?.parse().ok()?;
        }
        zone = t.next();
    }
    let local = date.and_hms_opt(h, m, sec)?.and_utc().timestamp();
    Some(local - zone.map_or(0, offset))
}

fn month(s: &str) -> Option<u32> {
    let s = s.get(..3)?.to_ascii_lowercase();
    let i = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|m| *m == s)?;
    Some(i as u32 + 1)
}

/// A zone as seconds east of UTC: `+0530`, `-05:00`, `GMT+0100`, or a common abbreviation.
fn offset(z: &str) -> i64 {
    let z = z.trim_start_matches("GMT").trim_start_matches("UTC");
    if let Some(sign) = z.chars().next().filter(|c| *c == '+' || *c == '-') {
        let digits: String = z[1..].chars().filter(char::is_ascii_digit).collect();
        let (h, m) = match digits.len() {
            1 | 2 => (digits.parse().unwrap_or(0), 0),
            4 => (
                digits[..2].parse().unwrap_or(0),
                digits[2..].parse().unwrap_or(0),
            ),
            _ => return 0,
        };
        let secs: i64 = if h <= 14 && m < 60 {
            h * 3600 + m * 60
        } else {
            0
        };
        return if sign == '-' { -secs } else { secs };
    }
    let hours = match z.to_ascii_uppercase().as_str() {
        "EST" | "CDT" => -5,
        "EDT" => -4,
        "CST" | "MDT" => -6,
        "MST" | "PDT" => -7,
        "PST" => -8,
        "BST" | "CET" | "WEST" => 1,
        "CEST" | "EET" => 2,
        "EEST" => 3,
        "JST" => 9,
        "AEST" => 10,
        "AEDT" => 11,
        _ => 0,
    };
    hours * 3600
}

/// Plain text from what a feed calls a description: HTML tags removed (never shown), paragraphs
/// and line breaks kept as new lines, entities decoded, at most [`MAX_TEXT`] characters. Text
/// without tags keeps its own line breaks.
pub fn plain_text(s: &str) -> String {
    plain(s, None)
}

/// Tags that only style or wrap text. A title is plain text, so these are the only tags taken
/// out of one; anything else in angle brackets ("The <video> element") is part of the title.
const STYLE_TAGS: &[&str] = &[
    "a", "abbr", "b", "big", "br", "cite", "code", "div", "em", "font", "i", "img", "mark", "p",
    "q", "s", "small", "span", "strike", "strong", "sub", "sup", "u",
];

fn plain(s: &str, only: Option<&[&str]>) -> String {
    let s = &s[..s.floor_char_boundary(MAX_SOURCE)];
    let html = has_tags(s);
    let mut out = String::new();
    let mut rest = s;
    // The next one, found once and not again for every "<" before it.
    let mut close = s.find('>');
    while let Some(i) = rest.find('<').filter(|_| html) {
        push_text(&mut out, &rest[..i], true);
        rest = &rest[i..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |j| &after[j + 3..]);
            continue;
        }
        let here = s.len() - rest.len();
        if close.is_some_and(|c| c < here) {
            close = rest.find('>').map(|j| here + j);
        }
        let Some(end) = close.map(|c| c - here) else {
            push_text(&mut out, rest, true);
            rest = "";
            break;
        };
        let tag = &rest[1..end];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let kept = only.is_some_and(|tags| !tags.contains(&name.as_str()));
        if kept || (name.is_empty() && !closing && !tag.starts_with('!')) {
            // "a < b" is text.
            push_text(&mut out, "<", true);
            rest = &rest[1..];
            continue;
        }
        rest = &rest[end + 1..];
        if !closing && (name == "script" || name == "style") {
            let close = format!("</{name}");
            rest = find_ci(rest, &close)
                .and_then(|j| rest[j..].find('>').map(|k| &rest[j + k + 1..]))
                .unwrap_or("");
            continue;
        }
        match name.as_str() {
            "br" | "tr" => out.push('\n'),
            "li" if !closing => out.push_str("\n• "),
            "p" | "div" | "ul" | "ol" | "blockquote" | "table" | "pre" | "hr" | "h1" | "h2"
            | "h3" | "h4" | "h5" | "h6" => out.push_str("\n\n"),
            _ => {}
        }
    }
    push_text(&mut out, rest, html);
    tidy(&out)
}

/// Plain text on one line, for titles: like [`plain_text`], but only tags that style text
/// ([`STYLE_TAGS`]) are taken out.
pub fn plain_line(s: &str) -> String {
    let t = plain(s, Some(STYLE_TAGS));
    let one = t.split_whitespace().collect::<Vec<_>>().join(" ");
    one.chars().take(MAX_TITLE).collect()
}

fn has_tags(s: &str) -> bool {
    s.match_indices('<').any(|(i, _)| {
        s[i + 1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!')
    })
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    hay.char_indices().map(|(i, _)| i).find(|&i| {
        hay.get(i..i + needle.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(needle))
    })
}

fn push_text(out: &mut String, text: &str, collapse: bool) {
    let decoded = decode_entities(text);
    for c in decoded.chars() {
        if collapse && c.is_whitespace() {
            if !out.ends_with([' ', '\n']) && !out.is_empty() {
                out.push(' ');
            }
        } else if c == '\u{a0}' {
            out.push(' ');
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
}

/// Each line trimmed, at most one empty line in a row, nothing around the whole.
fn tidy(s: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in s.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        let line = line.trim_matches(|c: char| c == ' ' || c == '\t');
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    match out.char_indices().nth(MAX_TEXT) {
        Some((i, _)) => out[..i].to_string(),
        None => out,
    }
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..]
            .char_indices()
            .take(32)
            .find(|(_, c)| *c == ';')
            .map(|(j, _)| j + 1);
        let decoded = end.and_then(|e| entity(&rest[1..e]).map(|c| (c, e)));
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let n = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return Some(
            char::from_u32(n)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}'),
        );
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "middot" => '·',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "euro" => '€',
        "pound" => '£',
        "eacute" => 'é',
        "egrave" => 'è',
        "aacute" => 'á',
        "agrave" => 'à',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "ccedil" => 'ç',
        "ntilde" => 'ñ',
        "auml" => 'ä',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "szlig" => 'ß',
        _ => return None,
    })
}

/// The text of an XML file: the encoding from its byte order mark or declaration (UTF-8 when
/// there's neither, Windows-1252 when "UTF-8" turns out not to be), with an external `DOCTYPE`
/// line removed. A `DOCTYPE` that defines entities is left in, and the parser refuses it.
pub(crate) fn xml_text(bytes: &[u8]) -> String {
    let declared = declared_encoding(bytes).unwrap_or(UTF_8);
    let (text, used, errors) = declared.decode(bytes);
    let text = if errors && used == UTF_8 {
        WINDOWS_1252.decode(bytes).0
    } else {
        text
    };
    let mut text = text.into_owned();
    // Only near the top, and never cutting a character in two.
    let head = (0..=text.len().min(4096))
        .rev()
        .find(|k| text.is_char_boundary(*k))
        .unwrap_or(0);
    if let Some(i) = find_ci(&text[..head], "<!DOCTYPE")
        && let Some(j) = text[i..].find('>')
        && !text[i..i + j].contains('[')
    {
        text.replace_range(i..=i + j, "");
    }
    text
}

fn declared_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = &bytes[..bytes.len().min(512)];
    let head = match std::str::from_utf8(head) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&head[..e.valid_up_to()]).ok()?,
    };
    let decl = head.strip_prefix('\u{feff}').unwrap_or(head);
    let decl = &decl[..decl.find("?>")?];
    let i = decl.find("encoding")?;
    let after = decl[i + 8..].trim_start().strip_prefix('=')?.trim_start();
    let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let label = &after[1..][..after[1..].find(quote)?];
    let enc = Encoding::for_label(label.as_bytes())?;
    // A file that says UTF-16 but reads as ASCII has no byte order mark; it's really UTF-8.
    (enc != UTF_16LE && enc != UTF_16BE).then_some(enc)
}

/// How many attributes a tag has, how many of them name a namespace, and where it ends.
fn tag(s: &[u8]) -> Option<(usize, usize, usize)> {
    let (mut values, mut names, mut i) = (0, 0, 0);
    loop {
        match s.get(i)? {
            b'>' => return Some((values, names, i)),
            q @ (b'"' | b'\'') => {
                i += 1 + s[i + 1..].iter().position(|c| c == q)?;
                values += 1;
            }
            b'x' if s[i..].starts_with(b"xmlns") => names += 1,
            _ => {}
        }
        i += 1;
    }
}

/// Whether no tag has, or is inside, more than [`MAX_NAMES`]. What isn't XML is left to the parser.
fn few_names(text: &str) -> bool {
    let s = text.as_bytes();
    let mut around = Vec::new();
    let mut used = 0;
    let mut i = 0;
    while let Some(j) = s[i..].iter().position(|c| *c == b'<') {
        i += j;
        let skip = [
            ("<!--", "-->"),
            ("<![CDATA[", "]]>"),
            ("<?", "?>"),
            ("<!", ">"),
            ("</", ">"),
        ];
        if let Some((start, end)) = skip.iter().find(|(p, _)| s[i..].starts_with(p.as_bytes())) {
            if *start == "</" {
                used -= around.pop().unwrap_or(0);
            }
            let after = i + start.len();
            // Between characters: both ends are ASCII.
            let Some(end_at) = text[after..].find(end) else {
                return true;
            };
            i = after + end_at + end.len();
            continue;
        }
        let Some((values, names, end)) = tag(&s[i..]) else {
            return true;
        };
        if values > MAX_NAMES || used + names > MAX_NAMES {
            return false;
        }
        if s[i + end - 1] != b'/' {
            around.push(names);
            used += names;
        }
        i += end + 1;
    }
    true
}

pub(crate) fn parse_xml(text: &str) -> Option<roxmltree::Document<'_>> {
    if !few_names(text) {
        return None;
    }
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4_000_000,
            ..Default::default()
        },
    )
    .ok()
}

/// An attribute by name, ignoring case (`xmlUrl`, `xmlurl`, `XMLURL`).
pub(crate) fn attr<'a>(n: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes()
        .find(|a| a.name().eq_ignore_ascii_case(name))
        .map(|a| a.value())
}

/// All the text inside an element, including CDATA and the text of child elements.
pub(crate) fn inner_text(n: roxmltree::Node) -> String {
    n.descendants()
        .filter(|d| d.is_text())
        .filter_map(|d| d.text())
        .collect()
}
