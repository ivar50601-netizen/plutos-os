//! OPML: the list of shows other podcast apps import and export.

use super::{MAX_TITLE, MAX_XML_BYTES, attr, normalise_url, parse_xml, xml_text};

/// The most shows read from one list.
pub const MAX_SHOWS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outline {
    pub url: String,
    pub title: Option<String>,
    /// The folder the show was in, when the app that wrote the list had folders.
    pub folder: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub shows: Vec<Outline>,
    /// Entries with an address that isn't a web address, or the same show twice.
    pub skipped: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpmlError {
    TooBig,
    NotOpml,
}

impl std::fmt::Display for OpmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            OpmlError::TooBig => "This list is too big to read.",
            OpmlError::NotOpml => "This file isn't a list of podcasts (OPML).",
        })
    }
}

impl std::error::Error for OpmlError {}

pub fn read(bytes: &[u8]) -> Result<Read, OpmlError> {
    if bytes.len() > MAX_XML_BYTES {
        return Err(OpmlError::TooBig);
    }
    let text = xml_text(bytes);
    let doc = parse_xml(&text).ok_or(OpmlError::NotOpml)?;
    let root = doc.root_element();
    if !root.tag_name().name().eq_ignore_ascii_case("opml") {
        return Err(OpmlError::NotOpml);
    }
    let mut out = Read::default();
    let mut seen = std::collections::HashSet::new();
    for n in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("outline"))
    {
        let raw = attr(n, "xmlUrl").or_else(|| {
            let kind = attr(n, "type").unwrap_or_default();
            ["rss", "link"]
                .iter()
                .any(|k| kind.eq_ignore_ascii_case(k))
                .then(|| attr(n, "url"))
                .flatten()
        });
        let Some(raw) = raw else { continue };
        let Some(url) = normalise_url(raw) else {
            out.skipped += 1;
            continue;
        };
        if !seen.insert(url.clone()) || out.shows.len() >= MAX_SHOWS {
            out.skipped += 1;
            continue;
        }
        let folder = n
            .ancestors()
            .skip(1)
            .find(|a| {
                a.is_element()
                    && a.tag_name().name().eq_ignore_ascii_case("outline")
                    && attr(*a, "xmlUrl").is_none()
            })
            .and_then(name_of);
        out.shows.push(Outline {
            url,
            title: name_of(n),
            folder,
        });
    }
    Ok(out)
}

fn name_of(n: roxmltree::Node) -> Option<String> {
    [attr(n, "title"), attr(n, "text")]
        .into_iter()
        .flatten()
        // Names in a list are plain text, not HTML.
        .map(|t| {
            let one = t.split_whitespace().collect::<Vec<_>>().join(" ");
            one.chars()
                .filter(|c| !c.is_control())
                .take(MAX_TITLE)
                .collect::<String>()
        })
        .find(|t| !t.is_empty())
}

/// A list of shows, as `(title, address)`, in OPML 2.0.
pub fn write(title: &str, shows: &[(String, String)]) -> String {
    let mut out =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n");
    out.push_str(&format!(
        "  <head>\n    <title>{}</title>\n  </head>\n  <body>\n",
        escape(title)
    ));
    for (name, url) in shows {
        out.push_str(&format!(
            "    <outline type=\"rss\" text=\"{0}\" title=\"{0}\" xmlUrl=\"{1}\"/>\n",
            escape(name),
            escape(url)
        ));
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}
