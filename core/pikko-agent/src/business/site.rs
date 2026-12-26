//! Reading a business's public site as text (SPEC-0037, approach A): only
//! the address the person typed, `https` only, at most 5 pages, 1 MB a page
//! and 20 seconds in all; never this computer or the home network; no
//! cookies, no sign-in, no scripts. The text is kept in memory only.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use async_trait::async_trait;
pub use reqwest::Url;

pub const MAX_PAGES: usize = 5;
pub const MAX_PAGE_BYTES: usize = 1_000_000;
pub const TOTAL_TIME: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SiteError {
    #[error("I only read sites whose address starts with https.")]
    NotHttps,
    #[error("That address is on this computer or your home network, so I won't read it.")]
    Private,
    #[error("{0}")]
    Address(String),
    #[error("It sent me to another site, so I stopped.")]
    OtherSite,
    #[error("{0}")]
    Unreadable(String),
    #[error("It took too long to answer.")]
    TooSlow,
}

/// The site the person typed: its front page and its exact host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    front: Url,
    host: String,
}

impl Site {
    pub fn front(&self) -> &Url {
        &self.front
    }
    pub fn host(&self) -> &str {
        &self.host
    }
}

/// One page read: where it is, what the person would call it, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub url: Url,
    /// "the front page", or the words of the link that led here.
    pub label: String,
    pub html: String,
    pub text: String,
}

/// What one request brought back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub status: u16,
    pub location: Option<String>,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Gets one address. The real one is [`HttpFetcher`]; tests use saved pages.
#[async_trait]
pub trait Fetcher: Send + Sync {
    async fn get(&self, url: &Url) -> Result<Fetched, SiteError>;
}

/// The most redirects followed for one page, each on the same site.
const MAX_REDIRECTS: usize = 3;
/// One request may take this long.
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// Words in a link (its text or its path) that point to a page worth reading.
const GOOD_LINK_WORDS: &[&str] = &[
    "about",
    "contact",
    "menu",
    "price",
    "prices",
    "pricing",
    "services",
    "service",
    "hours",
    "opening",
    "lessons",
    "fees",
    "rates",
    "find-us",
    "find us",
    "visit",
    "work-with-me",
];
/// Names that are always this computer or the home network.
const LOCAL_SUFFIXES: &[&str] = &[
    ".localhost",
    ".local",
    ".internal",
    ".lan",
    ".home.arpa",
    ".home",
];

fn address(why: &str) -> SiteError {
    SiteError::Address(why.into())
}

/// The site behind what the person typed: `maya.example` is
/// `https://maya.example/`. Refused: another scheme, sign-in details, a
/// port but 443, a name or address on this computer or the home network.
pub fn parse_site(input: &str) -> Result<Site, SiteError> {
    let t = input.trim().trim_end_matches(['.', ',', ';', '!', '?']);
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return Err(address("Give me just the website's address."));
    }
    let with_scheme = match t.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("https") => t.to_string(),
        Some(_) => return Err(SiteError::NotHttps),
        None => format!("https://{t}"),
    };
    let mut url = Url::parse(&with_scheme)
        .map_err(|_| address("That doesn't look like a website's address."))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(address(
            "Give me the address without a name or password in it.",
        ));
    }
    if url.port().is_some_and(|p| p != 443) {
        return Err(address("I only read sites on the usual https port."));
    }
    // The parser has already written an IP address in its plain form.
    let Some(h) = url.host_str().map(str::to_ascii_lowercase) else {
        return Err(address("That doesn't look like a website's address."));
    };
    let literal = h
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .and_then(|v| v.parse::<Ipv6Addr>().ok().map(IpAddr::V6))
        .or_else(|| h.parse::<Ipv4Addr>().ok().map(IpAddr::V4));
    let host = match literal {
        Some(ip) if !is_public_ip(ip) => return Err(SiteError::Private),
        Some(_) => h,
        None if h == "localhost" || LOCAL_SUFFIXES.iter().any(|s| h.ends_with(s)) => {
            return Err(SiteError::Private);
        }
        None if !h.contains('.') => {
            return Err(address("That doesn't look like a website's address."));
        }
        None => h,
    };
    url.set_fragment(None);
    Ok(Site { front: url, host })
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (18..20).contains(&b))
        || (a == 192 && b == 0 && c == 0))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    let s = ip.segments();
    // NAT64 (64:ff9b::/96) carries a v4 address: judge that one.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        let o = ip.octets();
        return public_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        || s[..6] == [0, 0, 0, 0, 0, 0]
        || (s[0] == 0x2001 && s[1] == 0x0db8))
}

