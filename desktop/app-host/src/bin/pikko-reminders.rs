//! `pikko-reminders`: shows Calendar's reminders when their time comes, with no window open.

use std::collections::HashMap;
use std::convert::Infallible;
use std::env;
use std::error::Error;
use std::ffi::CStr;
use std::fs;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use chrono_tz::Tz;
use futures_util::StreamExt;
use futures_util::stream::select;
use pikko_apps_core::calendar::reminders::{self, Seen};
use pikko_apps_core::calendar::{Event, here};
use pikko_apps_core::private;
use pikko_login::session::{locked_hint, own_session};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use rustix::io::Errno;
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};
use uuid::Uuid;
use zbus::{Variant, connection, fdo};

const NOTIFY: &str = "org.freedesktop.Notifications";
const LOGIN: &str = "org.freedesktop.login1";
const FILE: &str = "calendar-reminders.json";
const MAX_FILE: u64 = 64 << 20;
/// How long the desktop may take to show one.
const WITHIN: Duration = Duration::from_secs(10);
/// How soon one that nobody showed is tried again, and the longest wait between tries, in seconds.
const SOON: i64 = 1;
const LATE: i64 = 300;

fn main() -> ExitCode {
    let Err(e) = run();
    eprintln!("pikko-reminders: {e}");
    ExitCode::FAILURE
}

fn run() -> Result<Infallible, Box<dyn Error>> {
    let home = PathBuf::from(env::var_os("HOME").ok_or("no home folder")?);
    let var = |name: &str| env::var(name).ok();
    let root = here::folder(var("XDG_DATA_HOME").as_deref(), &home);
    let calendars = root.join("calendars");
    let file = private::state_file(var("XDG_STATE_HOME").as_deref(), &home, FILE);

    let sleep = Sleep::new()?;
    sleep.watch(Path::new("/etc"))?;
    fs::create_dir_all(&calendars)?;
    sleep.watch(&calendars)?;
    let mut events = reminders::events(&root)?;
    let mut seen = match read(&file) {
        Ok(Some(seen)) => seen,
        Ok(None) => Seen::new(Utc::now(), &here::zone()),
        Err(e) => {
            eprintln!("pikko-reminders: {} can't be read: {e}", file.display());
            Seen::new(Utc::now(), &here::zone())
        }
    };
    let mut wait = SOON;
    loop {
        // Behind the lock nobody would see it, and later it would only be in the history.
        if !seen.due(&events, Utc::now(), &here::zone()).is_empty()
            && zbus::block_on(until_unlocked()).unwrap_or(false)
        {
            read_again(&root, &mut events);
        }
        let (now, zone) = (Utc::now(), here::zone());
        let again = match show(&mut seen, &events, now, &zone) {
            Ok(()) => {
                seen.done(now, &zone);
                wait = SOON;
                None
            }
            Err(e) => {
                eprintln!("pikko-reminders: nobody showed it: {e}");
                let again = now + TimeDelta::seconds(wait);
                wait = (wait * 2).min(LATE);
                Some(again)
            }
        };
        if let Err(e) = private::write(&file, &serde_json::to_vec(&seen)?) {
            eprintln!("pikko-reminders: {} can't be written: {e}", file.display());
        }
        // Not before: an event that had started when it was made isn't shown.
        fs::create_dir_all(&calendars)?;
        sleep.watch(&calendars)?;
        read_again(&root, &mut events);
        let next = seen.next(&events, now, &zone);
        sleep.until(match again {
            Some(again) if next > now => again.min(next),
            Some(again) => again,
            None => next,
        })?;
    }
}

fn read_again(root: &Path, events: &mut Vec<(Uuid, Event)>) {
    match reminders::events(root) {
        Ok(now) => *events = now,
        Err(e) => eprintln!("pikko-reminders: the calendars can't be read: {e}"),
    }
}

/// Whether the screen was locked. If so, it is back once it isn't any more.
async fn until_unlocked() -> zbus::Result<bool> {
    let bus = connection::Builder::system()
        .method_timeout(WITHIN)
        .build()
        .await?;
    let session = own_session(&bus).await?;
    let properties = fdo::PropertiesProxy::builder(&bus)
        .destination(LOGIN)
        .path(session.path.as_str())
        .build()
        .await?;
    let changes = properties.receive_properties_changed().await?;
    let names = fdo::DBusProxy::new(&bus).await?;
    let gone = names
        .receive_name_owner_changed_with_args(&[(0, LOGIN)])
        .await?;
    let mut news = Box::pin(select(changes.map(drop), gone.map(drop)));
    let mut waited = false;
    while locked_hint(&bus, &session).await? {
        waited = true;
        if news.next().await.is_none() {
            break;
        }
    }
    if waited {
        // The desktop hears of it at the same moment, and may need a little longer.
        thread::sleep(Duration::from_secs(1));
    }
    Ok(waited)
}

fn read(file: &Path) -> io::Result<Option<Seen>> {
    let bytes = private::read(file, MAX_FILE)?;
    Ok(bytes.map(|b| serde_json::from_slice(&b)).transpose()?)
}

