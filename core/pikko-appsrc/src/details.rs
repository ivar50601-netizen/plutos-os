//! The longer half of a listing, for an app's own page: its description,
//! release notes and pictures.
//!
//! A description keeps only paragraphs, list items and headings, as plain text
//! in a flat list. Tags, links and attributes are dropped here, so nothing past
//! this file can mistake a listing for markup.

use crate::appstream::{Frame, frame_of, has_lang, parse_appstream, parse_date, resolve_ref};
use crate::model::{AppEntry, Source, clean};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const BLOCKS_MAX: usize = 60;
pub const NOTE_BLOCKS_MAX: usize = 20;
pub const BLOCK_CHARS_MAX: usize = 1000;
pub const RELEASES_MAX: usize = 5;
pub const PICTURES_MAX: usize = 8;
const FILES_PER_PICTURE_MAX: usize = 12;
const URL_MAX: usize = 1000;

/// Flathub's own main categories.
pub const CATEGORIES: [&str; 11] = [
    "audiovideo",
    "development",
    "education",
    "game",
    "graphics",
    "healthfitness",
    "network",
    "office",
    "science",
    "system",
    "utility",
];

/// Flathub's list of popular apps, of every category.
pub const POPULAR: &str = "popular";

/// Whether `category` takes this word.
pub fn is_list(word: &str) -> bool {
    word == POPULAR || CATEGORIES.contains(&word)
}

