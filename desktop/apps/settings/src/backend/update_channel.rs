//! Settings' Updates & recovery page: which channel this computer follows
//! (stable or test builds) and "Update now".
//!
//! Both do what `pikko updates channel` and `pikko updates now` do, by running
//! that program: `pkexec /usr/bin/pikko updates ...`, so polkit asks the person
//! for their password through the session's agent (the window never sees it)
//! and Settings never writes a system file itself. Nothing the page sends is a
//! path, a program or a package name: the channel is one of two words and the
//! rest of the command is fixed here.
//!
//! The channel is read from the file `pikko updates channel testing` writes
//! ([`TESTING_SOURCES`]); the page is hidden on a computer that was not
//! installed from the Plutos update source (no [`STABLE_SOURCES`]) or has no
//! `pikko` program, which is a Mac, a preview session or a rig.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use pikko_app_bridge::{UpdateChannel, UpdateChannelReply};
use serde_json::Value;

const FAILED: &str = "I couldn't read that.";
const NOT_HERE: &str = "This computer doesn't get its updates from Plutos.";
const NOT_DONE: &str = "That didn't work. Nothing was changed. Try again.";
const CANCELLED: &str = "That was cancelled, so nothing was changed.";
const UPDATE_FAILED: &str =
    "The update didn't finish. Nothing was lost. Try again in a little while.";
const UPDATE_CANCELLED: &str = "That was cancelled, so nothing was updated.";
const UPDATE_DONE: &str = "The update finished.";
const NOW_REFUSED: &str = "Plutos is already looking for updates. Wait a moment.";

pub const PIKKO: &str = "/usr/bin/pikko";
pub const PKEXEC: &str = "/usr/bin/pkexec";
pub const STABLE_SOURCES: &str = "/etc/apt/sources.list.d/pikko.sources";
pub const TESTING_SOURCES: &str = "/etc/apt/sources.list.d/pikko-testing.sources";
const DPKG_QUERY: &str = "/usr/bin/dpkg-query";

/// Looking for and installing updates can take a while; the page shows that
/// it is working until then.
const NOW_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const CHANNEL_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OUTPUT: usize = 64 * 1024;

/// How a program ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// Exit status 0, with what it printed.
    Done(String),
    /// polkit's own "not allowed" or "dismissed" (pkexec exits 126 or 127).
    NotAuthorised,
    /// Any other failure, or too long.
    Failed,
}

/// The system, as this part of the page uses it (a fake in unit tests).
#[async_trait(?Send)]
pub trait ChannelPort {
    /// Whether a channel can be chosen here at all.
    fn supported(&self) -> bool;
    /// The channel in use now.
    fn channel(&self) -> UpdateChannel;
    /// The installed Pikko version; `None` when it can't be read.
    async fn version(&self) -> Option<String>;
    /// `pkexec pikko updates channel <word>`.
    async fn set_channel(&self, to: UpdateChannel) -> Ended;
    /// `pkexec pikko updates now`.
    async fn update_now(&self) -> Ended;
}

/// The last thing the update program said, as one plain line: it prints
/// "Looking for updates..." first and the result last.
pub fn result_words(printed: &str) -> String {
    let line = printed
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("");
    let line: String = line.chars().filter(|c| !c.is_control()).take(240).collect();
    if line.is_empty() || line.starts_with("Looking for updates") {
        UPDATE_DONE.to_owned()
    } else {
        line
    }
}

pub struct UpdateChannels {
    port: Rc<dyn ChannelPort>,
}

impl UpdateChannels {
    pub fn production() -> UpdateChannels {
        UpdateChannels {
            port: Rc::new(SystemChannel::new()),
        }
    }

    pub fn with_port(port: Rc<dyn ChannelPort>) -> UpdateChannels {
        UpdateChannels { port }
    }

    async fn reply(&self, words: &str) -> Result<Value, String> {
        let available = self.port.supported();
        let reply = UpdateChannelReply {
            available,
            channel: if available {
                self.port.channel()
            } else {
                UpdateChannel::Stable
            },
            version: if available {
                self.port.version().await.unwrap_or_default()
            } else {
                String::new()
            },
            words: words.to_owned(),
        };
        serde_json::to_value(reply).map_err(|_| FAILED.to_owned())
    }

    /// `UpdatesChannelInfo`.
    pub async fn info(&self) -> Result<Value, String> {
        self.reply("").await
    }

