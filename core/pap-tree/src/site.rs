//! Sites (Task 44a): a web page's rights go by its site, the exact origin
//! the browser itself reports for the page, never what the page says.
//!
//! - A site is an exact origin: `https://mail.example.com` is not
//!   `https://example.com`, and a port other than the usual one is part of
//!   it (`https://example.com:8443`).
//! - Only `https`, and `http` or `https` on `localhost` for developers.
//!   Never `data:`, `blob:`, files, the browser's own pages or a page with
//!   no origin: those have no site, and a page with no site is never read.
//! - A site is written with each label in one alphabet in it (`пример.рф`,
//!   `bücher.de`); a label that mixes alphabets (often a look-alike, "аpple"
//!   with a Cyrillic "а") is written as the browser sends it on the network,
//!   `xn--pple-43d`, so it never looks like another.
//! - Shown to the person ([`Site::host_for`]), a label is in its own
//!   alphabet only when that alphabet is one of the person's languages'
//!   ([`Scripts`]); every other one is `xn--`, so an all-Cyrillic look-alike
//!   such as `аррӏе.com` never passes as a familiar site (design 6.1,
//!   KB ADR-0042).
//! - A site is at most [`MAX_SITE_BYTES`] long; a longer one is no site (its
//!   page is never read, and never asked about).
//! - The full address (path, query, fragment, sign-in) is never kept.
//!
//! Browsers are told apart from other apps by their app id ([`is_browser`]):
//! only a browser's documents are sites. Apps built on a web view (Plutos's
//! own, Electron apps) are apps, not sites.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// A site: `https://<host>[:<port>]`, or the same with `http` for
/// `localhost`. Made only by [`Site::from_url`] or [`Site::parse`], so it is
/// always in that one form.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Site {
    /// As written and shown: `https://bücher.de`.
    shown: String,
    /// The host (and port) as the network writes it: `xn--bcher-kva.de`.
    ascii: String,
}

/// The longest site there is, in bytes (`https://`, host and port). A
/// longer address has no site.
pub const MAX_SITE_BYTES: usize = 255;

/// The longest host kept (DNS's limit).
const MAX_HOST: usize = 253;
/// The longest label of a host.
const MAX_LABEL: usize = 63;

impl Site {
    /// The site of `url`, an address as a browser reports it: None unless
    /// it is `https` (or `http`/`https` on `localhost`) with a host.
    pub fn from_url(url: &str) -> Option<Site> {
        let (scheme, rest) = url.split_once(':')?;
        if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "https" && scheme != "http" {
            return None;
        }
        let rest = rest.strip_prefix("//")?;
        let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
        let authority = &rest[..end];
        if authority
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        // A sign-in in the address is not part of the site.
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        // An IPv6 address: not read (fail closed).
        if host_port.starts_with('[') {
            return None;
        }
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        };
        let port = match port {
            None | Some("") => None,
            Some(p) => {
                if p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n: u32 = p.parse().ok()?;
                if n == 0 || n > u32::from(u16::MAX) {
                    return None;
                }
                Some(n)
            }
        };
        let (ascii, shown) = host_forms(host)?;
        let local = ascii == "localhost" || ascii.ends_with(".localhost") || ascii == "127.0.0.1";
        if scheme == "http" && !local {
            return None;
        }
        let usual = if scheme == "https" { 443 } else { 80 };
        let port = port
            .filter(|p| *p != usual)
            .map_or(String::new(), |p| format!(":{p}"));
        let site = Site {
            shown: format!("{scheme}://{shown}{port}"),
            ascii: format!("{ascii}{port}"),
        };
        (site.shown.len() <= MAX_SITE_BYTES).then_some(site)
    }

    /// A site already written in its one form (a saved file, a message):
    /// None for anything else.
    pub fn parse(s: &str) -> Option<Site> {
        Site::from_url(s).filter(|site| site.shown == s)
    }

    /// The site as written: `https://mail.example.com`.
    pub fn as_str(&self) -> &str {
        &self.shown
    }

    /// The site as people read it: the host, and its port if it has one
    /// (`mail.example.com`, `localhost:8080`, `bücher.de`).
    pub fn host(&self) -> &str {
        self.shown.split_once("://").map_or(&self.shown, |(_, h)| h)
    }

    /// The host (and port) as the network writes it (`xn--bcher-kva.de`).
    pub fn ascii_host(&self) -> &str {
        &self.ascii
    }

    /// The host (and port) as it is shown to a person who reads `scripts`
    /// (KB ADR-0042): an ASCII label as it is; a label in one alphabet in
    /// it only when that alphabet is in `scripts`; every other label, and
    /// one that mixes alphabets, as `xn--`.
    pub fn host_for(&self, scripts: &Scripts) -> String {
        let (host, port) = match self.ascii.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (self.ascii.as_str(), None),
        };
        let mut out: Vec<String> = Vec::new();
        for label in host.split('.') {
            let own = label
                .strip_prefix("xn--")
                .and_then(punydecode)
                .map(|chars| chars.into_iter().collect::<String>())
                .filter(|u| one_alphabet(u) && scripts.reads(u));
            out.push(own.unwrap_or_else(|| label.to_string()));
        }
        let mut shown = out.join(".");
        if let Some(p) = port {
            shown.push(':');
            shown.push_str(p);
        }
        shown
    }

    /// [`Site::host_for`] for the person this session runs for
    /// ([`Scripts::session`]).
    pub fn shown_host(&self) -> String {
        self.host_for(Scripts::session())
    }
}

