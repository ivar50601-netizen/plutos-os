//! Status and the event stream: what the desktop's AI indicator is built on.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use pikko_agent::events::EventHub;
use pikko_agent::ipc::{PROTOCOL_VERSION, Request, Response, StatusInfo};
use pikko_agent::model::{
    ChatClient, ModelChooser, ModelError, Msg, OPENROUTER_KEY, Reply, SpendTracker,
};
use pikko_agent::platform::Platform;
use pikko_agent::secrets::{MemoryStore, SecretStore};
use pikko_agent::service::Service;
use pikko_agent::undo::{CommandRunner, FakeRunner, FallbackUndo};
use pikko_agent::{Executor, Policy};
use serde_json::Value;
use tokio::sync::broadcast;

const CLOUD_ASK: &str = "make 3 slides about my bakery";

struct TextModel(&'static str);

#[async_trait]
impl ChatClient for TextModel {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text(self.0.into()))
    }
}

/// A cloud that never answers.
struct StuckModel;

#[async_trait]
impl ChatClient for StuckModel {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        std::future::pending().await
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    home: std::path::PathBuf,
    staging: std::path::PathBuf,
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
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(40 * 86_400))
        .unwrap();
    Env {
        _tmp: tmp,
        home,
        staging: base.join("staging"),
    }
}

/// The real tools on a pretend system, with `secrets` for the cloud key.
fn service_with(e: &Env, policy: Policy, secrets: Arc<dyn SecretStore>) -> Service {
    let runner: Arc<dyn CommandRunner> = Arc::new(FakeRunner::new("fake,backlight,500,50%,1000"));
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
            Arc::new(TextModel("from this device")),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            secrets,
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(pikko_agent::lock::NeverLocked),
    )
}

fn service(e: &Env) -> Service {
    service_with(e, Policy::defaults(), Arc::new(MemoryStore::default()))
}

/// Everything published so far, without waiting.
fn drain(rx: &mut broadcast::Receiver<Response>) -> Vec<Response> {
    let mut out = Vec::new();
    while let Ok(r) = rx.try_recv() {
        out.push(r);
    }
    out
}

fn cloud_uses(events: &[Response]) -> Vec<bool> {
    events
        .iter()
        .filter_map(|r| match r {
            Response::CloudUse { active } => Some(*active),
            _ => None,
        })
        .collect()
}

fn ask(text: &str) -> Request {
    Request::Ask {
        text: text.into(),
        stream: false,
        accept: vec![],
    }
}

#[tokio::test]
async fn status_reports_protocol_2_and_no_key() {
    let e = env();
    let svc = service(&e);
    let s = svc.status().await;
    assert_eq!(
        s,
        StatusInfo {
            protocol: PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").into(),
            device_only: false,
            cloud_configured: false,
            safe_mode: None,
            locked: false,
            cloud_in_use: false,
            features: vec![
                "prefs".into(),
                "spend".into(),
                "window_groups".into(),
                "suggest".into(),
                "snapshot".into(),
                "phone_events".into(),
                "file_results".into(),
                "standing_jobs".into(),
                "repeat_offers".into()
            ],
            cap_usd_per_month: None,
            screen_session: false,
        }
    );
    assert_eq!(s.protocol, 6);
    // The same answer over the protocol.
    assert_eq!(svc.handle(Request::Status).await, Response::Status(s));
}

#[tokio::test]
async fn status_says_a_key_is_set_but_never_shows_it() {
    let e = env();
    let store = MemoryStore::default();
    store
        .set(OPENROUTER_KEY, "sk-or-very-secret-key-1234")
        .unwrap();
    let svc = service_with(&e, Policy::defaults(), Arc::new(store));
    let resp = svc.handle(Request::Status).await;
    match &resp {
        Response::Status(s) => assert!(s.cloud_configured, "{s:?}"),
        other => panic!("{other:?}"),
    }
    let line = serde_json::to_string(&resp).unwrap();
    assert!(!line.contains("very-secret"), "{line}");
    // A blank key is no key.
    let blank = MemoryStore::default();
    blank.set(OPENROUTER_KEY, "  ").unwrap();
    let svc = service_with(&e, Policy::defaults(), Arc::new(blank));
    assert!(!svc.status().await.cloud_configured);
}

