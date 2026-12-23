use pikko_apps_core::podcasts::feed::{self, FeedError, parse_duration};
use pikko_apps_core::podcasts::library::*;
use pikko_apps_core::podcasts::opml;
use pikko_apps_core::podcasts::refresh::{
    self, AFTER_FAILURE, AT_MOST, Answer, EVERY, Response, State,
};
use pikko_apps_core::podcasts::{normalise_url, parse_date, plain_line, plain_text};
use std::time::{Duration, SystemTime};
use tempfile::tempdir;

fn sample(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/data/podcasts/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// Tue, 08 Jun 2027 06:00:00 GMT, when episode 3 came out.
const EP3: i64 = 1_812_434_400;
const DAY: i64 = 86_400;

// Feeds

#[test]
fn a_hosted_rss_feed() {
    let f = feed::read(&sample("hosted.xml")).unwrap();
    assert_eq!(f.title, "Garden Talk (made up)");
    assert_eq!(f.author, "Ana & Ben");
    assert_eq!(
        f.description,
        "Two friends talk about small gardens.\n\nEvery week & sometimes more."
    );
    assert_eq!(
        f.image.as_deref(),
        Some("https://cdn.example.com/garden/cover.jpg")
    );
    assert_eq!(
        f.link.as_deref(),
        Some("https://podcast.example.com/garden")
    );
    assert_eq!(f.min_interval, Some(3600));
    assert_eq!((f.new_url, f.complete), (None, false));
    // A post without audio, a hidden episode, and the same ID twice.
    assert_eq!(f.skipped, 3);
    let ids: Vec<&str> = f.episodes.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "garden-0003",
            "garden-0002",
            "https://cdn.example.com/garden/ep1.mp3"
        ]
    );

    let e3 = &f.episodes[0];
    assert_eq!(e3.title, "Ep. 3: Tomatoes & patience");
    assert_eq!(
        e3.description,
        "We grow tomatoes on a balcony.\n\n• Pots\n• Sun\n\nLinks: our site — thanks!"
    );
    assert_eq!(e3.published, Some(EP3));
    assert_eq!(
        e3.audio.url,
        "https://cdn.example.com/garden/ep3.mp3?source=feed"
    );
    assert_eq!(e3.audio.bytes, Some(24_000_000));
    assert_eq!(e3.audio.mime.as_deref(), Some("audio/mpeg"));
    assert_eq!(
        (e3.duration, e3.season, e3.number),
        (Some(2467), Some(1), Some(3))
    );

    let e2 = &f.episodes[1];
    assert_eq!(
        e2.description,
        "Plain text,\nwith its own lines.\n\nAnd a paragraph."
    );
    assert_eq!((e2.audio.bytes, e2.duration), (None, Some(2400)));
    assert_eq!(e2.published, Some(EP3 - 7 * DAY));

    // A two-digit year, no seconds, a zone name and the wrong weekday.
    let e1 = &f.episodes[2];
    assert_eq!(e1.published, Some(1_811_242_800));
    assert_eq!(e1.duration, Some(2300));
}

#[test]
fn a_feed_that_moved_and_finished() {
    let f = feed::read(&sample("moved.xml")).unwrap();
    assert_eq!(
        f.new_url.as_deref(),
        Some("https://new.example.org/garden/feed")
    );
    assert!(f.complete);
    // Twice a day.
    assert_eq!(f.min_interval, Some(12 * 3600));
}

#[test]
fn an_atom_feed() {
    let f = feed::read(&sample("atom.xml")).unwrap();
    assert_eq!(f.title, "Night Sky Notes (made up)");
    assert_eq!(f.author, "Observatory Club");
    assert_eq!(f.description, "What to look for this month.");
    assert_eq!(f.link.as_deref(), Some("https://sky.example.net/"));
    assert_eq!(f.image.as_deref(), Some("https://sky.example.net/logo.png"));
    assert_eq!((f.episodes.len(), f.skipped), (2, 1));
    let e = &f.episodes[0];
    assert_eq!(e.audio.url, "https://sky.example.net/audio/june.opus");
    assert_eq!(e.audio.bytes, Some(9_000_000));
    assert_eq!(e.id, "urn:uuid:1225c695-cfb8-4ebb-aaaa-80da344efa6a");
    assert_eq!(e.published, Some(1_811_953_802));
    assert_eq!(e.duration, Some(3723));
    assert_eq!(e.description, "Three bright stars.");
    assert_eq!(e.audio.mime.as_deref(), Some("audio/opus"));
    assert_eq!(e.link.as_deref(), Some("https://sky.example.net/june"));
    // No published date: when it was last changed. A link without rel is the page (RFC 4287).
    let may = &f.episodes[1];
    assert_eq!(may.published, Some(1_809_216_000));
    assert_eq!(may.link.as_deref(), Some("https://sky.example.net/may"));
}

#[test]
fn a_feed_that_asks_twice_is_checked_as_seldom_as_it_asks() {
    // ttl says an hour, sy says once a day: the longer one wins.
    let rss = br#"<rss version="2.0" xmlns:sy="http://purl.org/rss/1.0/modules/syndication/">
      <channel><title>T</title><ttl>60</ttl>
        <sy:updatePeriod>daily</sy:updatePeriod><sy:updateFrequency>1</sy:updateFrequency>
        <item><guid>a</guid><enclosure url="https://x.example/a.mp3" type="audio/mpeg"/></item>
      </channel></rss>"#;
    assert_eq!(feed::read(rss).unwrap().min_interval, Some(86_400));
}

#[test]
fn a_feed_with_too_many_episodes_is_cut() {
    let mut rss = String::from("<rss version=\"2.0\"><channel><title>T</title>");
    for i in 0..=feed::MAX_EPISODES {
        rss.push_str(&format!(
            "<item><guid>{i}</guid><enclosure url=\"https://x.example/{i}.mp3\" type=\"audio/mpeg\"/></item>"
        ));
    }
    rss.push_str("</channel></rss>");
    let f = feed::read(rss.as_bytes()).unwrap();
    assert_eq!((f.episodes.len(), f.skipped), (feed::MAX_EPISODES, 1));
}

