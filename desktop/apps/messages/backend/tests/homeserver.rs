//! The Messages app against a real Matrix server on this computer: Conduit in
//! a container on a network of its own, started by
//! `desktop/apps/messages/tests/homeserver.sh`, which sets
//! PLUTOS_TEST_HOMESERVER. No outside server is ever used.
//!
//! - signing in through the desktop's own prompt keeps the session and the
//!   store's passphrase in the keyring, and no token in any file;
//! - a second person's encrypted chat is listed as an invite and joined; their
//!   message is decrypted, the answer is encrypted, and they decrypt it;
//! - the assistant's switch starts off and is per chat;
//! - the words are nowhere in the person's home outside the app's folder;
//! - the session comes back after a restart;
//! - signing out removes the keyring items and the whole folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use matrix_sdk::Client;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::deserialized_responses::TimelineEventKind;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::client::account::register::v3 as register;
use matrix_sdk::ruma::api::client::uiaa::{AuthData, Dummy};
use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
use matrix_sdk::ruma::{OwnedRoomId, UserId};
use pikko_messages::{MemoryKeyring, Messages};
use plutos_app::testing::Harness;
use serde_json::{Value, json};

const OWNS: &[&str] = &["messages"];
const PASSWORD: &str = "correct horse battery staple";
const HELLO: &str = "The cake is ready";
const ANSWER: &str = "Thanks, see you on Sunday";

fn server() -> String {
    std::env::var("PLUTOS_TEST_HOMESERVER")
        .expect("run through desktop/apps/messages/tests/homeserver.sh")
}

/// A user name nobody has taken on this server yet.
fn fresh(name: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}{}", n % 1_000_000_000_000)
}

async fn register(hs: &str, name: &str) {
    let c = Client::builder().homeserver_url(hs).build().await.unwrap();
    let mut req = register::Request::new();
    req.username = Some(name.to_owned());
    req.password = Some(PASSWORD.to_owned());
    req.inhibit_login = true;
    if let Err(e) = c.matrix_auth().register(req.clone()).await {
        let info = e
            .as_uiaa_response()
            .expect("open registration asks for m.login.dummy");
        let mut dummy = Dummy::new();
        dummy.session = info.session.clone();
        req.auth = Some(AuthData::Dummy(dummy));
        c.matrix_auth().register(req).await.expect("registered");
    }
}

/// Calls `f` until it gives `Some`, for up to 60 seconds.
fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "waited too long for {what}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn call(h: &Harness, body: Value) -> Value {
    let r = h.call(&json!({"id": 1, "body": body}).to_string());
    assert_eq!(r["err"], Value::Null, "{body}: {r}");
    r["ok"].clone()
}

/// Every file under `dir`, but not under `except`.
fn files(dir: &Path, except: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.starts_with(except) {
            continue;
        }
        if p.is_dir() {
            files(&p, except, out);
        } else {
            out.push(p);
        }
    }
}

fn holds(path: &Path, needle: &str) -> bool {
    std::fs::read(path).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
}

