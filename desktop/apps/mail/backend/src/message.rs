//! A mail, read: its headers, its plain text, and its HTML made safe to
//! show. Pictures from the internet never load: their addresses are taken
//! out and counted. Links keep only their words and a number; the page
//! shows the real address before anything opens it.
//!
//! The page never parses a mail's HTML. It gets the cleaned mail as a tree
//! ([`MailNode`]) of a few formatting elements and text, and draws it with
//! its own elements, so text from a mail only ever reaches the page as text.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use mail_parser::{Address, MessageParser, MimeHeaders, PartType};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One mail in a folder's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailSummary {
    pub uid: u32,
    /// The sender's name, or their address when there is no name.
    pub from: String,
    pub from_address: String,
    pub subject: String,
    /// Seconds since 1970 (UTC); 0 when the mail has no date.
    #[ts(type = "number")]
    pub date: i64,
    pub seen: bool,
}

/// An attachment's name and size. Saving them comes in a later slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailAttachment {
    pub name: String,
    #[ts(type = "number")]
    pub size: u64,
}

/// A piece of a mail's formatted part: its words, or one of the elements in
/// [`TAGS`] with what is inside it. A link (`a`) carries its number in
/// [`MailMessage::links`], never its address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(untagged)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum MailNode {
    Text(String),
    Element {
        tag: String,
        link: Option<u32>,
        children: Vec<MailNode>,
    },
}

/// The elements a mail's formatted part keeps. Everything else goes, and
/// what was inside it stays as long as it is not a script or a style.
pub const TAGS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "blockquote",
    "br",
    "caption",
    "code",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "small",
    "span",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
];
const VOID: &[&str] = &["br", "hr"];
/// Deeper than this, elements are left out and their contents kept.
const MAX_DEPTH: usize = 48;

/// One mail, as the page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailMessage {
    pub uid: u32,
    pub subject: String,
    pub from: String,
    pub from_address: String,
    /// "Name <address>" or the address, one a person.
    pub to: Vec<String>,
    pub cc: Vec<String>,
    #[ts(type = "number")]
    pub date: i64,
    /// The mail's own Message-ID, for a reply.
    pub message_id: Option<String>,
    /// The plain text part, when the mail has one.
    pub text: Option<String>,
    /// The HTML part, cleaned, as a tree: only the elements in [`TAGS`],
    /// links by number, no pictures (a picture's description stays, in
    /// brackets).
    pub html: Option<Vec<MailNode>>,
    /// The real address of each link in `html`, by its number.
    pub links: Vec<String>,
    /// How many pictures from the internet were taken out.
    pub remote_pictures: u32,
    pub attachments: Vec<MailAttachment>,
}

/// The longest text shown (characters); the rest is cut with a note.
const MAX_TEXT: usize = 500_000;
/// At most this many links are kept.
const MAX_LINKS: usize = 500;

fn first(a: Option<&Address<'_>>) -> (String, String) {
    let Some(addr) = a.and_then(|a| a.first()) else {
        return (String::new(), String::new());
    };
    let address = addr.address().unwrap_or_default().to_owned();
    let name = addr
        .name()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| address.clone());
    (clean_line(&name, 200), clean_line(&address, 254))
}