#[test]
fn an_endless_id_is_not_used() {
    let id = |n: usize| {
        let rss = format!(
            "<rss version=\"2.0\"><channel><item><guid>{}</guid>\
             <enclosure url=\"https://a.example/1.mp3\"/></item></channel></rss>",
            "x".repeat(n)
        );
        feed::read(rss.as_bytes()).unwrap().episodes.remove(0).id
    };
    assert_eq!(id(feed::MAX_ID).len(), feed::MAX_ID);
    assert_eq!(id(feed::MAX_ID + 1), "https://a.example/1.mp3");
}

#[test]
fn feeds_in_other_encodings_and_old_ones_with_a_doctype() {
    let f = feed::read(&sample("latin1.xml")).unwrap();
    assert_eq!(f.title, "Café Klänge (made up)");
    assert_eq!(f.episodes[0].title, "Épisode un");
    let f = feed::read(&sample("old.xml")).unwrap();
    assert_eq!(f.title, "Old Radio Hour (made up)");
    assert_eq!(f.episodes[0].id, "http://old.example.com/1.mp3");
    assert_eq!(
        f.episodes[0].link.as_deref(),
        Some("http://old.example.com/1")
    );
    // UTF-16 with a byte order mark.
    let text = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><rss><channel><title>Ünï</title></channel></rss>";
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(feed::read(&bytes).unwrap().title, "Ünï");
}

#[test]
fn a_long_start_never_cuts_a_character_in_two() {
    // Byte 4,096 is in the middle of an "é".
    let mut x = String::from("<?xml version=\"1.0\"?><!-- ");
    x.push_str(&"a".repeat(4095 - x.len()));
    x.push_str(&"é".repeat(10));
    x.push_str(" --><rss><channel><title>Long</title></channel></rss>");
    assert!(!x.is_char_boundary(4096));
    assert_eq!(feed::read(x.as_bytes()).unwrap().title, "Long");
}

#[test]
fn what_isnt_a_feed_is_refused() {
    assert_eq!(
        feed::read(&sample("not-a-feed.html")),
        Err(FeedError::NotAFeed)
    );
    assert_eq!(feed::read(b"Service unavailable"), Err(FeedError::NotXml));
    assert_eq!(
        feed::read(b"<rss><channel><title>cut off"),
        Err(FeedError::NotXml)
    );
    assert_eq!(
        feed::read(b"<rss version=\"2.0\"/>"),
        Err(FeedError::NotAFeed)
    );
    assert_eq!(
        feed::read(&vec![b' '; (64 << 20) + 1]),
        Err(FeedError::TooBig)
    );
}

#[test]
fn a_feed_built_to_eat_memory_is_refused_quickly() {
    let mut x =
        String::from("<?xml version=\"1.0\"?>\n<!DOCTYPE rss [\n<!ENTITY a \"aaaaaaaaaa\">\n");
    for i in 1..10 {
        let prev = if i == 1 {
            "a".to_string()
        } else {
            format!("a{}", i - 1)
        };
        x.push_str(&format!(
            "<!ENTITY a{i} \"{}\">\n",
            format!("&{prev};").repeat(10)
        ));
    }
    x.push_str("]>\n<rss><channel><title>&a9;</title></channel></rss>");
    let t = std::time::Instant::now();
    assert_eq!(feed::read(x.as_bytes()), Err(FeedError::NotXml));
    assert!(t.elapsed() < Duration::from_secs(1));
}

/// Reads a feed on a thread of its own, so one that hangs fails the test.
fn read_in_time(feed: String) -> Result<feed::Feed, FeedError> {
    let (done, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(feed::read(feed.as_bytes())));
    read.recv_timeout(Duration::from_secs(10))
        .expect("read in ten seconds")
}

#[test]
fn a_feed_built_to_take_for_ever_is_read_or_refused_in_time() {
    let with = |title: &str, text: &str| {
        format!(
            "<rss><channel><title><![CDATA[{title}]]></title>\
             <description><![CDATA[{text}]]></description></channel></rss>"
        )
    };
    let open = "< ".repeat(1 << 20);
    let read = read_in_time(with("Garden", &format!("<b>x</b>{open}>"))).unwrap();
    assert!(read.description.starts_with("x< < <"));
    let read = read_in_time(with(&format!("Garden {}>", "<x".repeat(1 << 20)), "")).unwrap();
    assert!(read.title.starts_with("Garden <x<x"));

    let many = |n, of: &dyn Fn(usize) -> String| -> String { (0..n).map(of).collect() };
    for tag in [
        format!("<rss {}>", many(200_000, &|i| format!("a{i}='' "))),
        format!("<rss {}>", many(200_000, &|i| format!("xmlns:a{i}='b' "))),
        // Each one has the names of all those around it.
        many(20_000, &|i| format!("<a xmlns:n{i}='{i}'>")),
    ] {
        assert_eq!(read_in_time(tag), Err(FeedError::NotXml));
    }
}

#[test]
fn a_tag_in_a_comment_or_a_text_is_no_tag() {
    let names: String = (0..100).map(|i| format!("a{i}='' ")).collect();
    let feed = format!(
        "<?xml version='1.0'?><!-- <a {names}> --><rss><channel><title>A &lt; b</title>\
         <description><![CDATA[<p {names}>Fine</p>]]></description></channel></rss>"
    );
    let feed = read_in_time(feed).unwrap();
    assert_eq!(
        (feed.title.as_str(), feed.description.as_str()),
        ("A < b", "Fine")
    );
}

#[test]
fn durations_in_every_form() {
    for (s, want) in [
        ("3600", Some(3600)),
        (" 3600.5 ", Some(3600)),
        ("62:03", Some(3723)),
        ("1:02:03", Some(3723)),
        ("01:02:03.250", Some(3723)),
        ("0", Some(0)),
        ("1:60:00", None),
        ("1:02:03:04", None),
        ("1::03", None),
        ("", None),
        ("an hour", None),
        ("-5", None),
        ("PT1H", None),
        ("3600001", None),
        ("1.5.5", None),
    ] {
        assert_eq!(parse_duration(s), want, "{s:?}");
    }
}

