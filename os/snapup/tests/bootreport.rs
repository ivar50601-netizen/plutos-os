use pikko_snapup::bootreport::{self, Paths, WORDS_POWER_LOST};
use pikko_snapup::*;

fn setup() -> (tempfile::TempDir, Paths) {
    let d = tempfile::tempdir().unwrap();
    let p = Paths::under(d.path());
    // an earlier boot has been tracked, so a missing marker means a power cut
    std::fs::write(&p.tracked, "1\n").unwrap();
    (d, p)
}

fn write_status(p: &Paths, o: Outcome) {
    UpdateStatus::new(Safety::FullSnapshots, None, "x", o, None, 0)
        .save(&p.status)
        .unwrap();
}

#[test]
fn unclean_boot_sends_exact_power_words() {
    let (_d, p) = setup();
    let r = collect(&p).unwrap();
    assert!(!r.clean);
    let n = note_for(&r).unwrap();
    assert_eq!(n.summary, "Your computer lost power. Everything is fine.");
    assert_eq!(n.summary, WORDS_POWER_LOST);
    assert_eq!(n.body, "");
}

#[test]
fn clean_boot_sends_nothing() {
    let (_d, p) = setup();
    mark_clean_shutdown(&p.clean_marker).unwrap();
    let r = collect(&p).unwrap();
    assert!(r.clean);
    assert_eq!(r.update, Outcome::None);
    assert_eq!(note_for(&r), None);
}

#[test]
fn did_not_finish_sentence_sent_once() {
    let (_d, p) = setup();
    write_status(&p, Outcome::DidNotFinish);
    mark_clean_shutdown(&p.clean_marker).unwrap();
    let first = note_for(&collect(&p).unwrap()).unwrap();
    assert_eq!(first.summary, WORDS_DID_NOT_FINISH);
    mark_clean_shutdown(&p.clean_marker).unwrap();
    assert_eq!(
        note_for(&collect(&p).unwrap()),
        None,
        "the same outcome is not told twice"
    );
    // a different outcome is news again
    write_status(&p, Outcome::FellBack { id: "u1".into() });
    mark_clean_shutdown(&p.clean_marker).unwrap();
    assert_eq!(
        note_for(&collect(&p).unwrap()).unwrap().summary,
        WORDS_FELL_BACK
    );
}

#[test]
fn marker_removed_after_read() {
    let (_d, p) = setup();
    mark_clean_shutdown(&p.clean_marker).unwrap();
    assert!(p.clean_marker.exists());
    assert!(collect(&p).unwrap().clean);
    assert!(!p.clean_marker.exists());
    // the next boot has no marker unless a shutdown wrote one: that is a power cut
    assert!(!collect(&p).unwrap().clean);
}

#[test]
fn power_cut_and_update_news_share_one_note() {
    let (_d, p) = setup();
    write_status(&p, Outcome::DidNotFinish);
    let n = note_for(&collect(&p).unwrap()).unwrap();
    assert_eq!(n.summary, WORDS_POWER_LOST);
    assert_eq!(n.body, WORDS_DID_NOT_FINISH);
}

#[test]
fn first_boot_after_install_is_not_a_power_cut() {
    let d = tempfile::tempdir().unwrap();
    let p = Paths::under(d.path());
    assert!(collect(&p).unwrap().clean);
    assert!(
        !collect(&p).unwrap().clean,
        "from the second boot on, no marker means power cut"
    );
}

#[test]
fn report_round_trips_through_run_file() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("run/boot-report.json");
    let r = BootReport {
        clean: false,
        update: Outcome::FellBack { id: "a".into() },
        left_behind: Some("words".into()),
    };
    bootreport::save_report(&r, &f).unwrap();
    assert_eq!(bootreport::load_report(&f), Some(r));
    assert_eq!(bootreport::load_report(&d.path().join("none")), None);
}
