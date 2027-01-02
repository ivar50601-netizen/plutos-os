//! An app's side: publishes its menu and hears which item was chosen.

use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::StreamExt;
use pikko_apps_core::appmenu::{MenuError, MenuGroup, validate};
use zbus::message::Header;
use zbus::{Connection, interface};

use crate::{BUS_NAME, CLIENT_PATH, SERVER_INTERFACE, SERVER_PATH};

type Callback = Box<dyn Fn(String) + Send + Sync>;

#[derive(Default)]
struct Shared {
    on_activate: Mutex<Option<Callback>>,
    on_refused: Mutex<Option<Callback>>,
    /// What was published last, sent again when the shell restarts.
    groups: Mutex<Option<Vec<MenuGroup>>>,
    closed: Mutex<bool>,
}

impl Shared {
    /// Is `id` an item of the menu published last (not a separator, not
    /// disabled)?
    fn has_item(&self, id: &str) -> bool {
        lock(&self.groups).as_ref().is_some_and(|gs| {
            gs.iter()
                .flat_map(|g| &g.items)
                .any(|i| i.id == id && i.enabled && !i.separator)
        })
    }

    /// What came of a `Publish`. No shell on the bus, or one that left before
    /// it answered, is not a refusal: it gets the menu when it comes. Any
    /// other error is told, with the shell's words.
    fn published(&self, app_id: &str, result: zbus::Result<()>) {
        use zbus::DBusError;
        // zbus 6 reports the bus's own errors as `Error::FDO`, and the
        // shell's refusal as a `MethodError`.
        let gone = |name: &str| {
            matches!(
                name,
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
                    | "org.freedesktop.DBus.Error.NoReply"
            )
        };
        let why = match result {
            Ok(()) => return,
            Err(zbus::Error::FDO(e)) if gone(e.name().as_str()) => return,
            Err(zbus::Error::MethodError(name, _, _)) if gone(name.as_str()) => return,
            Err(zbus::Error::MethodError(name, text, _)) => {
                text.unwrap_or_else(|| name.to_string())
            }
            Err(e) => e.to_string(),
        };
        match lock(&self.on_refused).as_ref() {
            Some(cb) => cb(why),
            None => eprintln!("pikko-appmenu: {app_id}: the shell didn't take the menu: {why}"),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The object at [`CLIENT_PATH`].
struct Client {
    shared: Arc<Shared>,
}

#[interface(name = "org.pikkoos.AppMenuClient1")]
impl Client {
    /// The shell chose `item_id`. Only the owner of the shell's name is
    /// heard (any other connection on the bus may call this too), and only
    /// for an item the app's own menu has: anything else is ignored.
    async fn activate(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        item_id: String,
    ) {
        let Some(sender) = header.sender() else {
            return;
        };
        let Ok(shell) = zbus::names::BusName::try_from(BUS_NAME) else {
            return;
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
            return;
        };
        match dbus.get_name_owner(shell).await {
            Ok(owner) if owner.as_str() == sender.as_str() => {}
            _ => return,
        }
        if !self.shared.has_item(&item_id) {
            return;
        }
        if let Some(cb) = lock(&self.shared.on_activate).as_ref() {
            cb(item_id);
        }
    }
}

#[derive(Debug)]
pub enum ClientError {
    Menu(MenuError),
    Bus(zbus::Error),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Menu(e) => e.fmt(f),
            ClientError::Bus(e) => e.fmt(f),
        }
    }
}

/// An app's connection for its menu. Dropping it withdraws the menu.
pub struct AppMenuClient {
    app_id: String,
    conn: Connection,
    shared: Arc<Shared>,
}

async fn call(conn: &Connection, method: &str, args: &[&str]) -> zbus::Result<()> {
    let reply = match args {
        [a] => {
            conn.call_method(
                Some(BUS_NAME),
                SERVER_PATH,
                Some(SERVER_INTERFACE),
                method,
                &(*a,),
            )
            .await
        }
        [a, b] => {
            conn.call_method(
                Some(BUS_NAME),
                SERVER_PATH,
                Some(SERVER_INTERFACE),
                method,
                &(*a, *b),
            )
            .await
        }
        _ => return Err(zbus::Error::Failure("bad call".into())),
    };
    reply.map(|_| ())
}

impl AppMenuClient {
    /// Connects to the session bus and serves `Activate`. Call it from the
    /// main thread at start-up (it waits for the bus, nothing else).
    pub fn connect(app_id: &str) -> Result<Self, ClientError> {
        let shared = Arc::new(Shared::default());
        let conn = zbus::block_on(
            zbus::connection::Builder::session()
                .serve_at(
                    CLIENT_PATH,
                    Client {
                        shared: shared.clone(),
                    },
                )
                .build(),
        )
        .map_err(ClientError::Bus)?;
        let client = AppMenuClient {
            app_id: app_id.to_owned(),
            conn,
            shared,
        };
        client.watch_shell();
        Ok(client)
    }

