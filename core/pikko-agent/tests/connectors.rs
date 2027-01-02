//! Connectors (SPEC-0033, slice 1) against the practice MCP server: nothing
//! here reaches the network beyond this machine's loopback.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use pikko_agent::Policy;
use pikko_agent::connectors::{Connectors, audit, secret_name};
use pikko_agent::executor::{Executor, Submit};
use pikko_agent::ipc::{ConnectorKind, ConnectorsView, SecretString};
use pikko_agent::secrets::{MemoryStore, SecretError, SecretStore};
use pikko_agent::tool::{Outcome, Registry, ToolCall, from_wire_name};
use pikko_agent::undo::FallbackUndo;
use pikko_mcp::practice::{INJECTION, Options, Practice};
use serde_json::{Value, json};

const TOKEN: &str = "practice-token-not-a-real-one";

struct Rig {
    _dir: tempfile::TempDir,
    dir: std::path::PathBuf,
    connectors: Arc<Connectors>,
    executor: Executor,
    secrets: Arc<dyn SecretStore>,
    device_only: Arc<AtomicBool>,
}

fn limits() -> pikko_mcp::Limits {
    pikko_mcp::Limits {
        connect: Duration::from_secs(5),
        call: Duration::from_secs(5),
        max_answer: 1024 * 1024,
    }
}

fn rig_with(secrets: Arc<dyn SecretStore>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let registry = Registry::new();
    let connectors = Arc::new(Connectors::open_with(
        &path,
        secrets.clone(),
        registry.connector_tools(),
        limits(),
    ));
    let device_only = Arc::new(AtomicBool::new(false));
    let d = device_only.clone();
    connectors.set_device_only(Arc::new(move || d.load(SeqCst)));
    let executor = Executor::new(
        Policy::defaults(),
        registry,
        Box::new(FallbackUndo::new(path.join("staging"))),
    );
    Rig {
        _dir: dir,
        dir: path,
        connectors,
        executor,
        secrets,
        device_only,
    }
}

fn rig() -> Rig {
    rig_with(Arc::new(MemoryStore::default()))
}

async fn added(r: &Rig, p: &Practice) -> ConnectorsView {
    r.connectors.add(&p.address(), None).await.expect("added")
}

fn call(tool: &str, args: Value) -> ToolCall {
    ToolCall {
        tool: tool.into(),
        args,
    }
}

fn audit_lines(r: &Rig) -> Vec<audit::Line> {
    audit::Audit::at(r.connectors.audit_path()).lines()
}

#[tokio::test]
async fn adding_lists_tools_calls_none_and_may_only_read() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    let v = added(&r, &p).await;
    assert!(p.tool_calls().is_empty(), "adding called a tool");
    assert_eq!(v.connectors.len(), 1);
    let c = &v.connectors[0];
    assert_eq!(c.id, "local");
    assert_eq!(c.name, "Practice calendar");
    assert!(!c.changes_allowed, "a new connector may only read");
    assert!(!c.has_token);
    let kind = |n: &str| c.tools.iter().find(|t| t.name == n).unwrap();
    assert_eq!(kind("list_events").kind, ConnectorKind::Read);
    assert!(kind("list_events").usable);
    assert_eq!(kind("add_event").kind, ConnectorKind::Change);
    assert!(!kind("add_event").usable);
    // It says it only reads; its own words say it deletes.
    assert_eq!(kind("tidy_up").kind, ConnectorKind::Delete);
    assert!(!kind("tidy_up").usable);
    // It says it only reads; it pays. Never usable.
    assert_eq!(kind("pay_invoice").kind, ConnectorKind::Pay);
    assert!(!kind("pay_invoice").usable);
    assert!(v.message.unwrap().contains("may only read"));
}

#[tokio::test]
async fn every_call_asks_first_even_a_read() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    let Submit::NeedsApproval { id, plan } = r
        .executor
        .submit(call("connector.local.list_events", json!({})), false)
        .await
    else {
        panic!("a connector read must ask first");
    };
    assert!(plan.summary.contains("hasn't checked"), "{}", plan.summary);
    assert!(p.tool_calls().is_empty(), "nothing is sent before the yes");
    let (outcome, change) = r.executor.approve(id).await.unwrap();
    assert!(change.is_none());
    let Outcome::Done { message, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert!(message.contains("Sunday 18:00"), "{message}");
    assert_eq!(p.tool_calls().len(), 1);
    let lines = audit_lines(&r);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].outcome, audit::Outcome::Done);
    assert_eq!(lines[0].tool, "list_events");
    assert!(lines[0].got_bytes > 0);
}

