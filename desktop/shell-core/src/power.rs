//! Shut down, Restart and Log out (design 9.5.3), the restart toast (9.5.2)
//! and "Pikko was updated", the parts that need no GTK.
//!
//! - **The flow** ([`PowerFlow`]): each app window is asked to close (apps
//!   show their own save dialogs). When every one has closed, it goes ahead;
//!   after [`STILL_OPEN_AFTER`] the apps still open are listed, with "Shut
//!   down anyway" and Cancel. It goes ahead once at most, and never after
//!   Cancel. Going ahead is the host's: logind's `PowerOff(true)`,
//!   `Reboot(true)` (interactive, so polkit asks when something holds the
//!   computer up) or `TerminateSession` for this session.
//! - **What holds it up** ([`busy_words`]): logind's blocking `shutdown`
//!   inhibitors, as "{who} is {why}". App names, `who` and `why` are
//!   outside text: made plain and short here, shown as text only.
//! - **The restart toast** ([`RestartToast`]): "Restart to finish updating"
//!   while `/run/reboot-required` exists, with Now (the Restart flow) and
//!   Remind me (hidden for [`REMIND_AFTER`], in memory). Never while the
//!   screen is locked or presenting; it waits. It never restarts anything.
//! - **Updated** ([`exe_was_replaced`]): the shell's own binary was replaced
//!   on disk (a package upgrade); the shell says so once and never restarts
//!   itself.

use std::path::Path;
use std::time::{Duration, Instant};

use pikko_bridge::{PowerAction, PowerView};

use crate::appmatch::AppEntry;
use crate::menubar::{MAX_APP_NAME, front_app, plain_text};
use crate::notify::Incoming;
use crate::toplevel::{Toplevel, ToplevelId};

/// How long apps have to close before the ones still open are listed.
pub const STILL_OPEN_AFTER: Duration = Duration::from_secs(10);
/// How long Remind me hides the restart toast.
pub const REMIND_AFTER: Duration = Duration::from_secs(4 * 3600);
/// The file Ubuntu's update tools leave when a restart is needed.
pub const REBOOT_REQUIRED: &str = "/run/reboot-required";
/// The restart toast's words.
pub const RESTART_TOAST: &str = "Restart to finish updating";
/// The most lines of apps (or of what is busy) the dialog lists.
pub const MAX_LISTED: usize = 8;
/// `why` in an inhibitor's words, at most.
const MAX_WHY: usize = 80;

/// "Pikko was updated. Log out and in to finish.", as one of the shell's
/// own notifications (shown once).
pub const UPDATED_FROM: &str = "Plutos";
pub const UPDATED_SUMMARY: &str = "Plutos was updated";
pub const UPDATED_BODY: &str = "Log out and in to finish.";

/// What the flow says next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PowerStep {
    /// Nothing to do now.
    Waiting,
    /// Go ahead (once).
    Proceed,
    /// Show (or update) the list of apps still open, by name.
    ShowStillOpen(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    /// Windows were asked to close; the list shows at the deadline.
    Asking { deadline: Instant },
    /// The list is shown, with these names.
    Shown(Vec<String>),
    /// It went ahead, or was cancelled.
    Over,
}

/// One Shut down, Restart or Log out, from the request to going ahead.
#[derive(Debug, Clone)]
pub struct PowerFlow {
    action: PowerAction,
    /// The windows asked to close and still open, with their app's name.
    open: Vec<(ToplevelId, String)>,
    state: State,
}

/// The name a window's app is listed under: the installed app's name, the
/// app id's last part, else its title (all plain), else "An app".
pub(crate) fn app_name(w: &Toplevel, apps: &[AppEntry]) -> String {
    front_app(w, apps)
        .map(|f| f.name)
        .or_else(|| Some(plain_text(&w.title, MAX_APP_NAME)).filter(|t| !t.is_empty()))
        .unwrap_or_else(|| "An app".to_owned())
}

impl PowerFlow {
    /// Starts `action`: every window in `windows` is to be asked to close
    /// (their ids are returned). Apps are named by their app id.
    pub fn start(
        action: PowerAction,
        windows: &[Toplevel],
        now: Instant,
    ) -> (PowerFlow, Vec<ToplevelId>) {
        PowerFlow::start_with_apps(action, windows, &[], now)
    }

