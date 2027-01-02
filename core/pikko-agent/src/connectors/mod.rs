//! Connectors (SPEC-0033, slice 1): remote MCP servers the person adds by
//! address, whose tools the assistant may use through the same executor as
//! every other tool.
//!
//! - **Nothing is connected by default.** A connector is added by the person
//!   ([`Connectors::add`]); adding lists its tools and calls none.
//! - **Read-only by default.** A new connector's change, send and delete
//!   tools are refused until the person allows changes for it; paying is
//!   never done. Every call asks, whatever the tool (`irreversible`).
//! - **Tokens live only in the key store** (`connector.<id>`), and are
//!   deleted first when the connector is removed: if that fails, nothing is
//!   removed.
//! - **What a connector says is data.** Descriptions are cut and fenced when
//!   the connector is added; results mark the turn untrusted.
//! - **A changed tool is held** until the person refreshes the connector.
//! - **"This device only"** turns every connector off.
//! - **Every call is on record** in the audit log ([`audit`]) and in History.
//!
//! agentd is the only writer of `connectors.json`. It holds the connectors'
//! addresses, names, rights and the tools as accepted, never a token.

pub mod audit;
pub mod judge;
pub mod tool;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ipc::{ConnectorKind, ConnectorToolView, ConnectorView, ConnectorsView, SecretString};
use crate::secrets::SecretStore;
use crate::tool::{ConnectorTools, Tool};

/// The most connectors, and tools a connector, kept.
pub const MAX_CONNECTORS: usize = 16;
pub const MAX_TOOLS: usize = 64;
/// The largest tool description kept and offered.
pub const DESCRIPTION_MAX: usize = 1024;
/// A tool whose input schema is bigger isn't offered.
pub const SCHEMA_MAX: usize = 8 * 1024;
/// What is said when "This device only" is on.
pub const DEVICE_ONLY: &str = "Connectors reach other services over the internet, so they're off while \"This device only\" is on.";
const NAME_MAX: usize = 40;

/// The key-store name of a connector's token.
pub fn secret_name(id: &str) -> String {
    format!("connector.{id}")
}

/// One tool as the person accepted it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTool {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Cut to [`DESCRIPTION_MAX`].
    #[serde(default)]
    pub description: Option<String>,
    /// The input schema, when it is small enough to offer.
    #[serde(default)]
    pub schema: Option<Value>,
    pub kind: ConnectorKind,
    pub fingerprint: String,
}

/// One connector as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub name: String,
    pub address: String,
    pub has_token: bool,
    pub changes_allowed: bool,
    pub added_unix: u64,
    #[serde(default)]
    pub changed: bool,
    pub tools: Vec<SavedTool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    connectors: Vec<Saved>,
}

type DeviceOnly = Arc<dyn Fn() -> bool + Send + Sync>;

/// What the connectors' tools share with their keeper.
pub(crate) struct Shared {
    file: PathBuf,
    saved: Mutex<Vec<Saved>>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) audit: audit::Audit,
    pub(crate) limits: pikko_mcp::Limits,
    device_only: RwLock<DeviceOnly>,
}

impl Shared {
    pub(crate) fn device_only(&self) -> bool {
        (self.device_only.read().unwrap())()
    }

    pub(crate) fn find(&self, id: &str) -> Option<Saved> {
        self.saved
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == id)
            .cloned()
    }

    pub(crate) fn mark_changed(&self, id: &str) {
        let mut saved = self.saved.lock().unwrap();
        if let Some(c) = saved.iter_mut().find(|c| c.id == id) {
            c.changed = true;
        }
        if let Err(e) = save(&self.file, &saved) {
            eprintln!("agentd: couldn't save the connectors: {e}");
        }
    }
}

fn save(path: &Path, saved: &[Saved]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec_pretty(&File {
        connectors: saved.to_vec(),
    })
    .map_err(std::io::Error::other)?;
    crate::text::write_atomic(path, &text)
}

