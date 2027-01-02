use std::ffi::OsString;
use std::path::PathBuf;

use pikko_agent::paths::{SocketPathError, default_socket_from};
use pikko_agent::platform::Platform;

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| OsString::from(*v))
    }
}

#[test]
fn mac_daemon_and_terminal_agree_with_or_without_tmpdir() {
    // brew services starts agentd through launchd, which usually has no TMPDIR,
    // while the user's terminal does. Both must land on the same socket.
    let want = PathBuf::from("/Users/me/Library/Caches/pikko/agentd.sock");
    let terminal = default_socket_from(
        Platform::Mac,
        &env(&[("TMPDIR", "/var/folders/ab/cd/T/"), ("HOME", "/Users/me")]),
    );
    let launchd = default_socket_from(Platform::Mac, &env(&[("HOME", "/Users/me")]));
    assert_eq!(terminal.unwrap(), want);
    assert_eq!(launchd.unwrap(), want);
}

#[test]
fn mac_gives_a_plain_error_when_even_the_fallback_is_too_long() {
    let home = format!("/Users/{}", "y".repeat(100));
    let err = default_socket_from(Platform::Mac, &env(&[("HOME", &home)])).unwrap_err();
    assert_eq!(err, SocketPathError::TooLong);
    assert!(err.to_string().contains("too long"));
    // No HOME: nowhere to put it, even if TMPDIR is set.
    assert_eq!(
        default_socket_from(Platform::Mac, &env(&[("TMPDIR", "/tmp")])).unwrap_err(),
        SocketPathError::NotFound
    );
}

#[test]
fn linux_is_unchanged() {
    let got = default_socket_from(
        Platform::Linux,
        &env(&[("XDG_RUNTIME_DIR", "/run/user/1000"), ("TMPDIR", "/tmp")]),
    );
    assert_eq!(
        got.unwrap(),
        PathBuf::from("/run/user/1000/pikko/agentd.sock")
    );
    assert_eq!(
        default_socket_from(Platform::Linux, &env(&[("TMPDIR", "/tmp")])).unwrap_err(),
        SocketPathError::NotFound
    );
}

#[test]
fn linux_refuses_a_runtime_folder_too_long_for_a_socket() {
    let short = default_socket_from(
        Platform::Linux,
        &env(&[("XDG_RUNTIME_DIR", "/run/user/1000")]),
    );
    assert!(short.is_ok());
    let long = format!("/run/{}", "x".repeat(120));
    let err =
        default_socket_from(Platform::Linux, &env(&[("XDG_RUNTIME_DIR", &long)])).unwrap_err();
    assert_eq!(err, SocketPathError::TooLong);
    assert!(err.to_string().contains("--socket"));
}

#[cfg(target_os = "macos")]
#[test]
fn keychain_round_trip_on_a_throwaway_account() {
    use pikko_agent::secrets::{MacKeychainStore, SecretStore};
    let account = format!("pikko-test-{}", uuid::Uuid::new_v4());
    let store = MacKeychainStore;
    // Always remove the test item, even if an assertion fails.
    struct Cleanup<'a>(&'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            MacKeychainStore::delete(self.0);
        }
    }
    let _cleanup = Cleanup(&account);
    assert_eq!(store.get(&account), None);
    store.set(&account, "first").unwrap();
    assert_eq!(store.get(&account).as_deref(), Some("first"));
    store.set(&account, "second").unwrap();
    assert_eq!(store.get(&account).as_deref(), Some("second"));
    MacKeychainStore::delete(&account);
    assert_eq!(store.get(&account), None);
}
