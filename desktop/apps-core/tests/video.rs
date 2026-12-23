use std::ffi::{OsStr, OsString};
use std::io::Cursor;

use pikko_apps_core::video::*;

fn found(film: &str, names: &[&str], languages: &[&str]) -> Vec<(String, String, bool)> {
    let languages: Vec<String> = languages.iter().map(|l| l.to_string()).collect();
    subtitles_for(
        OsStr::new(film),
        names.iter().map(OsString::from),
        &languages,
    )
    .into_iter()
    .map(|s| (s.file.into_string().unwrap(), s.label, s.likely))
    .collect()
}

fn labels(film: &str, names: &[&str], languages: &[&str]) -> Vec<String> {
    found(film, names, languages)
        .into_iter()
        .map(|(_, l, _)| l)
        .collect()
}

#[test]
fn subtitles_are_the_files_named_like_the_film() {
    let names = [
        "film.mkv",
        "film.srt",
        "film.en.srt",
        "film.vtt",
        "film.txt",
        "film2.srt",
        "filming.en.srt",
        "other.srt",
        "film",
        "srt",
        ".srt",
    ];
    let files: Vec<String> = found("film.mkv", &names, &[])
        .into_iter()
        .map(|(f, ..)| f)
        .collect();
    assert_eq!(files, ["film.srt", "film.vtt", "film.en.srt"]);
    // A name with dots in it, and letters of another size.
    assert_eq!(
        found(
            "My.Film.2020.webm",
            &["my.film.2020.EN.SRT"],
            &["en_GB.UTF-8"]
        ),
        [("my.film.2020.EN.SRT".into(), "English".into(), true)]
    );
    assert!(found("film.mkv", &["film.srt.bak", "film.sub"], &[]).is_empty());
}

#[test]
fn their_names_say_the_language() {
    assert_eq!(
        labels(
            "film.mkv",
            &[
                "film.ta.srt",
                "film.ger.srt",
                "film.pt-BR.srt",
                "film.french.srt",
                "film.en.sdh.srt",
                "film.en.hi.srt",
                "film.hi.srt",
                "film.en.forced.srt",
                "film.director.srt",
            ],
            &[],
        ),
        [
            "Director",
            "English, for hard of hearing",
            "English, for hard of hearing 2",
            "French",
            "German",
            "Hindi",
            "Portuguese (BR)",
            "Tamil",
            "English, foreign parts only",
        ]
    );
    assert_eq!(
        labels("film.mkv", &["film.vtt", "film.srt"], &[]),
        ["Subtitles", "Subtitles 2"]
    );
    // A name from outside can't turn the text around.
    let odd = labels("film.mkv", &["film.\u{202E}gpj.srt"], &[]);
    assert!(!odd[0].contains('\u{202E}'), "{odd:?}");
}

#[test]
fn the_likeliest_shows_from_the_start() {
    let first = |names: &[&str], languages: &[&str]| {
        let languages: Vec<String> = languages.iter().map(|l| l.to_string()).collect();
        let all = subtitles_for(
            OsStr::new("film.mkv"),
            names.iter().map(OsString::from),
            &languages,
        );
        shown_first(&all).map(|i| all[i].label.clone())
    };
    let three = ["film.de.srt", "film.en.srt", "film.fr.srt"];
    assert_eq!(first(&three, &["fr_FR.UTF-8"]).as_deref(), Some("French"));
    assert_eq!(first(&three, &["ta_IN", "en"]).as_deref(), Some("English"));
    // Nothing the person reads: they choose.
    assert_eq!(first(&three, &["ta_IN"]), None);
    assert_eq!(
        first(&["film.de.srt", "film.srt"], &["de"]).as_deref(),
        Some("Subtitles")
    );
    // The only one was put there on purpose.
    assert_eq!(first(&["film.de.srt"], &["en"]).as_deref(), Some("German"));
    assert_eq!(
        first(&["film.en.forced.srt", "film.de.srt"], &["en"]),
        None,
        "only the foreign parts isn't what someone reading English needs"
    );
    assert_eq!(first(&[], &["en"]), None);
}

