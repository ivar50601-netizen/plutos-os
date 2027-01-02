use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use async_trait::async_trait;
use pikko_agent::ipc::{Request, Response};
use pikko_agent::model::{ChatClient, ModelChooser, ModelError, Msg, Reply, SpendTracker};
use pikko_agent::secrets::MemoryStore;
use pikko_agent::service::Service;
use pikko_agent::tool::*;
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy};
use serde_json::{Value, json};

struct ScriptedModel(Vec<ToolCall>);

#[async_trait]
impl ChatClient for ScriptedModel {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::ToolCalls(self.0.clone()))
    }
}

struct Tool1 {
    name: &'static str,
    action: &'static str,
    reads: bool,
    ran: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for Tool1 {
    fn name(&self) -> &'static str {
        self.name
    }
    fn action(&self) -> &'static str {
        self.action
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn reads_untrusted(&self) -> bool {
        self.reads
    }
    async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
        Ok(ActionPlan {
            action: self.action.into(),
            summary: format!("Run {}", self.name),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
        self.ran.fetch_add(1, SeqCst);
        Ok(Outcome::Done {
            message: format!("did {}", self.name),
            result: None,
        })
    }
}

fn service(calls: Vec<ToolCall>, ran: &Arc<AtomicUsize>) -> Service {
    let mut reg = Registry::new();
    for (name, action, reads) in [
        ("page.read", "display.read", true),
        ("audio.set_volume", "audio.volume", false),
        ("audio.mute", "audio.volume", false),
    ] {
        reg.register(Box::new(Tool1 {
            name,
            action,
            reads,
            ran: ran.clone(),
        }));
    }
    let undo = FallbackUndo::new("/tmp/pikko-service-test".into());
    Service::new(
        Executor::new(Policy::defaults(), reg, Box::new(undo)),
        ModelChooser::new(
            Arc::new(ScriptedModel(calls)),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(pikko_agent::lock::NeverLocked),
    )
}

fn call(tool: &str) -> ToolCall {
    ToolCall {
        tool: tool.into(),
        args: json!({"percent": 10}),
    }
}

#[tokio::test]
async fn a_call_after_reading_untrusted_content_needs_approval() {
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(vec![call("page.read"), call("audio.set_volume")], &ran);
    let resp = svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await;
    assert!(matches!(resp, Response::NeedsApproval { .. }), "{resp:?}");
    assert_eq!(ran.load(SeqCst), 1, "only the page read ran");
}

#[tokio::test]
async fn without_a_reading_tool_the_same_call_runs_directly() {
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(vec![call("audio.set_volume")], &ran);
    let resp = svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await;
    assert!(matches!(resp, Response::Done { .. }), "{resp:?}");
}

#[tokio::test]
async fn calls_after_one_that_needs_approval_are_reported_not_dropped() {
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(
        vec![
            call("page.read"),
            call("audio.set_volume"),
            call("audio.mute"),
        ],
        &ran,
    );
    match svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await
    {
        Response::NeedsApproval { not_run, .. } => {
            assert_eq!(not_run, vec!["audio.mute".to_string()]);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn device_only_can_be_switched_over_the_socket() {
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(vec![], &ran);
    assert!(!svc.chooser.is_device_only());
    let resp = svc.handle(Request::SetDeviceOnly { on: true }).await;
    assert!(matches!(resp, Response::Done { .. }));
    assert!(svc.chooser.is_device_only());
    svc.handle(Request::SetDeviceOnly { on: false }).await;
    assert!(!svc.chooser.is_device_only());
}

#[test]
fn new_requests_round_trip() {
    for r in [Request::EmptyStaging, Request::SetDeviceOnly { on: true }] {
        let line = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), r);
    }
}

#[tokio::test]
async fn safe_mode_is_only_cleared_by_the_users_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("policy.toml");
    std::fs::write(&path, "not [valid").unwrap();
    let (policy, notice) = pikko_agent::tier::load_policy(&path);
    assert!(notice.is_some());
    let ran = Arc::new(AtomicUsize::new(0));
    let mut svc = service(vec![], &ran);
    svc.executor = {
        let mut reg = Registry::new();
        reg.register(Box::new(Tool1 {
            name: "audio.set_volume",
            action: "audio.volume",
            reads: false,
            ran: ran.clone(),
        }));
        Executor::new(
            policy,
            reg,
            Box::new(FallbackUndo::new(dir.path().join("staging"))),
        )
    };
    svc.policy_path = Some(path.clone());
    let ask = || Request::Ask {
        text: "set volume to 30%".into(),
        stream: false,
        accept: vec![],
    };
    assert!(matches!(
        svc.handle(ask()).await,
        Response::NeedsApproval { .. }
    ));
    // Changing a setting does not end safe mode.
    svc.handle(Request::SetTier {
        action: "audio.volume".into(),
        tier: pikko_agent::Tier::JustDoesIt,
    })
    .await;
    assert!(matches!(
        svc.handle(ask()).await,
        Response::NeedsApproval { .. }
    ));
    // Confirming does, and it is saved.
    assert!(matches!(
        svc.handle(Request::ClearSafeMode).await,
        Response::Done { .. }
    ));
    assert!(matches!(svc.handle(ask()).await, Response::Done { .. }));
    assert!(!pikko_agent::tier::load_policy(&path).0.is_safe_mode());
}

#[tokio::test]
async fn device_only_survives_a_restart() {
    use pikko_agent::service::load_device_only;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("device_only");
    assert!(!load_device_only(&file));

    let ran = Arc::new(AtomicUsize::new(0));
    let mut svc = service(vec![], &ran);
    svc.device_only_path = Some(file.clone());
    svc.handle(Request::SetDeviceOnly { on: true }).await;

    // A new process: everything is rebuilt from disk.
    let cloud = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&cloud)
        .await;
    let store = MemoryStore::default();
    pikko_agent::secrets::SecretStore::set(&store, pikko_agent::model::OPENROUTER_KEY, "k")
        .unwrap();
    let mut reborn = service(vec![], &ran);
    reborn.chooser = ModelChooser::new(
        Arc::new(ScriptedModel(vec![])),
        format!("{}/v1", cloud.uri()),
        "m".into(),
        Arc::new(store),
        Arc::new(SpendTracker::new(5.0)),
    )
    .into();
    reborn.chooser.set_device_only(load_device_only(&file));
    assert!(reborn.chooser.is_device_only());
    let resp = reborn
        .handle(Request::Ask {
            text: "make 3 slides about my bakery".into(),
            stream: false,
            accept: vec![],
        })
        .await;
    assert!(!matches!(resp, Response::Error { .. }), "{resp:?}");

    // Turning it off is remembered too.
    svc.handle(Request::SetDeviceOnly { on: false }).await;
    assert!(!load_device_only(&file));
}

#[tokio::test]
async fn at_most_five_calls_run_per_reply_and_the_rest_are_reported() {
    let ran = Arc::new(AtomicUsize::new(0));
    let calls: Vec<ToolCall> = (0..7).map(|_| call("audio.set_volume")).collect();
    let svc = service(calls, &ran);
    match svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await
    {
        Response::Done { message, .. } => {
            assert!(message.to_lowercase().contains("not run"), "{message}");
            assert!(message.contains('2'), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(ran.load(SeqCst), 5);
}

#[tokio::test]
async fn a_garbled_device_only_file_fails_closed() {
    use pikko_agent::service::load_device_only;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("device_only");
    assert!(!load_device_only(&file), "no file means the default (off)");
    std::fs::write(&file, "off\n").unwrap();
    assert!(!load_device_only(&file), "a clear off is respected");
    for junk in [&b"\xff\xfe\x00"[..], b"maybe", b"", b"onn"] {
        std::fs::write(&file, junk).unwrap();
        assert!(load_device_only(&file), "{junk:?} must mean on");
    }
    // A path that can't be read as a file at all is also treated as on.
    assert!(load_device_only(dir.path()));

    std::fs::write(&file, b"\xff\xfe").unwrap();
    let cloud = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&cloud)
        .await;
    let store = MemoryStore::default();
    pikko_agent::secrets::SecretStore::set(&store, pikko_agent::model::OPENROUTER_KEY, "k")
        .unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let mut svc = service(vec![], &ran);
    svc.chooser = ModelChooser::new(
        Arc::new(ScriptedModel(vec![])),
        format!("{}/v1", cloud.uri()),
        "m".into(),
        Arc::new(store),
        Arc::new(SpendTracker::new(5.0)),
    )
    .into();
    svc.chooser.set_device_only(load_device_only(&file));
    svc.handle(Request::Ask {
        text: "make 3 slides about my bakery".into(),
        stream: false,
        accept: vec![],
    })
    .await;
}

#[tokio::test]
async fn over_cap_calls_are_reported_even_when_approval_ends_the_loop() {
    let ran = Arc::new(AtomicUsize::new(0));
    let mut calls = vec![call("page.read")];
    calls.extend((0..6).map(|_| call("audio.set_volume")));
    let svc = service(calls, &ran);
    match svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await
    {
        Response::NeedsApproval { not_run, .. } => {
            // 7 calls: 5 considered, 1 asked about, 4 held back + 2 over the cap... all 5 others listed.
            assert_eq!(not_run.len(), 5, "{not_run:?}");
        }
        other => panic!("{other:?}"),
    }
}

// --------------------------------------------- where it ran, streaming, undo by id

use pikko_agent::ipc::{ChangeKind, Where};
use pikko_agent::platform::Platform;
use pikko_agent::undo::{CommandRunner, FakeRunner};
use std::sync::Mutex;

struct TextModel(&'static str);

#[async_trait]
impl ChatClient for TextModel {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text(self.0.into()))
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    home: std::path::PathBuf,
    staging: std::path::PathBuf,
    runner: FakeRunner,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    let old = home.join("Downloads/old.deb");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, b"deb-bytes").unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400))
        .unwrap();
    Env {
        _tmp: tmp,
        home,
        staging: base.join("staging"),
        runner: FakeRunner::new("fake,backlight,500,50%,1000"),
    }
}

