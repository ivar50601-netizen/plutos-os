use std::sync::Arc;

use async_trait::async_trait;
use pikko_agent::tool::{Registry, ToolCall};
use pikko_agent::tools::music::{self, MusicBus, MusicBusError, NOT_INSTALLED, bus_error};
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy, Submit};
use serde_json::json;

struct FakeMusic(MusicBusError);

#[async_trait]
impl MusicBus for FakeMusic {
    async fn play_mix(&self, _mix: &str) -> Result<(), MusicBusError> {
        Err(self.0.clone())
    }
}

fn executor(bus: FakeMusic) -> Executor {
    let mut reg = Registry::new();
    music::register(&mut reg, Arc::new(bus));
    let dir = tempfile::tempdir().unwrap();
    Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(dir.path().join("staging"))),
    )
}

fn focus() -> ToolCall {
    ToolCall {
        tool: "music.play_mix".into(),
        args: json!({"mix": "focus"}),
    }
}

#[test]
fn a_bus_without_the_music_app_means_not_installed() {
    for name in [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
    ] {
        assert_eq!(bus_error(name), MusicBusError::NotInstalled, "{name}");
    }
    for name in [
        "org.freedesktop.DBus.Error.NoReply",
        "org.freedesktop.DBus.Error.Failed",
        "org.pikkoos.Music1.Error.NoSuchMix",
    ] {
        assert_eq!(bus_error(name), MusicBusError::Failed, "{name}");
    }
}

#[tokio::test]
async fn no_music_app_is_said_as_not_installed() {
    let ex = executor(FakeMusic(MusicBusError::NotInstalled));
    match ex.submit(focus(), false).await {
        Submit::Refused(message) => assert_eq!(message, NOT_INSTALLED),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn another_failure_is_not_said_as_not_installed() {
    let ex = executor(FakeMusic(MusicBusError::Failed));
    match ex.submit(focus(), false).await {
        Submit::Refused(message) => assert_eq!(message, "I couldn't start the Music app."),
        other => panic!("{other:?}"),
    }
}

/// On a real session bus with no Music app (none running, none it can
/// start), the agent says it isn't installed. zbus 6 reports the bus's
/// `ServiceUnknown` as `zbus::Error::FDO`, not as a `MethodError`. Needs a
/// session bus: the rig's `with-bus.sh` gives one.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn with_no_music_app_on_the_bus_it_is_not_installed() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("note: no session bus here, so nothing to ask; run it under with-bus.sh");
        return;
    }
    assert_eq!(
        music::SessionMusicBus.play_mix("focus").await,
        Err(MusicBusError::NotInstalled)
    );
}

/// zbus 6 hands the bus's own errors over as `Error::FDO`.
#[cfg(target_os = "linux")]
#[test]
fn the_bus_s_own_errors_are_read_by_name() {
    use zbus::fdo;
    let fdo = |e: fdo::Error| music::call_error(&zbus::Error::FDO(Box::new(e)));
    assert_eq!(
        fdo(fdo::Error::ServiceUnknown("no Music".into())),
        MusicBusError::NotInstalled
    );
    assert_eq!(
        fdo(fdo::Error::NameHasNoOwner("no Music".into())),
        MusicBusError::NotInstalled
    );
    assert_eq!(
        fdo(fdo::Error::NoReply("slow".into())),
        MusicBusError::Failed
    );
    assert_eq!(
        music::call_error(&zbus::Error::InvalidReply),
        MusicBusError::Failed
    );
}
