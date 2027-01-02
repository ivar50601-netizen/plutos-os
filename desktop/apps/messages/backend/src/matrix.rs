//! The Matrix side: one account, signed in with matrix-sdk, its stores
//! encrypted with a passphrase from the keyring, and a sync that runs in the
//! background and counts what changed. Everything here runs on the app's own
//! tokio runtime.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::deserialized_responses::{TimelineEvent, TimelineEventKind};
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::message::{MessageType, RoomMessageEventContent};
use matrix_sdk::ruma::events::{
    AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
};
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId, RoomId, UInt};
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::{Client, LoopCtrl, Room, RoomState};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::folder::{Account, Folder, Server};
use crate::keyring::{Keyring, SESSION, STORE_PASSPHRASE};
use crate::{MessagesAccount, MessagesChatReply, MessagesItem, MessagesRoom, MessagesStateReply};

/// How many messages a chat shows.
pub const SHOWN: u32 = 50;
/// How long `messages_changes` waits for something new.
pub const WAIT: Duration = Duration::from_secs(20);
/// How long one sync waits on the server.
const SYNC_TIMEOUT: Duration = Duration::from_secs(25);

pub const NOT_SIGNED_IN: &str = "You aren't signed in to Matrix.";
pub const NO_SUCH_CHAT: &str = "That chat isn't on this account.";
pub const WRONG_PASSWORD: &str = "That user name or password isn't right.";
pub const CANT_STORE: &str = "I couldn't set up this computer's message store.";
pub const SIGNED_IN_ALREADY: &str = "You're already signed in. Sign out first.";
const CANT_SEND: &str = "I couldn't send that. Check your connection and try again.";
const CANT_READ: &str = "I couldn't load this chat. Check your connection and try again.";
const CANT_JOIN: &str = "I couldn't join that chat. Check your connection and try again.";

/// What the person sees for a message type the app doesn't show yet.
const OTHER: &str = "A message this app can't show yet";

struct Signed {
    client: Client,
    account: Account,
    sync: JoinHandle<()>,
}

/// The last message of a chat, from the sync, kept in memory only.
#[derive(Clone)]
struct Last {
    text: String,
    ts: u64,
}

pub struct Core {
    folder: Folder,
    keyring: Arc<dyn Keyring>,
    signed: Mutex<Option<Signed>>,
    /// Whether the saved session was looked for yet.
    restored: Mutex<bool>,
    changes: watch::Sender<u64>,
    last: Arc<StdMutex<HashMap<OwnedRoomId, Last>>>,
}

impl Core {
    /// Ends the sync and lets go of the client. Called where the app's
    /// runtime is current: matrix-sdk's store needs one when it is dropped.
    pub fn close(&self) {
        if let Ok(mut signed) = self.signed.try_lock()
            && let Some(s) = signed.take()
        {
            s.sync.abort();
        }
    }

    pub fn new(folder: Folder, keyring: Arc<dyn Keyring>) -> Core {
        Core {
            folder,
            keyring,
            signed: Mutex::new(None),
            restored: Mutex::new(false),
            changes: watch::channel(0).0,
            last: Arc::default(),
        }
    }

    /// Signs back in from the keyring once, if an account was kept.
    async fn restore(&self) {
        let mut tried = self.restored.lock().await;
        if *tried {
            return;
        }
        *tried = true;
        let Some(account) = self.folder.account() else {
            return;
        };
        let (Some(session), Some(passphrase)) = (
            self.kr_get(SESSION).await,
            self.kr_get(STORE_PASSPHRASE).await,
        ) else {
            return;
        };
        let Ok(session) = serde_json::from_str::<MatrixSession>(&session) else {
            return;
        };
        let Ok(client) = Client::builder()
            .homeserver_url(&account.homeserver)
            .sqlite_store(self.folder.store(), Some(&passphrase))
            .build()
            .await
        else {
            return;
        };
        if client
            .matrix_auth()
            .restore_session(session, RoomLoadSettings::default())
            .await
            .is_err()
        {
            return;
        }
        let sync = self.start_sync(&client);
        *self.signed.lock().await = Some(Signed {
            client,
            account,
            sync,
        });
    }