/// The alphabets a person reads: those of the languages they set in
/// Plutos (KB ADR-0042). ASCII is always read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scripts {
    alphabets: Vec<u32>,
}

impl Scripts {
    /// The alphabets of `languages`, each a locale name or a language code
    /// (`ta_IN.UTF-8`, `ru`, `pt-BR`). A language not known here, `C` and
    /// `POSIX` count as written in the Latin alphabet.
    pub fn of_languages<'a>(languages: impl IntoIterator<Item = &'a str>) -> Scripts {
        let mut alphabets: Vec<u32> = Vec::new();
        for l in languages {
            let code = l
                .split(['_', '-', '.', '@'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if code.is_empty() {
                continue;
            }
            for a in language_alphabets(&code) {
                if !alphabets.contains(a) {
                    alphabets.push(*a);
                }
            }
        }
        Scripts { alphabets }
    }

    /// The person's languages as this session has them: GLib's list
    /// (`LANGUAGE`, then `LC_ALL`, `LC_MESSAGES` and `LANG`), which the
    /// Language & region page sets for the account. None set: English.
    pub fn session() -> &'static Scripts {
        static SESSION: std::sync::OnceLock<Scripts> = std::sync::OnceLock::new();
        SESSION.get_or_init(|| {
            let mut names: Vec<String> = Vec::new();
            for var in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
                if let Ok(v) = std::env::var(var) {
                    names.extend(v.split(':').filter(|s| !s.is_empty()).map(str::to_string));
                }
            }
            if names.is_empty() {
                names.push("en".into());
            }
            Scripts::of_languages(names.iter().map(String::as_str))
        })
    }

    /// Whether every letter of `label` is in an alphabet read here.
    fn reads(&self, label: &str) -> bool {
        label
            .chars()
            .filter_map(alphabet)
            .all(|a| self.alphabets.contains(&a))
    }
}