const SRT: &str = "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i> there,\r\nAnn.\r\n\r\n\
2\r\n00:00:03,000 --> 00:00:04,000\r\n{\\an8}Who's <font color=\"#ff0000\">that</font>?\r\n\r\n";

#[test]
fn an_srt_file_shows_its_lines_at_their_times() {
    let t = read_subtitles(SRT.as_bytes()).unwrap();
    for (ms, text) in [
        (0, ""),
        (999, ""),
        (1000, "Hello there,\nAnn."),
        (2499, "Hello there,\nAnn."),
        (2500, ""),
        (3000, "Who's that?"),
        (4000, ""),
        (1_000_000, ""),
    ] {
        assert_eq!(t.at(ms), text, "{ms}");
    }
    let mut at = 0;
    let mut times = Vec::new();
    while let Some(next) = t.next(at) {
        times.push(next);
        at = next;
    }
    assert_eq!(times, [1000, 2500, 3000, 4000]);
}

#[test]
fn a_webvtt_file_without_its_codes() {
    let t = read_subtitles(
        b"\xEF\xBB\xBFWEBVTT - Film\n\nSTYLE\n::cue { color: red }\n\nNOTE\nnot shown\n\nintro\n00:01.000 --> 00:02.000 line:0 align:start\n<v Ann>Tea &amp; <c.loud>cake</c>&nbsp;<00:01.500>now\n\n01:00:00.000 --> 01:00:01.000\n&lt;later&gt;\n",
    )
    .unwrap();
    assert_eq!(t.at(1000), "Tea & cake now");
    assert_eq!(t.at(3_600_000), "<later>");
    assert_eq!(t.next(3_600_000), Some(3_601_000));
    assert!(
        (0..4_000_000).step_by(500).all(|ms| {
            let text = t.at(ms);
            !text.contains("color") && !text.contains("not shown") && !text.contains("intro")
        }),
        "only what is said"
    );
}

#[test]
fn text_that_only_looks_like_a_tag_stays() {
    let t = read_subtitles(
        b"1\n00:00:01,000 --> 00:00:02,000\nI <3 you, 2 < 3 > 1\n<grunts> {sighs}\n<script>alert(1)</script>\n",
    )
    .unwrap();
    assert_eq!(
        t.at(1000),
        "I <3 you, 2 < 3 > 1\n<grunts> {sighs}\n<script>alert(1)</script>"
    );
}

#[test]
fn files_with_small_mistakes_still_read() {
    // Points for commas, no hours, a short fraction, no empty lines, old line ends.
    let t = read_subtitles(
        b"1\r0:01.5 --> 0:02.25\rone\r2\r00:00:03.000 --> 00:00:04.000\rtwo\r3\r00:00:09,000 --> 00:00:08,000\rback in time\r\r4\r00:00:10,000 --> 00:00:11,000\r\r",
    )
    .unwrap();
    assert_eq!((t.at(1499), t.at(1500), t.at(2249)), ("", "one", "one"));
    assert_eq!((t.at(2250), t.at(3000), t.at(4000)), ("", "two", ""));
    assert_eq!(t.next(4000), None, "nothing backwards or empty");
}

#[test]
fn lines_that_overlap_show_together() {
    let t = read_subtitles(
        b"1\n00:00:01,000 --> 00:00:05,000\nlong\n\n2\n00:00:02,000 --> 00:00:03,000\nshort\n\n3\n00:00:05,000 --> 00:00:06,000\nafter\n",
    )
    .unwrap();
    for (ms, text) in [
        (1000, "long"),
        (2000, "long\nshort"),
        (3000, "long"),
        (5000, "after"),
        (6000, ""),
    ] {
        assert_eq!(t.at(ms), text, "{ms}");
    }
}

