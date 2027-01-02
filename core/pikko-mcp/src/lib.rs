//! A small client for remote MCP servers, for agentd's connectors.
//!
//! It speaks Streamable HTTP, protocol 2026-07-28 first and 2025-11-25 for
//! older servers, through the official Rust SDK (`rmcp`, pinned). Each use
//! opens a fresh client ([`Server::connect`]), does its work and closes: no
//! connection is kept between calls.
//!
//! What it promises:
//! - Only `https` addresses, or `http` to this computer (`127.0.0.1`, `::1`,
//!   `localhost`). No user name or password in the address, no fragment.
//! - Redirects are never followed.
//! - A token goes only in the `Authorization: Bearer` header. It is never in
//!   an error, a log line or `Debug` output.
//! - Every step has a time limit, and an answer over [`Limits::max_answer`]
//!   bytes is refused.
//!
//! Everything a server says (names, descriptions, results) is data. This
//! crate only carries it; agentd decides what may be done with it.

use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ClientCapabilities, ClientConfig, Implementation,
    ProtocolVersion,
};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use rmcp::{ClientLifecycleMode, ClientServiceExt, RoleClient};
use serde_json::{Map, Value};

#[cfg(feature = "practice")]
pub mod practice;

/// The protocol revision tried first.
pub const PROTOCOL: &str = "2026-07-28";
/// The older revision used for servers that answer with the handshake era.
pub const PROTOCOL_LEGACY: &str = "2025-11-25";

/// How long each step may take, and how much a server may send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Connecting, the version check and listing tools.
    pub connect: Duration,
    /// One tool call.
    pub call: Duration,
    /// The largest answer accepted (a JSON body, or one event of a stream).
    pub max_answer: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            connect: Duration::from_secs(15),
            call: Duration::from_secs(60),
            max_answer: 1024 * 1024,
        }
    }
}

/// What went wrong, in plain words. Never carries a token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpError {
    #[error("{0}")]
    BadAddress(String),
    #[error("I couldn't reach that server.")]
    Unreachable,
    #[error(
        "That server needs a sign-in. Plutos can't sign in to servers yet; if the service gave you a token, add the server again with it."
    )]
    SignInNeeded,
    #[error("That server didn't answer like an MCP server.")]
    NotMcp,
    #[error("That server took too long to answer.")]
    TimedOut,
    #[error("That server sent more than Plutos accepts.")]
    TooBig,
    #[error("That tool asked for more information, which Plutos can't give it yet.")]
    NeedsInput,
}

/// One tool as the server describes it. Every field is the server's word.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    /// The tool's input schema (a JSON object).
    pub input_schema: Value,
    /// The server's `readOnlyHint`, if it gave one. A hint, not a promise.
    pub read_only_hint: Option<bool>,
    /// The annotations as sent (`Null` when none), for noticing a change.
    pub annotations: Value,
}

/// What one call gave back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallResult {
    /// The text parts, joined; anything else is named in brackets.
    pub text: String,
    /// The server said the tool failed (`isError`).
    pub is_error: bool,
    /// Bytes of arguments sent.
    pub sent_bytes: usize,
    /// Bytes of result received (as JSON).
    pub got_bytes: usize,
}

/// A remote MCP server: its checked address and the person's token, if any.
#[derive(Clone)]
pub struct Server {
    url: reqwest::Url,
    token: Option<String>,
    limits: Limits,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("url", &self.url.as_str())
            .field("token", &self.token.as_ref().map(|_| "[hidden]"))
            .finish()
    }
}

/// True when the address names this computer: `localhost`, or a loopback IP.
fn is_loopback(url: &reqwest::Url) -> bool {
    let Some(h) = url.host_str() else {
        return false;
    };
    let h = h.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost")
        || h.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
}

/// Checks an address the person typed. `https`, or `http` only to this
/// computer; no user name, password or fragment.
pub fn check_address(address: &str) -> Result<reqwest::Url, McpError> {
    let bad = |why: &str| McpError::BadAddress(why.to_owned());
    let address = address.trim();
    if address.len() > 2048 {
        return Err(bad("That address is too long."));
    }
    let url = reqwest::Url::parse(address)
        .map_err(|_| bad("That isn't a web address. It starts with https://"))?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(bad("That address has no server name."));
    }
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        "http" => {
            return Err(bad(
                "Plutos only connects to servers over https, unless the server runs on this computer.",
            ));
        }
        _ => return Err(bad("That address has to start with https://")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad(
            "Leave the user name and password out of the address. Add a token instead.",
        ));
    }
    if url.fragment().is_some() {
        return Err(bad(
            "That address has a # part, which a server address can't have.",
        ));
    }
    Ok(url)
}

