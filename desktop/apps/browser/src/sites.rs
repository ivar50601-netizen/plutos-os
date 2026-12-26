//! Which sites' pages the browser reads for the assistant (Tasks 45g, 45h).
//!
//! A page is read only when its site is allowed here. This is the browser's
//! own hint, so that it never builds the tree of a page it shouldn't; the
//! helper stays the gate, and drops a page without `see` whatever the browser
//! sends.
//!
//! The shell tells each window which sites the person allowed ([`SiteList`],
//! from the compositor's `plutos_agent_scene_v1.sites`): until a whole list
//! has come, no page is read, and a list that comes later (a site allowed or
//! taken away, in a session or in Settings) takes effect at once. Only a
//! test-hooks build reads, in its place, the sites a test names in
//! [`TEST_SITES_VAR`] ([`TestSites`]).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use pikko_web_host::pap::Site;

/// Test hooks only: the sites (exact origins, comma-separated) whose pages a
/// test-hooks build reads. A release build never looks at it.
pub const TEST_SITES_VAR: &str = "PIKKO_BROWSER_TEST_SITES";

/// Whether the browser may read a page of a site.
pub trait AllowedSites {
    fn allows(&self, site: &Site) -> bool;
    /// One chunk of the shell's list came (`sites`): true when the list
    /// changed. A list the window reads by some other rule ignores it.
    fn take_chunk(&self, chunk: &[u8], flags: u32) -> bool {
        let _ = (chunk, flags);
        false
    }
}

/// No site.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoSites;

impl AllowedSites for NoSites {
    fn allows(&self, _site: &Site) -> bool {
        false
    }
}

/// `sites`' flags.
pub const FIRST: u32 = 1;
pub const LAST: u32 = 2;
/// The longest chunk the compositor passes on; a longer one is no chunk.
pub const MAX_CHUNK: usize = 3072;
/// The most bytes a whole list may take (the compositor's limit for every
/// app's).
pub const MAX_LIST: usize = 64 * 1024;

/// The sites the shell says the person allowed, as the compositor passes
/// them on: chunks of NUL-separated origins, each written in its one form
/// (`Site::parse`), from one flagged first to one flagged last. Only a whole
/// list counts; until one comes, no site is allowed. A chunk that breaks the
/// rules (not a site, too long, no list started) drops the list being built
/// and keeps the last whole one.
#[derive(Debug, Default, Clone)]
pub struct SiteList {
    whole: BTreeSet<Site>,
    building: Option<(BTreeSet<Site>, usize)>,
}

impl SiteList {
    /// Takes one chunk: the whole list when its last chunk arrives, else
    /// None.
    pub fn apply_chunk(&mut self, chunk: &[u8], flags: u32) -> Option<BTreeSet<Site>> {
        if flags & FIRST != 0 {
            self.building = Some((BTreeSet::new(), 0));
        }
        let (mut list, mut bytes) = self.building.take()?;
        if chunk.len() > MAX_CHUNK || bytes + chunk.len() > MAX_LIST {
            return None;
        }
        bytes += chunk.len();
        if !chunk.is_empty() {
            for part in chunk.split(|b| *b == 0) {
                let site = std::str::from_utf8(part).ok().and_then(Site::parse)?;
                list.insert(site);
            }
        }
        if flags & LAST == 0 {
            self.building = Some((list, bytes));
            return None;
        }
        self.whole = list;
        Some(self.whole.clone())
    }

    pub fn allows(&self, site: &Site) -> bool {
        self.whole.contains(site)
    }
}

/// A window's [`SiteList`], kept as its chunks come.
#[derive(Debug, Default)]
pub struct ShellSites(RefCell<SiteList>);

impl AllowedSites for ShellSites {
    fn allows(&self, site: &Site) -> bool {
        self.0.borrow().allows(site)
    }

    fn take_chunk(&self, chunk: &[u8], flags: u32) -> bool {
        let mut list = self.0.borrow_mut();
        let before = list.whole.clone();
        list.apply_chunk(chunk, flags)
            .is_some_and(|now| now != before)
    }
}

/// The sites a test names, each an exact origin: `https://mail.example`
/// covers neither `https://example` nor `https://www.mail.example`.
#[derive(Debug, Default, Clone)]
pub struct TestSites(BTreeSet<Site>);

impl TestSites {
    /// The sites in `list`, comma-separated; anything that isn't a site
    /// written in its one form is left out.
    pub fn parse(list: &str) -> TestSites {
        TestSites(
            list.split(',')
                .map(str::trim)
                .filter_map(Site::parse)
                .collect(),
        )
    }
}

impl AllowedSites for TestSites {
    fn allows(&self, site: &Site) -> bool {
        self.0.contains(site)
    }
}

/// The sites a window reads, given what [`TEST_SITES_VAR`] holds: the
/// shell's ([`ShellSites`]), whatever it holds in a release build.
pub fn for_build(test_sites: Option<&str>) -> Rc<dyn AllowedSites> {
    match test_sites.filter(|_| cfg!(feature = "test-hooks")) {
        Some(list) => Rc::new(TestSites::parse(list)),
        None => Rc::new(ShellSites::default()),
    }
}