/// A keyring that never answers.
struct StuckStore;

impl SecretStore for StuckStore {
    fn get(&self, _: &str) -> Option<String> {
        std::thread::sleep(Duration::from_secs(1));
        Some("late".into())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), pikko_agent::secrets::SecretError> {
        Ok(())
    }
}

#[tokio::test]
async fn status_does_not_wait_for_a_stuck_keyring() {
    let e = env();
    let mut svc = service_with(&e, Policy::defaults(), Arc::new(StuckStore));
    svc = svc.edit_chooser(|c| c.with_secret_timeout(Duration::from_millis(100)));
    let s = tokio::time::timeout(Duration::from_millis(600), svc.status())
        .await
        .expect("status answered");
    assert!(!s.cloud_configured);
}

#[tokio::test]
async fn status_reports_safe_mode_and_device_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("policy.toml");
    std::fs::write(&path, "not [valid").unwrap();
    let (policy, _) = pikko_agent::tier::load_policy(&path);
    let e = env();
    let svc = service_with(&e, policy, Arc::new(MemoryStore::default()));
    svc.chooser.set_device_only(true);
    let s = svc.status().await;
    assert_eq!(
        s.safe_mode.as_deref(),
        Some(
            "I found a problem with your settings, so I'm asking before everything until you check them."
        )
    );
    assert!(s.device_only);
    svc.handle(Request::ClearSafeMode).await;
    assert_eq!(svc.status().await.safe_mode, None);
}

#[tokio::test]
async fn cloud_ask_publishes_cloud_use_true_then_false() {
    let e = env();
    let svc = service(&e);
    let svc =
        svc.edit_chooser(|c| c.with_cloud_client(Arc::new(TextModel("(pretend cloud reply)"))));
    let mut rx = svc.events.subscribe();
    let resp = svc.handle(ask(CLOUD_ASK)).await;
    assert!(matches!(resp, Response::Done { .. }), "{resp:?}");
    assert_eq!(
        drain(&mut rx),
        vec![
            Response::CloudUse { active: true },
            Response::CloudUse { active: false }
        ]
    );
    assert!(!svc.status().await.cloud_in_use);
}

#[tokio::test]
async fn cloud_use_is_reported_while_it_runs_and_in_status() {
    let e = env();
    let svc = service(&e);
    let svc = svc.edit_chooser(|c| c.with_cloud_client(Arc::new(StuckModel)));
    let mut rx = svc.events.subscribe();
    let mut asking = Box::pin(svc.handle(ask(CLOUD_ASK)));
    // The ask is still waiting for the cloud.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut asking)
            .await
            .is_err()
    );
    assert_eq!(drain(&mut rx), vec![Response::CloudUse { active: true }]);
    assert!(
        svc.status().await.cloud_in_use,
        "a new subscriber learns the cloud is in use"
    );
    // However the ask ends (here: dropped), the indicator never sticks on the cloud.
    drop(asking);
    assert_eq!(drain(&mut rx), vec![Response::CloudUse { active: false }]);
    assert!(!svc.status().await.cloud_in_use);
}

#[tokio::test]
async fn two_cloud_asks_at_once_end_cloud_use_once_both_are_done() {
    let e = env();
    let svc = service(&e);
    let svc = svc.edit_chooser(|c| c.with_cloud_client(Arc::new(StuckModel)));
    let mut rx = svc.events.subscribe();
    let mut first = Box::pin(svc.handle(ask(CLOUD_ASK)));
    let mut second = Box::pin(svc.handle(ask(CLOUD_ASK)));
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut first)
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut second)
            .await
            .is_err()
    );
    drop(first);
    assert!(
        svc.status().await.cloud_in_use,
        "the second ask still uses the cloud"
    );
    drop(second);
    assert_eq!(
        drain(&mut rx),
        vec![
            Response::CloudUse { active: true },
            Response::CloudUse { active: false }
        ]
    );
}

#[tokio::test]
async fn a_cloud_request_never_sent_reports_no_cloud_use() {
    // Route says cloud, but there is no key: the request never goes out.
    let e = env();
    let svc = service(&e);
    let mut rx = svc.events.subscribe();
    let resp = svc.handle(ask(CLOUD_ASK)).await;
    assert!(matches!(resp, Response::Done { .. }), "{resp:?}");
    assert_eq!(cloud_uses(&drain(&mut rx)), Vec::<bool>::new());
}