/// The alphabets (as [`alphabet`] numbers them) a language is written in.
fn language_alphabets(code: &str) -> &'static [u32] {
    match code {
        "el" => &[2],
        "ru" | "uk" | "be" | "bg" | "mk" | "kk" | "ky" | "mn" | "tg" | "tt" | "ba" | "cv"
        | "os" | "ce" | "sah" => &[3],
        // Serbian and Bosnian are written in both.
        "sr" | "bs" => &[1, 3],
        "hy" => &[4],
        "he" | "yi" => &[5],
        "ar" | "fa" | "ur" | "ps" | "sd" | "ug" | "ckb" => &[6],
        "hi" | "mr" | "ne" | "sa" | "kok" | "mai" | "bho" | "doi" | "brx" => &[7],
        "bn" | "as" | "mni" => &[8],
        "pa" => &[9],
        "gu" => &[10],
        "or" => &[11],
        "ta" => &[12],
        "te" => &[13],
        "kn" => &[14],
        "ml" => &[15],
        "si" => &[16],
        "th" => &[17],
        "lo" => &[18],
        "bo" | "dz" => &[19],
        "ka" => &[20],
        "am" | "ti" => &[21],
        "km" => &[22],
        "zh" | "ja" | "ko" => &[23],
        _ => &[1],
    }
}

impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.shown)
    }
}

/// `host` in lower case, every label checked: as the network writes it
/// (ASCII, `xn--` labels), and as it is shown (a label in one alphabet in
/// that alphabet, one that mixes them as `xn--`). An `xn--` label that
/// doesn't decode is no host.
fn host_forms(host: &str) -> Option<(String, String)> {
    if host.is_empty() || host.contains('%') {
        return None;
    }
    let mut ascii: Vec<String> = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    for label in host.split('.') {
        if label.is_empty() {
            return None;
        }
        let label: String = label.nfc().flat_map(char::to_lowercase).nfc().collect();
        let (a, u) = if let Some(code) = label.strip_prefix("xn--") {
            let chars = punydecode(code)?;
            let u: String = chars.iter().collect();
            if u.is_ascii() || u.nfc().collect::<String>() != u {
                return None;
            }
            (label.clone(), u)
        } else if label.is_ascii() {
            (label.clone(), label.clone())
        } else {
            let chars: Vec<char> = label.chars().collect();
            (format!("xn--{}", punycode(&chars)?), label.clone())
        };
        let fine = a.len() <= MAX_LABEL
            && a.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && u.chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_' || is_combining_mark(c));
        if !fine {
            return None;
        }
        shown.push(if !u.is_ascii() && one_alphabet(&u) {
            u
        } else {
            a.clone()
        });
        ascii.push(a);
    }
    let ascii = ascii.join(".");
    (ascii.len() <= MAX_HOST).then_some((ascii, shown.join(".")))
}

/// Whether every letter of `label` is of one alphabet (the Han, kana and
/// Hangul of one language count as one). A letter of an alphabet not known
/// here counts by its Unicode block.
fn one_alphabet(label: &str) -> bool {
    let mut seen: Option<u32> = None;
    for c in label.chars() {
        let Some(s) = alphabet(c) else { continue };
        match seen {
            None => seen = Some(s),
            Some(t) if t == s => {}
            Some(_) => return false,
        }
    }
    true
}

/// The alphabet of a letter, None for digits, '-', '_' and marks.
fn alphabet(c: char) -> Option<u32> {
    let u = u32::from(c);
    if c.is_ascii_digit() || c == '-' || c == '_' || is_combining_mark(c) {
        return None;
    }
    Some(match u {
        0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F | 0x1E00..=0x1EFF => 1,
        0x370..=0x3FF | 0x1F00..=0x1FFF => 2,
        0x400..=0x52F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => 3,
        0x530..=0x58F => 4,
        0x590..=0x5FF => 5,
        0x600..=0x6FF | 0x750..=0x77F | 0x8A0..=0x8FF => 6,
        0x900..=0x97F => 7,
        0x980..=0x9FF => 8,
        0xA00..=0xA7F => 9,
        0xA80..=0xAFF => 10,
        0xB00..=0xB7F => 11,
        0xB80..=0xBFF => 12,
        0xC00..=0xC7F => 13,
        0xC80..=0xCFF => 14,
        0xD00..=0xD7F => 15,
        0xD80..=0xDFF => 16,
        0xE00..=0xE7F => 17,
        0xE80..=0xEFF => 18,
        0xF00..=0xFFF => 19,
        0x10A0..=0x10FF => 20,
        0x1200..=0x137F => 21,
        0x1780..=0x17FF => 22,
        // Han, kana and Hangul.
        0x1100..=0x11FF
        | 0x3040..=0x30FF
        | 0x3130..=0x318F
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7AF => 23,
        // Unknown: an alphabet of its own each time.
        // Not known here: its Unicode block (two blocks are two alphabets).
        _ => 1000 + (u >> 7),
    })
}