#[test]
fn dates_in_every_form() {
    let june_8 = Some(EP3);
    for (s, want) in [
        ("Tue, 08 Jun 2027 06:00:00 GMT", june_8),
        ("Tue, 8 Jun 2027 06:00:00 +0000", june_8),
        ("Mon, 08 Jun 2027 06:00:00 GMT", june_8),
        ("08 June 2027 06:00:00 UT", june_8),
        ("Tue, 08 Jun 2027 6:00 Z", june_8),
        ("Tue, 08 Jun 27 06:00:00 GMT", june_8),
        ("Tue, 08 Jun 2027 08:00:00 +02:00", june_8),
        ("Tue, 08 Jun 2027 08:00:00 GMT+0200", june_8),
        ("Tue, 08 Jun 2027 02:00:00 EDT", june_8),
        ("Mon, 07 Jun 2027 23:00:00 PDT", june_8),
        ("Tue, 08 Jun 2027 11:30:00 +0530", june_8),
        ("Tue, 08 Jun 2027 06:00:00 XYZ", june_8),
        ("Tue, 08 Jun 2027 06:00:00.000 GMT", june_8),
        ("2027-06-08T06:00:00Z", june_8),
        ("2027-06-08T08:00:00+02:00", june_8),
        ("2027-06-08T06:00:00", june_8),
        ("2027-06-08", Some(EP3 - 6 * 3600)),
        ("Tue, 08 Jun 2027", Some(EP3 - 6 * 3600)),
        ("Tue, 31 Jun 2027 06:00:00 GMT", None),
        ("Tue, 08 Jux 2027 06:00:00 GMT", None),
        ("sometime in June", None),
        ("Tue, 08 Jun 1960 06:00:00 GMT", None),
        ("", None),
    ] {
        assert_eq!(parse_date(s), want, "{s:?}");
    }
}

#[test]
fn html_becomes_plain_text_and_is_never_kept() {
    for (html, want) in [
        ("<p>One</p><p>Two</p>", "One\n\nTwo"),
        ("a<br>b<br/>c", "a\nb\nc"),
        ("<ul><li>x</li><li>y</li></ul>", "• x\n• y"),
        ("<b>bold</b> and <i>it</i>", "bold and it"),
        ("<style>p{}</style><SCRIPT>bad()</SCRIPT>ok", "ok"),
        ("<!-- hidden -->shown", "shown"),
        ("1 < 2 and 3 > 2", "1 < 2 and 3 > 2"),
        (
            "Tom &amp; Jerry &#8217;s &#x1F600; &bogus; & more",
            "Tom & Jerry ’s 😀 &bogus; & more",
        ),
        ("&#0; &#xD800; &#99999999;", "\u{fffd} \u{fffd} \u{fffd}"),
        ("<p>  lots   of\n\n   space  </p>", "lots of space"),
        ("<img src=x onerror=alert(1)>picture", "picture"),
        ("<a href=\"javascript:alert(1)\">link</a>", "link"),
        ("never closed <b", "never closed <b"),
        ("tabs\tand\u{7}bells", "tabs\tandbells"),
    ] {
        assert_eq!(plain_text(html), want, "{html:?}");
    }
    assert_eq!(plain_line("<p>A</p><p>title</p>\n"), "A title");
    // A title is plain text: only tags that style it are taken out.
    for (title, want) in [
        ("The <video> element", "The <video> element"),
        ("<b>Bold</b> <live> show", "Bold <live> show"),
        ("AT&amp;T &lt;live&gt;", "AT&T <live>"),
    ] {
        assert_eq!(plain_line(title), want, "{title:?}");
    }
    assert_eq!(plain_text(&"word ".repeat(10_000)).chars().count(), 20_000);
}

#[test]
fn addresses_in_one_form() {
    for (s, want) in [
        (
            "https://Feeds.Example.com/Show.xml",
            Some("https://feeds.example.com/Show.xml"),
        ),
        ("  HTTP://example.com  ", Some("http://example.com")),
        ("feed://example.com/rss", Some("http://example.com/rss")),
        (
            "feed:https://example.com/rss",
            Some("https://example.com/rss"),
        ),
        ("itpc://example.com/rss", Some("http://example.com/rss")),
        ("pcast://example.com/rss", Some("http://example.com/rss")),
        (
            "https://example.com/rss#latest",
            Some("https://example.com/rss"),
        ),
        ("https://example.com?id=1", Some("https://example.com?id=1")),
        (
            "https://User:Secret@Example.com/private",
            Some("https://User:Secret@example.com/private"),
        ),
        ("file:///etc/passwd", None),
        ("javascript:alert(1)", None),
        ("example.com/rss", None),
        ("https://", None),
        ("https://exa mple.com", None),
        ("https://@/x", None),
        ("", None),
    ] {
        assert_eq!(normalise_url(s).as_deref(), want, "{s:?}");
    }
    assert_eq!(
        normalise_url(&format!("https://e.com/{}", "a".repeat(2100))),
        None
    );
}

// Lists of shows

#[test]
fn a_list_of_shows_from_another_app() {
    let r = opml::read(&sample("subscriptions.opml")).unwrap();
    let got: Vec<(&str, Option<&str>, Option<&str>)> = r
        .shows
        .iter()
        .map(|o| (o.url.as_str(), o.title.as_deref(), o.folder.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            (
                "https://feeds.example.com/garden.xml",
                Some("Garden Talk"),
                Some("Gardening")
            ),
            (
                "http://plants.example.com/rss",
                Some("Balcony Plants"),
                Some("Gardening")
            ),
            (
                "https://sky.example.net/feed.atom",
                Some("Night Sky Notes"),
                Some("Space")
            ),
            ("http://old.example.com/rss", Some("Old Radio Hour"), None),
        ]
    );
    // The same show twice, and a file on the computer.
    assert_eq!(r.skipped, 2);
}

#[test]
fn a_written_list_reads_back() {
    let shows = vec![
        (
            "Tom & \"Jerry\" <live>\n".to_string(),
            "https://example.com/a?x=1&y=2".to_string(),
        ),
        ("Café".to_string(), "https://example.com/b".to_string()),
    ];
    let text = opml::write("Mine", &shows);
    let r = opml::read(text.as_bytes()).unwrap();
    assert_eq!(r.shows[0].url, "https://example.com/a?x=1&y=2");
    assert_eq!(r.shows[0].title.as_deref(), Some("Tom & \"Jerry\" <live>"));
    assert_eq!(r.shows[1].title.as_deref(), Some("Café"));
    assert!(opml::read(b"<rss/>").is_err());
    assert!(opml::read(b"nothing").is_err());
}

