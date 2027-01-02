//! After a crash, Docs, Sheets and Slides offer the newest text an earlier
//! run kept. "Throw it away" throws away that one only: any other kept text
//! stays, and is offered next, one after another.
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use pikko_apps_core::drafts::{DraftStore, current_pid_start, pid_alive, scan_orphans};
use pikko_office::slides::PresentingHold;
use pikko_office::{DocsModule, SheetsModule, SlidesModule};
use serde_json::Value;

struct NoHold;
impl PresentingHold for NoHold {
    fn set_presenting(
        &self,
        _on: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
}

/// One app's offer, as its page calls it.
struct App {
    name: &'static str,
    find: Box<dyn Fn(u32) -> Value>,
    drop: Box<dyn Fn(u32) -> Value>,
}

fn docs(drafts: &Path) -> Arc<DocsModule> {
    DocsModule::new_with_agent_mode(
        drafts.to_owned(),
        std::process::id(),
        current_pid_start(),
        PathBuf::from("/nonexistent"),
        false,
    )
}

/// The app `name` of this process, keeping its drafts in `drafts`.
fn app(name: &'static str, drafts: &Path) -> App {
    match name {
        "docs" => {
            let m = docs(drafts);
            let n = m.clone();
            App {
                name,
                find: Box::new(move |w| m.recover_find(w)),
                drop: Box::new(move |w| n.recover_drop(w)),
            }
        }
        "sheets" => {
            let m = SheetsModule::new_with_agent_mode(
                drafts.to_owned(),
                std::process::id(),
                current_pid_start(),
                PathBuf::from("/nonexistent"),
                false,
            );
            let n = m.clone();
            App {
                name,
                find: Box::new(move |w| m.recover_find(w)),
                drop: Box::new(move |w| n.recover_drop(w)),
            }
        }
        _ => {
            let m = SlidesModule::new(
                docs(drafts),
                PathBuf::from("/nonexistent"),
                Arc::new(NoHold),
            );
            let n = m.clone();
            App {
                name,
                find: Box::new(move |w| m.recover_find(w)),
                drop: Box::new(move |w| n.recover_drop(w)),
            }
        }
    }
}

/// Text kept as `doc` at `at` by a run that is gone.
fn kept_by_a_gone_run(drafts: &Path, app: &str, doc: &str, at: i64) {
    DraftStore::new(drafts, app, u32::MAX - 1, 1)
        .write(doc, &format!("{app} {doc}"), at)
        .unwrap();
}

/// The names of `app`'s kept texts whose run is gone.
fn left(drafts: &Path, app: &str) -> Vec<String> {
    scan_orphans(drafts, &pid_alive)
        .into_iter()
        .filter(|d| d.app == app)
        .map(|d| d.doc)
        .collect()
}

/// Two kept texts: the offered one is thrown away; the other stays and is
/// offered next, and goes only when it is thrown away in turn.
fn throwing_kept_text_away_keeps_the_rest_and_offers_it_next(name: &'static str) {
    let dir = tempfile::tempdir().unwrap();
    let drafts = dir.path().join("state/drafts");
    kept_by_a_gone_run(&drafts, name, "w0-1", 1);
    kept_by_a_gone_run(&drafts, name, "w0-2", 2);
    let a = app(name, &drafts);

    assert_eq!((a.find)(1)["found"], true, "{}", a.name);
    (a.drop)(1);
    assert_eq!(
        left(&drafts, name),
        ["w0-1"],
        "{}: only the newest goes",
        a.name
    );

    let next = app(name, &drafts);
    assert_eq!((next.find)(1)["found"], true, "{}: offered next", a.name);
    (next.drop)(1);
    assert!(left(&drafts, name).is_empty(), "{}", a.name);
    assert_eq!((next.find)(1)["found"], false, "{}", a.name);
}

/// Two windows were offered the same text. One throws it away; when the other
/// says the same, nothing it wasn't offered goes with it. A window that was
/// offered nothing throws nothing away.
fn only_the_text_a_window_was_offered_is_thrown_away(name: &'static str) {
    let dir = tempfile::tempdir().unwrap();
    let drafts = dir.path().join("state/drafts");
    kept_by_a_gone_run(&drafts, name, "w0-1", 1);
    kept_by_a_gone_run(&drafts, name, "w0-2", 2);
    let a = app(name, &drafts);

    assert_eq!((a.find)(1)["found"], true, "{}", a.name);
    assert_eq!((a.find)(2)["found"], true, "{}", a.name);
    (a.drop)(1);
    (a.drop)(2);
    assert_eq!(left(&drafts, name), ["w0-1"], "{}", a.name);
    (a.drop)(3);
    assert_eq!(left(&drafts, name), ["w0-1"], "{}", a.name);
}

#[test]
fn docs_throws_away_only_the_document_offered() {
    throwing_kept_text_away_keeps_the_rest_and_offers_it_next("docs");
    only_the_text_a_window_was_offered_is_thrown_away("docs");
}

#[test]
fn sheets_throws_away_only_the_workbook_offered() {
    throwing_kept_text_away_keeps_the_rest_and_offers_it_next("sheets");
    only_the_text_a_window_was_offered_is_thrown_away("sheets");
}

#[test]
fn slides_throws_away_only_the_deck_offered() {
    throwing_kept_text_away_keeps_the_rest_and_offers_it_next("slides");
    only_the_text_a_window_was_offered_is_thrown_away("slides");
}
