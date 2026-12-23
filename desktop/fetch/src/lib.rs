//! Reads one address over https, without cookies or a cache, and only from the internet: never from
//! this computer or the network it is on. Behind a proxy, that is told by the address alone.

use std::cell::Cell;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gio::glib;
use gio::glib::translate::IntoGlib;
use soup::prelude::*;

pub const USER_AGENT: &str = "PlutosOS (+https://github.com/plutos-operating-system/plutos-os)";
const MAX_HOPS: usize = 10;
const CHUNK: u64 = 64 * 1024;
const SAVED_AT_ONCE: usize = 256 * 1024;
const URI_FLAGS: glib::UriFlags = glib::UriFlags::HAS_PASSWORD
    .union(glib::UriFlags::ENCODED_PATH)
    .union(glib::UriFlags::ENCODED_QUERY)
    .union(glib::UriFlags::ENCODED_FRAGMENT)
    .union(glib::UriFlags::SCHEME_NORMALIZE);

pub struct Ask {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The most the body may be, unpacked.
    pub max_bytes: u64,
    /// For all of it, redirects and the body included.
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Got {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Where the redirects ended.
    pub url: String,
    /// The same, when each of them was for good.
    pub moved_to: Option<String>,
}

impl Got {
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Offline,
    TimedOut,
    TooBig,
    /// The address, or one it leads to, isn't https or isn't on the internet.
    Refused,
    Failed,
}

pub async fn get(ask: Ask) -> Result<Got, Fault> {
    fetch(&ask, cfg!(feature = "test-hooks"), public).await
}

/// Where `url` leads, for a player that follows no redirects itself. Only its first bytes are
/// asked for, and none are read.
pub async fn find(url: &str, timeout: Duration) -> Result<String, Fault> {
    find_from(url, timeout, cfg!(feature = "test-hooks"), public).await
}

async fn find_from(
    url: &str,
    timeout: Duration,
    local_http: bool,
    may: fn(IpAddr) -> bool,
) -> Result<String, Fault> {
    let part = [("Range".to_owned(), "bytes=0-1".to_owned())];
    let answer = glib::future_with_timeout(timeout, reach(url, &part, local_http, may)).await;
    Ok(answer.unwrap_or(Err(Fault::TimedOut))?.uri.to_str().into())
}

/// `may`: which addresses https may go to.
async fn fetch(ask: &Ask, local_http: bool, may: fn(IpAddr) -> bool) -> Result<Got, Fault> {
    glib::future_with_timeout(ask.timeout, follow(ask, local_http, may))
        .await
        .unwrap_or(Err(Fault::TimedOut))
}

async fn follow(ask: &Ask, local_http: bool, may: fn(IpAddr) -> bool) -> Result<Got, Fault> {
    let answer = reach(&ask.url, &ask.headers, local_http, may).await?;
    if answer.length > ask.max_bytes {
        return Err(Fault::TooBig);
    }
    let body = read(&answer.stream, ask.max_bytes).await?;
    if !answer.is_whole() {
        return Err(Fault::Failed);
    }
    let mut list = Vec::new();
    let headers = &answer.headers;
    headers.foreach(|n, v| list.push((n.to_owned(), v.to_owned())));
    let url = String::from(answer.uri.to_str());
    Ok(Got {
        status: answer.status,
        headers: list,
        body,
        moved_to: answer.for_good.then(|| url.clone()),
        url,
    })
}

/// A reply, before its body is read.
struct Answer {
    message: soup::Message,
    stream: gio::InputStream,
    status: u16,
    headers: soup::MessageHeaders,
    /// How much the server says is to come.
    length: u64,
    uri: glib::Uri,
    /// There were redirects, each of them for good.
    for_good: bool,
    /// It ends what it still reads when it goes.
    _session: soup::Session,
}

impl Answer {
    /// soup takes a connection that breaks off for the end of the body.
    fn is_whole(&self) -> bool {
        let metrics = self.message.metrics();
        metrics.is_some_and(|mut m| m.response_body_bytes_received() >= self.length)
    }
}

async fn reach(
    url: &str,
    more: &[(String, String)],
    local_http: bool,
    may: fn(IpAddr) -> bool,
) -> Result<Answer, Fault> {
    // glib's strings end at a NUL.
    let plain = |s: &str| !s.contains(char::is_control);
    if !plain(url) || !more.iter().all(|(n, v)| plain(n) && plain(v)) {
        return Err(Fault::Refused);
    }
    let mut uri = glib::Uri::parse(url, URI_FLAGS).map_err(|_| Fault::Refused)?;
    let session = soup::Session::builder().user_agent(USER_AGENT).build();
    let (mut moved, mut for_a_while) = (false, false);
    for _ in 0..MAX_HOPS {
        if !allowed(&uri, local_http, may) {
            return Err(Fault::Refused);
        }
        let message = soup::Message::from_uri("GET", &uri);
        message.add_flags(soup::MessageFlags::NO_REDIRECT | soup::MessageFlags::COLLECT_METRICS);
        if let Some(h) = message.request_headers() {
            for (name, value) in more {
                h.append(name, value);
            }
        }
        let refused = Rc::new(Cell::new(false));
        if uri.scheme() == "https" {
            let refused = refused.clone();
            // connect_network_event ends the program when there is no connection yet.
            message.connect_local("network-event", false, move |values| {
                let event = values[1].get::<gio::SocketClientEvent>();
                let connection = values[2].get::<Option<gio::IOStream>>();
                if event.is_ok_and(|e| e == gio::SocketClientEvent::Connecting)
                    && !connection.is_ok_and(|c| c.is_some_and(|c| may_connect(&c, may)))
                {
                    refused.set(true);
                }
                None
            });
        }
        let stream = session
            .send_future(&message, glib::Priority::DEFAULT)
            .await
            .map_err(|e| match refused.get() {
                true => Fault::Refused,
                false => fault(&e, online()),
            })?;
        let status = u16::try_from(message.status().into_glib()).unwrap_or(0);
        let headers = message.response_headers().ok_or(Fault::Failed)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(to) = headers.one("Location")
        {
            uri = uri
                .parse_relative(&to, URI_FLAGS)
                .map_err(|_| Fault::Failed)?;
            if more.iter().any(|(n, _)| n == "Range" || n == "Accept-Encoding") {
                return Err(Fault::Failed);
            }
            moved = true;
            for_a_while |= status == 0;
            continue;
        }
        // A 304 may name the length of the body it doesn't send.
        let length = match status {
            304 => 0,
            _ => u64::try_from(headers.content_length()).unwrap_or(0),
        };
        return Ok(Answer {
            message,
            stream,
            status,
            headers,
            length,
            uri,
            for_good: moved && !for_a_while,
            _session: session,
        });
    }
    Err(Fault::Failed)
}

pub struct Save<'a> {
    pub url: &'a str,
    /// What is in it already is kept, if the server still has the same.
    pub file: &'a Path,
    /// What the server called the version that is in it.
    pub tag: Option<String>,
    /// The most the file may be.
    pub max_bytes: u64,
    /// The longest it waits for more to come.
    pub patience: Duration,
}

