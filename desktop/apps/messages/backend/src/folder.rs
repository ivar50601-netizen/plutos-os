//! The app's folder (`~/.local/share/pikko/messages`, 0700) and what is
//! written in it besides matrix-sdk's encrypted store: which account is
//! signed in (no tokens), and each chat's assistant switch.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The signed-in account, as kept in `account.json`. No secret is in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// What the person typed: a server name, or (test builds) an address.
    pub server: String,
    /// The full Matrix id, `@rosa:matrix.org`.
    pub user: String,
    /// The homeserver's address, found when signing in.
    pub homeserver: String,
}

/// The folder and its files.
#[derive(Debug, Clone)]
pub struct Folder {
    dir: PathBuf,
}

const ACCOUNT: &str = "account.json";
const CHATS: &str = "chats.json";
const STORE: &str = "store";

impl Folder {
    pub fn new(dir: PathBuf) -> Folder {
        Folder { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where matrix-sdk keeps its encrypted stores.
    pub fn store(&self) -> PathBuf {
        self.dir.join(STORE)
    }

    /// Makes the folder, and its store folder, readable by this person only.
    pub fn make(&self) -> std::io::Result<()> {
        for d in [self.dir.clone(), self.store()] {
            make_private_dir(&d)?;
        }
        Ok(())
    }

    pub fn account(&self) -> Option<Account> {
        let text = fs::read_to_string(self.dir.join(ACCOUNT)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn set_account(&self, account: &Account) -> std::io::Result<()> {
        self.make()?;
        write_private(
            &self.dir.join(ACCOUNT),
            &serde_json::to_vec_pretty(account).unwrap_or_default(),
        )
    }

    /// The chats whose switch is on. A chat that isn't listed is off.
    pub fn assistant_chats(&self) -> BTreeMap<String, bool> {
        fs::read_to_string(self.dir.join(CHATS))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn assistant_reads(&self, room: &str) -> bool {
        self.assistant_chats().get(room).copied().unwrap_or(false)
    }

    /// Turns the assistant's reading of `room` on or off. Off is kept by
    /// leaving the chat out.
    pub fn set_assistant(&self, room: &str, on: bool) -> std::io::Result<()> {
        self.make()?;
        let mut chats = self.assistant_chats();
        if on {
            chats.insert(room.to_owned(), true);
        } else {
            chats.remove(room);
        }
        write_private(
            &self.dir.join(CHATS),
            &serde_json::to_vec_pretty(&chats).unwrap_or_default(),
        )
    }

    /// Removes everything in the folder: the account, the switches and the
    /// encrypted store with its keys and messages.
    pub fn remove_all(&self) -> std::io::Result<()> {
        match fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Removes the store only (a sign-in that failed).
    pub fn remove_store(&self) {
        let _ = fs::remove_dir_all(self.store());
    }
}

#[cfg(unix)]
fn make_private_dir(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(d)?;
    fs::set_permissions(d, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn make_private_dir(d: &Path) -> std::io::Result<()> {
    fs::create_dir_all(d)
}

/// Writes `bytes` to `path` through a file beside it, made 0600, then renamed
/// over it, so a half-written file is never read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(tmp, path)
}

/// The longest server name or address taken.
pub const MAX_SERVER: usize = 253;
/// The longest user name or Matrix id taken (the spec's limit).
pub const MAX_USER: usize = 255;

/// Where to sign in, from what the person typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Server {
    /// A server name, with an optional port: found over HTTPS with Matrix's
    /// own discovery (`.well-known`).
    Name(String),
    /// A plain `http://` address: test builds only (the local test server).
    Address(String),
}

pub const BAD_SERVER: &str =
    "That isn't a server name. Type it as it is in your Matrix id, such as matrix.org.";

/// A server name, `host` or `host:port`: letters, digits, dots and hyphens,
/// lower-cased. An `http://host:port` address only when `allow_http` (test
/// builds). Anything else (a path, a scheme, a space) is refused.
pub fn parse_server(typed: &str, allow_http: bool) -> Result<Server, &'static str> {
    let typed = typed.trim();
    if typed.is_empty() || typed.len() > MAX_SERVER {
        return Err(BAD_SERVER);
    }
    if let Some(rest) = typed.strip_prefix("http://") {
        if !allow_http {
            return Err(BAD_SERVER);
        }
        let host = host_port(rest).ok_or(BAD_SERVER)?;
        return Ok(Server::Address(format!("http://{host}")));
    }
    host_port(typed).map(Server::Name).ok_or(BAD_SERVER)
}

fn host_port(s: &str) -> Option<String> {
    let s = s.to_ascii_lowercase();
    let (host, port) = match s.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (s.as_str(), None),
    };
    if let Some(p) = port {
        let n: u32 = p.parse().ok()?;
        if !(1..=65535).contains(&n) || p.starts_with('0') {
            return None;
        }
    }
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if host.is_empty() || !host.split('.').all(label_ok) {
        return None;
    }
    Some(s)
}

pub const BAD_USER: &str = "That isn't a user name. Type the part before the colon, such as rosa.";

/// A user name (`rosa`) or a full Matrix id (`@rosa:matrix.org`).
pub fn parse_user(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim();
    if typed.is_empty()
        || typed.chars().count() > MAX_USER
        || typed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD_USER);
    }
    if typed.starts_with('@') && !typed.contains(':') {
        return Err(BAD_USER);
    }
    Ok(typed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_only() {
        assert_eq!(
            parse_server(" Matrix.org ", false),
            Ok(Server::Name("matrix.org".into()))
        );
        assert_eq!(
            parse_server("chat.example.org:8448", false),
            Ok(Server::Name("chat.example.org:8448".into()))
        );
        for bad in [
            "",
            "https://matrix.org",
            "http://homeserver:6167",
            "matrix.org/path",
            "matrix .org",
            "-bad.org",
            "a..b",
            "host:0",
            "host:70000",
            "host:080",
            "@rosa:matrix.org",
            "file:///etc",
        ] {
            assert_eq!(parse_server(bad, false), Err(BAD_SERVER), "{bad:?}");
        }
        assert_eq!(parse_server(&"a".repeat(254), false), Err(BAD_SERVER));
    }

    #[test]
    fn plain_http_only_in_test_builds() {
        assert_eq!(
            parse_server("http://homeserver:6167", true),
            Ok(Server::Address("http://homeserver:6167".into()))
        );
        assert_eq!(
            parse_server("http://homeserver:6167/x", true),
            Err(BAD_SERVER)
        );
    }

    #[test]
    fn user_names_and_ids() {
        assert_eq!(parse_user(" rosa "), Ok("rosa".into()));
        assert_eq!(
            parse_user("@rosa:matrix.org"),
            Ok("@rosa:matrix.org".into())
        );
        for bad in ["", "ro sa", "@rosa", "a\u{7}"] {
            assert_eq!(parse_user(bad), Err(BAD_USER), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_private_and_switches_start_off() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let f = Folder::new(t.path().join("pikko/messages"));
        assert!(!f.assistant_reads("!a:x"));
        f.set_assistant("!a:x", true).unwrap();
        assert!(f.assistant_reads("!a:x"));
        assert!(!f.assistant_reads("!b:x"));
        for d in [f.dir().to_path_buf(), f.store()] {
            let mode = fs::metadata(&d).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", d.display());
        }
        let mode = fs::metadata(f.dir().join(CHATS))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        f.set_assistant("!a:x", false).unwrap();
        assert!(f.assistant_chats().is_empty());
        f.remove_all().unwrap();
        assert!(!f.dir().exists());
        f.remove_all().unwrap();
    }
}
