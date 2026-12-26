//! The new tab page: the person's own sites and the pages they read last,
//! from this computer's bookmarks and history only. Like the address bar's
//! suggestions, nothing here has a network path: no picture, no icon and no
//! title is ever fetched for it.

use std::collections::{HashMap, HashSet};

use url::Url;

use crate::bookmarks::Bookmarks;
use crate::history::{History, Visit};
use crate::search::ENGINES;

/// The most sites shown (one row of the page).
pub const MAX_SITES: usize = 6;
/// The most pages under "Carry on reading".
pub const MAX_READING: usize = 4;
/// A site the person hasn't bookmarked is shown once it was opened this often.
const OFTEN: u32 = 2;
/// How many addresses are looked at.
const LOOK_AT: usize = 500;

/// A site to open: a bookmark, or one opened often.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub url: String,
    pub name: String,
}

/// A page read lately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub url: String,
    pub title: String,
    /// The site it is on ("library.example").
    pub site: String,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    pub sites: Vec<Site>,
    pub reading: Vec<Read>,
}

/// What a new tab shows. The bookmarks come first, in the order they were
/// kept, then the sites opened most; one entry a site. The pages are the last
/// ones read, newest first: not a site's front page, not one already shown
/// above, and never a search's results.
pub fn start(history: Option<&History>, bookmarks: Option<&Bookmarks>) -> Start {
    let mut seen: HashSet<String> = HashSet::new();
    let mut sites = Vec::new();
    for b in bookmarks.map(Bookmarks::list).unwrap_or_default() {
        let Some((url, site)) = site_of(&b.url) else {
            continue;
        };
        if sites.len() < MAX_SITES && seen.insert(site.clone()) {
            let named = !b.title.is_empty() && b.title != b.url;
            sites.push(Site {
                name: if named { b.title } else { site },
                url: url.into(),
            });
        }
    }

    let visits: Vec<(Visit, Url, String)> = history
        .map(|h| h.latest(LOOK_AT))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            let (url, site) = site_of(&v.url)?;
            (!is_search(&url)).then_some((v, url, site))
        })
        .collect();
    for site in most_opened(&visits) {
        if sites.len() < MAX_SITES && seen.insert(site.0) {
            sites.push(site.1);
        }
    }

    let above: HashSet<&str> = sites.iter().map(|s| s.url.as_str()).collect();
    let mut titles = HashSet::new();
    let reading = visits
        .iter()
        .filter(|(v, url, site)| {
            url.path() != "/"
                && !v.title.is_empty()
                && !above.contains(url.as_str())
                && titles.insert((site.clone(), v.title.clone()))
        })
        .take(MAX_READING)
        .map(|(v, _, site)| Read {
            url: v.url.clone(),
            title: v.title.clone(),
            site: site.clone(),
            last_ms: v.last_ms,
        })
        .collect();
    Start { sites, reading }
}

/// The sites opened [`OFTEN`] or more, the most opened first, each with the
/// address to open: its front page when that was visited, else its most
/// visited page.
fn most_opened(visits: &[(Visit, Url, String)]) -> Vec<(String, Site)> {
    struct Count<'a> {
        visits: u32,
        last_ms: i64,
        best: &'a (Visit, Url, String),
    }
    let mut by_site: HashMap<&str, Count> = HashMap::new();
    for page in visits {
        let (v, url, site) = page;
        let c = by_site.entry(site).or_insert(Count {
            visits: 0,
            last_ms: v.last_ms,
            best: page,
        });
        c.visits = c.visits.saturating_add(v.visits);
        c.last_ms = c.last_ms.max(v.last_ms);
        let rank = |v: &Visit, u: &Url| (u.path() == "/", v.visits);
        if rank(v, url) > rank(&c.best.0, &c.best.1) {
            c.best = page;
        }
    }
    let mut often: Vec<(&str, Count)> = by_site
        .into_iter()
        .filter(|(_, c)| c.visits >= OFTEN)
        .collect();
    // The name last, so that the order never depends on the map's.
    often.sort_by(|(a, x), (b, y)| (y.visits, y.last_ms, a).cmp(&(x.visits, x.last_ms, b)));
    often
        .into_iter()
        .map(|(site, c)| {
            let (v, url, _) = c.best;
            // A page's title names the page; only the front page's names the site.
            let named = url.path() == "/" && !v.title.is_empty();
            let name = if named {
                v.title.clone()
            } else {
                site.to_owned()
            };
            (
                site.to_owned(),
                Site {
                    url: v.url.clone(),
                    name,
                },
            )
        })
        .collect()
}

/// An address and its site as the page names it: the host without "www.",
/// and the port when it isn't the usual one.
fn site_of(address: &str) -> Option<(Url, String)> {
    let url = Url::parse(address).ok()?;
    let host = url.host_str().filter(|h| !h.is_empty())?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    let site = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    Some((url, site))
}

/// A results page of one of the listed search engines: what was searched for
/// is never put on the page.
fn is_search(url: &Url) -> bool {
    url.query_pairs().any(|(k, _)| k == "q")
        && ENGINES.iter().any(|e| {
            Url::parse(e.url)
                .is_ok_and(|s| s.host_str() == url.host_str() && s.path() == url.path())
        })
}
