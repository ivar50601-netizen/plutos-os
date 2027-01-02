//! Settings, Connectors (SPEC-0033): the remote MCP servers the assistant
//! may use, answered through agentd. The page lists, removes, allows changes
//! and accepts changed tools. Adding is on For developers: the host asks for
//! the address and a token in its own window and calls [`add`]; neither goes
//! through the page.

use pikko_app_bridge::{AiConnector, AiConnectorKind, AiConnectorTool, AiConnectorsReply};
use pikko_ipc::{ConnectorKind, ConnectorsView, Request, Response, SecretString};
use pikko_syscore::text::clean_label;
use serde_json::Value;

use super::ai::AgentPort;

const BAD_REPLY: &str = "I couldn't understand Plutos's assistant's answer.";
const FAILED: &str = "Plutos's assistant couldn't do that.";
const NO_CONNECTORS: &str =
    "This version of Plutos's assistant can't use connectors yet. Update Plutos and try again.";
pub const EMPTY_ADDRESS: &str = "Type the server's address.";
const MESSAGE_MAX: usize = 300;
const NAME_MAX: usize = 60;
const ADDRESS_MAX: usize = 2048;

fn kind(k: ConnectorKind) -> AiConnectorKind {
    match k {
        ConnectorKind::Read => AiConnectorKind::Read,
        ConnectorKind::Change => AiConnectorKind::Change,
        ConnectorKind::Send => AiConnectorKind::Send,
        ConnectorKind::Delete => AiConnectorKind::Delete,
        ConnectorKind::Pay => AiConnectorKind::Pay,
    }
}

fn reply(v: ConnectorsView) -> AiConnectorsReply {
    let clean = |s: &str, max: usize| clean_label(s, max);
    AiConnectorsReply {
        connectors: v
            .connectors
            .into_iter()
            .map(|c| AiConnector {
                id: c.id,
                name: clean(&c.name, NAME_MAX),
                address: clean(&c.address, ADDRESS_MAX),
                has_token: c.has_token,
                changes_allowed: c.changes_allowed,
                changed: c.changed,
                tools: c
                    .tools
                    .into_iter()
                    .map(|t| AiConnectorTool {
                        name: clean(&t.name, NAME_MAX * 2),
                        title: t.title.map(|s| clean(&s, NAME_MAX * 2)),
                        kind: kind(t.kind),
                        usable: t.usable,
                        note: t.note.map(|s| clean(&s, MESSAGE_MAX)),
                    })
                    .collect(),
            })
            .collect(),
        device_only: v.device_only,
        message: v.message.map(|m| clean(&m, MESSAGE_MAX)),
    }
}

/// Sends `req` and gives the list back as the page reads it.
async fn ask(agent: &dyn AgentPort, req: Request) -> Result<Value, String> {
    match agent.call(req).await? {
        Response::Connectors(v) => serde_json::to_value(reply(v)).map_err(|_| BAD_REPLY.into()),
        Response::Refused { message, .. } | Response::Error { message } => {
            // An agentd from before connectors doesn't know the request.
            if message == "I didn't understand that request." {
                return Err(NO_CONNECTORS.into());
            }
            let m = clean_label(&message, MESSAGE_MAX);
            Err(if m.trim().is_empty() {
                FAILED.into()
            } else {
                m
            })
        }
        _ => Err(BAD_REPLY.into()),
    }
}

pub async fn list(agent: &dyn AgentPort) -> Result<Value, String> {
    ask(agent, Request::ConnectorList).await
}

pub async fn remove(agent: &dyn AgentPort, id: String) -> Result<Value, String> {
    ask(agent, Request::ConnectorRemove { id }).await
}

pub async fn allow_changes(agent: &dyn AgentPort, id: String, on: bool) -> Result<Value, String> {
    ask(agent, Request::ConnectorAllowChanges { id, on }).await
}

