//! Just enough HTML reading for the starter kit: the words a person sees,
//! the links, the title, `<meta>` values, structured data and `<address>`.
//! Nothing here runs a script or loads anything; a page is only text.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

/// The most text kept from one page.
pub const MAX_TEXT_CHARS: usize = 50_000;

struct Res {
    comment: Regex,
    noise: Regex,
    head: Regex,
    block: Regex,
    tag: Regex,
    link: Regex,
    attr: Regex,
    title: Regex,
    meta: Regex,
    ld: Regex,
    address: Regex,
    h1: Regex,
    entity: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        comment: Regex::new(r"(?s)<!--.*?-->").unwrap(),
        noise: Regex::new(
            r"(?is)<(script|style|noscript|template|svg|iframe|object)\b[^>]*>.*?</(script|style|noscript|template|svg|iframe|object)\s*>",
        )
        .unwrap(),
        head: Regex::new(r"(?is)<head\b[^>]*>.*?</head\s*>").unwrap(),
        block: Regex::new(
            r"(?i)</?(p|div|br|li|ul|ol|h[1-6]|tr|td|th|table|section|article|header|footer|nav|main|aside|address|blockquote|dd|dt|dl|hr|form|figure|figcaption)\b[^>]*>",
        )
        .unwrap(),
        tag: Regex::new(r"(?s)<[^>]*>").unwrap(),
        link: Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a\s*>").unwrap(),
        attr: Regex::new(r#"(?is)([a-z_:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).unwrap(),
        title: Regex::new(r"(?is)<title\b[^>]*>(.*?)</title\s*>").unwrap(),
        meta: Regex::new(r"(?is)<meta\b([^>]*)>").unwrap(),
        ld: Regex::new(
            r#"(?is)<script\b[^>]*type\s*=\s*["']?application/ld\+json["']?[^>]*>(.*?)</script\s*>"#,
        )
        .unwrap(),
        address: Regex::new(r"(?is)<address\b[^>]*>(.*?)</address\s*>").unwrap(),
        h1: Regex::new(r"(?is)<h1\b[^>]*>(.*?)</h1\s*>").unwrap(),
        entity: Regex::new(r"&(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[a-zA-Z]{2,8});").unwrap(),
    })
}

/// A link on a page: where it goes and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub href: String,
    pub text: String,
}

/// `&amp;`, `&#39;`, `&#x27;` and the few named ones a business page uses.
pub fn decode_entities(s: &str) -> String {
    res()
        .entity
        .replace_all(s, |c: &regex::Captures| {
            let e = &c[1];
            let ch = if let Some(hex) = e.strip_prefix("#x").or_else(|| e.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = e.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                match e {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    "pound" => Some('£'),
                    "euro" => Some('€'),
                    "copy" => Some('©'),
                    "ndash" => Some('–'),
                    "mdash" => Some('—'),
                    "rsquo" | "lsquo" => Some('\''),
                    _ => None,
                }
            };
            match ch {
                Some(c) if !c.is_control() || c == '\n' => c.to_string(),
                _ => c[0].to_string(),
            }
        })
        .into_owned()
}

/// Spaces collapsed to one, ends trimmed.
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text of an HTML fragment on one line: tags gone, entities decoded.
fn fragment_text(html: &str) -> String {
    let r = res();
    let s = r.noise.replace_all(html, " ");
    let s = r.tag.replace_all(&s, " ");
    one_line(&decode_entities(&s))
}

/// The page without comments, scripts, styles and other things not shown as text.
fn without_noise(html: &str) -> String {
    let r = res();
    let s = r.comment.replace_all(html, " ");
    r.noise.replace_all(&s, " ").into_owned()
}