const BASE: u32 = 36;
const TMIN: u32 = 1;
const TMAX: u32 = 26;
const INITIAL_N: u32 = 128;
const INITIAL_BIAS: u32 = 72;

fn adapt(delta: u32, points: u32, first: bool) -> u32 {
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;
    let mut delta = if first { delta / DAMP } else { delta / 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((BASE - TMIN) * TMAX) / 2 {
        delta /= BASE - TMIN;
        k += BASE;
    }
    k + (BASE - TMIN + 1) * delta / (delta + SKEW)
}

fn threshold(k: u32, bias: u32) -> u32 {
    if k <= bias {
        TMIN
    } else if k >= bias + TMAX {
        TMAX
    } else {
        k - bias
    }
}

/// RFC 3492's decoding of one label (without the `xn--`).
fn punydecode(input: &str) -> Option<Vec<char>> {
    let (basic, ext) = match input.rfind('-') {
        Some(at) => (&input[..at], &input[at + 1..]),
        None => ("", input),
    };
    if !basic.is_ascii() || ext.is_empty() {
        return None;
    }
    let mut out: Vec<char> = basic.chars().collect();
    let (mut n, mut i, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    let mut digits = ext.bytes().peekable();
    while digits.peek().is_some() {
        let old = i;
        let mut w = 1u32;
        let mut k = BASE;
        loop {
            let d = match digits.next()? {
                b @ b'a'..=b'z' => b - b'a',
                b @ b'A'..=b'Z' => b - b'A',
                b @ b'0'..=b'9' => b - b'0' + 26,
                _ => return None,
            };
            let d = u32::from(d);
            i = i.checked_add(d.checked_mul(w)?)?;
            let t = threshold(k, bias);
            if d < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k += BASE;
        }
        let len = u32::try_from(out.len()).ok()? + 1;
        bias = adapt(i - old, len, old == 0);
        n = n.checked_add(i / len)?;
        i %= len;
        out.insert(usize::try_from(i).ok()?, char::from_u32(n)?);
        i += 1;
    }
    Some(out)
}

/// RFC 3492's encoding of one label (without the `xn--`).
fn punycode(input: &[char]) -> Option<String> {
    fn digit(d: u32) -> char {
        let d = d as u8;
        if d < 26 {
            char::from(b'a' + d)
        } else {
            char::from(b'0' + d - 26)
        }
    }
    let mut out: String = input.iter().filter(|c| c.is_ascii()).collect();
    let basic = u32::try_from(out.len()).ok()?;
    let total = u32::try_from(input.len()).ok()?;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut h) = (INITIAL_N, 0u32, INITIAL_BIAS, basic);
    while h < total {
        let m = input
            .iter()
            .map(|c| u32::from(*c))
            .filter(|c| *c >= n)
            .min()?;
        delta = delta.checked_add((m - n).checked_mul(h + 1)?)?;
        n = m;
        for c in input.iter().map(|c| u32::from(*c)) {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, h + 1, h == basic);
                delta = 0;
                h += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

/// Browsers, by app id (a desktop id, a Wayland app id or a Flatpak id):
/// their documents are sites. Compared without case.
pub const BROWSERS: &[&str] = &[
    "firefox",
    "firefox-esr",
    "firefox_firefox",
    "org.mozilla.firefox",
    "librewolf",
    "io.gitlab.librewolf-community",
    "chromium",
    "chromium-browser",
    "chromium_chromium",
    "org.chromium.Chromium",
    "google-chrome",
    "google-chrome-stable",
    "google-chrome-beta",
    "google-chrome-unstable",
    "com.google.Chrome",
    "brave-browser",
    "com.brave.Browser",
    "microsoft-edge",
    "microsoft-edge-stable",
    "com.microsoft.Edge",
    "vivaldi-stable",
    "com.vivaldi.Vivaldi",
    "opera",
    "com.opera.Opera",
    "org.gnome.Epiphany",
    // Plutos Browser (KB ADR-0041: every page needs its own yes). Its pages
    // are WebKit's, in another process: it stamps each page's site itself
    // ([`SITE_READERS`]); a window read without its own tree fails closed
    // (only its own controls are used).
    "org.pikkoos.Browser",
];

/// The apps that name their pages' sites themselves (Task 45h): their own
/// tree's page nodes carry the site, stamped from the view's own address,
/// never from the page. The helper keeps `Node::site` only in trees from
/// these apps' scenes (by the compositor's identity, exactly), and the shell
/// tells them which sites the person allowed (`plutos_agent_admin_v1`'s
/// `set_sites`). Plutos Browser's ordinary windows; its web apps have no
/// tree of their own yet.
pub const SITE_READERS: &[&str] = &["org.pikkoos.Browser"];

/// Whether app `app_id` (a scene's identity) names its pages' sites itself
/// ([`SITE_READERS`]).
pub fn reads_sites(app_id: &str) -> bool {
    SITE_READERS.contains(&app_id)
}

/// Plutos's ready-made web apps (`pikko-browser --web-app`), one website
/// each: `org.pikkoos.WebApp.GitHub`. They are Plutos Browser's windows under
/// app ids of their own, and a sign-in may take one to any site, so every one
/// is a browser here, whatever follows the prefix: its pages are sites, each
/// needing its own yes. The desktop's list is `pikko_webapps::ready`.
pub const WEB_APP_PREFIX: &str = "org.pikkoos.WebApp.";

/// Whether `app_id` is a browser (see [`BROWSERS`] and [`WEB_APP_PREFIX`]).
pub fn is_browser(app_id: &str) -> bool {
    let id = app_id.trim();
    let id = id.strip_suffix(".desktop").unwrap_or(id);
    let web_app = id
        .get(..WEB_APP_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(WEB_APP_PREFIX));
    !id.is_empty() && (web_app || BROWSERS.iter().any(|b| b.eq_ignore_ascii_case(id)))
}

/// Sites never read, whatever the person says: password managers' web
/// pages, each with every site under it (`<team>.1password.com`,
/// `www.lastpass.com`): a list that keeps things out fails closed. The
/// person's own list (`never-show.toml`'s `sites`) is exact, as grants are.
pub const NEVER_SHOW_SITES: &[&str] = &[
    "https://1password.com",
    "https://1password.eu",
    "https://1password.ca",
    "https://bitwarden.com",
    "https://bitwarden.eu",
    "https://passwords.google.com",
    "https://lastpass.com",
    "https://lastpass.eu",
    "https://keepersecurity.com",
    "https://keepersecurity.eu",
    "https://dashlane.com",
    "https://pass.proton.me",
];

/// Whether `site` (as [`Site`] writes it) is on the built-in never-show
/// list: one of its sites, or any site under one (any port).
pub fn never_shown_builtin(site: &str) -> bool {
    let Some(s) = Site::parse(site) else {
        return false;
    };
    let scheme = s.as_str().split("://").next().unwrap_or("");
    let host = s.ascii_host().split(':').next().unwrap_or("");
    NEVER_SHOW_SITES.iter().any(|e| {
        let Some((es, eh)) = e.split_once("://") else {
            return false;
        };
        es == scheme && (host == eh || host.strip_suffix(eh).is_some_and(|r| r.ends_with('.')))
    })
}

/// The name of a document inside a page that the page's own rights don't
/// cover (another site's frame, or one with no site): one closed node,
/// nothing in it read.
pub fn closed_frame_name(site: Option<&Site>) -> String {
    match site {
        Some(s) => format!("Part of this page belongs to {}", s.host()),
        None => "Part of this page can't be read".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(url: &str) -> Option<String> {
        Site::from_url(url).map(|s| s.as_str().to_string())
    }

    #[test]
    fn punycode_matches_the_rfc() {
        let p = |s: &str| punycode(&s.chars().collect::<Vec<_>>()).unwrap();
        assert_eq!(p("bücher"), "bcher-kva");
        assert_eq!(p("пример"), "e1afmkfd");
        assert_eq!(p("аpple"), "pple-43d");
        let d = |s: &str| punydecode(s).unwrap().into_iter().collect::<String>();
        assert_eq!(d("bcher-kva"), "bücher");
        assert_eq!(d("e1afmkfd"), "пример");
        assert_eq!(d("pple-43d"), "аpple");
        assert_eq!(punydecode("!!"), None);
    }

    #[test]
    fn the_built_in_never_show_list_covers_sites_under_it() {
        for s in [
            "https://my.1password.com",
            "https://acme.1password.com",
            "https://vault.bitwarden.com",
            "https://www.lastpass.com",
            "https://lastpass.com:8443",
        ] {
            assert!(never_shown_builtin(s), "{s}");
        }
        for s in [
            "https://not1password.com",
            "https://1password.com.evil.net",
            "http://localhost",
        ] {
            assert!(!never_shown_builtin(s), "{s}");
        }
    }

    #[test]
    fn the_port_is_kept_only_when_unusual() {
        assert_eq!(
            site("https://example.com:443/x").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            site("https://example.com:8443/x").as_deref(),
            Some("https://example.com:8443")
        );
        assert_eq!(
            site("http://localhost:80/").as_deref(),
            Some("http://localhost")
        );
        assert_eq!(site("https://example.com:0/"), None);
        assert_eq!(site("https://example.com:99999/"), None);
        assert_eq!(site("https://example.com:4x3/"), None);
    }

    #[test]
    fn parse_takes_only_the_one_form() {
        assert!(Site::parse("https://mail.example.com").is_some());
        assert!(Site::parse("https://Mail.example.com").is_none());
        assert!(Site::parse("https://mail.example.com/").is_none());
        assert!(Site::parse("https://mail.example.com:443").is_none());
        assert!(Site::parse("http://mail.example.com").is_none());
    }

    #[test]
    fn browsers_are_known_by_app_id() {
        assert!(is_browser("firefox"));
        assert!(is_browser("org.mozilla.firefox"));
        assert!(is_browser("Firefox.desktop"));
        assert!(is_browser("com.google.Chrome"));
        assert!(is_browser("org.pikkoos.Browser"));
        assert!(
            !is_browser("org.pikkoos.Browser.Private"),
            "never shown at all"
        );
        assert!(is_browser("org.pikkoos.WebApp.GitHub"));
        assert!(is_browser("org.pikkoos.WebApp.GoogleDrive.desktop"));
        assert!(is_browser("org.pikkoos.webapp.gmail"));
        assert!(!is_browser("org.pikkoos.WebApps"));
        assert!(!is_browser("org.pikkoos.Notes"));
        assert!(!is_browser("code"));
        assert!(!is_browser(""));
    }

    /// Only Plutos Browser's own windows name their pages' sites, by its
    /// exact identity: not its private or fill windows, not a web app, not
    /// another browser, not a look-alike.
    #[test]
    fn only_plutos_browser_names_its_sites() {
        assert!(reads_sites("org.pikkoos.Browser"));
        for other in [
            "org.pikkoos.Browser.Private",
            "org.pikkoos.Browser.Fill",
            "org.pikkoos.browser",
            "org.pikkoos.Browser.desktop",
            " org.pikkoos.Browser",
            "org.pikkoos.WebApp.GitHub",
            "firefox",
            "org.pikkoos.Notes",
            "",
        ] {
            assert!(!reads_sites(other), "{other:?}");
        }
    }

    #[test]
    fn never_show_sites_are_written_as_sites() {
        for s in NEVER_SHOW_SITES {
            assert!(Site::parse(s).is_some(), "{s}");
        }
    }
}
