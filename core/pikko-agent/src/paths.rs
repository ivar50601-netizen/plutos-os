//! Where the assistant's socket lives, the same for the daemon and the client.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::platform::Platform;

/// Unix socket paths must fit in about 104 bytes; stay well under.
const MAX_SOCKET_PATH_BYTES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SocketPathError {
    #[error("I couldn't find a folder for the assistant's socket.")]
    NotFound,
    #[error(
        "The folder for the assistant's socket is too long. Use --socket to choose a shorter path."
    )]
    TooLong,
}

fn fits(path: &std::path::Path) -> bool {
    path.as_os_str().len() <= MAX_SOCKET_PATH_BYTES
}

/// Works out the default socket for `platform` from environment lookups.
///
/// Linux: `$XDG_RUNTIME_DIR/pikko/agentd.sock`.
/// Mac: `~/Library/Caches/pikko/agentd.sock` (a per-user folder; the daemon
/// creates `pikko/` as 0700 and the socket as 0600).
pub fn default_socket_from(
    platform: Platform,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, SocketPathError> {
    let non_empty = |name: &str| env(name).filter(|v| !v.is_empty());
    match platform {
        Platform::Linux => {
            let dir = non_empty("XDG_RUNTIME_DIR").ok_or(SocketPathError::NotFound)?;
            let path = PathBuf::from(dir).join("pikko").join("agentd.sock");
            if fits(&path) {
                Ok(path)
            } else {
                Err(SocketPathError::TooLong)
            }
        }
        Platform::Mac => {
            // Not TMPDIR: launchd (brew services) usually starts agentd without it
            // while the user's terminal has it, and both must find the same socket.
            let home = non_empty("HOME").ok_or(SocketPathError::NotFound)?;
            let path = PathBuf::from(home).join("Library/Caches/pikko/agentd.sock");
            if fits(&path) {
                Ok(path)
            } else {
                Err(SocketPathError::TooLong)
            }
        }
    }
}

/// The default socket on this machine.
pub fn default_socket() -> Result<PathBuf, SocketPathError> {
    default_socket_from(Platform::current(), &|k| std::env::var_os(k))
}
