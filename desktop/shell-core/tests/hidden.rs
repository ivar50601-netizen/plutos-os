//! Hidden apps (ruling 5): the shell tells a built-in app to release its web
//! process once all its windows have been minimised for two minutes, and to
//! bring it back at once on restore.

use std::time::{Duration, Instant};

use pikko_shell_core::hidden::{HIDE_AFTER, HiddenTracker, all_minimised};
use pikko_shell_core::toplevel::Toplevel;

const NOTES: &str = "org.pikkoos.Notes";

fn win(id: u32, app_id: &str, minimised: bool) -> Toplevel {
    Toplevel {
        id,
        app_id: app_id.to_owned(),
        minimised,
        ..Toplevel::default()
    }
}

#[test]
fn hide_after_is_two_minutes() {
    assert_eq!(HIDE_AFTER, Duration::from_secs(120));
}

#[test]
fn not_hidden_until_two_minutes() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    assert_eq!(t.on_toplevel(NOTES, true, t0), None);
    assert!(t.due(t0).is_empty());
    assert!(t.due(t0 + HIDE_AFTER - Duration::from_millis(1)).is_empty());
    assert_eq!(t.due(t0 + HIDE_AFTER), vec![(NOTES.to_owned(), true)]);
    // Told once: the same minimise is not sent again.
    assert!(t.due(t0 + HIDE_AFTER + Duration::from_secs(30)).is_empty());
}

#[test]
fn a_second_minimised_event_does_not_restart_the_clock() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    t.on_toplevel(NOTES, true, t0);
    t.on_toplevel(NOTES, true, t0 + Duration::from_secs(100));
    assert_eq!(
        t.due(t0 + HIDE_AFTER),
        vec![(NOTES.to_owned(), true)],
        "the clock runs from the first minimise"
    );
}

#[test]
fn restore_is_immediate() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    t.on_toplevel(NOTES, true, t0);
    // Before the deadline: nothing was sent, and the restore says so at once.
    assert_eq!(
        t.on_toplevel(NOTES, false, t0 + Duration::from_secs(10)),
        Some((NOTES.to_owned(), false))
    );
    assert!(t.due(t0 + HIDE_AFTER * 2).is_empty(), "restored: never due");
    // After the app was told to hide.
    t.on_toplevel(NOTES, true, t0 + Duration::from_secs(200));
    assert_eq!(t.due(t0 + Duration::from_secs(400)).len(), 1);
    assert_eq!(
        t.on_toplevel(NOTES, false, t0 + Duration::from_secs(401)),
        Some((NOTES.to_owned(), false))
    );
    // Not minimised and still not: nothing to say.
    assert_eq!(
        t.on_toplevel(NOTES, false, t0 + Duration::from_secs(402)),
        None
    );
}

#[test]
fn one_of_two_windows_minimised_is_not_hidden() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    let one_up = [win(1, NOTES, true), win(2, NOTES, false)];
    assert_eq!(all_minimised(&one_up, NOTES), Some(false));
    t.on_toplevel(NOTES, all_minimised(&one_up, NOTES).unwrap(), t0);
    assert!(t.due(t0 + HIDE_AFTER * 5).is_empty());
    // Both minimised: hidden counts from that moment.
    let both = [win(1, NOTES, true), win(2, NOTES, true)];
    assert_eq!(all_minimised(&both, NOTES), Some(true));
    t.on_toplevel(NOTES, true, t0 + Duration::from_secs(10));
    assert!(t.due(t0 + HIDE_AFTER).is_empty());
    assert_eq!(t.due(t0 + Duration::from_secs(10) + HIDE_AFTER).len(), 1);
    // Windows of other apps do not count, and no windows is no answer.
    assert_eq!(
        all_minimised(&[win(3, "org.pikkoos.Files", true)], NOTES),
        None
    );
}

#[test]
fn unknown_app_ids_ignored() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    for id in [
        "firefox",
        "",
        "org.pikkoos.Terminal",
        "org.pikkoos.notes",
        "org.pikkoos.Notes.evil",
    ] {
        assert_eq!(t.on_toplevel(id, true, t0), None);
        assert_eq!(t.on_toplevel(id, false, t0), None);
    }
    assert!(t.due(t0 + HIDE_AFTER * 10).is_empty());
}

#[test]
fn the_built_in_apps_are_tracked() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    for id in [
        "Calculator",
        "Clock",
        "Notes",
        "Files",
        "Viewer",
        "Settings",
        "Video",
    ] {
        t.on_toplevel(&format!("org.pikkoos.{id}"), true, t0);
    }
    let mut due = t.due(t0 + HIDE_AFTER);
    due.sort();
    assert_eq!(due.len(), 7);
    assert!(due.iter().all(|(_, hide)| *hide));
}

#[test]
fn a_shorter_wait_is_for_the_test_rig() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::with_hide_after(Duration::from_secs(3));
    t.on_toplevel(NOTES, true, t0);
    assert!(t.due(t0 + Duration::from_secs(2)).is_empty());
    assert_eq!(t.due(t0 + Duration::from_secs(3)).len(), 1);
}

#[test]
fn next_due_says_how_long_to_wait() {
    let t0 = Instant::now();
    let mut t = HiddenTracker::new();
    assert_eq!(t.next_due(t0), None, "nothing minimised: no timer");
    t.on_toplevel(NOTES, true, t0);
    assert_eq!(
        t.next_due(t0 + Duration::from_secs(20)),
        Some(HIDE_AFTER - Duration::from_secs(20))
    );
    assert_eq!(
        t.next_due(t0 + HIDE_AFTER * 2),
        Some(Duration::ZERO),
        "overdue: now"
    );
    t.due(t0 + HIDE_AFTER);
    assert_eq!(t.next_due(t0 + HIDE_AFTER), None, "told: no timer");
    t.on_toplevel(NOTES, false, t0 + HIDE_AFTER);
    assert_eq!(t.next_due(t0 + HIDE_AFTER), None);
}