// When to check

fn ok(body: &[u8]) -> Response<'_> {
    Response {
        status: 200,
        body,
        ..Response::default()
    }
}

#[test]
fn a_show_is_checked_a_few_times_a_day_at_most() {
    let mut s = State::default();
    assert!(s.due(0), "never checked: at once");
    assert_eq!(refresh::answer(&mut s, &ok(b"x"), 1000), Answer::Feed(b"x"));
    assert_eq!(s.next(), Some(1000 + EVERY));
    // A show that asks for less is checked less; never less than weekly.
    s.feed_interval = Some(EVERY * 3);
    assert_eq!(s.next(), Some(1000 + EVERY * 3));
    s.feed_interval = Some(AT_MOST * 10);
    assert_eq!(s.next(), Some(1000 + AT_MOST));
    // One that asks for more isn't checked more.
    s.feed_interval = Some(60);
    assert_eq!(s.next(), Some(1000 + EVERY));
    s.finished = true;
    assert_eq!(s.next(), Some(1000 + AT_MOST));
}

#[test]
fn failures_back_off_and_the_server_is_listened_to() {
    let mut s = State::default();
    let err = Response {
        status: 500,
        ..Response::default()
    };
    let mut waits = Vec::new();
    for i in 0..12 {
        assert_eq!(refresh::answer(&mut s, &err, i), Answer::Failed);
        waits.push(s.next().unwrap() - i);
    }
    assert_eq!(
        &waits[..4],
        [
            AFTER_FAILURE,
            AFTER_FAILURE * 2,
            AFTER_FAILURE * 4,
            AFTER_FAILURE * 8
        ]
    );
    assert_eq!(*waits.last().unwrap(), AT_MOST);
    // Back to normal after one good answer: a 200 counts once its body reads as a feed.
    assert_eq!(refresh::answer(&mut s, &ok(b""), 0), Answer::Feed(b""));
    assert_eq!(s.failures, 12, "not a success until read");
    s.fed(&ok(b""), 0);
    assert_eq!((s.failures, s.next()), (0, Some(EVERY)));
    // Retry-After, in seconds and as a date.
    let busy = |v| Response {
        status: 429,
        retry_after: Some(v),
        ..Response::default()
    };
    refresh::answer(&mut s, &busy("86400"), 0);
    assert_eq!(s.next(), Some(86_400));
    refresh::answer(
        &mut s,
        &busy("Tue, 08 Jun 2027 06:00:00 GMT"),
        EP3 - 2 * DAY,
    );
    assert_eq!(s.next(), Some(EP3));
    refresh::answer(&mut s, &busy("99999999"), 0);
    assert_eq!(s.next(), Some(AT_MOST), "never more than a week");
    // No answer at all.
    assert_eq!(
        refresh::answer(&mut s, &Response::default(), 0),
        Answer::Failed
    );
}

#[test]
fn what_the_server_said_is_sent_back_and_nothing_else() {
    let mut s = State::default();
    let r = Response {
        status: 200,
        etag: Some("\"abc\""),
        last_modified: Some("Tue, 08 Jun 2027 06:00:00 GMT"),
        ..Response::default()
    };
    assert_eq!(refresh::answer(&mut s, &r, 0), Answer::Feed(b""));
    assert!(
        s.headers().is_empty(),
        "kept only once the body reads as a feed"
    );
    s.fed(&r, 0);
    assert_eq!(
        s.headers(),
        [
            ("If-None-Match", "\"abc\"".to_string()),
            (
                "If-Modified-Since",
                "Tue, 08 Jun 2027 06:00:00 GMT".to_string()
            )
        ]
    );
    // An unchanged feed keeps them; a value that could add headers is never stored.
    let same = Response {
        status: 304,
        etag: Some("\"x\"\r\nCookie: y"),
        ..Response::default()
    };
    assert_eq!(refresh::answer(&mut s, &same, 1), Answer::Same);
    assert_eq!(s.etag.as_deref(), Some("\"abc\""));
    // A 304 can carry a new tag (RFC 9110, 15.4.5): it replaces the old one.
    let newer = Response {
        status: 304,
        etag: Some("\"v2\""),
        ..Response::default()
    };
    refresh::answer(&mut s, &newer, 2);
    assert_eq!(s.headers()[0], ("If-None-Match", "\"v2\"".to_string()));
}

#[test]
fn a_show_that_is_gone_is_not_checked_again() {
    let mut s = State::default();
    let gone = Response {
        status: 410,
        ..Response::default()
    };
    assert_eq!(refresh::answer(&mut s, &gone, 0), Answer::Gone);
    assert_eq!(s.next(), None);
    assert!(!s.due(i64::MAX));
}

// The library

fn library() -> (tempfile::TempDir, Library) {
    let d = tempdir().unwrap();
    let l = Library::open(d.path()).unwrap();
    (d, l)
}

/// The garden feed with a fourth episode, and an old one the host added late.
fn garden_later() -> Vec<u8> {
    let text = String::from_utf8(sample("hosted.xml")).unwrap();
    let item = "<item><title>Ep. 4: Water</title><guid>garden-0004</guid>\
        <pubDate>Tue, 15 Jun 2027 06:00:00 GMT</pubDate>\
        <enclosure url=\"https://cdn.example.com/garden/ep4.mp3\" type=\"audio/mpeg\"/></item>\
        <item><title>Bonus from 2020</title><guid>garden-bonus</guid>\
        <pubDate>Mon, 01 Jun 2020 06:00:00 GMT</pubDate>\
        <enclosure url=\"https://cdn.example.com/garden/bonus.mp3\" type=\"audio/mpeg\"/></item>";
    text.replacen("<item>", &format!("{item}<item>"), 1)
        .into_bytes()
}

fn followed(l: &Library) -> uuid::Uuid {
    let id = l
        .follow("https://feeds.example.com/garden.xml", Some("Garden"), EP3)
        .unwrap();
    let body = sample("hosted.xml");
    let r = Response {
        status: 200,
        etag: Some("\"v1\""),
        body: &body,
        ..Response::default()
    };
    let done = l.refreshed(id, &r, EP3).unwrap();
    assert_eq!((done.added, done.new, done.problem), (3, 0, None));
    id
}

