//! The pointer on the home held over the windows (ADR-0066): whether it left
//! the home for another screen on purpose, which puts the home back
//! (plutos-os issue 757), or only nudged over the edge.
//!
//! The shell sees the pointer only while it is over the home, so the
//! decision is made from where it was just before it left. It counts when
//! all of these hold:
//! - it left by an edge of the home's screen that another screen touches;
//! - its last place on the home was near that edge (within [`EDGE_ZONE`],
//!   or twice its last step, for a fast hand), so a surface that appears
//!   under a still pointer doesn't count;
//! - in the last [`WINDOW_MS`] it moved at least [`MIN_TRAVEL`] towards that
//!   edge. A nudge while typing moves a mouse a few points; a hand going to
//!   another screen covers far more than that.

use std::collections::VecDeque;

/// How near the edge the pointer was last seen (points).
pub const EDGE_ZONE: f64 = 96.0;
/// How far towards the edge it must have moved (points)...
pub const MIN_TRAVEL: f64 = 16.0;
/// ...within this long before it left (ms).
pub const WINDOW_MS: u64 = 500;
/// At most this many places are kept.
const KEPT: usize = 64;

/// Which edges of a screen another screen touches. `top` is also false
/// when the home doesn't reach the top of its screen (under the menu bar):
/// the pointer leaving there is on the menu bar, not on another screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sides {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// A screen's place in the layout: x, y, width, height.
pub type Rect = (i32, i32, i32, i32);

/// The edges of `screen` that one of `others` touches, in the layout.
pub fn sides_touched(screen: Rect, others: &[Rect]) -> Sides {
    let (x, y, w, h) = screen;
    let mut s = Sides::default();
    for &(ox, oy, ow, oh) in others {
        let rows = oy < y + h && oy + oh > y;
        let columns = ox < x + w && ox + ow > x;
        s.left |= rows && ox + ow == x;
        s.right |= rows && ox == x + w;
        s.top |= columns && oy + oh == y;
        s.bottom |= columns && oy == y + h;
    }
    s
}

/// The places the pointer was on the home lately: (ms, x, y), in the home's
/// own points.
#[derive(Debug, Clone, Default)]
pub struct PointerTrail {
    points: VecDeque<(u64, f64, f64)>,
}

impl PointerTrail {
    /// Forgets the trail (the home was raised, or the pointer came back).
    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// The pointer is at (x, y) at `at_ms`.
    pub fn moved(&mut self, at_ms: u64, x: f64, y: f64) {
        self.points.push_back((at_ms, x, y));
        while self.points.len() > KEPT
            || self.points.front().is_some_and(|p| p.0 + WINDOW_MS < at_ms)
        {
            self.points.pop_front();
        }
    }