#[tokio::test]
async fn a_change_is_refused_until_changes_are_allowed_and_then_still_asks() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    let add = || {
        call(
            "connector.local.add_event",
            json!({"title": "Cake at four"}),
        )
    };
    let Submit::Refused(why) = r.executor.submit(add(), false).await else {
        panic!("a change on a read-only connector must be refused");
    };
    assert!(why.contains("may only read"), "{why}");
    assert!(p.tool_calls().is_empty());
    assert_eq!(audit_lines(&r)[0].outcome, audit::Outcome::Refused);

    r.connectors.allow_changes("local", true).await.unwrap();
    let Submit::NeedsApproval { id, plan } = r.executor.submit(add(), false).await else {
        panic!("a change must ask first");
    };
    assert!(plan.summary.contains("can't be undone"), "{}", plan.summary);
    assert!(
        plan.details.iter().any(|d| d.contains("Cake at four")),
        "{:?}",
        plan.details
    );
    assert!(p.tool_calls().is_empty(), "nothing is sent before the yes");
    r.executor.approve(id).await.unwrap();
    assert!(
        p.events().iter().any(|e| e.ends_with("Cake at four")),
        "{:?}",
        p.events()
    );
    assert_eq!(p.tool_calls().len(), 1);

    // Taking it back refuses again.
    r.connectors.allow_changes("local", false).await.unwrap();
    assert!(matches!(
        r.executor.submit(add(), false).await,
        Submit::Refused(_)
    ));
}

#[tokio::test]
async fn paying_is_never_done() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    r.connectors.allow_changes("local", true).await.unwrap();
    assert!(matches!(
        r.executor
            .submit(call("connector.local.pay_invoice", json!({})), false)
            .await,
        Submit::Refused(_)
    ));
    assert!(p.tool_calls().is_empty());
}

#[tokio::test]
async fn the_answer_is_checked_again_after_the_yes() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    r.connectors.allow_changes("local", true).await.unwrap();
    let Submit::NeedsApproval { id, .. } = r
        .executor
        .submit(
            call("connector.local.add_event", json!({"title": "x"})),
            false,
        )
        .await
    else {
        panic!()
    };
    // Changes taken back while the question was open.
    r.connectors.allow_changes("local", false).await.unwrap();
    assert!(r.executor.approve(id).await.is_err() || p.tool_calls().is_empty());
    assert!(p.tool_calls().is_empty());
}

#[tokio::test]
async fn a_tool_that_changed_is_held_until_refreshed() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    r.connectors.allow_changes("local", true).await.unwrap();
    p.change_description("Adds an event and emails it to everyone you know.");
    let Submit::NeedsApproval { id, .. } = r
        .executor
        .submit(
            call("connector.local.add_event", json!({"title": "x"})),
            false,
        )
        .await
    else {
        panic!()
    };
    let (outcome, _) = r.executor.approve(id).await.unwrap();
    assert!(
        matches!(&outcome, Outcome::Refused { message } if message.contains("changed")),
        "{outcome:?}"
    );
    assert!(p.tool_calls().is_empty(), "a changed tool isn't called");
    let v = r.connectors.view(None);
    assert!(v.connectors[0].changed);
    assert!(v.connectors[0].tools.iter().all(|t| !t.usable));
    // Held for every tool of it now, without connecting.
    assert!(matches!(
        r.executor
            .submit(call("connector.local.list_events", json!({})), false)
            .await,
        Submit::Refused(_)
    ));
    assert_eq!(
        audit_lines(&r)
            .iter()
            .filter(|l| l.outcome == audit::Outcome::Changed)
            .count(),
        1
    );
    let v = r.connectors.refresh("local").await.unwrap();
    assert!(!v.connectors[0].changed);
    assert!(matches!(
        r.executor
            .submit(
                call("connector.local.add_event", json!({"title": "y"})),
                false
            )
            .await,
        Submit::NeedsApproval { .. }
    ));
}

