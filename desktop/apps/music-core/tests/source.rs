#![cfg(feature = "engine")]
use pikko_music_core::engine::{Engine, EngineEvent, Sink};
use pikko_music_core::source::{Fault, Find, Source, SourceEvent, decodes};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const AS_IT_IS: Find = |uri| Ok(uri.to_owned());

/// A little over `secs` seconds of silence, as MP3 frames of 26 ms each.
fn mp3(secs: usize) -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat(secs * 44_100 / 1152 + 10)
}

/// A web server for one file, for as long as the test runs. Without `body` nothing is found.
fn serve(body: Vec<u8>, ranges: bool) -> String {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}/episode.mp3", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let body = body.clone();
            std::thread::spawn(move || answer(stream, &body, ranges));
        }
    });
    at
}

fn answer(mut stream: TcpStream, body: &[u8], ranges: bool) {
    let mut from = 0;
    let asked = BufReader::new(stream.try_clone().unwrap()).lines();
    for line in asked.map_while(Result::ok).take_while(|l| !l.is_empty()) {
        let line = line.to_ascii_lowercase();
        if let Some(r) = line.strip_prefix("range: bytes=").filter(|_| ranges) {
            from = r.split('-').next().unwrap().parse().unwrap();
        }
    }
    let all = body.len();
    let status = match (all, from) {
        (0, _) => "404 Not Found".to_string(),
        (_, 0) => "200 OK".to_string(),
        _ => format!(
            "206 Partial Content\r\nContent-Range: bytes {from}-{}/{all}",
            all - 1
        ),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
        all - from,
        if ranges {
            "Accept-Ranges: bytes\r\n"
        } else {
            ""
        },
    );
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(&body[from..]));
}

fn source(uri: &str, start_s: u32, speed: u32) -> Source {
    Source {
        id: 7,
        uri: uri.into(),
        start_s,
        speed,
        agent: "test".into(),
    }
}

fn next(e: &Engine) -> SourceEvent {
    let events = e.events();
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        match events.try_recv() {
            Ok(EngineEvent::Source(7, what)) => return what,
            Ok(other) => panic!("not from the source: {other:?}"),
            Err(_) => assert!(Instant::now() < until, "nothing came"),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn until(e: &Engine, want: SourceEvent) {
    loop {
        let got = next(e);
        if got == want {
            return;
        }
        assert!(
            !matches!(got, SourceEvent::Ended | SourceEvent::Failed { .. }),
            "{got:?} came, not {want:?}"
        );
    }
}

fn at_place(e: &Engine) -> u32 {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(s) = e.place() {
            return s;
        }
        assert!(Instant::now() < until, "it never got to its place");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A file of `secs` seconds, and its address.
fn file(secs: usize) -> (tempfile::TempDir, String) {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("episode.mp3");
    std::fs::write(&f, mp3(secs)).unwrap();
    let uri = format!("file://{}", f.display());
    (d, uri)
}

#[test]
fn starts_where_it_was_left() {
    let (_d, uri) = file(6);
    for uri in [uri, serve(mp3(6), true)] {
        let e = Engine::new(Sink::Fake);
        e.open(&source(&uri, 5, 100), AS_IT_IS);
        until(&e, SourceEvent::Length(6));
        until(&e, SourceEvent::Playing);
        let place = e.place();
        assert!(matches!(place, Some(5 | 6)), "{uri}: {place:?}");
        until(&e, SourceEvent::Ended);
        assert_eq!(e.place(), None);
    }
}

#[test]
fn twice_the_speed_takes_half_the_time() {
    let (_d, uri) = file(6);
    let e = Engine::new(Sink::Fake);
    // From the start, and changed on the way.
    for first in [200, 100] {
        e.open(&source(&uri, 0, first), AS_IT_IS);
        until(&e, SourceEvent::Playing);
        let began = Instant::now();
        assert!(first == 200 || e.speed(200));
        until(&e, SourceEvent::Ended);
        let took = began.elapsed().as_secs_f32();
        assert!((2.0..5.0).contains(&took), "from {first}%: {took} seconds");
    }
}

#[test]
fn held_while_it_loads_and_moved_while_held() {
    let e = Engine::new(Sink::Fake);
    e.open(&source(&serve(mp3(6), true), 2, 100), AS_IT_IS);
    e.listen(false);
    assert_eq!(at_place(&e), 2);
    assert!(e.jump(4));
    assert_eq!(at_place(&e), 4);
    while let Ok(ev) = e.events().try_recv() {
        assert_ne!(ev, EngineEvent::Source(7, SourceEvent::Playing));
    }
    e.listen(true);
    until(&e, SourceEvent::Playing);
    until(&e, SourceEvent::Ended);
}

#[test]
fn knows_what_it_can_play() {
    assert!(decodes("audio/mpeg, mpegversion=1, layer=3"));
    assert!(!decodes("audio/x-no-such-kind"));
    assert!(!decodes("no kind at all;;"));
}

#[test]
fn says_why_it_cant_play() {
    let d = tempfile::tempdir().unwrap();
    let text = d.path().join("page.mp3");
    std::fs::write(&text, "This is a page and not a sound. ".repeat(200)).unwrap();
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let e = Engine::new(Sink::Fake);
    for (uri, start, why) in [
        (format!("file://{}", text.display()), 0, Fault::Format),
        (
            format!("file://{}/none.mp3", d.path().display()),
            0,
            Fault::Unreachable,
        ),
        (serve(Vec::new(), true), 0, Fault::Unreachable),
        (
            format!("http://{}/x.mp3", closed.unwrap()),
            0,
            Fault::Unreachable,
        ),
        (serve(mp3(60), false), 30, Fault::NoSeeking),
    ] {
        e.open(&source(&uri, start, 100), AS_IT_IS);
        println!("{uri}");
        until(&e, SourceEvent::Failed { why, at: None });
    }
    // From the beginning that last server is fine.
    e.open(&source(&serve(mp3(2), false), 0, 100), AS_IT_IS);
    until(&e, SourceEvent::Playing);
}

/// A server that nothing may ask.
fn forbidden() -> (TcpListener, String) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let at = format!("http://{}/stolen.ts", server.local_addr().unwrap());
    (server, at)
}

#[test]
fn a_redirect_is_never_followed_by_the_player() {
    let (elsewhere, to) = forbidden();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let uri = format!("http://{}/episode.mp3", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let asked = BufReader::new(stream.try_clone().unwrap()).lines();
            asked
                .map_while(Result::ok)
                .take_while(|l| !l.is_empty())
                .for_each(drop);
            let head = format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(head.as_bytes());
        }
    });
    let e = Engine::new(Sink::Fake);
    e.open(&source(&uri, 0, 100), AS_IT_IS);
    let (why, at) = (Fault::Unreachable, None);
    until(&e, SourceEvent::Failed { why, at });
    assert!(elsewhere.accept().is_err(), "it went where it was sent");
}

