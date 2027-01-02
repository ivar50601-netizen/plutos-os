//! Closing the Camera window with scanned pages not yet saved.

use std::time::{Duration, Instant};

/// How long the page has to answer the close question; a close after that,
/// with the question still unanswered, goes through (as Office's does).
pub const CLOSE_ASK_PATIENCE: Duration = Duration::from_secs(4);

/// What the window does when its close button is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAsk {
    /// Close now.
    Close,
    /// Stay open and ask the page what to do with the pages.
    Ask,
}

/// `pages` not yet saved, whether the page can answer (it is there, loaded
/// and responsive), and when it was last asked without answering.
pub fn close_ask(
    pages: usize,
    page_can_answer: bool,
    asked: Option<Instant>,
    now: Instant,
) -> CloseAsk {
    if pages == 0 || !page_can_answer {
        return CloseAsk::Close;
    }
    if asked.is_some_and(|t| now.saturating_duration_since(t) > CLOSE_ASK_PATIENCE) {
        return CloseAsk::Close;
    }
    CloseAsk::Ask
}