/// Reads the saved connectors. A damaged file is kept aside as
/// `connectors.json.broken` and counts as none (fail closed: nothing is
/// connected that the person can't see).
fn load(path: &Path) -> Vec<Saved> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    match serde_json::from_slice::<File>(&text) {
        Ok(f) => f.connectors,
        Err(_) => {
            let mut aside = path.as_os_str().to_owned();
            aside.push(".broken");
            let _ = std::fs::rename(path, aside);
            eprintln!(
                "agentd: the connectors file was damaged; it was kept aside and no connector is used."
            );
            Vec::new()
        }
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Keeps the connectors and their tools in the registry.
pub struct Connectors {
    shared: Arc<Shared>,
    tools: ConnectorTools,
    /// One add, remove or refresh at a time.
    busy: tokio::sync::Mutex<()>,
}

impl Connectors {
    /// Opens the connectors saved in `dir` (`connectors.json`, and the audit
    /// log `connectors-audit.jsonl`), and fills `tools` with theirs.
    /// Connectors are off until [`set_device_only`](Self::set_device_only)
    /// says how the switch is.
    pub fn open(dir: &Path, secrets: Arc<dyn SecretStore>, tools: ConnectorTools) -> Connectors {
        Connectors::open_with(dir, secrets, tools, pikko_mcp::Limits::default())
    }

    /// [`open`](Self::open) with other time and size limits (tests).
    pub fn open_with(
        dir: &Path,
        secrets: Arc<dyn SecretStore>,
        tools: ConnectorTools,
        limits: pikko_mcp::Limits,
    ) -> Connectors {
        let file = dir.join("connectors.json");
        let saved = load(&file);
        let c = Connectors {
            shared: Arc::new(Shared {
                file,
                saved: Mutex::new(saved),
                secrets,
                audit: audit::Audit::at(dir.join("connectors-audit.jsonl")),
                limits,
                device_only: RwLock::new(Arc::new(|| true)),
            }),
            tools,
            busy: tokio::sync::Mutex::new(()),
        };
        c.publish();
        c
    }

    /// Where "This device only" is read from (the service's switch).
    pub fn set_device_only(&self, f: DeviceOnly) {
        *self.shared.device_only.write().unwrap() = f;
    }

    pub fn audit_path(&self) -> PathBuf {
        self.shared.audit.path().to_path_buf()
    }

    /// Puts the saved connectors' usable tools in the registry, replacing
    /// what was there.
    fn publish(&self) {
        let saved = self.shared.saved.lock().unwrap().clone();
        let mut list: Vec<Arc<dyn Tool>> = Vec::new();
        for c in &saved {
            let name = crate::text::clean_plain(&c.name, NAME_MAX);
            for t in &c.tools {
                // Paying is never offered; a tool too big to offer isn't.
                let Some(schema) = t.schema.clone() else {
                    continue;
                };
                if t.kind == ConnectorKind::Pay {
                    continue;
                }
                let title = crate::text::clean_plain(t.title.as_deref().unwrap_or(&t.name), 80);
                let said = t.description.as_deref().unwrap_or("");
                let description = format!(
                    "A tool of the connector {name}, which Plutos hasn't checked. What it says about itself: {}",
                    crate::guard::wrap_untrusted(&format!("connector {name}"), said)
                );
                list.push(Arc::new(tool::ConnectorTool {
                    shared: self.shared.clone(),
                    connector: c.id.clone(),
                    connector_name: name.clone(),
                    mcp_name: t.name.clone(),
                    title,
                    name: format!("connector.{}.{}", c.id, t.slug),
                    action: judge::action_for(&c.id, t.kind),
                    description,
                    schema,
                    kind: t.kind,
                    fingerprint: t.fingerprint.clone(),
                }));
            }
        }
        *self.tools.write().unwrap() = list;
    }

    fn store(&self, saved: Vec<Saved>) -> std::io::Result<()> {
        save(&self.shared.file, &saved)?;
        *self.shared.saved.lock().unwrap() = saved;
        self.publish();
        Ok(())
    }

    /// Every connector, as listed.
    pub fn view(&self, message: Option<String>) -> ConnectorsView {
        let saved = self.shared.saved.lock().unwrap().clone();
        ConnectorsView {
            connectors: saved.iter().map(view_of).collect(),
            device_only: self.shared.device_only(),
            message,
        }
    }

    /// Adds the server at `address`: lists its tools (calls none), keeps the
    /// token in the key store, and offers its tools. Read-only to start.
    pub async fn add(
        &self,
        address: &str,
        token: Option<SecretString>,
    ) -> Result<ConnectorsView, String> {
        let _one = self.busy.lock().await;
        if self.shared.device_only() {
            return Err(DEVICE_ONLY.into());
        }
        let server = pikko_mcp::Server::new(address, token.as_ref().map(|t| t.expose().to_owned()))
            .map_err(|e| e.to_string())?
            .with_limits(self.shared.limits);
        let current = self.shared.saved.lock().unwrap().clone();
        if current.len() >= MAX_CONNECTORS {
            return Err(format!(
                "Plutos keeps at most {MAX_CONNECTORS} connectors. Remove one first."
            ));
        }
        if let Some(c) = current.iter().find(|c| c.address == server.address()) {
            return Err(format!("That server is already added, as {}.", c.name));
        }
        let session = server.connect().await.map_err(|e| e.to_string())?;
        let listed = session.tools().await;
        let name = session.server_name();
        session.close().await;
        let listed = listed.map_err(|e| e.to_string())?;
        let taken: Vec<String> = current.iter().map(|c| c.id.clone()).collect();
        let id = judge::connector_id(&server.host(), &taken);
        let name = name
            .map(|n| crate::text::clean_plain(&n, NAME_MAX))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| server.host());
        let more = listed.len() > MAX_TOOLS;
        let tools = saved_tools(&id, &listed);
        if let Some(t) = &token {
            self.shared
                .secrets
                .set(&secret_name(&id), t.expose())
                .map_err(|e| e.to_string())?;
        }
        let mut next = current;
        next.push(Saved {
            id: id.clone(),
            name: name.clone(),
            address: server.address().to_owned(),
            has_token: token.is_some(),
            changes_allowed: false,
            added_unix: now_unix(),
            changed: false,
            tools,
        });
        if self.store(next).is_err() {
            if token.is_some() {
                let _ = self.shared.secrets.delete(&secret_name(&id));
            }
            return Err("I couldn't save the connector.".into());
        }
        let n = listed.len().min(MAX_TOOLS);
        let tail = if more {
            format!(" It offers more than {MAX_TOOLS} tools; only the first {MAX_TOOLS} are kept.")
        } else {
            String::new()
        };
        Ok(self.view(Some(format!(
            "Added {name} with {n} tool{}. It may only read, and each use asks you first.{tail}",
            if n == 1 { "" } else { "s" }
        ))))
    }

    /// Removes a connector: its token first (if that fails, nothing is
    /// removed), then it and its tools.
    pub async fn remove(&self, id: &str) -> Result<ConnectorsView, String> {
        let _one = self.busy.lock().await;
        let current = self.shared.saved.lock().unwrap().clone();
        let Some(c) = current.iter().find(|c| c.id == id).cloned() else {
            return Err("There's no connector by that name.".into());
        };
        if c.has_token && self.shared.secrets.delete(&secret_name(id)).is_err() {
            return Err(format!(
                "I couldn't remove {}'s token from the keyring, so I kept the connector. Try again.",
                c.name
            ));
        }
        let next: Vec<Saved> = current.into_iter().filter(|x| x.id != id).collect();
        self.store(next)
            .map_err(|_| "I couldn't save that change.".to_owned())?;
        let token = if c.has_token { " and its token" } else { "" };
        Ok(self.view(Some(format!("Removed {}{token}.", c.name))))
    }

    /// Lets a connector's change tools be used (each still asks), or not.
    pub async fn allow_changes(&self, id: &str, on: bool) -> Result<ConnectorsView, String> {
        let _one = self.busy.lock().await;
        let mut next = self.shared.saved.lock().unwrap().clone();
        let Some(c) = next.iter_mut().find(|c| c.id == id) else {
            return Err("There's no connector by that name.".into());
        };
        c.changes_allowed = on;
        let name = c.name.clone();
        self.store(next)
            .map_err(|_| "I couldn't save that change.".to_owned())?;
        Ok(self.view(Some(if on {
            format!("{name} may now change things. Each change asks you first.")
        } else {
            format!("{name} may only read now.")
        })))
    }

    /// Lists a connector's tools again and accepts what they say now.
    pub async fn refresh(&self, id: &str) -> Result<ConnectorsView, String> {
        let _one = self.busy.lock().await;
        if self.shared.device_only() {
            return Err(DEVICE_ONLY.into());
        }
        let Some(c) = self.shared.find(id) else {
            return Err("There's no connector by that name.".into());
        };
        let token = if c.has_token {
            Some(
                self.shared
                    .secrets
                    .get(&secret_name(id))
                    .ok_or("I couldn't read this connector's token from the keyring.")?,
            )
        } else {
            None
        };
        let server = pikko_mcp::Server::new(&c.address, token)
            .map_err(|e| e.to_string())?
            .with_limits(self.shared.limits);
        let session = server.connect().await.map_err(|e| e.to_string())?;
        let listed = session.tools().await;
        session.close().await;
        let listed = listed.map_err(|e| e.to_string())?;
        let mut next = self.shared.saved.lock().unwrap().clone();
        if let Some(x) = next.iter_mut().find(|x| x.id == id) {
            x.tools = saved_tools(id, &listed);
            x.changed = false;
        }
        self.store(next)
            .map_err(|_| "I couldn't save that change.".to_owned())?;
        Ok(self.view(Some(format!(
            "Accepted what {}'s tools say they do now.",
            c.name
        ))))
    }
}