    /// [`start`](Self::start), naming apps after the installed apps in
    /// `apps` where a window matches one.
    pub fn start_with_apps(
        action: PowerAction,
        windows: &[Toplevel],
        apps: &[AppEntry],
        now: Instant,
    ) -> (PowerFlow, Vec<ToplevelId>) {
        // Switch user never asks an app to close: the session stays as it is.
        let windows = if action == PowerAction::SwitchUser {
            &[][..]
        } else {
            windows
        };
        let open: Vec<(ToplevelId, String)> =
            windows.iter().map(|w| (w.id, app_name(w, apps))).collect();
        let ask = open.iter().map(|(id, _)| *id).collect();
        let flow = PowerFlow {
            action,
            open,
            state: State::Asking {
                deadline: now + STILL_OPEN_AFTER,
            },
        };
        (flow, ask)
    }

    pub fn action(&self) -> PowerAction {
        self.action
    }

    /// The window `id` closed.
    pub fn on_closed(&mut self, id: ToplevelId) {
        self.open.retain(|(w, _)| *w != id);
    }

    /// The apps still open, each once, in the order their windows were.
    fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (_, n) in &self.open {
            if !out.contains(n) {
                out.push(n.clone());
            }
        }
        out
    }

    /// Where the flow is at `now`: go ahead when every window asked has
    /// closed; at the deadline, the list of apps still open (again
    /// whenever it changes).
    pub fn tick(&mut self, now: Instant) -> PowerStep {
        match &self.state {
            State::Over => PowerStep::Waiting,
            _ if self.open.is_empty() => {
                self.state = State::Over;
                PowerStep::Proceed
            }
            State::Asking { deadline } if now < *deadline => PowerStep::Waiting,
            State::Shown(names) if *names == self.names() => PowerStep::Waiting,
            _ => {
                let names = self.names();
                self.state = State::Shown(names.clone());
                PowerStep::ShowStillOpen(names)
            }
        }
    }

    /// "Shut down anyway": go ahead now, once; nothing after Cancel.
    pub fn force(&mut self) -> PowerStep {
        if self.state == State::Over {
            return PowerStep::Waiting;
        }
        self.state = State::Over;
        PowerStep::Proceed
    }

    /// Cancel: the flow stops (windows already closed stay closed).
    pub fn cancel(&mut self) {
        self.state = State::Over;
    }

    /// Every window asked has closed.
    pub fn all_closed(&self) -> bool {
        self.open.is_empty()
    }

    /// It went ahead or was cancelled.
    pub fn is_over(&self) -> bool {
        self.state == State::Over
    }

    /// When the list is due, while windows are still being asked.
    pub fn deadline(&self) -> Option<Instant> {
        match self.state {
            State::Asking { deadline } => Some(deadline),
            _ => None,
        }
    }
}

/// An inhibitor as logind lists it (`ListInhibitors`): what it holds up
/// (colon-separated), who, why and its mode (`block` or `delay`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inhibitor {
    pub what: String,
    pub who: String,
    pub why: String,
    pub mode: String,
}

/// "{who} is {why}", both made plain and short ("Firefox is downloading").
pub fn inhibitor_words(who: &str, why: &str) -> String {
    let who = plain_text(who, MAX_APP_NAME);
    let why = plain_text(why, MAX_WHY);
    let who = if who.is_empty() {
        "An app".to_owned()
    } else {
        who
    };
    let why = if why.is_empty() {
        "busy".to_owned()
    } else {
        why
    };
    format!("{who} is {why}")
}

/// What holds `action` up, in words: blocking `shutdown` inhibitors (for
/// Shut down and Restart; nothing holds up Log out), each once.
pub fn busy_words(action: PowerAction, list: &[Inhibitor]) -> Vec<String> {
    if !matches!(action, PowerAction::ShutDown | PowerAction::Restart) {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for i in list {
        if i.mode == "block" && i.what.split(':').any(|w| w == "shutdown") {
            let w = inhibitor_words(&i.who, &i.why);
            if !out.contains(&w) && out.len() < MAX_LISTED {
                out.push(w);
            }
        }
    }
    out
}

/// The dialog for `action`: the apps still open (at most [`MAX_LISTED`],
/// and how many more), what is busy, and whether an update is ready (never
/// for Log out).
pub fn power_view(
    action: PowerAction,
    apps: &[String],
    busy: &[String],
    update: bool,
) -> PowerView {
    PowerView {
        action,
        ask: false,
        apps: apps.iter().take(MAX_LISTED).cloned().collect(),
        more: u32::try_from(apps.len().saturating_sub(MAX_LISTED)).unwrap_or(u32::MAX),
        busy: busy.iter().take(MAX_LISTED).cloned().collect(),
        update: update && matches!(action, PowerAction::ShutDown | PowerAction::Restart),
    }
}

/// The question asked first, before any app is asked to close ("Shut down
/// now?", with Cancel focused).
pub fn ask_view(action: PowerAction) -> PowerView {
    PowerView {
        action,
        ask: true,
        apps: Vec::new(),
        more: 0,
        busy: Vec::new(),
        update: false,
    }
}

/// PackageKit's `Offline.Trigger` action for "Update and {action}"; the
/// computer then restarts into the update, which ends in this action.
pub fn offline_action(action: PowerAction) -> Option<&'static str> {
    match action {
        PowerAction::ShutDown => Some("power-off"),
        PowerAction::Restart => Some("reboot"),
        _ => None,
    }
}