    fn start_sync(&self, client: &Client) -> JoinHandle<()> {
        let client = client.clone();
        let changes = self.changes.clone();
        let last = Arc::clone(&self.last);
        tokio::spawn(async move {
            let settings = SyncSettings::default().timeout(SYNC_TIMEOUT);
            let _ = client
                .sync_with_result_callback(settings, |result| {
                    let changes = changes.clone();
                    let last = Arc::clone(&last);
                    async move {
                        match result {
                            Ok(r) => {
                                let mut moved = !r.rooms.invited.is_empty()
                                    || !r.rooms.left.is_empty()
                                    || !r.to_device.is_empty();
                                for (room, update) in &r.rooms.joined {
                                    for ev in &update.timeline.events {
                                        moved = true;
                                        if let Some(text) = shown_text(ev) {
                                            let ts = ev.timestamp().map_or(0, |t| u64::from(t.0));
                                            last.lock()
                                                .unwrap()
                                                .insert(room.clone(), Last { text, ts });
                                        }
                                    }
                                }
                                if moved {
                                    changes.send_modify(|n| *n += 1);
                                }
                            }
                            // A dropped connection: wait, then go on.
                            Err(_) => tokio::time::sleep(Duration::from_secs(5)).await,
                        }
                        Ok::<_, matrix_sdk::Error>(LoopCtrl::Continue)
                    }
                })
                .await;
        })
    }

    pub async fn state(&self) -> MessagesStateReply {
        self.restore().await;
        let signed = self.signed.lock().await;
        MessagesStateReply {
            account: signed.as_ref().map(|s| MessagesAccount {
                user: s.account.user.clone(),
                server: s.account.server.clone(),
            }),
        }
    }

    /// Signs in with `password`, which is dropped when this returns. Only
    /// the session and a new store passphrase are kept, in the keyring.
    pub async fn sign_in(
        &self,
        server: Server,
        typed_server: String,
        user: String,
        password: plutos_app::Secret,
    ) -> Result<MessagesStateReply, String> {
        self.restore().await;
        let mut signed = self.signed.lock().await;
        if signed.is_some() {
            return Err(SIGNED_IN_ALREADY.into());
        }
        self.folder.remove_store();
        self.folder.make().map_err(|_| CANT_STORE.to_owned())?;
        let passphrase = new_passphrase().ok_or(CANT_STORE)?;
        let builder = match &server {
            Server::Name(n) => Client::builder().server_name_or_homeserver_url(n),
            Server::Address(a) => Client::builder().homeserver_url(a),
        };
        let client = builder
            .sqlite_store(self.folder.store(), Some(&passphrase))
            .build()
            .await
            .map_err(|_| {
                self.folder.remove_store();
                format!("I couldn't find a Matrix server at {typed_server}. Check its name and your connection.")
            })?;
        let login = client
            .matrix_auth()
            .login_username(&user, password.expose())
            .initial_device_display_name("Plutos")
            .send()
            .await;
        drop(password);
        if let Err(e) = login {
            self.folder.remove_store();
            return Err(match e.client_api_error_kind() {
                Some(ErrorKind::Forbidden) => WRONG_PASSWORD.to_owned(),
                Some(ErrorKind::UserDeactivated) => "That account was closed.".to_owned(),
                Some(ErrorKind::LimitExceeded(_)) => {
                    "The server asked to wait a little. Try again in a minute.".to_owned()
                }
                _ => {
                    format!("I couldn't reach {typed_server}. Check your connection and try again.")
                }
            });
        }
        let session = client.matrix_auth().session().ok_or(CANT_STORE)?;
        let account = Account {
            server: typed_server,
            user: session.meta.user_id.to_string(),
            homeserver: client.homeserver().to_string(),
        };
        let kept = match serde_json::to_string(&session) {
            Err(_) => Err(CANT_STORE.to_owned()),
            Ok(s) => self.kr_set(SESSION, s).await,
        };
        let kept = match kept {
            Ok(()) => self.kr_set(STORE_PASSPHRASE, passphrase).await,
            e => e,
        }
        .and_then(|()| {
            self.folder
                .set_account(&account)
                .map_err(|_| CANT_STORE.to_owned())
        });
        if let Err(e) = kept {
            let _ = client.logout().await;
            self.forget().await;
            return Err(e);
        }
        let sync = self.start_sync(&client);
        *signed = Some(Signed {
            client,
            account,
            sync,
        });
        let reply = MessagesStateReply {
            account: signed.as_ref().map(|s| MessagesAccount {
                user: s.account.user.clone(),
                server: s.account.server.clone(),
            }),
        };
        self.changes.send_modify(|n| *n += 1);
        Ok(reply)
    }

