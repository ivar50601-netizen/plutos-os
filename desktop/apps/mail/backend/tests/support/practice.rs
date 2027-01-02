//! A practice mail server for Mail's tests: a little IMAP4rev1 and SMTP
//! server on 127.0.0.1, without TLS, holding made-up mail in memory. It
//! speaks only what Mail asks (LOGIN, LIST, SELECT, EXAMINE, FETCH, UID
//! FETCH, APPEND, LOGOUT; EHLO, AUTH PLAIN, MAIL, RCPT, DATA, QUIT) and keeps
//! what it was sent, for the tests to look at. Ours, under the repository's
//! licence; it never leaves the tests.
//!
//! The cargo tests include it with `mod support;`; the rig's test builds
//! it as the `mail-practice-server` example.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

/// One mail in a folder.
#[derive(Debug, Clone)]
pub struct Stored {
    pub uid: u32,
    pub flags: Vec<String>,
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Folder {
    pub name: String,
    /// Special-use and other attributes, as LIST shows them.
    pub attrs: String,
    pub mails: Vec<Stored>,
    pub next_uid: u32,
}

/// A mail the SMTP side took.
#[derive(Debug, Clone)]
pub struct Taken {
    pub from: String,
    pub to: Vec<String>,
    pub data: Vec<u8>,
}

#[derive(Debug)]
pub struct State {
    pub user: String,
    pub pass: String,
    pub folders: Vec<Folder>,
    pub taken: Vec<Taken>,
    /// IMAP sign-ins that worked, and those refused.
    pub logins: u32,
    pub refused: u32,
    /// Every IMAP command line, with LOGIN's password blanked.
    pub commands: Vec<String>,
}

pub struct Practice {
    pub imap_port: u16,
    pub smtp_port: u16,
    pub state: Arc<Mutex<State>>,
}

pub const PLAIN_MAIL: &str = "From: Rosa Marin <rosa@example.org>\r\nTo: Asha Rao <asha@example.org>\r\nSubject: Saturday at the bakery\r\nDate: Thu, 24 Dec 2026 18:05:00 +0000\r\nMessage-ID: <saturday@example.org>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHi Asha,\r\n\r\nSaturday works for me. Shall we meet at ten?\r\n\r\nRosa\r\n";

pub const HTML_MAIL: &str = "From: Northwind Bank <news@northwind.example.com>\r\nTo: asha@example.org\r\nSubject: Your December statement\r\nDate: Thu, 24 Dec 2026 16:40:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><head><style>p{color:red}</style><script>document.title='ran'</script></head><body><p style=\"font-size:30px\" onclick=\"alert(1)\">Your statement is ready</p><img src=\"https://track.example.net/open.gif?u=asha\" width=\"1\" height=\"1\"><img src=\"http://track.example.net/logo.png\" alt=\"Northwind\"><p><a href=\"https://northwind-statements.example.net/s?id=4410\">See your statement</a> or <a href=\"javascript:alert(2)\">this</a>.</p><form action=\"https://phish.example.net/\"><input name=\"pin\"></form></body></html>\r\n";

pub const ATTACHED_MAIL: &str = "From: Library <desk@library.example.org>\r\nTo: asha@example.org\r\nSubject: Two books are due on Monday\r\nDate: Thu, 24 Dec 2026 11:12:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nTwo books are due on Monday.\r\n--b1\r\nContent-Type: application/pdf; name=\"due.pdf\"\r\nContent-Disposition: attachment; filename=\"due.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQK\r\n--b1--\r\n";

impl State {
    fn new(user: &str, pass: &str) -> State {
        let folder = |name: &str, attrs: &str, mails: &[(&str, bool)]| Folder {
            name: name.into(),
            attrs: attrs.into(),
            mails: mails
                .iter()
                .enumerate()
                .map(|(i, (raw, seen))| Stored {
                    uid: 100 + i as u32,
                    flags: if *seen { vec!["\\Seen".into()] } else { vec![] },
                    raw: raw.as_bytes().to_vec(),
                })
                .collect(),
            next_uid: 100 + mails.len() as u32,
        };
        State {
            user: user.into(),
            pass: pass.into(),
            folders: vec![
                folder(
                    "INBOX",
                    "\\HasNoChildren",
                    &[
                        (ATTACHED_MAIL, true),
                        (HTML_MAIL, false),
                        (PLAIN_MAIL, false),
                    ],
                ),
                folder("Sent", "\\HasNoChildren \\Sent", &[]),
                folder("Drafts", "\\HasNoChildren \\Drafts", &[]),
                folder("Trash", "\\HasNoChildren \\Trash", &[]),
                folder("Caf&AOk-", "\\HasNoChildren", &[]),
                folder("[Gmail]", "\\Noselect \\HasChildren", &[]),
            ],
            taken: Vec::new(),
            logins: 0,
            refused: 0,
            commands: Vec::new(),
        }
    }

