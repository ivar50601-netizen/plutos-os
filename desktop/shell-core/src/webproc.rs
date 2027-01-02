//! The shell's one web process (every surface's page lives in it) dying:
//! a crash, or the kernel's out-of-memory killer.
//!
//! The first death is recovered in place: every page is loaded again, and
//! each one, once ready, is given its state again by the host (the menu
//! bars, the dock with any approval still waiting, the open panels). The
//! shell keeps running, so apps, the keyboard and the screens are not
//! disturbed.
//!
//! A second death within [`WEB_DEATH_WINDOW`] means loading again is not
//! helping (the pages kill it as they load, or memory is still short): the
//! shell exits with an error, so systemd restarts it (`Restart=on-failure`)
//! and, after three failures in 5 minutes, starts the safe desktop. Ten
//! seconds is long enough for every page to load again on slow hardware
//! (about a second in the rig), so a crash loop on load always shows up
//! inside it, and short enough that two unrelated deaths (each recovered)
//! are rarely counted together.

use std::time::{Duration, Instant};

/// Two deaths within this exit the shell.
pub const WEB_DEATH_WINDOW: Duration = Duration::from_secs(10);
/// How many deaths within [`WEB_DEATH_WINDOW`] exit the shell.
pub const WEB_DEATHS_TO_EXIT: usize = 2;

/// What to do for a view whose web process died.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Death {
    /// Load its page again.
    Reload,
    /// Exit the shell with an error.
    Exit,
}

/// The web process's deaths. Every view is told of each death, so one is
/// counted once: views carry the [`generation`](Self::generation) they
/// were loaded in, and only the first view still on the process that died
/// counts it.
#[derive(Debug, Default)]
pub struct WebDeaths {
    generation: u64,
    at: Vec<Instant>,
}

impl WebDeaths {
    /// The generation of the web process views load into now.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A view loaded in generation `loaded` was told at `now` that its
    /// web process died. Afterwards it is in [`generation`](Self::generation).
    pub fn died(&mut self, loaded: u64, now: Instant) -> Death {
        if loaded != self.generation {
            // Another view already counted this death.
            return Death::Reload;
        }
        self.generation += 1;
        self.at
            .retain(|t| now.saturating_duration_since(*t) < WEB_DEATH_WINDOW);
        self.at.push(now);
        if self.at.len() >= WEB_DEATHS_TO_EXIT {
            Death::Exit
        } else {
            Death::Reload
        }
    }
}