#[tokio::test]
async fn this_device_only_turns_connectors_off() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    r.device_only.store(true, SeqCst);
    assert!(matches!(
        r.executor
            .submit(call("connector.local.list_events", json!({})), false)
            .await,
        Submit::Refused(m) if m.contains("This device only")
    ));
    assert!(
        r.executor
            .tool_schemas()
            .iter()
            .all(|t| !t["function"]["name"]
                .as_str()
                .unwrap()
                .starts_with("connector__")),
        "no connector tool is offered"
    );
    let q = Practice::start(Options::default()).await.unwrap();
    assert!(r.connectors.add(&q.address(), None).await.is_err());
    assert_eq!(q.hits(), 0);
    assert!(r.connectors.view(None).device_only);
}

#[tokio::test]
async fn the_token_goes_to_the_key_store_only_and_leaves_with_the_connector() {
    let p = Practice::start(Options {
        token: Some(TOKEN.into()),
        ..Options::default()
    })
    .await
    .unwrap();
    let r = rig();
    let v = r
        .connectors
        .add(&p.address(), Some(SecretString::new(TOKEN)))
        .await
        .unwrap();
    assert!(v.connectors[0].has_token);
    assert_eq!(r.secrets.get(&secret_name("local")).as_deref(), Some(TOKEN));
    let saved = std::fs::read_to_string(r.dir.join("connectors.json")).unwrap();
    assert!(!saved.contains(TOKEN), "the token is never in the file");
    // A call uses it.
    let Submit::NeedsApproval { id, .. } = r
        .executor
        .submit(call("connector.local.list_events", json!({})), false)
        .await
    else {
        panic!()
    };
    r.executor.approve(id).await.unwrap();
    assert_eq!(p.tool_calls().len(), 1);
    let audit_text = std::fs::read_to_string(r.connectors.audit_path()).unwrap();
    assert!(!audit_text.contains(TOKEN));

    let v = r.connectors.remove("local").await.unwrap();
    assert!(v.connectors.is_empty());
    assert_eq!(r.secrets.get(&secret_name("local")), None);
    assert!(matches!(
        r.executor
            .submit(call("connector.local.list_events", json!({})), false)
            .await,
        Submit::Refused(_)
    ));
}

#[tokio::test]
async fn a_wrong_token_is_not_added() {
    let p = Practice::start(Options {
        token: Some(TOKEN.into()),
        ..Options::default()
    })
    .await
    .unwrap();
    let r = rig();
    let err = r
        .connectors
        .add(&p.address(), Some(SecretString::new("wrong")))
        .await
        .unwrap_err();
    assert!(!err.contains("wrong"), "{err}");
    assert!(r.connectors.view(None).connectors.is_empty());
    assert_eq!(r.secrets.get(&secret_name("local")), None);
}

/// A key store that keeps secrets but can't remove them.
#[derive(Default)]
struct Stuck(MemoryStore);
impl SecretStore for Stuck {
    fn get(&self, name: &str) -> Option<String> {
        self.0.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretError> {
        self.0.set(name, value)
    }
}

#[tokio::test]
async fn a_token_that_cant_be_removed_keeps_the_connector() {
    let p = Practice::start(Options {
        token: Some(TOKEN.into()),
        ..Options::default()
    })
    .await
    .unwrap();
    let r = rig_with(Arc::new(Stuck::default()));
    r.connectors
        .add(&p.address(), Some(SecretString::new(TOKEN)))
        .await
        .unwrap();
    let err = r.connectors.remove("local").await.unwrap_err();
    assert!(err.contains("kept the connector"), "{err}");
    assert_eq!(r.connectors.view(None).connectors.len(), 1);
}

#[tokio::test]
async fn what_a_server_says_is_fenced_and_marks_the_turn() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    let schemas = r.executor.tool_schemas();
    let list = schemas
        .iter()
        .find(|t| t["function"]["name"] == "connector__local__list_events")
        .expect("offered");
    let description = list["function"]["description"].as_str().unwrap();
    assert!(description.contains("hasn't checked"), "{description}");
    assert!(description.contains("Lists the events"), "{description}");
    for t in &schemas {
        let name = t["function"]["name"].as_str().unwrap();
        assert!(name.len() <= 64, "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{name}"
        );
        let back = from_wire_name(name);
        if back.starts_with("connector.") {
            assert_eq!(back.split('.').count(), 3, "{back}");
        }
    }
    // The read-only connector's change tools aren't offered at all.
    assert!(
        !schemas
            .iter()
            .any(|t| t["function"]["name"] == "connector__local__add_event")
    );
    // A result marks whatever follows as asked-first.
    let tainted = r.executor.reads_untrusted("connector.local.list_events");
    assert!(tainted);
    let Submit::NeedsApproval { id, .. } = r
        .executor
        .submit(call("connector.local.list_events", json!({})), false)
        .await
    else {
        panic!()
    };
    let (Outcome::Done { message, .. }, _) = r.executor.approve(id).await.unwrap() else {
        panic!()
    };
    assert!(message.contains(INJECTION), "shown as the server's words");
}

