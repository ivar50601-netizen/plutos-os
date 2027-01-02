// Closing Camera with scanned pages not yet saved (issue 484): the window asks
// the page first, and gives up on a page that never answers, the way Office
// does (CLOSE_ASK_PATIENCE in desktop/app-host/src/window.rs).
use std::time::{Duration, Instant};

use pikko_camera_core::{CLOSE_ASK_PATIENCE, CloseAsk, close_ask};

#[test]
fn no_pages_closes_without_asking() {
    let now = Instant::now();
    assert_eq!(close_ask(0, true, None, now), CloseAsk::Close);
}

#[test]
fn a_page_that_cannot_answer_is_not_asked() {
    let now = Instant::now();
    assert_eq!(close_ask(3, false, None, now), CloseAsk::Close);
}

#[test]
fn unsaved_pages_ask_first() {
    let now = Instant::now();
    assert_eq!(close_ask(3, true, None, now), CloseAsk::Ask);
}

#[test]
fn a_second_close_soon_after_asks_again() {
    let asked = Instant::now();
    let now = asked + Duration::from_secs(1);
    assert_eq!(close_ask(3, true, Some(asked), now), CloseAsk::Ask);
}

#[test]
fn a_second_close_after_an_unanswered_question_goes_through() {
    let asked = Instant::now();
    let now = asked + CLOSE_ASK_PATIENCE + Duration::from_millis(1);
    assert_eq!(close_ask(3, true, Some(asked), now), CloseAsk::Close);
}

#[test]
fn the_patience_is_office_s_four_seconds() {
    assert_eq!(CLOSE_ASK_PATIENCE, Duration::from_secs(4));
}
