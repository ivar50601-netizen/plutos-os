//! The safe desktop (design 9.5.6), the parts that need no GTK.
//!
//! systemd restarts `pikko-shell.service` on failure; after three starts
//! in 5 minutes it stops trying and starts `pikko-safe.service`
//! (`OnFailure=`). That runs `pikko-safe`, a native GTK card (no WebKit,
//! nothing from the shell) with [`COPY`] and three buttons ([`Choice`]):
//!
//! - **Try again**: [`TRY_AGAIN_CALLS`], systemd's `ResetFailedUnit` and
//!   `StartUnit` for the shell's unit, then the card exits;
//! - **Open Terminal**: the first installed terminal of
//!   [`crate::shellctl::TERMINALS`], on the apps' socket, as
//!   `pikko-shellctl open-terminal` does;
//! - **Log out**: logind's `TerminateSession($XDG_SESSION_ID)`.
//!
//! A fourth button, **Go back to the Ubuntu desktop** ([`Choice::GoBack`]),
//! shows only on a converted machine where going back is still possible
//! (`pikko-convert --status --json` says `can_undo`: [`can_undo_from`]). It
//! runs `pkexec` on the conversion helper's `undo` ([`GO_BACK_ARGV`], a fixed
//! argv, never a shell string); Ubuntu's own polkit prompt asks for the
//! password, never the card.
//! Apart from that fixed status read, the card runs no command and reads
//! nothing but the apps' socket name; it needs no agentd and no network.
//!
//! labwc's root menu still offers Terminal and Log out (ruling P31): its
//! Log out goes through the shell's question while the shell runs, and
//! straight to logind when it is down ([`log_out_route`]).

use std::time::{Duration, Instant};

/// The card's words, exactly.
pub const COPY: &str = "Plutos's desktop keeps stopping. Your apps and files are safe.";

/// The shell's unit, the only one the card starts.
pub const SHELL_UNIT: &str = "pikko-shell.service";
/// `StartUnit`'s mode.
pub const START_MODE: &str = "replace";

/// The card's layer-shell namespace (and its program name, which AT-SPI
/// shows as the application's name).
pub const NAMESPACE: &str = "pikko-safe";

/// A press this soon after the card showed does nothing: the card appears
/// by itself, maybe while someone is typing in an app.
pub const ARMED_AFTER: Duration = Duration::from_millis(600);

/// What the card says when a button didn't work (the card stays).
pub const NOT_RESTARTED: &str = "Plutos couldn't restart the desktop. Try again in a moment.";
pub const NO_TERMINAL: &str = "Plutos couldn't open a terminal.";
pub const NOT_LOGGED_OUT: &str = "Plutos couldn't log you out. Try again.";
pub const NOT_GONE_BACK: &str = "Plutos couldn't start going back to the Ubuntu desktop.";

/// What tells the card whether going back is possible: fixed argv, its
/// stdout is JSON with a `can_undo` boolean (`pikko-convert --status --json`).
pub const STATUS_ARGV: [&str; 3] = ["pikko-convert", "--status", "--json"];
/// Go back: polkit's prompt, then the helper's fixed `undo` subcommand.
pub const GO_BACK_ARGV: [&str; 3] = ["pkexec", "/usr/libexec/pikko/pikko-convert-helper", "undo"];