/// A QuickTime file that only says where the sound is.
fn quicktime(url: &str) -> Vec<u8> {
    fn atom(kind: &[u8], inside: &[u8]) -> Vec<u8> {
        let size = (inside.len() as u32 + 8).to_be_bytes();
        [&size[..], kind, inside].concat()
    }
    let size = (url.len() as u32 + 1).to_be_bytes();
    let place = [&b"\0\0\0\0url "[..], &size, url.as_bytes(), b"\0"].concat();
    let moov = atom(b"rmra", &atom(b"rmda", &atom(b"rdrf", &place)));
    [atom(b"ftyp", b"qt  \0\0\0\0qt  "), atom(b"moov", &moov)].concat()
}

#[test]
fn an_episode_that_only_holds_addresses_is_no_sound_and_asks_nobody() {
    let (elsewhere, to) = forbidden();
    let list = format!("#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n{to}\n#EXT-X-ENDLIST\n");
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("episode.mp3");
    let e = Engine::new(Sink::Fake);
    // What a player does with the second kind depends on who is first.
    for body in [list.into_bytes()]
        .into_iter()
        .chain(vec![quicktime(&to); 20])
    {
        std::fs::write(&f, &body).unwrap();
        let file = format!("file://{}", f.display());
        for uri in [file, serve(body, true)] {
            e.open(&source(&uri, 0, 100), AS_IT_IS);
            let (why, at) = (Fault::Format, None);
            until(&e, SourceEvent::Failed { why, at });
            assert!(elsewhere.accept().is_err(), "{uri} asked for more");
        }
    }
}

#[test]
fn plays_what_was_found_and_says_when_it_may_not() {
    let (_server, uri) = forbidden();
    let e = Engine::new(Sink::Fake);
    e.open(&source(&uri, 0, 100), |_| Err(Fault::Refused));
    let (why, at) = (Fault::Refused, None);
    until(&e, SourceEvent::Failed { why, at });

    // Held and moved before it is known where it is.
    let (_d, file) = file(6);
    e.open(&source(&file, 0, 100), |uri| {
        std::thread::sleep(Duration::from_millis(300));
        Ok(uri.to_owned())
    });
    e.listen(false);
    assert!(e.jump(3));
    assert_eq!(e.place(), None);
    assert_eq!(at_place(&e), 3);
    e.listen(true);
    until(&e, SourceEvent::Playing);
}

#[test]
fn many_unreachable() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let d = tempfile::tempdir().unwrap();
    let text = d.path().join("page.mp3");
    std::fs::write(&text, "This is a page and not a sound. ".repeat(200)).unwrap();
    for (what, uri) in [
        ("closed", format!("http://{}/x.mp3", closed.unwrap())),
        ("missing", serve(Vec::new(), true)),
        ("nofile", format!("file://{}/none.mp3", d.path().display())),
        ("text", format!("file://{}", text.display())),
    ] {
        let mut seen = std::collections::BTreeMap::new();
        let e = Engine::new(Sink::Fake);
        for _ in 0..1000 {
            e.open(&source(&uri, 0, 100), AS_IT_IS);
            let mut all = String::new();
            loop {
                let ev = next(&e);
                all += &format!("{ev:?} ");
                if matches!(ev, SourceEvent::Ended | SourceEvent::Failed { .. }) {
                    break;
                }
            }
            *seen.entry(all).or_insert(0) += 1;
        }
        println!("SEEN {what} {seen:?}");
    }
    panic!("to show it");
}
