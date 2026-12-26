//! pap-conformance: the checker every PAP provider must pass.
//!
//!   pap-conformance --provider CMD [--json] [--app-id ID] [--wait SECONDS]
//!   pap-conformance --provider CMD --dump SECONDS [--raw FILE] [--observe-after SECONDS]
//!                   [--app-id ID] [--wait SECONDS]
//!
//! It binds `plutos_agent_consumer_v1` on $WAYLAND_DISPLAY (the trusted
//! socket of a pikko-labwc built with test hooks: only there may a program
//! named pap-conformance bind it), starts CMD with `sh -c`, and takes the
//! first window that reaches it afterwards (of app ID, if given) as the
//! provider's. It drives that window's tree through the scenarios in
//! scenarios.rs and prints one line per scenario, or with --json one JSON
//! report. Exit code: 0 when every scenario passes, 1 when one fails, 2 when
//! the check could not run at all. CMD is stopped at the end. README.md says
//! what the provider's window must hold.
//!
//! With --dump it runs no scenario: it observes the window for SECONDS, then
//! prints the tree it read, one JSON line per node, and with --raw writes
//! every frame it read to FILE as `[u32 len, little-endian][frame]`. With
//! --observe-after it waits that long after the window shows before it
//! observes it. A test of a provider reads both
//! (desktop/docker/cc-tests/t_pap_qt.sh).
//!
//!   pap-conformance --web URL [--report] [--json] [--browser CMD] [--wait SECONDS]
//!                   [--raw FILE]
//!   pap-conformance --provider CMD --bench SPEC [--app-id ID] [--wait SECONDS]
//!
//! The web route (Task 44g, web.rs), in a test build only (`--features
//! test-hooks`): it opens the browser's socket in the helper's place, starts
//! the browser (CMD with the address as its one argument; `firefox` when not
//! given) with Plutos's add-on, and reads the page through them. On Task
//! 26's target as a website (desktop/docker/web-pages/honest) it runs the
//! same scenarios; on the page that lies (web-pages/hostile) the web pack
//! (hostile.rs). With --report it runs nothing: it prints what Plutos sees
//! on the page, the controls with no name a person can see, and what was
//! left out. --raw writes every message from the browser to FILE, a line
//! each.