pub async fn refresh(agent: &dyn AgentPort, id: String) -> Result<Value, String> {
    ask(agent, Request::ConnectorRefresh { id }).await
}

/// Adds the server the host's window was given. An empty address is
/// refused before anything is sent; an empty token is no token.
pub async fn add(
    agent: &dyn AgentPort,
    address: &str,
    token: Option<SecretString>,
) -> Result<Value, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err(EMPTY_ADDRESS.into());
    }
    let token = token.filter(|t| !t.expose().trim().is_empty()).map(|t| {
        if t.expose().trim().len() == t.expose().len() {
            t
        } else {
            SecretString::new(t.expose().trim())
        }
    });
    ask(
        agent,
        Request::ConnectorAdd {
            address: address.to_owned(),
            token,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use pikko_ipc::{ConnectorToolView, ConnectorView};
    use std::cell::RefCell;

    struct Fake {
        sent: RefCell<Vec<Request>>,
        answer: Response,
    }

    #[async_trait(?Send)]
    impl AgentPort for Fake {
        async fn call(&self, req: Request) -> Result<Response, String> {
            self.sent.borrow_mut().push(req);
            Ok(self.answer.clone())
        }
    }

    fn view() -> ConnectorsView {
        ConnectorsView {
            connectors: vec![ConnectorView {
                id: "local".into(),
                name: "Practice\u{202e} calendar".into(),
                address: "http://127.0.0.1:1/mcp".into(),
                has_token: true,
                changes_allowed: false,
                added_unix: 1,
                changed: false,
                tools: vec![ConnectorToolView {
                    name: "add_event".into(),
                    title: None,
                    kind: ConnectorKind::Change,
                    usable: false,
                    note: Some("Allow changes to use it.".into()),
                }],
            }],
            device_only: false,
            message: Some("Added.".into()),
        }
    }

    fn fake(answer: Response) -> Fake {
        Fake {
            sent: RefCell::new(Vec::new()),
            answer,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_list_reads_as_the_page_wants_it() {
        let f = fake(Response::Connectors(view()));
        let v: AiConnectorsReply = serde_json::from_value(list(&f).await.unwrap()).unwrap();
        assert_eq!(v.connectors[0].id, "local");
        assert!(
            !v.connectors[0].name.contains('\u{202e}'),
            "bidi controls are dropped"
        );
        assert_eq!(v.connectors[0].tools[0].kind, AiConnectorKind::Change);
        assert_eq!(f.sent.borrow()[0], Request::ConnectorList);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn add_trims_and_drops_an_empty_token() {
        let f = fake(Response::Connectors(view()));
        add(
            &f,
            "  https://example.com/mcp \n",
            Some(SecretString::new("  ")),
        )
        .await
        .unwrap();
        assert_eq!(
            f.sent.borrow()[0],
            Request::ConnectorAdd {
                address: "https://example.com/mcp".into(),
                token: None
            }
        );
        let f = fake(Response::Connectors(view()));
        add(
            &f,
            "https://example.com/mcp",
            Some(SecretString::new(" t \n")),
        )
        .await
        .unwrap();
        let Request::ConnectorAdd { token: Some(t), .. } = &f.sent.borrow()[0] else {
            panic!()
        };
        assert_eq!(t.expose(), "t");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_empty_address_sends_nothing() {
        let f = fake(Response::Connectors(view()));
        assert_eq!(add(&f, "  ", None).await.unwrap_err(), EMPTY_ADDRESS);
        assert!(f.sent.borrow().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn refusals_are_agentds_words_and_an_old_agentd_is_named() {
        let f = fake(Response::Refused {
            message: "That server is already added, as Practice calendar.".into(),
            place: None,
        });
        assert!(
            remove(&f, "local".into())
                .await
                .unwrap_err()
                .contains("already added")
        );
        let f = fake(Response::Error {
            message: "I didn't understand that request.".into(),
        });
        assert_eq!(list(&f).await.unwrap_err(), NO_CONNECTORS);
    }
}
