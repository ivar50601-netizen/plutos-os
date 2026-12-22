//! A show's feed: RSS 2.0 with the iTunes and other common namespaces, and Atom.

use super::{
    MAX_XML_BYTES, attr, inner_text, normalise_url, parse_date, parse_xml, plain_line, plain_text,
    xml_text,
};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// The most episodes read from one feed.
pub const MAX_EPISODES: usize = 10_000;
/// The longest episode ID used, in bytes. Addresses are at most as long.
pub const MAX_ID: usize = 2048;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub title: String,
    pub author: String,
    pub description: String,
    pub link: Option<String>,
    pub image: Option<String>,
    /// `itunes:new-feed-url`: the show has moved there.
    pub new_url: Option<String>,
    /// `itunes:complete`: no more episodes will come.
    pub complete: bool,
    /// The least time between checks the show asks for (`ttl`, `sy:updatePeriod`), in seconds.
    pub min_interval: Option<i64>,
    pub episodes: Vec<FeedEpisode>,
    /// Items that weren't episodes: no audio, the same ID twice, or hidden with `itunes:block`.
    pub skipped: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Audio {
    pub url: String,
    pub bytes: Option<u64>,
    pub mime: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedEpisode {
    /// The `guid` (or Atom `id`); the audio's address when there is none, or an endless one.
    pub id: String,
    pub title: String,
    pub description: String,
    pub published: Option<i64>,
    pub audio: Audio,
    /// In seconds.
    pub duration: Option<u32>,
    pub image: Option<String>,
    pub season: Option<u32>,
    pub number: Option<u32>,
    pub link: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FeedError {
    TooBig,
    /// Not XML at all: a web page, an error message, or a broken file.
    NotXml,
    /// XML, but not RSS or Atom.
    NotAFeed,
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            FeedError::TooBig => "This feed is too big to read.",
            FeedError::NotXml | FeedError::NotAFeed => "This address isn't a podcast feed.",
        })
    }
}

impl std::error::Error for FeedError {}

#[derive(Clone, Copy, PartialEq)]
enum Ns {
    None,
    Itunes,
    Atom,
    Content,
    Sy,
    Media,
    Other,
}

fn ns(n: Node) -> Ns {
    let Some(uri) = n.tag_name().namespace() else {
        return Ns::None;
    };
    let uri = uri.to_ascii_lowercase();
    match uri.trim_end_matches('/') {
        "http://www.itunes.com/dtds/podcast-1.0.dtd" => Ns::Itunes,
        "http://www.w3.org/2005/atom" => Ns::Atom,
        "http://purl.org/rss/1.0/modules/content" => Ns::Content,
        "http://purl.org/rss/1.0/modules/syndication" => Ns::Sy,
        "http://search.yahoo.com/mrss" => Ns::Media,
        _ => Ns::Other,
    }
}

fn is(n: Node, space: Ns, name: &str) -> bool {
    n.is_element() && ns(n) == space && n.tag_name().name().eq_ignore_ascii_case(name)
}

fn child<'a, 'i>(n: Node<'a, 'i>, space: Ns, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(*c, space, name))
}