/// False for this computer, the home network, and addresses that reach no one.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn same_site(url: &Url, site: &Site) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(&site.host))
        && url.port().is_none_or(|p| p == 443)
        && url.username().is_empty()
        && url.password().is_none()
}

/// One page, following redirects on the same site only.
async fn fetch_page(f: &dyn Fetcher, site: &Site, start: &Url) -> Result<(Url, String), SiteError> {
    let mut url = start.clone();
    for _ in 0..=MAX_REDIRECTS {
        let got = f.get(&url).await?;
        if (300..400).contains(&got.status) {
            let next = got
                .location
                .as_deref()
                .and_then(|l| url.join(l).ok())
                .ok_or_else(|| SiteError::Unreadable("It sent me nowhere.".into()))?;
            if !same_site(&next, site) {
                return Err(SiteError::OtherSite);
            }
            url = next;
            url.set_fragment(None);
            continue;
        }
        if got.status != 200 {
            return Err(SiteError::Unreadable(format!(
                "The page answered with an error ({}).",
                got.status
            )));
        }
        let html_type = got.content_type.as_deref().is_none_or(|t| {
            let t = t.to_ascii_lowercase();
            t.starts_with("text/html") || t.starts_with("application/xhtml+xml")
        });
        if !html_type {
            return Err(SiteError::Unreadable("That isn't a web page.".into()));
        }
        let mut body = got.body;
        body.truncate(MAX_PAGE_BYTES);
        return Ok((url, String::from_utf8_lossy(&body).into_owned()));
    }
    Err(SiteError::Unreadable("It sent me round in circles.".into()))
}

/// The links on the front page worth reading: same site, by their words.
fn pick_links(front: &Url, html: &str, site: &Site) -> Vec<(Url, String)> {
    let mut out: Vec<(usize, Url, String)> = Vec::new();
    for link in super::html::links_of(html) {
        let Ok(mut url) = front.join(&link.href) else {
            continue;
        };
        url.set_fragment(None);
        url.set_query(None);
        if !same_site(&url, site) || url.path() == front.path() {
            continue;
        }
        if out.iter().any(|(_, u, _)| u == &url) {
            continue;
        }
        let words = format!("{} {}", link.text, url.path()).to_lowercase();
        let score = GOOD_LINK_WORDS
            .iter()
            .filter(|w| words.contains(*w))
            .count();
        if score == 0 {
            continue;
        }
        let mut label: String = link.text.chars().take(40).collect();
        if label.trim().is_empty() {
            label = url.path().trim_matches('/').chars().take(40).collect();
        }
        out.push((score, url, label));
    }
    // The best first; equal ones in page order.
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter()
        .take(MAX_PAGES - 1)
        .map(|(_, u, l)| (u, l))
        .collect()
}

