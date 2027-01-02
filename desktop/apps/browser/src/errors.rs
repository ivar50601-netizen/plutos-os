//! The pages the browser shows in a tab when it won't show the site: plain
//! static HTML with no script, no link and no button that goes on to the
//! site anyway. The chrome's Back is the way out.

/// Why the browser shows its own page instead of the site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    /// The site's certificate was not valid (the session's TLS policy fails
    /// the load; nothing lets a person go on).
    Tls,
    /// The sandbox check failed: no web page may run on this computer.
    Refused,
    /// The site couldn't be reached (no answer, no such site, a broken
    /// connection). The browser shows its own page, not WebKit's, so a
    /// failure can never put a page over a newer load (Task 45c's finding).
    Network,
}

/// The tab's title for the page.
pub fn error_title(kind: LoadError) -> &'static str {
    match kind {
        LoadError::Tls => "Can't open this site safely",
        LoadError::Refused => "Web pages are off",
        LoadError::Network => "Can't reach this site",
    }
}

/// What the page says.
pub fn error_words(kind: LoadError) -> &'static str {
    match kind {
        LoadError::Tls => {
            "This site's security certificate isn't valid, so Plutos Browser won't open it."
        }
        LoadError::Refused => "This computer can't run web pages safely.",
        LoadError::Network => {
            "Plutos Browser couldn't reach this site. Check the address, or try again later."
        }
    }
}

/// The page for `kind` at `url`: static HTML, no script (its policy allows
/// none), no link, form or button. `url` is shown as text. It is white, and
/// dark in a private window, like the window around it.
pub fn error_page(kind: LoadError, url: &str, private: bool) -> String {
    let (scheme, ground, ink) = if private {
        ("dark", "#12151C", "#F2F4F8")
    } else {
        ("light", "#FFFFFF", "#12151C")
    };
    let title = error_title(kind);
    let words = error_words(kind);
    let url = escape(url);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
<meta name=\"color-scheme\" content=\"{scheme}\">\
<title>{title}</title>\
<style>\
:root{{color-scheme:{scheme};font-family:Inter,sans-serif;}}\
body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:{ground};color:{ink};}}\
main{{max-width:34rem;padding:2rem;}}\
h1{{font-size:1.25rem;font-weight:600;margin:0 0 .75rem;}}\
p{{font-size:.875rem;line-height:1.43;margin:0 0 .5rem;}}\
.where{{opacity:.75;overflow-wrap:anywhere;}}\
</style></head>\
<body><main><h1>{title}</h1><p>{words}</p><p class=\"where\" dir=\"ltr\">{url}</p></main></body></html>"
    )
}

/// `text` safe inside HTML text.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTROLS: [&str; 9] = [
        "<a",
        "<button",
        "<input",
        "<form",
        "<select",
        "<textarea",
        "<script",
        "href",
        "onclick",
    ];

    #[test]
    fn tls_error_has_no_continue() {
        let page = error_page(LoadError::Tls, "https://self-signed.example/", false);
        assert!(page.contains(
            "This site's security certificate isn't valid, so Plutos Browser won't open it."
        ));
        assert!(page.contains("https://self-signed.example/"));
        let lower = page.to_ascii_lowercase();
        for c in CONTROLS {
            assert!(!lower.contains(c), "{c} in {page}");
        }
        assert!(lower.contains("default-src 'none'"), "no script may run");
    }

    #[test]
    fn refused_says_why() {
        let page = error_page(LoadError::Refused, "", true);
        assert!(page.contains("This computer can't run web pages safely."));
        let lower = page.to_ascii_lowercase();
        for c in CONTROLS {
            assert!(!lower.contains(c), "{c} in {page}");
        }
    }

    #[test]
    fn the_address_is_text_never_markup() {
        let page = error_page(
            LoadError::Tls,
            "https://x.example/\"><script>alert(1)</script><a href=x>",
            false,
        );
        let lower = page.to_ascii_lowercase();
        assert!(!lower.contains("<script"), "{page}");
        assert!(!lower.contains("<a "), "{page}");
        assert!(page.contains("&lt;script&gt;"));
    }
}
