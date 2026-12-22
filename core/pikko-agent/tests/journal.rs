//! The change journal: order, crash recovery, undo of every kind, limits and expiry.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use pikko_agent::ipc::{ConflictChoice, LineState, ReviewStatus};
use pikko_agent::journal::{
    Content, EntryState, Failpoint, Journal, JournalError, KEEP_DAYS, Limits, NUDGE_DAYS, RunCtx,
    UNREVIEWED_DAYS,
};
use uuid::Uuid;

const DAY: i64 = 86_400;
const T0: i64 = 1_800_000_000;

struct Env {
    dir: tempfile::TempDir,
    clock: Arc<AtomicI64>,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("home/Downloads")).unwrap();
        Env {
            dir,
            clock: Arc::new(AtomicI64::new(T0)),
        }
    }
    fn home(&self) -> PathBuf {
        self.dir.path().join("home").canonicalize().unwrap()
    }
    fn jdir(&self) -> PathBuf {
        self.dir.path().join("journal")
    }
    fn open(&self) -> Journal {
        self.open_with(Limits {
            free_tenth: false,
            ..Limits::default()
        })
    }
    fn open_with(&self, limits: Limits) -> Journal {
        let c = self.clock.clone();
        Journal::open(self.jdir())
            .unwrap()
            .with_home(self.home())
            .with_limits(limits)
            .with_clock(Arc::new(move || c.load(SeqCst)))
    }
    fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.home().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }
    fn advance(&self, days: i64) {
        self.clock.fetch_add(days * DAY, SeqCst);
    }
}

fn ctx(run: Uuid) -> RunCtx {
    RunCtx {
        run,
        job: Some(Uuid::new_v4()),
        label: "Tidy my Downloads".into(),
    }
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

#[test]
fn a_new_file_is_journaled_and_never_overwrites() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let a = j
        .create(
            &c,
            &e.home().join("Downloads"),
            "notes.txt",
            Content::Text(b"one"),
        )
        .unwrap();
    let b = j
        .create(
            &c,
            &e.home().join("Downloads"),
            "notes.txt",
            Content::Text(b"two"),
        )
        .unwrap();
    assert_eq!(read(&a.path), "one");
    assert_eq!(read(&b.path), "two");
    assert_eq!(b.path.file_name().unwrap(), "notes (2).txt");
    let entries = j.entries(run);
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e.state == EntryState::Done));
    // The run file holds the planned entry before the done record.
    let text = fs::read_to_string(e.jdir().join("runs").join(format!("{run}.jsonl"))).unwrap();
    let kinds: Vec<&str> = text
        .lines()
        .map(|l| {
            if l.contains("\"e\":\"entry\"") {
                "entry"
            } else if l.contains("\"e\":\"state\"") {
                "state"
            } else {
                "run"
            }
        })
        .collect();
    assert_eq!(kinds, ["run", "entry", "state", "entry", "state"]);
    assert!(text.contains("\"state\":\"planned\""));
}

#[test]
fn a_folder_move_and_undo_all_put_everything_back() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let d = e.home().join("Downloads");
    let f1 = e.file("Downloads/a.pdf", b"A");
    let f2 = e.file("Downloads/b.pdf", b"B");
    let folder = j.create(&c, &d, "PDFs", Content::Folder).unwrap();
    j.relocate(&c, &f1, &folder.path, None).unwrap();
    j.relocate(&c, &f2, &folder.path, None).unwrap();
    assert!(folder.path.join("a.pdf").exists() && !f1.exists());

    let res = j.undo_all(run).unwrap();
    assert_eq!(res.len(), 3);
    assert!(res.iter().all(|(_, r)| r.line == LineState::Undone));
    assert_eq!(read(&f1), "A");
    assert_eq!(read(&f2), "B");
    assert!(
        !folder.path.exists(),
        "the empty folder went to the undo area"
    );
    assert_eq!(j.meta(run).unwrap().review, ReviewStatus::AllUndone);
}

