//! Where API keys live. Keys never come from config files.
//!
//! No error from a store ever quotes a secret's value: the keyring's own
//! error text is replaced by a fixed sentence before it leaves here.

use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
#[error("I couldn't save that securely: {0}")]
pub struct SecretError(pub String);

/// What [`SecretStore::read`] gives for a record that isn't text: this, then
/// the record's bytes in hex. It is kept as it is, and fails any parse.
pub const NOT_TEXT: &str = "not-text:";

/// A record's bytes as text: itself when it is UTF-8, else [`NOT_TEXT`] and
/// its bytes in hex, so nothing about it is lost.
pub fn text_or_hex(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            let hex: String = e.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
            format!("{NOT_TEXT}{hex}")
        }
    }
}

pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Option<String>;
    /// Like `get`, but tells "nothing is saved under that name" (`Ok(None)`)
    /// from "I couldn't ask the keyring" (`Err`), so a caller that would
    /// start afresh on `None` doesn't do it just because the keyring didn't
    /// answer. A record that isn't text comes back as [`NOT_TEXT`] and its
    /// bytes in hex, not as an error, so it can be kept and replaced. A store that can't tell the two apart reports `get`'s answer.
    fn read(&self, name: &str) -> Result<Option<String>, SecretError> {
        Ok(self.get(name))
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretError>;
    /// Removes the secret called `name`, so a later `get` finds nothing.
    /// Removing one that isn't stored is fine. A store that doesn't say
    /// how to remove (one written before this method) refuses.
    fn delete(&self, name: &str) -> Result<(), SecretError> {
        let _ = name;
        Err(SecretError(CANT_REMOVE.into()))
    }
}

/// What the default `delete` says.
pub const CANT_REMOVE: &str = "this store can't remove a secret";

/// Keeps secrets in memory only. For tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Option<String> {
        self.items.lock().unwrap().get(name).cloned()
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretError> {
        self.items
            .lock()
            .unwrap()
            .insert(name.to_string(), value.to_string());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.items.lock().unwrap().remove(name);
        Ok(())
    }
}

/// One stored item, as [`delete_all`] sees it: the Secret Service's items in
/// a shipped build, fakes in the unit tests. Errors are already fixed text.
#[cfg(any(target_os = "linux", test))]
trait Removable {
    fn is_locked(&self) -> Result<bool, SecretError>;
    fn unlock(&self) -> Result<(), SecretError>;
    fn remove(&self) -> Result<(), SecretError>;
}

/// Removes every item given, unlocking a locked one first. One that fails
/// doesn't stop the rest; the first failure is returned once all were tried.
#[cfg(any(target_os = "linux", test))]
fn delete_all<'a, I: Removable + 'a>(
    items: impl IntoIterator<Item = &'a I>,
) -> Result<(), SecretError> {
    let mut first = None;
    for item in items {
        let done = item
            .is_locked()
            .and_then(|locked| if locked { item.unlock() } else { Ok(()) })
            .and_then(|()| item.remove());
        if let Err(e) = done {
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(()), Err)
}

/// The keyring's error as a fixed sentence. Its own text (which, from a
/// D-Bus reply, is whatever the service chose to say) is never kept.
#[cfg(target_os = "linux")]
fn keyring_error(e: &secret_service::Error) -> SecretError {
    use secret_service::Error as E;
    let why = match e {
        E::Unavailable => "the keyring isn't running",
        E::Locked => "the keyring is locked",
        E::Prompt | E::PromptDisconnected => "the keyring wasn't unlocked",
        _ => "the keyring didn't do it",
    };
    SecretError(why.into())
}

/// The system keyring, through the Secret Service on D-Bus.
#[cfg(target_os = "linux")]
pub struct KeyringStore;

#[cfg(target_os = "linux")]
impl KeyringStore {
    fn attrs(name: &str) -> std::collections::HashMap<&str, &str> {
        std::collections::HashMap::from([("application", "pikko"), ("name", name)])
    }
}

#[cfg(target_os = "linux")]
impl Removable for secret_service::blocking::Item<'_> {
    fn is_locked(&self) -> Result<bool, SecretError> {
        secret_service::blocking::Item::is_locked(self).map_err(|e| keyring_error(&e))
    }
    fn unlock(&self) -> Result<(), SecretError> {
        secret_service::blocking::Item::unlock(self).map_err(|e| keyring_error(&e))
    }
    fn remove(&self) -> Result<(), SecretError> {
        self.delete().map_err(|e| keyring_error(&e))
    }
}