#[test]
fn following_a_show_then_its_first_check() {
    let (_d, l) = library();
    let id = l
        .follow("feed://Feeds.Example.com/garden.xml", Some("Garden"), EP3)
        .unwrap();
    let show = l.show(id).unwrap();
    assert_eq!(show.url, "http://feeds.example.com/garden.xml");
    assert_eq!(show.name(), "Garden");
    assert_eq!(
        l.due(EP3).unwrap(),
        [Check {
            show: id,
            url: show.url.clone(),
            headers: vec![]
        }]
    );
    let body = sample("hosted.xml");
    let r = Response {
        status: 200,
        etag: Some("\"v1\""),
        body: &body,
        ..Response::default()
    };
    l.refreshed(id, &r, EP3).unwrap();
    let show = l.show(id).unwrap();
    assert_eq!(show.name(), "Garden Talk (made up)");
    assert_eq!(show.episodes.len(), 3);
    assert!(
        show.episodes
            .iter()
            .all(|e| !e.new && !e.played && e.first_seen == EP3)
    );
    assert!(
        l.new_episodes().unwrap().is_empty(),
        "a show's past isn't new"
    );
    assert!(l.due(EP3 + EVERY - 1).unwrap().is_empty());
    let due = l.due(EP3 + EVERY).unwrap();
    assert_eq!(due[0].headers, [("If-None-Match", "\"v1\"".to_string())]);
}

#[test]
fn a_name_until_the_feed_gives_one() {
    let (_d, l) = library();
    let a = l
        .follow("https://Sky.example.net/feed.atom", None, 0)
        .unwrap();
    assert_eq!(l.show(a).unwrap().name(), "sky.example.net");
}

#[test]
fn the_same_show_twice_or_not_a_show() {
    let (_d, l) = library();
    let id = l
        .follow("https://feeds.example.com/garden.xml", None, 0)
        .unwrap();
    for again in [
        "https://FEEDS.example.com/garden.xml",
        "https://feeds.example.com/garden.xml#x",
    ] {
        assert!(
            matches!(l.follow(again, None, 0), Err(LibraryError::AlreadyFollowing(x)) if x == id)
        );
    }
    assert!(matches!(
        l.follow("garden.xml", None, 0),
        Err(LibraryError::NotAUrl)
    ));
    assert_eq!(l.shows().unwrap().len(), 1);
}

#[test]
fn new_episodes_and_what_someone_did_stay_put() {
    let (_d, l) = library();
    let id = followed(&l);
    l.set_position(id, "garden-0002", 600, None, EP3).unwrap();
    l.downloaded(id, "garden-0003", 24_000_000, EP3).unwrap();
    let later = garden_later();
    let done = l.refreshed(id, &ok(&later), EP3 + 8 * DAY).unwrap();
    // Two came; the one from 2020 isn't new.
    assert_eq!((done.added, done.new), (2, 1));
    let new = l.new_episodes().unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!((new[0].0, new[0].1.title.as_str()), (id, "Ep. 4: Water"));
    let show = l.show(id).unwrap();
    let ids: Vec<&str> = show.episodes.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "garden-0004",
            "garden-0003",
            "garden-0002",
            "https://cdn.example.com/garden/ep1.mp3",
            "garden-bonus"
        ]
    );
    assert_eq!(show.episode("garden-0002").unwrap().position, 600);
    assert!(show.episode("garden-0003").unwrap().download.is_some());
    l.clear_new(None).unwrap();
    assert!(l.new_episodes().unwrap().is_empty());
}

#[test]
fn playing_an_episode_takes_it_out_of_new() {
    let (_d, l) = library();
    let id = followed(&l);
    l.refreshed(id, &ok(&garden_later()), EP3 + 8 * DAY)
        .unwrap();
    l.set_position(id, "garden-0004", 5, Some(1800), 0).unwrap();
    assert!(l.new_episodes().unwrap().is_empty());
    assert_eq!(
        l.show(id).unwrap().episode("garden-0004").unwrap().duration,
        Some(1800)
    );
}

#[test]
fn nearly_finished_counts_as_played() {
    let (_d, l) = library();
    let id = followed(&l);
    // Episode 3 is 2,467 seconds: the last minute is from 2,407.
    let at = |l: &Library| {
        let s = l.show(id).unwrap();
        let e = s.episode("garden-0003").unwrap();
        (e.position, e.played)
    };
    l.set_position(id, "garden-0003", 2350, None, 0).unwrap();
    assert_eq!(
        at(&l),
        (2350, false),
        "in the last 5%, but two minutes are left"
    );
    l.set_position(id, "garden-0003", 2410, None, 0).unwrap();
    assert_eq!(at(&l), (0, true));
    // Starting it again makes it not played.
    l.set_position(id, "garden-0003", 30, None, 0).unwrap();
    assert_eq!(at(&l), (30, false));
    l.set_played(id, "garden-0003", true).unwrap();
    assert_eq!(at(&l), (0, true));
    // Right on the edge of the last minute.
    l.set_position(id, "garden-0003", 2406, None, 0).unwrap();
    assert_eq!(at(&l), (2406, false));
    l.set_position(id, "garden-0003", 2407, None, 0).unwrap();
    assert_eq!(at(&l), (0, true));
    // Exactly the last 5% of 400 seconds is 20 seconds.
    l.set_position(id, "garden-0002", 379, Some(400), 0)
        .unwrap();
    assert!(!l.show(id).unwrap().episode("garden-0002").unwrap().played);
    l.set_position(id, "garden-0002", 380, Some(400), 0)
        .unwrap();
    assert!(l.show(id).unwrap().episode("garden-0002").unwrap().played);
    // A short one.
    l.set_position(id, "garden-0002", 94, Some(100), 0).unwrap();
    assert!(!l.show(id).unwrap().episode("garden-0002").unwrap().played);
    l.set_position(id, "garden-0002", 95, Some(100), 0).unwrap();
    assert!(l.show(id).unwrap().episode("garden-0002").unwrap().played);
    assert!(matches!(
        l.set_played(id, "nope", true),
        Err(LibraryError::NoSuchEpisode)
    ));
    assert!(matches!(
        l.set_played(uuid::Uuid::nil(), "x", true),
        Err(LibraryError::NoSuchShow)
    ));
}

