//! The local control socket: how Settings (and the `pikko` command, later)
//! drive pairing and the phone list. One JSON line in, one JSON line out.
//!
//! It is a 0600 socket in the person's own runtime folder. A phone can never
//! reach it: the phone's requests only ever go through the allow-list.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::allow::Level;
use crate::link::{Link, PairStatus};

/// Binds the socket, private from the first moment.
pub fn bind(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let l = bind_private(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

/// Binds the socket so that no other user can ever reach it, not even for a
/// moment: it is born in a new folder beside its path that only this user can
/// enter, made 0600 there, and only then linked into place. The umask is
/// never touched: it is the whole process's, so changing it around the bind
/// gave files other threads made meanwhile the wrong mode.
fn bind_private(socket: &Path) -> std::io::Result<UnixListener> {
    bind_private_with(socket, |at: &Path| UnixListener::bind(at))
}

fn bind_private_with(
    socket: &Path,
    bind: impl FnOnce(&Path) -> std::io::Result<UnixListener>,
) -> std::io::Result<UnixListener> {
    let parent = socket
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // Beside the socket, so the link below stays on one filesystem.
    let nest = Nest::new(parent)?;
    let inner = nest.0.join("s");
    let listener = bind(&inner)?;
    std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o600))?;
    // A link, not a rename: it never replaces whatever is at the path (a
    // second link starting at the same moment fails instead).
    std::fs::hard_link(&inner, socket)?;
    Ok(listener)
}

/// A folder only this user can enter, removed with what is in it on drop.
struct Nest(PathBuf);

impl Nest {
    fn new(parent: &Path) -> std::io::Result<Nest> {
        use std::os::unix::fs::DirBuilderExt;
        let mut n = 0u32;
        loop {
            let path = parent.join(format!(".pikko-link-bind-{}-{n}", std::process::id()));
            // The umask can only take bits away from 0700, never add them.
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let nest = Nest(path);
                    // Back to 0700, in case the umask took the owner's own.
                    std::fs::set_permissions(&nest.0, std::fs::Permissions::from_mode(0o700))?;
                    return Ok(nest);
                }
                // Left by an earlier run with the same pid, or someone
                // else's: never used, a new name is tried.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 16 => n += 1,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Nest {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("s"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

pub async fn serve(listener: UnixListener, link: Link) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let link = link.clone();
        tokio::spawn(async move { connection(stream, link).await });
    }
}

async fn connection(stream: UnixStream, link: Link) {
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(v) => handle(&link, &v).await,
            Err(_) => json!({"ok": false, "error": "That isn't a request."}),
        };
        let mut out = reply.to_string();
        out.push('\n');
        if w.write_all(out.as_bytes()).await.is_err() {
            return;
        }
    }
}

fn level_of(s: &str) -> Option<Level> {
    serde_json::from_value(json!(s)).ok()
}