    /// The pointer left a home of `size` (width, height): it went to
    /// another screen on purpose (see the module notes).
    pub fn left_for_another_screen(&self, size: (f64, f64), sides: Sides) -> bool {
        let Some(&(_, x, y)) = self.points.back() else {
            return false;
        };
        let (w, h) = size;
        // The nearest edge, with its distance and the travel towards it.
        let edges = [
            (sides.left, x, -1.0, 0.0),
            (sides.right, w - x, 1.0, 0.0),
            (sides.top, y, 0.0, -1.0),
            (sides.bottom, h - y, 0.0, 1.0),
        ];
        let Some(&(touched, distance, dx, dy)) = edges.iter().min_by(|a, b| a.1.total_cmp(&b.1))
        else {
            return false;
        };
        if !touched {
            return false;
        }
        let n = self.points.len();
        let step = if n >= 2 {
            let (_, px, py) = self.points[n - 2];
            ((x - px).powi(2) + (y - py).powi(2)).sqrt()
        } else {
            0.0
        };
        if distance > EDGE_ZONE.max(2.0 * step) {
            return false;
        }
        let (_, fx, fy) = self.points[0];
        (x - fx) * dx + (y - fy) * dy >= MIN_TRAVEL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (1440.0, 868.0);
    const RIGHT: Sides = Sides {
        left: false,
        right: true,
        top: false,
        bottom: false,
    };

    /// A hand going from (x0, y) to (x1, y) in `steps` steps 10 ms apart.
    fn glide(t: &mut PointerTrail, x0: f64, x1: f64, y: f64, steps: u32) {
        for i in 0..=steps {
            let f = f64::from(i) / f64::from(steps);
            t.moved(1000 + u64::from(i) * 10, x0 + (x1 - x0) * f, y);
        }
    }

    #[test]
    fn a_hand_going_to_the_screen_on_the_right_counts() {
        let mut t = PointerTrail::default();
        // 20 steps of 36 points: the last place seen is 36 from the edge.
        glide(&mut t, 720.0, 1404.0, 400.0, 19);
        assert!(t.left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn a_fast_hand_whose_last_step_is_long_counts() {
        let mut t = PointerTrail::default();
        t.moved(1000, 700.0, 400.0);
        t.moved(1010, 1300.0, 400.0);
        assert!(t.left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn no_screen_on_that_side_doesnt_count() {
        let mut t = PointerTrail::default();
        glide(&mut t, 720.0, 1404.0, 400.0, 19);
        let left_only = Sides {
            left: true,
            ..Sides::default()
        };
        assert!(!t.left_for_another_screen(SIZE, left_only));
    }

    #[test]
    fn a_nudge_over_the_edge_doesnt_count() {
        let mut t = PointerTrail::default();
        t.moved(1000, 1436.0, 400.0);
        t.moved(1200, 1439.0, 400.0);
        assert!(!t.left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn a_slow_drift_doesnt_count() {
        let mut t = PointerTrail::default();
        // 10 points in half a second, then over the edge.
        for i in 0..=10 {
            t.moved(1000 + i * 50, 1429.0 + f64::from(i as u32), 400.0);
        }
        assert!(!t.left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn moving_long_ago_doesnt_count() {
        let mut t = PointerTrail::default();
        glide(&mut t, 720.0, 1404.0, 400.0, 19);
        // Still for a second, then a nudge.
        t.moved(3000, 1406.0, 400.0);
        t.moved(3100, 1410.0, 400.0);
        assert!(!t.left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn leaving_in_the_middle_doesnt_count() {
        // A surface came up under the pointer while it moved.
        let mut t = PointerTrail::default();
        glide(&mut t, 400.0, 720.0, 400.0, 19);
        assert!(!t.left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn the_menu_bar_above_isnt_another_screen() {
        let mut t = PointerTrail::default();
        for i in 0..=10 {
            t.moved(1000 + i * 10, 700.0, 300.0 - f64::from(i as u32) * 29.0);
        }
        // The nearest edge is the top, which no other screen touches here.
        let all_but_top = Sides {
            left: true,
            right: true,
            top: false,
            bottom: true,
        };
        assert!(!t.left_for_another_screen(SIZE, all_but_top));
        let top_too = Sides {
            top: true,
            ..all_but_top
        };
        assert!(t.left_for_another_screen(SIZE, top_too));
    }

    #[test]
    fn nothing_seen_doesnt_count() {
        assert!(!PointerTrail::default().left_for_another_screen(SIZE, RIGHT));
    }

    #[test]
    fn the_sides_another_screen_touches() {
        let home = (1440, 0, 1440, 900);
        assert_eq!(
            sides_touched(home, &[(0, 0, 1440, 900)]),
            Sides {
                left: true,
                ..Sides::default()
            }
        );
        assert_eq!(
            sides_touched(home, &[(2880, 100, 1920, 1080), (1440, 900, 800, 600)]),
            Sides {
                right: true,
                bottom: true,
                ..Sides::default()
            }
        );
        // A screen off to one side that doesn't touch, or only at a corner.
        assert_eq!(
            sides_touched(home, &[(3000, 0, 100, 100), (2880, 900, 100, 100)]),
            Sides::default()
        );
    }
}