#[test]
fn a_show_that_moves_and_changes_its_ids_keeps_everything() {
    let (_d, l) = library();
    let id = followed(&l);
    l.set_position(id, "garden-0003", 1000, None, 0).unwrap();
    let moved = sample("moved.xml");
    let done = l.refreshed(id, &ok(&moved), EP3 + DAY).unwrap();
    assert_eq!(
        done.moved_to.as_deref(),
        Some("https://new.example.org/garden/feed")
    );
    assert_eq!(done.added, 0, "the same audio is the same episode");
    let show = l.show(id).unwrap();
    assert_eq!(show.url, "https://new.example.org/garden/feed");
    assert_eq!(
        show.refresh.etag, None,
        "the old server's tag means nothing to the new one"
    );
    assert!(show.refresh.finished);
    let e = show.episode("new-host-3").unwrap();
    assert_eq!((e.position, e.gone), (1000, false));
    // The ones no longer in the feed are kept.
    assert_eq!(show.episodes.len(), 3);
    assert!(show.episode("garden-0002").unwrap().gone);
}

#[test]
fn a_permanent_redirect_moves_the_show_unless_another_is_there() {
    let (_d, l) = library();
    let id = followed(&l);
    let other = l.follow("https://other.example.com/feed", None, 0).unwrap();
    let body = sample("hosted.xml");
    let r = Response {
        status: 200,
        moved_to: Some("https://other.example.com/feed"),
        body: &body,
        ..Response::default()
    };
    assert_eq!(l.refreshed(id, &r, EP3 + DAY).unwrap().moved_to, None);
    let r = Response {
        moved_to: Some("https://Third.example.com/feed"),
        ..r
    };
    assert_eq!(
        l.refreshed(id, &r, EP3 + 2 * DAY)
            .unwrap()
            .moved_to
            .as_deref(),
        Some("https://third.example.com/feed")
    );
    assert_eq!(l.show(id).unwrap().url, "https://third.example.com/feed");
    assert_eq!(l.show(other).unwrap().url, "https://other.example.com/feed");
}

#[test]
fn a_redirect_counts_only_with_a_good_answer() {
    let (_d, l) = library();
    let id = followed(&l);
    let url = l.show(id).unwrap().url;
    for status in [500, 404, 410] {
        let r = Response {
            status,
            moved_to: Some("https://elsewhere.example.com/feed"),
            ..Response::default()
        };
        assert_eq!(l.refreshed(id, &r, EP3 + DAY).unwrap().moved_to, None);
        assert_eq!(l.show(id).unwrap().url, url, "{status}");
    }
    let (_d, l) = library();
    let id = followed(&l);
    let same = Response {
        status: 304,
        moved_to: Some("https://elsewhere.example.com/feed"),
        ..Response::default()
    };
    l.refreshed(id, &same, EP3 + DAY).unwrap();
    assert_eq!(
        l.show(id).unwrap().url,
        "https://elsewhere.example.com/feed"
    );
}

#[test]
fn the_feed_saying_where_it_moved_beats_a_redirect() {
    let (_d, l) = library();
    let id = followed(&l);
    let moved = sample("moved.xml");
    let r = Response {
        moved_to: Some("https://cdn.example.com/garden"),
        ..ok(&moved)
    };
    l.refreshed(id, &r, EP3 + DAY).unwrap();
    assert_eq!(
        l.show(id).unwrap().url,
        "https://new.example.org/garden/feed"
    );
}

#[test]
fn a_page_that_keeps_coming_back_instead_of_the_feed_backs_off() {
    // A parked domain or a login page: a 200 that isn't a feed, again and again.
    let (_d, l) = library();
    let id = followed(&l);
    let before = l.show(id).unwrap().refresh;
    let page = sample("not-a-feed.html");
    let login = Response {
        etag: Some("\"login\""),
        last_modified: Some("Wed, 09 Jun 2027 06:00:00 GMT"),
        ..ok(&page)
    };
    let mut at = EP3 + EVERY;
    let mut waits = Vec::new();
    for _ in 0..3 {
        let done = l.refreshed(id, &login, at).unwrap();
        assert_eq!(done.problem, Some(Problem::NotAFeed));
        let next = l.show(id).unwrap().refresh.next().unwrap();
        waits.push(next - at);
        at = next;
    }
    assert_eq!(waits, [AFTER_FAILURE, AFTER_FAILURE * 2, AFTER_FAILURE * 4]);
    let after = l.show(id).unwrap().refresh;
    assert_eq!(after.failures, 3);
    assert_eq!(after.succeeded, before.succeeded);
    assert_eq!(
        (after.etag, after.last_modified),
        (before.etag, before.last_modified)
    );
}

#[test]
fn a_page_before_the_first_feed_does_not_make_old_episodes_new() {
    let (_d, l) = library();
    let id = l.follow("https://example.com/feed", None, EP3).unwrap();
    let page = sample("not-a-feed.html");
    l.refreshed(id, &ok(&page), EP3).unwrap();
    let feed = sample("hosted.xml");
    let done = l.refreshed(id, &ok(&feed), EP3 + AFTER_FAILURE).unwrap();
    assert!(done.added > 0);
    assert_eq!(done.new, 0, "the first feed's episodes aren't new");
}

#[test]
fn a_show_past_the_limit_drops_old_episodes_nobody_touched() {
    let big = |from: usize| {
        let mut rss = String::from("<rss version=\"2.0\"><channel><title>T</title>");
        for i in from..from + feed::MAX_EPISODES {
            rss.push_str(&format!(
                "<item><guid>{i}</guid><enclosure url=\"https://x.example/{i}.mp3\" type=\"audio/mpeg\"/></item>"
            ));
        }
        rss + "</channel></rss>"
    };
    let (_d, l) = library();
    let id = l.follow("https://x.example/feed", None, 0).unwrap();
    l.refreshed(id, &ok(big(0).as_bytes()), 0).unwrap();
    l.set_position(id, "5", 60, None, 0).unwrap();
    l.downloaded(id, "6", 1000, 0).unwrap();
    // A whole new set: the old ones are gone from the feed, and too many to keep.
    l.refreshed(id, &ok(big(MAX).as_bytes()), DAY).unwrap();
    let show = l.show(id).unwrap();
    assert_eq!(show.episodes.len(), feed::MAX_EPISODES + 2);
    assert_eq!(show.episode("5").unwrap().position, 60, "started: kept");
    assert!(
        show.episode("6").unwrap().download.is_some(),
        "downloaded: kept"
    );
    assert!(show.episode("7").is_none());
    assert!(show.episode(&(2 * MAX - 1).to_string()).is_some());
}

