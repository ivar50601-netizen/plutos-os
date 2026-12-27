//! A narrow door between the Firefox add-on and agentd: two message types,
//! size caps, no tools, no state. Anything else is refused in plain words.
//!
//! The browser's first message says which door: `{"type":"pap"}` opens
//! `pap` mode ([`pap`], Task 44c, on Linux), the add-on's pages to the
//! helper, on a port of its own; anything else is the summary door, as it
//! always was ([`start`]).

#[cfg(target_os = "linux")]
pub mod pap;

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use pikko_ipc::{Request, Response, Where};
use serde::Deserialize;
use serde_json::{Value, json};

/// Page text beyond this many bytes is cut (on a character boundary).
pub const MAX_TEXT_BYTES: usize = 200 * 1024;
pub const MAX_TITLE_CHARS: usize = 300;
/// The most one request line to agentd may take: agentd's own limit, shared
/// through `pikko-ipc`. The page text is cut to fit under it, escaping and all.
pub const MAX_AGENTD_REQUEST_BYTES: usize = pikko_ipc::MAX_REQUEST_LINE_BYTES;
/// The most a frame from the browser may hold: the text cap plus room for JSON
/// escaping of it and the title.
pub const MAX_FRAME: usize = 1024 * 1024;
/// Browsers refuse host replies over 1 MB; stay well below.
const MAX_REPLY_CHARS: usize = 100_000;
const MAX_ERROR_CHARS: usize = 300;
/// Largest line accepted back from agentd.
const MAX_AGENTD_LINE: u64 = 4 * 1024 * 1024;

const UNSUPPORTED: &str = "That isn't supported.";
const NOT_RUNNING: &str = "Plutos's assistant isn't running.";

#[derive(Debug)]
pub enum HostError {
    /// The browser closed the pipe (cleanly, between frames).
    Eof,
    /// The length prefix is bigger than allowed; nothing was allocated or read.
    TooBig,
    Io(io::Error),
}

impl From<io::Error> for HostError {
    fn from(e: io::Error) -> Self {
        HostError::Io(e)
    }
}

/// Reads one frame: a 4-byte native-endian length, then that many bytes.
/// The length is checked before any buffer is allocated.
pub fn read_frame(r: &mut impl Read, max: usize) -> Result<Vec<u8>, HostError> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut len[got..]) {
            Ok(0) if got == 0 => return Err(HostError::Eof),
            Ok(0) => return Err(HostError::Io(io::ErrorKind::UnexpectedEof.into())),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let len = u32::from_ne_bytes(len) as usize;
    if len > max {
        return Err(HostError::TooBig);
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Writes one frame: a 4-byte native-endian length, then the JSON.
pub fn write_frame(w: &mut impl Write, v: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(v).map_err(io::Error::other)?;
    let len = u32::try_from(bytes.len()).map_err(|_| io::Error::other("frame too large"))?;
    w.write_all(&len.to_ne_bytes())?;
    w.write_all(&bytes)?;
    w.flush()
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Incoming {
    Status,
    Summarise { title: String, text: String },
}

/// Cuts `s` to at most `max` bytes without splitting a character.
pub fn truncate_on_char_boundary(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Cuts page `text` so the whole summarise request, as one JSON line, is at
/// most [`MAX_AGENTD_REQUEST_BYTES`]. Quotes, new lines and the like grow when
/// written as JSON, so the line itself is measured, not just the text.
fn fit_in_one_line<'a>(title: &str, text: &'a str) -> &'a str {
    let line_len = |text: &str| {
        let req = Request::SummarisePage {
            title: title.to_string(),
            text: text.to_string(),
        };
        // One more byte for the new line that ends it.
        serde_json::to_string(&req).map_or(usize::MAX, |s| s.len() + 1)
    };
    let mut text = text;
    loop {
        let len = line_len(text);
        if len <= MAX_AGENTD_REQUEST_BYTES {
            return text;
        }
        // A byte cut removes at least one byte of the line, and at most six
        // (a control character written as \u0001), so cut no more than the
        // excess over six and look again.
        let cut = (len - MAX_AGENTD_REQUEST_BYTES).div_ceil(6).min(text.len());
        text = truncate_on_char_boundary(text, text.len() - cut);
        if text.is_empty() {
            return text;
        }
    }
}

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn error(message: &str) -> Value {
    json!({ "type": "error", "message": message })
}

/// Where agentd's answers come from. The real one is a socket; tests use a fake.
pub trait Agent {
    /// Sends one request and returns the single reply, or `None` if agentd
    /// can't be reached or answers nonsense.
    fn send(&self, req: &Request) -> Option<Response>;
}

pub struct SocketAgent {
    socket: Option<PathBuf>,
}

impl SocketAgent {
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self { socket }
    }
}

impl Agent for SocketAgent {
    fn send(&self, req: &Request) -> Option<Response> {
        let mut stream = UnixStream::connect(self.socket.as_ref()?).ok()?;
        // A summary can take a while; a stuck daemon must not hold the browser forever.
        stream
            .set_read_timeout(Some(Duration::from_secs(120)))
            .ok()?;
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .ok()?;
        let mut line = serde_json::to_string(req).ok()?;
        line.push('\n');
        stream.write_all(line.as_bytes()).ok()?;
        let mut reply = String::new();
        BufReader::new(stream.take(MAX_AGENTD_LINE))
            .read_line(&mut reply)
            .ok()?;
        serde_json::from_str(&reply).ok()
    }
}

/// Answers one message from the browser. Only `status` and `summarise` ever
/// reach agentd; every other message, or any extra field, is refused here.
pub fn handle(raw: &[u8], agent: &dyn Agent) -> Value {
    let Ok(msg) = serde_json::from_slice::<Incoming>(raw) else {
        return error(UNSUPPORTED);
    };
    match msg {
        Incoming::Status => match agent.send(&Request::Status) {
            Some(Response::Status(_)) => json!({ "type": "status", "assistant": "on" }),
            // Not reachable, or not a status answer: treat as off.
            _ => json!({ "type": "status", "assistant": "off" }),
        },
        Incoming::Summarise { title, text } => {
            let title = cap_chars(&title, MAX_TITLE_CHARS);
            let text = truncate_on_char_boundary(&text, MAX_TEXT_BYTES);
            let text = fit_in_one_line(&title, text).to_string();
            match agent.send(&Request::SummarisePage { title, text }) {
                None => error(NOT_RUNNING),
                Some(Response::Done { message, place, .. }) => {
                    // Reported as it was, so the add-on never claims "device" for cloud work.
                    let place = if place == Some(Where::Cloud) {
                        "cloud"
                    } else {
                        "device"
                    };
                    json!({ "type": "summary", "text": cap_chars(&message, MAX_REPLY_CHARS), "where": place })
                }
                Some(Response::Refused { message, .. }) | Some(Response::Error { message }) => {
                    error(&cap_chars(&message, MAX_ERROR_CHARS))
                }
                Some(_) => error(UNSUPPORTED),
            }
        }
    }
}

/// Serves the browser on its pipe (`r`, `w`, unbuffered: `pap` mode reads
/// it directly) until it closes it. Its first message says which door.
pub fn start(r: &mut File, w: &mut File, agent: &dyn Agent) -> io::Result<()> {
    let first = match read_frame(r, MAX_FRAME) {
        Ok(raw) => raw,
        Err(HostError::Eof) => return Ok(()),
        Err(HostError::TooBig) => return write_frame(w, &error(UNSUPPORTED)),
        Err(HostError::Io(e)) => return Err(e),
    };
    #[cfg(target_os = "linux")]
    if pap::asks_for_pap(&first) {
        use std::os::fd::AsRawFd;
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) else {
            return write_frame(w, &error(NOT_RUNNING));
        };
        let socket = pap::socket_in(std::path::Path::new(&runtime));
        return pap::serve(
            r.as_raw_fd(),
            w.as_raw_fd(),
            &socket,
            &pikko_agent::computer::pap::browser_addon_on,
        );
    }
    write_frame(w, &handle(&first, agent))?;
    run(r, w, agent)
}

