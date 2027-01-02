//! `music.play_mix`: "play my focus mix". The only argument is one of seven
//! fixed names, and only that name is sent over D-Bus. No track names, tags or
//! other library data are ever read here, so none can reach a model. Apps never
//! call this tool (it is not in `INVOCABLE`); only the ask router reaches it.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::tool::{ActionPlan, Outcome, Registry, Tool, ToolError};

/// The seven mix names, exactly as `org.pikkoos.Music1.PlayMix` accepts them.
pub const MIXES: [&str; 7] = [
    "recently_added",
    "on_repeat",
    "focus",
    "evening",
    "workout",
    "tamil",
    "hindi",
];

pub const BUS_NAME: &str = "org.pikkoos.Music1";
pub const OBJECT_PATH: &str = "/org/pikkoos/Music1";
pub const INTERFACE: &str = "org.pikkoos.Music1";
pub const METHOD: &str = "PlayMix";

/// What to say when the Music app is not there.
pub const NOT_INSTALLED: &str = "The Music app isn't installed, so I can't play a mix.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicBusError {
    /// No Music app on the session bus, and none to start.
    NotInstalled,
    Failed,
}

/// What a D-Bus error reply to `PlayMix` means: the bus knows no Music app
/// (none running and none it can start) is "not installed"; anything else is
/// a failure.
pub fn bus_error(name: &str) -> MusicBusError {
    match name {
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner" => MusicBusError::NotInstalled,
        _ => MusicBusError::Failed,
    }
}

/// What a failed `PlayMix` call means. zbus 6 reports the bus's own errors
/// (`ServiceUnknown`, `NameHasNoOwner`, ...) as `zbus::Error::FDO`, and any
/// other error reply as a `MethodError`: both carry the error's name.
#[cfg(target_os = "linux")]
pub fn call_error(e: &zbus::Error) -> MusicBusError {
    use zbus::DBusError;
    match e {
        zbus::Error::MethodError(name, _, _) => bus_error(name.as_str()),
        zbus::Error::FDO(e) => bus_error(e.name().as_str()),
        _ => MusicBusError::Failed,
    }
}

/// Calls `PlayMix` on the session bus.
#[async_trait]
pub trait MusicBus: Send + Sync {
    async fn play_mix(&self, mix: &str) -> Result<(), MusicBusError>;
}

/// The words people use for a mix.
fn mix_words(mix: &str) -> &str {
    match mix {
        "recently_added" => "recently added",
        "on_repeat" => "on repeat",
        other => other,
    }
}

fn mix_arg(args: &Value) -> Result<&'static str, ToolError> {
    let given = args.get("mix").and_then(Value::as_str).unwrap_or("");
    MIXES.iter().find(|m| **m == given).copied().ok_or_else(|| {
        ToolError::BadArgs(
            "I can play your recently added, on repeat, focus, evening, workout, Tamil or Hindi mix."
                .into(),
        )
    })
}

pub struct MusicPlayMix {
    bus: Arc<dyn MusicBus>,
}

impl MusicPlayMix {
    pub fn new(bus: Arc<dyn MusicBus>) -> Self {
        MusicPlayMix { bus }
    }
}

#[async_trait]
impl Tool for MusicPlayMix {
    fn name(&self) -> &'static str {
        "music.play_mix"
    }
    fn action(&self) -> &'static str {
        "music.play_mix"
    }
    fn description(&self) -> &'static str {
        "Play one of the user's music mixes. Pick the closest of the seven names; if none fits, do not use this tool."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "mix": { "type": "string", "enum": MIXES } },
            "required": ["mix"],
            "additionalProperties": false
        })
    }
    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let mix = mix_arg(args)?;
        Ok(ActionPlan {
            action: "music.play_mix".into(),
            summary: format!("Play your {} mix", mix_words(mix)),
            details: vec![],
            needs_undo: false,
            approve_label: None,
        })
    }
    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let mix = mix_arg(args)?;
        match self.bus.play_mix(mix).await {
            Ok(()) => Ok(Outcome::Done {
                message: format!("Playing your {} mix.", mix_words(mix)),
                result: None,
            }),
            Err(MusicBusError::NotInstalled) => Err(ToolError::Failed(NOT_INSTALLED.into())),
            Err(MusicBusError::Failed) => {
                Err(ToolError::Failed("I couldn't start the Music app.".into()))
            }
        }
    }
}

pub fn register(reg: &mut Registry, bus: Arc<dyn MusicBus>) {
    reg.register(Box::new(MusicPlayMix::new(bus)));
}

/// The Music app on the real session bus; the activation file starts it.
#[cfg(target_os = "linux")]
pub struct SessionMusicBus;

#[cfg(target_os = "linux")]
#[async_trait]
impl MusicBus for SessionMusicBus {
    async fn play_mix(&self, mix: &str) -> Result<(), MusicBusError> {
        use std::time::Duration;

        let call = async {
            let conn = zbus::Connection::session().await?;
            conn.call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE),
                METHOD,
                &(mix,),
            )
            .await
            .map(|_| ())
        };
        match tokio::time::timeout(Duration::from_secs(15), call).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(call_error(&e)),
            Err(_) => Err(MusicBusError::Failed),
        }
    }
}