/// The real tools on a pretend system, with a model that answers `local`.
fn real_service(e: &Env, policy: Policy, local: Arc<dyn ChatClient>) -> Service {
    let runner: Arc<dyn CommandRunner> = Arc::new(e.runner.clone());
    let reg = pikko_agent::tools::registry_for(
        Platform::Linux,
        runner.clone(),
        e.staging.clone(),
        Some(e.home.clone()),
    );
    let undo = FallbackUndo::new(e.staging.clone())
        .with_platform(Platform::Linux)
        .with_runner(runner)
        .with_file_roots(pikko_agent::tools::storage::cleanup_roots_for(
            Platform::Linux,
            &e.home,
        ));
    Service::new(
        Executor::new(policy, reg, Box::new(undo)),
        ModelChooser::new(
            local,
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(pikko_agent::lock::NeverLocked),
    )
}

/// Runs a request and returns (progress events, final reply).
async fn run(svc: &Service, req: Request) -> (Vec<Response>, Response) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let progress = move |r: Response| sink.lock().unwrap().push(r);
    let resp = svc.handle_with(req, &progress).await;
    let events = seen.lock().unwrap().clone();
    (events, resp)
}

fn ask(text: &str, stream: bool) -> Request {
    Request::Ask {
        text: text.into(),
        stream,
        accept: vec![],
    }
}