const MAX: usize = feed::MAX_EPISODES;

#[test]
fn a_bad_answer_changes_nothing_but_when_to_try_again() {
    let (_d, l) = library();
    let id = followed(&l);
    let before = l.show(id).unwrap();
    let page = sample("not-a-feed.html");
    let done = l.refreshed(id, &ok(&page), EP3 + EVERY).unwrap();
    assert_eq!(done.problem, Some(Problem::NotAFeed));
    let after = l.show(id).unwrap();
    assert_eq!(after.episodes, before.episodes);
    assert_eq!(after.refresh.failures, 1);
    assert_eq!(after.refresh.next(), Some(EP3 + EVERY + AFTER_FAILURE));
    let gone = Response {
        status: 410,
        ..Response::default()
    };
    assert_eq!(
        l.refreshed(id, &gone, EP3 + 2 * EVERY).unwrap().problem,
        Some(Problem::Gone)
    );
    assert!(l.due(i64::MAX).unwrap().is_empty());
}

#[test]
fn importing_and_exporting_a_list() {
    let (d, l) = library();
    let list = sample("subscriptions.opml");
    assert_eq!(
        l.import_opml(&list, 0).unwrap(),
        Imported {
            added: 4,
            already: 0,
            skipped: 2
        }
    );
    assert_eq!(l.import_opml(&list, 0).unwrap().already, 4);
    let names: Vec<String> = l.shows().unwrap().iter().map(|s| s.name()).collect();
    assert_eq!(
        names,
        [
            "Balcony Plants",
            "Garden Talk",
            "Night Sky Notes",
            "Old Radio Hour"
        ]
    );
    let file = d.path().join("shows.opml");
    l.export_to(&file).unwrap();
    let back = opml::read(&std::fs::read(&file).unwrap()).unwrap();
    let mut urls: Vec<String> = back.shows.into_iter().map(|o| o.url).collect();
    urls.sort();
    assert_eq!(
        urls,
        [
            "http://old.example.com/rss",
            "http://plants.example.com/rss",
            "https://feeds.example.com/garden.xml",
            "https://sky.example.net/feed.atom"
        ]
    );
    assert!(l.import_opml(b"<html/>", 0).is_err());
}

#[test]
fn downloads_their_names_their_space_and_cleaning_up() {
    let (_d, l) = library();
    let id = followed(&l);
    l.downloaded(id, "garden-0003", 24_000_000, EP3).unwrap();
    l.downloaded(id, "garden-0002", 1_000, EP3 + 5 * DAY)
        .unwrap();
    let show = l.show(id).unwrap();
    let file = show
        .episode("garden-0003")
        .unwrap()
        .download
        .clone()
        .unwrap()
        .file;
    let (folder, name) = file.split_once('/').unwrap();
    assert_eq!(folder, id.to_string());
    assert!(name.ends_with(".mp3") && name.len() == 20, "{name}");
    assert!(name[..16].chars().all(|c| c.is_ascii_hexdigit()));
    assert!(
        show.episode("garden-0002")
            .unwrap()
            .download
            .as_ref()
            .unwrap()
            .file
            .ends_with(".m4a")
    );
    assert_eq!(l.download_space().unwrap(), 24_001_000);
    let list = |more: &[&str]| -> Vec<String> {
        let more = more.iter().map(|e| (id, *e)).collect();
        let found = l.downloads(&more).into_iter();
        found.map(|(_, e)| e.id).collect()
    };
    assert_eq!(list(&[]), ["garden-0003", "garden-0002"]);
    // Only played ones, downloaded long enough ago.
    assert!(l.downloads_to_delete(EP3 + 30 * DAY, 7).unwrap().is_empty());
    l.set_played(id, "garden-0003", true).unwrap();
    l.set_played(id, "garden-0002", true).unwrap();
    assert_eq!(
        l.downloads_to_delete(EP3 + 7 * DAY, 7).unwrap(),
        [(id, "garden-0003".to_string(), file)]
    );
    l.download_removed(id, "garden-0003").unwrap();
    assert_eq!(l.download_space().unwrap(), 1_000);
    assert_eq!(list(&[]), ["garden-0002"]);
    assert_eq!(list(&["garden-0003"]), ["garden-0003", "garden-0002"]);
}

#[test]
fn download_names_from_the_type_when_the_address_has_none() {
    let mut e = Episode {
        id: "a".into(),
        ..Episode::default()
    };
    e.audio.url = "https://example.com/play?id=7".into();
    e.audio.mime = Some("audio/mp4".into());
    assert!(download_path(uuid::Uuid::nil(), &e).ends_with(".m4a"));
    e.audio.mime = None;
    assert!(download_path(uuid::Uuid::nil(), &e).ends_with(".media"));
    e.audio.url = "https://example.com/../../x.sh".into();
    assert!(download_path(uuid::Uuid::nil(), &e).ends_with(".media"));
    let other = Episode {
        id: "b".into(),
        ..e.clone()
    };
    assert_ne!(
        download_path(uuid::Uuid::nil(), &e),
        download_path(uuid::Uuid::nil(), &other)
    );
}