/// Whether `pikko-convert --status --json` said going back is possible.
/// Anything else (no program, no journal, not JSON, no field) is no.
pub fn can_undo_from(status_json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(status_json)
        .ok()
        .and_then(|v| v.get("can_undo").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// Log out's second step: nothing asks apps to close here, so the card
/// says what may be lost. Cancel is focused; the confirm arms after
/// [`ARMED_AFTER`].
pub const LOG_OUT_QUESTION: &str = "Log out now? Unsaved work in open apps may be lost.";
pub const CANCEL: &str = "Cancel";

/// The card's own bus name (a unique GApplication): `pikko-shellctl
/// focus-ask-bar` (Super) activates it to give it the keyboard while the
/// shell is down.
pub const SAFE_BUS_NAME: &str = "org.pikkoos.Safe";
pub const SAFE_PATH: &str = "/org/pikkoos/Safe";

/// Where Super (`pikko-shellctl focus-ask-bar`) goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusRoute {
    /// The shell's ask bar.
    Shell,
    /// The safe card takes the keyboard (the shell is down).
    SafeCard,
    /// Neither runs: nothing to focus.
    Nothing,
}

/// The route, by which of the shell and the card own their bus names.
pub fn focus_route(shell_has_owner: bool, card_has_owner: bool) -> FocusRoute {
    match (shell_has_owner, card_has_owner) {
        (true, _) => FocusRoute::Shell,
        (false, true) => FocusRoute::SafeCard,
        (false, false) => FocusRoute::Nothing,
    }
}

/// What the card says when no terminal opened: [`NO_TERMINAL`], then the
/// reason (plain words from the launcher) as a sentence on its own line.
pub fn terminal_failure(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    let mut chars = why.chars();
    match chars.next() {
        None => NO_TERMINAL.to_owned(),
        Some(first) => format!("{NO_TERMINAL}\n{}{}.", first.to_uppercase(), chars.as_str()),
    }
}

/// One button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Choice {
    TryAgain,
    OpenTerminal,
    LogOut,
    /// Only where [`can_undo_from`] said so; always last.
    GoBack,
}

impl Choice {
    /// The buttons every card has, in the card's (and Tab's) order.
    pub const ALL: [Choice; 3] = [Choice::TryAgain, Choice::OpenTerminal, Choice::LogOut];

    /// The buttons, in order, for a machine where going back is (or is not)
    /// possible.
    pub fn shown(can_undo: bool) -> Vec<Choice> {
        let mut v = Choice::ALL.to_vec();
        if can_undo {
            v.push(Choice::GoBack);
        }
        v
    }

    /// The button's words (and its accessible name).
    pub const fn label(self) -> &'static str {
        match self {
            Choice::TryAgain => "Try again",
            Choice::OpenTerminal => "Open Terminal",
            Choice::LogOut => "Log out",
            Choice::GoBack => "Go back to the Ubuntu desktop",
        }
    }
}

/// The buttons' words, in order (the fourth shows only when going back is
/// possible).
pub const BUTTONS: [&str; 3] = [
    Choice::TryAgain.label(),
    Choice::OpenTerminal.label(),
    Choice::LogOut.label(),
];

/// One call to the systemd user manager (`org.freedesktop.systemd1.Manager`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemdCall {
    /// `ResetFailedUnit(unit)`: forgets the failure and the start count.
    ResetFailedUnit(&'static str),
    /// `StartUnit(unit, mode)`.
    StartUnit(&'static str, &'static str),
}

impl SystemdCall {
    /// The method's name.
    pub fn method(&self) -> &'static str {
        match self {
            SystemdCall::ResetFailedUnit(_) => "ResetFailedUnit",
            SystemdCall::StartUnit(..) => "StartUnit",
        }
    }
}

/// Try again, in order: the shell's failed state (and its start limit) is
/// reset, then the shell is started.
pub const TRY_AGAIN_CALLS: [SystemdCall; 2] = [
    SystemdCall::ResetFailedUnit(SHELL_UNIT),
    SystemdCall::StartUnit(SHELL_UNIT, START_MODE),
];

/// Whether a press at `now` counts, for a card shown at `shown`.
pub fn armed(shown: Instant, now: Instant) -> bool {
    now.saturating_duration_since(shown) >= ARMED_AFTER
}

/// `$XDG_SESSION_ID` when it is a plain logind id (letters and digits):
/// anything else ends no session.
pub fn valid_session_id(raw: Option<&str>) -> Option<&str> {
    raw.filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Where labwc's root-menu Log out (`pikko-shellctl log-out`) goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogOutRoute {
    /// `org.pikkoos.Shell1.LogOut`: the shell asks "Log out now?" first.
    Shell,
    /// logind's `TerminateSession($XDG_SESSION_ID)`: the shell is down, so
    /// there is nothing to ask with (the emergency path, ruling P31).
    Logind,
}

/// The route, by whether the shell's bus name has an owner.
pub fn log_out_route(shell_has_owner: bool) -> LogOutRoute {
    if shell_has_owner {
        LogOutRoute::Shell
    } else {
        LogOutRoute::Logind
    }
}