#[test]
fn undo_one_line_leaves_the_rest_and_the_card_open() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let d = e.home().join("Downloads");
    let f1 = e.file("Downloads/a.pdf", b"A");
    let f2 = e.file("Downloads/b.pdf", b"B");
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    let m1 = j.relocate(&c, &f1, &docs, None).unwrap();
    let m2 = j.relocate(&c, &f2, &docs, None).unwrap();
    let r = j.undo_line(run, m1.entry, false, None).unwrap();
    assert_eq!(r.line, LineState::Undone);
    assert!(d.join("a.pdf").exists() && docs.join("b.pdf").exists());
    assert_eq!(j.meta(run).unwrap().review, ReviewStatus::Open);
    let v = j.review(run).unwrap();
    assert_eq!(v.lines.len(), 2);
    assert_eq!(v.lines[0].state, LineState::Undone);
    assert_eq!(v.lines[1].state, LineState::Kept);
    // Idempotent: a second undo says so and changes nothing.
    assert_eq!(
        j.undo_line(run, m1.entry, false, None),
        Err(JournalError::AlreadyUndone)
    );
    let _ = m2;
}

#[test]
fn trash_keeps_the_file_and_undo_returns_it_even_when_the_place_is_taken() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f = e.file("Downloads/old.iso", b"ISO");
    let t = j.trash(&c, &f).unwrap();
    assert!(!f.exists());
    assert!(j.used_bytes() >= 3);
    // The person put something else at the old place meanwhile.
    fs::write(&f, b"new").unwrap();
    let r = j.undo_line(run, t.entry, false, None).unwrap();
    assert_eq!(r.line, LineState::Undone);
    assert_eq!(read(&f), "new", "their file is untouched");
    assert_eq!(read(&e.home().join("Downloads/old (2).iso")), "ISO");
}

#[test]
fn undo_of_a_moved_file_that_is_gone_says_so() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f = e.file("Downloads/a.txt", b"A");
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    let m = j.relocate(&c, &f, &docs, None).unwrap();
    fs::remove_file(&m.path).unwrap();
    let r = j.undo_line(run, m.entry, false, None).unwrap();
    assert_eq!(r.line, LineState::FailedToUndo);
    assert_eq!(r.reason, "It's not there any more.");
}

#[test]
fn edit_keeps_a_blob_and_undo_restores_the_original_bytes() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f = e.file("Downloads/data.csv", b"1,2,3");
    let m = j.edit(&c, &f, b"1,2,3,4").unwrap();
    assert_eq!(read(&f), "1,2,3,4");
    assert_eq!(fs::read_dir(e.jdir().join("blobs")).unwrap().count(), 1);
    let r = j.undo_line(run, m.entry, false, None).unwrap();
    assert_eq!(r.line, LineState::Undone);
    assert_eq!(read(&f), "1,2,3");
}

#[test]
fn the_same_bytes_are_stored_once_across_runs() {
    let e = Env::new();
    let j = e.open();
    let f1 = e.file("Downloads/a.txt", b"same bytes");
    let f2 = e.file("Downloads/b.txt", b"same bytes");
    j.edit(&ctx(Uuid::new_v4()), &f1, b"x").unwrap();
    j.edit(&ctx(Uuid::new_v4()), &f2, b"y").unwrap();
    assert_eq!(fs::read_dir(e.jdir().join("blobs")).unwrap().count(), 1);
}

#[test]
fn an_edit_the_person_changed_since_is_a_conflict_with_three_ways_out() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f = e.file("Downloads/essay.txt", b"original");
    let m = j.edit(&c, &f, b"by the assistant").unwrap();
    fs::write(&f, b"the person kept typing").unwrap();

    // Default: nothing happens but the line says what is wrong.
    let r = j.undo_line(run, m.entry, false, None).unwrap();
    assert_eq!(r.line, LineState::Conflict);
    assert_eq!(r.reason, "You changed this after I did.");
    assert_eq!(read(&f), "the person kept typing");

    // Keep mine: the file stays, the line closes.
    let r = j
        .undo_line(run, m.entry, false, Some(ConflictChoice::KeepMine))
        .unwrap();
    assert_eq!(r.line, LineState::Kept);
    assert_eq!(read(&f), "the person kept typing");

    // Put the original back: the person's text is kept in the undo area.
    let r = j
        .undo_line(run, m.entry, false, Some(ConflictChoice::PutOriginalBack))
        .unwrap();
    assert_eq!(r.line, LineState::Undone);
    assert_eq!(read(&f), "original");
    let kept = e.entries_retained(&j, run);
    assert_eq!(read(&kept), "the person kept typing");
}

impl Env {
    fn entries_retained(&self, j: &Journal, run: Uuid) -> PathBuf {
        j.entries(run)
            .into_iter()
            .find_map(|e| e.retained)
            .expect("the journal kept their version")
    }
}