/// The words in an error and the errors under it, for telling kinds apart.
fn chain_text(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut next = e.source();
    while let Some(s) = next {
        out.push_str(" | ");
        out.push_str(&s.to_string());
        next = s.source();
    }
    out
}

/// Sorts a failure into the few kinds the person is told about.
/// What a failed start means. The transport's own error isn't the start
/// error's `source`, so it is read on its own: reqwest says plainly whether
/// nothing answered or it took too long.
fn classify_start(e: &rmcp::service::ClientInitializeError) -> McpError {
    if let rmcp::service::ClientInitializeError::TransportError { error, .. } = e {
        let inner: &(dyn std::error::Error + 'static) = error.error.as_ref();
        if let Some(kind) = network_kind(inner) {
            return kind;
        }
        return classify(&format!("{e} | {}", chain_text(inner)));
    }
    classify(&chain_text(e))
}

/// `Unreachable` or `TimedOut` when a reqwest error in the chain says so.
fn network_kind(e: &(dyn std::error::Error + 'static)) -> Option<McpError> {
    let mut next = Some(e);
    while let Some(err) = next {
        if let Some(r) = err.downcast_ref::<reqwest::Error>() {
            if r.is_timeout() {
                return Some(McpError::TimedOut);
            }
            if r.is_connect() {
                return Some(McpError::Unreachable);
            }
        }
        next = err.source();
    }
    None
}

fn classify(text: &str) -> McpError {
    let t = text.to_ascii_lowercase();
    if t.contains("exceeded the maximum size") || t.contains("too large") || t.contains("too big") {
        McpError::TooBig
    } else if t.contains("auth required")
        || t.contains("401")
        || t.contains("unauthorized")
        || t.contains("insufficient scope")
    {
        McpError::SignInNeeded
    } else if t.contains("timed out") || t.contains("timeout") {
        McpError::TimedOut
    } else if t.contains("connect")
        || t.contains("dns")
        || t.contains("transport closed")
        || t.contains("channel closed")
        || t.contains("connection")
    {
        McpError::Unreachable
    } else {
        McpError::NotMcp
    }
}

impl Server {
    /// A server at `address` (checked with [`check_address`]), with the
    /// person's token if they gave one.
    pub fn new(address: &str, token: Option<String>) -> Result<Server, McpError> {
        Ok(Server {
            url: check_address(address)?,
            token: token.filter(|t| !t.trim().is_empty()),
            limits: Limits::default(),
        })
    }

    pub fn with_limits(mut self, limits: Limits) -> Server {
        self.limits = limits;
        self
    }

    /// The address as checked.
    pub fn address(&self) -> &str {
        self.url.as_str()
    }

    /// The server's host name, without a port.
    pub fn host(&self) -> String {
        self.url.host_str().unwrap_or_default().to_owned()
    }

    fn http_client(&self) -> Result<reqwest::Client, McpError> {
        let local = is_loopback(&self.url);
        let mut b = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(self.limits.connect)
            .user_agent(concat!("plutos-connectors/", env!("CARGO_PKG_VERSION")));
        // Nothing for a server on this computer goes through a proxy.
        if local {
            b = b.no_proxy();
        }
        b.build().map_err(|_| McpError::Unreachable)
    }

    /// Opens a client: the version check (`server/discover`, or the older
    /// `initialize` handshake for a server of that era).
    pub async fn connect(&self) -> Result<Session, McpError> {
        let mut config = StreamableHttpClientTransportConfig::with_uri(self.url.as_str())
            .max_json_response_size(self.limits.max_answer)
            .max_sse_event_size(self.limits.max_answer)
            .max_error_response_size(4096);
        if let Some(t) = &self.token {
            config = config.auth_header(t.clone());
        }
        let transport = StreamableHttpClientTransport::with_client(self.http_client()?, config);
        let client_info = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("Plutos", env!("CARGO_PKG_VERSION")),
        );
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        };
        let started = tokio::time::timeout(
            self.limits.connect,
            client_info.serve_with_lifecycle(transport, lifecycle),
        )
        .await
        .map_err(|_| McpError::TimedOut)?;
        match started {
            Ok(client) => Ok(Session {
                client,
                limits: self.limits,
            }),
            Err(e) if e.is_authorization_required() => Err(McpError::SignInNeeded),
            Err(e) => match classify_start(&e) {
                // The transport's worker logs why a request failed and
                // ends the stream, so the start error only says it closed:
                // a plain connection says whether anything listens there.
                McpError::NotMcp if !self.listening().await => Err(McpError::Unreachable),
                kind => Err(kind),
            },
        }
    }

    /// Whether anything accepts a connection at the server's host and port
    /// (asked only after a start failed, to tell "nothing there" from "not
    /// MCP"). Nothing is sent.
    async fn listening(&self) -> bool {
        let Some(host) = self.url.host_str() else {
            return false;
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let Some(port) = self.url.port_or_known_default() else {
            return false;
        };
        let wait = self.limits.connect.min(Duration::from_secs(5));
        matches!(
            tokio::time::timeout(wait, tokio::net::TcpStream::connect((host, port))).await,
            Ok(Ok(_))
        )
    }
}

/// An open client. Close it with [`Session::close`] when done.
pub struct Session {
    client: RunningService<RoleClient, ClientConfig>,
    limits: Limits,
}

impl Session {
    /// The name the server gives itself, if it gave one. Its own word.
    pub fn server_name(&self) -> Option<String> {
        let info = self.client.peer_info()?;
        let imp = info.server_info.as_ref()?;
        Some(imp.title.clone().unwrap_or_else(|| imp.name.clone()))
    }

    /// The protocol revision this session speaks.
    pub fn protocol(&self) -> Option<String> {
        self.client
            .peer_info()
            .map(|i| i.protocol_version.to_string())
    }

    /// Every tool the server offers now (all pages).
    pub async fn tools(&self) -> Result<Vec<ToolInfo>, McpError> {
        let listed = tokio::time::timeout(self.limits.connect, self.client.list_all_tools())
            .await
            .map_err(|_| McpError::TimedOut)?
            .map_err(|e| classify(&chain_text(&e)))?;
        Ok(listed
            .into_iter()
            .map(|t| {
                let annotations = t
                    .annotations
                    .as_ref()
                    .and_then(|a| serde_json::to_value(a).ok())
                    .unwrap_or(Value::Null);
                ToolInfo {
                    name: t.name.to_string(),
                    title: t
                        .title
                        .clone()
                        .or_else(|| t.annotations.as_ref().and_then(|a| a.title.clone())),
                    description: t.description.as_ref().map(|d| d.to_string()),
                    input_schema: Value::Object((*t.input_schema).clone()),
                    read_only_hint: t.annotations.as_ref().and_then(|a| a.read_only_hint),
                    annotations,
                }
            })
            .collect())
    }

    /// Calls one tool with these arguments.
    pub async fn call(&self, tool: &str, args: Map<String, Value>) -> Result<CallResult, McpError> {
        let sent_bytes = serde_json::to_vec(&args).map(|b| b.len()).unwrap_or(0);
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(args);
        let answer = tokio::time::timeout(self.limits.call, self.client.call_tool_once(params))
            .await
            .map_err(|_| McpError::TimedOut)?
            .map_err(|e| classify(&chain_text(&e)))?;
        let result = match answer {
            CallToolResponse::Complete(r) => r,
            _ => return Err(McpError::NeedsInput),
        };
        let got_bytes = serde_json::to_vec(&result).map(|b| b.len()).unwrap_or(0);
        let mut parts = Vec::new();
        for block in &result.content {
            match block.as_text() {
                Some(t) => parts.push(t.text.clone()),
                None => parts.push("[something that isn't text]".to_owned()),
            }
        }
        if parts.is_empty()
            && let Some(s) = &result.structured_content
        {
            parts.push(s.to_string());
        }
        Ok(CallResult {
            text: parts.join("\n"),
            is_error: result.is_error == Some(true),
            sent_bytes,
            got_bytes,
        })
    }

    /// Closes the client.
    pub async fn close(self) {
        let _ = self.client.cancel().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_names_the_kinds() {
        assert_eq!(
            classify("HTTP response body exceeded the maximum size of 64 bytes"),
            McpError::TooBig
        );
        assert_eq!(classify("Auth required"), McpError::SignInNeeded);
        assert_eq!(
            classify("error sending request: connection refused"),
            McpError::Unreachable
        );
        assert_eq!(classify("something odd"), McpError::NotMcp);
    }

    #[test]
    fn debug_hides_the_token() {
        let s = Server::new("https://example.test/mcp", Some("tok-123456".into())).unwrap();
        let d = format!("{s:?}");
        assert!(!d.contains("tok-123456"), "{d}");
        assert!(d.contains("[hidden]"), "{d}");
    }
}