    pub fn folder(&self, name: &str) -> &Folder {
        self.folders.iter().find(|f| f.name == name).unwrap()
    }
}

impl Practice {
    /// Starts both servers on free ports of 127.0.0.1.
    pub fn start(user: &str, pass: &str) -> Practice {
        let state = Arc::new(Mutex::new(State::new(user, pass)));
        let imap = TcpListener::bind("127.0.0.1:0").unwrap();
        let smtp = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = Practice {
            imap_port: imap.local_addr().unwrap().port(),
            smtp_port: smtp.local_addr().unwrap().port(),
            state: Arc::clone(&state),
        };
        let s = Arc::clone(&state);
        thread::spawn(move || {
            for c in imap.incoming().flatten() {
                let s = Arc::clone(&s);
                thread::spawn(move || {
                    let _ = imap_session(c, &s);
                });
            }
        });
        thread::spawn(move || {
            for c in smtp.incoming().flatten() {
                let s = Arc::clone(&state);
                thread::spawn(move || {
                    let _ = smtp_session(c, &s);
                });
            }
        });
        p
    }
}

/// The words of a command line: atoms, and quoted strings unquoted.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut w = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            w.push(n)
                        }
                    }
                    '"' => break,
                    c => w.push(c),
                }
            }
            out.push(w);
        } else if c == '(' {
            // A parenthesised list, kept whole.
            let mut w = String::new();
            let mut depth = 0;
            for c in chars.by_ref() {
                w.push(c);
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            out.push(w);
        } else {
            let mut w = String::new();
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                w.push(c);
                chars.next();
            }
            out.push(w);
        }
    }
    out
}

/// The numbers a set names (`3`, `2:5`, `4:*`, `1,3`), given the largest.
fn set(spec: &str, max: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let n = |s: &str| {
            if s == "*" {
                max
            } else {
                s.parse().unwrap_or(0)
            }
        };
        match part.split_once(':') {
            Some((a, b)) => {
                let (a, b) = (n(a), n(b));
                out.extend(a.min(b)..=a.max(b));
            }
            None => out.push(n(part)),
        }
    }
    out
}

