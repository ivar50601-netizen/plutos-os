//! The Video player's speed, as the shell's media controls ask for it.

use pikko_app_bridge::{MAX_VIDEO_SPEED, MIN_VIDEO_SPEED, speed_of_rate};

#[test]
fn a_rate_becomes_a_speed_within_the_players_range() {
    assert_eq!(speed_of_rate(1.0), Some(100));
    assert_eq!(speed_of_rate(1.25), Some(125));
    assert_eq!(speed_of_rate(0.1), Some(MIN_VIDEO_SPEED));
    assert_eq!(speed_of_rate(8.0), Some(MAX_VIDEO_SPEED));
}

#[test]
fn a_rate_that_is_no_speed_is_ignored() {
    // A speed of 0 would stop the clock the player divides by.
    for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.0, -1.0] {
        assert_eq!(speed_of_rate(rate), None, "{rate}");
    }
}