/// "Update and {action}": PackageKit installs the prepared update on the
/// next start, then does the action (`trigger`), and the computer restarts
/// into it (`reboot`). If the restart is refused or cancelled, the trigger
/// is undone (`cancel`, PackageKit's `Offline.Cancel`), so a later
/// ordinary shut down doesn't install it unasked.
pub async fn update_and_go<T, TF, R, RF, C, CF>(
    action: PowerAction,
    trigger: T,
    reboot: R,
    cancel: C,
) -> Result<(), String>
where
    T: FnOnce(&'static str) -> TF,
    TF: std::future::Future<Output = Result<(), String>>,
    R: FnOnce() -> RF,
    RF: std::future::Future<Output = Result<(), String>>,
    C: FnOnce() -> CF,
    CF: std::future::Future<Output = Result<(), String>>,
{
    let a = offline_action(action).ok_or("no update for this action")?;
    trigger(a).await?;
    if let Err(e) = reboot().await {
        if let Err(c) = cancel().await {
            return Err(format!("{e}; and the update couldn't be untriggered: {c}"));
        }
        return Err(e);
    }
    Ok(())
}

/// The words when going ahead failed (logind or PackageKit said no).
pub fn failed_words(action: PowerAction) -> &'static str {
    match action {
        PowerAction::ShutDown => "Plutos couldn't shut down. Try again.",
        PowerAction::Restart => "Plutos couldn't restart. Try again.",
        _ => "Plutos couldn't log you out. Try again.",
    }
}

/// Whether `/proc/self/exe` (as read) says the running binary was
/// replaced on disk: the kernel appends " (deleted)".
pub fn exe_was_replaced(link: &Path) -> bool {
    link.to_string_lossy().ends_with(" (deleted)")
}

/// The "Pikko was updated" notification.
pub fn updated_notification() -> Incoming {
    Incoming {
        app_name: UPDATED_FROM.to_owned(),
        summary: UPDATED_SUMMARY.to_owned(),
        body: UPDATED_BODY.to_owned(),
        actions: Vec::new(),
        expire_timeout: -1,
        replaces_id: 0,
        desktop_entry: None,
        critical: false,
    }
}

/// Whether the restart toast should show: a restart is needed, it isn't
/// snoozed (Remind me), and nothing holds it back (the lock screen,
/// presenting: it waits until they end).
#[derive(Debug, Clone, Default)]
pub struct RestartToast {
    required: bool,
    snoozed_until: Option<Instant>,
}

impl RestartToast {
    /// `/run/reboot-required` appeared (true) or went (false).
    pub fn set_required(&mut self, on: bool) {
        self.required = on;
        if !on {
            self.snoozed_until = None;
        }
    }

    /// Remind me: hidden for [`REMIND_AFTER`].
    pub fn remind_me(&mut self, now: Instant) {
        self.snooze(now, REMIND_AFTER);
    }

    /// Hidden for `how_long` from `now` (Remind me's time; the rig's test
    /// hook shortens it).
    pub fn snooze(&mut self, now: Instant, how_long: Duration) {
        self.snoozed_until = Some(now + how_long);
    }

    /// Whether it shows at `now` (`held`: locked or presenting).
    pub fn want(&self, now: Instant, held: bool) -> bool {
        self.required && !held && self.snoozed_until.is_none_or(|t| now >= t)
    }

    /// When to look again (the end of a snooze still to come).
    pub fn next_check(&self, now: Instant) -> Option<Instant> {
        self.snoozed_until.filter(|t| self.required && *t > now)
    }
}
