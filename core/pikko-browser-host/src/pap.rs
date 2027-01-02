//! `pap` mode (Task 44c): the add-on's pages, as PAP trees, to the helper.
//!
//! The add-on opens a second native port for it and says `{"type":"pap"}`
//! first; `status` and `summarise` stay on the first port, as they are.
//! In this mode the host is a narrow pipe between the browser and
//! `pikko-input-helper`:
//!
//! - The add-on's route is off by default (ADR-0043, `[pap] browser_addon`
//!   in agentd's config file): then it never connects, and the add-on is
//!   told nothing, so it reads no page.
//! - Nobody reads: it waits for the helper's socket
//!   (`$XDG_RUNTIME_DIR/pikko/pap/browser.sock`) to appear, without
//!   polling: it sleeps in `poll` on an inotify watch and the browser's
//!   pipe, so an idle host uses no CPU. Messages from the browser
//!   meanwhile are dropped.
//! - It connects and passes messages both ways. From the browser only a
//!   `FromBrowser` held to the page contract's types and limits
//!   (`pap_page::browser::decode_from_browser`), at most [`MAX_RATE`] a
//!   second (more are dropped: the helper sees the gap and asks for a
//!   snapshot); to the browser only a `ToBrowser`. Each goes on in its
//!   canonical form, so nothing a page adds passes.
//! - When the helper closes the socket (its session ended), it tells the
//!   browser `stop` and waits again.
//! - It ends when the browser closes its port. A message from the browser
//!   over its limit ends it too, and one from the helper over its limit
//!   ends that connection: neither stream can be trusted to be in step
//!   after it.
//!
//! The helper decides who may connect (the installed host, a child of the
//! browser that owns the windows) and what may be read; the host checks
//! only the shape, the size and the rate.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pap_page::browser::{
    BROWSER_SOCKET, MAX_FROM_BROWSER_BYTES, MAX_TO_BROWSER_BYTES, ToBrowser, decode_from_browser,
    decode_to_browser, wire,
};
use serde_json::Value;

use crate::{HostError, read_frame, write_frame};

/// At most this many messages a second from the browser are passed on.
pub const MAX_RATE: usize = 512;

/// The helper's socket under `runtime` (`$XDG_RUNTIME_DIR`).
pub fn socket_in(runtime: &Path) -> PathBuf {
    runtime.join(BROWSER_SOCKET)
}

/// Whether the first message from the browser asks for `pap` mode.
pub fn asks_for_pap(raw: &[u8]) -> bool {
    serde_json::from_slice::<Value>(raw).is_ok_and(|v| v == serde_json::json!({ "type": "pap" }))
}

/// A file descriptor read and written without buffering and never closed
/// here (stdin and stdout are the process's).
struct Fd(ManuallyDrop<File>);

impl Fd {
    fn new(fd: RawFd) -> Fd {
        // SAFETY: the caller's fd stays open for the host's life and is
        // never closed through this handle (ManuallyDrop).
        Fd(ManuallyDrop::new(unsafe { File::from_raw_fd(fd) }))
    }