    /// Removes both keyring items and the whole folder.
    async fn forget(&self) {
        let _ = self.kr_delete(SESSION).await;
        let _ = self.kr_delete(STORE_PASSPHRASE).await;
        let _ = self.folder.remove_all();
        self.last.lock().unwrap().clear();
    }

    // The keyring's calls block (the Secret Service over D-Bus), so they run
    // on the runtime's blocking threads.

    async fn kr_get(&self, name: &'static str) -> Option<String> {
        let k = Arc::clone(&self.keyring);
        tokio::task::spawn_blocking(move || k.get(name))
            .await
            .ok()
            .flatten()
    }

    async fn kr_set(&self, name: &'static str, value: String) -> Result<(), String> {
        let k = Arc::clone(&self.keyring);
        tokio::task::spawn_blocking(move || k.set(name, &value))
            .await
            .unwrap_or_else(|_| Err(CANT_STORE.to_owned()))
    }

    async fn kr_delete(&self, name: &'static str) -> Result<(), String> {
        let k = Arc::clone(&self.keyring);
        tokio::task::spawn_blocking(move || k.delete(name))
            .await
            .unwrap_or_else(|_| Err(CANT_STORE.to_owned()))
    }

    /// Logs out on the server (best effort), then removes this computer's
    /// session, keys, store and switches.
    pub async fn sign_out(&self) -> Result<MessagesStateReply, String> {
        self.restore().await;
        let mut signed = self.signed.lock().await;
        if let Some(s) = signed.take() {
            s.sync.abort();
            let _ = tokio::time::timeout(Duration::from_secs(10), s.client.logout()).await;
            drop(s.client);
        }
        self.forget().await;
        if self.kr_get(SESSION).await.is_some() || self.folder.dir().exists() {
            return Err("I couldn't remove everything. Try signing out again.".into());
        }
        self.changes.send_modify(|n| *n += 1);
        Ok(MessagesStateReply { account: None })
    }

    async fn client(&self) -> Result<Client, String> {
        self.restore().await;
        self.signed
            .lock()
            .await
            .as_ref()
            .map(|s| s.client.clone())
            .ok_or_else(|| NOT_SIGNED_IN.to_owned())
    }

    async fn room(&self, room: &str) -> Result<(Client, Room), String> {
        let client = self.client().await?;
        let id = RoomId::parse(room).map_err(|_| NO_SUCH_CHAT.to_owned())?;
        let r = client.get_room(&id).ok_or(NO_SUCH_CHAT)?;
        match r.state() {
            RoomState::Joined | RoomState::Invited => Ok((client, r)),
            _ => Err(NO_SUCH_CHAT.into()),
        }
    }

    pub async fn rooms(&self) -> Result<Vec<MessagesRoom>, String> {
        let client = self.client().await?;
        let switches = self.folder.assistant_chats();
        let last = self.last.lock().unwrap().clone();
        let mut out = Vec::new();
        for (room, invited) in client
            .invited_rooms()
            .into_iter()
            .map(|r| (r, true))
            .chain(client.joined_rooms().into_iter().map(|r| (r, false)))
        {
            let id = room.room_id().to_owned();
            let l = last.get(&id);
            out.push(MessagesRoom {
                room: id.to_string(),
                name: name_of(&room).await,
                encrypted: encrypted(&room).await,
                invited,
                people: u32::try_from(room.joined_members_count()).unwrap_or(u32::MAX),
                last: l.map(|l| l.text.clone()),
                ts: l.map(|l| l.ts),
                assistant: switches.get(id.as_str()).copied().unwrap_or(false),
            });
        }
        // Invites first, then the newest.
        out.sort_by(|a, b| {
            b.invited
                .cmp(&a.invited)
                .then(b.ts.cmp(&a.ts))
                .then(a.name.cmp(&b.name))
        });
        Ok(out)
    }

