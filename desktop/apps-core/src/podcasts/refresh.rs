//! When to check a show for new episodes, and what an answer from its server means.
//!
//! A show is checked a few times a day at most, never more often than it asks for, less when it
//! has said it's finished, and less and less while it keeps failing. Each check sends what the
//! server said last time (`ETag`, `Last-Modified`), so an unchanged feed isn't downloaded again.

use super::parse_date;
use serde::{Deserialize, Serialize};

/// How often a show is checked normally: a few times a day.
pub const EVERY: i64 = 4 * 3600;
/// The longest time between checks, whatever the show or the server says.
pub const AT_MOST: i64 = 7 * 86_400;
/// After the first failure; it doubles with each failure in a row, up to [`AT_MOST`].
pub const AFTER_FAILURE: i64 = 30 * 60;
/// A last check further ahead than this was made while the clock was wrong.
const AHEAD: i64 = 3600;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The last time it was checked, whatever the answer.
    pub checked: Option<i64>,
    /// The last time the server gave a feed, or said it hadn't changed.
    pub succeeded: Option<i64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// Failures in a row.
    pub failures: u32,
    /// Not before this: the server's `Retry-After`.
    pub wait_until: Option<i64>,
    /// The least time between checks the feed asks for, in seconds.
    pub feed_interval: Option<i64>,
    /// The feed says no more episodes will come.
    pub finished: bool,
    /// The server said the feed is gone for good (410). It isn't checked again.
    pub gone: bool,
}

impl State {
    /// When to check next; `None` for never. A show never checked is due at once.
    pub fn next(&self) -> Option<i64> {
        if self.gone {
            return None;
        }
        let Some(checked) = self.checked else {
            return Some(i64::MIN);
        };
        let wait = if self.failures > 0 {
            AFTER_FAILURE
                .saturating_mul(1 << (self.failures - 1).min(20))
                .min(AT_MOST)
        } else if self.finished {
            AT_MOST
        } else {
            EVERY.max(self.feed_interval.unwrap_or(0)).min(AT_MOST)
        };
        Some((checked + wait).max(self.wait_until.unwrap_or(i64::MIN)))
    }

    pub fn due(&self, now: i64) -> bool {
        let ahead = self.checked.is_some_and(|t| t.saturating_sub(AHEAD) > now);
        self.next().is_some_and(|t| t <= now || ahead)
    }

    /// The headers to send with the next check.
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        let mut h = Vec::new();
        if let Some(e) = &self.etag {
            h.push(("If-None-Match", e.clone()));
        }
        if let Some(m) = &self.last_modified {
            h.push(("If-Modified-Since", m.clone()));
        }
        h
    }

    /// The server gave a feed, or said it hadn't changed. Only then is what it said kept, so a
    /// page that isn't a feed (a parked domain, a login page) fails like any other error and
    /// its `ETag` is never sent back.
    pub fn fed(&mut self, r: &Response, now: i64) {
        self.succeeded = Some(now);
        self.failures = 0;
        self.gone = false;
        if let Some(e) = r.etag.and_then(header) {
            self.etag = Some(e);
        }
        if let Some(m) = r.last_modified.and_then(header) {
            self.last_modified = Some(m);
        }
    }

    /// The check failed in a way the server didn't say: no answer, or an answer that isn't a feed.
    pub fn failed(&mut self, now: i64) {
        self.checked = Some(now);
        self.failures = self.failures.saturating_add(1);
    }
}

/// What the host got back. The host follows redirects itself, and says where to when they were
/// all permanent (301, 308).
#[derive(Clone, Debug, Default)]
pub struct Response<'a> {
    /// The HTTP status; 0 when there was no answer at all.
    pub status: u16,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
    pub retry_after: Option<&'a str>,
    pub moved_to: Option<&'a str>,
    pub body: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Answer<'a> {
    /// A feed to read.
    Feed(&'a [u8]),
    /// Unchanged since last time.
    Same,
    /// Gone for good.
    Gone,
    Failed,
}

/// Records an answer in `state` and says what it was. A 200 isn't a success yet: call
/// [`State::fed`] once its body reads as a feed, or [`State::failed`] if it doesn't.
pub fn answer<'a>(state: &mut State, r: &Response<'a>, now: i64) -> Answer<'a> {
    state.checked = Some(now);
    state.wait_until = r
        .retry_after
        .and_then(|v| retry_after(v, now))
        .map(|t| t.min(now + AT_MOST));
    match r.status {
        200 => Answer::Feed(r.body),
        304 => {
            state.fed(r, now);
            Answer::Same
        }
        410 => {
            state.gone = true;
            Answer::Gone
        }
        _ => {
            state.failures = state.failures.saturating_add(1);
            Answer::Failed
        }
    }
}

/// A header value safe to send back: printable ASCII, not too long.
fn header(v: &str) -> Option<String> {
    let v = v.trim();
    (!v.is_empty() && v.len() <= 256 && v.bytes().all(|b| (0x20..0x7f).contains(&b)))
        .then(|| v.to_string())
}

/// `Retry-After`: seconds, or a date.
fn retry_after(v: &str, now: i64) -> Option<i64> {
    let v = v.trim();
    if let Ok(secs) = v.parse::<u32>() {
        return Some(now + i64::from(secs));
    }
    parse_date(v)
}