pub async fn handle(link: &Link, v: &Value) -> Value {
    let ok = |extra: Value| {
        let mut o = json!({"ok": true});
        if let (Some(a), Some(b)) = (o.as_object_mut(), extra.as_object()) {
            a.extend(b.clone());
        }
        o
    };
    let err = |e: &str| json!({"ok": false, "error": e});
    match v["cmd"].as_str().unwrap_or("") {
        "pair_start" => match link.pair_start().await {
            Ok(p) => ok(
                json!({"room": p.room, "fragment": p.fragment, "expires_in": p.expires_in.as_secs()}),
            ),
            Err(e) => err(e),
        },
        "pair_status" => match link.pair_status() {
            PairStatus::Idle => ok(json!({"state": "idle"})),
            PairStatus::Waiting { expires_in } => {
                ok(json!({"state": "waiting", "expires_in": expires_in.as_secs()}))
            }
            PairStatus::Request {
                name,
                code,
                expires_in,
            } => ok(
                json!({"state": "request", "name": name, "code": code, "expires_in": expires_in.as_secs()}),
            ),
        },
        "pair_allow" => match link.pair_allow(v["code"].as_str().unwrap_or("")) {
            Ok(()) => ok(json!({})),
            Err(e) => err(e),
        },
        "pair_deny" => {
            link.pair_deny();
            ok(json!({}))
        }
        "pair_cancel" => {
            link.pair_cancel();
            ok(json!({}))
        }
        "status" => ok(json!({
            "connected": link.connected_names(),
            "paired": link.phones().len(),
        })),
        "phones" => ok(json!({"phones": link.phones().into_iter().map(|p| json!({
            "id": p.id, "name": p.name, "level": p.level, "paired_unix": p.paired_unix,
            "connected": link.is_connected(&p.id),
        })).collect::<Vec<_>>()})),
        "set_level" => match (v["id"].as_str(), v["level"].as_str().and_then(level_of)) {
            (Some(id), Some(level)) if link.set_level(id, level) => ok(json!({})),
            _ => err("No such phone or level."),
        },
        "remove" => match v["id"].as_str() {
            Some(id) if link.remove(id) => ok(json!({})),
            _ => err("No such phone."),
        },
        "remove_all" => ok(json!({"removed": link.remove_all()})),
        _ => err("Unknown command."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The process umask, read without changing it: the bits a new folder,
    /// asked for with every bit set, comes out without. (Not from /proc: macOS
    /// has none.)
    fn process_umask() -> u32 {
        use std::os::unix::fs::DirBuilderExt;
        let dir = tempfile::tempdir().unwrap();
        let probe = dir.path().join("probe");
        std::fs::DirBuilder::new()
            .mode(0o777)
            .create(&probe)
            .unwrap();
        0o777 & !std::fs::metadata(&probe).unwrap().permissions().mode()
    }

    /// The umask is the whole process's, so a bind that changes it, even
    /// briefly, gives a file another thread makes at that moment the wrong
    /// mode. The bind is run inside a seam, so "at that moment" is certain,
    /// not a race the test might miss.
    #[tokio::test]
    async fn binding_leaves_the_process_umask_alone() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let outside = process_umask();
        let other = dir.path().join("made-by-another-thread");
        let listener = bind_private_with(&socket, |at| {
            assert_eq!(
                process_umask(),
                outside,
                "the umask is the same during the bind"
            );
            let made = other.clone();
            std::thread::spawn(move || {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o666)
                    .open(&made)
                    .unwrap();
            })
            .join()
            .unwrap();
            UnixListener::bind(at)
        })
        .unwrap();
        let mode = std::fs::metadata(&other).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode,
            0o666 & !outside,
            "another thread's file got its usual mode"
        );
        assert_eq!(process_umask(), outside);
        drop(listener);
    }

    /// While the socket is being made, nobody else can reach it: it is born in
    /// a folder only this user can enter, and the final path only appears once
    /// the socket is 0600.
    #[tokio::test]
    async fn the_socket_is_unreachable_until_it_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let listener = bind_private_with(&socket, |at| {
            assert!(!socket.exists(), "nothing is at the final path yet");
            let nest = at.parent().unwrap();
            assert_ne!(nest, dir.path(), "born in a folder of its own");
            let meta = std::fs::metadata(nest).unwrap();
            use std::os::unix::fs::MetadataExt;
            assert_eq!(meta.permissions().mode() & 0o777, 0o700);
            assert_eq!(meta.uid(), unsafe { libc::geteuid() });
            UnixListener::bind(at)
        })
        .unwrap();
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from("s.sock")],
            "the folder is gone"
        );
        UnixStream::connect(&socket).await.unwrap();
        let (_stream, _) = listener.accept().await.unwrap();
    }

    /// The private bind never replaces a socket already at the path. (`bind`
    /// clears an old one first, as it always has.)
    #[tokio::test]
    async fn a_socket_already_there_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let _first = bind_private(&socket).unwrap();
        assert!(bind_private(&socket).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// `bind` still makes the folder 0700, clears an old socket and leaves a
    /// 0600 socket that a client can reach.
    #[tokio::test]
    async fn bind_replaces_an_old_socket_and_keeps_it_private() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("run").join("control.sock");
        drop(bind(&socket).unwrap());
        assert!(socket.exists(), "the old socket is still there");
        let listener = bind(&socket).unwrap();
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let folder = std::fs::metadata(socket.parent().unwrap()).unwrap();
        assert_eq!(folder.permissions().mode() & 0o777, 0o700);
        assert_eq!(
            std::fs::read_dir(socket.parent().unwrap()).unwrap().count(),
            1
        );
        UnixStream::connect(&socket).await.unwrap();
        let (_stream, _) = listener.accept().await.unwrap();
    }

    const WIDE_UMASK_CHILD: &str = "PIKKO_LINK_TEST_WIDE_UMASK_DIR";

    /// Even under a wide-open umask the socket ends up 0600. Setting the umask
    /// is itself process-wide, so that part runs in a child test process.
    #[tokio::test]
    async fn the_socket_is_private_even_with_a_wide_open_umask() {
        if let Some(dir) = std::env::var_os(WIDE_UMASK_CHILD) {
            let socket = PathBuf::from(dir).join("s.sock");
            // SAFETY: umask only changes this (child) process's mask.
            unsafe { libc::umask(0) };
            let listener = bind_private(&socket).unwrap();
            let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            assert_eq!(process_umask(), 0, "the umask is put back");
            drop(listener);
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "control::tests::the_socket_is_private_even_with_a_wide_open_umask",
                "--test-threads=1",
            ])
            .env(WIDE_UMASK_CHILD, dir.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