/// How far a file is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    pub tag: Option<String>,
    pub bytes: u64,
    pub size: Option<u64>,
}

#[derive(Debug)]
pub enum NotSaved {
    Fault(Fault),
    /// The server said no, with this status.
    Status(u16),
    /// It sent a page to read.
    Page,
    Disk(glib::Error),
}

impl From<Fault> for NotSaved {
    fn from(fault: Fault) -> NotSaved {
        NotSaved::Fault(fault)
    }
}

/// Reads an address into a file, and tells how far it is before each part of it. When it fails
/// or is dropped, what came so far stays there.
pub async fn save(what: Save<'_>, told: impl Fn(&Saved)) -> Result<Saved, NotSaved> {
    save_from(what, told, cfg!(feature = "test-hooks"), public).await
}

async fn within<T>(
    patience: Duration,
    f: impl Future<Output = Result<T, Fault>>,
) -> Result<T, Fault> {
    let done = glib::future_with_timeout(patience, f).await;
    done.unwrap_or(Err(Fault::TimedOut))
}

async fn save_from(
    what: Save<'_>,
    told: impl Fn(&Saved),
    local_http: bool,
    may: fn(IpAddr) -> bool,
) -> Result<Saved, NotSaved> {
    let there = std::fs::metadata(what.file).map_or(0, |m| m.len());
    let mut from = if what.tag.is_some() { there } else { 0 };
    let answer = loop {
        let mut headers = vec![("Accept-Encoding".to_owned(), "identity".to_owned())];
        if let Some(tag) = what.tag.as_ref().filter(|_| from > 0) {
            headers.push(("Range".to_owned(), format!("bytes={from}-")));
            headers.push(("If-Range".to_owned(), tag.clone()));
        }
        let answer = within(what.patience, reach(what.url, &headers, local_http, may)).await?;
        if answer.status != 416 || from == 0 {
            break answer;
        }
        from = 0;
    };
    match answer.status {
        206 if answer.headers.content_range().map(|r| r.0) == i64::try_from(from).ok() => {}
        206 => return Err(Fault::Failed.into()),
        200 => from = 0,
        status => return Err(NotSaved::Status(status)),
    }
    let header = |name: &str| answer.headers.one(name).map(String::from);
    if header("Content-Type").is_some_and(|t| t.to_ascii_lowercase().contains("html")) {
        return Err(NotSaved::Page);
    }
    let mut saved = Saved {
        // A weak one says only that it sounds the same.
        tag: header("ETag")
            .filter(|t| !t.starts_with("W/"))
            .or_else(|| header("Last-Modified")),
        bytes: from,
        size: (answer.length > 0).then_some(from + answer.length),
    };
    if saved.size.is_some_and(|s| s > what.max_bytes) {
        return Err(Fault::TooBig.into());
    }
    let flags = gio::FileCreateFlags::PRIVATE;
    let file = gio::File::for_path(what.file);
    let file = file.append_to_future(flags, glib::Priority::DEFAULT).await;
    let file = file.map_err(NotSaved::Disk)?;
    if from == 0 {
        let whole = file.truncate(0, gio::Cancellable::NONE);
        whole.map_err(NotSaved::Disk)?;
    }
    loop {
        told(&saved);
        let more = async {
            let more = answer
                .stream
                .read_bytes_future(SAVED_AT_ONCE, glib::Priority::DEFAULT);
            more.await.map_err(|e| fault(&e, online()))
        };
        let more = within(what.patience, more).await?;
        if more.is_empty() {
            break;
        }
        saved.bytes += more.len() as u64;
        if saved.bytes > what.max_bytes {
            return Err(Fault::TooBig.into());
        }
        match file.write_all_future(more, glib::Priority::DEFAULT).await {
            Ok((_, _, None)) => {}
            Ok((_, _, Some(e))) | Err((_, e)) => return Err(NotSaved::Disk(e)),
        }
    }
    let closed = file.close_future(glib::Priority::DEFAULT).await;
    closed.map_err(NotSaved::Disk)?;
    if saved.bytes == 0 || !answer.is_whole() {
        return Err(Fault::Failed.into());
    }
    Ok(saved)
}

