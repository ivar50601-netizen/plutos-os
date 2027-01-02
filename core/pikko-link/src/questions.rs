//! The questions the link has seen, with their expiry and one answer only.
//!
//! A phone may answer a question only if it is open here, was shown to that
//! phone, and is younger than the time limit. The first answer closes it for
//! everyone. Time is passed in, so the rules can be tested without waiting.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use uuid::Uuid;

/// How long a question waits (the same as agentd's).
pub const TTL: Duration = Duration::from_secs(10 * 60);

pub const ALREADY_ANSWERED: &str = "That question was already answered.";
pub const TOO_LATE: &str = "That question ran out of time. Ask again if you still want it.";
pub const NOT_SHOWN: &str = "That question isn't one I showed this phone.";
/// What a phone's yes to a question only this computer may answer gets
/// (Task 44f: a send, delete or spend on a web page).
pub use pikko_agent::ipc::APPROVE_ON_COMPUTER;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    Answered,
    Expired,
}

pub struct Questions {
    ttl: Duration,
    open: HashMap<Uuid, Instant>,
    /// Ids seen closed, kept so a late answer gets the right sentence.
    closed: HashMap<Uuid, (Closed, Instant)>,
    /// When a question taken for an answer was first seen, so it can be put
    /// back if the answer never reached agentd.
    taken: HashMap<Uuid, Instant>,
    /// Questions whose yes is this computer's alone (their details end
    /// with `APPROVE_ON_COMPUTER`).
    computer_only: HashSet<Uuid>,
}

impl Questions {
    pub fn new(ttl: Duration) -> Self {
        Questions {
            ttl,
            open: HashMap::new(),
            closed: HashMap::new(),
            taken: HashMap::new(),
            computer_only: HashSet::new(),
        }
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// A question appeared. Seeing it twice keeps the first time.
    pub fn opened(&mut self, id: Uuid, now: Instant) {
        self.sweep(now);
        if !self.closed.contains_key(&id) {
            self.open.entry(id).or_insert(now);
        }
    }

    /// The question's lines as agentd gave them: one holding
    /// `APPROVE_ON_COMPUTER` makes its yes this computer's alone.
    pub fn details(&mut self, id: Uuid, details: &[String]) {
        if details.iter().any(|d| d == APPROVE_ON_COMPUTER) {
            self.computer_only.insert(id);
        }
    }

    /// Whether a phone may say yes to it: not when only this computer may.
    /// A no is always the phone's to give.
    pub fn phone_may_approve(&self, id: Uuid) -> Result<(), &'static str> {
        if self.computer_only.contains(&id) {
            Err(APPROVE_ON_COMPUTER)
        } else {
            Ok(())
        }
    }

    /// agentd (or the computer) closed it.
    pub fn closed(&mut self, id: Uuid, now: Instant) {
        // Settled for good: an answer taken for it is no longer one to put back.
        self.taken.remove(&id);
        if self.open.remove(&id).is_some() {
            self.closed.insert(id, (Closed::Answered, now));
        }
        self.sweep(now);
    }

    /// Seconds left, if it is still open.
    pub fn remaining(&self, id: Uuid, now: Instant) -> Option<Duration> {
        let seen = self.open.get(&id)?;
        self.ttl.checked_sub(now.saturating_duration_since(*seen))
    }

    /// A phone wants to answer. `shown` says whether this phone was shown the
    /// question. On success the question is closed at once (one answer only).
    pub fn take_for_answer(
        &mut self,
        id: Uuid,
        shown: bool,
        now: Instant,
    ) -> Result<(), &'static str> {
        self.sweep(now);
        if let Some((why, _)) = self.closed.get(&id) {
            return Err(match why {
                Closed::Answered => ALREADY_ANSWERED,
                Closed::Expired => TOO_LATE,
            });
        }
        if !shown || !self.open.contains_key(&id) {
            return Err(NOT_SHOWN);
        }
        if self.remaining(id, now).is_none() {
            self.open.remove(&id);
            self.closed.insert(id, (Closed::Expired, now));
            return Err(TOO_LATE);
        }
        if let Some(seen) = self.open.remove(&id) {
            self.taken.insert(id, seen);
        }
        self.closed.insert(id, (Closed::Answered, now));
        Ok(())
    }

    /// The answer taken by [`Questions::take_for_answer`] never reached
    /// agentd (no room to send it, or agentd wasn't answering): the question
    /// is waiting again, with the time it had left, so the phone can answer
    /// once more. Does nothing for a question that wasn't taken this way.
    pub fn reopen(&mut self, id: Uuid) {
        if let Some(seen) = self.taken.remove(&id) {
            self.closed.remove(&id);
            self.open.entry(id).or_insert(seen);
        }
    }

    /// Expires what ran out of time; returns those ids. Forgets old closed ones.
    pub fn sweep(&mut self, now: Instant) -> Vec<Uuid> {
        let ttl = self.ttl;
        let gone: Vec<Uuid> = self
            .open
            .iter()
            .filter(|(_, seen)| now.saturating_duration_since(**seen) >= ttl)
            .map(|(id, _)| *id)
            .collect();
        for id in &gone {
            self.open.remove(id);
            self.closed.insert(*id, (Closed::Expired, now));
        }
        // A closed id is remembered for twice the time limit, then forgotten
        // (agentd no longer knows it either).
        self.closed
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < ttl * 2);
        self.taken.retain(|id, _| self.closed.contains_key(id));
        self.computer_only
            .retain(|id| self.open.contains_key(id) || self.closed.contains_key(id));
        gone
    }

    pub fn is_open(&self, id: Uuid) -> bool {
        self.open.contains_key(&id)
    }

    pub fn open_ids(&self) -> Vec<Uuid> {
        self.open.keys().copied().collect()
    }
}
