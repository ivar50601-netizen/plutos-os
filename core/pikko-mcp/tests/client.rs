//! The MCP client against the practice server, on this computer only.

use std::time::Duration;

use pikko_mcp::practice::{Era, Options, Practice};
use pikko_mcp::{Limits, McpError, Server, check_address};
use serde_json::{Map, Value, json};

async fn practice(opts: Options) -> Practice {
    Practice::start(opts).await.expect("practice server")
}

fn args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[tokio::test]
async fn lists_tools_from_a_modern_server() {
    let p = practice(Options::default()).await;
    let s = Server::new(&p.address(), None)
        .unwrap()
        .connect()
        .await
        .unwrap();
    assert_eq!(s.server_name().as_deref(), Some("Practice calendar"));
    assert_eq!(s.protocol().as_deref(), Some("2026-07-28"));
    let tools = s.tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["list_events", "add_event", "tidy_up", "pay_invoice"]
    );
    let list = &tools[0];
    assert_eq!(list.read_only_hint, Some(true));
    assert_eq!(list.title.as_deref(), Some("List events"));
    assert_eq!(tools[1].read_only_hint, None);
    assert_eq!(tools[1].annotations, Value::Null);
    s.close().await;
    let seen = p.seen();
    assert_eq!(seen[0].method, "server/discover", "{seen:?}");
    assert!(
        !seen.iter().any(|x| x.method == "initialize"),
        "a modern server is never sent initialize: {seen:?}"
    );
    for x in &seen {
        assert_eq!(x.protocol_header.as_deref(), Some("2026-07-28"), "{x:?}");
        assert_eq!(
            x.mcp_method_header.as_deref(),
            Some(x.method.as_str()),
            "{x:?}"
        );
    }
}

#[tokio::test]
async fn falls_back_to_initialize_for_an_older_server() {
    let p = practice(Options {
        era: Era::Legacy,
        ..Options::default()
    })
    .await;
    let s = Server::new(&p.address(), None)
        .unwrap()
        .connect()
        .await
        .unwrap();
    assert_eq!(s.protocol().as_deref(), Some("2025-11-25"));
    let tools = s.tools().await.unwrap();
    assert_eq!(tools.len(), 4);
    let r = s.call("list_events", Map::new()).await.unwrap();
    assert!(r.text.contains("Cake orders"), "{r:?}");
    s.close().await;
    let methods: Vec<String> = p.seen().into_iter().map(|x| x.method).collect();
    assert!(methods.iter().any(|m| m == "initialize"), "{methods:?}");
}

#[tokio::test]
async fn calls_a_tool_and_reads_text() {
    let p = practice(Options::default()).await;
    let s = Server::new(&p.address(), None)
        .unwrap()
        .connect()
        .await
        .unwrap();
    let r = s
        .call("add_event", args(json!({"title": "Tea", "when": "Monday"})))
        .await
        .unwrap();
    assert_eq!(r.text, "Added Tea.");
    assert!(!r.is_error);
    assert!(r.sent_bytes > 0 && r.got_bytes > 0, "{r:?}");
    s.close().await;
    assert_eq!(
        p.tool_calls(),
        [(
            "add_event".to_owned(),
            json!({"title": "Tea", "when": "Monday"})
        )]
    );
    assert!(p.events().contains(&"Monday Tea".to_owned()));
    let call = p
        .seen()
        .into_iter()
        .find(|x| x.method == "tools/call")
        .unwrap();
    assert_eq!(call.mcp_name_header.as_deref(), Some("add_event"));
}

#[tokio::test]
async fn an_error_result_is_reported() {
    let p = practice(Options::default()).await;
    let s = Server::new(&p.address(), None)
        .unwrap()
        .connect()
        .await
        .unwrap();
    let r = s.call("add_event", Map::new()).await.unwrap();
    assert!(r.is_error);
    assert_eq!(r.text, "An event needs a title.");
    s.close().await;
}

#[tokio::test]
async fn sends_the_token_only_as_bearer() {
    let p = practice(Options {
        token: Some("practice-token-1".into()),
        ..Options::default()
    })
    .await;
    let s = Server::new(&p.address(), Some("practice-token-1".into()))
        .unwrap()
        .connect()
        .await
        .unwrap();
    s.tools().await.unwrap();
    s.close().await;
    for x in p.seen() {
        assert_eq!(x.authorization.as_deref(), Some("Bearer practice-token-1"));
        assert!(!x.args.to_string().contains("practice-token-1"));
    }
}

#[tokio::test]
async fn a_wrong_token_is_refused_in_plain_words() {
    let p = practice(Options {
        token: Some("right".into()),
        ..Options::default()
    })
    .await;
    let err = Server::new(&p.address(), Some("wrong".into()))
        .unwrap()
        .connect()
        .await
        .err()
        .expect("refused");
    assert_eq!(err, McpError::SignInNeeded);
    assert!(!err.to_string().contains("wrong"));
    let err = Server::new(&p.address(), None)
        .unwrap()
        .connect()
        .await
        .err()
        .expect("refused");
    assert_eq!(err, McpError::SignInNeeded);
}

#[test]
fn refuses_bad_addresses() {
    for bad in [
        "ftp://example.test/mcp",
        "http://example.test/mcp",
        "https://user:pw@example.test/mcp",
        "https://example.test/mcp#x",
        "example.test/mcp",
        "file:///etc/passwd",
        "",
    ] {
        assert!(
            matches!(check_address(bad), Err(McpError::BadAddress(_))),
            "{bad} should be refused"
        );
    }
    for good in [
        "https://example.test/mcp",
        "http://127.0.0.1:9/mcp",
        "http://localhost:9/mcp",
        "http://[::1]:9/mcp",
    ] {
        assert!(check_address(good).is_ok(), "{good} should be accepted");
    }
}

#[tokio::test]
async fn never_follows_a_redirect() {
    let target = practice(Options::default()).await;
    let p = practice(Options {
        redirect_to: Some(target.address()),
        ..Options::default()
    })
    .await;
    let r = Server::new(&p.address(), None).unwrap().connect().await;
    assert!(r.is_err(), "a redirect is not followed");
    assert_eq!(target.hits(), 0, "the redirect's target was never asked");
}

#[tokio::test]
async fn a_huge_answer_is_refused() {
    let p = practice(Options {
        huge_list: true,
        ..Options::default()
    })
    .await;
    let s = Server::new(&p.address(), None)
        .unwrap()
        .connect()
        .await
        .unwrap();
    assert_eq!(s.tools().await.err(), Some(McpError::TooBig));
    s.close().await;
}

#[tokio::test]
async fn a_silent_server_times_out() {
    let p = practice(Options {
        silent: true,
        ..Options::default()
    })
    .await;
    let limits = Limits {
        connect: Duration::from_millis(500),
        ..Limits::default()
    };
    let started = std::time::Instant::now();
    let err = Server::new(&p.address(), None)
        .unwrap()
        .with_limits(limits)
        .connect()
        .await
        .err()
        .expect("times out");
    assert_eq!(err, McpError::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn nothing_listening_is_unreachable() {
    // Held without listening, so that no other test's server gets this port.
    let held = tokio::net::TcpSocket::new_v4().unwrap();
    held.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = held.local_addr().unwrap().port();
    let err = Server::new(&format!("http://127.0.0.1:{port}/mcp"), None)
        .unwrap()
        .connect()
        .await
        .err()
        .expect("refused");
    assert_eq!(err, McpError::Unreachable);
}