#[tokio::test]
async fn a_cloud_request_turned_away_still_ends_cloud_use() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let cloud = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&cloud)
        .await;
    let store = MemoryStore::default();
    store.set(OPENROUTER_KEY, "k").unwrap();
    let e = env();
    let mut svc = service(&e);
    svc.chooser = ModelChooser::new(
        Arc::new(TextModel("from this device")),
        format!("{}/v1", cloud.uri()),
        "m".into(),
        Arc::new(store),
        Arc::new(SpendTracker::new(5.0)),
    )
    .into();
    let mut rx = svc.events.subscribe();
    let resp = svc.handle(ask(CLOUD_ASK)).await;
    assert!(matches!(resp, Response::Done { .. }), "{resp:?}");
    assert_eq!(cloud_uses(&drain(&mut rx)), vec![true, false]);
}

#[tokio::test]
async fn a_cloud_request_over_the_cap_reports_no_cloud_use() {
    // The key is there but the spending cap stops the request before it is sent.
    let store = MemoryStore::default();
    store.set(OPENROUTER_KEY, "k").unwrap();
    let e = env();
    let mut svc = service(&e);
    svc.chooser = ModelChooser::new(
        Arc::new(TextModel("from this device")),
        "http://127.0.0.1:1/v1".into(),
        "m".into(),
        Arc::new(store),
        Arc::new(SpendTracker::new(0.0)),
    )
    .into();
    let mut rx = svc.events.subscribe();
    svc.handle(ask(CLOUD_ASK)).await;
    assert_eq!(cloud_uses(&drain(&mut rx)), Vec::<bool>::new());
}

#[tokio::test]
async fn set_device_only_publishes_event() {
    let e = env();
    let svc = service(&e);
    let mut rx = svc.events.subscribe();
    svc.handle(Request::SetDeviceOnly { on: true }).await;
    svc.handle(Request::SetDeviceOnly { on: false }).await;
    assert_eq!(
        drain(&mut rx),
        vec![
            Response::DeviceOnly { on: true },
            Response::DeviceOnly { on: false }
        ]
    );
}

