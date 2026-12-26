//! The address rules: Podcasts goes online over HTTPS only, and follows a
//! redirect only to another HTTPS address.

use pikko_apps_core::podcasts::normalise_url;

/// The most redirects followed for one fetch.
pub const MAX_REDIRECTS: usize = 5;

/// `address` as the HTTPS address Podcasts fetches: `http`, `feed`, `itpc`,
/// `pcast` and `podcast` addresses are tried as `https`. `None` for anything
/// else (`file:`, `ftp:`, words), and for an address with a user name in it.
pub fn secure(address: &str) -> Option<String> {
    let n = normalise_url(address)?;
    let rest = n
        .strip_prefix("https://")
        .or_else(|| n.strip_prefix("http://"))?;
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    if host.is_empty() || host.contains('@') {
        return None;
    }
    Some(format!("https://{rest}"))
}

/// Where a redirect from `base` to `location` goes: an absolute address, one
/// from the server's root (`/x`), or one beside the current one (`x`).
/// `None` when it isn't HTTPS: a redirect never leaves HTTPS.
pub fn redirect(base: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.chars().any(char::is_control) {
        return None;
    }
    let joined = if location.contains("://") {
        location.to_owned()
    } else {
        let rest = base.strip_prefix("https://")?;
        let host_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let origin = &base[..8 + host_end];
        if let Some(other_host) = location.strip_prefix("//") {
            format!("https://{other_host}")
        } else if location.starts_with('/') {
            format!("{origin}{location}")
        } else {
            let path = rest[host_end..].split(['?', '#']).next().unwrap_or("");
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            format!("{origin}{dir}/{location}")
        }
    };
    let n = normalise_url(&joined)?;
    n.starts_with("https://").then_some(n)
}

/// Whether a download with this `Content-Type` is a sound (or a show's
/// video): `audio/*` or `video/*`; anything else only when the feed already
/// named the file by a known extension (`known`) and the server sends a
/// generic type.
pub fn is_sound(content_type: Option<&str>, known: bool) -> bool {
    let t = content_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if t.starts_with("audio/") || t.starts_with("video/") {
        return true;
    }
    known
        && matches!(
            t.as_str(),
            "" | "application/octet-stream" | "binary/octet-stream"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_goes_online() {
        assert_eq!(
            secure("https://Example.org/feed.xml").as_deref(),
            Some("https://example.org/feed.xml")
        );
        for (from, to) in [
            ("http://example.org/rss", "https://example.org/rss"),
            ("feed://example.org/rss", "https://example.org/rss"),
            ("itpc://example.org/rss", "https://example.org/rss"),
            ("pcast://example.org/rss", "https://example.org/rss"),
            (
                "  https://example.org/a?b=c#top ",
                "https://example.org/a?b=c",
            ),
        ] {
            assert_eq!(secure(from).as_deref(), Some(to), "{from}");
        }
        for bad in [
            "",
            "example.org/rss",
            "file:///etc/passwd",
            "ftp://example.org/rss",
            "javascript:alert(1)",
            "https://user:pw@example.org/rss",
            "https:///rss",
        ] {
            assert_eq!(secure(bad), None, "{bad}");
        }
    }

    #[test]
    fn redirects_stay_on_https() {
        let base = "https://example.org/shows/one/feed.xml?x=1";
        assert_eq!(
            redirect(base, "https://cdn.example.net/f.xml").as_deref(),
            Some("https://cdn.example.net/f.xml")
        );
        assert_eq!(
            redirect(base, "/moved.xml").as_deref(),
            Some("https://example.org/moved.xml")
        );
        assert_eq!(
            redirect(base, "two.xml").as_deref(),
            Some("https://example.org/shows/one/two.xml")
        );
        assert_eq!(
            redirect(base, "//other.org/x").as_deref(),
            Some("https://other.org/x")
        );
        for bad in [
            "http://example.org/feed.xml",
            "ftp://example.org/x",
            "",
            "https://example.org/\nx",
        ] {
            assert_eq!(redirect(base, bad), None, "{bad:?}");
        }
        assert_eq!(redirect("http://example.org/a", "/b"), None);
    }

    #[test]
    fn only_sound_is_kept() {
        assert!(is_sound(Some("audio/mpeg"), false));
        assert!(is_sound(Some("Audio/MP4; charset=x"), false));
        assert!(is_sound(Some("video/mp4"), false));
        assert!(is_sound(Some("application/octet-stream"), true));
        assert!(is_sound(None, true));
        assert!(!is_sound(Some("application/octet-stream"), false));
        assert!(!is_sound(Some("text/html"), true));
        assert!(!is_sound(Some("application/x-mpegurl"), true));
    }
}
