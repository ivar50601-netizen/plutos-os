//! The new tab page's sites and pages, from history and bookmarks alone.

use pikko_browser_core::bookmarks::Bookmarks;
use pikko_browser_core::history::History;
use pikko_browser_core::search::{ENGINES, search_url};
use pikko_browser_core::start::{MAX_READING, MAX_SITES, Start, start};

fn stores(dir: &std::path::Path) -> (History, Bookmarks) {
    (
        History::open(&dir.join("history.sqlite")).unwrap(),
        Bookmarks::open(&dir.join("bookmarks.sqlite")).unwrap(),
    )
}

#[test]
fn a_new_person_has_nothing_to_show() {
    let dir = tempfile::tempdir().unwrap();
    let (h, b) = stores(dir.path());
    assert_eq!(start(Some(&h), Some(&b)), Start::default());
    // Neither store could be opened.
    assert_eq!(start(None, None), Start::default());
}

#[test]
fn bookmarks_come_first_then_the_sites_opened_most() {
    let dir = tempfile::tempdir().unwrap();
    let (h, b) = stores(dir.path());
    b.add("https://www.library.example/hours", "City library")
        .unwrap();
    b.add("https://plain.example/", "https://plain.example/")
        .unwrap();
    // A bookmark's site isn't shown twice.
    h.visit("https://library.example/", "Library", 1).unwrap();
    h.visit("https://library.example/", "Library", 2).unwrap();
    for at in 0..3 {
        h.visit("https://trains.example/times", "Train times", at)
            .unwrap();
    }
    h.visit("https://trains.example/", "Trains", 9).unwrap();
    h.visit("http://localhost:8080/a", "A", 5).unwrap();
    h.visit("http://localhost:8080/a", "A", 6).unwrap();
    h.visit("https://once.example/", "Once", 7).unwrap();

    let sites: Vec<(String, String)> = start(Some(&h), Some(&b))
        .sites
        .into_iter()
        .map(|s| (s.name, s.url))
        .collect();
    let want = [
        ("City library", "https://www.library.example/hours"),
        ("plain.example", "https://plain.example/"),
        ("Trains", "https://trains.example/"),
        ("localhost:8080", "http://localhost:8080/a"),
    ];
    let want: Vec<(String, String)> = want.map(|(n, u)| (n.into(), u.into())).into();
    assert_eq!(sites, want);
}

#[test]
fn the_last_pages_read_are_carried_on() {
    let dir = tempfile::tempdir().unwrap();
    let (h, b) = stores(dir.path());
    b.add("https://kept.example/page", "Kept").unwrap();
    h.visit("https://kept.example/page", "Kept", 50).unwrap();
    h.visit("https://www.bread.example/loaf", "How to price a loaf", 40)
        .unwrap();
    h.visit("https://bread.example/", "Bread", 39).unwrap();
    h.visit("https://bread.example/untitled", "", 38).unwrap();
    h.visit("https://library.example/hours", "Opening hours", 60)
        .unwrap();
    for e in ENGINES {
        h.visit(&search_url(e, "a private matter"), "a private matter", 70)
            .unwrap();
        h.visit(&search_url(e, "a private matter"), "a private matter", 71)
            .unwrap();
    }
    let s = start(Some(&h), Some(&b));
    let reading: Vec<(&str, &str, i64)> = s
        .reading
        .iter()
        .map(|r| (r.title.as_str(), r.site.as_str(), r.last_ms))
        .collect();
    assert_eq!(
        reading,
        [
            ("Opening hours", "library.example", 60),
            ("How to price a loaf", "bread.example", 40)
        ]
    );
    // No search is on the page, not even its engine.
    let sites: Vec<&str> = s.sites.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(sites, ["Kept", "Bread"]);
}

#[test]
fn the_page_stays_short_and_clearing_history_empties_it() {
    let dir = tempfile::tempdir().unwrap();
    let (h, b) = stores(dir.path());
    for n in 0..20 {
        for at in 0..2 {
            let page = format!("https://site{n}.example/page");
            h.visit(&page, &format!("Page {n}"), n * 10 + at).unwrap();
        }
    }
    let s = start(Some(&h), Some(&b));
    assert_eq!(s.sites.len(), MAX_SITES);
    assert_eq!(s.reading.len(), MAX_READING);
    h.clear().unwrap();
    assert_eq!(start(Some(&h), Some(&b)), Start::default());
}