fn allowed(uri: &glib::Uri, local_http: bool, may: fn(IpAddr) -> bool) -> bool {
    let host = uri.host().unwrap_or_default();
    match uri.scheme().as_str() {
        "https" => {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            let here = name == "localhost" || name.ends_with(".localhost");
            !name.is_empty() && !here && name.parse().map_or(true, may)
        }
        "http" => local_http && matches!(host.as_str(), "127.0.0.1" | "::1" | "localhost"),
        _ => false,
    }
}

/// Closes the socket of a connection to an address that it may not go to, so that it is never made.
fn may_connect(connection: &gio::IOStream, may: fn(IpAddr) -> bool) -> bool {
    let Some(connection) = connection.downcast_ref::<gio::SocketConnection>() else {
        return false;
    };
    let address = connection.remote_address().ok();
    let ip = match address.and_downcast::<gio::InetSocketAddress>() {
        // The person's own proxy, which may well be nearby.
        Some(address) if address.is::<gio::ProxyAddress>() => return true,
        Some(address) => IpAddr::from(address.address()),
        None => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
    };
    may(ip) || {
        let _ = connection.socket().close();
        false
    }
}

fn public(ip: IpAddr) -> bool {
    let v6 = match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let shared = a == 100 && (64..128).contains(&b);
            return !(a == 0
                || shared
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast());
        }
        IpAddr::V6(v6) => v6,
    };
    let s = v6.segments();
    let v4 = |high: u16, low: u16| {
        let [[a, b], [c, d]] = [high.to_be_bytes(), low.to_be_bytes()];
        public(Ipv4Addr::new(a, b, c, d).into())
    };
    match s {
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low] => v4(high, low),
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => v4(high, low),
        [0x2002, high, low, ..] => v4(high, low),
        // Unique local, link-local, the old site-local, and multicast.
        [first, ..] => !matches!(first, 0xfc00..=0xfdff | 0xfe80..=0xfeff | 0xff00..),
    }
}