/// The words a person sees on the page, one block a line.
pub fn text_of(html: &str) -> String {
    let r = res();
    let s = without_noise(html);
    let s = r.head.replace_all(&s, " ");
    let s = r.block.replace_all(&s, "\n");
    let s = r.tag.replace_all(&s, " ");
    let s = decode_entities(&s);
    let mut out = String::new();
    for line in s.lines() {
        let line = one_line(line);
        if line.is_empty() {
            continue;
        }
        if out.chars().count() + line.chars().count() > MAX_TEXT_CHARS {
            break;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The value of attribute `name` in a tag's attribute text.
pub fn attr(attrs: &str, name: &str) -> Option<String> {
    res().attr.captures_iter(attrs).find_map(|c| {
        c[1].eq_ignore_ascii_case(name).then(|| {
            let v = c
                .get(2)
                .or(c.get(3))
                .or(c.get(4))
                .map_or("", |m| m.as_str());
            decode_entities(v).trim().to_string()
        })
    })
}

/// Every `<a href>` outside scripts and comments.
pub fn links_of(html: &str) -> Vec<Link> {
    let s = without_noise(html);
    res()
        .link
        .captures_iter(&s)
        .filter_map(|c| {
            let href = attr(&c[1], "href")?;
            Some(Link {
                href,
                text: fragment_text(&c[2]),
            })
        })
        .collect()
}

pub fn title_of(html: &str) -> Option<String> {
    let s = res().comment.replace_all(html, " ");
    let t = fragment_text(&res().title.captures(&s)?[1]);
    (!t.is_empty()).then_some(t)
}

pub fn first_h1(html: &str) -> Option<String> {
    let s = without_noise(html);
    let t = fragment_text(&res().h1.captures(&s)?[1]);
    (!t.is_empty()).then_some(t)
}

/// The `content` of `<meta property=key>` or `<meta name=key>`.
pub fn meta_content(html: &str, key: &str) -> Option<String> {
    let s = res().comment.replace_all(html, " ");
    res().meta.captures_iter(&s).find_map(|c| {
        let attrs = &c[1];
        let named = attr(attrs, "property")
            .or_else(|| attr(attrs, "name"))
            .is_some_and(|n| n.eq_ignore_ascii_case(key));
        if !named {
            return None;
        }
        attr(attrs, "content")
            .map(|v| one_line(&v))
            .filter(|v| !v.is_empty())
    })
}

/// The objects in the page's structured data (`application/ld+json`):
/// arrays and `@graph` lists are opened, anything that doesn't parse is skipped.
pub fn structured_data(html: &str) -> Vec<Value> {
    let s = res().comment.replace_all(html, " ");
    let mut out = Vec::new();
    for c in res().ld.captures_iter(&s) {
        if let Ok(v) = serde_json::from_str::<Value>(c[1].trim()) {
            flatten(v, &mut out, 0);
        }
    }
    out
}

fn flatten(v: Value, out: &mut Vec<Value>, depth: u8) {
    if depth > 3 || out.len() >= 50 {
        return;
    }
    match v {
        Value::Array(items) => items.into_iter().for_each(|i| flatten(i, out, depth + 1)),
        Value::Object(mut o) => {
            if let Some(graph) = o.remove("@graph") {
                flatten(graph, out, depth + 1);
            }
            if o.contains_key("@type") {
                out.push(Value::Object(o));
            }
        }
        _ => {}
    }
}

/// The text of each `<address>` element, its lines joined with commas.
pub fn addresses(html: &str) -> Vec<String> {
    let r = res();
    let s = without_noise(html);
    r.address
        .captures_iter(&s)
        .map(|c| {
            let inner = r.block.replace_all(&c[1], "\n");
            let inner = r.tag.replace_all(&inner, " ");
            decode_entities(&inner)
                .lines()
                .map(one_line)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|a| !a.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_leaves_out_scripts_styles_comments_and_the_head() {
        let t = text_of(
            "<html><head><title>T</title><style>p{}</style></head><body><script>var x = 'secret';</script>\
             <!-- hidden --><p>Hello &amp; welcome</p><div>Two<br>lines</div></body></html>",
        );
        assert_eq!(t, "Hello & welcome\nTwo\nlines\n");
    }

    #[test]
    fn entities_are_decoded_and_unknown_ones_kept() {
        assert_eq!(
            decode_entities("&#163;5 &#x27;a&#39; &pound; &zzz;"),
            "£5 'a' £ &zzz;"
        );
        assert_eq!(
            decode_entities("&#0; &#27;"),
            "&#0; &#27;",
            "no control characters"
        );
    }

    #[test]
    fn links_have_their_words_and_scripts_hide_none() {
        let l = links_of(
            "<a href='/about'>About <b>me</b></a><script>'<a href=\"/x\">x</a>'</script>\
             <a class=x href=contact.html>Contact</a><a name=top>no href</a>",
        );
        assert_eq!(
            l,
            vec![
                Link {
                    href: "/about".into(),
                    text: "About me".into()
                },
                Link {
                    href: "contact.html".into(),
                    text: "Contact".into()
                },
            ]
        );
    }

    #[test]
    fn meta_title_h1_and_addresses() {
        let h = "<head><title> A &amp; B </title><meta content=\"Site\" property=\"og:site_name\"></head>\
                 <h1>Big <i>name</i></h1><address>1 Road<br/>Town</address>";
        assert_eq!(title_of(h).as_deref(), Some("A & B"));
        assert_eq!(meta_content(h, "og:site_name").as_deref(), Some("Site"));
        assert_eq!(first_h1(h).as_deref(), Some("Big name"));
        assert_eq!(addresses(h), vec!["1 Road, Town".to_string()]);
    }

    #[test]
    fn structured_data_opens_graphs_and_skips_bad_json() {
        let h = r#"<script type="application/ld+json">{"@graph":[{"@type":"Store","name":"S"},{"x":1}]}</script>
                   <script type='application/ld+json'>{not json</script>
                   <script type="application/ld+json">[{"@type":"Person","name":"P"}]</script>"#;
        let names: Vec<_> = structured_data(h)
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["S", "P"]);
    }
}
