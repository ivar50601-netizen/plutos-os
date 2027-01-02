//! The address bar: what is an address, what is a search, and where
//! suggestions come from (this computer only).

use pikko_browser_core::bookmarks::Bookmarks;
use pikko_browser_core::history::History;
use pikko_browser_core::omnibox::{Input, Omnibox, Suggestion, classify};
use pikko_browser_core::search::{DEFAULT_ENGINE, ENGINES, engine, search_url};

fn addr(s: &str) -> Input {
    Input::Address(s.to_string())
}
fn words(s: &str) -> Input {
    Input::Words(s.to_string())
}

#[test]
fn words_search_addresses_open() {
    assert_eq!(classify("plutos os"), words("plutos os"));
    assert_eq!(classify("example.com"), addr("https://example.com/"));
    assert_eq!(classify("localhost:8080"), addr("http://localhost:8080/"));
    assert_eq!(classify("a.b c"), words("a.b c"));
    assert_eq!(
        classify("javascript:alert(1)"),
        words("javascript:alert(1)")
    );
    // More of the same rules.
    assert_eq!(
        classify("  example.com/a?b=c  "),
        addr("https://example.com/a?b=c")
    );
    assert_eq!(
        classify("https://Example.com"),
        addr("https://example.com/")
    );
    assert_eq!(
        classify("http://127.0.0.1:3000/x"),
        addr("http://127.0.0.1:3000/x")
    );
    assert_eq!(classify("192.168.1.1"), addr("http://192.168.1.1/"));
    assert_eq!(classify("localhost"), addr("http://localhost/"));
    assert_eq!(classify("plutos"), words("plutos"));
    assert_eq!(classify("what is 2.5"), words("what is 2.5"));
    assert_eq!(classify("data:text/html,hi"), words("data:text/html,hi"));
    assert_eq!(classify("file:///etc/passwd"), words("file:///etc/passwd"));
    assert_eq!(classify("about:blank"), words("about:blank"));
    assert_eq!(classify("ftp://example.com/"), words("ftp://example.com/"));
    assert_eq!(classify("example.com:99999"), words("example.com:99999"));
    assert_eq!(classify("2.5"), words("2.5"));
    assert_eq!(classify("bücher.de"), addr("https://xn--bcher-kva.de/"));
    // A leading "?" always searches (the address bar's "Search for" line).
    assert_eq!(classify("? example.com"), words("example.com"));
}

#[test]
fn addresses_in_indian_scripts_open_with_their_vowel_cancelling_signs() {
    let opens = |t: &str| match classify(t) {
        Input::Address(u) => u.starts_with("https://xn--") && u.ends_with('/'),
        Input::Words(_) => false,
    };
    // U+0BCD (Tamil) and U+094D (Devanagari) are combining marks.
    assert!(opens("உதாரணம்.இந்தியா"));
    assert!(opens("हिन्दी.भारत"));
    // Already worked, and must keep working.
    assert!(opens("डाक.भारत"));
    assert!(opens("мвд.рф"));
    assert!(opens("例え.jp"));
    assert!(opens("https://உதாரணம்.இந்தியா/"));
}

#[test]
fn a_mark_alone_or_leading_a_label_is_still_a_search() {
    assert_eq!(classify("hello world"), words("hello world"));
    assert_eq!(classify("\u{94d}"), words("\u{94d}"));
    assert_eq!(classify("\u{94d}.com"), words("\u{94d}.com"));
    assert_eq!(classify("a.\u{94d}\u{94d}"), words("a.\u{94d}\u{94d}"));
    assert_eq!(classify("\u{94d}डाक.भारत"), words("\u{94d}डाक.भारत"));
}

#[test]
fn an_enclosing_mark_does_not_make_a_name() {
    // U+20DD (combining enclosing circle) is a mark, but not a spacing or
    // non-spacing one: only those belong in a name.
    assert_eq!(classify("a\u{20dd}b.com"), words("a\u{20dd}b.com"));
    assert_eq!(classify("डाक.भारत\u{20dd}"), words("डाक.भारत\u{20dd}"));
}

#[test]
fn search_url_encodes_the_words() {
    let ddg = engine(DEFAULT_ENGINE).expect("the default engine is listed");
    assert_eq!(ENGINES[0].id, DEFAULT_ENGINE, "DuckDuckGo comes first");
    assert_eq!(
        search_url(ddg, "plutos os & more"),
        "https://duckduckgo.com/?q=plutos+os+%26+more"
    );
    for e in ENGINES {
        assert!(e.url.starts_with("https://"), "{}: https only", e.id);
        assert_eq!(e.url.matches("{words}").count(), 1, "{}", e.id);
    }
    assert!(engine("nope").is_none());
}

#[test]
fn suggestions_come_from_history_and_bookmarks_only() {
    let dir = tempfile::tempdir().unwrap();
    let history = History::open(&dir.path().join("history.sqlite")).unwrap();
    let bookmarks = Bookmarks::open(&dir.path().join("bookmarks.sqlite")).unwrap();
    let omni = Omnibox::new(&history, &bookmarks);

    // Nothing kept yet: the only suggestion is to search for what was typed.
    assert_eq!(
        omni.suggest("plutos"),
        vec![Suggestion::Search {
            words: "plutos".into()
        }]
    );
    assert!(omni.suggest("   ").is_empty());

    history
        .visit("https://plutos.example/docs", "Plutos docs", 1_000)
        .unwrap();
    history
        .visit("https://other.example/", "Other", 2_000)
        .unwrap();
    bookmarks
        .add("https://plutos.example/blog", "Plutos blog")
        .unwrap();

    let got = omni.suggest("plutos");
    assert_eq!(
        got.first(),
        Some(&Suggestion::Search {
            words: "plutos".into()
        })
    );
    let opens: Vec<&str> = got
        .iter()
        .filter_map(|s| match s {
            Suggestion::Open { url, .. } => Some(url.as_str()),
            Suggestion::Search { .. } => None,
        })
        .collect();
    assert_eq!(opens.len(), 2, "{got:?}");
    assert!(opens.contains(&"https://plutos.example/docs"));
    assert!(opens.contains(&"https://plutos.example/blog"));
    // Bookmarks come before history.
    assert_eq!(opens[0], "https://plutos.example/blog");

    // A typed address is offered first, and the same page is never listed twice.
    history
        .visit("https://plutos.example/", "Plutos", 3_000)
        .unwrap();
    let got = omni.suggest("plutos.example");
    assert_eq!(
        got[0],
        Suggestion::Open {
            url: "https://plutos.example/".into(),
            title: String::new()
        }
    );
    let n = got
        .iter()
        .filter(|s| matches!(s, Suggestion::Open { url, .. } if url == "https://plutos.example/"))
        .count();
    assert_eq!(n, 1, "{got:?}");
    assert_eq!(
        got.last(),
        Some(&Suggestion::Search {
            words: "plutos.example".into()
        })
    );

    // Matching is plain text, never a pattern.
    assert!(
        omni.suggest("%")
            .iter()
            .all(|s| matches!(s, Suggestion::Search { .. }))
    );
    assert!(
        omni.suggest("_")
            .iter()
            .all(|s| matches!(s, Suggestion::Search { .. }))
    );
}
