//! Where app passwords live: the keyring, never a file. The same shape as
//! agentd's `SecretStore` (`core/pikko-agent/src/secrets.rs`), which this
//! workspace can't link, with the `delete` that removing an account needs.

use std::collections::HashMap;
use std::sync::Mutex;

/// A password store. Errors are words for the person.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Option<String>;
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Deletes every item named `name`; none is not an error.
    fn delete(&self, name: &str) -> Result<(), String>;
}

/// Keeps secrets in memory only. For tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}

impl MemoryStore {
    /// The names held now, sorted (never the values).
    pub fn names(&self) -> Vec<String> {
        let mut n: Vec<String> = self.items.lock().unwrap().keys().cloned().collect();
        n.sort();
        n
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Option<String> {
        self.items.lock().unwrap().get(name).cloned()
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.items
            .lock()
            .unwrap()
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.items.lock().unwrap().remove(name);
        Ok(())
    }
}

const CANT_SAVE: &str = "Mail couldn't use the keyring on this computer, so nothing was saved.";

/// The system keyring, through the Secret Service on D-Bus: one item per
/// account, attributes `application` = `pikko` and `name`, as agentd's.
/// Each call connects afresh, so a keyring that starts late is found.
pub struct KeyringStore;

impl KeyringStore {
    fn attrs(name: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", "pikko"), ("name", name)])
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, name: &str) -> Option<String> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let ss = SecretService::connect(EncryptionType::Dh).ok()?;
        let found = ss.search_items(Self::attrs(name)).ok()?;
        let item = found.unlocked.first().or(found.locked.first())?;
        item.ensure_unlocked().ok()?;
        String::from_utf8(item.get_secret().ok()?).ok()
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let ss = SecretService::connect(EncryptionType::Dh).map_err(|_| CANT_SAVE.to_owned())?;
        let collection = ss
            .get_default_collection()
            .or_else(|_| ss.get_collection_by_alias("login"))
            .map_err(|_| CANT_SAVE.to_owned())?;
        collection
            .ensure_unlocked()
            .map_err(|_| CANT_SAVE.to_owned())?;
        collection
            .create_item(
                &format!("Plutos Mail: {}", name.trim_start_matches(KEY_PREFIX)),
                Self::attrs(name),
                value.as_bytes(),
                true,
                "text/plain",
            )
            .map(|_| ())
            .map_err(|_| CANT_SAVE.to_owned())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        use secret_service::{EncryptionType, blocking::SecretService};
        const CANT: &str = "Mail couldn't delete the app password from the keyring.";
        let ss = SecretService::connect(EncryptionType::Dh).map_err(|_| CANT.to_owned())?;
        let found = ss
            .search_items(Self::attrs(name))
            .map_err(|_| CANT.to_owned())?;
        for item in found.unlocked.iter().chain(found.locked.iter()) {
            item.delete().map_err(|_| CANT.to_owned())?;
        }
        Ok(())
    }
}

/// The start of every Mail item's name in the store.
pub const KEY_PREFIX: &str = "mail:";

/// The store's name for an account's app password.
pub fn key_for(account: &str) -> String {
    format!("{KEY_PREFIX}{account}")
}
