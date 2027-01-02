//! `Invoke`: an app asks for one of a few tools. Same executor, same approvals.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use async_trait::async_trait;
use pikko_agent::ipc::{Request, Response};
use pikko_agent::lock::NeverLocked;
use pikko_agent::model::{ChatClient, ModelChooser, ModelError, Msg, Reply, SpendTracker};
use pikko_agent::secrets::MemoryStore;
use pikko_agent::service::{INVOCABLE, Service};
use pikko_agent::tool::*;
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use uuid::Uuid;

/// A tool that counts how often it really ran and says so in its result.
/// It is irreversible, so it always asks first and needs no restore point.
struct Fake {
    name: &'static str,
    ran: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for Fake {
    fn name(&self) -> &'static str {
        self.name
    }
    fn action(&self) -> &'static str {
        match self.name {
            "audio.set_volume" => "audio.volume",
            other => other,
        }
    }
    fn schema(&self) -> Value {
        json!({"type": "object"})
    }
    fn irreversible(&self) -> bool {
        self.name != "audio.set_volume"
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: self.action().into(),
            summary: format!("Run {}", self.name),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        self.ran.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: "done".into(),
            result: Some(json!({"ran": self.name, "args": args})),
        })
    }
}

struct Silent;

#[async_trait]
impl ChatClient for Silent {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text("hi".into()))
    }
}

const NAMES: &[&str] = &[
    "docs.create",
    "docs.rewrite",
    "apps.install",
    "apps.uninstall",
    "apps.update",
    "apps.remove_made",
    "storage.delete",
    "storage.cleanup",
    "audio.set_volume",
    "docs.export",
    "music.play_mix",
    "clock.set",
    "clock.stop",
    "clock.cancel",
    "clock.snooze",
    "clock.turn_off",
    "clock.list",
];

