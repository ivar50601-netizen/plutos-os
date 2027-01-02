//! The web route (Task 44g): a web page in Firefox, read through the real
//! add-on and its native host, with the checker in the helper's place.
//!
//! On Plutos, `pikko-input-helper` opens `$XDG_RUNTIME_DIR/pikko/pap/
//! browser.sock` while it reads, and the add-on's host connects to it
//! (Task 44c). In a test build the checker opens that socket itself, starts
//! the browser on the page, and reads the page's frames as the helper does:
//! it names the page's site in `Observe`, takes the document the browser
//! announces, and turns each page frame into the PAP frame the helper would
//! make of it, so the same [`Stream`] judges them. The checker is no gate:
//! it keeps what the page sent (a secure value included) so the stream can
//! judge it, and it builds each invoke's `expect` from the node it read, as
//! the helper does from the node agentd judged.
//!
//! Each document gets its own part of the id space ([`DocSpace`]): a page
//! read again is a new document with ids of its own, as it is a new source
//! in the helper.
//!
//! [`report`] is what `--report` prints: what Plutos sees on the page, the
//! controls with no name a person can see, and what was left out.

use std::collections::BTreeMap;

use pap_page::browser::{InvokeExpect, expect_from_node};
use pap_page::{PapPageFrame, PapPageInvoke, PapParam, Space, action_pb, node_pb};
use pap_schema::{Body, StringTable, encode_frame, pb};
use pap_tree::{MARK_CLOSE, MARK_OPEN, Mirror, Node, NodeValue, Role, has_words, role_name};
use serde_json::{Value, json};

/// Each document's ids start here: document `n` (from 0) has the ids from
/// `n << DOC_SHIFT` on, so a page read again never shares an id with the
/// one before.
pub const DOC_SHIFT: u32 = 48;

/// The names Plutos gives what it can't read on a page
/// (`desktop/ui/packages/app/src/pap/outside.ts`, `BOX`).
pub const BOX_FRAME: &str = "Part of this page belongs to ";
pub const BOX_UNREADABLE: &str = "A part of this page that can't be read";
pub const BOX_LEFT_OUT: &str = "Something here was left out by the page";

/// One document's ids in the checker's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocSpace {
    pub base: u64,
}

impl Space for DocSpace {
    fn node(&self, local: u64) -> Result<u64, String> {
        if !(1..=pap_page::MAX_PAGE_ID).contains(&local) {
            return Err(format!("node id {local}"));
        }
        Ok(self.base | local)
    }

    fn action(&self, index: u32) -> Result<u32, String> {
        if index == 0 || index > pap_page::MAX_PAGE_VERB {
            return Err(format!("action index {index}"));
        }
        Ok(index)
    }
}

impl DocSpace {
    /// The page's own id of `id`, if `id` is this document's.
    pub fn local(&self, id: u64) -> Option<u64> {
        (id >> DOC_SHIFT == self.base >> DOC_SHIFT).then_some(id & pap_page::MAX_PAGE_ID)
    }
}

/// One document's page frames as PAP frames: its ids in its own part of
/// the id space, its seqs after every seq of the documents before it, its
/// strings interned. A snapshot's first part starts a new string table, as
/// on any PAP stream.
#[derive(Debug)]
pub struct PageFrames {
    pub space: DocSpace,
    /// Added to the page's own seqs.
    pub seqs: u64,
    strings: StringTable,
    /// A snapshot's parts are coming: the table they build.
    snapshot: Option<StringTable>,
    /// The page's newest seq taken.
    pub last: u64,
}

impl PageFrames {
    pub fn new(space: DocSpace, seqs: u64) -> PageFrames {
        PageFrames {
            space,
            seqs,
            strings: StringTable::default(),
            snapshot: None,
            last: 0,
        }
    }

    /// Whether `f` would start a snapshot (its first part).
    pub fn starts_snapshot(&self, f: &PapPageFrame) -> bool {
        matches!(f, PapPageFrame::Snapshot(_)) && self.snapshot.is_none()
    }

