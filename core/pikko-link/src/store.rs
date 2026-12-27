//! The link's keys and phones, in the secret store agentd already uses.
//!
//! The store has no list or delete call, so everything is one JSON document
//! under the name `link.state`: the computer's key pair and every phone's
//! record. Removing a phone rewrites the document.

use std::sync::{Arc, Mutex};

use pikko_agent::secrets::SecretStore;
use serde::{Deserialize, Serialize};

use crate::allow::Level;
use crate::noise::{self, NoiseError};

pub const SECRET_NAME: &str = "link.state";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

pub fn unhex16(s: &str) -> Option<[u8; 16]> {
    unhex(s)?.try_into().ok()
}

/// 16 random bytes, as hex. A room id or a phone id.
pub fn random_hex16() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    hex(&b)
}

pub fn random_bytes32() -> [u8; 32] {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    b
}

/// Which push service a phone's address belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushPlatform {
    /// Apple's push service (an iPhone).
    Apns,
    /// Google's (an Android phone with Play services).
    Fcm,
}

impl PushPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            PushPlatform::Apns => "apns",
            PushPlatform::Fcm => "fcm",
        }
    }
}

/// A phone's push address: an opaque string from Apple or Google. It is only
/// an address (sending needs Plutos's keys), but it is still never logged, so
/// `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushToken {
    pub platform: PushPlatform,
    pub token: String,
}

impl std::fmt::Debug for PushToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PushToken({}, [hidden])", self.platform.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// Names the phone for the person ("Remove this one"). Not secret.
    pub id: String,
    pub name: String,
    /// The phone's static public key, hex.
    pub public_key: String,
    /// The phone's own room on the relay, hex of 16 bytes.
    pub room: String,
    pub level: Level,
    pub paired_unix: u64,
    /// The phone's hardware approval key: base64 of the 65-byte uncompressed
    /// P-256 point. Empty for a phone paired before protocol 2.
    #[serde(default)]
    pub approval_key: String,
    /// Where to send "a question is waiting" (protocol 3). The phone sends it
    /// inside the link whenever it changes; it goes when the phone is removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushToken>,
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    v: u32,
    private: String,
    public: String,
    phones: Vec<Phone>,
}

pub struct Store {
    secrets: Arc<dyn SecretStore>,
    state: Mutex<State>,
}

#[derive(Debug)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