/// The front page and up to 4 linked pages of the same site, within
/// [`TOTAL_TIME`]. The front page must be read; any other may be skipped.
pub async fn read_site(f: &dyn Fetcher, site: &Site) -> Result<Vec<Page>, SiteError> {
    let deadline = tokio::time::Instant::now() + TOTAL_TIME;
    let (front, html) = tokio::time::timeout_at(deadline, fetch_page(f, site, &site.front))
        .await
        .map_err(|_| SiteError::TooSlow)??;
    let links = pick_links(&front, &html, site);
    let mut pages = vec![Page {
        text: super::html::text_of(&html),
        url: front,
        label: "the front page".into(),
        html,
    }];
    for (url, label) in links {
        match tokio::time::timeout_at(deadline, fetch_page(f, site, &url)).await {
            Err(_) => break,
            Ok(Err(_)) => continue,
            Ok(Ok((url, html))) => {
                if pages.iter().any(|p| p.url == url) {
                    continue;
                }
                pages.push(Page {
                    text: super::html::text_of(&html),
                    url,
                    label,
                    html,
                });
            }
        }
    }
    Ok(pages)
}

/// Reads over the network: each request looks the name up, refuses it if
/// any address is on this computer or the home network, and then connects
/// only to the addresses it checked. No proxy, no cookies, no redirects
/// followed by the client (`read_site` checks each one).
#[derive(Debug, Default)]
pub struct HttpFetcher {
    /// Test builds only: every request goes to this local origin instead.
    test_origin: Option<Url>,
}

impl HttpFetcher {
    pub fn new() -> Self {
        HttpFetcher::default()
    }

    /// Sends every request to `origin` (a test server on this computer),
    /// keeping the path. The address checks are skipped for it.
    #[cfg(feature = "test-hooks")]
    pub fn with_test_origin(origin: Url) -> Self {
        HttpFetcher {
            test_origin: Some(origin),
        }
    }

    async fn checked_addrs(url: &Url) -> Result<(String, Vec<SocketAddr>), SiteError> {
        if url.scheme() != "https" {
            return Err(SiteError::NotHttps);
        }
        let host = url
            .host_str()
            .ok_or_else(|| address("That doesn't look like a website's address."))?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 443))
            .await
            .map_err(|_| SiteError::Unreadable("I couldn't find that site.".into()))?
            .collect();
        if addrs.is_empty() {
            return Err(SiteError::Unreadable("I couldn't find that site.".into()));
        }
        if addrs.iter().any(|a| !is_public_ip(a.ip())) {
            return Err(SiteError::Private);
        }
        Ok((host, addrs))
    }
}

#[async_trait]
impl Fetcher for HttpFetcher {
    async fn get(&self, url: &Url) -> Result<Fetched, SiteError> {
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent("Plutos")
            .timeout(REQUEST_TIME)
            .connect_timeout(Duration::from_secs(5));
        let target = match &self.test_origin {
            Some(origin) => {
                let mut t = origin.clone();
                t.set_path(url.path());
                t.set_query(url.query());
                t
            }
            None => {
                let (host, addrs) = Self::checked_addrs(url).await?;
                if url
                    .host_str()
                    .is_some_and(|h| h.parse::<IpAddr>().is_err() && !h.starts_with('['))
                {
                    builder = builder.resolve_to_addrs(&host, &addrs);
                }
                builder = builder.https_only(true);
                url.clone()
            }
        };
        let unreadable = |_| SiteError::Unreadable("I couldn't reach that site.".into());
        let client = builder.build().map_err(unreadable)?;
        let mut resp = client
            .get(target)
            .header(reqwest::header::ACCEPT, "text/html")
            .send()
            .await
            .map_err(unreadable)?;
        let header = |name: reqwest::header::HeaderName| {
            resp.headers()
                .get(name)
                .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
                .map(str::to_string)
        };
        let location = header(reqwest::header::LOCATION);
        let content_type = header(reqwest::header::CONTENT_TYPE);
        let status = resp.status().as_u16();
        let mut body = Vec::new();
        while body.len() <= MAX_PAGE_BYTES {
            match resp.chunk().await {
                Ok(Some(c)) => body.extend_from_slice(&c),
                Ok(None) => break,
                Err(_) if body.is_empty() => {
                    return Err(SiteError::Unreadable("The page stopped half way.".into()));
                }
                Err(_) => break,
            }
        }
        body.truncate(MAX_PAGE_BYTES);
        Ok(Fetched {
            status,
            location,
            content_type,
            body,
        })
    }
}