#[test]
fn undo_of_one_line_first_puts_back_later_changes_to_the_same_place() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let d = e.home().join("Downloads");
    let f = e.file("Downloads/a.pdf", b"A");
    let folder = j.create(&c, &d, "Sorted", Content::Folder).unwrap();
    let moved = j.relocate(&c, &f, &folder.path, None).unwrap();
    let _ = moved;
    // Undoing the folder needs the move put back first.
    assert_eq!(j.undo_also(run, folder.entry).unwrap(), 1);
    let refused = j.undo_line(run, folder.entry, false, None);
    assert!(matches!(refused, Err(JournalError::Refused(m)) if m.contains("1 later change")));
    assert!(folder.path.join("a.pdf").exists(), "nothing was changed");
    let r = j.undo_line(run, folder.entry, true, None).unwrap();
    assert_eq!(r.line, LineState::Undone);
    assert!(f.exists() && !folder.path.exists());
}

#[test]
fn two_undos_racing_on_one_line_put_it_back_once() {
    let e = Env::new();
    let j = Arc::new(e.open());
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f = e.file("Downloads/a.txt", b"A");
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    let m = j.relocate(&c, &f, &docs, None).unwrap();
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let j = j.clone();
            std::thread::spawn(move || j.undo_line(run, m.entry, false, None))
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(JournalError::AlreadyUndone)))
            .count(),
        1
    );
    assert_eq!(read(&f), "A");
}

// ------------------------------------------------------------ crash safety

/// Crashes at `step` in the run of `act`, then "restarts" (opens the journal
/// again on the same folder) and returns it.
fn crash_then_restart(
    e: &Env,
    step: &str,
    act: impl FnOnce(&Journal, &RunCtx) -> Result<pikko_agent::journal::Made, JournalError>,
) -> (Journal, Uuid) {
    let j = e.open();
    let run = Uuid::new_v4();
    j.set_failpoint(Some(Failpoint {
        name: step.into(),
        nth: 1,
    }));
    let r = act(&j, &ctx(run));
    assert!(matches!(r, Err(JournalError::Injected(_))), "{r:?}");
    drop(j);
    (e.open(), run)
}

#[test]
fn a_crash_before_a_move_leaves_the_file_where_it_was() {
    let e = Env::new();
    let f = e.file("Downloads/a.pdf", b"A");
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    let (j, run) = crash_then_restart(&e, "after_plan", |j, c| j.relocate(c, &f, &docs, None));
    assert!(f.exists() && !docs.join("a.pdf").exists());
    let en = j.entries(run);
    assert_eq!(en[0].state, EntryState::RolledBack);
    assert_eq!(j.change_count(run), 0, "nothing to review");
}

#[test]
fn a_crash_after_a_move_completes_the_entry_as_done() {
    let e = Env::new();
    let f = e.file("Downloads/a.pdf", b"A");
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    let (j, run) = crash_then_restart(&e, "after_apply", |j, c| j.relocate(c, &f, &docs, None));
    assert!(!f.exists() && docs.join("a.pdf").exists());
    assert_eq!(j.entries(run)[0].state, EntryState::Done);
    // It can be put back like any other line.
    let id = j.entries(run)[0].id;
    assert_eq!(
        j.undo_line(run, id, false, None).unwrap().line,
        LineState::Undone
    );
    assert!(f.exists());
}

#[test]
fn a_crash_while_writing_a_new_file_leaves_no_half_file() {
    let e = Env::new();
    let d = e.home().join("Downloads");
    let (j, run) = crash_then_restart(&e, "before_link", |j, c| {
        j.create(c, &d, "n.txt", Content::Text(b"hello"))
    });
    assert!(!d.join("n.txt").exists());
    let leftovers: Vec<_> = fs::read_dir(&d).unwrap().flatten().collect();
    assert!(
        leftovers.is_empty(),
        "the temp name was removed: {leftovers:?}"
    );
    assert_eq!(j.entries(run)[0].state, EntryState::RolledBack);
}

#[test]
fn a_crash_after_a_new_file_is_linked_keeps_it() {
    let e = Env::new();
    let d = e.home().join("Downloads");
    let (j, run) = crash_then_restart(&e, "after_apply", |j, c| {
        j.create(c, &d, "n.txt", Content::Text(b"hello"))
    });
    assert_eq!(read(&d.join("n.txt")), "hello");
    assert_eq!(j.entries(run)[0].state, EntryState::Done);
}