fn text_of(n: Node, space: Ns, name: &str) -> Option<String> {
    let t = inner_text(child(n, space, name)?);
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn id_of(n: Node, space: Ns, name: &str, audio: &Audio) -> String {
    text_of(n, space, name)
        .filter(|id| id.len() <= MAX_ID)
        .unwrap_or_else(|| audio.url.clone())
}

fn number(n: Node, space: Ns, name: &str) -> Option<u32> {
    text_of(n, space, name)?.parse().ok()
}

fn yes(n: Node, space: Ns, name: &str) -> bool {
    text_of(n, space, name).is_some_and(|t| t.eq_ignore_ascii_case("yes"))
}

/// Reads a feed.
pub fn read(bytes: &[u8]) -> Result<Feed, FeedError> {
    if bytes.len() > MAX_XML_BYTES {
        return Err(FeedError::TooBig);
    }
    let text = xml_text(bytes);
    let doc = parse_xml(&text).ok_or(FeedError::NotXml)?;
    let root = doc.root_element();
    let mut feed = if is(root, Ns::None, "rss") {
        let channel = child(root, Ns::None, "channel").ok_or(FeedError::NotAFeed)?;
        rss(channel)
    } else if is(root, Ns::Atom, "feed") {
        atom(root)
    } else {
        return Err(FeedError::NotAFeed);
    };
    let mut seen = std::collections::HashSet::new();
    let before = feed.episodes.len();
    feed.episodes.retain(|e| seen.insert(e.id.clone()));
    feed.skipped += (before - feed.episodes.len()) as u32;
    if feed.episodes.len() > MAX_EPISODES {
        feed.skipped += (feed.episodes.len() - MAX_EPISODES) as u32;
        feed.episodes.truncate(MAX_EPISODES);
    }
    Ok(feed)
}

fn rss(ch: Node) -> Feed {
    let mut feed = Feed {
        title: text_of(ch, Ns::None, "title")
            .map(|t| plain_line(&t))
            .unwrap_or_default(),
        author: text_of(ch, Ns::Itunes, "author")
            .or_else(|| text_of(ch, Ns::None, "managingEditor"))
            .map(|t| plain_line(&t))
            .unwrap_or_default(),
        description: text_of(ch, Ns::Content, "encoded")
            .or_else(|| text_of(ch, Ns::None, "description"))
            .or_else(|| text_of(ch, Ns::Itunes, "summary"))
            .map(|t| plain_text(&t))
            .unwrap_or_default(),
        link: text_of(ch, Ns::None, "link").and_then(|l| normalise_url(&l)),
        image: child(ch, Ns::Itunes, "image")
            .and_then(|i| attr(i, "href"))
            .and_then(normalise_url)
            .or_else(|| {
                child(ch, Ns::None, "image")
                    .and_then(|i| text_of(i, Ns::None, "url"))
                    .and_then(|u| normalise_url(&u))
            }),
        new_url: text_of(ch, Ns::Itunes, "new-feed-url").and_then(|u| normalise_url(&u)),
        complete: yes(ch, Ns::Itunes, "complete"),
        min_interval: min_interval(ch),
        ..Feed::default()
    };
    for item in ch.children().filter(|c| is(*c, Ns::None, "item")) {
        match rss_item(item) {
            Some(e) => feed.episodes.push(e),
            None => feed.skipped += 1,
        }
    }
    feed
}

fn min_interval(ch: Node) -> Option<i64> {
    let ttl = number(ch, Ns::None, "ttl").map(|m| i64::from(m) * 60);
    let period = text_of(ch, Ns::Sy, "updatePeriod").and_then(|p| {
        let secs: i64 = match p.to_ascii_lowercase().as_str() {
            "hourly" => 3600,
            "daily" => 86_400,
            "weekly" => 7 * 86_400,
            "monthly" => 30 * 86_400,
            "yearly" => 365 * 86_400,
            _ => return None,
        };
        let times = number(ch, Ns::Sy, "updateFrequency").unwrap_or(1).max(1);
        Some(secs / i64::from(times))
    });
    ttl.max(period).filter(|s| *s > 0)
}

fn rss_item(item: Node) -> Option<FeedEpisode> {
    if yes(item, Ns::Itunes, "block") {
        return None;
    }
    let audio = item
        .children()
        .filter(|c| is(*c, Ns::None, "enclosure"))
        .chain(item.children().filter(|c| is(*c, Ns::Media, "content")))
        .find_map(|e| {
            Some(Audio {
                url: normalise_url(attr(e, "url")?)?,
                bytes: attr(e, "length")
                    .or_else(|| attr(e, "fileSize"))
                    .and_then(|l| l.trim().parse().ok())
                    .filter(|n| *n > 0),
                mime: attr(e, "type").map(|t| t.trim().to_ascii_lowercase()),
            })
        })?;
    Some(FeedEpisode {
        id: id_of(item, Ns::None, "guid", &audio),
        title: text_of(item, Ns::None, "title")
            .or_else(|| text_of(item, Ns::Itunes, "title"))
            .map(|t| plain_line(&t))
            .unwrap_or_default(),
        description: text_of(item, Ns::Content, "encoded")
            .or_else(|| text_of(item, Ns::None, "description"))
            .or_else(|| text_of(item, Ns::Itunes, "summary"))
            .map(|t| plain_text(&t))
            .unwrap_or_default(),
        published: text_of(item, Ns::None, "pubDate").and_then(|d| parse_date(&d)),
        duration: text_of(item, Ns::Itunes, "duration").and_then(|d| parse_duration(&d)),
        image: child(item, Ns::Itunes, "image")
            .and_then(|i| attr(i, "href"))
            .and_then(normalise_url),
        season: number(item, Ns::Itunes, "season"),
        number: number(item, Ns::Itunes, "episode"),
        link: text_of(item, Ns::None, "link").and_then(|l| normalise_url(&l)),
        audio,
    })
}

fn atom(feed_el: Node) -> Feed {
    let mut feed = Feed {
        title: text_of(feed_el, Ns::Atom, "title")
            .map(|t| plain_line(&t))
            .unwrap_or_default(),
        author: child(feed_el, Ns::Atom, "author")
            .and_then(|a| text_of(a, Ns::Atom, "name"))
            .map(|t| plain_line(&t))
            .unwrap_or_default(),
        description: text_of(feed_el, Ns::Atom, "subtitle")
            .map(|t| plain_text(&t))
            .unwrap_or_default(),
        link: atom_link(feed_el, "alternate"),
        image: text_of(feed_el, Ns::Atom, "logo")
            .or_else(|| text_of(feed_el, Ns::Atom, "icon"))
            .and_then(|u| normalise_url(&u)),
        ..Feed::default()
    };
    for entry in feed_el.children().filter(|c| is(*c, Ns::Atom, "entry")) {
        match atom_entry(entry) {
            Some(e) => feed.episodes.push(e),
            None => feed.skipped += 1,
        }
    }
    feed
}

fn atom_link(n: Node, rel: &str) -> Option<String> {
    n.children()
        .filter(|c| is(*c, Ns::Atom, "link"))
        .find(|l| attr(*l, "rel").unwrap_or("alternate") == rel)
        .and_then(|l| attr(l, "href"))
        .and_then(normalise_url)
}

fn atom_entry(entry: Node) -> Option<FeedEpisode> {
    let enclosure = entry
        .children()
        .filter(|c| is(*c, Ns::Atom, "link"))
        .find(|l| attr(*l, "rel") == Some("enclosure"))?;
    let audio = Audio {
        url: normalise_url(attr(enclosure, "href")?)?,
        bytes: attr(enclosure, "length")
            .and_then(|l| l.trim().parse().ok())
            .filter(|n| *n > 0),
        mime: attr(enclosure, "type").map(|t| t.trim().to_ascii_lowercase()),
    };
    Some(FeedEpisode {
        id: id_of(entry, Ns::Atom, "id", &audio),
        title: text_of(entry, Ns::Atom, "title")
            .map(|t| plain_line(&t))
            .unwrap_or_default(),
        description: text_of(entry, Ns::Atom, "content")
            .or_else(|| text_of(entry, Ns::Atom, "summary"))
            .map(|t| plain_text(&t))
            .unwrap_or_default(),
        published: text_of(entry, Ns::Atom, "published")
            .or_else(|| text_of(entry, Ns::Atom, "updated"))
            .and_then(|d| parse_date(&d)),
        duration: text_of(entry, Ns::Itunes, "duration").and_then(|d| parse_duration(&d)),
        image: None,
        season: None,
        number: None,
        link: atom_link(entry, "alternate"),
        audio,
    })
}

/// `itunes:duration` in the forms feeds use: `3600`, `3600.5`, `62:03`, `1:02:03`, `01:02:03.250`.
/// Seconds, rounded down; more than 1,000 hours is a mistake and reads as unknown.
pub fn parse_duration(s: &str) -> Option<u32> {
    let s = s.trim();
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let last = parts.last()?;
    let whole = last.split_once('.').map_or(*last, |(w, frac)| {
        if frac.chars().all(|c| c.is_ascii_digit()) {
            w
        } else {
            ""
        }
    });
    let mut secs: u64 = 0;
    for (i, p) in parts.iter().enumerate() {
        let p = if i == parts.len() - 1 { whole } else { p };
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) || p.len() > 7 {
            return None;
        }
        let n: u64 = p.parse().ok()?;
        // Minutes and seconds after the first part are below 60.
        if i > 0 && n >= 60 {
            return None;
        }
        secs = secs * 60 + n;
    }
    (secs <= 1000 * 3600).then_some(secs as u32)
}