impl From<NoiseError> for StoreError {
    fn from(e: NoiseError) -> Self {
        StoreError(e.0)
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Keeps a damaged record under `link.state.bad` (or the first of
/// `link.state.bad.<n>` not taken), so it is never written over.
fn keep_damaged(secrets: &dyn SecretStore, text: &str) -> Result<(), StoreError> {
    let cant = || {
        StoreError(
            "The saved phones couldn't be read, and I couldn't keep a copy, so I left them as they are."
                .into(),
        )
    };
    let full = || {
        StoreError(
            "The saved phones couldn't be read, and 20 old copies of damaged records already exist, so I left them as they are. Remove the old link.state.bad entries from the keyring, then try again."
                .into(),
        )
    };
    for n in 0..20 {
        let name = if n == 0 {
            format!("{SECRET_NAME}.bad")
        } else {
            format!("{SECRET_NAME}.bad.{n}")
        };
        match secrets.read(&name) {
            Ok(None) => {
                secrets.set(&name, text).map_err(|_| cant())?;
                // Said once, in plain words; never what the record held.
                eprintln!(
                    "pikko-link: the saved link record couldn't be read. A copy was kept as \"{name}\" in the keyring, and your phones need pairing again."
                );
                return Ok(());
            }
            Ok(Some(_)) => continue,
            Err(_) => return Err(cant()),
        }
    }
    Err(full())
}

impl Store {
    /// Reads the state, or makes the computer's key pair the first time.
    pub fn open(secrets: Arc<dyn SecretStore>) -> Result<Store, StoreError> {
        // Only "nothing saved" is a first start. A keyring that doesn't answer,
        // or a record that can't be read, must not be written over: that would
        // forget every paired phone.
        let saved = secrets.read(SECRET_NAME).map_err(|_| {
            StoreError(
                "The keyring didn't answer, so I left your phones as they are. Unlock it, then try again."
                    .into(),
            )
        })?;
        let existing = match saved.filter(|s| !s.is_empty()) {
            None => None,
            Some(text) => match serde_json::from_str::<State>(&text) {
                Ok(s) => Some(s),
                Err(_) => {
                    // The record is damaged and can't be used: keep it beside
                    // under another name, then start afresh (phones are paired
                    // again). If it can't be kept, leave everything as it is.
                    keep_damaged(secrets.as_ref(), &text)?;
                    None
                }
            },
        };
        let state = match existing {
            Some(s) => s,
            None => {
                let kp = noise::generate()?;
                State {
                    v: 1,
                    private: hex(&kp.private),
                    public: hex(&kp.public),
                    phones: Vec::new(),
                }
            }
        };
        let store = Store {
            secrets,
            state: Mutex::new(state),
        };
        store.save()?;
        Ok(store)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self) -> Result<(), StoreError> {
        let json = serde_json::to_string(&*self.lock()).map_err(|e| StoreError(e.to_string()))?;
        self.secrets
            .set(SECRET_NAME, &json)
            .map_err(|e| StoreError(e.to_string()))
    }

    /// The computer's private key, for a handshake. Never logged.
    pub fn private_key(&self) -> Vec<u8> {
        unhex(&self.lock().private).unwrap_or_default()
    }

    pub fn public_key(&self) -> Vec<u8> {
        unhex(&self.lock().public).unwrap_or_default()
    }

    pub fn phones(&self) -> Vec<Phone> {
        self.lock().phones.clone()
    }

    pub fn phone(&self, id: &str) -> Option<Phone> {
        self.lock().phones.iter().find(|p| p.id == id).cloned()
    }

    /// Adds a phone that the person allowed.
    pub fn add_phone(
        &self,
        name: &str,
        public_key: &[u8],
        approval_key: &[u8],
        level: Level,
    ) -> Result<Phone, StoreError> {
        let phone = Phone {
            id: random_hex16()[..16].to_string(),
            name: name.to_string(),
            public_key: hex(public_key),
            room: random_hex16(),
            level,
            paired_unix: now_unix(),
            approval_key: base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                approval_key,
            ),
            push: None,
        };
        {
            let mut s = self.lock();
            // The same phone pairing again replaces its old record.
            s.phones.retain(|p| p.public_key != phone.public_key);
            s.phones.push(phone.clone());
        }
        self.save()?;
        Ok(phone)
    }

    pub fn set_level(&self, id: &str, level: Level) -> Result<bool, StoreError> {
        let found = {
            let mut s = self.lock();
            match s.phones.iter_mut().find(|p| p.id == id) {
                Some(p) => {
                    p.level = level;
                    true
                }
                None => false,
            }
        };
        if found {
            self.save()?;
        }
        Ok(found)
    }

    /// Keeps (or, with `None`, forgets) a phone's push address. True if the
    /// phone is there.
    pub fn set_push_token(&self, id: &str, push: Option<PushToken>) -> Result<bool, StoreError> {
        let changed = {
            let mut s = self.lock();
            match s.phones.iter_mut().find(|p| p.id == id) {
                Some(p) if p.push == push => return Ok(true),
                Some(p) => {
                    p.push = push;
                    true
                }
                None => false,
            }
        };
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    /// Removes one phone. True if it was there.
    pub fn remove(&self, id: &str) -> Result<bool, StoreError> {
        let removed = {
            let mut s = self.lock();
            let before = s.phones.len();
            s.phones.retain(|p| p.id != id);
            s.phones.len() != before
        };
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// Removes every phone and replaces the computer's own key pair, so a
    /// phone that was only half removed can never reach it again.
    pub fn remove_all(&self) -> Result<Vec<Phone>, StoreError> {
        let kp = noise::generate()?;
        let gone = {
            let mut s = self.lock();
            s.private = hex(&kp.private);
            s.public = hex(&kp.public);
            std::mem::take(&mut s.phones)
        };
        self.save()?;
        Ok(gone)
    }
}

/// A secret store in a 0600 file, for the test rig only (no keyring runs
/// there). Shipped builds do not have it.
#[cfg(feature = "test-hooks")]
pub struct FileSecrets(pub std::path::PathBuf);

#[cfg(feature = "test-hooks")]
impl SecretStore for FileSecrets {
    fn get(&self, name: &str) -> Option<String> {
        let text = std::fs::read_to_string(&self.0).ok()?;
        let map: std::collections::HashMap<String, String> = serde_json::from_str(&text).ok()?;
        map.get(name).cloned()
    }

    fn set(&self, name: &str, value: &str) -> Result<(), pikko_agent::secrets::SecretError> {
        use std::os::unix::fs::PermissionsExt;
        let mut map: std::collections::HashMap<String, String> = std::fs::read_to_string(&self.0)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        map.insert(name.into(), value.into());
        let err = |e: std::io::Error| pikko_agent::secrets::SecretError(e.to_string());
        std::fs::write(&self.0, serde_json::to_string(&map).unwrap_or_default()).map_err(err)?;
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o600)).map_err(err)
    }
}
