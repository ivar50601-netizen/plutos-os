//! AppStream catalogue parsing. Never panics; skips broken entries; ignores every URL.

use crate::model::{AppEntry, AppRef, Source, clean};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::path::{Path, PathBuf};

const VERIFIED_KEY: &str = "flathub::verification::verified";

#[derive(Default)]
struct Comp {
    desktop: bool,
    id: String,
    /// The app id inside `<bundle type="flatpak">app/ID/arch/branch</bundle>`.
    bundle_id: Option<String>,
    pkgname: String,
    name: String,
    summary: String,
    icon: Option<String>,
    categories: Vec<String>,
    download: u64,
    installed: u64,
    publisher: Option<String>,
    verified: bool,
    // (timestamp, version) of the newest release
    release: Option<(i64, String)>,
    release_seen: bool,
}

pub(crate) struct Frame {
    pub(crate) name: String,
    attrs: Vec<(String, String)>,
    pub(crate) text: String,
}

impl Frame {
    pub(crate) fn attr(&self, k: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }
}

pub(crate) fn frame_of(e: &BytesStart) -> Frame {
    let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
    let mut attrs = Vec::new();
    for a in e.attributes().flatten() {
        let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
        let val = a
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map(|v| v.into_owned())
            .unwrap_or_default();
        attrs.push((key, val));
    }
    Frame {
        name,
        attrs,
        text: String::new(),
    }
}

/// Days since 1970-01-01 for a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn parse_date(s: &str) -> Option<i64> {
    let day = s.get(..10)?;
    let mut it = day.split('-');
    let (y, m, d): (i64, i64, i64) = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400)
}

fn safe_file_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
}

pub(crate) fn has_lang(f: &Frame) -> bool {
    f.attr("xml:lang").is_some() || f.attr("lang").is_some()
}

fn finish_leaf(c: &mut Comp, path: &[String], f: &Frame) {
    let text = f.text.trim();
    let p: Vec<&str> = path.iter().map(String::as_str).collect();
    match p.as_slice() {
        ["id"] if c.id.is_empty() => c.id = text.to_string(),
        ["bundle"] if f.attr("type") == Some("flatpak") && c.bundle_id.is_none() => {
            c.bundle_id = text
                .strip_prefix("app/")
                .and_then(|r| r.split('/').next())
                .map(str::to_string);
        }
        ["pkgname"] if c.pkgname.is_empty() => c.pkgname = text.to_string(),
        ["name"] if !has_lang(f) && c.name.is_empty() => c.name = text.to_string(),
        ["summary"] if !has_lang(f) && c.summary.is_empty() => c.summary = text.to_string(),
        ["icon"]
            if f.attr("type") == Some("cached") && c.icon.is_none() && safe_file_name(text) =>
        {
            c.icon = Some(text.to_string())
        }
        ["categories", "category"] if !text.is_empty() => c.categories.push(clean(text, 60)),
        ["developer_name"] | ["developer", "name"]
            if !has_lang(f) && c.publisher.is_none() && !text.is_empty() =>
        {
            c.publisher = Some(clean(text, 100))
        }
        ["size"] | ["pkgsize"] => {
            let n = text.parse().unwrap_or(0);
            match f.attr("type") {
                Some("download") => c.download = n,
                Some("installed") => c.installed = n,
                _ => {}
            }
        }
        ["pkgsize_download"] => c.download = text.parse().unwrap_or(0),
        ["pkgsize_installed"] => c.installed = text.parse().unwrap_or(0),
        ["releases", "release"] => {
            let ts = f
                .attr("timestamp")
                .and_then(|t| t.trim().parse::<i64>().ok())
                .or_else(|| f.attr("date").and_then(parse_date));
            let v = clean(f.attr("version").unwrap_or(""), 60);
            match (ts, &c.release) {
                (Some(t), Some((best, _))) if t <= *best => {}
                (Some(t), _) => c.release = Some((t, v)),
                (None, None) if !c.release_seen => c.release = Some((i64::MIN, v)),
                _ => {}
            }
            c.release_seen = true;
        }
        ["custom", "value"] if f.attr("key") == Some(VERIFIED_KEY) => c.verified = text == "true",
        _ => {}
    }
}