    fn raw(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

impl Read for Fd {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Fd {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// Waits until one of `fds` can be read (or has hung up), or `timeout_ms`
/// passes (-1: never). Returns which. It sleeps in the kernel: no wake-ups
/// of its own.
fn wait_readable(fds: &[RawFd], timeout_ms: i32) -> io::Result<Vec<bool>> {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    loop {
        // SAFETY: `polls` is a valid array of `polls.len()` pollfds.
        let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, timeout_ms) };
        if n >= 0 {
            break;
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    Ok(polls
        .iter()
        .map(|p| p.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0)
        .collect())
}

/// An inotify instance with one watch, kept while it watches the same
/// folder: adding it again, or taking it away, would queue `IN_IGNORED`
/// and wake the waiter for nothing, again and again.
struct Watch {
    fd: File,
    /// The folder watched and its watch, while the watch lasts.
    on: Option<(PathBuf, i32)>,
}

impl Watch {
    fn new() -> io::Result<Watch> {
        // SAFETY: plain syscall; the fd is owned by the File from here.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh fd nobody else owns.
        Ok(Watch {
            fd: unsafe { File::from_raw_fd(fd) },
            on: None,
        })
    }

    /// Watches `dir` for anything that may bring the socket: a file made
    /// or moved in, the folder itself gone or moved. Nothing changes while
    /// it already watches `dir`.
    fn watch(&mut self, dir: &Path) -> io::Result<()> {
        if self.on.as_ref().is_some_and(|(d, _)| d == dir) {
            return Ok(());
        }
        if let Some((_, wd)) = self.on.take() {
            // SAFETY: a watch of this instance (it may be gone already).
            unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), wd) };
        }
        let c = CString::new(dir.as_os_str().as_bytes()).map_err(io::Error::other)?;
        let mask = libc::IN_CREATE
            | libc::IN_MOVED_TO
            | libc::IN_ATTRIB
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF;
        // SAFETY: a valid fd and a NUL-terminated path.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
        if wd < 0 {
            return Err(io::Error::last_os_error());
        }
        self.on = Some((dir.to_path_buf(), wd));
        Ok(())
    }

    /// Reads every event waiting. A watch the kernel ended (its folder gone
    /// or moved: `IN_IGNORED`, `IN_DELETE_SELF`, `IN_MOVE_SELF`) is
    /// forgotten, to be made again on the folder that is there now. Returns
    /// whether anything but the end of an old watch happened.
    fn drain(&mut self) -> bool {
        let mut any = false;
        let mut buf = [0u8; 4096];
        loop {
            let n = match (&self.fd).read(&mut buf) {
                Ok(n) if n > 0 => n,
                _ => return any,
            };
            let mut at = 0;
            while at + 16 <= n {
                let field = |i: usize| {
                    u32::from_ne_bytes([
                        buf[at + i],
                        buf[at + i + 1],
                        buf[at + i + 2],
                        buf[at + i + 3],
                    ])
                };
                let wd = field(0) as i32;
                let mask = field(4);
                let len = field(12) as usize;
                at += 16 + len;
                let ours = self.on.as_ref().is_some_and(|(_, w)| *w == wd);
                if mask & libc::IN_IGNORED != 0 {
                    if ours {
                        self.on = None;
                    }
                    continue;
                }
                if ours && mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF) != 0 {
                    self.on = None;
                }
                any = true;
            }
        }
    }
}

/// The nearest folder of `path`'s that exists (to watch for the rest of it
/// to be made).
fn nearest_dir(path: &Path) -> PathBuf {
    let mut at = path.parent();
    while let Some(dir) = at {
        if dir.is_dir() {
            return dir.to_path_buf();
        }
        at = dir.parent();
    }
    PathBuf::from("/")
}

