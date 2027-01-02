//! An app hears when the shell refuses its menu. Needs a session bus (the
//! rig's: desktop/docker/rig/cargo-tests.sh), on which this test plays both
//! the shell and the app.

use std::sync::mpsc;
use std::time::Duration;

use pikko_appmenu::BUS_NAME;
use pikko_appmenu::client::AppMenuClient;
use pikko_appmenu::server::{AppMenuServer, CallerCheck};
use pikko_apps_core::appmenu::builtin;

const APP: &str = "org.pikkoos.Calculator";

struct Check(bool);

impl CallerCheck for Check {
    fn allow(&self, _sender: &str) -> bool {
        self.0
    }
}

fn shell(allow: bool) -> zbus::Connection {
    zbus::block_on(AppMenuServer::new(Check(allow), |_| {}).serve()).expect("the shell serves")
}

/// The shell leaves its name (its connection stays, held by its own thread).
fn leave(shell: &zbus::Connection) {
    zbus::block_on(shell.release_name(BUS_NAME)).expect("the shell leaves its name");
}

#[test]
fn a_refused_menu_is_heard_and_a_missing_shell_is_not_a_refusal() {
    assert!(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
        "needs a session bus: run it in the rig"
    );
    let groups = builtin(APP).expect("the Calculator has a menu");
    let client = AppMenuClient::connect(APP).expect("the app connects");
    let (tx, rx) = mpsc::channel::<String>();
    client.on_refused(move |why| {
        let _ = tx.send(why);
    });

    // No shell on the bus yet: it gets the menu when it comes, so nothing is refused.
    client.publish(&groups).expect("the menu is valid");
    if let Ok(why) = rx.recv_timeout(Duration::from_secs(2)) {
        panic!("no shell is not a refusal, but the app heard: {why}");
    }

    // A shell that refuses this app: heard when it comes and takes the menu sent again…
    let refusing = shell(false);
    let why = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the refusal is heard when the shell comes");
    assert!(
        why.contains("only the built-in apps may publish a menu"),
        "the shell's own words: {why}"
    );
    // …and when the app publishes again.
    client.publish(&groups).expect("the menu is valid");
    let why = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the refusal is heard on publish");
    assert!(
        why.contains("only the built-in apps may publish a menu"),
        "{why}"
    );
    leave(&refusing);

    // A shell that takes it: nothing is refused.
    let taking = shell(true);
    std::thread::sleep(Duration::from_secs(1));
    client.publish(&groups).expect("the menu is valid");
    if let Ok(why) = rx.recv_timeout(Duration::from_secs(2)) {
        panic!("a menu that was taken is not refused, but the app heard: {why}");
    }
    leave(&taking);
}