fn imap_session(c: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut r = BufReader::new(c.try_clone()?);
    let mut w = c;
    w.write_all(b"* OK [CAPABILITY IMAP4rev1 SPECIAL-USE] Practice server ready\r\n")?;
    let mut selected: Option<(String, bool)> = None;
    let mut signed_in = false;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']).to_owned();
        let parts = words(&line);
        let (Some(tag), Some(cmd)) = (parts.first(), parts.get(1)) else {
            w.write_all(b"* BAD what?\r\n")?;
            continue;
        };
        let cmd = cmd.to_ascii_uppercase();
        let args = &parts[2..];
        {
            let mut s = state.lock().unwrap();
            let logged = if cmd == "LOGIN" {
                format!(
                    "{tag} LOGIN {} ***",
                    args.first().cloned().unwrap_or_default()
                )
            } else {
                line.clone()
            };
            s.commands.push(logged);
        }
        let mut out: Vec<u8> = Vec::new();
        match cmd.as_str() {
            "CAPABILITY" => {
                out.extend(b"* CAPABILITY IMAP4rev1 SPECIAL-USE\r\n");
                out.extend(format!("{tag} OK done\r\n").bytes());
            }
            "NOOP" => out.extend(format!("{tag} OK done\r\n").bytes()),
            "LOGOUT" => {
                w.write_all(format!("* BYE see you\r\n{tag} OK done\r\n").as_bytes())?;
                return Ok(());
            }
            "LOGIN" => {
                let mut s = state.lock().unwrap();
                if args.len() == 2 && args[0] == s.user && args[1] == s.pass {
                    s.logins += 1;
                    signed_in = true;
                    out.extend(format!("{tag} OK LOGIN completed\r\n").bytes());
                } else {
                    s.refused += 1;
                    out.extend(
                        format!("{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n").bytes(),
                    );
                }
            }
            _ if !signed_in => out.extend(format!("{tag} BAD sign in first\r\n").bytes()),
            "LIST" => {
                let s = state.lock().unwrap();
                for f in &s.folders {
                    out.extend(format!("* LIST ({}) \"/\" \"{}\"\r\n", f.attrs, f.name).bytes());
                }
                out.extend(format!("{tag} OK LIST completed\r\n").bytes());
            }
            "SELECT" | "EXAMINE" => {
                let s = state.lock().unwrap();
                let name = args.first().cloned().unwrap_or_default();
                match s
                    .folders
                    .iter()
                    .find(|f| f.name == name && !f.attrs.contains("Noselect"))
                {
                    Some(f) => {
                        selected = Some((name, cmd == "SELECT"));
                        out.extend(
                            format!(
                                "* FLAGS (\\Seen \\Answered \\Flagged \\Deleted \\Draft)\r\n* {} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT {}] ok\r\n{tag} OK [{}] {cmd} completed\r\n",
                                f.mails.len(),
                                f.next_uid,
                                if cmd == "SELECT" { "READ-WRITE" } else { "READ-ONLY" }
                            )
                            .bytes(),
                        );
                    }
                    None => out.extend(format!("{tag} NO no such folder\r\n").bytes()),
                }
            }
            "FETCH" | "UID" => {
                let by_uid = cmd == "UID";
                let args: Vec<String> = if by_uid {
                    args[1..].to_vec()
                } else {
                    args.to_vec()
                };
                let Some((folder, writable)) = selected.clone() else {
                    out.extend(format!("{tag} BAD select first\r\n").bytes());
                    w.write_all(&out)?;
                    continue;
                };
                let items = args
                    .get(1)
                    .cloned()
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                let mut s = state.lock().unwrap();
                let f = s.folders.iter_mut().find(|f| f.name == folder).unwrap();
                let max = if by_uid {
                    f.mails.iter().map(|m| m.uid).max().unwrap_or(0)
                } else {
                    f.mails.len() as u32
                };
                for n in set(args.first().map(String::as_str).unwrap_or(""), max) {
                    let found = if by_uid {
                        f.mails.iter().position(|m| m.uid == n)
                    } else {
                        (n as usize).checked_sub(1).filter(|i| *i < f.mails.len())
                    };
                    let Some(i) = found else { continue };
                    let m = &mut f.mails[i];
                    if items.contains("BODY[]")
                        && writable
                        && !m.flags.iter().any(|x| x == "\\Seen")
                    {
                        m.flags.push("\\Seen".into());
                    }
                    let mut attrs: Vec<u8> = format!("UID {}", m.uid).into_bytes();
                    if items.contains("FLAGS") {
                        attrs.extend(format!(" FLAGS ({})", m.flags.join(" ")).bytes());
                    }
                    if items.contains("RFC822.SIZE") {
                        attrs.extend(format!(" RFC822.SIZE {}", m.raw.len()).bytes());
                    }
                    if items.contains("BODY.PEEK[HEADER]") {
                        let end = m
                            .raw
                            .windows(4)
                            .position(|w| w == b"\r\n\r\n")
                            .map_or(m.raw.len(), |p| p + 4);
                        attrs.extend(format!(" BODY[HEADER] {{{end}}}\r\n").bytes());
                        attrs.extend(&m.raw[..end]);
                    }
                    if items.contains("BODY[]") || items.contains("BODY.PEEK[]") {
                        attrs.extend(format!(" BODY[] {{{}}}\r\n", m.raw.len()).bytes());
                        attrs.extend(&m.raw);
                    }
                    out.extend(format!("* {} FETCH (", i + 1).bytes());
                    out.extend(attrs);
                    out.extend(b")\r\n");
                }
                out.extend(format!("{tag} OK FETCH completed\r\n").bytes());
            }
            "APPEND" => {
                // APPEND "folder" (\Seen) {n}
                let name = args.first().cloned().unwrap_or_default();
                let flags = args
                    .iter()
                    .find(|a| a.starts_with('('))
                    .map(|f| {
                        f.trim_matches(['(', ')'])
                            .split(' ')
                            .filter(|x| !x.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let len: usize = args
                    .last()
                    .and_then(|l| l.strip_prefix('{')?.strip_suffix('}')?.parse().ok())
                    .unwrap_or(0);
                w.write_all(b"+ Ready for literal data\r\n")?;
                let mut raw = vec![0; len];
                r.read_exact(&mut raw)?;
                let mut end = String::new();
                r.read_line(&mut end)?;
                let mut s = state.lock().unwrap();
                match s.folders.iter_mut().find(|f| f.name == name) {
                    Some(f) => {
                        let uid = f.next_uid;
                        f.next_uid += 1;
                        f.mails.push(Stored { uid, flags, raw });
                        out.extend(format!("{tag} OK APPEND completed\r\n").bytes());
                    }
                    None => out.extend(format!("{tag} NO [TRYCREATE] no such folder\r\n").bytes()),
                }
            }
            _ => out.extend(format!("{tag} BAD unknown command\r\n").bytes()),
        }
        w.write_all(&out)?;
    }
}

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let (mut bits, mut n, mut out) = (0u32, 0u32, Vec::new());
    for c in s.bytes().filter_map(val) {
        bits = (bits << 6) | c;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    out
}

fn smtp_session(c: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut r = BufReader::new(c.try_clone()?);
    let mut w = c;
    w.write_all(b"220 practice.test ESMTP\r\n")?;
    let (mut authed, mut from, mut to) = (false, String::new(), Vec::new());
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']).to_owned();
        let upper = line.to_ascii_uppercase();
        let addr = |l: &str| {
            l.split_once('<')
                .and_then(|(_, a)| a.split_once('>'))
                .map(|(a, _)| a.to_owned())
                .unwrap_or_default()
        };
        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            w.write_all(b"250-practice.test\r\n250-AUTH PLAIN\r\n250 8BITMIME\r\n")?;
        } else if upper.starts_with("AUTH PLAIN") {
            let given = line[10..].trim().to_owned();
            let given = if given.is_empty() {
                w.write_all(b"334 \r\n")?;
                let mut l = String::new();
                r.read_line(&mut l)?;
                l.trim().to_owned()
            } else {
                given
            };
            let decoded = b64_decode(&given);
            let parts: Vec<&[u8]> = decoded.split(|b| *b == 0).collect();
            let s = state.lock().unwrap();
            if parts.len() == 3 && parts[1] == s.user.as_bytes() && parts[2] == s.pass.as_bytes() {
                authed = true;
                w.write_all(b"235 2.7.0 Authentication successful\r\n")?;
            } else {
                w.write_all(b"535 5.7.8 Authentication credentials invalid\r\n")?;
            }
        } else if upper.starts_with("MAIL FROM:") {
            if !authed {
                w.write_all(b"530 5.7.0 Authentication required\r\n")?;
                continue;
            }
            from = addr(&line);
            to.clear();
            w.write_all(b"250 2.1.0 Ok\r\n")?;
        } else if upper.starts_with("RCPT TO:") {
            to.push(addr(&line));
            w.write_all(b"250 2.1.5 Ok\r\n")?;
        } else if upper == "DATA" {
            w.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")?;
            let mut data = Vec::new();
            loop {
                let mut l = Vec::new();
                if r.read_until(b'\n', &mut l)? == 0 {
                    return Ok(());
                }
                if l == b".\r\n" {
                    break;
                }
                let l = if l.starts_with(b"..") {
                    l[1..].to_vec()
                } else {
                    l
                };
                data.extend(l);
            }
            state.lock().unwrap().taken.push(Taken {
                from: from.clone(),
                to: to.clone(),
                data,
            });
            w.write_all(b"250 2.0.0 Ok: queued\r\n")?;
        } else if upper == "RSET" || upper == "NOOP" {
            w.write_all(b"250 2.0.0 Ok\r\n")?;
        } else if upper == "QUIT" {
            w.write_all(b"221 2.0.0 Bye\r\n")?;
            return Ok(());
        } else {
            w.write_all(b"502 5.5.2 Not implemented\r\n")?;
        }
    }
}