const CLOUD_ASK: &str = "make 3 slides about my bakery";

#[tokio::test]
async fn direct_route_reply_is_on_device() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    match svc.handle(ask("brightness up", false)).await {
        Response::Done {
            message,
            place,
            change_id,
            result: None,
        } => {
            assert!(message.contains("brightness"), "{message}");
            assert_eq!(place, Some(Where::Device));
            assert!(change_id.is_some(), "a simple setting change can be undone");
        }
        other => panic!("{other:?}"),
    }
    // A cleanup asked for directly also says it runs here, with its button label.
    match svc.handle(ask("free up space", false)).await {
        Response::NeedsApproval {
            place,
            approve_label,
            ..
        } => {
            assert_eq!(place, Some(Where::Device));
            assert!(approve_label.unwrap().starts_with("Free up "));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn stream_emits_thinking_then_route() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let svc =
        svc.edit_chooser(|c| c.with_cloud_client(Arc::new(TextModel("(pretend cloud reply)"))));
    let (events, resp) = run(&svc, ask(CLOUD_ASK, true)).await;
    assert_eq!(
        events,
        vec![
            Response::Working { place: None },
            Response::Working {
                place: Some(Where::Cloud)
            }
        ]
    );
    match resp {
        Response::Done { message, place, .. } => {
            assert_eq!(message, "(pretend cloud reply)");
            assert_eq!(place, Some(Where::Cloud));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn cloud_fallback_reports_device() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let cloud = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&cloud)
        .await;
    let store = MemoryStore::default();
    pikko_agent::secrets::SecretStore::set(&store, pikko_agent::model::OPENROUTER_KEY, "k")
        .unwrap();
    let e = env();
    let mut svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    svc.chooser = ModelChooser::new(
        Arc::new(TextModel("from this device")),
        format!("{}/v1", cloud.uri()),
        "m".into(),
        Arc::new(store),
        Arc::new(SpendTracker::new(5.0)),
    )
    .into();
    let (events, resp) = run(&svc, ask(CLOUD_ASK, true)).await;
    assert_eq!(
        events,
        vec![
            Response::Working { place: None },
            Response::Working {
                place: Some(Where::Cloud)
            },
            Response::Working {
                place: Some(Where::Device)
            },
        ]
    );
    match resp {
        Response::Done { message, place, .. } => {
            assert!(message.contains("from this device"), "{message}");
            assert_eq!(place, Some(Where::Device));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn without_stream_nothing_but_the_reply_is_sent() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let svc = svc.edit_chooser(|c| c.with_cloud_client(Arc::new(TextModel("cloud"))));
    for text in [CLOUD_ASK, "brightness up", "hello"] {
        let (events, resp) = run(&svc, ask(text, false)).await;
        assert!(events.is_empty(), "{text}: {events:?}");
        assert!(matches!(resp, Response::Done { .. }), "{resp:?}");
    }
}

#[tokio::test]
async fn a_local_answer_is_on_device_and_streams_device() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("hi there")));
    let (events, resp) = run(&svc, ask("hello", true)).await;
    assert_eq!(
        events,
        vec![
            Response::Working { place: None },
            Response::Working {
                place: Some(Where::Device)
            }
        ]
    );
    assert!(
        matches!(
            resp,
            Response::Done {
                place: Some(Where::Device),
                ..
            }
        ),
        "{resp:?}"
    );
}

#[tokio::test]
async fn tools_run_after_a_cloud_answer_report_cloud() {
    // The cloud chose the action and this device ran it: the reply used both,
    // so it says cloud.
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(vec![], &ran);
    let svc = svc.edit_chooser(|c| {
        c.with_cloud_client(Arc::new(ScriptedModel(vec![call("audio.set_volume")])))
    });
    let resp = svc.handle(ask(CLOUD_ASK, false)).await;
    assert!(
        matches!(
            resp,
            Response::Done {
                place: Some(Where::Cloud),
                ..
            }
        ),
        "{resp:?}"
    );
    assert_eq!(ran.load(SeqCst), 1);
}

#[tokio::test]
async fn targeted_undo_puts_back_that_change_once() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let id = match svc.handle(ask("free up space", false)).await {
        Response::NeedsApproval { id, .. } => id,
        other => panic!("{other:?}"),
    };
    let change_id = match svc.handle(Request::Approve { id }).await {
        Response::Done { change_id, .. } => change_id.expect("approved change has an id"),
        other => panic!("{other:?}"),
    };
    let old = e.home.join("Downloads/old.deb");
    assert!(!old.exists());
    match svc
        .handle(Request::Undo {
            change_id: Some(change_id),
        })
        .await
    {
        Response::Done { message, .. } => assert!(message.starts_with("Put back"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(old.exists());
    match svc
        .handle(Request::Undo {
            change_id: Some(change_id),
        })
        .await
    {
        Response::Error { message } => assert_eq!(message, "That was already put back."),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn targeted_undo_of_an_unknown_change_undoes_nothing() {
    let e = env();
    let mut policy = Policy::defaults();
    policy
        .set("display.brightness", pikko_agent::Tier::AsksFirst)
        .unwrap();
    let svc = real_service(&e, policy, Arc::new(TextModel("local")));
    let id = match svc.handle(ask("set brightness to 80", false)).await {
        Response::NeedsApproval { id, .. } => id,
        other => panic!("{other:?}"),
    };
    svc.handle(Request::Approve { id }).await;
    let before = e.runner.calls().len();
    match svc
        .handle(Request::Undo {
            change_id: Some(uuid::Uuid::new_v4()),
        })
        .await
    {
        Response::Error { message } => {
            assert_eq!(message, "That change can't be put back any more.")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        e.runner.calls().len(),
        before,
        "nothing was run, so nothing was put back"
    );
    // The untargeted form still undoes the latest change.
    match svc.handle(Request::Undo { change_id: None }).await {
        Response::Done { message, .. } => assert!(message.contains("brightness"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn history_items_carry_their_kind() {
    let e = env();
    let mut policy = Policy::defaults();
    policy
        .set("display.brightness", pikko_agent::Tier::AsksFirst)
        .unwrap();
    let svc = real_service(&e, policy, Arc::new(TextModel("local")));
    let approve = |text: &'static str| {
        let svc = &svc;
        async move {
            match svc.handle(ask(text, false)).await {
                Response::NeedsApproval { id, .. } => svc.handle(Request::Approve { id }).await,
                other => panic!("{text}: {other:?}"),
            }
        }
    };
    approve("set brightness to 80").await; // a remembered setting
    approve("free up space").await; // files moved to the safe folder
    // A setting whose previous value can't be read here, so nothing to undo with.
    svc.handle(ask("set volume to 30", false)).await;
    match svc.handle(Request::EmptyStaging).await {
        Response::NeedsApproval { id, .. } => {
            svc.handle(Request::Approve { id }).await;
        }
        other => panic!("{other:?}"),
    }
    let items = match svc.handle(Request::History).await {
        Response::History(items) => items,
        other => panic!("{other:?}"),
    };
    let kinds: Vec<_> = items.iter().map(|i| i.kind).collect();
    assert_eq!(
        kinds,
        vec![
            Some(ChangeKind::Setting),
            Some(ChangeKind::Files),
            Some(ChangeKind::Setting),
            Some(ChangeKind::System),
        ],
        "{items:?}"
    );
    // Only changes that can be put back offer an id to put them back with.
    assert!(items[0].change_id.is_some() && items[0].undoable);
    assert!(items[2].change_id.is_none() && !items[2].undoable);
}

#[tokio::test]
async fn brightness_up_is_put_back_by_its_change_id() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let change_id = match svc.handle(ask("brightness up", false)).await {
        Response::Done { change_id, .. } => change_id.unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        e.runner.calls().last().unwrap(),
        &vec!["brightnessctl", "set", "60%"]
    );
    assert!(matches!(
        svc.handle(Request::Undo {
            change_id: Some(change_id)
        })
        .await,
        Response::Done { .. }
    ));
    assert_eq!(
        e.runner.calls().last().unwrap(),
        &vec!["brightnessctl", "set", "50%"]
    );
}

#[tokio::test]
async fn unreadable_previous_value_still_changes_without_undo() {
    // The pretend system answers every question in the brightness format, so
    // the current volume can't be read.
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    match svc.handle(ask("set volume to 30", false)).await {
        Response::Done {
            message, change_id, ..
        } => {
            assert!(message.contains("30%"), "{message}");
            assert_eq!(change_id, None);
        }
        other => panic!("{other:?}"),
    }
    assert!(
        e.runner
            .calls()
            .iter()
            .any(|c| c.first().map(String::as_str) == Some("wpctl")
                && c.get(1).map(String::as_str) == Some("set-volume")),
        "the change still happened: {:?}",
        e.runner.calls()
    );
    // And plain undo doesn't pretend to put it back.
    assert!(matches!(
        svc.handle(Request::Undo { change_id: None }).await,
        Response::Error { .. }
    ));
}

/// A model that asks for these tool calls.
fn calls_model(calls: Vec<ToolCall>) -> Arc<dyn ChatClient> {
    Arc::new(ScriptedModel(calls))
}

#[tokio::test]
async fn undoing_an_older_setting_change_also_puts_back_newer_ones() {
    let e = env(); // brightness reads as 50%
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let change = |text: &'static str| {
        let svc = &svc;
        async move {
            match svc.handle(ask(text, false)).await {
                Response::Done { change_id, .. } => change_id.unwrap(),
                other => panic!("{other:?}"),
            }
        }
    };
    let a = change("set brightness to 60").await; // 50 -> 60
    let b = change("set brightness to 70").await; // 60 -> 70 (the fake still reads 50)
    assert!(matches!(
        svc.handle(Request::Undo { change_id: Some(a) }).await,
        Response::Done { .. }
    ));
    assert_eq!(
        e.runner.calls().last().unwrap(),
        &vec!["brightnessctl", "set", "50%"]
    );
    let runs = e.runner.calls().len();
    match svc.handle(Request::Undo { change_id: Some(b) }).await {
        Response::Error { message } => assert_eq!(message, "That was already put back."),
        other => panic!("{other:?}"),
    }
    match svc.handle(Request::Undo { change_id: None }).await {
        Response::Error { message } => assert_eq!(message, "There's nothing to put back."),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        e.runner.calls().len(),
        runs,
        "nothing ran after the first undo"
    );
}

#[tokio::test]
async fn a_reply_offers_a_change_id_only_when_every_change_has_one() {
    let e = env();
    let brightness = ToolCall {
        tool: "display.set_brightness".into(),
        args: json!({"percent": 70}),
    };
    let volume = ToolCall {
        tool: "audio.set_volume".into(),
        args: json!({"percent": 30}),
    }; // can't be read here
    let svc = real_service(
        &e,
        Policy::defaults(),
        calls_model(vec![brightness.clone()]),
    );
    assert!(matches!(
        svc.handle(ask("hello", false)).await,
        Response::Done {
            change_id: Some(_),
            ..
        }
    ));
    let svc = real_service(
        &e,
        Policy::defaults(),
        calls_model(vec![brightness, volume]),
    );
    match svc.handle(ask("hello", false)).await {
        Response::Done {
            change_id, message, ..
        } => {
            assert_eq!(change_id, None, "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_direct_ask_streams_only_working_then_the_reply() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let (events, resp) = run(&svc, ask("brightness up", true)).await;
    assert_eq!(events, vec![Response::Working { place: None }]);
    assert!(
        matches!(
            resp,
            Response::Done {
                place: Some(Where::Device),
                ..
            }
        ),
        "{resp:?}"
    );
}

#[tokio::test]
async fn history_keeps_the_id_of_a_change_already_put_back() {
    let e = env();
    let svc = real_service(&e, Policy::defaults(), Arc::new(TextModel("local")));
    let id = match svc.handle(ask("brightness up", false)).await {
        Response::Done { change_id, .. } => change_id.unwrap(),
        other => panic!("{other:?}"),
    };
    svc.handle(Request::Undo {
        change_id: Some(id),
    })
    .await;
    match svc.handle(Request::History).await {
        Response::History(items) => {
            assert_eq!(items[0].change_id, Some(id));
            assert!(!items[0].undoable);
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- settings channel

use pikko_agent::ipc::{AiPref, Tone, WindowBrief};
use pikko_agent::model::OPENROUTER_KEY;
use pikko_agent::secrets::SecretStore;
use pikko_agent::spend_log::CloudLog;

const REFUSE_NO_MODEL: &str = "I can't sort windows without the on-device model.";
const REFUSE_OFF: &str = "Window sorting is switched off in Settings.";

/// Answers with fixed text and counts how often it was asked.
struct CountingText(&'static str, Arc<AtomicUsize>);

#[async_trait]
impl ChatClient for CountingText {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        self.1.fetch_add(1, SeqCst);
        Ok(Reply::Text(self.0.into()))
    }
}

fn windows() -> Vec<WindowBrief> {
    vec![
        WindowBrief {
            id: 1,
            app: "Files".into(),
            title: "Downloads".into(),
        },
        WindowBrief {
            id: 2,
            app: "Web".into(),
            title: "News".into(),
        },
        WindowBrief {
            id: 3,
            app: "Web".into(),
            title: "Mail".into(),
        },
    ]
}

const GROUPS_REPLY: &str = r#"{"groups":[{"name":"Browsing","ids":[2,3,999]}]}"#;

/// A service with the settings files in `dir`, a pretend cloud and a local
/// answer for window grouping when `group` is given.
fn settings_svc(
    dir: &std::path::Path,
    group: Option<Arc<dyn ChatClient>>,
    chooser_url: &str,
    store: Arc<MemoryStore>,
) -> Service {
    let ran = Arc::new(AtomicUsize::new(0));
    let base = service(vec![], &ran);
    let chooser = ModelChooser::new(
        Arc::new(TextModel("local")),
        chooser_url.into(),
        "m".into(),
        store,
        Arc::new(SpendTracker::new(5.0)),
    );
    let svc = Service {
        chooser: Arc::new(chooser),
        ..base
    }
    .with_prefs_file(dir.join("prefs.toml"))
    .with_cloud_log(CloudLog::load(&dir.join("cloud-log.json")));
    match group {
        Some(g) => svc.with_group_model(g),
        None => svc,
    }
}

fn plain_settings_svc(dir: &std::path::Path) -> Service {
    settings_svc(
        dir,
        None,
        "http://127.0.0.1:1/v1",
        Arc::new(MemoryStore::default()),
    )
}

#[tokio::test]
async fn set_pref_persists_and_get_prefs_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let svc = plain_settings_svc(dir.path());
    let Response::Prefs(p) = svc.handle(Request::GetPrefs).await else {
        panic!("not prefs")
    };
    assert_eq!(p.tone, Tone::Brief);
    assert!(p.window_sort);

    let r = svc
        .handle(Request::SetPref {
            pref: AiPref::Tone(Tone::Chatty),
        })
        .await;
    assert!(
        matches!(r, Response::Prefs(ref v) if v.tone == Tone::Chatty),
        "{r:?}"
    );
    svc.handle(Request::SetPref {
        pref: AiPref::SpendCapUsd(7.5),
    })
    .await;
    // The cap reached the spend tracker, not only the file.
    assert_eq!(svc.chooser.spend_snapshot().1, 7.5);
    let Response::Prefs(p) = svc.handle(Request::GetPrefs).await else {
        panic!("not prefs")
    };
    assert_eq!((p.tone, p.spend_cap_usd), (Tone::Chatty, 7.5));

    // A bad value is refused in plain words and changes nothing.
    let bad = svc
        .handle(Request::SetPref {
            pref: AiPref::SpendCapUsd(-1.0),
        })
        .await;
    assert!(matches!(bad, Response::Refused { .. }), "{bad:?}");
    assert_eq!(svc.chooser.spend_snapshot().1, 7.5);

    // A fresh daemon on the same files reads what was saved.
    let again = plain_settings_svc(dir.path());
    let Response::Prefs(p) = again.handle(Request::GetPrefs).await else {
        panic!("not prefs")
    };
    assert_eq!((p.tone, p.spend_cap_usd), (Tone::Chatty, 7.5));
}

#[tokio::test]
async fn group_windows_never_touches_the_cloud() {
    use wiremock::MockServer;
    let cloud = MockServer::start().await;
    let store = Arc::new(MemoryStore::default());
    store.set(OPENROUTER_KEY, "sk-or-test-fixture").unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let dir = tempfile::tempdir().unwrap();
    let svc = settings_svc(
        dir.path(),
        Some(Arc::new(CountingText(GROUPS_REPLY, asked.clone()))),
        &format!("{}/v1", cloud.uri()),
        store,
    );
    let mut events = svc.events.subscribe();
    let resp = svc
        .handle(Request::GroupWindows { windows: windows() })
        .await;
    let Response::WindowGroups(groups) = resp else {
        panic!("{resp:?}")
    };
    assert_eq!(asked.load(SeqCst), 1, "the local model answered");
    // Unknown id dropped, the leftover window is in Other.
    assert_eq!(groups[0].ids, vec![2, 3]);
    assert_eq!(groups.last().unwrap().ids, vec![1]);
    assert!(
        cloud.received_requests().await.unwrap().is_empty(),
        "the cloud was not called"
    );
    assert!(
        events.try_recv().is_err(),
        "no CloudUse (or any) event was published"
    );
    assert!(svc.cloud_log_items().is_empty());
}

/// Answers with `reply` and keeps every prompt it was sent.
struct RecordingText(&'static str, Arc<std::sync::Mutex<Vec<String>>>);

#[async_trait]
impl ChatClient for RecordingText {
    async fn chat(&self, msgs: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        let mut seen = self.1.lock().unwrap();
        seen.extend(msgs.iter().map(|m| m.content.clone()));
        Ok(Reply::Text(self.0.into()))
    }
}

fn brief(id: u64, app: &str, title: &str) -> WindowBrief {
    WindowBrief {
        id,
        app: app.into(),
        title: title.into(),
    }
}

/// The windows the never-show list hides: private windows in English and
/// in French, a password manager by name, and one the person added by name.
fn hidden_windows() -> Vec<WindowBrief> {
    vec![
        brief(
            11,
            "Firefox",
            "Bank statement — Mozilla Firefox Private Browsing",
        ),
        brief(
            12,
            "Firefox",
            "Relevé bancaire — Navigation privée de Mozilla Firefox",
        ),
        brief(13, "KeePassXC", "Passwords.kdbx - KeePassXC"),
        brief(14, "Vault", "Notes"),
    ]
}

fn sorting_svc(
    dir: &std::path::Path,
    reply: &'static str,
) -> (Service, Arc<std::sync::Mutex<Vec<String>>>) {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    std::fs::write(dir.join("never-show.toml"), "app_names = [\"Vault\"]\n").unwrap();
    let svc = settings_svc(
        dir,
        Some(Arc::new(RecordingText(reply, seen.clone()))),
        "http://127.0.0.1:1/v1",
        Arc::new(MemoryStore::default()),
    )
    .with_never_show_file(dir.join("never-show.toml"));
    (svc, seen)
}

#[tokio::test]
async fn group_windows_never_sends_hidden_windows_and_puts_them_in_other() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, seen) = sorting_svc(dir.path(), GROUPS_REPLY);
    let mut all = windows();
    all.extend(hidden_windows());
    let resp = svc.handle(Request::GroupWindows { windows: all }).await;
    let Response::WindowGroups(groups) = resp else {
        panic!("{resp:?}")
    };
    let prompts = seen.lock().unwrap().join("\n");
    assert!(
        prompts.contains("Downloads") && prompts.contains("News"),
        "{prompts}"
    );
    for secret in [
        "Bank statement",
        "Relevé bancaire",
        "Private Browsing",
        "Navigation privée",
        "Passwords.kdbx",
        "KeePassXC",
        "Vault",
        "| 11 |",
        "11 |",
        "12 |",
        "13 |",
        "14 |",
    ] {
        assert!(!prompts.contains(secret), "{secret} was sent: {prompts}");
    }
    // Ordinary windows are grouped as before; the hidden ones are in Other.
    assert_eq!(groups[0].name, "Browsing");
    assert_eq!(groups[0].ids, vec![2, 3]);
    let other = groups.last().unwrap();
    assert_eq!(other.name, "Other");
    assert_eq!(other.ids, vec![1, 11, 12, 13, 14]);
}

#[tokio::test]
async fn group_windows_with_every_window_hidden_never_asks_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, seen) = sorting_svc(dir.path(), GROUPS_REPLY);
    let resp = svc
        .handle(Request::GroupWindows {
            windows: hidden_windows(),
        })
        .await;
    assert_eq!(
        resp,
        Response::WindowGroups(vec![pikko_ipc::WindowGroup {
            name: "Other".into(),
            ids: vec![11, 12, 13, 14],
        }])
    );
    assert!(seen.lock().unwrap().is_empty(), "the model was asked");
}

#[tokio::test]
async fn group_windows_with_a_broken_never_show_list_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, seen) = sorting_svc(dir.path(), GROUPS_REPLY);
    std::fs::write(dir.path().join("never-show.toml"), "app_names = 3").unwrap();
    let resp = svc
        .handle(Request::GroupWindows { windows: windows() })
        .await;
    assert_eq!(
        resp,
        Response::WindowGroups(vec![pikko_ipc::WindowGroup {
            name: "Other".into(),
            ids: vec![1, 2, 3],
        }])
    );
    assert!(seen.lock().unwrap().is_empty(), "the model was asked");
}

#[tokio::test]
async fn group_windows_without_local_model_is_plain_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let svc = plain_settings_svc(dir.path());
    let resp = svc
        .handle(Request::GroupWindows { windows: windows() })
        .await;
    assert_eq!(
        resp,
        Response::Refused {
            message: REFUSE_NO_MODEL.into(),
            place: None
        }
    );
    let s = svc.status().await;
    assert!(
        !s.features.iter().any(|f| f == "local_model"),
        "{:?}",
        s.features
    );
}

#[tokio::test]
async fn group_windows_off_by_pref_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let svc = settings_svc(
        dir.path(),
        Some(Arc::new(CountingText(GROUPS_REPLY, asked.clone()))),
        "http://127.0.0.1:1/v1",
        Arc::new(MemoryStore::default()),
    );
    svc.handle(Request::SetPref {
        pref: AiPref::WindowSort(false),
    })
    .await;
    let resp = svc
        .handle(Request::GroupWindows { windows: windows() })
        .await;
    assert_eq!(
        resp,
        Response::Refused {
            message: REFUSE_OFF.into(),
            place: None
        }
    );
    assert_eq!(asked.load(SeqCst), 0, "the model was not asked");
}

#[tokio::test]
async fn spend_view_shows_month_and_recent_without_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let svc = plain_settings_svc(dir.path());
    let svc = svc.edit_chooser(|c| c.with_cloud_client(Arc::new(TextModel("the secret reply"))));
    let resp = svc.handle(ask(CLOUD_ASK, false)).await;
    assert!(
        matches!(
            resp,
            Response::Done {
                place: Some(Where::Cloud),
                ..
            }
        ),
        "{resp:?}"
    );
    let Response::Spend(v) = svc.handle(Request::Spend).await else {
        panic!("not spend")
    };
    assert_eq!(v.cap_usd, 5.0);
    assert!(v.month_usd >= 0.0);
    assert_eq!(v.recent.len(), 1);
    assert_eq!(v.recent[0].model, "m"); // the model the chooser used
    // Neither the view nor the saved log holds the prompt or the reply.
    let shown = serde_json::to_string(&v).unwrap();
    let saved = std::fs::read_to_string(dir.path().join("cloud-log.json")).unwrap();
    for text in [shown, saved] {
        assert!(
            !text.contains("bakery") && !text.contains("secret reply"),
            "{text}"
        );
    }
    // A device-only answer adds nothing.
    svc.handle(ask("why is my laptop slow", false)).await;
    let Response::Spend(v) = svc.handle(Request::Spend).await else {
        panic!("not spend")
    };
    assert_eq!(v.recent.len(), 1);
}

#[tokio::test]
async fn show_me_how_appends_tool_line() {
    let ran = Arc::new(AtomicUsize::new(0));
    let dir = tempfile::tempdir().unwrap();
    let svc = service(vec![call("audio.set_volume")], &ran)
        .with_prefs_file(dir.path().join("prefs.toml"));
    let ask_it = || ask("why is my laptop slow", false);
    let Response::Done { message, .. } = svc.handle(ask_it()).await else {
        panic!()
    };
    assert_eq!(message, "did audio.set_volume", "off by default");
    svc.handle(Request::SetPref {
        pref: AiPref::ShowMeHow(true),
    })
    .await;
    let Response::Done { message, .. } = svc.handle(ask_it()).await else {
        panic!()
    };
    assert_eq!(
        message,
        "did audio.set_volume\nHow: audio.set_volume {\"percent\":10}"
    );
}

#[tokio::test]
async fn status_lists_features() {
    let dir = tempfile::tempdir().unwrap();
    let svc = plain_settings_svc(dir.path());
    assert_eq!(
        svc.status().await.features,
        vec![
            "prefs",
            "spend",
            "window_groups",
            "suggest",
            "snapshot",
            "phone_events",
            "file_results",
            "standing_jobs",
            "repeat_offers"
        ]
    );
    assert_eq!(
        svc.status().await.protocol,
        pikko_agent::ipc::PROTOCOL_VERSION
    );

    let with_local = settings_svc(
        dir.path(),
        Some(Arc::new(TextModel(GROUPS_REPLY))),
        "http://127.0.0.1:1/v1",
        Arc::new(MemoryStore::default()),
    );
    assert_eq!(
        with_local.status().await.features,
        vec![
            "prefs",
            "spend",
            "window_groups",
            "suggest",
            "snapshot",
            "phone_events",
            "file_results",
            "standing_jobs",
            "repeat_offers",
            "local_model"
        ]
    );
}

#[tokio::test]
async fn a_local_model_that_stops_answering_drops_the_feature() {
    struct Down;
    #[async_trait]
    impl ChatClient for Down {
        async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
            Err(ModelError::Unreachable)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let svc = settings_svc(
        dir.path(),
        Some(Arc::new(Down)),
        "http://127.0.0.1:1/v1",
        Arc::new(MemoryStore::default()),
    );
    let resp = svc
        .handle(Request::GroupWindows { windows: windows() })
        .await;
    assert_eq!(
        resp,
        Response::Refused {
            message: REFUSE_NO_MODEL.into(),
            place: None
        }
    );
    assert!(
        !svc.status()
            .await
            .features
            .iter()
            .any(|f| f == "local_model")
    );
}

#[tokio::test]
async fn letting_an_always_ask_action_just_do_it_is_not_called_saved() {
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(vec![], &ran);
    let said = |r: Response| match r {
        Response::Done { message, .. } => message,
        other => panic!("{other:?}"),
    };
    let set = |action: &str, tier| Request::SetTier {
        action: action.into(),
        tier,
    };
    for action in ["storage.delete", "apps.install", "online.send"] {
        let m = said(svc.handle(set(action, pikko_agent::Tier::JustDoesIt)).await);
        assert!(m.contains("always asks first"), "{action}: {m}");
        assert!(!m.contains("Saved"), "{action}: {m}");
    }
    let m = said(
        svc.handle(set("storage.*", pikko_agent::Tier::JustDoesIt))
            .await,
    );
    assert!(m.contains("always ask first"), "{m}");
    // Saying "off" or "asks first" is saved as asked, and so is an ordinary action.
    let m = said(
        svc.handle(set("storage.delete", pikko_agent::Tier::Off))
            .await,
    );
    assert_eq!(m, "Saved.");
    let m = said(
        svc.handle(set("audio.volume", pikko_agent::Tier::JustDoesIt))
            .await,
    );
    assert_eq!(m, "Saved.");
}

#[tokio::test]
async fn declining_an_id_that_is_not_waiting_says_so() {
    let ran = Arc::new(AtomicUsize::new(0));
    // An approval is waiting after the page read.
    let svc = service(vec![call("page.read"), call("audio.set_volume")], &ran);
    let resp = svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await;
    let Response::NeedsApproval { id, .. } = resp else {
        panic!("expected an approval: {resp:?}");
    };
    // An id nobody was ever asked about.
    let resp = svc
        .handle(Request::Decline {
            id: uuid::Uuid::new_v4(),
        })
        .await;
    match resp {
        Response::Error { message } => {
            assert!(message.contains("nothing to decline"), "{message}")
        }
        other => panic!("{other:?}"),
    }
    // The real one is still waiting, and declining it works exactly once.
    assert!(matches!(
        svc.handle(Request::Decline { id }).await,
        Response::Done { .. }
    ));
    assert!(matches!(
        svc.handle(Request::Decline { id }).await,
        Response::Error { .. }
    ));
}

#[tokio::test]
async fn pending_approvals_lists_what_pending_leaves_out() {
    let ran = Arc::new(AtomicUsize::new(0));
    let svc = service(vec![call("page.read"), call("audio.set_volume")], &ran);
    let list = |r: Response| match r {
        Response::Pending(q) => q,
        other => panic!("{other:?}"),
    };
    assert!(list(svc.handle(Request::PendingApprovals).await).is_empty());
    let Response::NeedsApproval { id, summary, .. } = svc
        .handle(Request::Ask {
            text: "why is my laptop slow".into(),
            stream: false,
            accept: vec![],
        })
        .await
    else {
        panic!("expected an approval");
    };
    let held = list(svc.handle(Request::PendingApprovals).await);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].id, id);
    assert_eq!(held[0].summary, summary);
    // `Pending` is what it was: screen questions only.
    assert!(list(svc.handle(Request::Pending).await).is_empty());
    // Once it is answered it is no longer listed.
    svc.handle(Request::Decline { id }).await;
    assert!(list(svc.handle(Request::PendingApprovals).await).is_empty());
}