#[tokio::test]
async fn approve_publishes_changed_with_same_change_id_as_reply() {
    let e = env();
    let svc = service(&e);
    let mut rx = svc.events.subscribe();
    let id = match svc.handle(ask("free up space")).await {
        Response::NeedsApproval { id, .. } => id,
        other => panic!("{other:?}"),
    };
    // Nothing changed yet: only the question itself was announced.
    assert!(
        matches!(drain(&mut rx).as_slice(), [Response::Question { id: q, .. }] if *q == id),
        "nothing changed yet"
    );
    let change_id = match svc.handle(Request::Approve { id }).await {
        Response::Done { change_id, .. } => change_id.expect("an undoable change"),
        other => panic!("{other:?}"),
    };
    match drain(&mut rx).as_slice() {
        // The change, then how the approval ended (see approval_events.rs).
        [
            Response::Changed {
                change_id: Some(c),
                summary,
            },
            Response::ApprovalSettled {
                id: sid,
                change_id: Some(sc),
                ..
            },
            Response::QuestionClosed { id: qid, .. },
        ] => {
            assert_eq!(qid, sid);
            assert_eq!(*c, change_id);
            assert_eq!((*sid, *sc), (id, change_id));
            assert!(summary.starts_with("Moves "), "{summary}");
            // Never a file name.
            assert!(!summary.contains("old.deb"), "{summary}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_change_made_without_asking_publishes_changed() {
    let e = env();
    let svc = service(&e);
    let mut rx = svc.events.subscribe();
    let change_id = match svc.handle(ask("brightness up")).await {
        Response::Done { change_id, .. } => change_id,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        drain(&mut rx),
        vec![Response::Changed {
            change_id,
            summary: "Set brightness to 60%".into()
        }]
    );
}

#[tokio::test]
async fn undo_publishes_changed_for_the_change_put_back() {
    let e = env();
    let svc = service(&e);
    let id = match svc.handle(ask("free up space")).await {
        Response::NeedsApproval { id, .. } => id,
        other => panic!("{other:?}"),
    };
    let change_id = match svc.handle(Request::Approve { id }).await {
        Response::Done { change_id, .. } => change_id,
        other => panic!("{other:?}"),
    };
    let mut rx = svc.events.subscribe();
    let resp = svc.handle(Request::Undo { change_id }).await;
    let message = match resp {
        Response::Done { message, .. } => message,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        drain(&mut rx),
        vec![Response::Changed {
            change_id,
            summary: message
        }]
    );
    // A refused undo changes nothing and says nothing.
    svc.handle(Request::Undo { change_id }).await;
    assert_eq!(drain(&mut rx), vec![]);
}

#[tokio::test]
async fn putting_back_an_older_setting_announces_the_newer_ones_too() {
    let e = env();
    let svc = service(&e);
    let first = match svc.handle(ask("brightness up")).await {
        Response::Done { change_id, .. } => change_id.unwrap(),
        other => panic!("{other:?}"),
    };
    let second = match svc.handle(ask("brightness up")).await {
        Response::Done { change_id, .. } => change_id.unwrap(),
        other => panic!("{other:?}"),
    };
    let mut rx = svc.events.subscribe();
    svc.handle(Request::Undo {
        change_id: Some(first),
    })
    .await;
    let ids: Vec<_> = drain(&mut rx)
        .into_iter()
        .map(|r| match r {
            Response::Changed { change_id, .. } => change_id.unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, vec![first, second], "both can no longer be undone");
}

#[tokio::test]
async fn lagged_subscriber_gets_fresh_status() {
    let e = env();
    let svc = service(&e);
    let mut rx = svc.events.subscribe();
    // More than the hub keeps for a subscriber that isn't reading.
    for i in 0..(EventHub::CAPACITY + 10) {
        svc.events.publish(Response::DeviceOnly { on: i % 2 == 0 });
    }
    svc.chooser.set_device_only(true);
    match svc.next_event(&mut rx).await {
        Some(Response::Status(s)) => assert!(s.device_only, "{s:?}"),
        other => panic!("{other:?}"),
    }
    // Then the events it still has, in order.
    assert!(matches!(
        svc.next_event(&mut rx).await,
        Some(Response::DeviceOnly { .. })
    ));
}

#[tokio::test]
async fn subscribe_handled_directly_starts_with_status() {
    let e = env();
    let svc = service(&e);
    assert!(matches!(
        svc.handle(Request::Subscribe).await,
        Response::Status(_)
    ));
}

#[test]
fn the_hub_holds_64_events() {
    assert_eq!(EventHub::CAPACITY, 64);
    // Publishing with nobody listening is fine.
    EventHub::default().publish(Response::CloudUse { active: false });
}

/// Task 36: a risky screen step's picture never goes to a subscriber while
/// the screen is locked (as `Snapshot` is refused then); everything else
/// does, and once unlocked, pictures do again.
#[tokio::test]
async fn no_card_picture_reaches_a_subscriber_while_locked() {
    let e = env();
    let mut svc = service(&e);
    let lock = e.home.join("locked");
    svc.lock = Arc::new(pikko_agent::lock::FileLock(lock.clone()));
    let mut rx = svc.events.subscribe();
    let pic = |n: u128| Response::QuestionPicture {
        id: uuid::Uuid::from_u128(n),
        png_base64: "iVBORw0KGgo=".into(),
    };
    std::fs::write(&lock, "").unwrap();
    svc.events.publish(pic(1));
    svc.events.publish(Response::DeviceOnly { on: true });
    assert_eq!(
        svc.next_event(&mut rx).await,
        Some(Response::DeviceOnly { on: true }),
        "the picture was left out"
    );
    std::fs::remove_file(&lock).unwrap();
    svc.events.publish(pic(2));
    assert_eq!(svc.next_event(&mut rx).await, Some(pic(2)));
    assert!(!svc.withholds(&pic(3)));
    std::fs::write(&lock, "").unwrap();
    assert!(svc.withholds(&pic(3)));
    assert!(!svc.withholds(&Response::DeviceOnly { on: false }));
}