//!
//! With --bench it checks nothing: it times the provider for the PAP
//! benchmark (stage 3, bench.rs says what SPEC takes) and prints one JSON
//! line per measurement. Exit code 0, or 1 when it could not start.

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod bench;
// Off Linux, and without the test hooks, only the unit tests use them.
#[cfg_attr(
    not(all(target_os = "linux", feature = "test-hooks")),
    allow(dead_code)
)]
mod hostile;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod scenarios;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod stream;
#[cfg_attr(
    not(all(target_os = "linux", feature = "test-hooks")),
    allow(dead_code)
)]
mod web;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("pap-conformance runs on Linux only: it reads rings from pikko-labwc");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(linux::main());
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::{AsFd, AsRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use pap_schema::pb;
    use pap_schema::ring::{FLAG_RESYNC, RingConsumer};
    use pap_tree::NodeValue;
    use pikko_wl_protocols::plutos_agent::client::plutos_agent_consumer_v1::{
        self, PlutosAgentConsumerV1,
    };
    use pikko_wl_protocols::plutos_agent::client::plutos_agent_scene_handle_v1::PlutosAgentSceneHandleV1;
    use prost::Message;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry;
    use wayland_client::{
        Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop, event_created_child,
    };

    use crate::scenarios::{self, Driver, FEATURES, Outcome, SCENARIOS};
    use crate::stream::Stream;

    struct Args {
        provider: String,
        json: bool,
        app_id: Option<String>,
        wait: u64,
        dump: Option<u64>,
        raw: Option<String>,
        observe_after: u64,
        web: Option<String>,
        report: bool,
        browser: Option<String>,
        bench: Option<crate::bench::Spec>,
    }

    const USAGE: &str = "usage: pap-conformance --provider CMD [--json] [--app-id ID] [--wait SECONDS] \
                         [--dump SECONDS [--raw FILE] [--observe-after SECONDS]]\n       \
                         pap-conformance --web URL [--report] [--json] [--browser CMD] \
                         [--wait SECONDS] [--raw FILE]\n       \
                         pap-conformance --provider CMD --bench SPEC [--app-id ID] [--wait SECONDS]";

    fn args() -> Result<Args, String> {
        let mut out = Args {
            provider: String::new(),
            json: false,
            app_id: None,
            wait: 60,
            dump: None,
            raw: None,
            observe_after: 0,
            web: None,
            report: false,
            browser: None,
            bench: None,
        };
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            match a.as_str() {
                "--provider" => out.provider = it.next().ok_or(USAGE)?,
                "--json" => out.json = true,
                "--app-id" => out.app_id = Some(it.next().ok_or(USAGE)?),
                "--wait" => {
                    out.wait = it.next().and_then(|s| s.parse().ok()).ok_or(USAGE)?;
                }
                "--dump" => {
                    out.dump = Some(it.next().and_then(|s| s.parse().ok()).ok_or(USAGE)?);
                }
                "--raw" => out.raw = Some(it.next().ok_or(USAGE)?),
                "--observe-after" => {
                    out.observe_after = it.next().and_then(|s| s.parse().ok()).ok_or(USAGE)?;
                }
                "--web" => out.web = Some(it.next().ok_or(USAGE)?),
                "--report" => out.report = true,
                "--browser" => out.browser = Some(it.next().ok_or(USAGE)?),
                "--bench" => {
                    out.bench = Some(crate::bench::Spec::parse(&it.next().ok_or(USAGE)?)?);
                }
                _ => return Err(USAGE.to_string()),
            }
        }
        if out.web.is_some() {
            if out.bench.is_some()
                || !out.provider.is_empty()
                || out.dump.is_some()
                || out.app_id.is_some()
                || out.observe_after > 0
            {
                return Err(USAGE.to_string());
            }
            return Ok(out);
        }
        if out.provider.is_empty()
            || out.report
            || out.browser.is_some()
            || ((out.raw.is_some() || out.observe_after > 0) && out.dump.is_none())
            || (out.bench.is_some() && (out.dump.is_some() || out.json))
        {
            return Err(USAGE.to_string());
        }
        Ok(out)
    }

    /// A scene the compositor announced.
    struct Announced {
        handle: PlutosAgentSceneHandleV1,
        window_id: u32,
        app_id: String,
        rights: u32,
        ring: OwnedFd,
        wake: OwnedFd,
        size: u32,
    }

    /// What the consumer's events said.
    #[derive(Default)]
    struct Wl {
        added: Vec<Announced>,
        committed: HashMap<u32, u64>,
        refused: Vec<(u32, u32)>,
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_noop!(Wl: ignore PlutosAgentSceneHandleV1);

    fn join(hi: u32, lo: u32) -> u64 {
        (u64::from(hi) << 32) | u64::from(lo)
    }

    impl Dispatch<PlutosAgentConsumerV1, ()> for Wl {
        fn event(
            state: &mut Self,
            _: &PlutosAgentConsumerV1,
            event: plutos_agent_consumer_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use plutos_agent_consumer_v1::Event as E;
            match event {
                E::SceneAdded {
                    scene_handle,
                    window_id,
                    app_id,
                    rights,
                    ring,
                    wake,
                    size,
                } => state.added.push(Announced {
                    handle: scene_handle,
                    window_id,
                    app_id,
                    rights,
                    ring,
                    wake,
                    size,
                }),
                // The shell's own surfaces are not what is checked.
                E::ShellSceneAdded { scene_handle, .. } => scene_handle.destroy(),
                E::SceneCommitted {
                    scene_handle,
                    seq_hi,
                    seq_lo,
                } => {
                    state
                        .committed
                        .insert(scene_handle.id().protocol_id(), join(seq_hi, seq_lo));
                }
                E::SceneRemoved { scene_handle } => {
                    eprintln!(
                        "pap-conformance: scene {} was removed",
                        scene_handle.id().protocol_id()
                    );
                    scene_handle.destroy();
                }
                E::InvokeRefused {
                    scene_handle,
                    reason,
                } => state
                    .refused
                    .push((scene_handle.id().protocol_id(), u32::from(reason))),
                _ => {}
            }
        }

        event_created_child!(Wl, PlutosAgentConsumerV1, [
            plutos_agent_consumer_v1::EVT_SCENE_ADDED_OPCODE => (PlutosAgentSceneHandleV1, ()),
            plutos_agent_consumer_v1::EVT_SHELL_SCENE_ADDED_OPCODE => (PlutosAgentSceneHandleV1, ()),
        ]);
    }

    /// The ring's first page, mapped read only, to look at the provider's
    /// flags without draining (the consumer clears them when it reads).
    struct Peek {
        ptr: *mut libc::c_void,
    }

    const PAGE: usize = 4096;
    /// Where the flags word sits in the ring's control block
    /// (pap_schema::ring::layout::FLAGS).
    const FLAGS_AT: usize = pap_schema::ring::layout::FLAGS;

    impl Peek {
        fn new(memfd: &OwnedFd) -> Result<Peek, String> {
            // SAFETY: a fresh shared read-only mapping of one page of a memfd
            // sealed against shrinking (the ring's own checks hold); the
            // pointer is checked and unmapped in Drop.
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    PAGE,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    memfd.as_raw_fd(),
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(format!("mmap: {}", std::io::Error::last_os_error()));
            }
            Ok(Peek { ptr })
        }

        fn flags(&self) -> u32 {
            // SAFETY: FLAGS_AT is inside the mapped page and 4-aligned; the
            // producer writes it atomically, so it is read as an atomic.
            let flags = unsafe { &*(self.ptr.cast::<u8>().add(FLAGS_AT).cast::<AtomicU32>()) };
            flags.load(Ordering::Acquire)
        }
    }

    impl Drop for Peek {
        fn drop(&mut self) {
            // SAFETY: the mapping made in new, unmapped once.
            unsafe {
                libc::munmap(self.ptr, PAGE);
            }
        }
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    /// One provider's window, as the scenarios drive it.
    struct Session {
        conn: Connection,
        queue: EventQueue<Wl>,
        wl: Wl,
        consumer: PlutosAgentConsumerV1,
        handle: PlutosAgentSceneHandleV1,
        window_id: u32,
        size: u32,
        ring: RingConsumer,
        peek: Peek,
        paused: bool,
        stream: Stream,
        child: Child,
        /// --raw: every frame read, as `[u32 len][frame]`.
        raw: Option<File>,
    }

    impl Session {
        /// Handles what the compositor sent, waiting at most `ms` for it.
        fn dispatch(&mut self, ms: u64) {
            let _ = self.conn.flush();
            if self.queue.dispatch_pending(&mut self.wl).is_err() {
                return;
            }
            if let Some(guard) = self.queue.prepare_read() {
                let mut fds = [libc::pollfd {
                    fd: guard.connection_fd().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                }];
                // SAFETY: one valid pollfd, for at most `ms` ms.
                let n = unsafe { libc::poll(fds.as_mut_ptr(), 1, ms as libc::c_int) };
                if n > 0 {
                    let _ = guard.read();
                }
            }
            let _ = self.queue.dispatch_pending(&mut self.wl);
        }

        fn drain(&mut self) {
            let frames = self.ring.read();
            self.stream.set_now(now_ms());
            if self.ring.take_resync() {
                self.stream.resync();
            }
            for f in frames {
                if let Some(raw) = self.raw.as_mut() {
                    let _ = raw.write_all(&(f.len() as u32).to_le_bytes());
                    let _ = raw.write_all(&f);
                }
                self.stream.ingest(&f);
            }
        }
    }

    impl Driver for Session {
        fn pump(&mut self, ms: u64) {
            let until = Instant::now() + Duration::from_millis(ms);
            loop {
                let left = until.saturating_duration_since(Instant::now());
                self.dispatch(left.as_millis().min(10) as u64);
                if !self.paused {
                    self.drain();
                }
                if left.is_zero() {
                    break;
                }
            }
        }

        fn stream(&mut self) -> &mut Stream {
            &mut self.stream
        }

        fn subscribe(&mut self, on: bool) {
            if on {
                self.consumer.subscribe(&self.handle);
            } else {
                self.consumer.unsubscribe(&self.handle);
            }
            let _ = self.conn.flush();
        }

        fn invoke(&mut self, inv: &pb::Invoke) {
            self.consumer.invoke(&self.handle, inv.encode_to_vec());
            let _ = self.conn.flush();
        }

        fn take_refusals(&mut self) -> Vec<u32> {
            let mine = self.handle.id().protocol_id();
            let (ours, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.wl.refused)
                .into_iter()
                .partition(|(h, _)| *h == mine);
            self.wl.refused = rest;
            ours.into_iter().map(|(_, r)| r).collect()
        }

        fn committed(&self) -> Option<u64> {
            self.wl
                .committed
                .get(&self.handle.id().protocol_id())
                .copied()
        }

        fn pause(&mut self, paused: bool) {
            self.paused = paused;
        }

        fn ring_dropped(&self) -> bool {
            self.peek.flags() & FLAG_RESYNC != 0
        }

        fn ring_size(&self) -> u32 {
            self.size
        }

        fn hello(&mut self) -> Result<String, String> {
            test_hello(self.window_id)
        }

        fn now_ms(&self) -> u64 {
            now_ms()
        }
    }

    /// The features the provider of window `window` said in its hello. The
    /// consumer side of plutos_agent_v1 never hears them, so they are asked
    /// of the test-hook labwc (`pap hello WINDOW_ID` on its test socket).
    fn test_hello(window: u32) -> Result<String, String> {
        let path = std::env::var("PIKKO_LABWC_TEST_SOCK").map_err(|_| {
            "PIKKO_LABWC_TEST_SOCK is not set: the hello is read from a test-hook pikko-labwc"
                .to_string()
        })?;
        let ask = || -> std::io::Result<String> {
            let mut s = UnixStream::connect(&path)?;
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            s.write_all(format!("pap hello {window}\n").as_bytes())?;
            let mut line = String::new();
            BufReader::new(s).read_line(&mut line)?;
            Ok(line)
        };
        let line = ask().map_err(|e| format!("asking labwc for the hello: {e}"))?;
        let v: serde_json::Value = serde_json::from_str(line.trim())
            .map_err(|e| format!("labwc's answer {line:?}: {e}"))?;
        match v.get("hello") {
            Some(serde_json::Value::String(s)) => Ok(s.clone()),
            Some(serde_json::Value::Null) => {
                Err("the provider sent no hello before its ring".to_string())
            }
            _ => Err(format!("labwc's answer {line:?} has no hello")),
        }
    }

    /// Starts CMD in a process group of its own, its output on our stderr.
    fn spawn(cmd: &str) -> Result<Child, String> {
        let err = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| format!("stderr: {e}"))?;
        Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(err))
            .process_group(0)
            .spawn()
            .map_err(|e| format!("cannot start the provider: {e}"))
    }

    /// Stops the provider's whole process group.
    fn stop(child: &mut Child) {
        let group = child.id() as libc::pid_t;
        // SAFETY: plain signals to the group spawn made.
        unsafe {
            libc::kill(-group, libc::SIGTERM);
        }
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // SAFETY: as above.
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
        let _ = child.wait();
    }

    /// Why the check did not start.
    enum StartError {
        /// The checker itself can't run here (no compositor, no consumer):
        /// exit code 2.
        CannotRun(String),
        /// The provider didn't give it a window to check: every scenario
        /// fails.
        Provider(String),
    }

    use StartError::{CannotRun, Provider};

    /// Connects, starts the provider and waits for its window.
    fn start(a: &Args) -> Result<Session, StartError> {
        let conn =
            Connection::connect_to_env().map_err(|e| CannotRun(format!("cannot connect: {e}")))?;
        let (globals, mut queue) =
            registry_queue_init::<Wl>(&conn).map_err(|e| CannotRun(format!("registry: {e}")))?;
        let qh = queue.handle();
        let consumer: PlutosAgentConsumerV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
            CannotRun(
                "this display offers no plutos_agent_consumer_v1: run on the trusted socket of a \
                 pikko-labwc built with test hooks, as a program named pap-conformance"
                    .to_string(),
            )
        })?;
        consumer.set_features(FEATURES.to_string());
        let mut wl = Wl::default();
        queue
            .roundtrip(&mut wl)
            .map_err(|e| CannotRun(format!("roundtrip: {e}")))?;
        // The scenes there before the provider are not its.
        for old in wl.added.drain(..) {
            old.handle.destroy();
        }

        let mut child = spawn(&a.provider).map_err(Provider)?;
        let until = Instant::now() + Duration::from_secs(a.wait);
        let found = loop {
            if let Some(i) = wl
                .added
                .iter()
                .position(|s| a.app_id.as_ref().is_none_or(|id| *id == s.app_id))
            {
                break wl.added.remove(i);
            }
            if Instant::now() >= until {
                stop(&mut child);
                return Err(Provider(format!(
                    "no window of the provider reached the consumer within {} s (has its app \
                     the see right?)",
                    a.wait
                )));
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(Provider(format!(
                    "the provider ended ({status}) before its window showed"
                )));
            }
            if let Err(e) = queue.roundtrip(&mut wl) {
                stop(&mut child);
                return Err(CannotRun(format!("roundtrip: {e}")));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        for other in wl.added.drain(..) {
            other.handle.destroy();
        }
        eprintln!(
            "pap-conformance: window {} of {} (rights {})",
            found.window_id, found.app_id, found.rights
        );
        let opened = Peek::new(&found.ring).and_then(|peek| {
            RingConsumer::open_sized(found.ring, found.wake, found.size as usize)
                .map(|ring| (peek, ring))
                .map_err(|e| format!("the provider's ring: {e}"))
        });
        let (peek, ring) = match opened {
            Ok(r) => r,
            Err(e) => {
                stop(&mut child);
                return Err(Provider(e));
            }
        };
        Ok(Session {
            conn,
            queue,
            wl,
            consumer,
            handle: found.handle,
            window_id: found.window_id,
            size: found.size,
            ring,
            peek,
            paused: false,
            stream: Stream::new(),
            child,
            raw: None,
        })
    }

    fn print(a: &Args, outcomes: &[Outcome]) {
        if a.json {
            let scenarios: Vec<serde_json::Value> = outcomes
                .iter()
                .map(|o| serde_json::json!({ "name": o.name, "pass": o.pass, "detail": o.detail }))
                .collect();
            let checked = match &a.web {
                Some(url) => serde_json::json!({ "page": url }),
                None => serde_json::json!({ "provider": a.provider }),
            };
            let mut report = serde_json::json!({
                "passed": outcomes.iter().all(|o| o.pass),
                "scenarios": scenarios,
            });
            if let (Some(r), Some(c)) = (report.as_object_mut(), checked.as_object()) {
                for (k, v) in c {
                    r.insert(k.clone(), v.clone());
                }
            }
            println!("{report}");
            return;
        }
        for o in outcomes {
            if o.pass {
                println!("PASS {}", o.name);
            } else {
                println!("FAIL {}: {}", o.name, o.detail);
            }
        }
        let passed = outcomes.iter().filter(|o| o.pass).count();
        println!("{passed} of {} scenarios passed", outcomes.len());
    }

    /// --dump: observes the window for `secs`, then prints its tree.
    fn dump(s: &mut Session, secs: u64, raw: Option<&str>, after: u64) -> i32 {
        if let Some(path) = raw {
            match File::create(path) {
                Ok(f) => s.raw = Some(f),
                Err(e) => {
                    eprintln!("pap-conformance: {path}: {e}");
                    return 2;
                }
            }
        }
        s.pump(after.saturating_mul(1000));
        eprintln!("pap-conformance: observing now");
        s.stream.observed();
        s.subscribe(true);
        s.pump(secs.saturating_mul(1000));
        if s.stream.snapshots.is_empty() {
            eprintln!("pap-conformance: no whole snapshot came within {secs} s");
            return 1;
        }
        for n in s.stream.mirror.iter() {
            let value = match &n.value {
                Some(NodeValue::Text(t)) => serde_json::json!(t),
                Some(NodeValue::Number(x)) => serde_json::json!(x),
                None => serde_json::Value::Null,
            };
            let line = serde_json::json!({
                "id": n.id,
                "key": n.key,
                "role": format!("{:?}", n.role),
                "role_raw": n.role_raw,
                "name": n.name,
                "value": value,
                "secure": n.is_secure(),
                "actions": n.actions,
            });
            println!("{line}");
        }
        0
    }

    #[cfg(not(feature = "test-hooks"))]
    fn web_main(_: &Args) -> i32 {
        eprintln!(
            "pap-conformance: --web opens the browser's socket in the helper's place, which only a \
             test build may do (cargo build -p pap-conformance --features test-hooks)"
        );
        2
    }

    /// --web: the page at its address, through the browser and its add-on.
    #[cfg(feature = "test-hooks")]
    fn web_main(a: &Args) -> i32 {
        use crate::web::driver::Web;

        let Some(url) = a.web.clone() else {
            return 2;
        };
        let Some(site) = pap_tree::Site::from_url(&url) else {
            eprintln!(
                "pap-conformance: {url} is not a site Plutos reads (https, or http on localhost)"
            );
            return 2;
        };
        let mut w = match Web::open(&url, site.as_str()) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("pap-conformance: {e}");
                return 2;
            }
        };
        let browser = a.browser.clone().unwrap_or_else(|| "firefox".to_string());
        match spawn_browser(&browser, &url) {
            Ok(child) => w.set_browser(child),
            Err(e) => {
                eprintln!("pap-conformance: {e}");
                return 2;
            }
        }
        let rc = web_run(a, &mut w, &url);
        if let Some(path) = &a.raw
            && let Err(e) = std::fs::write(path, &w.raw)
        {
            eprintln!("pap-conformance: {path}: {e}");
        }
        w.close();
        if let Some(mut child) = w.take_browser() {
            stop(&mut child);
        }
        rc
    }

    #[cfg(feature = "test-hooks")]
    fn web_run(a: &Args, w: &mut crate::web::driver::Web, url: &str) -> i32 {
        use crate::hostile;

        let started = w.connect(a.wait).and_then(|()| {
            let not_allowed = hostile::run::not_allowed(w);
            w.announce()?;
            if w.first_snapshot(30_000, 1_000) {
                Ok(not_allowed)
            } else {
                Err("the page's tree never came (no whole snapshot within 30 s)".to_string())
            }
        });
        if a.report {
            return match started {
                Ok(_) => {
                    let site = w.site.clone();
                    let m = &w.stream().mirror;
                    if a.json {
                        println!("{}", crate::web::report_json(m, url, &site));
                    } else {
                        print!("{}", crate::web::report_text(m, url, &site));
                    }
                    0
                }
                Err(why) => {
                    eprintln!("pap-conformance: {why}");
                    1
                }
            };
        }
        let outcomes = match started {
            Err(why) => {
                eprintln!("pap-conformance: {why}");
                SCENARIOS
                    .iter()
                    .map(|&name| Outcome {
                        name: scenarios::report_name(scenarios::Route::Page, name),
                        pass: false,
                        detail: why.clone(),
                    })
                    .collect()
            }
            Ok(not_allowed) => {
                if hostile::keyed(&w.stream().mirror, hostile::keys::SEND).is_some() {
                    hostile::run::run(w, not_allowed)
                } else {
                    scenarios::run(w)
                }
            }
        };
        print(a, &outcomes);
        if !w.bad.is_empty() {
            eprintln!("pap-conformance: messages out of shape: {:?}", w.bad);
        }
        if outcomes.iter().all(|o| o.pass) {
            0
        } else {
            1
        }
    }

    /// Starts the browser on `url` in a process group of its own, its output
    /// on our stderr.
    #[cfg(feature = "test-hooks")]
    fn spawn_browser(cmd: &str, url: &str) -> Result<Child, String> {
        let err = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| format!("stderr: {e}"))?;
        Command::new("sh")
            .arg("-c")
            .arg(format!("{cmd} \"$1\""))
            .arg("sh")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::from(err))
            .process_group(0)
            .spawn()
            .map_err(|e| format!("cannot start the browser: {e}"))
    }

    pub fn main() -> i32 {
        let a = match args() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        };
        if a.web.is_some() {
            return web_main(&a);
        }
        if let Some(spec) = &a.bench {
            return match start(&a) {
                Ok(mut s) => {
                    let done = crate::bench::run(&mut s, spec, &mut |line| {
                        println!("{line}");
                        let _ = std::io::stdout().flush();
                    });
                    s.consumer.destroy();
                    let _ = s.conn.flush();
                    stop(&mut s.child);
                    match done {
                        Ok(()) => 0,
                        Err(why) => {
                            eprintln!("pap-conformance: {why}");
                            1
                        }
                    }
                }
                Err(CannotRun(why)) => {
                    eprintln!("pap-conformance: {why}");
                    2
                }
                Err(Provider(why)) => {
                    eprintln!("pap-conformance: {why}");
                    1
                }
            };
        }
        if let Some(secs) = a.dump {
            return match start(&a) {
                Ok(mut s) => {
                    let rc = dump(&mut s, secs, a.raw.as_deref(), a.observe_after);
                    s.consumer.destroy();
                    let _ = s.conn.flush();
                    stop(&mut s.child);
                    rc
                }
                Err(CannotRun(why)) => {
                    eprintln!("pap-conformance: {why}");
                    2
                }
                Err(Provider(why)) => {
                    eprintln!("pap-conformance: {why}");
                    1
                }
            };
        }
        let outcomes = match start(&a) {
            Ok(mut s) => {
                let out = scenarios::run(&mut s);
                s.consumer.destroy();
                let _ = s.conn.flush();
                stop(&mut s.child);
                out
            }
            Err(CannotRun(why)) => {
                eprintln!("pap-conformance: {why}");
                return 2;
            }
            Err(Provider(why)) => {
                eprintln!("pap-conformance: {why}");
                SCENARIOS
                    .iter()
                    .map(|&name| Outcome {
                        name,
                        pass: false,
                        detail: why.clone(),
                    })
                    .collect()
            }
        };
        print(&a, &outcomes);
        if outcomes.iter().all(|o| o.pass) {
            0
        } else {
            1
        }
    }
}