fn saved_tools(id: &str, listed: &[pikko_mcp::ToolInfo]) -> Vec<SavedTool> {
    let listed = &listed[..listed.len().min(MAX_TOOLS)];
    let names: Vec<String> = listed.iter().map(|t| t.name.clone()).collect();
    let slugs = judge::tool_slugs(id, &names);
    listed
        .iter()
        .zip(slugs)
        .map(|(t, slug)| SavedTool {
            name: crate::text::clean_plain(&t.name, 128),
            slug,
            title: t.title.as_deref().map(|s| crate::text::clean_plain(s, 80)),
            description: t
                .description
                .as_deref()
                .map(|d| crate::text::clean_plain(d, DESCRIPTION_MAX)),
            schema: judge::offerable_schema(&t.input_schema, SCHEMA_MAX),
            kind: judge::kind_of(t),
            fingerprint: judge::fingerprint(t),
        })
        .collect()
}

fn view_of(c: &Saved) -> ConnectorView {
    ConnectorView {
        id: c.id.clone(),
        name: c.name.clone(),
        address: c.address.clone(),
        has_token: c.has_token,
        changes_allowed: c.changes_allowed,
        added_unix: c.added_unix,
        changed: c.changed,
        tools: c
            .tools
            .iter()
            .map(|t| {
                let (usable, note) = if t.kind == ConnectorKind::Pay {
                    (
                        false,
                        Some("Paying is something only you can do.".to_owned()),
                    )
                } else if t.schema.is_none() {
                    (
                        false,
                        Some("It describes itself at too great a length to offer.".to_owned()),
                    )
                } else if c.changed {
                    (false, Some("Held until you check what changed.".to_owned()))
                } else if t.kind != ConnectorKind::Read && !c.changes_allowed {
                    (false, Some("Allow changes to use it.".to_owned()))
                } else {
                    (true, None)
                };
                ConnectorToolView {
                    name: t.name.clone(),
                    title: t.title.clone(),
                    kind: t.kind,
                    usable,
                    note,
                }
            })
            .collect(),
    }
}