    pub async fn read(&self, room: &str) -> Result<MessagesChatReply, String> {
        let (client, r) = self.room(room).await?;
        let me: Option<OwnedUserId> = client.user_id().map(ToOwned::to_owned);
        let mut items = Vec::new();
        if r.state() == RoomState::Joined {
            let mut opts = MessagesOptions::backward();
            opts.limit = UInt::from(SHOWN);
            let page = r.messages(opts).await.map_err(|_| CANT_READ.to_owned())?;
            for ev in page.chunk.iter().rev() {
                let Some((sender, text)) = item_of(ev) else {
                    continue;
                };
                let name = match r.get_member_no_sync(&sender).await {
                    Ok(Some(m)) => m.name().to_owned(),
                    _ => sender.localpart().to_owned(),
                };
                items.push(MessagesItem {
                    id: ev.event_id().map(|e| e.to_string()).unwrap_or_default(),
                    mine: me.as_deref() == Some(&*sender),
                    sender: name,
                    text,
                    ts: ev.timestamp().map_or(0, |t| u64::from(t.0)),
                    encrypted: matches!(
                        ev.kind,
                        TimelineEventKind::Decrypted(_) | TimelineEventKind::UnableToDecrypt { .. }
                    ),
                });
            }
        }
        Ok(MessagesChatReply {
            room: r.room_id().to_string(),
            name: name_of(&r).await,
            encrypted: encrypted(&r).await,
            invited: r.state() == RoomState::Invited,
            people: u32::try_from(r.joined_members_count()).unwrap_or(u32::MAX),
            assistant: self.folder.assistant_reads(r.room_id().as_str()),
            items,
        })
    }

    /// Sends the person's `text`. In an encrypted chat matrix-sdk encrypts it
    /// for every device in the chat; nothing is ever sent in the clear there.
    pub async fn send(&self, room: &str, text: String) -> Result<(), String> {
        let (_, r) = self.room(room).await?;
        if r.state() != RoomState::Joined {
            return Err(NO_SUCH_CHAT.into());
        }
        r.send(RoomMessageEventContent::text_plain(text))
            .await
            .map(|_| ())
            .map_err(|_| CANT_SEND.to_owned())?;
        self.changes.send_modify(|n| *n += 1);
        Ok(())
    }

    pub async fn join(&self, room: &str) -> Result<(), String> {
        let (_, r) = self.room(room).await?;
        if r.state() == RoomState::Invited {
            r.join().await.map_err(|_| CANT_JOIN.to_owned())?;
            self.changes.send_modify(|n| *n += 1);
        }
        Ok(())
    }

    pub async fn set_assistant(&self, room: &str, on: bool) -> Result<(), String> {
        let (_, r) = self.room(room).await?;
        self.folder
            .set_assistant(r.room_id().as_str(), on)
            .map_err(|_| CANT_STORE.to_owned())?;
        self.changes.send_modify(|n| *n += 1);
        Ok(())
    }

    /// The change count once it is past `after`, or after [`WAIT`].
    pub async fn changes(&self, after: u64) -> u64 {
        self.restore().await;
        let mut rx = self.changes.subscribe();
        let _ = tokio::time::timeout(WAIT, rx.wait_for(|n| *n > after)).await;
        *rx.borrow()
    }
}

async fn name_of(room: &Room) -> String {
    match room.display_name().await {
        Ok(n) => n.to_string(),
        Err(_) => room.room_id().to_string(),
    }
}

async fn encrypted(room: &Room) -> bool {
    match room.latest_encryption_state().await {
        Ok(s) => s.is_encrypted(),
        Err(_) => room.encryption_state().is_encrypted(),
    }
}

/// A message's sender and its words; `None` for what isn't a message (state,
/// reactions, redactions). The words are `None` when it couldn't be decrypted.
fn item_of(ev: &TimelineEvent) -> Option<(OwnedUserId, Option<String>)> {
    if let TimelineEventKind::UnableToDecrypt { event, .. } = &ev.kind {
        let sender = event.get_field::<OwnedUserId>("sender").ok().flatten()?;
        return Some((sender, None));
    }
    let any = ev.raw().deserialize().ok()?;
    let sender = any.sender().to_owned();
    Some((sender, Some(text_of(&any)?)))
}

/// The words of a message, as the chat shows them.
fn text_of(any: &AnySyncTimelineEvent) -> Option<String> {
    let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
        SyncMessageLikeEvent::Original(m),
    )) = any
    else {
        return None;
    };
    Some(match &m.content.msgtype {
        MessageType::Text(t) => t.body.clone(),
        MessageType::Notice(t) => t.body.clone(),
        MessageType::Emote(t) => format!("* {}", t.body),
        MessageType::Image(_) => "A picture".to_owned(),
        MessageType::File(_) => "A file".to_owned(),
        MessageType::Audio(_) => "A sound or voice note".to_owned(),
        MessageType::Video(_) => "A video".to_owned(),
        _ => OTHER.to_owned(),
    })
}

/// The words a chat's preview shows for `ev`, if it is a message that could
/// be read.
fn shown_text(ev: &TimelineEvent) -> Option<String> {
    item_of(ev).and_then(|(_, t)| t)
}

/// 32 random bytes as hex, for the message store's passphrase.
fn new_passphrase() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