#[test]
fn other_encodings_read_and_other_files_dont() {
    let cue = "1\n00:00:01,000 --> 00:00:02,000\nJürgen, où êtes-vous ? Ça va très bien, déjà.\n";
    let (latin, _, _) = encoding_rs::WINDOWS_1252.encode(cue);
    let t = read_subtitles(&latin).unwrap();
    assert_eq!(t.at(1000), "Jürgen, où êtes-vous ? Ça va très bien, déjà.");

    let mut wide = vec![0xFF, 0xFE];
    wide.extend(cue.encode_utf16().flat_map(u16::to_le_bytes));
    assert!(
        read_subtitles(&wide)
            .unwrap()
            .at(1000)
            .starts_with("Jürgen")
    );

    // Marks that only say which way a line reads are dropped, not drawn.
    let hebrew = "1\n00:00:01,000 --> 00:00:02,000\n\u{202B}שלום\u{202C}\u{200F}\n";
    assert_eq!(read_subtitles(hebrew.as_bytes()).unwrap().at(1500), "שלום");

    for no in [
        &b""[..],
        b"just a page of text\n",
        b"\0\0\0 --> \0",
        b"1\n00:00 --> x\nhi\n",
    ] {
        assert_eq!(read_subtitles(no), None, "{no:?}");
    }
}

#[test]
fn a_hostile_file_doesnt_take_forever() {
    let mut text = String::new();
    while text.len() < MAX_SUBTITLES as usize {
        text.push_str("00:00:01,000 --> 99:00:00,000\n");
        for _ in 0..8 {
            text.push_str(&"<".repeat(400));
            text.push('\n');
        }
        text.push('\n');
    }
    let started = std::time::Instant::now();
    let t = read_subtitles(text.as_bytes()).unwrap();
    assert!(t.at(5000).chars().count() < 10_000);
    assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
}

#[test]
fn a_film_carries_on_where_it_was_stopped() {
    const HOUR: u64 = 3_600_000;
    let mut p = Places::default();
    assert_eq!(p.find("a"), None);
    assert!(p.keep("a", 600_000, Some(HOUR)));
    assert!(!p.keep("a", 600_000, Some(HOUR)), "nothing new to write");
    assert!(p.keep("b", 5_000, None));
    assert_eq!((p.find("a"), p.find("b")), (Some(600_000), Some(5_000)));
    assert_eq!(Places::parse(&p.to_bytes()), p);

    // Nearly finished, or barely begun: from the beginning.
    assert!(p.keep("a", HOUR - HOUR / 20, Some(HOUR)));
    assert_eq!(p.find("a"), None);
    assert!(p.keep("a", HOUR - HOUR / 20 - 1, Some(HOUR)));
    assert_eq!(p.find("a"), Some(HOUR - HOUR / 20 - 1));
    assert!(p.keep("a", 4_999, Some(HOUR)));
    assert_eq!(p.find("a"), None);
    assert!(!p.keep("c", 0, Some(HOUR)));
    assert!(!p.keep("c", 10_000, Some(0)), "a length of nothing");
}

#[test]
fn the_list_stays_small_and_survives_damage() {
    let mut p = Places::default();
    for i in 0..MAX_PLACES as u64 + 50 {
        p.keep(&i.to_string(), 60_000 + i, None);
    }
    assert_eq!(p.find("49"), None, "the oldest go");
    assert_eq!(p.find("50"), Some(60_050));
    let bytes = p.to_bytes();
    assert!(bytes.len() < 20_000, "{}", bytes.len());
    for bad in [&b""[..], b"{", b"[]", b"{\"places\":3}", &bytes[..100]] {
        assert_eq!(Places::parse(bad), Places::default());
    }
}

