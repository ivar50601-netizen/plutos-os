//! The address bar: is what was typed an address or words to search for, and
//! what to suggest while typing.
//!
//! Suggestions come from this computer's history and bookmarks only. This
//! module has no network path at all: nothing is sent while a person types.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use unicode_normalization::char::is_combining_mark as is_any_mark;
use url::Url;

use crate::bookmarks::Bookmarks;
use crate::history::History;

/// The most suggestions shown under the address bar.
pub const MAX_SUGGESTIONS: usize = 8;

/// What the address bar was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// A web address (`http` or `https`), in its normal form.
    Address(String),
    /// Words to search for.
    Words(String),
}

/// One line under the address bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Suggestion {
    /// A page from history or bookmarks, or the address that was typed.
    Open { url: String, title: String },
    /// Search for the words.
    Search { words: String },
}

/// Reads the address bar's text.
///
/// - `http://` and `https://` addresses open; every other scheme
///   (`javascript:`, `data:`, `file:` and the rest) is searched for as words.
/// - A host without a scheme opens over https (`example.com`), and a local one
///   over http (`localhost:8080`, `127.0.0.1`).
/// - Anything with a space, or that starts with `?`, is words.
pub fn classify(text: &str) -> Input {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('?') {
        return Input::Words(rest.trim().to_string());
    }
    let words = || Input::Words(t.to_string());
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return words();
    }
    if let Some((scheme, _)) = t.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if (scheme == "http" || scheme == "https")
            && let Some(u) = web_url(t)
        {
            return Input::Address(u);
        }
        return words();
    }
    let end = t.find(['/', '?', '#']).unwrap_or(t.len());
    let Some((host, _port)) = split_port(&t[..end]) else {
        return words();
    };
    let scheme = if is_local(host) {
        "http"
    } else if is_domain(host) {
        "https"
    } else {
        return words();
    };
    match web_url(&format!("{scheme}://{t}")) {
        Some(u) => Input::Address(u),
        None => words(),
    }
}

/// The normal form of an http(s) address with a host, or `None`.
fn web_url(s: &str) -> Option<String> {
    let u = Url::parse(s).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(u.to_string())
}

/// `host[:port]` → (host, port). `None` when what follows a colon is not a
/// port (`javascript:alert(1)`), or the port is out of range.
fn split_port(hostport: &str) -> Option<(&str, Option<u16>)> {
    if hostport.starts_with('[') {
        let close = hostport.find(']')?;
        let (host, rest) = hostport.split_at(close + 1);
        return match rest.strip_prefix(':') {
            None if rest.is_empty() => Some((host, None)),
            Some(p) => Some((host, Some(port(p)?))),
            None => None,
        };
    }
    match hostport.split_once(':') {
        None => Some((hostport, None)),
        Some((host, p)) => Some((host, Some(port(p)?))),
    }
}

fn port(p: &str) -> Option<u16> {
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    p.parse().ok()
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u8>().is_ok()
        })
}

fn is_local(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "localhost" || h.ends_with(".localhost") || is_ipv4(&h) || h.starts_with('[')
}

/// A spacing or non-spacing combining mark (Unicode Mn or Mc): a vowel sign or
/// a vowel-cancelling sign. The enclosing marks (Me, a closed set of 13) are
/// marks too, but they don't belong in a name.
fn is_combining_mark(c: char) -> bool {
    const ENCLOSING: [char; 13] = [
        '\u{488}', '\u{489}', '\u{1abe}', '\u{20dd}', '\u{20de}', '\u{20df}', '\u{20e0}',
        '\u{20e2}', '\u{20e3}', '\u{20e4}', '\u{a670}', '\u{a671}', '\u{a672}',
    ];
    is_any_mark(c) && !ENCLOSING.contains(&c)
}

/// A name with a dot and a real top-level label (letters, two or more, or an
/// `xn--` one): `example.com`, `bücher.de`, `हिन्दी.भारत`; not `a.b` or `2.5`.
/// A combining mark (a vowel sign, a vowel-cancelling sign) belongs inside a
/// label or the top-level label, never at the start of one.
fn is_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &&str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && !l.chars().next().is_some_and(is_combining_mark)
            && l.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || c == '-'
                    || (!c.is_ascii() && (c.is_alphanumeric() || is_combining_mark(c)))
            })
    };
    // A trailing dot (`example.com.`) is a full name.
    let labels: Vec<&str> = match labels.split_last() {
        Some((&"", rest)) => rest.to_vec(),
        _ => labels,
    };
    let Some(tld) = labels.last() else {
        return false;
    };
    labels.len() >= 2
        && labels.iter().all(label_ok)
        && (tld.to_ascii_lowercase().starts_with("xn--")
            || (tld.chars().count() >= 2
                && tld.chars().any(char::is_alphabetic)
                && tld
                    .chars()
                    .all(|c| c.is_alphabetic() || is_combining_mark(c))))
}

/// Suggestions from history and bookmarks.
pub struct Omnibox<'a> {
    history: &'a History,
    bookmarks: &'a Bookmarks,
}

impl<'a> Omnibox<'a> {
    pub fn new(history: &'a History, bookmarks: &'a Bookmarks) -> Omnibox<'a> {
        Omnibox { history, bookmarks }
    }

    /// What to show under the address bar for `text`: what was typed first
    /// (the address, or the search), then bookmarks, then history, each page
    /// once; for a typed address, the search for it last.
    pub fn suggest(&self, text: &str) -> Vec<Suggestion> {
        let typed = text.trim();
        if typed.is_empty() {
            return Vec::new();
        }
        let input = classify(typed);
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let needle = match &input {
            Input::Address(url) => {
                seen.insert(url.clone());
                out.push(Suggestion::Open {
                    url: url.clone(),
                    title: String::new(),
                });
                typed.to_string()
            }
            Input::Words(words) => {
                out.push(Suggestion::Search {
                    words: words.clone(),
                });
                words.clone()
            }
        };
        let room = MAX_SUGGESTIONS - 1 - usize::from(matches!(input, Input::Address(_)));
        let pages = self
            .bookmarks
            .matches(&needle, room)
            .into_iter()
            .map(|b| (b.url, b.title))
            .chain(
                self.history
                    .matches(&needle, room)
                    .into_iter()
                    .map(|v| (v.url, v.title)),
            );
        for (url, title) in pages {
            if out.len() > room {
                break;
            }
            if seen.insert(url.clone()) {
                out.push(Suggestion::Open { url, title });
            }
        }
        if matches!(input, Input::Address(_)) {
            out.push(Suggestion::Search {
                words: typed.to_string(),
            });
        }
        out
    }
}