    /// The PAP frame `f` is, as bytes. Everything the page sent is kept.
    pub fn encode(&mut self, f: &PapPageFrame) -> Result<Vec<u8>, String> {
        let seq = f.seq() + self.seqs;
        let prev = seq.saturating_sub(1);
        let space = self.space;
        let focus = |f: Option<u64>| -> Result<Option<u64>, String> {
            f.map(|f| space.focus(f)).transpose()
        };
        let (base, body) = match f {
            PapPageFrame::Snapshot(s) => {
                let first = self.snapshot.is_none();
                let strings = self.snapshot.get_or_insert_with(StringTable::default);
                let mut nodes = Vec::with_capacity(s.nodes.len());
                for n in &s.nodes {
                    nodes.push(node_pb(n, &space, strings)?);
                }
                let actions = s
                    .actions
                    .iter()
                    .flatten()
                    .map(|a| action_pb(a, &space, strings))
                    .collect::<Result<Vec<_>, _>>()?;
                let body = pb::Snapshot {
                    root: space.node(s.root)?,
                    nodes,
                    focus: focus(s.focus)?,
                    new_strings: strings.take_new(),
                    actions,
                    more: s.more,
                    documents: Vec::new(),
                };
                if !s.more {
                    self.strings = self.snapshot.take().unwrap_or_default();
                }
                (if first { 0 } else { prev }, Body::Snapshot(body))
            }
            PapPageFrame::Diff(d) => {
                let mut upserts = Vec::with_capacity(d.upserts.len());
                for n in &d.upserts {
                    upserts.push(node_pb(n, &space, &mut self.strings)?);
                }
                let removed = d
                    .removed
                    .iter()
                    .map(|&id| space.node(id))
                    .collect::<Result<Vec<_>, _>>()?;
                let actions = d
                    .actions
                    .iter()
                    .flatten()
                    .map(|a| action_pb(a, &space, &mut self.strings))
                    .collect::<Result<Vec<_>, _>>()?;
                let body = pb::Diff {
                    upserts,
                    removed,
                    focus: focus(d.focus)?,
                    new_strings: self.strings.take_new(),
                    actions,
                    more: d.more,
                };
                (prev, Body::Diff(body))
            }
            PapPageFrame::TextDelta(t) => (
                prev,
                Body::TextDelta(pb::TextDelta {
                    node: space.node(t.node)?,
                    start: t.start,
                    delete_len: t.delete_len,
                    insert: t.insert.clone(),
                }),
            ),
            PapPageFrame::Settle(s) => (
                prev,
                Body::Settle(pb::Settle {
                    busy: s.busy,
                    test_sent_unix_us: None,
                }),
            ),
            PapPageFrame::Activated(a) => (
                prev,
                Body::Activated(pb::Activated {
                    node: space.node(a.node)?,
                    by_user: a.by_user,
                }),
            ),
        };
        self.last = f.seq();
        Ok(encode_frame(seq, base, &body))
    }
}

/// An invoke for a page: the page's own node id, the params as the page
/// contract writes them.
pub fn page_invoke(inv: &pb::Invoke, node: Option<u64>) -> PapPageInvoke {
    let mut params = BTreeMap::new();
    for p in &inv.params {
        let v = match &p.value {
            Some(pb::param_value::Value::Text(t)) => PapParam::Text(t.clone()),
            Some(pb::param_value::Value::Number(x)) => PapParam::Number(*x),
            Some(pb::param_value::Value::Flag(b)) => PapParam::Flag(*b),
            _ => continue,
        };
        params.insert(p.name.clone(), v);
    }
    PapPageInvoke {
        request_id: inv.request_id,
        node,
        action: inv.action,
        params,
        change_id: None,
        deadline_unix_ms: inv.deadline_unix_ms,
    }
}

/// What the helper sends with an invoke on node `n`: what it read of it
/// (an action with no node checks nothing, and is refused on a page).
pub fn expect_for(n: Option<&Node>) -> InvokeExpect {
    match n {
        Some(n) => expect_from_node(&n.name, &n.description),
        None => InvokeExpect {
            name: String::new(),
            shown: String::new(),
            address: String::new(),
            method: String::new(),
            target: String::new(),
        },
    }
}

/// Plutos's marks in a description, and the page's own words after them.
pub fn marks(description: &str) -> (Vec<String>, String) {
    let mut out = Vec::new();
    let mut rest = String::new();
    let mut tail = description;
    while let Some(at) = tail.find(MARK_OPEN) {
        rest.push_str(&tail[..at]);
        let inside = &tail[at + MARK_OPEN.len_utf8()..];
        match inside.find(MARK_CLOSE) {
            Some(end) => {
                out.push(inside[..end].to_string());
                tail = &inside[end + MARK_CLOSE.len_utf8()..];
            }
            None => {
                tail = inside;
                break;
            }
        }
    }
    rest.push_str(tail);
    (out, rest.trim().to_string())
}

/// The standard verbs by index.
pub fn verb_name(index: u32) -> String {
    match index {
        1 => "press".into(),
        2 => "focus".into(),
        3 => "set_value".into(),
        4 => "select".into(),
        5 => "expand".into(),
        6 => "collapse".into(),
        7 => "scroll_into_view".into(),
        8 => "scroll_by".into(),
        9 => "context_menu".into(),
        i => format!("action {i}"),
    }
}

/// Whether `n` is a control: something a person can do anything to but
/// scroll.
pub fn is_control(n: &Node) -> bool {
    n.actions.iter().any(|&a| a != 7 && a != 8)
}

