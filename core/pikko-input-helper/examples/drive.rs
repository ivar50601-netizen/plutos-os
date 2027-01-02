//! Test driver: starts the helper the way agentd does (a child with a socket
//! pair, through `RemoteHelper`), sends each request in order, prints each
//! response as one JSON line, then closes the pair.
//!
//!   cargo run -p pikko-input-helper --example drive -- [--fake-guard FILE] REQUEST_JSON...
//!   cargo run -p pikko-input-helper --example drive -- [--fake-guard FILE] pap-dump [SCOPE [WAIT_MS]]
//!
//! A REQUEST_JSON of the form `{"PapInvoke": {"app_id": ID, "verb": VERB,
//! "params": {...}, "timeout_ms": MS, "key": KEY, "in": KEY2}}` (`params`,
//! `timeout_ms`, `key` and `in` may be left out) is one named action (Task
//! 17): the helper is started, its tree read until the app's window (and the
//! node keyed KEY, under the node keyed KEY2 if one is named, or the window's
//! verb VERB) is there, for at most 5 s, then the action is invoked on that
//! node (on the window without a key) and its answer printed as one JSON line
//! (`{"kind":"pap_invoked","value":...}`). `"name": NAME` in place of `key`
//! names the node by its name, for apps that give no keys (Task 41).
//!
//! `{"PapClick": {"app_id": ID, "key": KEY, "in": KEY2}}` finds the node the
//! same way and clicks it by position, as the text loop does (a `Perform` of
//! a click on its ref, with the seq of the tree it was found in). The node's
//! states and bounds go to stderr.
//!
//! `{"PapTeach": {"app_id": ID, "key": KEY, "in": KEY2, "kind": KIND}}`
//! finds the node the same way and pins one teaching mark of KIND
//! (`arrow`, the default, `highlight` or `steps`) to it (PAP Task 32). Before
//! the answer it prints `{"teach_node":{"id":ID,"bounds":[X,Y,W,H]}}`, the
//! node's id and screen bounds in the tree it was found in. With `wait:FILE`
//! after it, the helper keeps following the mark meanwhile.
//!
//! `{"PapUndo": {"app_id": ID, "namespace": NS, "tab": TAB,
//! "token": TOKEN}}` (`tab`, the key of the tab it was made in, may be left
//! out) takes back a change as agentd does when the student presses Undo:
//! through its computer service, with the same helper. It prints `{"kind":"app_undo","value":
//! "done"}`, or `{"kind":"error","value":WORDS}`.
//!
//! `pap-dump` sends one `PapRead` (a snapshot; SCOPE is `focused`, `all`,
//! the default, or `app:<app id>`) and prints each frame of the answer as
//! one line of `pap_schema::frame_to_json`, its string refs resolved
//! through the snapshot's own strings. With WAIT_MS the helper is
//! started first (a `PapConfig`) and the read waits that long, so apps'
//! trees can come meanwhile. `DRIVE_PAP_SITES` (a JSON object of site to
//! rights bits, `{"https://a.example": 7}`) is sent first as the sites'
//! rights a text-loop session decided (`PapSites`, Task 44a): a browser's
//! page is read by them. A named action (`PapInvoke`, `PapClick`) sends
//! them too, before it reads.
//!
//! Among the requests, with the same helper all along (`t_pap_consumer.sh`):
//! `pap-tree` reads the whole desktop as a session does (from the tree it
//! had, which the helper keeps) and prints it as `{"kind":"tree","value":
//! {"seq":N,"frames":N,"lasting":BOOL,"windows":[{"name":NAME,"hidden":BOOL,
//! "nodes":[{"name":NAME,"value":TEXT,"key":KEY}]}]}}`; `pap-frames` reads it
//! whole and prints the frames, as `pap-dump` does; `wait:FILE` waits until
//! FILE exists (for at most 60 s).
//!
//! `pap-canvas:ID` (Task 35) reads the tree as `pap-tree` does, for at most
//! 5 s, until the window keyed `window.ID` holds a canvas node, prints
//! `{"canvas_node":{"id":N,"bounds":[X,Y,W,H]}}` (or `{"canvas_node":null}`
//! when none came, and then asks nothing), then asks the helper for that
//! canvas's picture (`PapCanvas`) and prints the answer. `pap-canvas-last`
//! asks again for the last canvas found.
//!
//! `pap-canvas-loop:SECS[:GAP_MS]` (the canvas bench, PAP stage 6) asks for
//! the last canvas found again and again for SECS seconds, GAP_MS apart (0,
//! the default: back to back, so the helper's `canvas_fps` cap sets the
//! pace), and prints one line, never the pictures:
//! `{"canvas_loop":{"secs":S,"asks":N,"pictures":N,"errors":N,"ms":[...]}}`,
//! with each ask's time in ms.
//!
//! Needs the helper binary built (`cargo build -p pikko-input-helper`), found
//! beside this example's folder, or at `$PIKKO_INPUT_HELPER`.