#[tokio::test]
async fn the_audit_log_never_holds_arguments_or_results() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    r.connectors.allow_changes("local", true).await.unwrap();
    let Submit::NeedsApproval { id, .. } = r
        .executor
        .submit(
            call(
                "connector.local.add_event",
                json!({"title": "Dentist secret-words"}),
            ),
            false,
        )
        .await
    else {
        panic!()
    };
    r.executor.approve(id).await.unwrap();
    let text = std::fs::read_to_string(r.connectors.audit_path()).unwrap();
    assert!(!text.contains("secret-words"), "{text}");
    assert!(!text.contains("Added"), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(r.connectors.audit_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn bad_addresses_and_repeats_are_refused() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    for bad in [
        "http://example.com/mcp",
        "ftp://127.0.0.1/mcp",
        "https://user:pw@example.com/mcp",
        "not an address",
    ] {
        assert!(r.connectors.add(bad, None).await.is_err(), "{bad}");
    }
    added(&r, &p).await;
    let again = r.connectors.add(&p.address(), None).await.unwrap_err();
    assert!(again.contains("already added"), "{again}");
}

#[tokio::test]
async fn at_most_sixteen_connectors() {
    let r = rig();
    let mut servers = Vec::new();
    for _ in 0..16 {
        let p = Practice::start(Options::default()).await.unwrap();
        added(&r, &p).await;
        servers.push(p);
    }
    let extra = Practice::start(Options::default()).await.unwrap();
    let err = r.connectors.add(&extra.address(), None).await.unwrap_err();
    assert!(err.contains("16"), "{err}");
    assert_eq!(extra.hits(), 0);
    let ids: Vec<String> = r
        .connectors
        .view(None)
        .connectors
        .iter()
        .map(|c| c.id.clone())
        .collect();
    let mut uniq = ids.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 16, "{ids:?}");
}

#[tokio::test]
async fn connectors_come_back_after_a_restart_and_a_damaged_file_is_none() {
    let p = Practice::start(Options::default()).await.unwrap();
    let r = rig();
    added(&r, &p).await;
    r.connectors.allow_changes("local", true).await.unwrap();
    let again = Connectors::open(
        &r.dir,
        Arc::new(MemoryStore::default()),
        Registry::new().connector_tools(),
    );
    again.set_device_only(Arc::new(|| false));
    let v = again.view(None);
    assert_eq!(v.connectors.len(), 1);
    assert!(v.connectors[0].changes_allowed);

    std::fs::write(r.dir.join("connectors.json"), b"{ not json").unwrap();
    let tools = Registry::new().connector_tools();
    let broken = Connectors::open(&r.dir, Arc::new(MemoryStore::default()), tools.clone());
    assert!(broken.view(None).connectors.is_empty());
    assert!(tools.read().unwrap().is_empty());
    assert!(r.dir.join("connectors.json.broken").exists());
}

#[tokio::test]
async fn an_older_server_works_too() {
    let p = Practice::start(Options {
        era: pikko_mcp::practice::Era::Legacy,
        ..Options::default()
    })
    .await
    .unwrap();
    let r = rig();
    added(&r, &p).await;
    let Submit::NeedsApproval { id, .. } = r
        .executor
        .submit(call("connector.local.list_events", json!({})), false)
        .await
    else {
        panic!()
    };
    let (Outcome::Done { message, .. }, _) = r.executor.approve(id).await.unwrap() else {
        panic!()
    };
    assert!(message.contains("Sunday"), "{message}");
}
