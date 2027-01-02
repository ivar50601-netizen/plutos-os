//! A kept workbook that holds a formula Plutos cannot calculate (it came from an Excel file) or a
//! sheet name with an apostrophe still opens again, with the unsaved changes.
use std::path::{Path, PathBuf};

use pikko_apps_core::drafts::{DraftStore, current_pid_start};
use pikko_office::SheetsModule;
use serde_json::Value;

fn home(tag: &str) -> PathBuf {
    let p = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp dir")
        .join(format!("pikko-office-recover-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("make home");
    p
}

/// What a module that is gone kept: its workbook, with `edit` applied to the text.
fn kept_by_a_gone_program(h: &Path, edit: impl FnOnce(&mut Value)) -> std::sync::Arc<SheetsModule> {
    let drafts = h.join("state/drafts");
    let pid = std::process::id();
    // The real start time, so this running program's own draft is not taken for a gone one's.
    let start = current_pid_start();
    let m = SheetsModule::new_with_agent_mode(
        drafts.clone(),
        pid,
        start,
        PathBuf::from("/nonexistent"),
        false,
    );
    let book = m.new_book(2).unwrap()["book"].as_u64().unwrap() as u32;
    m.set_cell(2, book, 0, 0, 0, "kept").unwrap();
    m.autosave(2, book).unwrap();
    let kept = DraftStore::new(&drafts, "sheets", pid, start)
        .read(&format!("w{pid}-2"))
        .unwrap();
    let mut body: Value = serde_json::from_str(&kept.text).unwrap();
    edit(&mut body);
    DraftStore::new(&drafts, "sheets", u32::MAX - 1, 1)
        .write("w0-1", &body.to_string(), 1)
        .unwrap();
    m
}

#[test]
fn a_kept_workbook_with_a_formula_plutos_cannot_calculate_opens() {
    let h = home("formula");
    let m = kept_by_a_gone_program(&h, |b| {
        b["sheets"][0]["cells"][0]["input"] = Value::String("=MEDIAN(1,2)".into());
    });
    let r = m.recover_take(1).expect("opens");
    assert_eq!(r["name"], "Recovered workbook");
    assert_eq!(m.recover_find(1), serde_json::json!({ "found": false }));
}

#[test]
fn a_kept_workbook_with_an_apostrophe_in_a_sheet_name_opens() {
    let h = home("apostrophe");
    let m = kept_by_a_gone_program(&h, |b| {
        b["sheets"][0]["name"] = Value::String("Asha's costs".into());
    });
    let r = m.recover_take(1).expect("opens");
    assert_eq!(r["name"], "Recovered workbook");
}

#[test]
fn a_kept_workbook_that_is_too_big_in_shape_is_still_refused() {
    let h = home("shape");
    let m = kept_by_a_gone_program(&h, |b| {
        b["sheets"][0]["cells"][0]["row"] = serde_json::json!(u32::MAX);
    });
    assert!(m.recover_take(1).is_err());
    assert_eq!(m.recover_find(1)["found"], true);
}

#[test]
fn a_kept_file_that_is_not_a_workbook_is_still_left_where_it_is() {
    let h = home("junk");
    let m = kept_by_a_gone_program(&h, |b| {
        *b = serde_json::json!({ "nonsense": true });
    });
    assert!(m.recover_take(1).is_err());
    assert_eq!(m.recover_find(1)["found"], true);
}