#[test]
fn a_crash_around_trash_is_all_or_nothing() {
    let e = Env::new();
    let f = e.file("Downloads/x.bin", b"XX");
    let (j, run) = crash_then_restart(&e, "after_plan", |j, c| j.trash(c, &f));
    assert!(f.exists());
    assert_eq!(j.entries(run)[0].state, EntryState::RolledBack);

    let g = e.file("Downloads/y.bin", b"YY");
    let (j, run) = crash_then_restart(&e, "after_apply", |j, c| j.trash(c, &g));
    assert!(!g.exists());
    assert_eq!(j.entries(run)[0].state, EntryState::Done);
    let id = j.entries(run)[0].id;
    j.undo_line(run, id, false, None).unwrap();
    assert_eq!(read(&g), "YY");
}

#[test]
fn a_crash_around_an_edit_leaves_the_old_file_or_the_whole_new_one() {
    let e = Env::new();
    let f = e.file("Downloads/doc.txt", b"old");
    for step in ["after_plan", "after_blob", "before_rename"] {
        let (j, run) = crash_then_restart(&e, step, |j, c| j.edit(c, &f, b"new"));
        assert_eq!(read(&f), "old", "at {step}");
        assert_eq!(j.entries(run)[0].state, EntryState::RolledBack, "at {step}");
        let stray: Vec<_> = fs::read_dir(f.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|x| x.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(stray.is_empty(), "no temp file left at {step}");
    }
    let (j, run) = crash_then_restart(&e, "after_apply", |j, c| j.edit(c, &f, b"new"));
    assert_eq!(read(&f), "new");
    assert_eq!(j.entries(run)[0].state, EntryState::Done);
    let id = j.entries(run)[0].id;
    j.undo_line(run, id, false, None).unwrap();
    assert_eq!(read(&f), "old");
}

#[test]
fn a_torn_last_line_in_a_run_file_is_ignored() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let f = e.file("Downloads/a.txt", b"A");
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    j.relocate(&ctx(run), &f, &docs, None).unwrap();
    drop(j);
    let p = e.jdir().join("runs").join(format!("{run}.jsonl"));
    let mut text = fs::read_to_string(&p).unwrap();
    text.push_str("{\"e\":\"state\",\"id\":\"3b2");
    fs::write(&p, text).unwrap();
    let j = e.open();
    assert_eq!(j.change_count(run), 1);
    assert!(!j.meta(run).unwrap().damaged);
}

// ------------------------------------------------------------------- limits

#[test]
fn a_file_over_25_mb_is_not_edited_in_place() {
    let e = Env::new();
    let j = e.open();
    let f = e.file("Downloads/big.bin", &vec![7u8; 25 * 1024 * 1024 + 1]);
    let r = j.edit(&ctx(Uuid::new_v4()), &f, b"x");
    assert_eq!(r, Err(JournalError::TooBig));
    assert_eq!(fs::metadata(&f).unwrap().len(), 25 * 1024 * 1024 + 1);
    // Exactly 25 MB is fine.
    let ok = e.file("Downloads/ok.bin", &vec![7u8; 25 * 1024 * 1024]);
    j.edit(&ctx(Uuid::new_v4()), &ok, b"x").unwrap();
}

#[test]
fn the_run_and_the_whole_journal_have_caps_and_creates_still_work_when_full() {
    let e = Env::new();
    let j = e.open_with(Limits {
        per_file: 1000,
        per_run: 1500,
        total: 2000,
        free_tenth: false,
        ..Limits::default()
    });
    let c1 = ctx(Uuid::new_v4());
    let a = e.file("Downloads/a", &[1u8; 900]);
    let b = e.file("Downloads/b", &[2u8; 900]);
    j.edit(&c1, &a, b"1").unwrap();
    // The run's own cap (1500) stops the second.
    assert_eq!(j.edit(&c1, &b, b"2"), Err(JournalError::Full));
    // Another run may use more, up to the journal's 2000.
    let c2 = ctx(Uuid::new_v4());
    j.edit(&c2, &b, b"2").unwrap();
    let c = e.file("Downloads/c", &[3u8; 400]);
    let c3 = ctx(Uuid::new_v4());
    assert_eq!(j.edit(&c3, &c, b"3"), Err(JournalError::Full));
    // A create needs no blob, so it still runs.
    j.create(
        &c3,
        &e.home().join("Downloads"),
        "fresh.txt",
        Content::Text(b"hi"),
    )
    .unwrap();
    // And so does a move.
    let docs = e.home().join("Documents");
    fs::create_dir_all(&docs).unwrap();
    j.relocate(&c3, &c, &docs, None).unwrap();
}