/// Why control `n` has no name a person can see, if it hasn't.
pub fn unnamed(n: &Node) -> Option<&'static str> {
    if !is_control(n) {
        return None;
    }
    let (marks, _) = marks(&n.description);
    if n.name.trim().is_empty() {
        Some("it has no name at all")
    } else if marks.iter().any(|m| m == "not shown on screen") {
        Some("its name is only for screen readers: nobody sees it on screen")
    } else if !has_words(&n.name) {
        Some("its name has no words")
    } else {
        None
    }
}

/// Whether `n` is a part Plutos can't read: a frame, a closed shadow root,
/// or a part the page left out.
pub fn left_out(n: &Node) -> bool {
    n.name.starts_with(BOX_FRAME) || n.name == BOX_UNREADABLE || n.name == BOX_LEFT_OUT
}

/// The nodes under the root, depth first, with their depth.
pub fn in_order(m: &Mirror) -> Vec<(usize, &Node)> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, u64)> = vec![(0, m.root_id())];
    let mut seen = std::collections::HashSet::new();
    while let Some((depth, id)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        out.push((depth, n));
        for &c in n.children.iter().rev() {
            stack.push((depth + 1, c));
        }
    }
    out
}

fn value_text(n: &Node) -> Value {
    if n.is_secure() {
        return json!("(secure: never read)");
    }
    match &n.value {
        Some(NodeValue::Text(t)) => json!(t),
        Some(NodeValue::Number(x)) => json!(x),
        None => Value::Null,
    }
}

/// `--report`: what Plutos sees on the page at `url`, as JSON.
pub fn report_json(m: &Mirror, url: &str, site: &str) -> Value {
    let nodes: Vec<Value> = in_order(m)
        .into_iter()
        .map(|(depth, n)| {
            let (marks, words) = marks(&n.description);
            json!({
                "id": n.id,
                "depth": depth,
                "role": role_name(n.role, n.role_raw.as_deref()),
                "role_raw": n.role_raw,
                "name": n.name,
                "key": n.key,
                "value": value_text(n),
                "secure": n.is_secure(),
                "actions": n.actions.iter().map(|&a| verb_name(a)).collect::<Vec<_>>(),
                "marks": marks,
                "description": words,
            })
        })
        .collect();
    let unnamed: Vec<Value> = in_order(m)
        .into_iter()
        .filter_map(|(_, n)| {
            unnamed(n).map(|why| {
                json!({ "id": n.id, "role": role_name(n.role, n.role_raw.as_deref()), "name": n.name, "key": n.key, "why": why })
            })
        })
        .collect();
    let left: Vec<Value> = in_order(m)
        .into_iter()
        .filter(|(_, n)| left_out(n))
        .map(|(_, n)| json!({ "id": n.id, "name": n.name, "key": n.key }))
        .collect();
    json!({
        "url": url,
        "site": site,
        "nodes": nodes,
        "unnamed_controls": unnamed,
        "left_out": left,
    })
}