fn is_socket(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// Whether the socket at `path` is this person's, in a folder only this
/// person may use: its owner and its folder's are ours, and the folder
/// lets nobody else in (the helper makes it 0700). Another person's
/// socket, or one in a folder others may write to, is never connected to.
fn socket_is_ours(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no failure mode.
    let me = unsafe { libc::getuid() };
    let sock = std::fs::symlink_metadata(path);
    let dir = path.parent().map(std::fs::symlink_metadata);
    match (sock, dir) {
        (Ok(s), Some(Ok(d))) => {
            s.file_type().is_socket()
                && s.uid() == me
                && d.is_dir()
                && d.uid() == me
                && d.mode() & 0o077 == 0
        }
        _ => false,
    }
}

/// Whether the peer of a connected socket is this person's program.
fn peer_is_ours(s: &UnixStream) -> bool {
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: a valid socket, and a ucred-sized buffer with its length.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    // SAFETY: getuid has no failure mode.
    r == 0 && cred.uid == unsafe { libc::getuid() }
}

/// What a wait ended with.
#[derive(Debug, PartialEq, Eq)]
enum Waited {
    /// The socket is there.
    Ready,
    /// The browser closed its port.
    BrowserGone,
}

/// Reads one message from the browser while nobody reads, and drops it.
fn drop_from_browser(browser: &mut Fd) -> io::Result<Option<Waited>> {
    match read_frame(browser, MAX_FROM_BROWSER_BYTES) {
        Ok(_) => Ok(None),
        Err(HostError::Eof) => Ok(Some(Waited::BrowserGone)),
        Err(HostError::TooBig) => Err(io::Error::other("a message from the browser is too long")),
        Err(HostError::Io(e)) => Err(e),
    }
}

/// Waits for the socket to appear, asleep in `poll` until the folder it
/// is in (or the nearest that exists) changes, or the browser writes.
/// Messages from the browser meanwhile are dropped: nobody reads.
fn wait_for(watch: &mut Watch, browser: &mut Fd, socket: &Path) -> io::Result<Waited> {
    loop {
        // The watch first, then the look: nothing made in between is missed.
        watch.watch(&nearest_dir(socket))?;
        if is_socket(socket) {
            // What the watch saw until now (the socket being made, its
            // folder's mode set) is in this look: left queued, it would cut
            // short the wait after a connection that comes to nothing, and
            // the host would knock again at once.
            watch.drain();
            return Ok(Waited::Ready);
        }
        let ready = wait_readable(&[watch.fd.as_raw_fd(), browser.raw()], -1)?;
        if ready[1]
            && let Some(w) = drop_from_browser(browser)?
        {
            return Ok(w);
        }
        if ready[0] {
            watch.drain();
        }
    }
}

/// Waits `d` after a connection that came to nothing, asleep: less if
/// the socket's folder changes meanwhile (a helper starting again). The
/// browser's messages meanwhile are dropped.
fn pause(
    watch: &mut Watch,
    browser: &mut Fd,
    socket: &Path,
    d: Duration,
) -> io::Result<Option<Waited>> {
    let until = Instant::now() + d;
    loop {
        watch.watch(&nearest_dir(socket))?;
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let ms = i32::try_from(left.as_millis().max(1)).unwrap_or(i32::MAX);
        let ready = wait_readable(&[watch.fd.as_raw_fd(), browser.raw()], ms)?;
        if ready[1]
            && let Some(w) = drop_from_browser(browser)?
        {
            return Ok(Some(w));
        }
        if ready[0] && watch.drain() {
            return Ok(None);
        }
    }
}

/// The first wait after a connection that came to nothing, and the most.
pub const BACK_OFF_FIRST: Duration = Duration::from_millis(500);
pub const BACK_OFF_MOST: Duration = Duration::from_secs(60);

/// The browser's messages in the last second.
struct Rate(std::collections::VecDeque<Instant>);

impl Rate {
    fn take(&mut self, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(1))
        {
            self.0.pop_front();
        }
        if self.0.len() >= MAX_RATE {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

/// Reads one message from the helper: a 4-byte little-endian length, then
/// that much. `TooBig` when it is over `max` (nothing is read past the
/// length).
fn read_helper(r: &mut impl Read, max: usize) -> Result<Vec<u8>, HostError> {
    let mut len = [0u8; 4];
    match r.read(&mut len[..1]) {
        Ok(0) => return Err(HostError::Eof),
        Ok(_) => {}
        Err(e) => return Err(e.into()),
    }
    r.read_exact(&mut len[1..])?;
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(HostError::TooBig);
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Why a connection to the helper ended.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    BrowserGone,
    /// The helper closed it; `heard` when it had said anything first (a
    /// connection it took, not one it turned away).
    HelperGone {
        heard: bool,
    },
}

/// Passes messages between the browser and the helper until either goes.
fn relay(browser: &mut Fd, out: &mut Fd, helper: &mut UnixStream) -> io::Result<Ended> {
    let mut rate = Rate(std::collections::VecDeque::new());
    let mut heard = false;
    loop {
        let ready = wait_readable(&[browser.raw(), helper.as_raw_fd()], -1)?;
        if ready[0] {
            let raw = match read_frame(browser, MAX_FROM_BROWSER_BYTES) {
                Ok(raw) => raw,
                Err(HostError::Eof) => return Ok(Ended::BrowserGone),
                Err(HostError::TooBig) => {
                    return Err(io::Error::other("a message from the browser is too long"));
                }
                Err(HostError::Io(e)) => return Err(e),
            };
            // A message out of shape, or one too many this second, is dropped.
            if rate.take(Instant::now())
                && let Ok(msg) = decode_from_browser(&raw)
                && let Ok(bytes) = wire(&msg)
                && helper.write_all(&bytes).is_err()
            {
                return Ok(Ended::HelperGone { heard });
            }
        }
        if ready[1] {
            let raw = match read_helper(helper, MAX_TO_BROWSER_BYTES) {
                Ok(raw) => raw,
                // Closed, broken or too long: that connection is over.
                Err(_) => return Ok(Ended::HelperGone { heard }),
            };
            heard = true;
            let Ok(msg) = decode_to_browser(&raw) else {
                continue;
            };
            let Ok(v) = serde_json::to_value(&msg) else {
                continue;
            };
            if write_frame(out, &v).is_err() {
                return Ok(Ended::BrowserGone);
            }
        }
    }
}

/// Serves `pap` mode on `input` and `output` (the browser's pipe, after its
/// first message) until the browser closes it; `socket` is where the
/// helper's socket appears while it reads, and `route_on` says whether the
/// add-on's route is on (`[pap] browser_addon`, read afresh each time). A connection that comes to
/// nothing (no socket that takes it, one that isn't this person's, or a
/// helper that turns the host away) is tried again only after a wait that
/// doubles each time, from [`BACK_OFF_FIRST`] to [`BACK_OFF_MOST`].
pub fn serve(
    input: RawFd,
    output: RawFd,
    socket: &Path,
    route_on: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut browser = Fd::new(input);
    let mut out = Fd::new(output);
    let mut watch = Watch::new()?;
    let mut back_off: Option<Duration> = None;
    loop {
        if let Some(d) = back_off
            && pause(&mut watch, &mut browser, socket, d)?.is_some()
        {
            return Ok(());
        }
        match wait_for(&mut watch, &mut browser, socket)? {
            Waited::BrowserGone => return Ok(()),
            Waited::Ready => {}
        }
        let next =
            |b: Option<Duration>| Some(b.map_or(BACK_OFF_FIRST, |d| (d * 2).min(BACK_OFF_MOST)));
        // The add-on's route is off (ADR-0043, the default): the helper
        // opens no socket then, and one that is there anyway is never
        // connected to. Looked at again after a wait, or when the socket's
        // folder changes (a helper that turned it on opens its socket).
        if !route_on() {
            back_off = next(back_off);
            continue;
        }
        if !socket_is_ours(socket) {
            back_off = next(back_off);
            continue;
        }
        let mut helper = match UnixStream::connect(socket) {
            Ok(s) if peer_is_ours(&s) => s,
            // Left from a helper that went, or not this person's.
            _ => {
                back_off = next(back_off);
                continue;
            }
        };
        match relay(&mut browser, &mut out, &mut helper)? {
            Ended::BrowserGone => return Ok(()),
            Ended::HelperGone { heard } => {
                drop(helper);
                if heard {
                    let stop = serde_json::to_value(ToBrowser::Stop).map_err(io::Error::other)?;
                    if write_frame(&mut out, &stop).is_err() {
                        return Ok(());
                    }
                    back_off = None;
                } else {
                    // Turned away: not again at once.
                    back_off = next(back_off);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A pipe standing in for the browser's: open, silent.
    fn quiet_pipe() -> [RawFd; 2] {
        let mut fds = [0; 2];
        // SAFETY: a two-fd buffer.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        fds
    }

    /// A change the host saw before it looked at the socket (here, the
    /// socket being made) is in what it saw: it must not cut short the wait
    /// after the connection that followed came to nothing. A change during
    /// the wait (a helper starting again) still does.
    #[test]
    fn only_a_change_during_the_wait_cuts_it_short() {
        let dir = std::env::temp_dir().join(format!("pap-host-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("browser.sock");
        let fds = quiet_pipe();
        let mut browser = Fd::new(fds[0]);
        let mut watch = Watch::new().unwrap();
        watch.watch(&dir).unwrap();
        // Made after the watch and before the look: its event is queued.
        let _listener = UnixListener::bind(&socket).unwrap();
        assert_eq!(
            wait_for(&mut watch, &mut browser, &socket).unwrap(),
            Waited::Ready
        );
        let began = Instant::now();
        let d = Duration::from_millis(500);
        assert_eq!(pause(&mut watch, &mut browser, &socket, d).unwrap(), None);
        assert!(began.elapsed() >= d, "cut short: {:?}", began.elapsed());

        let other = dir.join("other");
        let maker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            std::fs::write(other, b"").unwrap();
        });
        let began = Instant::now();
        let long = Duration::from_secs(5);
        assert_eq!(
            pause(&mut watch, &mut browser, &socket, long).unwrap(),
            None
        );
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        maker.join().unwrap();

        // SAFETY: the pipe's own fds, closed once (Fd never closes).
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