/// The first of Flathub's main categories an app says it is in.
pub fn main_category(categories: &[String]) -> Option<&'static str> {
    categories
        .iter()
        .find_map(|c| CATEGORIES.into_iter().find(|k| c.eq_ignore_ascii_case(k)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Text,
    Item,
    Heading,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub date_unix: Option<i64>,
    pub notes: Vec<Block>,
}

/// One size of a picture, still on its server. Only the helper sees these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureFile {
    pub url: String,
    pub width: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Picture {
    pub caption: String,
    pub files: Vec<PictureFile>,
}

impl Picture {
    /// The smallest file at least `want` wide, else the widest there is.
    pub fn best(&self, want: u32) -> Option<&PictureFile> {
        self.files
            .iter()
            .filter(|f| f.width >= want)
            .min_by_key(|f| f.width)
            .or_else(|| self.files.iter().max_by_key(|f| f.width))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Details {
    pub entry: AppEntry,
    pub description: Vec<Block>,
    /// Newest first.
    pub releases: Vec<Release>,
    pub license: Option<String>,
    /// The main one first. Never serialized: no address leaves the helper.
    #[serde(skip)]
    pub pictures: Vec<Picture>,
    /// Set when the icon isn't in a local catalogue.
    #[serde(skip)]
    pub icon_url: Option<String>,
}

impl Details {
    pub fn new(entry: AppEntry) -> Details {
        Details {
            entry,
            description: Vec::new(),
            releases: Vec::new(),
            license: None,
            pictures: Vec::new(),
            icon_url: None,
        }
    }
}

/// One line of text: runs of white space become one space, and control
/// characters and the marks that reorder text invisibly are dropped.
pub fn tidy(s: &str, max: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let safe: String = joined
        .chars()
        .filter(|c| !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .collect();
    clean(&safe, max)
}

/// Adds a block, unless it is empty or the list is full.
pub fn push_block(to: &mut Vec<Block>, max: usize, kind: BlockKind, text: &str) {
    let text = tidy(text, BLOCK_CHARS_MAX);
    if !text.is_empty() && to.len() < max {
        to.push(Block { kind, text });
    }
}

/// Plain text with blank lines between paragraphs and `-`, `*` or `•` items.
pub fn blocks_from_plain(s: &str) -> Vec<Block> {
    fn end(out: &mut Vec<Block>, open: &mut Option<(BlockKind, String)>) {
        if let Some((kind, text)) = open.take() {
            push_block(out, BLOCKS_MAX, kind, &text);
        }
    }
    let mut out = Vec::new();
    let mut open: Option<(BlockKind, String)> = None;
    for line in s.lines() {
        let t = line.trim();
        let item = ["- ", "* ", "• "].iter().find_map(|p| t.strip_prefix(p));
        if t.is_empty() {
            end(&mut out, &mut open);
        } else if let Some(i) = item {
            end(&mut out, &mut open);
            open = Some((BlockKind::Item, i.to_string()));
        } else {
            let (_, text) = open.get_or_insert((BlockKind::Text, String::new()));
            text.push(' ');
            text.push_str(t);
        }
    }
    end(&mut out, &mut open);
    out
}

/// A description written as AppStream markup (what DEP-11 keeps in a string).
pub fn blocks_from_markup(markup: &str) -> Vec<Block> {
    walk(&format!(
        "<component><description>{markup}</description></component>"
    ))
    .description
}

#[derive(Default)]
struct Walk {
    description: Vec<Block>,
    releases: Vec<Release>,
    license: Option<String>,
    pictures: Vec<Picture>,
    // the block being read, and how deep its element is
    block: Option<(usize, BlockKind, String)>,
}

fn block_kind(name: &str) -> Option<BlockKind> {
    match name {
        "p" => Some(BlockKind::Text),
        "li" => Some(BlockKind::Item),
        "heading" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(BlockKind::Heading),
        _ => None,
    }
}

impl Walk {
    fn open(&mut self, stack: &[Frame]) {
        let Some(f) = stack.last() else { return };
        let path: Vec<&str> = stack.iter().map(|s| s.name.as_str()).collect();
        match path.as_slice() {
            ["releases", "release"] => {
                let date = f
                    .attr("timestamp")
                    .and_then(|t| t.trim().parse::<i64>().ok())
                    .or_else(|| f.attr("date").and_then(parse_date));
                self.releases.push(Release {
                    version: tidy(f.attr("version").unwrap_or(""), 60),
                    date_unix: date,
                    notes: Vec::new(),
                });
            }
            ["screenshots", "screenshot"] => {
                let p = Picture::default();
                if f.attr("type") == Some("default") {
                    self.pictures.insert(0, p);
                } else {
                    self.pictures.push(p);
                }
            }
            _ => {}
        }
        let in_text = matches!(
            path.as_slice(),
            ["description", ..] | ["releases", "release", "description", ..]
        );
        if self.block.is_none()
            && in_text
            && let Some(kind) = block_kind(&f.name)
        {
            self.block = Some((stack.len(), kind, String::new()));
        }
    }

    fn close(&mut self, stack: &[Frame], main_open: bool) {
        let Some(f) = stack.last() else { return };
        if self.block.as_ref().is_some_and(|b| b.0 == stack.len())
            && let Some((_, kind, text)) = self.block.take()
        {
            if stack[0].name == "releases" {
                if let Some(r) = self.releases.last_mut() {
                    push_block(&mut r.notes, NOTE_BLOCKS_MAX, kind, &text);
                }
            } else {
                push_block(&mut self.description, BLOCKS_MAX, kind, &text);
            }
        }
        let path: Vec<&str> = stack.iter().map(|s| s.name.as_str()).collect();
        // The default picture was put first; the others go last.
        let picture = if main_open {
            self.pictures.first_mut()
        } else {
            self.pictures.last_mut()
        };
        match path.as_slice() {
            ["project_license"] => self.license = Some(tidy(&f.text, 200)),
            ["screenshots", "screenshot", "caption"] => {
                if let Some(p) = picture {
                    p.caption = tidy(&f.text, 200);
                }
            }
            ["screenshots", "screenshot", "image"] => {
                let url = f.text.trim();
                let width = f.attr("width").and_then(|w| w.parse().ok()).unwrap_or(0);
                if let Some(p) = picture
                    && p.files.len() < FILES_PER_PICTURE_MAX
                    && url.len() <= URL_MAX
                    && url.starts_with("https://")
                {
                    p.files.push(PictureFile {
                        url: url.to_string(),
                        width,
                    });
                }
            }
            _ => {}
        }
    }
}

/// Reads one `<component>`. Translations are skipped, and a broken end keeps
/// what came before it.
fn walk(xml: &str) -> Walk {
    let mut reader = Reader::from_str(xml);
    let mut w = Walk::default();
    let mut inside = false;
    let mut skip = 0usize; // depth inside a translated element
    let mut main_open = false;
    let mut stack: Vec<Frame> = Vec::new();
    while let Ok(ev) = reader.read_event() {
        let add = |w: &mut Walk, stack: &mut Vec<Frame>, s: &str| {
            if let Some((_, _, t)) = w.block.as_mut() {
                t.push_str(s);
            } else if let Some(top) = stack.last_mut() {
                top.text.push_str(s);
            }
        };
        match ev {
            Event::Eof => break,
            Event::Start(e) => {
                let f = frame_of(&e);
                if !inside {
                    inside = f.name == "component";
                } else if skip > 0 || has_lang(&f) {
                    skip += 1;
                } else {
                    if f.name == "screenshot" {
                        main_open = f.attr("type") == Some("default");
                    }
                    stack.push(f);
                    w.open(&stack);
                }
            }
            Event::Empty(e) if inside && skip == 0 => {
                stack.push(frame_of(&e));
                w.open(&stack);
                w.close(&stack, main_open);
                stack.pop();
            }
            Event::End(_) if skip > 0 => skip -= 1,
            Event::End(_) if inside => {
                if stack.is_empty() {
                    break; // </component>
                }
                w.close(&stack, main_open);
                stack.pop();
            }
            Event::Text(t) if inside && skip == 0 => {
                if let Ok(s) = t.decode() {
                    add(&mut w, &mut stack, &s);
                }
            }
            Event::CData(t) if inside && skip == 0 => {
                add(&mut w, &mut stack, &String::from_utf8_lossy(&t));
            }
            Event::GeneralRef(r) if inside && skip == 0 => {
                if let Some(s) = resolve_ref(&r) {
                    add(&mut w, &mut stack, &s);
                }
            }
            _ => {}
        }
    }
    w
}

/// Newest first, at most [`RELEASES_MAX`]; ones without a version are dropped.
pub fn newest(mut releases: Vec<Release>) -> Vec<Release> {
    releases.retain(|r| !r.version.is_empty());
    releases.sort_by_key(|r| std::cmp::Reverse(r.date_unix.unwrap_or(i64::MIN)));
    releases.truncate(RELEASES_MAX);
    releases
}

/// One catalogue component (`<component>…</component>`), or `None` when it is
/// not an app that can be listed.
pub fn parse_details(component: &str, icon_dir: &Path, source: Source) -> Option<Details> {
    let entry = parse_appstream(component, icon_dir, source)
        .into_iter()
        .next()?;
    let w = walk(component);
    let mut d = Details::new(entry);
    d.description = w.description;
    d.releases = newest(w.releases);
    d.license = w.license.filter(|l| !l.is_empty());
    d.pictures = w.pictures;
    d.pictures.retain(|p| !p.files.is_empty());
    d.pictures.truncate(PICTURES_MAX);
    Some(d)
}