#[test]
fn search_ignores_case_and_accents() {
    let (_d, l) = library();
    let id = followed(&l);
    let cafe = l.follow("http://radio.example.fr/feed", None, 0).unwrap();
    let latin = sample("latin1.xml");
    l.refreshed(cafe, &ok(&latin), 0).unwrap();
    let hit = |q: &str| l.search(q).unwrap();
    assert_eq!(
        hit("cafe klange"),
        [Hit {
            show: cafe,
            episode: None
        }]
    );
    assert_eq!(
        hit("EPISODE UN"),
        [Hit {
            show: cafe,
            episode: Some("c1".into())
        }]
    );
    assert_eq!(
        hit("tomato balcony"),
        [Hit {
            show: id,
            episode: Some("garden-0003".into())
        }]
    );
    // Shows first, then episodes, newest first.
    let garden = hit("garden");
    assert_eq!(
        garden[0],
        Hit {
            show: id,
            episode: None
        }
    );
    let episodes: Vec<_> = hit("ep")
        .into_iter()
        .filter(|h| h.show == id)
        .filter_map(|h| h.episode)
        .collect();
    assert_eq!(
        episodes,
        [
            "garden-0003",
            "garden-0002",
            "https://cdn.example.com/garden/ep1.mp3"
        ]
    );
    assert!(hit("").is_empty() && hit("   ").is_empty());
    assert!(hit("tomato zebra").is_empty());
}

#[test]
fn found_episodes_come_newest_first_across_shows() {
    let (_d, l) = library();
    let show = |url: &str, items: &[(&str, &str)]| {
        let id = l.follow(url, None, 0).unwrap();
        let mut rss = String::from("<rss version=\"2.0\"><channel><title>T</title>");
        for (guid, date) in items {
            rss.push_str(&format!(
                "<item><guid>{guid}</guid><title>Planting</title><pubDate>{date}</pubDate>\
                 <enclosure url=\"{url}/{guid}.mp3\" type=\"audio/mpeg\"/></item>"
            ));
        }
        rss.push_str("</channel></rss>");
        l.refreshed(id, &ok(rss.as_bytes()), 0).unwrap();
    };
    show(
        "https://a.example/feed",
        &[
            ("january", "Fri, 01 Jan 2027 06:00:00 GMT"),
            ("june", "Tue, 01 Jun 2027 06:00:00 GMT"),
        ],
    );
    show(
        "https://b.example/feed",
        &[("march", "Mon, 01 Mar 2027 06:00:00 GMT")],
    );
    let found: Vec<_> = l
        .search("planting")
        .unwrap()
        .into_iter()
        .filter_map(|h| h.episode)
        .collect();
    assert_eq!(found, ["june", "march", "january"]);
}

#[test]
fn the_list_of_shows_keeps_up() {
    let (d, l) = library();
    let id = followed(&l);
    l.refreshed(id, &ok(&garden_later()), EP3 + 8 * DAY)
        .unwrap();
    l.downloaded(id, "garden-0003", 10, 0).unwrap();
    let all = l.briefs();
    let b = &all[0];
    assert_eq!((b.id, b.name.as_str()), (id, "Garden Talk (made up)"));
    assert_eq!((b.new, b.downloads, b.bytes), (1, 1, 10));
    assert_eq!(b.refresh, l.show(id).unwrap().refresh);
    assert_eq!(Library::open(d.path()).unwrap().briefs(), all);
    l.unfollow(id).unwrap();
    assert!(l.briefs().is_empty());
    l.restore(id).unwrap();
    assert_eq!(l.briefs(), all);
}

#[test]
fn unfollow_restore_and_the_bin() {
    let (_d, l) = library();
    let id = followed(&l);
    l.downloaded(id, "garden-0003", 10, 0).unwrap();
    l.set_position(id, "garden-0002", 100, None, 0).unwrap();
    let before = l.show(id).unwrap();
    l.unfollow(id).unwrap();
    assert!(l.shows().unwrap().is_empty());
    assert!(matches!(l.unfollow(id), Err(LibraryError::NoSuchShow)));
    l.restore(id).unwrap();
    assert_eq!(l.show(id).unwrap(), before);
    // Followed again, also from a list that has it with http: it comes back from the bin.
    l.unfollow(id).unwrap();
    assert_eq!(l.follow(&before.url, None, 0).unwrap(), id);
    assert_eq!(l.show(id).unwrap(), before);
    l.restore(id).expect("Undo has nothing left to do");
    l.unfollow(id).unwrap();
    let http = before.url.replacen("https://", "http://", 1);
    let list = opml::write("Podcasts", &[("Garden".into(), http)]);
    assert_eq!(l.import_opml(list.as_bytes(), 0).unwrap().added, 1);
    assert_eq!(l.show(id).unwrap(), before);
    l.unfollow(id).unwrap();
    let now = SystemTime::now();
    assert!(
        l.purge_deleted(now + Duration::from_secs(29 * 86_400))
            .unwrap()
            .is_empty()
    );
    let files = l
        .purge_deleted(now + Duration::from_secs(31 * 86_400))
        .unwrap();
    assert_eq!(
        files,
        [before
            .episode("garden-0003")
            .unwrap()
            .download
            .clone()
            .unwrap()
            .file]
    );
    assert!(matches!(l.restore(id), Err(LibraryError::NoSuchShow)));
}

#[test]
fn a_clock_that_was_wrong_doesnt_stop_the_checks() {
    let mut s = State::default();
    let r = Response {
        status: 304,
        ..Response::default()
    };
    // The clock is years ahead, and then put right.
    refresh::answer(&mut s, &r, EP3 + 900 * DAY);
    assert!(s.due(EP3));
    refresh::answer(&mut s, &r, EP3);
    assert!(!s.due(EP3));
    assert!(!s.due(EP3 - 60), "a minute is nothing");
}

#[test]
fn a_show_that_was_gone_for_good_can_be_followed_again() {
    let (_d, l) = library();
    let id = followed(&l);
    let gone = Response {
        status: 410,
        ..Response::default()
    };
    l.refreshed(id, &gone, EP3).unwrap();
    l.unfollow(id).unwrap();
    let url = "https://feeds.example.com/garden.xml";
    let again = l.follow(url, None, EP3).unwrap();
    l.refreshed(again, &ok(&garden_later()), EP3).unwrap();
    assert!(l.show(again).unwrap().refresh.next().is_some());
}

#[test]
fn a_broken_file_is_left_alone() {
    let (d, l) = library();
    let id = followed(&l);
    std::fs::write(d.path().join("shows").join("broken.json"), b"{ not json").unwrap();
    assert_eq!(l.shows().unwrap().len(), 1);
    assert_eq!(l.shows().unwrap()[0].id, id);
}