/// The sites a window of this process reads ([`for_build`] with the
/// environment's): each window has its own, from its own scene.
pub fn for_this_process() -> Rc<dyn AllowedSites> {
    for_build(std::env::var(TEST_SITES_VAR).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(s: &str) -> Site {
        Site::from_url(s).unwrap()
    }

    #[test]
    fn no_sites_reads_nothing() {
        for s in [
            "https://example.com",
            "http://localhost:8080",
            "https://bücher.de",
        ] {
            assert!(!NoSites.allows(&site(s)), "{s}");
        }
    }

    #[test]
    fn test_sites_are_exact_origins() {
        let t = TestSites::parse(
            " https://mail.example ,http://localhost:8080,junk,,https://a.example/path",
        );
        assert!(t.allows(&site("https://mail.example/inbox")));
        assert!(t.allows(&site("http://localhost:8080/")));
        assert!(!t.allows(&site("https://example")), "not the parent");
        assert!(
            !t.allows(&site("https://www.mail.example")),
            "not a subdomain"
        );
        assert!(
            !t.allows(&site("http://localhost:8081")),
            "not another port"
        );
        assert!(
            !t.allows(&site("https://a.example")),
            "an address is not a site"
        );
    }

    /// A release build never reads the test variable: it reads the sites
    /// the shell names, and none until it has.
    #[cfg(not(feature = "test-hooks"))]
    #[test]
    fn release_build_reads_the_shells_sites_only() {
        let sites = for_build(Some("https://mail.example,http://localhost:8080"));
        assert!(!sites.allows(&site("https://mail.example")));
        assert!(!sites.allows(&site("http://localhost:8080")));
        assert!(sites.take_chunk(b"https://mail.example", FIRST | LAST));
        assert!(sites.allows(&site("https://mail.example")));
        assert!(!sites.allows(&site("http://localhost:8080")));
    }

    fn list(l: &SiteList) -> Vec<String> {
        l.whole.iter().map(|s| s.as_str().to_string()).collect()
    }

    #[test]
    fn nothing_is_allowed_before_a_whole_list() {
        let mut l = SiteList::default();
        assert!(!l.allows(&site("https://mail.example")));
        // A first chunk alone isn't a list yet.
        assert_eq!(l.apply_chunk(b"https://mail.example", FIRST), None);
        assert!(!l.allows(&site("https://mail.example")));
        let whole = l.apply_chunk(b"https://news.example", LAST).unwrap();
        assert_eq!(whole.len(), 2);
        assert!(l.allows(&site("https://mail.example")));
        assert!(l.allows(&site("https://news.example")));
    }

    #[test]
    fn chunks_make_one_list_and_a_new_list_replaces_it() {
        let mut l = SiteList::default();
        l.apply_chunk(b"https://a.example\0http://localhost:8080", FIRST);
        l.apply_chunk(b"https://b.example", 0);
        l.apply_chunk(b"https://c.example", LAST).unwrap();
        assert_eq!(
            list(&l),
            [
                "http://localhost:8080",
                "https://a.example",
                "https://b.example",
                "https://c.example"
            ]
        );
        // The next list is whole on its own: the old one goes.
        l.apply_chunk(b"https://d.example", FIRST | LAST).unwrap();
        assert_eq!(list(&l), ["https://d.example"]);
        // An empty list: one empty chunk, first and last.
        assert_eq!(l.apply_chunk(b"", FIRST | LAST).unwrap().len(), 0);
        assert!(!l.allows(&site("https://d.example")));
    }

    #[test]
    fn malformed_chunk_keeps_the_last_list() {
        let mut l = SiteList::default();
        l.apply_chunk(b"https://a.example", FIRST | LAST).unwrap();
        let bad: [&[u8]; 6] = [
            b"https://b.example/path",
            b"https://B.example",
            b"https://b.example\0\0https://c.example",
            b"mail.example",
            b"https://b.example\0",
            &[0xff, 0xfe],
        ];
        for chunk in bad {
            l.apply_chunk(b"https://x.example", FIRST);
            assert_eq!(l.apply_chunk(chunk, LAST), None, "{chunk:?}");
            assert_eq!(list(&l), ["https://a.example"], "{chunk:?}");
            // The list being built went with it: its next chunk is ignored.
            assert_eq!(l.apply_chunk(b"https://y.example", LAST), None);
            assert_eq!(list(&l), ["https://a.example"]);
        }
        // A chunk with no list started, and one too long.
        assert_eq!(l.apply_chunk(b"https://z.example", LAST), None);
        l.apply_chunk(b"", FIRST);
        let long = vec![b'a'; MAX_CHUNK + 1];
        assert_eq!(l.apply_chunk(&long, LAST), None);
        assert_eq!(list(&l), ["https://a.example"]);
    }

    #[test]
    fn grant_for_one_site_does_not_cover_a_subdomain() {
        let mut l = SiteList::default();
        l.apply_chunk(b"https://example.com", FIRST | LAST).unwrap();
        assert!(l.allows(&site("https://example.com/inbox")));
        for other in [
            "https://mail.example.com",
            "https://www.example.com",
            "https://example.com:8443",
        ] {
            assert!(!l.allows(&site(other)), "{other}");
        }
    }

    #[test]
    fn shell_sites_say_when_the_list_changed() {
        let s = ShellSites::default();
        assert!(s.take_chunk(b"https://a.example", FIRST | LAST));
        assert!(
            !s.take_chunk(b"https://a.example", FIRST | LAST),
            "the same list"
        );
        assert!(!s.take_chunk(b"https://b.example", FIRST), "not whole yet");
        assert!(s.take_chunk(b"", LAST));
        assert!(s.allows(&site("https://b.example")));
        assert!(!s.allows(&site("https://a.example")));
    }

    #[cfg(feature = "test-hooks")]
    #[test]
    fn test_hooks_build_reads_the_named_sites() {
        let sites = for_build(Some("https://mail.example"));
        assert!(sites.allows(&site("https://mail.example")));
        assert!(!sites.allows(&site("https://other.example")));
        assert!(!for_build(None).allows(&site("https://mail.example")));
    }
}