#[test]
fn a_film_is_known_by_what_is_in_it() {
    let id = |bytes: &[u8]| film_id(&mut Cursor::new(bytes)).unwrap();
    let film = vec![7u8; 300_000];
    let mut end = film.clone();
    *end.last_mut().unwrap() = 8;
    let mut start = film.clone();
    start[0] = 8;
    let ids = [id(&film), id(&end), id(&start), id(&film[1..]), id(b"")];
    for (i, a) in ids.iter().enumerate() {
        assert_eq!(a.len(), 16);
        assert!(ids[i + 1..].iter().all(|b| a != b), "{ids:?}");
    }
    assert_eq!(ids[0], id(&film));
}

fn stream(caps: &str) -> Stream<'_> {
    Stream {
        caps,
        ..Stream::default()
    }
}

#[test]
fn a_format_goes_by_the_name_people_know() {
    let aac = Stream {
        version: Some(4),
        ..stream("audio/mpeg")
    };
    let mp3 = Stream {
        version: Some(1),
        layer: Some(3),
        ..stream("audio/mpeg")
    };
    let dvd = Stream {
        version: Some(2),
        system: true,
        ..stream("video/mpeg")
    };
    for (s, part, name) in [
        (stream("video/x-h264"), Part::Picture, Some("H.264")),
        (stream("video/x-h265"), Part::Picture, Some("HEVC")),
        (stream("video/x-av1"), Part::Picture, Some("AV1")),
        (aac, Part::Sound, Some("AAC")),
        (mp3, Part::Sound, Some("MP3")),
        (dvd, Part::File, Some("MPEG")),
        (stream("video/mpegts"), Part::File, Some("MPEG-TS")),
        (stream("video/x-new"), Part::Picture, None),
        (stream("audio/x-new"), Part::Sound, None),
    ] {
        assert_eq!(format_of(s), Some(Format { part, name }), "{s:?}");
    }
    // Subtitles and other extras inside the file: it plays without them.
    for s in ["application/x-ass", "subpicture/x-pgs", "text/x-raw", ""] {
        assert_eq!(format_of(stream(s)), None, "{s}");
    }
}

#[test]
fn a_missing_format_is_named_with_what_to_do() {
    for (caps, says) in [
        (
            "video/x-h264",
            "Its picture is in H.264, the format most phones and websites use. Plutos doesn't come with it.",
        ),
        (
            "video/x-av1",
            "Its picture is in AV1. Plutos doesn't come with it.",
        ),
        (
            "audio/mpeg",
            "Its sound is in AAC. Plutos doesn't come with it.",
        ),
        (
            "video/mpegts",
            "It is in MPEG-TS, a kind of file Plutos can't open.",
        ),
    ] {
        let w = words(&Trouble::Format(format_of(stream(caps)).unwrap()));
        assert_eq!(w.detail, format!("{says} VLC, a free player, can play it."));
        assert_eq!(w.title, "This video can't play here yet");
        assert!(w.get_player);
    }
    assert_eq!(
        no_sound(Some("AAC")).detail,
        "It is in AAC, and Plutos doesn't come with that. VLC, a free player, can play it."
    );
    // Nobody can promise that of a format without a name.
    let new = Trouble::Format(format_of(stream("video/x-new")).unwrap());
    for w in [words(&new), no_sound(None)] {
        assert_eq!(
            w.detail,
            "It is in a format Plutos doesn't know. VLC, a free player, may play it."
        );
        assert!(w.get_player);
    }
}

#[test]
fn other_troubles_say_what_to_do_and_need_no_player() {
    for t in [
        Trouble::Gone,
        Trouble::NotAFile,
        Trouble::NotAllowed,
        Trouble::NotAVideo,
        Trouble::Damaged,
        Trouble::Unreadable,
        Trouble::Sound,
        Trouble::Stopped,
        Trouble::NoPlayer,
    ] {
        let w = words(&t);
        assert!(!w.get_player, "{t:?}");
        assert!(!w.title.ends_with('.') && w.detail.ends_with('.'), "{w:?}");
    }
}