fn service(ran: &Arc<AtomicUsize>, tmp: &std::path::Path) -> Service {
    let mut reg = Registry::new();
    for name in NAMES {
        reg.register(Box::new(Fake {
            name,
            ran: ran.clone(),
        }));
    }
    let undo = FallbackUndo::new(tmp.join("staging"));
    Service::new(
        Executor::new(Policy::defaults(), reg, Box::new(undo)),
        ModelChooser::new(
            Arc::new(Silent),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(NeverLocked),
    )
}

fn invoke(tool: &str) -> Request {
    Request::Invoke {
        tool: tool.into(),
        args: json!({"name": "Notes"}),
    }
}

#[test]
fn the_list_is_exactly_what_the_plan_says() {
    assert_eq!(
        INVOCABLE,
        &[
            "docs.create",
            "docs.rewrite",
            "apps.install",
            "apps.uninstall",
            "apps.update",
            "apps.remove_made"
        ]
    );
}

#[tokio::test]
async fn invoke_refuses_tools_not_on_the_list() {
    let tmp = tempfile::tempdir().unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(&ran, tmp.path());
    for tool in [
        "storage.delete",
        "storage.cleanup",
        "audio.set_volume",
        "docs.export",
        "music.play_mix",
        "clock.set",
        "clock.stop",
        "clock.cancel",
        "clock.snooze",
        "clock.turn_off",
        "clock.list",
    ] {
        match svc.handle(invoke(tool)).await {
            Response::Refused { message, .. } => assert_eq!(
                message, "That isn't something an app can ask for.",
                "{tool}"
            ),
            other => panic!("{tool}: {other:?}"),
        }
    }
    assert_eq!(ran.load(SeqCst), 0, "nothing ran");
    assert_eq!(svc.executor.pending_count(), 0, "nothing is waiting either");
}

#[tokio::test]
async fn invoke_goes_through_approval() {
    let tmp = tempfile::tempdir().unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(&ran, tmp.path());
    let Response::NeedsApproval { id, summary, .. } = svc.handle(invoke("apps.install")).await
    else {
        panic!("expected an approval")
    };
    assert_eq!(summary, "Run apps.install");
    assert_eq!(ran.load(SeqCst), 0, "not run before the yes");
    match svc.handle(Request::Approve { id }).await {
        Response::Done { result, .. } => {
            assert_eq!(result.unwrap()["ran"], "apps.install");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(ran.load(SeqCst), 1);
    // A second yes can never run it again.
    assert!(matches!(
        svc.handle(Request::Approve { id }).await,
        Response::Error { .. }
    ));
    assert_eq!(ran.load(SeqCst), 1);
    // It is in the history, like any other action.
    assert_eq!(svc.executor.history().len(), 1);
}

#[tokio::test]
async fn invoke_of_unknown_tool_is_plain_words() {
    let tmp = tempfile::tempdir().unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    // Not on the list at all.
    let svc = service(&ran, tmp.path());
    match svc.handle(invoke("made.up_thing")).await {
        Response::Refused { message, .. } => {
            assert_eq!(message, "That isn't something an app can ask for.");
            assert!(!message.contains("made.up_thing"));
        }
        other => panic!("{other:?}"),
    }
    // On the list, but this computer has no such tool.
    let empty = Service::new(
        Executor::new(
            Policy::defaults(),
            Registry::new(),
            Box::new(FallbackUndo::new(tmp.path().join("s"))),
        ),
        ModelChooser::new(
            Arc::new(Silent),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(NeverLocked),
    );
    match empty.handle(invoke("docs.create")).await {
        Response::Refused { message, .. } => assert_eq!(message, "I don't know how to do that."),
        other => panic!("{other:?}"),
    }
}

// --- approvals belong to agentd, not to a connection --------------------------

async fn serve(svc: Arc<Service>, listener: UnixListener) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let svc = svc.clone();
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let resp = match serde_json::from_str::<Request>(&line) {
                    Ok(req) => svc.handle(req).await,
                    Err(_) => Response::Error {
                        message: "I didn't understand that request.".into(),
                    },
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                if write.write_all(out.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
    }
}

struct Client(BufReader<UnixStream>);

impl Client {
    async fn connect(path: &std::path::Path) -> Client {
        Client(BufReader::new(UnixStream::connect(path).await.unwrap()))
    }
    async fn call(&mut self, req: &Request) -> Response {
        let mut line = serde_json::to_string(req).unwrap();
        line.push('\n');
        self.0.get_mut().write_all(line.as_bytes()).await.unwrap();
        let mut reply = String::new();
        self.0.read_line(&mut reply).await.unwrap();
        serde_json::from_str(reply.trim()).unwrap()
    }
}

async fn two_connections(
    tmp: &std::path::Path,
    ran: &Arc<AtomicUsize>,
) -> (Arc<Service>, Client, Client) {
    let svc = Arc::new(service(ran, tmp));
    let sock = tmp.join("agentd.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(serve(svc.clone(), listener));
    let a = Client::connect(&sock).await;
    let b = Client::connect(&sock).await;
    (svc, a, b)
}

#[tokio::test]
async fn approval_raised_on_one_connection_is_approved_on_another() {
    let tmp = tempfile::tempdir().unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let (_svc, mut a, mut b) = two_connections(tmp.path(), &ran).await;
    // The app (A) asks; the shell (B) answers.
    let Response::NeedsApproval { id, .. } = a.call(&invoke("apps.install")).await else {
        panic!("expected an approval")
    };
    assert_eq!(ran.load(SeqCst), 0);
    match b.call(&Request::Approve { id }).await {
        Response::Done { result, .. } => assert_eq!(result.unwrap()["ran"], "apps.install"),
        other => panic!("{other:?}"),
    }
    assert_eq!(ran.load(SeqCst), 1, "the tool ran once");
    // Neither connection can run it a second time.
    assert!(matches!(
        a.call(&Request::Approve { id }).await,
        Response::Error { .. }
    ));
    assert!(matches!(
        b.call(&Request::Approve { id }).await,
        Response::Error { .. }
    ));
    assert_eq!(ran.load(SeqCst), 1);
}

#[tokio::test]
async fn decline_on_another_connection_clears_it() {
    let tmp = tempfile::tempdir().unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let (svc, mut a, mut b) = two_connections(tmp.path(), &ran).await;
    let Response::NeedsApproval { id, .. } = a.call(&invoke("apps.uninstall")).await else {
        panic!("expected an approval")
    };
    assert_eq!(svc.executor.pending_count(), 1);
    assert!(matches!(
        b.call(&Request::Decline { id }).await,
        Response::Done { .. }
    ));
    assert_eq!(svc.executor.pending_count(), 0);
    // Nothing is left to approve, from either connection.
    assert!(matches!(
        a.call(&Request::Approve { id }).await,
        Response::Error { .. }
    ));
    assert_eq!(ran.load(SeqCst), 0);
    let _ = Uuid::nil();
}