#[test]
fn a_run_stops_at_300_entries_and_100_trashes() {
    let e = Env::new();
    let j = e.open();
    let c = ctx(Uuid::new_v4());
    let d = e.home().join("Downloads");
    for i in 0..100 {
        let f = e.file(&format!("Downloads/t{i}"), b"x");
        j.trash(&c, &f).unwrap();
    }
    let f = e.file("Downloads/t100", b"x");
    assert_eq!(j.trash(&c, &f), Err(JournalError::TooMany));
    for i in 0..200 {
        j.create(&c, &d, &format!("n{i}"), Content::Text(b""))
            .unwrap();
    }
    assert_eq!(
        j.create(&c, &d, "one-more", Content::Text(b"")),
        Err(JournalError::TooMany)
    );
}

#[test]
fn the_journal_never_touches_its_own_folder() {
    let e = Env::new();
    let j = e.open();
    let blob = e.jdir().join("blobs");
    let r = j.trash(&ctx(Uuid::new_v4()), &blob);
    assert!(matches!(r, Err(JournalError::Refused(_))));
}

// ------------------------------------------------------------------- expiry

fn one_change(e: &Env, j: &Journal) -> (Uuid, PathBuf) {
    let run = Uuid::new_v4();
    let f = e.file(&format!("Downloads/{run}.txt"), b"x");
    j.trash(&ctx(run), &f).unwrap();
    (run, f)
}

#[test]
fn originals_are_kept_30_days_from_accept_not_before() {
    let e = Env::new();
    let j = e.open();
    let (run, f) = one_change(&e, &j);
    // Days pass with the review open: nothing is let go.
    e.advance(10);
    assert!(j.sweep().purged.is_empty());
    j.accept(run).unwrap();
    assert_eq!(j.meta(run).unwrap().review, ReviewStatus::Accepted);
    e.advance(KEEP_DAYS - 1);
    assert!(j.sweep().purged.is_empty(), "day 29 after accept");
    // Undo still works in the window.
    let id = j.entries(run)[0].id;
    // (a second run to prove the sweep only removes the answered one)
    let (open_run, _) = one_change(&e, &j);
    e.advance(1);
    let rep = j.sweep();
    assert_eq!(rep.purged, vec![run], "day 30 after accept");
    assert!(j.meta(run).is_none());
    assert!(
        j.meta(open_run).is_some(),
        "an open review keeps its originals"
    );
    assert!(!e.jdir().join("trash").join(run.to_string()).exists());
    assert_eq!(
        j.undo_line(run, id, false, None),
        Err(JournalError::Unknown)
    );
    assert!(!f.exists());
}

#[test]
fn an_accepted_run_can_still_be_put_back_inside_the_window() {
    let e = Env::new();
    let j = e.open();
    let (run, f) = one_change(&e, &j);
    j.accept(run).unwrap();
    e.advance(KEEP_DAYS - 1);
    j.sweep();
    let id = j.entries(run)[0].id;
    assert_eq!(
        j.undo_line(run, id, false, None).unwrap().line,
        LineState::Undone
    );
    assert!(f.exists());
}

#[test]
fn an_unanswered_review_gets_one_nudge_at_14_days_and_closes_as_kept_at_60() {
    let e = Env::new();
    let j = e.open();
    let (run, _) = one_change(&e, &j);
    e.advance(NUDGE_DAYS - 1);
    assert!(j.sweep().nudges.is_empty());
    e.advance(1);
    let rep = j.sweep();
    assert_eq!(rep.nudges.len(), 1);
    assert_eq!(rep.nudges[0].0, run);
    assert_eq!(rep.nudges[0].2, 1);
    assert!(j.sweep().nudges.is_empty(), "only once");
    e.advance(UNREVIEWED_DAYS - NUDGE_DAYS - 1);
    assert!(j.sweep().closed_kept.is_empty(), "day 59");
    e.advance(1);
    let rep = j.sweep();
    assert_eq!(rep.closed_kept, vec![run], "day 60");
    assert_eq!(j.meta(run).unwrap().review, ReviewStatus::ClosedKept);
    // The originals then have their own 30 days.
    assert!(j.meta(run).is_some());
    e.advance(KEEP_DAYS);
    assert_eq!(j.sweep().purged, vec![run]);
}

