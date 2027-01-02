//! Where the Matrix session and the message store's passphrase are kept: the
//! computer's keyring, never a file. Two items, both named here.

use std::collections::HashMap;
use std::sync::Mutex;

/// The keyring item that holds the session (user, device and access token).
pub const SESSION: &str = "session";
/// The keyring item that holds the passphrase of the encrypted message store.
pub const STORE_PASSPHRASE: &str = "store";

/// A place for secrets. Errors are words for the person.
pub trait Keyring: Send + Sync + 'static {
    fn get(&self, name: &str) -> Option<String>;
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Removes the item; one that isn't there is already removed.
    fn delete(&self, name: &str) -> Result<(), String>;
}

/// Secrets in memory only, for tests.
#[derive(Default)]
pub struct MemoryKeyring {
    items: Mutex<HashMap<String, String>>,
}

impl MemoryKeyring {
    /// The names of the items it holds, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.items.lock().unwrap().keys().cloned().collect();
        names.sort();
        names
    }
}

impl Keyring for MemoryKeyring {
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

/// The computer's keyring over the Secret Service: one item per name, with
/// the attributes `application` = `pikko-messages` and `name`, in the default
/// collection. Each call connects afresh, so a keyring that starts late is
/// found. The calls block, so they run off the async threads.
#[cfg(feature = "host")]
pub struct SecretServiceKeyring;

#[cfg(feature = "host")]
mod secret_service_keyring {
    use std::collections::HashMap;

    use secret_service::EncryptionType;
    use secret_service::blocking::{Collection, SecretService};

    use super::{Keyring, SecretServiceKeyring};

    const CANT_SAVE: &str = "I couldn't keep your sign-in in this computer's keyring.";

    fn attrs(name: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", "pikko-messages"), ("name", name)])
    }

    fn connect<'a>() -> Option<SecretService<'a>> {
        SecretService::connect(EncryptionType::Dh).ok()
    }

    fn collection<'a>(ss: &'a SecretService<'a>) -> Option<Collection<'a>> {
        ss.get_default_collection()
            .or_else(|_| ss.get_collection_by_alias("login"))
            .ok()
    }

    impl Keyring for SecretServiceKeyring {
        fn get(&self, name: &str) -> Option<String> {
            let ss = connect()?;
            let found = ss.search_items(attrs(name)).ok()?;
            let item = found.unlocked.first().or(found.locked.first())?;
            item.ensure_unlocked().ok()?;
            String::from_utf8(item.get_secret().ok()?).ok()
        }

        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            let ss = connect().ok_or(CANT_SAVE)?;
            let c = collection(&ss).ok_or(CANT_SAVE)?;
            c.ensure_unlocked().map_err(|_| CANT_SAVE.to_owned())?;
            c.create_item(
                &format!("Plutos Messages: {name}"),
                attrs(name),
                value.as_bytes(),
                true,
                "text/plain",
            )
            .map(|_| ())
            .map_err(|_| CANT_SAVE.to_owned())
        }

        fn delete(&self, name: &str) -> Result<(), String> {
            const CANT: &str = "I couldn't remove your sign-in from this computer's keyring.";
            let ss = connect().ok_or(CANT)?;
            let found = ss.search_items(attrs(name)).map_err(|_| CANT.to_owned())?;
            for item in found.unlocked.iter().chain(found.locked.iter()) {
                item.delete().map_err(|_| CANT.to_owned())?;
            }
            Ok(())
        }
    }
}