/// Shows what is due by `now`.
fn show(
    seen: &mut Seen,
    events: &[(Uuid, Event)],
    now: DateTime<Utc>,
    zone: &Tz,
) -> zbus::Result<()> {
    let due = seen.due(events, now, zone);
    if due.is_empty() {
        return Ok(());
    }
    let notices = reminders::notices(due, now, zone, h12());
    zbus::block_on(async {
        let bus = connection::Builder::session()
            .method_timeout(WITHIN)
            .build()
            .await?;
        for notice in notices {
            let hints = HashMap::from([("desktop-entry", Variant::from("org.pikkoos.Calendar"))]);
            let (title, body) = (notice.title.as_str(), notice.body.as_str());
            let actions: Vec<&str> = Vec::new();
            bus.call_method(
                Some(NOTIFY),
                "/org/freedesktop/Notifications",
                Some(NOTIFY),
                "Notify",
                &("Calendar", 0u32, "", title, body, actions, hints, -1i32),
            )
            .await?;
            seen.mark(&notice.of);
        }
        Ok(())
    })
}

/// 12 or 24 hours, as the menu bar has them.
fn h12() -> bool {
    Command::new("/usr/bin/timeout")
        .args(["2", "/usr/bin/gsettings", "get"])
        .args(["org.gnome.desktop.interface", "clock-format"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|said| said.stdout.starts_with(b"'12h'"))
}

/// Waits for a time on the clock, or for a change in a folder.
struct Sleep {
    clock: OwnedFd,
    files: OwnedFd,
}

impl Sleep {
    fn new() -> io::Result<Sleep> {
        let flags = TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK;
        Ok(Sleep {
            clock: timerfd_create(TimerfdClockId::Realtime, flags)?,
            files: inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?,
        })
    }

    fn watch(&self, folder: &Path) -> io::Result<()> {
        let what = WatchFlags::CREATE
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::MOVE
            | WatchFlags::DELETE
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR;
        inotify::add_watch(&self.files, folder, what)?;
        Ok(())
    }

    /// Back at `at`, or before that when the clock is set, the computer wakes, or a file changes.
    fn until(&self, at: DateTime<Utc>) -> io::Result<()> {
        let time = |tv_sec, tv_nsec| Timespec { tv_sec, tv_nsec };
        let alarm = Itimerspec {
            it_interval: time(0, 0),
            it_value: time(at.timestamp().max(1), 0),
        };
        let flags = TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET;
        match timerfd_settime(&self.clock, flags, &alarm) {
            Err(Errno::CANCELED) => return Ok(()),
            set => set?,
        };
        loop {
            let mut fds = [
                PollFd::new(&self.clock, PollFlags::IN),
                PollFd::new(&self.files, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Err(Errno::INTR) => continue,
                ready => ready?,
            };
            if !fds[0].revents().is_empty() {
                // Without this the next wait would end at once.
                let _ = rustix::io::read(&self.clock, &mut [0u8; 8]);
                return Ok(());
            }
            if self.changed()? {
                return Ok(());
            }
        }
    }

    /// Whether what changed was a calendar or the time zone.
    fn changed(&self) -> io::Result<bool> {
        let mut buf = [MaybeUninit::uninit(); 4096];
        let mut all = inotify::Reader::new(&self.files, &mut buf);
        let mut ours = false;
        loop {
            match all.next() {
                Ok(event) => ours |= event.file_name().is_none_or(is_ours),
                Err(Errno::AGAIN) => return Ok(ours),
                Err(e) => return Err(e.into()),
            }
        }
    }
}

fn is_ours(name: &CStr) -> bool {
    let name = name.to_bytes();
    name == b"localtime" || name.ends_with(b".ics")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::{TempDir, tempdir};

    const LONG: TimeDelta = TimeDelta::hours(1);

    fn watched() -> (Sleep, TempDir) {
        let (sleep, dir) = (Sleep::new().unwrap(), tempdir().unwrap());
        sleep.watch(dir.path()).unwrap();
        (sleep, dir)
    }

    #[test]
    fn a_calendar_or_the_zone_ends_the_wait() {
        let (sleep, dir) = watched();
        let start = Utc::now();
        let file = dir.path().join("a.ics");
        fs::write(&file, "").unwrap();
        sleep.until(start + LONG).unwrap();
        fs::remove_file(&file).unwrap();
        sleep.until(start + LONG).unwrap();
        // As systemd changes the time zone: a new link in the place of the old one.
        symlink("/usr/share/zoneinfo/Asia/Dubai", dir.path().join("new")).unwrap();
        fs::rename(dir.path().join("new"), dir.path().join("localtime")).unwrap();
        sleep.until(start + LONG).unwrap();
        drop(dir);
        sleep.until(start + LONG).unwrap();
        assert!(Utc::now() - start < LONG);
    }

    #[test]
    fn nothing_else_does_until_its_time() {
        let (sleep, dir) = watched();
        fs::write(dir.path().join("a.ics.tmp"), "").unwrap();
        fs::write(dir.path().join("resolv.conf"), "").unwrap();
        for _ in 0..2 {
            let at = Utc::now() + TimeDelta::seconds(2);
            sleep.until(at).unwrap();
            assert!(Utc::now().timestamp() >= at.timestamp());
        }
        sleep.until(Utc::now() - LONG).unwrap();
    }

    #[test]
    fn what_was_shown_is_kept() {
        let dir = tempdir().unwrap();
        let file = dir.path().join(FILE);
        assert!(read(&file).unwrap().is_none());
        let seen = Seen::new(Utc::now(), &Tz::UTC);
        private::write(&file, &serde_json::to_vec(&seen).unwrap()).unwrap();
        assert_eq!(read(&file).unwrap(), Some(seen));
        fs::write(&file, "{").unwrap();
        assert!(read(&file).is_err());
    }
}