#[test]
fn what_an_undo_set_aside_is_let_go_30_days_after_the_undo() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let d = e.home().join("Downloads");
    let made = j.create(&c, &d, "n.txt", Content::Text(b"hi")).unwrap();
    j.undo_line(run, made.entry, false, None).unwrap();
    let kept = j.entries(run)[0].retained.clone().unwrap();
    assert!(kept.exists());
    // A review nobody answered keeps its history, but not forever.
    j.accept(run).unwrap();
    e.advance(KEEP_DAYS - 1);
    j.sweep();
    assert!(kept.exists());
    e.advance(1);
    j.sweep();
    assert!(!kept.exists());
}

#[test]
fn clear_undo_history_keeps_open_reviews() {
    let e = Env::new();
    let j = e.open();
    let (done, _) = one_change(&e, &j);
    let (open, _) = one_change(&e, &j);
    j.accept(done).unwrap();
    j.clear_answered();
    assert!(j.meta(done).is_none());
    assert!(j.meta(open).is_some());
}

// ----------------------------------------------------------- files on disk

#[test]
fn the_journal_is_private_and_survives_a_restart() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let j = e.open();
    let (run, _) = one_change(&e, &j);
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&e.jdir()), 0o700);
    assert_eq!(mode(&e.jdir().join("blobs")), 0o700);
    assert_eq!(mode(&e.jdir().join("runs")), 0o700);
    assert_eq!(
        mode(&e.jdir().join("runs").join(format!("{run}.jsonl"))),
        0o600
    );
    drop(j);
    let j = e.open();
    assert_eq!(j.change_count(run), 1);
    assert_eq!(j.meta(run).unwrap().label, "Tidy my Downloads");
}

#[test]
fn a_damaged_index_is_set_aside_and_rebuilt_from_the_run_files() {
    let e = Env::new();
    let j = e.open();
    let (run, _) = one_change(&e, &j);
    drop(j);
    fs::write(e.jdir().join("index.json"), "{ not json").unwrap();
    let j = e.open();
    assert!(e.jdir().join("index.json.bad").exists());
    assert_eq!(j.change_count(run), 1);
    // The new index reads back.
    let idx = fs::read_to_string(e.jdir().join("index.json")).unwrap();
    assert!(serde_json::from_str::<serde_json::Value>(&idx).is_ok());
    assert!(!j.open_notes.lock().unwrap().is_empty());
}

#[test]
fn a_run_file_that_does_not_parse_is_set_aside_and_the_rest_is_kept() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f1 = e.file("Downloads/a.txt", b"A");
    let f2 = e.file("Downloads/b.txt", b"B");
    j.trash(&c, &f1).unwrap();
    j.trash(&c, &f2).unwrap();
    drop(j);
    let p = e.jdir().join("runs").join(format!("{run}.jsonl"));
    let text = fs::read_to_string(&p).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    // Garble a line in the middle (not the last).
    lines[2] = "garbage";
    fs::write(&p, lines.join("\n") + "\n").unwrap();
    let j = e.open();
    let meta = j.meta(run).unwrap();
    assert!(meta.damaged);
    assert!(
        e.jdir()
            .join("runs")
            .join(format!("{run}.jsonl.bad"))
            .exists()
    );
    let v = j.review(run).unwrap();
    assert!(v.damaged);
}

#[test]
fn review_lines_name_folders_relative_to_home_and_carry_no_content_for_binaries() {
    let e = Env::new();
    let j = e.open();
    let run = Uuid::new_v4();
    let c = ctx(run);
    let f = e.file("Downloads/lab.txt", b"line one\nline two");
    let bin = e.file("Downloads/img.png", &[0, 1, 2, 0]);
    let docs = e.home().join("Documents/Physics");
    fs::create_dir_all(&docs).unwrap();
    j.relocate(&c, &f, &docs, None).unwrap();
    j.trash(&c, &bin).unwrap();
    let v = j.review(run).unwrap();
    assert_eq!(v.lines[0].from_dir.as_deref(), Some("Downloads"));
    assert_eq!(v.lines[0].to_dir.as_deref(), Some("Documents/Physics"));
    assert_eq!(v.lines[0].preview.as_deref(), Some("line one\nline two"));
    assert_eq!(v.lines[1].preview, None);
    assert_eq!(v.lines[1].what, pikko_agent::ipc::ChangeWhat::Trashed);
}