    /// `UpdatesSetChannel`: refused when this computer has no Plutos update
    /// source; nothing is run when it already follows that channel.
    pub async fn set_channel(&self, to: UpdateChannel) -> Result<Value, String> {
        if !self.port.supported() {
            return Err(NOT_HERE.to_owned());
        }
        if self.port.channel() != to {
            match self.port.set_channel(to).await {
                Ended::Done(_) => {}
                Ended::NotAuthorised => return Err(CANCELLED.to_owned()),
                Ended::Failed => return Err(NOT_DONE.to_owned()),
            }
        }
        let words = match to {
            UpdateChannel::Testing => {
                "This computer now gets test builds. Choose Update now to get the first one."
            }
            UpdateChannel::Stable => {
                "This computer now gets only releases. A test build that is already installed stays until the next release."
            }
        };
        self.reply(words).await
    }

    /// `UpdatesNow`: its words say what changed, or that nothing did.
    pub async fn update_now(&self) -> Result<Value, String> {
        if !self.port.supported() {
            return Err(NOT_HERE.to_owned());
        }
        match self.port.update_now().await {
            Ended::Done(printed) => self.reply(&result_words(&printed)).await,
            Ended::NotAuthorised => Err(UPDATE_CANCELLED.to_owned()),
            Ended::Failed => Err(UPDATE_FAILED.to_owned()),
        }
    }
}

/// The real system: files and programs at their fixed places.
pub struct SystemChannel {
    stable_sources: PathBuf,
    testing_sources: PathBuf,
    pikko: PathBuf,
    busy: std::cell::Cell<bool>,
}

impl SystemChannel {
    pub fn new() -> SystemChannel {
        SystemChannel {
            stable_sources: STABLE_SOURCES.into(),
            testing_sources: TESTING_SOURCES.into(),
            pikko: PIKKO.into(),
            busy: std::cell::Cell::new(false),
        }
    }
}

impl Default for SystemChannel {
    fn default() -> Self {
        Self::new()
    }
}

async fn run(program: &str, args: &[&str], limit: Duration) -> Ended {
    let mut argv: Vec<&OsStr> = vec![OsStr::new(program)];
    argv.extend(args.iter().map(OsStr::new));
    let proc = match gio::Subprocess::newv(
        &argv,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pikko-settings: could not start an update program: {e}");
            return Ended::Failed;
        }
    };
    let done =
        gio::glib::future_with_timeout(limit, proc.communicate_utf8_future(None::<String>)).await;
    let (out, err) = match done {
        Ok(Ok((out, err))) => (
            out.map(|s| s.to_string()).unwrap_or_default(),
            err.map(|s| s.to_string()).unwrap_or_default(),
        ),
        Ok(Err(e)) => {
            eprintln!("pikko-settings: an update program failed: {e}");
            return Ended::Failed;
        }
        Err(_) => {
            eprintln!("pikko-settings: an update program took too long");
            proc.force_exit();
            return Ended::Failed;
        }
    };
    if proc.is_successful() {
        let mut out = out;
        out.truncate(MAX_OUTPUT);
        return Ended::Done(out);
    }
    // For whoever debugs it; never shown.
    eprintln!(
        "pikko-settings: an update program ended with {}: {}",
        proc.exit_status(),
        err.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
    );
    match proc.exit_status() {
        126 | 127 => Ended::NotAuthorised,
        _ => Ended::Failed,
    }
}

#[async_trait(?Send)]
impl ChannelPort for SystemChannel {
    fn supported(&self) -> bool {
        self.pikko.exists() && self.stable_sources.exists()
    }

    fn channel(&self) -> UpdateChannel {
        if self.testing_sources.exists() {
            UpdateChannel::Testing
        } else {
            UpdateChannel::Stable
        }
    }

    async fn version(&self) -> Option<String> {
        match run(DPKG_QUERY, &["-W", "-f=${Version}", "pikko"], QUERY_TIMEOUT).await {
            Ended::Done(v) => {
                let v = v.trim();
                (!v.is_empty() && v.len() < 64 && v.chars().all(|c| c.is_ascii_graphic()))
                    .then(|| v.to_owned())
            }
            _ => None,
        }
    }

    async fn set_channel(&self, to: UpdateChannel) -> Ended {
        let word = match to {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Testing => "testing",
        };
        let pikko = self.pikko.to_string_lossy().into_owned();
        run(
            PKEXEC,
            &[&pikko, "updates", "channel", word],
            CHANNEL_TIMEOUT,
        )
        .await
    }