async fn read(stream: &gio::InputStream, max: u64) -> Result<Vec<u8>, Fault> {
    let mut body = Vec::new();
    loop {
        let left = max - body.len() as u64;
        // When it is full, one more byte tells whether the body goes on.
        let want = left.clamp(1, CHUNK) as usize;
        let bytes = stream
            .read_bytes_future(want, glib::Priority::DEFAULT)
            .await
            .map_err(|e| fault(&e, online()))?;
        if bytes.is_empty() {
            return Ok(body);
        }
        if left == 0 {
            return Err(Fault::TooBig);
        }
        body.extend_from_slice(&bytes);
    }
}

fn online() -> bool {
    gio::NetworkMonitor::default().is_network_available()
}

fn fault(e: &glib::Error, online: bool) -> Fault {
    if e.matches(gio::IOErrorEnum::TimedOut) {
        Fault::TimedOut
    } else if !online
        || e.matches(gio::IOErrorEnum::NetworkUnreachable)
        || e.matches(gio::IOErrorEnum::HostUnreachable)
        || e.matches(gio::ResolverError::TemporaryFailure)
    {
        Fault::Offline
    } else {
        Fault::Failed
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::thread;

    use super::*;

    /// Answers each connection with `answer`, and tells what was asked.
    fn server(
        answer: impl Fn(&str, &mut TcpStream) + Send + 'static,
    ) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (tx, rx) = channel();
        thread::spawn(move || {
            for mut c in listener.incoming().flatten() {
                let (mut asked, mut some) = (Vec::new(), [0; 1024]);
                // 0x16 starts a TLS hello, which has no blank line to wait for.
                while !asked.ends_with(b"\r\n\r\n") && asked.first() != Some(&0x16) {
                    match c.read(&mut some) {
                        Ok(n) if n > 0 => asked.extend_from_slice(&some[..n]),
                        _ => break,
                    }
                }
                let asked = String::from_utf8_lossy(&asked).into_owned();
                let _ = tx.send(asked.clone());
                answer(&asked, &mut c);
            }
        });
        (at, rx)
    }

    fn say(c: &mut TcpStream, head: &str, body: &[u8]) {
        let _ = c.write_all(format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").as_bytes());
        let _ = c.write_all(body);
    }

    fn ask(url: String, max_bytes: u64) -> Ask {
        Ask {
            url,
            headers: vec![("If-Modified-Since".into(), "yesterday".into())],
            max_bytes,
            timeout: Duration::from_secs(20),
        }
    }

    fn run(ask: Ask, local_http: bool) -> Result<Got, Fault> {
        glib::MainContext::new().block_on(fetch(&ask, local_http, public))
    }

    #[test]
    fn hands_back_the_reply_and_names_only_the_project() {
        let (at, asked) = server(|_, c| {
            say(
                c,
                "203 Fine\r\nExpires: later\r\nSet-Cookie: a=b\r\nX-Odd: caf\u{e9}",
                b"hello",
            )
        });
        let mut a = ask(format!("http://{at}/x?y=1"), 100);
        a.headers.push(("User-Agent".into(), "Somebody".into()));
        let got = run(a, true).unwrap();
        assert_eq!((got.status, got.body.as_slice()), (203, &b"hello"[..]));
        assert_eq!(got.header("expires"), Some("later"));
        assert_eq!(got.header("X-Odd"), Some("caf\u{e9}"));
        assert_eq!(got.header("nothing"), None);
        assert_eq!(got.url, format!("http://{at}/x?y=1"));

        let first = asked.recv().unwrap();
        assert!(first.starts_with("GET /x?y=1 HTTP/1.1\r\n"), "{first}");
        assert!(
            first.contains(&format!("User-Agent: {USER_AGENT}\r\n")),
            "{first}"
        );
        assert!(!first.contains("Somebody"), "{first}");
        assert!(first.contains("If-Modified-Since: yesterday\r\n"));
        assert!(!first.contains("Accept-Language"), "{first}");

        // No cache and no cookies: the server is asked again, the same way.
        run(ask(format!("http://{at}/x?y=1"), 100), true).unwrap();
        assert!(!asked.recv().unwrap().contains("Cookie"));
    }

    #[test]
    fn header_bytes_that_are_not_text_do_no_harm() {
        let (at, _asked) = server(|_, c| {
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nX-\xff: \xfe\xff\r\nX-Bad: \xe9\r\n\r\nok");
        });
        let got = run(ask(format!("http://{at}/"), 100), true).unwrap();
        assert_eq!(got.body, b"ok");
        assert_eq!(got.header("X-Bad"), Some("\u{fffd}"));
    }

    #[test]
    fn only_https_and_never_plain_http_elsewhere() {
        for url in [
            "http://example.org/",
            "http://192.0.2.1/",
            "http://localhost.example.org/",
            "http://127.0.0.1@example.org/",
            "file:///etc/passwd",
            "ftp://example.org/",
            "https:///nowhere",
            "https:",
            "not an address",
            "",
            "https://example.org/\0",
            "https://example.org/\r\nX: y",
        ] {
            assert_eq!(run(ask(url.into(), 9), true), Err(Fault::Refused), "{url}");
        }
        let (at, asked) = server(|_, c| say(c, "200 OK", b"hello"));
        let local = format!("http://{at}/");
        assert_eq!(run(ask(local.clone(), 9), false), Err(Fault::Refused));
        if !cfg!(feature = "test-hooks") {
            let got = glib::MainContext::new().block_on(get(ask(local, 9)));
            assert_eq!(got, Err(Fault::Refused));
        }
        assert!(asked.try_recv().is_err());
    }

    #[test]
    fn https_connects_and_never_falls_back_to_plain() {
        let (at, asked) = server(|_, c| say(c, "200 OK", b"hello"));
        let url = format!("https://{at}/");
        let got = glib::MainContext::new().block_on(fetch(&ask(url, 9), true, |_| true));
        assert_eq!(got, Err(Fault::Failed));
        assert!(asked.recv().unwrap().starts_with('\u{16}'));
        assert!(asked.try_iter().all(|hello| !hello.starts_with("GET")));
    }

    #[test]
    fn nothing_here_or_nearby_is_asked() {
        // Every connection is told, also one that says nothing.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        for host in ["127.0.0.1", "localhost", "[::ffff:127.0.0.1]"] {
            let url = format!("https://{host}:{port}/");
            assert_eq!(
                run(ask(url.clone(), 9), false),
                Err(Fault::Refused),
                "{url}"
            );
            // Not after a redirect either.
            let (at, _asked) = server(move |_, c| {
                say(c, &format!("302 Found\r\nLocation: {url}"), b"");
            });
            let got = run(ask(format!("http://{at}/"), 9), true);
            assert_eq!(got, Err(Fault::Refused), "{host}");
        }
        assert!(listener.accept().is_err());
    }

    #[test]
    fn a_name_that_leads_nearby_is_not_connected_to() {
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("https://{}/", listener.local_addr().unwrap());
        // Fine as it is written, as a name is, and not where it leads.
        let may = |_| LOOKS.fetch_add(1, Ordering::SeqCst) == 0;
        let got = glib::MainContext::new().block_on(fetch(&ask(url, 9), false, may));
        assert_eq!(got, Err(Fault::Refused));
        assert_eq!(LOOKS.load(Ordering::SeqCst), 2);
        assert!(listener.accept().is_err());
    }

    #[test]
    fn tells_public_addresses_from_the_others() {
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "127.8.8.8",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd12::1",
            "ff02::1",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "157.249.81.141",
            "172.32.0.1",
            "100.128.0.1",
            "192.169.0.1",
            "2606:4700::1111",
            "::ffff:157.249.81.141",
            "64:ff9b::9df9:518d",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_redirect_is_followed_but_not_to_plain_http() {
        let (at, asked) = server(|asked, c| match asked.split(' ').nth(1) {
            Some("/a") => say(c, "302 Found\r\nLocation: b?c\r\nSet-Cookie: a=b", b"no"),
            Some("/b?c") => say(c, "200 OK", b"yes"),
            Some("/out") => say(c, "301 Moved\r\nLocation: http://example.org/", b""),
            _ => say(c, "307 Again\r\nLocation: /round", b""),
        });
        let got = run(ask(format!("http://{at}/a"), 9), true).unwrap();
        assert_eq!(got.body, b"yes");
        assert_eq!(got.url, format!("http://{at}/b?c"));
        let hops = [asked.recv().unwrap(), asked.recv().unwrap()];
        assert!(hops[1].contains("If-Modified-Since: yesterday"));
        assert!(!hops[1].contains("Cookie"), "{}", hops[1]);

        let out = run(ask(format!("http://{at}/out"), 9), true);
        assert_eq!(out, Err(Fault::Refused));
        let round = run(ask(format!("http://{at}/round"), 9), true);
        assert_eq!(round, Err(Fault::Failed));
        assert_eq!(asked.try_iter().count(), 1 + MAX_HOPS);
    }

    #[test]
    fn a_move_for_good_is_told_from_one_for_a_while() {
        let (at, _asked) = server(|asked, c| {
            let to = |status, to| format!("{status} Moved\r\nLocation: {to}");
            let head = match asked.split(' ').nth(1) {
                Some("/for-good") => to(301, "/again"),
                Some("/again") => to(308, "/there"),
                Some("/for-a-while") => to(302, "/for-good"),
                Some("/then-for-a-while") => to(301, "/soon-back"),
                Some("/soon-back") => to(307, "/there"),
                _ => "200 OK".into(),
            };
            say(c, &head, b"");
        });
        let there = format!("http://{at}/there");
        for (path, moved) in [
            ("for-good", true),
            ("again", true),
            ("for-a-while", false),
            ("then-for-a-while", false),
            ("there", false),
        ] {
            let got = run(ask(format!("http://{at}/{path}"), 9), true).unwrap();
            assert_eq!(got.url, there, "{path}");
            assert_eq!(got.moved_to, moved.then(|| there.clone()), "{path}");
        }
    }

    #[test]
    fn finds_where_an_address_leads_without_reading_it() {
        let (at, asked) = server(|asked, c| match asked.split(' ').nth(1) {
            Some("/a") => say(c, "302 Found\r\nLocation: /b", b""),
            Some("/plain") => say(c, "302 Found\r\nLocation: http://example.org/", b""),
            Some("/near") => say(c, "302 Found\r\nLocation: https://192.168.1.1/", b""),
            // Never ends.
            _ => {
                say(c, "200 OK", b"");
                while c.write_all(&[b'x'; 4096]).is_ok() {}
            }
        });
        let find = |path: &str| {
            let url = format!("http://{at}/{path}");
            let found = find_from(&url, Duration::from_secs(20), true, public);
            glib::MainContext::new().block_on(found)
        };
        assert_eq!(find("a"), Ok(format!("http://{at}/b")));
        assert!(asked.recv().unwrap().contains("Range: bytes=0-1\r\n"));
        assert_eq!(find("plain"), Err(Fault::Refused));
        assert_eq!(find("near"), Err(Fault::Refused));
    }

    #[test]
    fn stops_reading_at_the_most_it_may() {
        let (at, _asked) = server(|asked, c| match asked.split(' ').nth(1) {
            Some("/said") => say(c, "200 OK\r\nContent-Length: 11", b""),
            Some("/same") => say(c, "304 Same\r\nContent-Length: 11", b""),
            Some("/ten") => say(c, "200 OK", &[b'x'; 10]),
            Some("/eleven") => say(c, "200 OK", &[b'x'; 11]),
            // Never ends, so this returns only when the reader hangs up.
            _ => {
                say(c, "200 OK", b"");
                while c.write_all(&[b'x'; 4096]).is_ok() {}
            }
        });
        let get = |path: &str, max| run(ask(format!("http://{at}{path}"), max), true);
        assert_eq!(get("/ten", 10).unwrap().body, [b'x'; 10]);
        assert_eq!(get("/eleven", 10), Err(Fault::TooBig));
        assert_eq!(get("/said", 10), Err(Fault::TooBig));
        assert_eq!(get("/same", 10).unwrap().status, 304);
        assert_eq!(get("/endless", 200_000), Err(Fault::TooBig));
        assert_eq!(get("/ten", 10).unwrap().body, [b'x'; 10]);
    }

    #[test]
    fn a_packed_body_counts_unpacked() {
        let (at, asked) = server(|_, c| {
            let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            z.write_all(&[b'x'; 100_000]).unwrap();
            say(c, "200 OK\r\nContent-Encoding: gzip", &z.finish().unwrap());
        });
        let got = run(ask(format!("http://{at}/"), 100_000), true).unwrap();
        assert_eq!(got.body.len(), 100_000);
        assert!(asked.recv().unwrap().contains("gzip"));
        let small = run(ask(format!("http://{at}/"), 99_999), true);
        assert_eq!(small, Err(Fault::TooBig));
    }

    #[test]
    fn a_body_cut_short_is_a_failure() {
        let (at, _asked) = server(|asked, c| {
            if asked.starts_with("GET /packed") {
                let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
                z.write_all(b"only this and then some more").unwrap();
                let z = z.finish().unwrap();
                let head = format!(
                    "200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}",
                    z.len()
                );
                say(c, &head, &z[..z.len() - 15]);
            } else if asked.starts_with("GET /open") {
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nonly this");
            } else {
                say(c, "200 OK\r\nContent-Length: 50", b"only this");
            }
        });
        for path in ["plain", "packed", "open"] {
            let got = run(ask(format!("http://{at}/{path}"), 100), true);
            assert!(got.is_err(), "{path}: {got:?}");
        }
    }

    #[test]
    fn a_silent_server_times_out() {
        // Never accepted: the system answers the connection, nobody the ask.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut a = ask(format!("http://{}/", listener.local_addr().unwrap()), 9);
        a.timeout = Duration::from_millis(50);
        assert_eq!(run(a, true), Err(Fault::TimedOut));
    }

    /// Serves one file, and goes on in it for who has its first version.
    fn ranged(body: &'static [u8]) -> (String, Receiver<String>) {
        server(move |asked, c| {
            let line = |name: &str| asked.lines().find_map(|l| l.strip_prefix(name));
            let from = line("Range: bytes=").filter(|_| line("If-Range: ") == Some("\"one\""));
            let from = from.map(|r| r.trim_end_matches('-').parse::<usize>().unwrap());
            let all = body.len();
            match from {
                Some(from) if from >= all => say(c, "416 No\r\nContent-Length: 0", b""),
                Some(from) => {
                    let part = format!("bytes {from}-{}/{all}", all - 1);
                    let head = format!(
                        "206 Part\r\nETag: \"one\"\r\nContent-Range: {part}\r\nContent-Length: {}",
                        all - from
                    );
                    say(c, &head, &body[from..]);
                }
                None => {
                    let head = format!("200 OK\r\nETag: \"one\"\r\nContent-Length: {all}");
                    say(c, &head, body);
                }
            }
        })
    }

    /// Saves to `file`, which holds a part called `tag`. Also gives what was told on the way.
    fn keep(
        url: String,
        file: &Path,
        tag: Option<&str>,
        max_bytes: u64,
        patience: Duration,
    ) -> (Result<Saved, NotSaved>, Vec<Saved>) {
        let told = RefCell::new(Vec::new());
        let what = Save {
            url: &url,
            file,
            tag: tag.map(str::to_owned),
            max_bytes,
            patience,
        };
        let tell = |s: &Saved| told.borrow_mut().push(s.clone());
        let done = glib::MainContext::new().block_on(save_from(what, tell, true, public));
        (done, told.into_inner())
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn a_file_is_saved_and_goes_on_where_it_stopped() {
        let (at, asked) = ranged(b"hello, bread");
        let url = format!("http://{at}/rye.mp3");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rye.part");
        let whole = Saved {
            tag: Some("\"one\"".into()),
            bytes: 12,
            size: Some(12),
        };
        for (there, tag, range) in [
            ("", None, None),
            ("hello", Some("\"one\""), Some("Range: bytes=5-\r\n")),
            // Of another version, of none that is known, and more than there is.
            ("other", Some("\"old\""), Some("Range: bytes=5-\r\n")),
            ("other", None, None),
            (
                "other, and more",
                Some("\"one\""),
                Some("Range: bytes=15-\r\n"),
            ),
        ] {
            std::fs::write(&file, there).unwrap();
            let (done, told) = keep(url.clone(), &file, tag, 100, LONG);
            assert_eq!(done.unwrap(), whole, "{there}");
            assert_eq!(std::fs::read(&file).unwrap(), b"hello, bread", "{there}");
            let from = if there == "hello" { 5 } else { 0 };
            assert_eq!((told[0].bytes, told[0].size), (from, Some(12)), "{there}");
            assert_eq!(told.last(), Some(&whole));
            let first = asked.try_iter().next().unwrap();
            assert!(first.contains("Accept-Encoding: identity\r\n"), "{first}");
            match range {
                Some(range) => assert!(first.contains(range), "{first}"),
                None => assert!(!first.contains("Range"), "{first}"),
            }
        }
    }

    #[test]
    fn what_came_stays_when_it_breaks_off_or_goes_silent() {
        let (at, _asked) = server(|asked, c| {
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nonly this");
            if asked.starts_with("GET /silent") {
                // Until the other side hangs up.
                let _ = c.read(&mut [0; 1]);
            }
        });
        let dir = tempfile::tempdir().unwrap();
        for (path, patience, why) in [
            ("broken", LONG, Fault::Failed),
            ("silent", Duration::from_secs(1), Fault::TimedOut),
        ] {
            let file = dir.path().join(path);
            let (done, _) = keep(format!("http://{at}/{path}"), &file, None, 100, patience);
            assert!(
                matches!(done, Err(NotSaved::Fault(f)) if f == why),
                "{done:?}"
            );
            assert_eq!(std::fs::read(&file).unwrap(), b"only this");
        }
    }

    #[test]
    fn a_page_an_error_and_too_much_are_not_saved() {
        let (at, _asked) = server(|asked, c| match asked.split(' ').nth(1) {
            Some("/gone") => say(c, "404 Gone", b"nothing"),
            Some("/page") => say(c, "200 OK\r\nContent-Type: text/HTML; x=y", b"sign in"),
            Some("/near") => say(c, "302 Found\r\nLocation: https://10.0.0.1/", b""),
            Some("/big") => say(c, "200 OK\r\nContent-Length: 11", b""),
            _ => {
                say(c, "200 OK", b"");
                while c.write_all(&[b'x'; 4096]).is_ok() {}
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("part");
        std::fs::write(&file, "part").unwrap();
        let get = |path: &str| keep(format!("http://{at}{path}"), &file, None, 10, LONG).0;
        assert!(matches!(get("/gone"), Err(NotSaved::Status(404))));
        assert!(matches!(get("/page"), Err(NotSaved::Page)));
        let near = get("/near");
        assert!(matches!(near, Err(NotSaved::Fault(Fault::Refused))));
        let big = get("/big");
        assert!(matches!(big, Err(NotSaved::Fault(Fault::TooBig))));
        assert_eq!(std::fs::read(&file).unwrap(), b"part");
        let endless = get("/endless");
        assert!(matches!(endless, Err(NotSaved::Fault(Fault::TooBig))));
        let nowhere = Path::new("/nowhere/at/all");
        let lost = keep(format!("http://{at}/endless"), nowhere, None, 10, LONG).0;
        assert!(matches!(lost, Err(NotSaved::Disk(_))));
    }

    #[test]
    fn tells_offline_from_a_failure() {
        let io = |k| glib::Error::new(k, "");
        assert_eq!(
            fault(&io(gio::IOErrorEnum::NetworkUnreachable), true),
            Fault::Offline
        );
        assert_eq!(
            fault(
                &glib::Error::new(gio::ResolverError::TemporaryFailure, ""),
                true
            ),
            Fault::Offline
        );
        assert_eq!(
            fault(&io(gio::IOErrorEnum::TimedOut), true),
            Fault::TimedOut
        );
        let gone = io(gio::IOErrorEnum::ConnectionRefused);
        assert_eq!(fault(&gone, true), Fault::Failed);
        assert_eq!(fault(&gone, false), Fault::Offline);
    }
}