#[test]
#[ignore = "needs the local test server: desktop/apps/messages/tests/homeserver.sh"]
fn an_encrypted_chat_from_sign_in_to_sign_out() {
    let hs = server();
    let rt = tokio::runtime::Runtime::new().unwrap();
    // Bob's client (matrix-sdk's sqlite store) must be dropped where a tokio
    // runtime is current, at the end and when an assertion fails.
    let _in_rt = rt.enter();
    let (alice, bob) = (fresh("rosa"), fresh("sam"));
    rt.block_on(register(&hs, &alice));
    rt.block_on(register(&hs, &bob));

    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let dir = home.join(".local/share/pikko/messages");
    let keyring = Arc::new(MemoryKeyring::default());
    let h = Harness::new(Messages::new(dir.clone(), keyring.clone(), true), OWNS);

    // Signing in: the password comes from the desktop's prompt.
    h.answer_secrets(Some(PASSWORD));
    let state = call(
        &h,
        json!({"call": "messages_sign_in", "args": {"server": hs, "user": alice}}),
    );
    let me = state["account"]["user"].as_str().unwrap().to_owned();
    assert!(me.starts_with(&format!("@{alice}:")), "{state}");
    assert_eq!(h.secret_asks().len(), 1);
    assert_eq!(keyring.names(), ["session", "store"]);
    let session: Value =
        serde_json::from_str(&pikko_messages::Keyring::get(&*keyring, "session").unwrap()).unwrap();
    let token = session["access_token"].as_str().unwrap().to_owned();
    let mut all = Vec::new();
    files(&home, Path::new("/nonexistent"), &mut all);
    assert!(!all.is_empty());
    for f in &all {
        assert!(!holds(f, &token), "the access token is in {}", f.display());
        assert!(!holds(f, PASSWORD), "the password is in {}", f.display());
    }

    // The second person makes an encrypted chat and invites the first.
    let bob_client = rt.block_on(async {
        let c = Client::builder()
            .homeserver_url(&hs)
            .sqlite_store(t.path().join("bob-store"), None)
            .build()
            .await
            .unwrap();
        c.matrix_auth()
            .login_username(&bob, PASSWORD)
            .send()
            .await
            .unwrap();
        c.sync_once(SyncSettings::default()).await.unwrap();
        c
    });
    let room: OwnedRoomId = rt.block_on(async {
        let me = UserId::parse(&me).unwrap();
        bob_client
            .create_dm(&me)
            .await
            .unwrap()
            .room_id()
            .to_owned()
    });
    let room_s = room.to_string();

    let invite = until("the invite", || {
        let rooms = call(&h, json!({"call": "messages_rooms"}));
        rooms
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["room"] == room_s.as_str() && r["invited"] == true)
            .cloned()
    });
    assert_eq!(invite["assistant"], false, "{invite}");
    call(
        &h,
        json!({"call": "messages_join", "args": {"room": room_s}}),
    );

    // Once the second person sees the join, they send.
    rt.block_on(async {
        let start = Instant::now();
        loop {
            bob_client
                .sync_once(SyncSettings::default().timeout(Duration::from_secs(2)))
                .await
                .unwrap();
            let r = bob_client.get_room(&room).unwrap();
            if r.joined_members_count() == 2 {
                r.send(RoomMessageEventContent::text_plain(HELLO))
                    .await
                    .unwrap();
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the join never arrived"
            );
        }
    });

    // It arrives encrypted and is decrypted here.
    let chat = until("the decrypted message", || {
        let chat = call(
            &h,
            json!({"call": "messages_read", "args": {"room": room_s}}),
        );
        let got = chat["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["text"] == HELLO);
        got.then_some(chat)
    });
    assert_eq!(chat["encrypted"], true, "{chat}");
    assert_eq!(chat["assistant"], false, "{chat}");
    let item = chat["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["text"] == HELLO)
        .unwrap();
    assert_eq!(
        (&item["encrypted"], &item["mine"]),
        (&json!(true), &json!(false)),
        "{item}"
    );

    // The answer goes encrypted, and the other side decrypts it.
    call(
        &h,
        json!({"call": "messages_send", "args": {"room": room_s, "text": ANSWER}}),
    );
    rt.block_on(async {
        let start = Instant::now();
        loop {
            bob_client
                .sync_once(SyncSettings::default().timeout(Duration::from_secs(2)))
                .await
                .unwrap();
            let r = bob_client.get_room(&room).unwrap();
            let mut opts = MessagesOptions::backward();
            opts.limit = 10u32.into();
            let page = r.messages(opts).await.unwrap();
            let decrypted = page.chunk.iter().any(|ev| {
                matches!(ev.kind, TimelineEventKind::Decrypted(_))
                    && ev.raw().json().get().contains(ANSWER)
            });
            let in_clear = page.chunk.iter().any(|ev| {
                matches!(ev.kind, TimelineEventKind::PlainText { .. })
                    && ev.raw().json().get().contains(ANSWER)
            });
            assert!(!in_clear, "the answer went unencrypted");
            if decrypted {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the answer never decrypted"
            );
        }
    });

    // The switch is per chat and starts off.
    call(
        &h,
        json!({"call": "messages_set_assistant", "args": {"room": room_s, "on": true}}),
    );
    let rooms = call(&h, json!({"call": "messages_rooms"}));
    let listed = rooms
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["room"] == room_s.as_str())
        .unwrap();
    assert_eq!(
        (&listed["assistant"], &listed["invited"]),
        (&json!(true), &json!(false))
    );

    // Nothing in the person's home outside the app's folder holds the words.
    let mut outside = Vec::new();
    files(&home, &dir, &mut outside);
    for f in &outside {
        for words in [HELLO, ANSWER] {
            assert!(!holds(f, words), "{words:?} is in {}", f.display());
        }
    }
    let mut inside = Vec::new();
    files(&dir, Path::new("/nonexistent"), &mut inside);
    let clear: Vec<_> = inside.iter().filter(|f| holds(f, HELLO)).collect();
    eprintln!("files in the app's folder holding the words in the clear: {clear:?}");

    // After a restart the session comes back from the keyring.
    drop(h);
    let h = Harness::new(Messages::new(dir.clone(), keyring.clone(), true), OWNS);
    let state = call(&h, json!({"call": "messages_state"}));
    assert_eq!(state["account"]["user"], me.as_str());
    let chat = call(
        &h,
        json!({"call": "messages_read", "args": {"room": room_s}}),
    );
    assert!(
        chat["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["text"] == ANSWER),
        "{chat}"
    );

    // Signing out removes the session, the keys and the folder.
    let state = call(&h, json!({"call": "messages_sign_out"}));
    assert_eq!(state, json!({"account": null}));
    assert!(keyring.names().is_empty(), "{:?}", keyring.names());
    assert!(!dir.exists());
    assert_eq!(
        h.call(r#"{"id":2,"body":{"call":"messages_rooms"}}"#)["err"],
        pikko_messages::NOT_SIGNED_IN
    );
}

#[test]
#[ignore = "needs the local test server: desktop/apps/messages/tests/homeserver.sh"]
fn a_wrong_password_is_said_plainly_and_keeps_nothing() {
    let hs = server();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let name = fresh("ben");
    rt.block_on(register(&hs, &name));
    let t = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyring::default());
    let dir = t.path().join("pikko/messages");
    let h = Harness::new(Messages::new(dir.clone(), keyring.clone(), true), OWNS);
    h.answer_secrets(Some("not the password"));
    let r = h.call(
        &json!({"id": 1, "body": {"call": "messages_sign_in", "args": {"server": hs, "user": name}}})
            .to_string(),
    );
    assert_eq!(r["err"], pikko_messages::WRONG_PASSWORD, "{r}");
    assert!(keyring.names().is_empty());
    assert!(!dir.join("store").exists());
    assert!(!dir.join("account.json").exists());
}