    async fn update_now(&self) -> Ended {
        // One at a time: a second press while one runs is refused, not queued.
        if self.busy.replace(true) {
            eprintln!("pikko-settings: {NOW_REFUSED}");
            return Ended::Failed;
        }
        let pikko = self.pikko.to_string_lossy().into_owned();
        let ended = run(PKEXEC, &[&pikko, "updates", "now"], NOW_TIMEOUT).await;
        self.busy.set(false);
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Fake {
        supported: bool,
        channel: Cell<UpdateChannel>,
        ended: RefCell<Ended>,
        ran: RefCell<Vec<String>>,
    }

    fn fake(supported: bool, channel: UpdateChannel, ended: Ended) -> Rc<Fake> {
        Rc::new(Fake {
            supported,
            channel: Cell::new(channel),
            ended: RefCell::new(ended),
            ran: RefCell::new(Vec::new()),
        })
    }

    #[async_trait(?Send)]
    impl ChannelPort for Fake {
        fn supported(&self) -> bool {
            self.supported
        }
        fn channel(&self) -> UpdateChannel {
            self.channel.get()
        }
        async fn version(&self) -> Option<String> {
            Some("0.4.0~test202612131200".into())
        }
        async fn set_channel(&self, to: UpdateChannel) -> Ended {
            self.ran.borrow_mut().push(format!("channel {to:?}"));
            let e = self.ended.borrow().clone();
            if matches!(e, Ended::Done(_)) {
                self.channel.set(to);
            }
            e
        }
        async fn update_now(&self) -> Ended {
            self.ran.borrow_mut().push("now".into());
            self.ended.borrow().clone()
        }
    }

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        gio::glib::MainContext::new().block_on(f)
    }

    fn field(v: &Value, k: &str) -> Value {
        v.get(k).cloned().unwrap_or(Value::Null)
    }

    #[test]
    fn the_last_line_is_the_result() {
        assert_eq!(
            result_words("Looking for updates...\nPlutos updated from 0.3.0 to 0.4.0.\n"),
            "Plutos updated from 0.3.0 to 0.4.0."
        );
        assert_eq!(result_words("Looking for updates...\n"), UPDATE_DONE);
        assert_eq!(result_words(""), UPDATE_DONE);
        assert_eq!(result_words("a\u{1b}[31mb\n"), "a[31mb");
    }

    #[test]
    fn an_unsupported_computer_says_so_and_runs_nothing() {
        let f = fake(false, UpdateChannel::Stable, Ended::Done(String::new()));
        let u = UpdateChannels::with_port(f.clone());
        let v = block(u.info()).unwrap();
        assert_eq!(field(&v, "available"), Value::Bool(false));
        assert!(block(u.set_channel(UpdateChannel::Testing)).is_err());
        assert!(block(u.update_now()).is_err());
        assert!(f.ran.borrow().is_empty());
    }

    #[test]
    fn choosing_the_channel_runs_the_program_once_and_reads_it_back() {
        let f = fake(true, UpdateChannel::Stable, Ended::Done(String::new()));
        let u = UpdateChannels::with_port(f.clone());
        let v = block(u.set_channel(UpdateChannel::Testing)).unwrap();
        assert_eq!(field(&v, "channel"), Value::String("testing".into()));
        assert_eq!(f.ran.borrow().as_slice(), ["channel Testing"]);
        // Already there: nothing is run (and no password is asked for).
        block(u.set_channel(UpdateChannel::Testing)).unwrap();
        assert_eq!(f.ran.borrow().len(), 1);
    }

    #[test]
    fn a_dismissed_password_changes_nothing() {
        let f = fake(true, UpdateChannel::Stable, Ended::NotAuthorised);
        let u = UpdateChannels::with_port(f.clone());
        assert_eq!(
            block(u.set_channel(UpdateChannel::Testing)),
            Err(CANCELLED.to_owned())
        );
        assert_eq!(block(u.update_now()), Err(UPDATE_CANCELLED.to_owned()));
        let v = block(u.info()).unwrap();
        assert_eq!(field(&v, "channel"), Value::String("stable".into()));
    }

    #[test]
    fn update_now_says_what_the_program_said() {
        let f = fake(
            true,
            UpdateChannel::Testing,
            Ended::Done(
                "Looking for updates...\nPlutos is up to date (0.4.0~test202612131200).\n".into(),
            ),
        );
        let u = UpdateChannels::with_port(f);
        let v = block(u.update_now()).unwrap();
        assert_eq!(
            field(&v, "words"),
            Value::String("Plutos is up to date (0.4.0~test202612131200).".into())
        );
        assert_eq!(
            field(&v, "version"),
            Value::String("0.4.0~test202612131200".into())
        );
    }

    #[test]
    fn a_failed_update_is_plain_words() {
        let f = fake(true, UpdateChannel::Stable, Ended::Failed);
        let u = UpdateChannels::with_port(f);
        assert_eq!(block(u.update_now()), Err(UPDATE_FAILED.to_owned()));
        assert_eq!(
            block(u.set_channel(UpdateChannel::Testing)),
            Err(NOT_DONE.to_owned())
        );
    }
}