/// Serves the browser until it closes the pipe. An oversized or broken frame
/// ends the session (the stream can no longer be trusted to be in step).
pub fn run(r: &mut impl Read, w: &mut impl Write, agent: &dyn Agent) -> io::Result<()> {
    loop {
        match read_frame(r, MAX_FRAME) {
            Ok(raw) => write_frame(w, &handle(&raw, agent))?,
            Err(HostError::Eof) => return Ok(()),
            Err(HostError::TooBig) => {
                write_frame(w, &error(UNSUPPORTED))?;
                return Ok(());
            }
            Err(HostError::Io(e)) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Seen(RefCell<Vec<String>>);

    impl Agent for Seen {
        fn send(&self, req: &Request) -> Option<Response> {
            let mut line = serde_json::to_string(req).unwrap();
            line.push('\n');
            assert!(
                line.len() <= MAX_AGENTD_REQUEST_BYTES,
                "{} bytes is more than agentd reads",
                line.len()
            );
            if let Request::SummarisePage { text, .. } = req {
                self.0.borrow_mut().push(text.clone());
            }
            Some(Response::Done {
                message: "ok".into(),
                place: Some(Where::Device),
                change_id: None,
                result: None,
            })
        }
    }

    fn summarise(title: &str, text: &str) -> (Value, Vec<String>) {
        let agent = Seen(RefCell::new(Vec::new()));
        let raw =
            serde_json::to_vec(&json!({"type":"summarise","title":title,"text":text})).unwrap();
        let reply = handle(&raw, &agent);
        (reply, agent.0.into_inner())
    }

    #[test]
    fn a_long_page_is_cut_to_fit_agentds_line() {
        for (name, text) in [
            ("plain", "a".repeat(100 * 1024)),
            ("quotes", "\"".repeat(100 * 1024)),
            ("newlines", "x\n".repeat(60 * 1024)),
            ("tamil", "தமிழ்".repeat(10_000)),
            ("emoji", "😀".repeat(40_000)),
            ("controls", "\u{1}".repeat(100 * 1024)),
        ] {
            let (reply, seen) = summarise("A long article", &text);
            assert_eq!(reply["type"], "summary", "{name}: {reply}");
            assert_eq!(seen.len(), 1, "{name}");
            assert!(!seen[0].is_empty(), "{name}");
            assert!(text.starts_with(&seen[0]), "{name}: a cut keeps the start");
        }
    }

    #[test]
    fn a_short_page_goes_whole() {
        let (_, seen) = summarise("t", "A short page.");
        assert_eq!(seen, vec!["A short page.".to_string()]);
        let page = "b".repeat(20 * 1024);
        let (_, seen) = summarise("t", &page);
        assert_eq!(seen[0], page);
    }

    #[test]
    fn most_of_a_plain_page_survives() {
        let (_, seen) = summarise("t", &"a".repeat(100 * 1024));
        assert!(seen[0].len() > 60 * 1024, "{}", seen[0].len());
    }
}