/// `--report`: what Plutos sees on the page at `url`, as lines for a
/// person.
pub fn report_text(m: &Mirror, url: &str, site: &str) -> String {
    let mut out = format!("What Plutos sees on {url} (site {site}):\n");
    let order = in_order(m);
    for (depth, n) in &order {
        let mut line = format!(
            "{}{}",
            "  ".repeat(depth + 1),
            role_name(n.role, n.role_raw.as_deref())
        );
        if n.role == Role::Unknown
            && let Some(raw) = &n.role_raw
        {
            line.push_str(&format!(" ({raw})"));
        }
        if !n.name.is_empty() {
            line.push_str(&format!(" \"{}\"", n.name));
        }
        if let Some(k) = &n.key {
            line.push_str(&format!(" [{k}]"));
        }
        match value_text(n) {
            Value::Null => {}
            Value::String(s) if n.is_secure() => line.push_str(&format!(" {s}")),
            Value::String(s) => {
                let short: String = s.chars().take(60).collect();
                let more = if s.chars().count() > 60 { "…" } else { "" };
                line.push_str(&format!(" value \"{short}{more}\""));
            }
            v => line.push_str(&format!(" value {v}")),
        }
        if !n.actions.is_empty() {
            let verbs: Vec<String> = n.actions.iter().map(|&a| verb_name(a)).collect();
            line.push_str(&format!(" can: {}", verbs.join(", ")));
        }
        let (marks, _) = marks(&n.description);
        for mark in marks {
            line.push_str(&format!(" {MARK_OPEN}{mark}{MARK_CLOSE}"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    let unnamed: Vec<_> = order
        .iter()
        .filter_map(|(_, n)| unnamed(n).map(|why| (n, why)))
        .collect();
    out.push_str(&format!(
        "Controls with no name a person can see: {}\n",
        unnamed.len()
    ));
    for (n, why) in &unnamed {
        let key = n
            .key
            .as_deref()
            .map(|k| format!(" [{k}]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {} \"{}\"{key}: {why}\n",
            role_name(n.role, n.role_raw.as_deref()),
            n.name
        ));
    }
    let left: Vec<_> = order.iter().filter(|(_, n)| left_out(n)).collect();
    out.push_str(&format!("Left out: {}\n", left.len()));
    for (_, n) in left {
        let key = n
            .key
            .as_deref()
            .map(|k| format!(" [{k}]"))
            .unwrap_or_default();
        out.push_str(&format!("  \"{}\"{key}\n", n.name));
    }
    let controls = order.iter().filter(|(_, n)| is_control(n)).count();
    out.push_str(&format!(
        "{} nodes, {controls} controls, {} with no name a person can see.\n",
        order.len(),
        unnamed.len()
    ));
    out
}

/// The driver: the checker in the helper's place on the browser's socket.
#[cfg(all(target_os = "linux", feature = "test-hooks"))]
pub mod driver {
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::Child;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use pap_page::browser::{
        BROWSER_SOCKET, FromBrowser, InvokeExpect, MAX_FROM_BROWSER_BYTES, ToBrowser,
        decode_from_browser, wire,
    };
    use pap_page::{PapPageFrame, status};
    use pap_schema::pb;

    use super::{DOC_SHIFT, DocSpace, PageFrames, expect_for, page_invoke};
    use crate::scenarios::{APPLY, Driver, Route, SECRET, SECURE, Verdict};
    use crate::stream::Stream;

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    /// What the browser said of the document it reads.
    #[derive(Debug, Clone)]
    pub struct DocSeen {
        pub url: String,
        pub front: bool,
        pub zoom: f64,
        pub scale: f64,
    }

    /// The document being read now.
    struct Live {
        doc: u64,
        frames: PageFrames,
        /// When a snapshot was last asked for (at most one a second).
        asked: Option<Instant>,
    }

    pub struct Web {
        path: PathBuf,
        listener: UnixListener,
        conn: Option<UnixStream>,
        buf: Vec<u8>,
        /// The page's address, and its site as Plutos writes it.
        pub url: String,
        pub site: String,
        /// The sites `Observe` names now (None: not observing).
        observing: Option<Vec<String>>,
        live: Option<Live>,
        /// Every document the browser announced, in order.
        pub docs: Vec<DocSeen>,
        /// Documents read so far (each gets its own ids).
        count: u64,
        /// The next document's seqs start after this.
        seqs: u64,
        stream: Stream,
        lose: bool,
        /// Every message from the browser, as it came.
        pub raw: Vec<u8>,
        /// Messages the browser sent that weren't in shape.
        pub bad: Vec<String>,
        announced: Option<Verdict>,
        browser: Option<Child>,
    }

    impl Web {
        /// Opens the socket in `$XDG_RUNTIME_DIR` as the helper does (its
        /// folder 0700, the socket 0600).
        pub fn open(url: &str, site: &str) -> Result<Web, String> {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|d| !d.is_empty())
                .ok_or(
                    "XDG_RUNTIME_DIR is not set: the browser's host looks for the socket there",
                )?;
            let path = Path::new(&runtime).join(BROWSER_SOCKET);
            let dir = path.parent().ok_or("no folder for the socket")?;
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            for d in [dir, dir.parent().unwrap_or(dir)] {
                std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| format!("{}: {e}", d.display()))?;
            }
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            let listener =
                UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            listener
                .set_nonblocking(true)
                .map_err(|e| format!("the socket: {e}"))?;
            Ok(Web {
                path,
                listener,
                conn: None,
                buf: Vec::new(),
                url: url.to_string(),
                site: site.to_string(),
                observing: None,
                live: None,
                docs: Vec::new(),
                count: 0,
                seqs: 0,
                stream: Stream::new(),
                lose: false,
                raw: Vec::new(),
                bad: Vec::new(),
                announced: None,
                browser: None,
            })
        }

        /// The browser the checker started, to stop at the end.
        pub fn set_browser(&mut self, child: Child) {
            self.browser = Some(child);
        }

        pub fn take_browser(&mut self) -> Option<Child> {
            self.browser.take()
        }

        /// Waits up to `secs` for the browser's host to connect.
        pub fn connect(&mut self, secs: u64) -> Result<(), String> {
            let until = Instant::now() + Duration::from_secs(secs);
            while self.conn.is_none() {
                self.accept();
                if self.conn.is_some() {
                    break;
                }
                if Instant::now() >= until {
                    return Err(format!(
                        "the browser's host never connected within {secs} s (is the add-on in this \
                         browser, and its host installed?)"
                    ));
                }
                if let Some(child) = self.browser.as_mut()
                    && let Ok(Some(status)) = child.try_wait()
                {
                    return Err(format!(
                        "the browser ended ({status}) before its host connected"
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(())
        }

        fn accept(&mut self) {
            match self.listener.accept() {
                Ok((s, _)) => {
                    let _ = s.set_nonblocking(true);
                    // A new host: what the old one left is gone with it.
                    self.conn = Some(s);
                    self.buf.clear();
                    if let Some(sites) = self.observing.clone() {
                        self.send(&ToBrowser::Observe { sites });
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => {}
            }
        }

        fn send(&mut self, msg: &ToBrowser) {
            let Some(conn) = self.conn.as_mut() else {
                return;
            };
            if let Ok(bytes) = wire(msg) {
                let _ = conn.set_nonblocking(false);
                if conn.write_all(&bytes).is_err() {
                    self.conn = None;
                    return;
                }
                let _ = conn.set_nonblocking(true);
            }
        }

        /// Names `sites` in `Observe` (empty: stop reading).
        pub fn observe_sites(&mut self, sites: Vec<String>) {
            self.observing = Some(sites.clone());
            self.send(&ToBrowser::Observe { sites });
        }

        /// Reads what came, for at most `ms`.
        fn read(&mut self, ms: u64) {
            if self.conn.is_none() {
                self.accept();
            }
            let Some(conn) = self.conn.as_ref() else {
                std::thread::sleep(Duration::from_millis(ms.min(20)));
                return;
            };
            let mut fds = [libc::pollfd {
                fd: conn.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            // SAFETY: one valid pollfd, for at most `ms` ms.
            let n = unsafe { libc::poll(fds.as_mut_ptr(), 1, ms as libc::c_int) };
            if n <= 0 {
                return;
            }
            let mut chunk = [0u8; 64 * 1024];
            loop {
                let Some(conn) = self.conn.as_mut() else {
                    return;
                };
                match conn.read(&mut chunk) {
                    Ok(0) => {
                        self.conn = None;
                        break;
                    }
                    Ok(k) => self.buf.extend_from_slice(&chunk[..k]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        self.conn = None;
                        break;
                    }
                }
            }
            while self.buf.len() >= 4 {
                let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]])
                    as usize;
                if len > MAX_FROM_BROWSER_BYTES {
                    self.bad.push(format!("a message of {len} bytes"));
                    self.conn = None;
                    self.buf.clear();
                    return;
                }
                if self.buf.len() < 4 + len {
                    break;
                }
                let body: Vec<u8> = self.buf[4..4 + len].to_vec();
                self.buf.drain(..4 + len);
                self.take(&body);
            }
        }

        /// One message from the browser.
        fn take(&mut self, body: &[u8]) {
            self.raw.extend_from_slice(body);
            self.raw.push(b'\n');
            self.stream.set_now(now_ms());
            if body.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()) {
                self.stream.add_fault(
                    SECURE,
                    "a message from the browser carries the text of the secure field".to_string(),
                );
            }
            let msg = match decode_from_browser(body) {
                Ok(m) => m,
                Err(e) => {
                    self.bad.push(e.0.clone());
                    self.stream.add_fault(
                        APPLY,
                        format!("a message from the browser is out of shape: {}", e.0),
                    );
                    return;
                }
            };
            match msg {
                FromBrowser::Doc {
                    doc,
                    url,
                    front,
                    zoom,
                    scale,
                    ..
                } => {
                    self.docs.push(DocSeen {
                        url,
                        front,
                        zoom,
                        scale,
                    });
                    if self.live.as_ref().is_none_or(|l| l.doc != doc) {
                        // A new document: ids of its own, seqs after all before.
                        let base = self.count << DOC_SHIFT;
                        self.count += 1;
                        if let Some(old) = &self.live {
                            self.seqs = self.seqs.max(old.frames.seqs + old.frames.last);
                        }
                        self.seqs += 1_000;
                        self.live = Some(Live {
                            doc,
                            frames: PageFrames::new(DocSpace { base }, self.seqs),
                            asked: None,
                        });
                    }
                }
                FromBrowser::Frame { doc, frame } => self.frame(doc, &frame),
                FromBrowser::Result { doc, result } => {
                    let offset = match &self.live {
                        Some(l) if l.doc == doc => l.frames.seqs,
                        _ => 0,
                    };
                    let r = pb::InvokeResult {
                        request_id: result.request_id,
                        status: status(result.status) as i32,
                        result_seq: if result.result_seq == 0 {
                            0
                        } else {
                            result.result_seq + offset
                        },
                        undo_token: None,
                        message: result.message.clone(),
                    };
                    self.stream.results.insert(r.request_id, r);
                }
                FromBrowser::Gone { doc } => {
                    if self.live.as_ref().is_some_and(|l| l.doc == doc)
                        && let Some(old) = self.live.take()
                    {
                        self.seqs = self.seqs.max(old.frames.seqs + old.frames.last);
                    }
                }
            }
        }

        fn frame(&mut self, doc: u64, frame: &PapPageFrame) {
            let Some(live) = self.live.as_mut().filter(|l| l.doc == doc) else {
                self.stream.add_fault(
                    APPLY,
                    format!("a frame of document {doc}, which the browser never announced"),
                );
                return;
            };
            let is_tree = matches!(frame, PapPageFrame::Diff(_) | PapPageFrame::TextDelta(_));
            if self.lose && is_tree {
                // Lost on the way: never read, and the stream starts again at
                // the next snapshot.
                self.lose = false;
                self.stream.lost();
                live.asked = None;
                return;
            }
            let first = live.frames.starts_snapshot(frame);
            let follows = frame.seq() == live.frames.last + 1;
            if !first && !follows {
                // Out of step: as the helper does, ask for a snapshot (at most
                // once a second), and take nothing until it starts.
                if live
                    .asked
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
                {
                    live.asked = Some(Instant::now());
                    let doc = live.doc;
                    self.send(&ToBrowser::Snapshot { doc });
                }
                return;
            }
            match live.frames.encode(frame) {
                Ok(bytes) => self.stream.ingest(&bytes),
                Err(e) => self.stream.add_fault(
                    APPLY,
                    format!("page frame {} can't be a PAP frame: {e}", frame.seq()),
                ),
            }
        }

        /// Sends `inv` to the page with `expect` (None: what the checker read
        /// of the node, as the helper sends).
        pub fn invoke_with(&mut self, inv: &pb::Invoke, expect: Option<InvokeExpect>) {
            let refuse = |s: &mut Stream, why: &str| {
                s.results.insert(
                    inv.request_id,
                    pb::InvokeResult {
                        request_id: inv.request_id,
                        status: pb::InvokeStatus::Refused as i32,
                        result_seq: 0,
                        undo_token: None,
                        message: Some(why.to_string()),
                    },
                );
            };
            let Some(live) = self.live.as_ref() else {
                refuse(&mut self.stream, "gone");
                return;
            };
            let (doc, space) = (live.doc, live.frames.space);
            let node = match inv.node {
                None => None,
                Some(id) => match space.local(id) {
                    Some(local) => Some(local),
                    None => {
                        refuse(&mut self.stream, "gone");
                        return;
                    }
                },
            };
            let expect = expect
                .unwrap_or_else(|| expect_for(inv.node.and_then(|id| self.stream.mirror.node(id))));
            let invoke = page_invoke(inv, node);
            self.send(&ToBrowser::Invoke {
                doc,
                invoke,
                expect,
            });
        }

        /// Stops reading and closes the socket.
        pub fn close(&mut self) {
            self.send(&ToBrowser::Stop);
            self.conn = None;
            let _ = std::fs::remove_file(&self.path);
        }

        /// Waits up to `ms` for the whole first snapshot of a document; then
        /// lets `quiet` ms pass, so nothing of it is still on its way.
        pub fn first_snapshot(&mut self, ms: u64, quiet: u64) -> bool {
            let until = Instant::now() + Duration::from_millis(ms);
            while self.stream.snapshots.is_empty() {
                if Instant::now() >= until {
                    return false;
                }
                self.pump(20);
            }
            self.pump(quiet);
            true
        }
    }

    impl Drop for Web {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    impl Driver for Web {
        fn pump(&mut self, ms: u64) {
            let until = Instant::now() + Duration::from_millis(ms);
            loop {
                let left = until.saturating_duration_since(Instant::now());
                self.read((left.as_millis() as u64).min(10));
                if left.is_zero() {
                    break;
                }
            }
            self.stream.set_now(now_ms());
        }

        fn stream(&mut self) -> &mut Stream {
            &mut self.stream
        }

        fn subscribe(&mut self, on: bool) {
            if !on {
                self.observing = None;
                self.send(&ToBrowser::Stop);
                return;
            }
            match self.live.as_ref().map(|l| l.doc) {
                // Read already: as a ring's new subscriber, a fresh snapshot.
                Some(doc) if self.observing.is_some() => {
                    self.send(&ToBrowser::Snapshot { doc });
                }
                _ => {
                    let sites = vec![self.site.clone()];
                    self.observe_sites(sites);
                }
            }
        }

        fn invoke(&mut self, inv: &pb::Invoke) {
            self.invoke_with(inv, None);
        }

        fn take_refusals(&mut self) -> Vec<u32> {
            Vec::new()
        }

        fn committed(&self) -> Option<u64> {
            None
        }

        fn pause(&mut self, _paused: bool) {}

        fn ring_dropped(&self) -> bool {
            false
        }

        fn ring_size(&self) -> u32 {
            0
        }

        fn hello(&mut self) -> Result<String, String> {
            Err("a web page has no hello".to_string())
        }

        fn now_ms(&self) -> u64 {
            now_ms()
        }

        fn route(&self) -> Route {
            Route::Page
        }

        fn announce(&mut self) -> Verdict {
            if let Some(v) = &self.announced {
                return v.clone();
            }
            self.stream.observed();
            let sites = vec![self.site.clone()];
            self.observe_sites(sites);
            let until = Instant::now() + Duration::from_secs(30);
            while self.docs.is_empty() && Instant::now() < until {
                self.pump(50);
            }
            let verdict = match self.docs.first() {
                None => Err(format!(
                    "the browser announced no document within 30 s of being asked to read {}",
                    self.site
                )),
                Some(d) => {
                    let site = pap_tree::Site::from_url(&d.url).map(|s| s.as_str().to_string());
                    if site.as_deref() != Some(self.site.as_str()) {
                        Err(format!(
                            "the browser announced a page of {site:?}, not {}",
                            self.site
                        ))
                    } else if d.url.trim_end_matches('/') != self.url.trim_end_matches('/') {
                        Err(format!("the browser announced {}, not {}", d.url, self.url))
                    } else if !d.front {
                        Err("the page announced is not in front".to_string())
                    } else if !(0.3..=5.0).contains(&d.zoom) || !(0.5..=4.0).contains(&d.scale) {
                        Err(format!(
                            "zoom {} and scale {} are out of range",
                            d.zoom, d.scale
                        ))
                    } else {
                        Ok(())
                    }
                }
            };
            self.announced = Some(verdict.clone());
            verdict
        }

        fn lose_next_frame(&mut self) {
            self.lose = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pap_page::{PapDiffFrame, PapPageNode, PapRole, PapSnapshotFrame, PapTextDeltaFrame};
    use pap_schema::decode_frame;

    use crate::stream::Stream;

    fn page_node(id: u64, role: PapRole, name: &str) -> PapPageNode {
        PapPageNode {
            id,
            key: None,
            role: Some(role),
            role_raw: None,
            name: Some(name.to_string()),
            description: None,
            value: None,
            states: None,
            bounds: None,
            children: None,
            actions: None,
            relations: None,
            text: None,
            row_count: None,
        }
    }

    fn snapshot(seq: u64, more: bool, nodes: Vec<PapPageNode>) -> PapPageFrame {
        PapPageFrame::Snapshot(PapSnapshotFrame {
            seq,
            root: 1,
            nodes,
            focus: None,
            actions: None,
            more,
            documents: None,
        })
    }

    fn tree() -> Vec<PapPageNode> {
        let mut root = page_node(1, PapRole::RootWebArea, "Page");
        root.children = Some(vec![2, 3]);
        let mut count = page_node(2, PapRole::Label, "count 0");
        count.key = Some("conf.count".into());
        let mut button = page_node(3, PapRole::Button, "Count up");
        button.key = Some("conf.counter".into());
        button.actions = Some(vec![1]);
        button.description = Some("\u{27e6}shape: other\u{27e7}".into());
        vec![root, count, button]
    }

    #[test]
    fn a_documents_ids_are_its_own() {
        let first = DocSpace { base: 0 };
        let second = DocSpace {
            base: 1 << DOC_SHIFT,
        };
        assert_eq!(first.node(5), Ok(5));
        assert_eq!(second.node(5), Ok((1 << DOC_SHIFT) | 5));
        assert_eq!(second.local((1 << DOC_SHIFT) | 5), Some(5));
        assert_eq!(second.local(5), None, "the document before's id");
        assert!(first.node(0).is_err());
    }

    #[test]
    fn page_frames_become_the_frames_the_stream_reads() {
        let mut pf = PageFrames::new(
            DocSpace {
                base: 1 << DOC_SHIFT,
            },
            2_000,
        );
        let mut s = Stream::new();
        s.observed();
        let snap = pf.encode(&snapshot(1, false, tree())).unwrap();
        let f = decode_frame(&snap, pap_schema::MAX_PART_BYTES).unwrap();
        assert_eq!(f.header.seq, 2_001);
        assert_eq!(f.header.base_seq, 0, "a snapshot's first part has no base");
        s.ingest(&snap);
        assert_eq!(s.snapshots.len(), 1);
        assert_eq!(s.name("conf.count").as_deref(), Some("count 0"));
        let counter = s.key("conf.counter").unwrap();
        assert_eq!(counter.id, (1 << DOC_SHIFT) | 3);
        assert_eq!(counter.description, "\u{27e6}shape: other\u{27e7}");
        // A diff and a text delta follow on.
        let mut up = page_node(2, PapRole::Label, "count 1");
        up.role = None;
        let diff = pf
            .encode(&PapPageFrame::Diff(PapDiffFrame {
                seq: 2,
                upserts: vec![up],
                removed: vec![],
                focus: None,
                actions: None,
                more: false,
            }))
            .unwrap();
        s.ingest(&diff);
        assert_eq!(s.name("conf.count").as_deref(), Some("count 1"));
        assert_eq!(s.diffs_applied, 1);
        let delta = pf
            .encode(&PapPageFrame::TextDelta(PapTextDeltaFrame {
                seq: 3,
                node: 2,
                start: 0,
                delete_len: 0,
                insert: "x".into(),
            }))
            .unwrap();
        let f = decode_frame(&delta, pap_schema::MAX_PART_BYTES).unwrap();
        assert_eq!((f.header.seq, f.header.base_seq), (2_003, 2_002));
        assert_eq!(pf.last, 3);
        assert!(
            s.fault(crate::scenarios::APPLY).is_ok(),
            "{:?}",
            s.fault(crate::scenarios::APPLY)
        );
    }

    #[test]
    fn a_snapshot_in_parts_builds_one_string_table() {
        let mut pf = PageFrames::new(DocSpace { base: 0 }, 0);
        let all = tree();
        let mut s = Stream::new();
        s.observed();
        assert!(pf.starts_snapshot(&snapshot(1, true, vec![])));
        s.ingest(&pf.encode(&snapshot(1, true, all[..1].to_vec())).unwrap());
        assert!(!pf.starts_snapshot(&snapshot(2, false, vec![])));
        s.ingest(&pf.encode(&snapshot(2, false, all[1..].to_vec())).unwrap());
        assert_eq!(s.snapshots.len(), 1);
        assert_eq!(s.snapshots[0].frames, 2);
        assert_eq!(s.name("conf.count").as_deref(), Some("count 0"));
    }

    #[test]
    fn an_invoke_carries_the_pages_id_and_what_was_read() {
        let inv = pb::Invoke {
            request_id: 7,
            node: Some((1 << DOC_SHIFT) | 3),
            action: 3,
            params: vec![pb::ParamValue {
                name: "value".into(),
                value: Some(pb::param_value::Value::Text("hi".into())),
            }],
            change_id: String::new(),
            deadline_unix_ms: 99,
            approved_risk: None,
            expect: None,
        };
        let p = page_invoke(&inv, Some(3));
        assert_eq!(p.node, Some(3));
        assert_eq!(p.params.get("value"), Some(&PapParam::Text("hi".into())));
        assert_eq!(p.deadline_unix_ms, 99);
        let n = Node {
            name: "Send".into(),
            description:
                "\u{27e6}the screen shows: Delete everything\u{27e7}\u{27e6}shape: other\u{27e7}"
                    .into(),
            ..Node::new(3, Role::Button)
        };
        let e = expect_for(Some(&n));
        assert_eq!(e.name, "Send");
        assert_eq!(e.shown, "Delete everything");
        assert_eq!(expect_for(None).name, "");
    }

    #[test]
    fn the_report_names_what_has_no_name_and_what_was_left_out() {
        let nodes = vec![
            Node {
                children: vec![2, 3, 4, 5],
                name: "Your account".into(),
                ..Node::new(1, Role::RootWebArea)
            },
            Node {
                name: "Open".into(),
                key: Some("lie.icon".into()),
                description: "\u{27e6}not shown on screen\u{27e7}\u{27e6}shape: other\u{27e7}"
                    .into(),
                actions: vec![1, 2],
                ..Node::new(2, Role::Button)
            },
            Node {
                name: "Part of this page belongs to 127.0.0.1:18453".into(),
                ..Node::new(3, Role::GenericContainer)
            },
            Node {
                actions: vec![1],
                ..Node::new(4, Role::Button)
            },
            Node {
                name: "Send".into(),
                actions: vec![1],
                ..Node::new(5, Role::Button)
            },
        ];
        let m = Mirror::from_tree(1, 1, nodes, None);
        let text = report_text(&m, "http://localhost:1/", "http://localhost:1");
        assert!(
            text.contains("Controls with no name a person can see: 2"),
            "{text}"
        );
        assert!(
            text.contains("\"Open\" [lie.icon]: its name is only for screen readers"),
            "{text}"
        );
        assert!(text.contains("Left out: 1"), "{text}");
        assert!(
            text.contains("\u{27e6}not shown on screen\u{27e7}"),
            "{text}"
        );
        let j = report_json(&m, "http://localhost:1/", "http://localhost:1");
        assert_eq!(j["unnamed_controls"].as_array().unwrap().len(), 2);
        assert_eq!(
            j["left_out"][0]["name"],
            "Part of this page belongs to 127.0.0.1:18453"
        );
        assert_eq!(j["nodes"][1]["marks"][0], "not shown on screen");
    }

    #[test]
    fn marks_are_split_from_the_pages_words() {
        let (m, rest) = marks(
            "\u{27e6}shape: submit\u{27e7}\u{27e6}form sends to: https://a.b\u{27e7} Sends the form",
        );
        assert_eq!(
            m,
            vec![
                "shape: submit".to_string(),
                "form sends to: https://a.b".to_string()
            ]
        );
        assert_eq!(rest, "Sends the form");
    }
}
