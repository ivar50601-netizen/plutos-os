//! The business's name, address, phone and email, each with the page it was
//! found on, by fixed rules (no model): structured data, the title, `tel:`
//! and `mailto:` links, `<address>`. Values are short single lines.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::html;
use super::site::Page;

/// The longest value kept for one field.
pub const MAX_VALUE_CHARS: usize = 120;
/// The longest page label.
pub const MAX_FROM_CHARS: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Found {
    pub value: String,
    /// The page's label ("the front page", "Contact").
    pub from: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Details {
    #[serde(default)]
    pub name: Option<Found>,
    #[serde(default)]
    pub address: Option<Found>,
    #[serde(default)]
    pub phone: Option<Found>,
    #[serde(default)]
    pub email: Option<Found>,
}

struct Res {
    email: Regex,
    phone: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        email: Regex::new(r"(?i)\b[a-z0-9._%+-]{1,64}@[a-z0-9-]{1,63}(?:\.[a-z0-9-]{1,63})+\b")
            .unwrap(),
        phone: Regex::new(r"\+?\d[\d ()./-]{5,22}\d").unwrap(),
    })
}

/// A value fit to show and to put in a document: one line, no control
/// characters, not too long, not empty.
pub fn clean(value: &str) -> Option<String> {
    let v = html::one_line(&crate::text::strip_control(value, false));
    let v = v.trim_matches(|c: char| c == ',' || c == ';' || c.is_whitespace());
    (!v.is_empty() && v.chars().count() <= MAX_VALUE_CHARS).then(|| v.to_string())
}

fn good_email(v: &str) -> Option<String> {
    let m = res().email.find(v)?;
    (m.start() == 0 && m.end() == v.len()).then(|| v.to_ascii_lowercase())
}

fn good_phone(v: &str) -> Option<String> {
    let v = v.trim();
    let digits = v.chars().filter(char::is_ascii_digit).count();
    let chars_ok = v
        .chars()
        .all(|c| c.is_ascii_digit() || " +()-./".contains(c));
    ((7..=15).contains(&digits) && chars_ok).then(|| v.to_string())
}

fn set(slot: &mut Option<Found>, value: Option<String>, page: &Page) {
    if slot.is_some() {
        return;
    }
    if let Some(value) = value.as_deref().and_then(clean) {
        *slot = Some(Found {
            value,
            from: page.label.chars().take(MAX_FROM_CHARS).collect(),
        });
    }
}

fn text_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(html::decode_entities)
}

/// A schema.org address: a line of text, or its parts joined.
fn address_of(v: &Value) -> Option<String> {
    match v.get("address")? {
        Value::String(s) => Some(html::decode_entities(s)),
        Value::Object(_) => {
            let a = &v["address"];
            let parts: Vec<String> = [
                "streetAddress",
                "addressLocality",
                "addressRegion",
                "postalCode",
            ]
            .iter()
            .filter_map(|k| text_field(a, k))
            .map(|p| html::one_line(&p))
            .filter(|p| !p.is_empty())
            .collect();
            (!parts.is_empty()).then(|| parts.join(", "))
        }
        _ => None,
    }
}

/// The part of a title before " | ", " - ", " – " or " — ".
fn title_name(title: &str) -> String {
    let mut name = title;
    for sep in [" | ", " - ", " – ", " — ", " · "] {
        if let Some((first, _)) = name.split_once(sep) {
            name = first;
        }
    }
    name.trim().to_string()
}

fn link_values(page: &Page, scheme: &str) -> Vec<String> {
    html::links_of(&page.html)
        .into_iter()
        .filter_map(|l| {
            let (s, rest) = l.href.split_once(':')?;
            s.eq_ignore_ascii_case(scheme).then(|| {
                let v = rest.split('?').next().unwrap_or_default();
                v.trim_start_matches('/').to_string()
            })
        })
        .collect()
}

/// The business's details, each from the first place the rules trust most:
/// structured data on any page, then `tel:` and `mailto:` links, then
/// `<address>`, then the front page's site name and title, then words on a
/// page that look like an email address or a phone number on a phone line.
pub fn find_details(pages: &[Page]) -> Details {
    let mut d = Details::default();
    for page in pages {
        for v in html::structured_data(&page.html) {
            set(&mut d.name, text_field(&v, "name"), page);
            set(
                &mut d.phone,
                text_field(&v, "telephone").and_then(|p| good_phone(&p)),
                page,
            );
            set(
                &mut d.email,
                text_field(&v, "email").and_then(|e| good_email(e.trim_start_matches("mailto:"))),
                page,
            );
            set(&mut d.address, address_of(&v), page);
        }
    }
    for page in pages {
        for t in link_values(page, "tel") {
            set(&mut d.phone, good_phone(&t), page);
        }
        for m in link_values(page, "mailto") {
            set(&mut d.email, good_email(&m), page);
        }
        for a in html::addresses(&page.html) {
            set(&mut d.address, Some(a), page);
        }
    }
    if let Some(front) = pages.first() {
        let site_name = html::meta_content(&front.html, "og:site_name");
        let from_title = html::title_of(&front.html).map(|t| title_name(&t));
        let name = site_name
            .or(from_title)
            .filter(|n| !n.is_empty())
            .or_else(|| html::first_h1(&front.html));
        set(&mut d.name, name, front);
    }
    for page in pages {
        for line in page.text.lines() {
            if d.email.is_none()
                && let Some(m) = res().email.find(line)
            {
                set(&mut d.email, good_email(m.as_str()), page);
            }
            let lower = line.to_lowercase();
            let phone_line = ["phone", "tel", "call", "mobile", "whatsapp"]
                .iter()
                .any(|w| lower.contains(w));
            if d.phone.is_none()
                && phone_line
                && let Some(m) = res().phone.find(line)
            {
                set(&mut d.phone, good_phone(m.as_str()), page);
            }
        }
    }
    d
}