#[cfg(target_os = "linux")]
impl SecretStore for KeyringStore {
    fn read(&self, name: &str) -> Result<Option<String>, SecretError> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let err = |e: secret_service::Error| SecretError(e.to_string());
        let ss = SecretService::connect(EncryptionType::Dh).map_err(err)?;
        let found = ss.search_items(Self::attrs(name)).map_err(err)?;
        let Some(item) = found.unlocked.first().or(found.locked.first()) else {
            return Ok(None);
        };
        if item.is_locked().map_err(err)? {
            item.unlock().map_err(err)?;
        }
        let bytes = item.get_secret().map_err(err)?;
        Ok(Some(text_or_hex(bytes)))
    }

    fn get(&self, name: &str) -> Option<String> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let ss = SecretService::connect(EncryptionType::Dh).ok()?;
        let found = ss.search_items(Self::attrs(name)).ok()?;
        let item = found.unlocked.first().or(found.locked.first())?;
        if item.is_locked().ok()? {
            item.unlock().ok()?;
        }
        String::from_utf8(item.get_secret().ok()?).ok()
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretError> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let err = |e: secret_service::Error| keyring_error(&e);
        let ss = SecretService::connect(EncryptionType::Dh).map_err(err)?;
        let collection = ss.get_default_collection().map_err(err)?;
        collection.unlock().map_err(err)?;
        collection
            .create_item(
                &format!("Pikko: {name}"),
                Self::attrs(name),
                value.as_bytes(),
                true,
                "text/plain",
            )
            .map_err(err)?;
        Ok(())
    }

    /// Removes every item with this name, in every collection (the default
    /// one, the session one, a copy an older build left), so `get`, which
    /// searches them all, finds nothing after.
    fn delete(&self, name: &str) -> Result<(), SecretError> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let err = |e: secret_service::Error| keyring_error(&e);
        let ss = SecretService::connect(EncryptionType::Dh).map_err(err)?;
        let found = ss.search_items(Self::attrs(name)).map_err(err)?;
        delete_all(found.unlocked.iter().chain(found.locked.iter()))
    }
}

/// The login Keychain on macOS: service `pikko`, account = the secret's name.
#[cfg(target_os = "macos")]
pub struct MacKeychainStore;

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "pikko";

#[cfg(target_os = "macos")]
impl MacKeychainStore {
    /// Removes a stored secret. A missing one is fine. Kept for older
    /// callers; [`SecretStore::delete`] also says whether it worked.
    pub fn delete(name: &str) {
        let _ = security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, name);
    }
}