use std::path::PathBuf;
use std::sync::Arc;

use pikko_agent::computer::consent::ScreenAccess;
use pikko_agent::computer::helper_protocol::handle;
use pikko_agent::computer::pap::undo::{AppUndo, ScreenToken};
use pikko_agent::computer::pap::{Mark, PapConfig, PapInvoke, PapRead, PapScope, PapUpdate};
use pikko_agent::computer::service::{ComputerService, HelperFactory, VisionSource};
use pikko_agent::computer::{
    Button, ChildLauncher, ComputerAction, ElementId, InputHelper, RemoteHelper, Request,
    SystemClock, Target,
};
use pikko_agent::events::EventHub;
use pikko_agent::lock::NeverLocked;
use pikko_agent::model::{VisionRoute, VisionSetupError};

fn helper_binary() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("PIKKO_INPUT_HELPER") {
        return Ok(p.into());
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    // target/<profile>/examples/drive -> target/<profile>/pikko-input-helper
    let beside = me
        .parent()
        .and_then(|d| d.parent())
        .map(|d| d.join("pikko-input-helper"));
    match beside {
        Some(p) if p.exists() => Ok(p),
        _ => Err("Build the helper first: cargo build -p pikko-input-helper".into()),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut helper_args = vec!["--fd".to_string(), "3".to_string()];
    if args.first().map(String::as_str) == Some("--fake-guard") {
        if args.len() < 2 {
            eprintln!("--fake-guard needs a file");
            return std::process::ExitCode::from(2);
        }
        helper_args.push(args.remove(0));
        helper_args.push(args.remove(0));
    }
    let pap_dump = args.first().map(String::as_str) == Some("pap-dump");
    let wait = match args.get(2).filter(|_| pap_dump).map(|w| w.parse::<u64>()) {
        Some(Ok(ms)) => Some(ms),
        None => None,
        Some(Err(_)) => {
            eprintln!("pap-dump's wait is a number of ms");
            return std::process::ExitCode::from(2);
        }
    };
    let dump = match args.first().map(String::as_str) {
        Some("pap-dump") => match scope(args.get(1).map(String::as_str)) {
            Some(s) if args.len() <= 3 => Some(s),
            _ => {
                eprintln!("pap-dump takes one scope: focused, all or app:<app id>");
                return std::process::ExitCode::from(2);
            }
        },
        _ => None,
    };
    let mut requests = Vec::new();
    for text in args.iter().filter(|_| dump.is_none()) {
        if text == "pap-tree" {
            requests.push(Req::Tree);
            continue;
        }
        if text == "pap-frames" {
            requests.push(Req::Frames);
            continue;
        }
        if let Some(app) = text.strip_prefix("pap-canvas:") {
            requests.push(Req::Canvas(Some(app.to_string())));
            continue;
        }
        if let Some(spec) = text.strip_prefix("pap-canvas-loop:") {
            let mut it = spec.splitn(2, ':').map(str::parse::<u64>);
            match (it.next(), it.next()) {
                (Some(Ok(secs)), gap) if (1..=3600).contains(&secs) => {
                    let gap_ms = match gap {
                        None => 0,
                        Some(Ok(ms)) if ms <= 60_000 => ms,
                        _ => {
                            eprintln!("pap-canvas-loop's gap is 0 to 60000 ms: {text}");
                            return std::process::ExitCode::from(2);
                        }
                    };
                    requests.push(Req::CanvasLoop { secs, gap_ms });
                    continue;
                }
                _ => {
                    eprintln!("pap-canvas-loop takes 1 to 3600 seconds: {text}");
                    return std::process::ExitCode::from(2);
                }
            }
        }
        if text == "pap-canvas-last" {
            requests.push(Req::Canvas(None));
            continue;
        }
        if let Some(file) = text.strip_prefix("wait:") {
            requests.push(Req::Wait(file.into()));
            continue;
        }
        if let Some(undo) = undo_request(text) {
            let Some(u) = undo else {
                eprintln!("Not an undo: {text}");
                return std::process::ExitCode::from(2);
            };
            requests.push(Req::Undo(u));
            continue;
        }
        if let Some(named) = named_action(text) {
            match named {
                Ok(n) => {
                    requests.push(Req::Named(n));
                    continue;
                }
                Err(e) => {
                    eprintln!("Not a named action: {text} ({e})");
                    return std::process::ExitCode::from(2);
                }
            }
        }
        match serde_json::from_str::<Request>(text) {
            Ok(r) => requests.push(Req::Plain(r)),
            Err(e) => {
                eprintln!("Not a request: {text} ({e})");
                return std::process::ExitCode::from(2);
            }
        }
    }
    let program = match helper_binary() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::from(2);
        }
    };
    let remote = Arc::new(RemoteHelper::new(Box::new(
        // As agentd: the frames on fd 4, on Linux.
        ChildLauncher::new(program)
            .with_args(helper_args)
            .with_pap_fd(cfg!(target_os = "linux")),
    )));
    if let Some(scope) = dump {
        if wait.is_some()
            && let Err(e) = remote.pap_config(Default::default()).await
        {
            eprintln!("The helper didn't start: {e}");
            return std::process::ExitCode::from(1);
        }
        if let Ok(text) = std::env::var("DRIVE_PAP_SITES") {
            let sites: std::collections::BTreeMap<String, u8> = match serde_json::from_str(&text) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("DRIVE_PAP_SITES isn't an object of site to rights: {e}");
                    return std::process::ExitCode::from(2);
                }
            };
            if let Err(e) = remote.pap_sites(sites).await {
                eprintln!("The helper didn't take the sites: {e}");
                return std::process::ExitCode::from(1);
            }
        }
        if let Some(ms) = wait {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
        return match read_frames(&remote, scope).await {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                std::process::ExitCode::from(1)
            }
        };
    }
    let mut seen = pap_tree::Mirror::new();
    // The last `PapConfig` asked for (a lesson's, say): a named action sends
    // it again before it reads, not the defaults.
    let mut config = PapConfig::default();
    let mut last_canvas: Option<u64> = None;
    for request in requests {
        let request = match request {
            Req::Plain(r) => {
                if let Request::PapConfig { config: c } = &r {
                    config = c.clone();
                }
                r
            }
            Req::Wait(file) => {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while !file.exists() {
                    if std::time::Instant::now() >= until {
                        eprintln!("{} never came", file.display());
                        return std::process::ExitCode::from(1);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                continue;
            }
            Req::Tree => match read_tree(&remote, &mut seen).await {
                Ok(line) => {
                    println!("{line}");
                    continue;
                }
                Err(e) => {
                    eprintln!("{e}");
                    return std::process::ExitCode::from(1);
                }
            },
            Req::Frames => {
                if let Err(e) = read_frames(&remote, PapScope::All).await {
                    eprintln!("{e}");
                    return std::process::ExitCode::from(1);
                }
                continue;
            }
            Req::Undo(u) => {
                println!("{}", u.ask(&remote).await);
                continue;
            }
            Req::Canvas(app) => {
                if let Some(app) = app {
                    match find_canvas(&remote, &mut seen, &app).await {
                        Ok(found) => {
                            let line = match found {
                                Some((id, b)) => serde_json::json!({
                                    "canvas_node": {"id": id, "bounds": [b.x, b.y, b.w, b.h]},
                                }),
                                None => serde_json::json!({ "canvas_node": null }),
                            };
                            println!("{line}");
                            last_canvas = found.map(|(id, _)| id);
                        }
                        Err(e) => {
                            eprintln!("{e}");
                            return std::process::ExitCode::from(1);
                        }
                    }
                }
                match last_canvas {
                    Some(node) => Request::PapCanvas { node },
                    None => continue,
                }
            }
            Req::CanvasLoop { secs, gap_ms } => {
                let Some(node) = last_canvas else {
                    eprintln!("pap-canvas-loop: no canvas found before it");
                    return std::process::ExitCode::from(1);
                };
                let (mut pictures, mut errors, mut ms) = (0u64, 0u64, Vec::new());
                let start = std::time::Instant::now();
                let until = start + std::time::Duration::from_secs(secs);
                while std::time::Instant::now() < until {
                    let t = std::time::Instant::now();
                    match remote.pap_canvas(node).await {
                        Ok(_) => pictures += 1,
                        Err(e) => {
                            errors += 1;
                            if errors == 1 {
                                eprintln!("pap-canvas-loop: {e}");
                            }
                        }
                    }
                    ms.push((t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0);
                    if gap_ms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(gap_ms)).await;
                    }
                }
                let line = serde_json::json!({"canvas_loop": {
                    "secs": (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
                    "asks": ms.len(), "pictures": pictures, "errors": errors,
                    "gap_ms": gap_ms, "ms": ms,
                }});
                println!("{line}");
                continue;
            }
            Req::Named(n) => match n.request(&remote, &config).await {
                Ok(request) => request,
                Err(e) => {
                    eprintln!("{e}");
                    return std::process::ExitCode::from(1);
                }
            },
        };
        let response = handle(&*remote, request).await;
        match serde_json::to_string(&response) {
            Ok(line) => println!("{line}"),
            Err(e) => {
                eprintln!("Couldn't print an answer: {e}");
                return std::process::ExitCode::from(1);
            }
        }
    }
    // Dropping the helper closes the pair; the child exits.
    drop(remote);
    std::process::ExitCode::SUCCESS
}

enum Req {
    Plain(Request),
    Named(Named),
    Undo(Undo),
    Tree,
    Frames,
    Wait(PathBuf),
    /// Find app ID's canvas (Some) or take the last one found (None), and
    /// ask for its picture.
    Canvas(Option<String>),
    /// Ask for the last canvas's picture for `secs`, `gap_ms` apart.
    CanvasLoop {
        secs: u64,
        gap_ms: u64,
    },
}

/// Reads the tree into `seen` until the window keyed `window.<app>` holds a
/// canvas node, for at most 5 s: its id and bounds, or None.
async fn find_canvas(
    remote: &RemoteHelper,
    seen: &mut pap_tree::Mirror,
    app: &str,
) -> Result<Option<(u64, pap_tree::RectI)>, String> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let key = format!("window.{app}");
    loop {
        read_tree(remote, seen).await?;
        let m = &*seen;
        let found = m
            .root()
            .map(|r| r.children.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|id| m.node(*id))
            .filter(|w| w.key.as_deref() == Some(key.as_str()))
            .find_map(|w| {
                let mut stack: Vec<u64> = w.children.clone();
                while let Some(n) = stack.pop().and_then(|id| m.node(id)) {
                    if n.role == pap_tree::Role::Canvas
                        && let Some(b) = n.bounds
                    {
                        return Some((n.id, b));
                    }
                    stack.extend(n.children.iter().copied());
                }
                None
            });
        if found.is_some() || std::time::Instant::now() >= until {
            return Ok(found);
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// One read into `seen`, as a session's, and the tree it left.
async fn read_tree(
    remote: &RemoteHelper,
    seen: &mut pap_tree::Mirror,
) -> Result<serde_json::Value, String> {
    let read = PapRead {
        keep: true,
        since: (!seen.is_empty()).then(|| seen.seq()),
        scope: PapScope::All,
        shape: pap_tree::Shape::default(),
    };
    let update = remote
        .pap_read(read)
        .await
        .map_err(|e| format!("The helper couldn't read the trees: {e}"))?;
    apply(seen, &update)?;
    let m = &*seen;
    let windows: Vec<_> = m
        .root()
        .map(|r| r.children.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|id| m.node(*id))
        .map(|w| {
            let mut nodes = Vec::new();
            let mut stack: Vec<u64> = w.children.iter().rev().copied().collect();
            while let Some(n) = stack.pop().and_then(|id| m.node(id)) {
                nodes.push(serde_json::json!({
                    "name": n.name, "value": n.value_text(), "key": n.key,
                }));
                stack.extend(n.children.iter().rev());
            }
            serde_json::json!({
                "name": w.name,
                "hidden": w.states.contains(pap_tree::States::HIDDEN),
                "nodes": nodes,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "kind": "tree",
        "value": {
            "seq": m.seq(),
            "frames": update.frames.len(),
            "lasting": update.lasting,
            "windows": windows,
        },
    }))
}

/// One undo of an app's change, as the history asks for it.
struct Undo {
    app_id: String,
    namespace: String,
    tab: Option<String>,
    token: String,
}

/// `{"PapUndo": {...}}`, if `text` is one; `Some(None)` when it isn't whole.
fn undo_request(text: &str) -> Option<Option<Undo>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let o = v.get("PapUndo")?;
    let str_of = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::to_string);
    Some((|| {
        Some(Undo {
            app_id: str_of("app_id")?,
            namespace: str_of("namespace")?,
            tab: str_of("tab"),
            token: str_of("token")?,
        })
    })())
}

impl Undo {
    /// What agentd's computer service makes of it, on this helper.
    async fn ask(&self, remote: &Arc<RemoteHelper>) -> serde_json::Value {
        let service = ComputerService::new(
            Arc::new(Allowed),
            Arc::new(NeverLocked),
            Arc::new(EventHub::new()),
            Arc::new(NoVision),
            Arc::new(Same(remote.clone())),
            Arc::new(SystemClock),
            std::time::Duration::from_secs(30),
        );
        let to = ScreenToken {
            app: self.app_id.clone(),
            namespace: self.namespace.clone(),
            window_key: format!("window.{}", self.app_id),
            tab: self.tab.clone(),
            token: self.token.clone().into_bytes(),
        };
        match service.undo(&to).await {
            Ok(()) => serde_json::json!({"kind": "app_undo", "value": "done"}),
            Err(e) => serde_json::json!({"kind": "error", "value": e.to_string()}),
        }
    }
}

struct Allowed;
impl ScreenAccess for Allowed {
    fn allowed(&self) -> bool {
        true
    }
    fn set(&self, _on: bool) -> std::io::Result<()> {
        Ok(())
    }
}

struct NoVision;
#[async_trait::async_trait]
impl VisionSource for NoVision {
    fn device_only(&self) -> bool {
        true
    }
    async fn cloud_route(&self) -> Result<VisionRoute, VisionSetupError> {
        Err(VisionSetupError("none here".into()))
    }
}

/// The helper already started.
struct Same(Arc<RemoteHelper>);
impl HelperFactory for Same {
    fn start(&self) -> Result<Arc<dyn InputHelper>, String> {
        Ok(self.0.clone())
    }
}

/// One named action, as `t_pap_office.sh` writes it.
struct Named {
    /// Clicked by position, not invoked.
    click: bool,
    app_id: String,
    verb: String,
    params: serde_json::Value,
    timeout_ms: u32,
    key: Option<String>,
    /// The name of the node, when it has no key.
    name: Option<String>,
    /// The key of a node around the one keyed `key`.
    within: Option<String>,
    /// Pins a teaching mark of this kind to the node instead.
    teach: Option<String>,
}

/// `{"PapInvoke": {...}}` or `{"PapClick": {...}}`, if `text` is one (see the
/// module docs).
fn named_action(text: &str) -> Option<Result<Named, String>> {
    use serde_json::Value;
    let v: Value = serde_json::from_str(text).ok()?;
    let v = v.as_object()?;
    let click = v.contains_key("PapClick");
    let teach = v.contains_key("PapTeach");
    let o = v.get(if click {
        "PapClick"
    } else if teach {
        "PapTeach"
    } else {
        "PapInvoke"
    })?;
    let str_of = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
    Some((|| {
        Ok(Named {
            click,
            app_id: str_of("app_id").ok_or("it needs an app_id")?,
            verb: match str_of("verb") {
                Some(v) => v,
                None if click => "click".into(),
                None if teach => "teach".into(),
                None => return Err("it needs a verb".into()),
            },
            params: o.get("params").cloned().unwrap_or(Value::Null),
            timeout_ms: match o.get("timeout_ms") {
                None => 2000,
                Some(t) => t
                    .as_u64()
                    .and_then(|t| u32::try_from(t).ok())
                    .ok_or("timeout_ms is a number of ms")?,
            },
            key: str_of("key"),
            name: str_of("name"),
            within: str_of("in"),
            teach: teach.then(|| str_of("kind").unwrap_or_else(|| "arrow".into())),
        })
    })())
}

impl Named {
    /// The request, on the node it names in the helper's tree now: read
    /// again every 200 ms, for at most 5 s, until it is there (an app
    /// reaches a new helper's PAP socket a moment after it starts).
    async fn request(self, remote: &RemoteHelper, config: &PapConfig) -> Result<Request, String> {
        remote
            .pap_config(config.clone())
            .await
            .map_err(|e| format!("The helper didn't start: {e}"))?;
        // A browser's page is used by the sites a session decided, as
        // pap-dump reads it (Task 45m's cc tests press on pages).
        if let Ok(text) = std::env::var("DRIVE_PAP_SITES") {
            let sites: std::collections::BTreeMap<String, u8> = serde_json::from_str(&text)
                .map_err(|e| format!("DRIVE_PAP_SITES isn't an object of site to rights: {e}"))?;
            remote
                .pap_sites(sites)
                .await
                .map_err(|e| format!("The helper didn't take the sites: {e}"))?;
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let read = PapRead {
                keep: true,
                since: None,
                scope: PapScope::All,
                shape: pap_tree::Shape::default(),
            };
            let update = remote
                .pap_read(read)
                .await
                .map_err(|e| format!("The helper couldn't read the trees: {e}"))?;
            let m = mirror_of(&update)?;
            let node = self.node_in(&m);
            if let (Some(kind), Some(n)) = (&self.teach, node.and_then(|id| m.node(id))) {
                let b = n.bounds.unwrap_or_default();
                println!(
                    "{}",
                    serde_json::json!({"teach_node": {"id": n.id, "bounds": [b.x, b.y, b.w, b.h]}})
                );
                let mark = match kind.as_str() {
                    "arrow" => Mark::Arrow { node: n.id },
                    "highlight" => Mark::Highlight { node: n.id },
                    "steps" => Mark::Steps { nodes: vec![n.id] },
                    other => return Err(format!("No teaching mark of kind {other}")),
                };
                return Ok(Request::PapTeach { marks: vec![mark] });
            }
            if let Some(n) = node.filter(|_| self.click).and_then(|id| m.node(id)) {
                eprintln!("{} is {:?} at {:?}", n.name, n.states, n.bounds);
                return Ok(Request::Perform {
                    action: ComputerAction::Click {
                        target: Target::Element(ElementId(format!("#{}", n.id))),
                        button: Button::Left,
                        count: 1,
                    },
                    pap_seq: Some(m.seq()),
                });
            }
            if let Some(node) = node {
                // Judged as agentd judges it: the same node, verb and risk.
                let act = ComputerAction::Act {
                    node: format!("#{node}"),
                    action: self.verb.clone(),
                    params: self.params.clone(),
                    wait_for: None,
                };
                let refs = pap_tree::Refs::new(&m);
                let never_show = pikko_agent::computer::NeverShow::default();
                let plan = pikko_agent::computer::rules::plan_pap(&act, &m, &refs, &never_show)
                    .map_err(|v| format!("Not done: {v:?}"))?;
                let invoke = PapInvoke {
                    node: plan.node,
                    action: plan.verb,
                    params: plan.params,
                    change_id: uuid::Uuid::new_v4(),
                    pap_seq: m.seq(),
                    risk: plan.risk,
                    wait_for: None,
                    timeout_ms: self.timeout_ms,
                    press_unchecked: false,
                };
                return Ok(Request::PapInvoke { invoke });
            }
            if std::time::Instant::now() >= until {
                return Err(format!(
                    "No {} window with {} in the tree",
                    self.app_id,
                    self.key.as_deref().unwrap_or(&self.verb)
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }

    /// The node keyed `key` in the app's window (under the node keyed
    /// `within`, if one is named), or the window when it offers `verb`.
    fn node_in(&self, m: &pap_tree::Mirror) -> Option<u64> {
        let window_key = format!("window.{}", self.app_id);
        let window = m.iter().find(|n| n.key.as_deref() == Some(&window_key))?;
        if let (None, Some(name)) = (&self.key, &self.name) {
            return named_under(m, window, name).map(|n| n.id);
        }
        match &self.key {
            Some(k) => {
                // Under that window only.
                let top = match &self.within {
                    Some(w) => under(m, window, w)?,
                    None => window,
                };
                under(m, top, k).map(|n| n.id)
            }
            None => window
                .actions
                .iter()
                .filter_map(|i| m.action(*i))
                .any(|a| a.id == self.verb)
                .then_some(window.id),
        }
    }
}

/// A node named `name` under `top`: one with actions if there is one (a
/// button, not the label inside it).
fn named_under<'a>(
    m: &'a pap_tree::Mirror,
    top: &pap_tree::Node,
    name: &str,
) -> Option<&'a pap_tree::Node> {
    let mut stack = top.children.clone();
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<&pap_tree::Node> = Vec::new();
    while let Some(id) = stack.pop() {
        let Some(n) = m.node(id).filter(|_| seen.insert(id)) else {
            continue;
        };
        if n.name == name {
            found.push(n);
        }
        stack.extend(n.children.iter().copied());
    }
    found
        .iter()
        .find(|n| !n.actions.is_empty())
        .or(found.first())
        .copied()
}

/// The node keyed `key` under `top`.
fn under<'a>(
    m: &'a pap_tree::Mirror,
    top: &pap_tree::Node,
    key: &str,
) -> Option<&'a pap_tree::Node> {
    let mut stack = top.children.clone();
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = stack.pop() {
        let Some(n) = m.node(id).filter(|_| seen.insert(id)) else {
            continue;
        };
        if n.key.as_deref() == Some(key) {
            return Some(n);
        }
        stack.extend(n.children.iter().copied());
    }
    None
}

/// One answer's tree.
fn mirror_of(update: &PapUpdate) -> Result<pap_tree::Mirror, String> {
    let mut m = pap_tree::Mirror::new();
    apply(&mut m, update)?;
    Ok(m)
}

/// One answer's frames, onto `m` (as `PapUpdate::apply_to`, saying what is
/// wrong).
fn apply(m: &mut pap_tree::Mirror, update: &PapUpdate) -> Result<(), String> {
    if !update.lasting {
        m.clear_strings();
    }
    for bytes in &update.frames {
        let f = pap_schema::decode_frame(bytes, usize::MAX)
            .map_err(|e| format!("The helper sent a frame I can't read: {e}"))?;
        m.apply(&f)
            .map_err(|e| format!("The helper sent a tree I can't read: {e:?}"))?;
    }
    Ok(())
}

fn scope(arg: Option<&str>) -> Option<PapScope> {
    match arg {
        None | Some("all") => Some(PapScope::All),
        Some("focused") => Some(PapScope::Focused),
        Some(a) => a
            .strip_prefix("app:")
            .filter(|id| !id.is_empty())
            .map(|id| PapScope::App(id.to_string())),
    }
}

/// One read of everything in `scope`, each frame printed as one JSON line.
/// The answer is a whole snapshot: its table starts empty (on fd 4 too) and
/// each frame's new strings are added as it is read.
async fn read_frames(remote: &RemoteHelper, scope: PapScope) -> Result<(), String> {
    use pap_schema::{Body, StringTable, decode_frame, frame_to_json};
    let read = PapRead {
        keep: true,
        since: None,
        scope,
        shape: pap_tree::Shape::default(),
    };
    let update = remote
        .pap_read(read)
        .await
        .map_err(|e| format!("The helper couldn't read the trees: {e}"))?;
    let mut strings = StringTable::default();
    for bytes in &update.frames {
        let frame = decode_frame(bytes, usize::MAX)
            .map_err(|e| format!("The helper sent a frame I can't read: {e}"))?;
        let new = match &frame.body {
            Body::Snapshot(s) => s.new_strings.as_slice(),
            Body::Diff(d) => d.new_strings.as_slice(),
            _ => &[],
        };
        strings
            .extend(new)
            .map_err(|e| format!("The helper sent strings I can't read: {e}"))?;
        println!("{}", frame_to_json(&frame, &strings));
    }
    Ok(())
}