fn build(c: Comp, icon_dir: &Path, source: Source) -> Option<AppEntry> {
    if !c.desktop {
        return None;
    }
    let raw_id = match source {
        // The component id may end in ".desktop" where the app's own id doesn't,
        // and some app ids really do end in it: the bundle says which.
        Source::Flatpak => c
            .bundle_id
            .clone()
            .unwrap_or_else(|| c.id.trim().trim_end_matches(".desktop").to_string()),
        Source::Apt | Source::Snap => {
            if c.pkgname.is_empty() {
                c.id.clone()
            } else {
                c.pkgname.clone()
            }
        }
    };
    let app = AppRef::parse(source, &raw_id).ok()?;
    if c.name.trim().is_empty() {
        return None;
    }
    let mut e = AppEntry::new(app, &c.name, &c.summary);
    e.icon = c.icon.map(|n| -> PathBuf { icon_dir.join(n) });
    e.categories = c.categories;
    e.download_size = c.download;
    e.installed_size = c.installed;
    e.publisher = c.publisher;
    e.verified = c.verified;
    if let Some((t, v)) = c.release {
        e.version = v;
        if t != i64::MIN {
            e.updated_unix = Some(t);
        }
    }
    if !c.id.trim().is_empty() {
        e.appstream_id = Some(clean(c.id.trim().trim_end_matches(".desktop"), 200));
    }
    Some(e)
}

pub(crate) fn resolve_ref(r: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(r).ok()?;
    match s {
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "amp" => Some("&".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        _ => {
            let n = s.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code).map(String::from)
        }
    }
}

pub fn parse_appstream(xml: &str, icon_dir: &Path, source: Source) -> Vec<AppEntry> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut comp: Option<Comp> = None;
    let mut stack: Vec<Frame> = Vec::new(); // frames inside the current component

    // a read error ends parsing and keeps what we already have
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => {
                let f = frame_of(&e);
                if comp.is_none() {
                    if f.name == "component" {
                        let ty = f.attr("type").unwrap_or("desktop-application");
                        comp = Some(Comp {
                            desktop: ty == "desktop-application",
                            ..Comp::default()
                        });
                        stack.clear();
                    }
                } else {
                    stack.push(f);
                }
            }
            Event::Empty(e) => {
                // an empty <component/> has nothing to keep
                if comp.is_some() {
                    let f = frame_of(&e);
                    let mut path: Vec<String> = stack.iter().map(|s| s.name.clone()).collect();
                    path.push(f.name.clone());
                    if let Some(c) = comp.as_mut() {
                        finish_leaf(c, &path, &f);
                    }
                }
            }
            Event::Text(t) => {
                if comp.is_some()
                    && let Some(top) = stack.last_mut()
                    && let Ok(s) = t.decode()
                {
                    top.text.push_str(&s);
                }
            }
            Event::CData(t) => {
                if comp.is_some()
                    && let Some(top) = stack.last_mut()
                {
                    top.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::GeneralRef(r) => {
                if comp.is_some()
                    && let Some(top) = stack.last_mut()
                    && let Some(s) = resolve_ref(&r)
                {
                    top.text.push_str(&s);
                }
            }
            Event::End(_) => {
                if let Some(f) = stack.pop() {
                    let mut path: Vec<String> = stack.iter().map(|s| s.name.clone()).collect();
                    path.push(f.name.clone());
                    if let Some(c) = comp.as_mut() {
                        finish_leaf(c, &path, &f);
                    }
                } else if let Some(c) = comp.take()
                    && let Some(e) = build(c, icon_dir, source)
                {
                    out.push(e);
                }
            }
            _ => {}
        }
    }
    out
}