#[cfg(target_os = "macos")]
impl SecretStore for MacKeychainStore {
    fn read(&self, name: &str) -> Result<Option<String>, SecretError> {
        /// errSecItemNotFound: nothing is saved under that name.
        const NOT_FOUND: i32 = -25300;
        match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, name) {
            Ok(bytes) => Ok(Some(text_or_hex(bytes))),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(SecretError(e.to_string())),
        }
    }

    fn get(&self, name: &str) -> Option<String> {
        let bytes =
            security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, name).ok()?;
        String::from_utf8(bytes).ok()
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretError> {
        security_framework::passwords::set_generic_password(
            KEYCHAIN_SERVICE,
            name,
            value.as_bytes(),
        )
        .map_err(|_| SecretError("the Keychain didn't do it".into()))
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        /// errSecItemNotFound: nothing by that name, which is fine here.
        const NOT_FOUND: i32 = -25300;
        match security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, name) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(_) => Err(SecretError("the Keychain didn't do it".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A stored item that records what was done to it, and can be told to
    /// fail at one step.
    struct FakeItem {
        locked: bool,
        fail_at: Option<&'static str>,
        did: RefCell<Vec<&'static str>>,
    }

    impl FakeItem {
        fn new(locked: bool) -> Self {
            FakeItem {
                locked,
                fail_at: None,
                did: RefCell::new(Vec::new()),
            }
        }
        fn failing(locked: bool, step: &'static str) -> Self {
            FakeItem {
                fail_at: Some(step),
                ..FakeItem::new(locked)
            }
        }
        fn step(&self, name: &'static str) -> Result<(), SecretError> {
            if self.fail_at == Some(name) {
                return Err(SecretError("the keyring didn't do it".into()));
            }
            self.did.borrow_mut().push(name);
            Ok(())
        }
        fn did(&self) -> Vec<&'static str> {
            self.did.borrow().clone()
        }
    }

    impl Removable for FakeItem {
        fn is_locked(&self) -> Result<bool, SecretError> {
            self.step("is_locked").map(|()| self.locked)
        }
        fn unlock(&self) -> Result<(), SecretError> {
            self.step("unlock")
        }
        fn remove(&self) -> Result<(), SecretError> {
            self.step("remove")
        }
    }

    #[test]
    fn delete_all_removes_every_match_and_unlocks_a_locked_one_first() {
        let items = [FakeItem::new(false), FakeItem::new(true)];
        delete_all(items.iter()).unwrap();
        assert_eq!(items[0].did(), ["is_locked", "remove"]);
        assert_eq!(items[1].did(), ["is_locked", "unlock", "remove"]);
    }

    #[test]
    fn delete_all_of_nothing_is_fine() {
        delete_all(std::iter::empty::<&FakeItem>()).unwrap();
    }

    #[test]
    fn delete_all_tries_the_rest_after_one_fails_then_says_so() {
        let items = [
            FakeItem::failing(true, "unlock"),
            FakeItem::new(false),
            FakeItem::failing(false, "remove"),
        ];
        let e = delete_all(items.iter()).unwrap_err();
        assert_eq!(e.0, "the keyring didn't do it");
        assert_eq!(items[0].did(), ["is_locked"]);
        assert_eq!(items[1].did(), ["is_locked", "remove"]);
        assert_eq!(items[2].did(), ["is_locked"]);
    }

    #[test]
    fn memory_store_delete_removes_and_a_missing_one_is_fine() {
        let s = MemoryStore::default();
        s.set("a", "one").unwrap();
        s.set("b", "two").unwrap();
        SecretStore::delete(&s, "a").unwrap();
        assert_eq!(s.get("a"), None);
        assert_eq!(s.get("b").as_deref(), Some("two"));
        SecretStore::delete(&s, "a").unwrap();
    }

    /// A store written before `delete` existed still builds, and refuses.
    #[test]
    fn a_store_without_delete_refuses() {
        struct Old;
        impl SecretStore for Old {
            fn get(&self, _: &str) -> Option<String> {
                None
            }
            fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
                Ok(())
            }
        }
        assert_eq!(Old.delete("a").unwrap_err().0, CANT_REMOVE);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn keyring_errors_never_quote_what_the_service_said() {
        use secret_service::Error as E;
        let said = "sk-or-v1-this-must-never-show";
        for e in [
            E::Zbus(zbus::Error::Failure(said.into())),
            E::ZbusFdo(zbus::fdo::Error::Failed(said.into())),
            E::Unavailable,
            E::Locked,
            E::Prompt,
        ] {
            let shown = keyring_error(&e).to_string();
            assert!(!shown.contains(said), "{shown}");
            assert!(shown.starts_with("I couldn't save that securely: the keyring"));
        }
    }
}