fn people(a: Option<&Address<'_>>) -> Vec<String> {
    let Some(a) = a else { return Vec::new() };
    a.iter()
        .take(100)
        .map(|p| {
            match (
                p.name().map(str::trim).filter(|n| !n.is_empty()),
                p.address(),
            ) {
                (Some(n), Some(ad)) => format!("{} <{}>", clean_line(n, 200), clean_line(ad, 254)),
                (None, Some(ad)) => clean_line(ad, 254),
                (Some(n), None) => clean_line(n, 200),
                (None, None) => String::new(),
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// One line of header text: no control or direction characters, at most
/// `max` characters.
pub fn clean_line(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect()
}

fn cut(text: Cow<'_, str>) -> String {
    if text.chars().count() <= MAX_TEXT {
        return text.into_owned();
    }
    let mut s: String = text.chars().take(MAX_TEXT).collect();
    s.push_str("\n\n[The rest of this mail is too long to show.]");
    s
}

/// The summary of a mail from its header (and flags from the server).
pub fn summary(uid: u32, header: &[u8], seen: bool) -> MailSummary {
    let parsed = MessageParser::default().parse(header);
    let (from, from_address) = first(parsed.as_ref().and_then(|m| m.from()));
    MailSummary {
        uid,
        from,
        from_address,
        subject: parsed
            .as_ref()
            .and_then(|m| m.subject())
            .map(|s| clean_line(s, 400))
            .unwrap_or_default(),
        date: parsed
            .as_ref()
            .and_then(|m| m.date())
            .map(|d| d.to_timestamp())
            .unwrap_or(0),
        seen,
    }
}

/// Reads a whole mail.
pub fn read(uid: u32, raw: &[u8]) -> Option<MailMessage> {
    let m = MessageParser::default().parse(raw)?;
    let (from, from_address) = first(m.from());
    // Only parts that really are text or HTML: the parser makes up one from
    // the other when a mail has just one.
    let part_text = |ids: &[u32], html: bool| {
        ids.iter().find_map(|&i| match &m.part(i)?.body {
            PartType::Html(t) if html => Some(t.clone()),
            PartType::Text(t) if !html => Some(t.clone()),
            _ => None,
        })
    };
    let text = part_text(&m.text_body, false).map(cut);
    let (html, links, remote_pictures) = match part_text(&m.html_body, true) {
        Some(h) => {
            let c = clean_html(&h);
            (Some(c.tree), c.links, c.remote_pictures)
        }
        None => (None, Vec::new(), 0),
    };
    let attachments = m
        .attachments()
        .take(100)
        .map(|p| MailAttachment {
            name: clean_line(p.attachment_name().unwrap_or("Unnamed attachment"), 200),
            size: p.contents().len() as u64,
        })
        .collect();
    Some(MailMessage {
        uid,
        subject: m.subject().map(|s| clean_line(s, 400)).unwrap_or_default(),
        from,
        from_address,
        to: people(m.to()),
        cc: people(m.cc()),
        date: m.date().map(|d| d.to_timestamp()).unwrap_or(0),
        message_id: m.message_id().map(|s| clean_line(s, 400)),
        text,
        html,
        links,
        remote_pictures,
        attachments,
    })
}

/// HTML made safe to put in the page.
pub struct Cleaned {
    /// The cleaned HTML, as ammonia wrote it.
    pub html: String,
    /// The same, as the page gets it.
    pub tree: Vec<MailNode>,
    pub links: Vec<String>,
    pub remote_pictures: u32,
}

#[derive(Default)]
struct Found {
    links: Vec<String>,
    remote: u32,
}

fn is_remote(value: &str) -> bool {
    let v = value.trim_start().to_ascii_lowercase();
    v.starts_with("http:")
        || v.starts_with("https:")
        || v.starts_with("//")
        || v.starts_with("ftp:")
}

/// Cleans a mail's HTML with ammonia: only the elements in [`TAGS`] and
/// `img`, with no attributes but a link's `href` and a picture's `alt`
/// (no scripts, styles, forms, frames, event handlers or `style`), then:
/// - a picture's `src` and `srcset` are dropped; the ones from the internet
///   are counted;
/// - a link to `http`, `https` or `mailto` becomes `#mail-link-<n>`, its
///   address kept in `links`; any other link loses its address.
pub fn clean_html(html: &str) -> Cleaned {
    let found = Arc::new(Mutex::new(Found::default()));
    let f = Arc::clone(&found);
    let mut tags: HashSet<&str> = TAGS.iter().copied().collect();
    tags.insert("img");
    let mut b = ammonia::Builder::default();
    b.tags(tags)
        .generic_attributes(HashSet::new())
        .tag_attributes(
            [
                ("a", ["href"].into_iter().collect()),
                ("img", ["src", "srcset", "alt"].into_iter().collect()),
            ]
            .into_iter()
            .collect(),
        )
        .link_rel(None)
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .attribute_filter(move |element, attribute, value| {
            let mut f = f.lock().unwrap();
            match (element, attribute) {
                ("img", "src" | "srcset") => {
                    if is_remote(value) {
                        f.remote += 1;
                    }
                    None
                }
                ("a", "href") => {
                    let v = value.trim();
                    let lower = v.to_ascii_lowercase();
                    let ok = lower.starts_with("https://")
                        || lower.starts_with("http://")
                        || lower.starts_with("mailto:");
                    if !ok || f.links.len() >= MAX_LINKS {
                        return None;
                    }
                    f.links
                        .push(v.chars().filter(|c| !c.is_control()).take(2000).collect());
                    Some(Cow::Owned(format!("#mail-link-{}", f.links.len() - 1)))
                }
                (_, "href" | "src" | "cite" | "background" | "poster") => None,
                _ => Some(Cow::Borrowed(value)),
            }
        });
    let html = b.clean(html).to_string();
    let found = std::mem::take(&mut *found.lock().unwrap());
    Cleaned {
        tree: tree(&html),
        html,
        links: found.links,
        remote_pictures: found.remote,
    }
}

/// Text as html5ever's serializer writes it: `&amp;`, `&lt;`, `&gt;`,
/// `&quot;` and `&nbsp;` are its only escapes.
fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

/// The tree of HTML that [`clean_html`] wrote. It reads only what ammonia's
/// serializer writes for the elements and attributes it keeps (no comments,
/// no raw text); anything else is dropped. A link's `href` is
/// `#mail-link-<n>`, so the tree keeps `n`; a picture is its description in
/// brackets, or nothing.
/// The elements open while [`tree`] reads: each one's tag and link (none
/// for the root), and its children so far.
type Open = Vec<(Option<(String, Option<u32>)>, Vec<MailNode>)>;

pub fn tree(cleaned: &str) -> Vec<MailNode> {
    // The open elements: their tag and link, and the children so far. The
    // first is the root, which has no tag. One past MAX_DEPTH, an element's
    // contents go into its parent and its close is matched by `skipped`.
    let mut open: Open = vec![(None, Vec::new())];
    let mut skipped: Vec<String> = Vec::new();
    let push = |open: &mut Open, n: MailNode| {
        let kids = &mut open.last_mut().expect("the root stays").1;
        match (kids.last_mut(), n) {
            (Some(MailNode::Text(a)), MailNode::Text(b)) => a.push_str(&b),
            (_, n) => kids.push(n),
        }
    };
    let mut rest = cleaned;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push(&mut open, MailNode::Text(unescape(rest)));
            break;
        };
        if lt > 0 {
            push(&mut open, MailNode::Text(unescape(&rest[..lt])));
        }
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let inner = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        if let Some(name) = inner.strip_prefix('/') {
            let name = name.trim().to_ascii_lowercase();
            if skipped.last() == Some(&name) {
                skipped.pop();
                continue;
            }
            // Close up to the element of that name, if one is open.
            if let Some(at) = open
                .iter()
                .rposition(|(t, _)| t.as_ref().is_some_and(|(n, _)| *n == name))
            {
                while open.len() > at {
                    let (t, children) = open.pop().expect("at least the root");
                    let (tag, link) = t.expect("only the root has no tag");
                    push(
                        &mut open,
                        MailNode::Element {
                            tag,
                            link,
                            children,
                        },
                    );
                }
            }
            continue;
        }
        let name: String = inner
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let attr = |key: &str| -> Option<String> {
            let at = inner.find(&format!(" {key}=\""))? + key.len() + 3;
            let end = inner[at..].find('"')? + at;
            Some(unescape(&inner[at..end]))
        };
        if name == "img" {
            if let Some(alt) = attr("alt")
                .map(|a| clean_line(&a, 200))
                .filter(|a| !a.trim().is_empty())
            {
                push(&mut open, MailNode::Text(format!("[{alt}]")));
            }
            continue;
        }
        if !TAGS.contains(&name.as_str()) {
            continue;
        }
        let link = if name == "a" {
            attr("href").and_then(|h| h.strip_prefix("#mail-link-").and_then(|n| n.parse().ok()))
        } else {
            None
        };
        if VOID.contains(&name.as_str()) {
            push(
                &mut open,
                MailNode::Element {
                    tag: name,
                    link: None,
                    children: Vec::new(),
                },
            );
        } else if open.len() > MAX_DEPTH {
            skipped.push(name);
        } else {
            open.push((Some((name, link)), Vec::new()));
        }
    }
    while open.len() > 1 {
        let (t, children) = open.pop().expect("more than the root");
        let (tag, link) = t.expect("only the root has no tag");
        push(
            &mut open,
            MailNode::Element {
                tag,
                link,
                children,
            },
        );
    }
    open.pop().map(|(_, kids)| kids).unwrap_or_default()
}

/// A folder's name from IMAP's modified UTF-7 (RFC 3501 5.1.3): `&...-`
/// runs are UTF-16 in base64 with `,` for `/`; `&-` is `&`. A name that
/// isn't valid is shown as it came.
pub fn decode_folder_name(raw: &str) -> String {
    fn b64(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b',' => 63,
            _ => return None,
        } as u32)
    }
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('-') else {
            return raw.to_owned();
        };
        let run = &after[..end];
        if run.is_empty() {
            out.push('&');
        } else {
            let (mut bits, mut n, mut units) = (0u32, 0u32, Vec::new());
            for c in run.bytes() {
                let Some(v) = b64(c) else {
                    return raw.to_owned();
                };
                bits = (bits << 6) | v;
                n += 6;
                if n >= 16 {
                    n -= 16;
                    units.push(((bits >> n) & 0xFFFF) as u16);
                }
            }
            match String::from_utf16(&units) {
                Ok(s) => out.push_str(&s),
                Err(_) => return raw.to_owned(),
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    clean_line(&out, 200)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_in_modified_utf7() {
        assert_eq!(decode_folder_name("INBOX"), "INBOX");
        assert_eq!(decode_folder_name("Caf&AOk-"), "Café");
        assert_eq!(decode_folder_name("Tom &- Jerry"), "Tom & Jerry");
        assert_eq!(decode_folder_name("&ZeVnLIqe-"), "日本語");
        assert_eq!(decode_folder_name("Bad &*-"), "Bad &*-");
    }

    #[test]
    fn scripts_styles_and_forms_go() {
        let c = clean_html(
            r#"<p onclick="x()" style="color:red">Hi<script>alert(1)</script></p><style>p{}</style><form action="https://e.example/"><input name=a></form><iframe src="https://e.example/"></iframe>"#,
        );
        assert_eq!(c.html, "<p>Hi</p>");
        assert_eq!(c.remote_pictures, 0);
    }

    #[test]
    fn pictures_from_the_internet_are_counted_and_never_kept() {
        let c = clean_html(
            r#"<img src="https://t.example/open.gif?u=1" alt="Logo"><img srcset="http://t.example/a.png 2x"><img src="cid:part1"><img src="data:image/png;base64,AA==">"#,
        );
        assert_eq!(c.remote_pictures, 2);
        assert!(!c.html.contains("t.example"), "{}", c.html);
        assert!(!c.html.contains("src"), "{}", c.html);
        assert!(c.html.contains(r#"alt="Logo""#), "{}", c.html);
        assert_eq!(c.tree, [MailNode::Text("[Logo]".into())]);
    }

    #[test]
    fn links_keep_their_words_and_a_number() {
        let c = clean_html(
            r#"<a href="https://bank.example.net/s?id=1" title="t">See your statement</a> <a href="javascript:alert(1)">bad</a> <a href="mailto:rosa@example.org">Rosa</a> <a href="file:///etc/passwd">f</a>"#,
        );
        assert_eq!(
            c.links,
            ["https://bank.example.net/s?id=1", "mailto:rosa@example.org"]
        );
        assert!(c.html.contains(r##"href="#mail-link-0""##), "{}", c.html);
        assert!(c.html.contains(r##"href="#mail-link-1""##), "{}", c.html);
        assert!(!c.html.contains("javascript"), "{}", c.html);
        assert!(!c.html.contains("file:"), "{}", c.html);
        assert!(!c.html.contains("title"), "{}", c.html);
        let link = |n: u32, words: &str| MailNode::Element {
            tag: "a".into(),
            link: Some(n),
            children: vec![MailNode::Text(words.into())],
        };
        let bare = |words: &str| MailNode::Element {
            tag: "a".into(),
            link: None,
            children: vec![MailNode::Text(words.into())],
        };
        assert_eq!(
            c.tree,
            [
                link(0, "See your statement"),
                MailNode::Text(" ".into()),
                bare("bad"),
                MailNode::Text(" ".into()),
                link(1, "Rosa"),
                MailNode::Text(" ".into()),
                bare("f"),
            ]
        );
    }

    #[test]
    fn the_tree_has_only_its_elements_and_text_as_text() {
        let c = clean_html(
            r#"<div><p>A &amp; B &lt;script&gt; "q"&nbsp;x<br>next</p><font color=red>kept</font><table><tr><td>1</td></tr></table></div>"#,
        );
        let el = |tag: &str, children: Vec<MailNode>| MailNode::Element {
            tag: tag.into(),
            link: None,
            children,
        };
        let t = |s: &str| MailNode::Text(s.into());
        assert_eq!(
            c.tree,
            [el(
                "div",
                vec![
                    el(
                        "p",
                        vec![
                            t("A & B <script> \"q\"\u{a0}x"),
                            el("br", vec![]),
                            t("next")
                        ]
                    ),
                    t("kept"),
                    el(
                        "table",
                        vec![el("tbody", vec![el("tr", vec![el("td", vec![t("1")])])])]
                    ),
                ]
            )]
        );
    }

    #[test]
    fn a_deep_mail_is_cut_to_its_words() {
        let deep = "<div>".repeat(200) + "deep" + &"</div>".repeat(200);
        let c = clean_html(&deep);
        fn depth(n: &[MailNode]) -> usize {
            n.iter()
                .map(|n| match n {
                    MailNode::Text(_) => 0,
                    MailNode::Element { children, .. } => 1 + depth(children),
                })
                .max()
                .unwrap_or(0)
        }
        assert!(depth(&c.tree) <= MAX_DEPTH, "{}", depth(&c.tree));
        assert!(serde_json::to_string(&c.tree).unwrap().contains("deep"));
    }

    #[test]
    fn a_plain_mail_has_no_made_up_html() {
        let raw = b"From: Rosa Marin <rosa@example.org>\r\nTo: asha@example.org\r\nSubject: Saturday\r\nDate: Thu, 24 Dec 2026 18:05:00 +0000\r\nMessage-ID: <1@example.org>\r\n\r\nHi Asha,\r\n\r\nSaturday works.\r\n";
        let m = read(7, raw).unwrap();
        assert_eq!(
            (m.from.as_str(), m.from_address.as_str()),
            ("Rosa Marin", "rosa@example.org")
        );
        assert_eq!(m.to, ["asha@example.org"]);
        assert_eq!(m.subject, "Saturday");
        assert_eq!(m.message_id.as_deref(), Some("1@example.org"));
        assert!(m.text.unwrap().contains("Saturday works."));
        assert_eq!(m.html, None);
        assert_eq!(m.date, 1_798_135_500);
    }

    #[test]
    fn an_html_only_mail_has_no_made_up_text() {
        let raw = b"From: news@bank.example.com\r\nSubject: =?utf-8?q?Caf=C3=A9?=\r\nContent-Type: text/html\r\n\r\n<p>Hi<img src=\"https://t.example/p.gif\"></p>";
        let m = read(1, raw).unwrap();
        assert_eq!(m.subject, "Café");
        assert_eq!(m.from, "news@bank.example.com");
        assert_eq!(m.text, None);
        assert_eq!(
            m.html,
            Some(vec![MailNode::Element {
                tag: "p".into(),
                link: None,
                children: vec![MailNode::Text("Hi".into())],
            }])
        );
        assert_eq!(m.remote_pictures, 1);
    }

    #[test]
    fn header_text_loses_control_and_direction_characters() {
        let s = summary(
            3,
            b"From: \"Bank\xe2\x80\xae\" <a@b.example>\r\nSubject: Hi\x07 there\r\n\r\n",
            false,
        );
        assert_eq!(s.from, "Bank");
        assert_eq!(s.subject, "Hi there");
        assert_eq!(s.date, 0);
    }
}