    /// `cb` gets the id of each item the shell activates (from the bus's
    /// thread: hand it to the main loop before touching anything).
    pub fn on_activate(&self, cb: impl Fn(String) + Send + Sync + 'static) {
        *lock(&self.shared.on_activate) = Some(Box::new(cb));
    }

    /// `cb` gets the shell's words each time it refuses the menu (from
    /// another thread). Without one, the refusal goes to stderr.
    pub fn on_refused(&self, cb: impl Fn(String) + Send + Sync + 'static) {
        *lock(&self.shared.on_refused) = Some(Box::new(cb));
    }

    /// Publishes the menu. Checked here first; the shell checks again. The
    /// call itself is made off the caller's thread, and a shell that isn't
    /// there yet gets the menu when it appears.
    pub fn publish(&self, groups: &[MenuGroup]) -> Result<(), ClientError> {
        validate(groups).map_err(ClientError::Menu)?;
        *lock(&self.shared.groups) = Some(groups.to_vec());
        self.send_groups();
        Ok(())
    }

    fn send_groups(&self) {
        let Some(groups) = lock(&self.shared.groups).clone() else {
            return;
        };
        let Ok(json) = serde_json::to_string(&groups) else {
            return;
        };
        let conn = self.conn.clone();
        let app_id = self.app_id.clone();
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            // No shell yet (or it is restarting): `watch_shell` sends it again.
            let result = zbus::block_on(call(&conn, "Publish", &[app_id.as_str(), json.as_str()]));
            shared.published(&app_id, result);
        });
    }

    /// When the shell takes its name (it started or restarted), publish again.
    fn watch_shell(&self) {
        let conn = self.conn.clone();
        let app_id = self.app_id.clone();
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new()
            .name("pikko-appmenu-watch".into())
            .spawn(move || {
                zbus::block_on(async move {
                    let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
                        return;
                    };
                    let Ok(mut changes) = dbus.receive_name_owner_changed().await else {
                        return;
                    };
                    while let Some(sig) = changes.next().await {
                        if *lock(&shared.closed) {
                            return;
                        }
                        let Ok(args) = sig.args() else { continue };
                        if args.name().as_str() != BUS_NAME || args.new_owner().is_none() {
                            continue;
                        }
                        let Some(groups) = lock(&shared.groups).clone() else {
                            continue;
                        };
                        if let Ok(json) = serde_json::to_string(&groups) {
                            let result =
                                call(&conn, "Publish", &[app_id.as_str(), json.as_str()]).await;
                            shared.published(&app_id, result);
                        }
                    }
                });
            });
    }
}

impl Drop for AppMenuClient {
    fn drop(&mut self) {
        *lock(&self.shared.closed) = true;
        *lock(&self.shared.groups) = None;
        let _ = zbus::block_on(call(&self.conn, "Withdraw", &[self.app_id.as_str()]));
    }
}
