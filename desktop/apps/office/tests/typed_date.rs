//! A date typed in a cell (or =TODAY()) shows as a date, not as its day number.
use std::path::PathBuf;

use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::{SheetEdit, SheetFormat};
use pikko_office::SheetsModule;
use serde_json::{Value, json};

fn module(tag: &str) -> std::sync::Arc<SheetsModule> {
    let dir = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp dir")
        .join(format!(
            "pikko-office-typed-date-{tag}-{}",
            std::process::id()
        ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    SheetsModule::new_with_agent_mode(
        dir.join("drafts"),
        std::process::id(),
        0,
        PathBuf::from("/nonexistent"),
        false,
    )
}

fn typed(m: &SheetsModule, book: u32, col: u32, input: &str) -> Value {
    m.set_cell(1, book, 0, 0, col, input).unwrap()["cells"][0].clone()
}

#[test]
fn a_typed_date_shows_as_a_date() {
    let m = module("iso");
    let book = m.new_book(1).unwrap()["book"].as_u64().unwrap() as u32;
    let c = typed(&m, book, 0, "2026-12-25");
    assert_eq!(c["shown"], "2026-12-25");
    assert_eq!(c["fmt"], "date");
    assert_eq!(c["input"], "2026-12-25");
    let c = typed(&m, book, 1, "12/25/2026");
    assert_eq!(c["fmt"], "date", "{c}");
    assert!(c["shown"].as_str().unwrap().contains("2026"), "{c}");
    let c = typed(&m, book, 2, "=TODAY()");
    assert_eq!(c["fmt"], "date", "{c}");
    assert!(c["shown"].as_str().unwrap().starts_with("20"), "{c}");
}

#[test]
fn other_input_keeps_its_format() {
    let m = module("other");
    let book = m.new_book(1).unwrap()["book"].as_u64().unwrap() as u32;
    for (col, input) in [
        (0, "46381"),
        (1, "25/13/2026"),
        (2, "hello"),
        (3, "=1+1"),
        (4, "1-2"),
    ] {
        let c = typed(&m, book, col, input);
        assert_eq!(c["fmt"], "general", "{input}: {c}");
    }
    // A format the person chose stays: a date typed into a percent cell is not changed to a date.
    m.set_format(
        1,
        book,
        0,
        0,
        5,
        serde_json::from_value("percent".into()).unwrap(),
    )
    .unwrap();
    let c = typed(&m, book, 5, "2026-12-25");
    assert_eq!(c["fmt"], "percent", "{c}");
}

/// A new workbook in a module whose region is `region`.
fn book_in(tag: &str, region: &str) -> (std::sync::Arc<SheetsModule>, u32) {
    let m = module(tag);
    m.set_region(region);
    let book = m.new_book(1).unwrap()["book"].as_u64().unwrap() as u32;
    (m, book)
}

#[test]
fn a_day_first_region_reads_5_1_2026_as_5_january() {
    let (m, book) = book_in("day-first", "en_IN.UTF-8");
    let c = typed(&m, book, 0, "5/1/2026");
    assert_eq!(c["shown"], "2026-01-05", "{c}");
    assert_eq!(c["fmt"], "date", "{c}");
    // What the formula bar shows is the date, written so it reads the same everywhere.
    assert_eq!(c["input"], "2026-01-05", "{c}");
    let c = typed(&m, book, 1, "25/12/2026");
    assert_eq!(c["shown"], "2026-12-25", "{c}");
    assert_eq!(c["fmt"], "date", "{c}");
    assert_eq!(c["kind"], "num", "{c}");
}

#[test]
fn a_month_first_region_reads_5_1_2026_as_1_may() {
    let (m, book) = book_in("month-first", "en_US.UTF-8");
    let c = typed(&m, book, 0, "5/1/2026");
    assert_eq!(c["shown"], "2026-05-01", "{c}");
    assert_eq!(c["input"], "2026-05-01", "{c}");
    assert_eq!(c["fmt"], "date", "{c}");
}

#[test]
fn a_date_with_one_reading_is_that_date_in_either_region() {
    for (tag, region) in [("one-in", "en_IN.UTF-8"), ("one-us", "en_US.UTF-8")] {
        let (m, book) = book_in(tag, region);
        for (col, input) in [(0, "25/1/2026"), (1, "1/25/2026")] {
            let c = typed(&m, book, col, input);
            assert_eq!(c["shown"], "2026-01-25", "{region} {input}: {c}");
            assert_eq!(c["fmt"], "date", "{region} {input}: {c}");
        }
    }
}

#[test]
fn what_the_formula_bar_shows_reads_back_as_the_same_date() {
    let (m, book) = book_in("read-back", "en_IN.UTF-8");
    let first = typed(&m, book, 0, "5/1/2026");
    let again = typed(&m, book, 1, first["input"].as_str().unwrap());
    assert_eq!(again["shown"], first["shown"], "{again}");
    assert_eq!(again["input"], first["input"], "{again}");
    // In a month-first region too: the kept text has no day-or-month question left in it.
    let (us, book2) = book_in("read-back-us", "en_US.UTF-8");
    let there = typed(&us, book2, 0, first["input"].as_str().unwrap());
    assert_eq!(there["shown"], "2026-01-05", "{there}");
}

#[test]
fn a_saved_date_opens_as_the_same_day_in_another_region() {
    let (m, book) = book_in("saved", "en_GB.UTF-8");
    typed(&m, book, 0, "5/1/2026");
    let dir = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "pikko-office-typed-date-home-{}",
            std::process::id()
        ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let roots = Roots {
        home: dir.clone(),
        drives: vec![],
    };
    let file = dir.join("dates.pikkosheet");
    m.choose_target(1, book, file.clone()).unwrap();
    m.save(1, book, &roots).unwrap();
    let us = module("saved-us");
    us.set_region("en_US.UTF-8");
    us.open(2, &file, &roots).unwrap();
    let w = us.window(2, 0, 0, 1, 0, 1).unwrap();
    assert_eq!(w["cells"][0]["shown"], "2026-01-05", "{w}");
}

#[test]
fn a_two_digit_year_shows_as_a_date() {
    let (m, book) = book_in("short-year", "en_US.UTF-8");
    let c = typed(&m, book, 0, "12/25/26");
    assert_eq!(c["shown"], "2026-12-25", "{c}");
    assert_eq!(c["fmt"], "date", "{c}");
    let (m, book) = book_in("short-year-in", "en_IN.UTF-8");
    let c = typed(&m, book, 0, "25/12/26");
    assert_eq!(c["shown"], "2026-12-25", "{c}");
    assert_eq!(c["fmt"], "date", "{c}");
}

#[test]
fn the_region_chosen_in_settings_comes_before_the_locale() {
    use pikko_office::sheets::region_locale;
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_owned())
        }
    };
    let us = env(&[("LANG", "en_US.UTF-8")]);
    assert_eq!(region_locale(Some("en_IN.UTF-8"), us), "en_IN.UTF-8");
    let time = env(&[("LC_TIME", "en_GB.UTF-8"), ("LANG", "en_US.UTF-8")]);
    assert_eq!(region_locale(Some(""), time), "en_GB.UTF-8");
    let all = env(&[("LC_ALL", "de_DE.UTF-8"), ("LC_TIME", "en_GB.UTF-8")]);
    assert_eq!(region_locale(None, all), "de_DE.UTF-8");
    let empty = env(&[("LC_ALL", ""), ("LANG", "en_US.UTF-8")]);
    assert_eq!(region_locale(None, empty), "en_US.UTF-8");
    assert_eq!(region_locale(None, env(&[])), "");
}

#[test]
fn a_version_number_stays_as_typed_in_every_region() {
    for (tag, region) in [
        ("ver-in", "en_IN.UTF-8"),
        ("ver-us", "en_US.UTF-8"),
        ("ver-de", "de_DE.UTF-8"),
    ] {
        let (m, book) = book_in(tag, region);
        for (col, input) in [(0, "1.2.10"), (1, "1.2.26"), (2, "10.0.99")] {
            let c = typed(&m, book, col, input);
            assert_eq!(c["input"], input, "{region}: {c}");
            assert_eq!(c["shown"], input, "{region}: {c}");
            assert_eq!(c["kind"], "text", "{region}: {c}");
            assert_eq!(c["fmt"], "general", "{region}: {c}");
        }
    }
}

#[test]
fn a_date_with_full_stops_is_a_date_where_the_day_comes_first() {
    for (tag, region) in [("dots-in", "en_IN.UTF-8"), ("dots-de", "de_DE.UTF-8")] {
        let (m, book) = book_in(tag, region);
        let c = typed(&m, book, 0, "25.12.2026");
        assert_eq!(c["shown"], "2026-12-25", "{region}: {c}");
        assert_eq!(c["input"], "2026-12-25", "{region}: {c}");
        assert_eq!(c["fmt"], "date", "{region}: {c}");
        let c = typed(&m, book, 1, "5.1.2026");
        assert_eq!(c["shown"], "2026-01-05", "{region}: {c}");
    }
    // The United States does not write dates that way: it stays as typed.
    let (m, book) = book_in("dots-us", "en_US.UTF-8");
    let c = typed(&m, book, 0, "5.1.2026");
    assert_eq!(c["input"], "5.1.2026", "{c}");
    assert_eq!(c["kind"], "text", "{c}");
}

fn edit(col: u32, input: &str, fmt: Option<SheetFormat>) -> SheetEdit {
    SheetEdit {
        row: 0,
        col,
        input: input.into(),
        fmt,
    }
}

/// The cell in column `col` of a `{ cells: [...] }` reply.
fn at(reply: &Value, col: u32) -> Value {
    reply["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["row"] == 0 && c["col"] == col)
        .cloned()
        .unwrap_or_else(|| panic!("no cell {col} in {reply}"))
}

#[test]
fn a_date_put_in_with_other_cells_shows_as_a_date() {
    // As the assistant's suggestions and Redo put cells in.
    let (m, book) = book_in("apply", "en_IN.UTF-8");
    let r = m
        .apply(
            1,
            book,
            0,
            &[
                edit(0, "2026-12-25", None),
                edit(1, "5/1/2026", None),
                edit(2, "42", None),
                edit(3, "1.2.10", None),
            ],
        )
        .unwrap();
    let c = at(&r, 0);
    assert_eq!(
        (c["shown"].as_str(), c["fmt"].as_str()),
        (Some("2026-12-25"), Some("date")),
        "{c}"
    );
    let c = at(&r, 1);
    assert_eq!(
        (c["shown"].as_str(), c["fmt"].as_str()),
        (Some("2026-01-05"), Some("date")),
        "{c}"
    );
    assert_eq!(at(&r, 2)["fmt"], "general");
    assert_eq!(at(&r, 3)["shown"], "1.2.10");
    // A format the person chose stays, as when the date is typed.
    m.set_format(1, book, 0, 0, 4, SheetFormat::Percent)
        .unwrap();
    let r = m.apply(1, book, 0, &[edit(4, "2026-12-25", None)]).unwrap();
    assert_eq!(at(&r, 4)["fmt"], "percent");
}

#[test]
fn undo_of_a_typed_date_puts_the_cell_back_as_it_was() {
    let (m, book) = book_in("undo", "en_IN.UTF-8");
    // What the cell was is in the reply, for the page's undo step.
    let r = m.set_cell(1, book, 0, 0, 0, "5/1/2026").unwrap();
    assert_eq!(at(&r, 0)["fmt"], "date");
    assert_eq!(
        r["was"],
        json!([{ "row": 0, "col": 0, "input": "", "fmt": "general" }]),
        "{r}"
    );
    // Undo, as the page sends it: the text and the format before.
    m.apply(1, book, 0, &[edit(0, "", Some(SheetFormat::General))])
        .unwrap();
    let c = typed(&m, book, 0, "250");
    assert_eq!(
        (c["shown"].as_str(), c["fmt"].as_str()),
        (Some("250"), Some("general")),
        "{c}"
    );

    // Typed, undone, redone (the typed text again, as the page keeps it) and undone again.
    let r = m.set_cell(1, book, 0, 0, 1, "5/1/2026").unwrap();
    let back: Vec<SheetEdit> = serde_json::from_value(r["was"].clone()).unwrap();
    m.apply(1, book, 0, &back).unwrap();
    let r = m.apply(1, book, 0, &[edit(1, "5/1/2026", None)]).unwrap();
    let c = at(&r, 1);
    assert_eq!(
        (c["shown"].as_str(), c["fmt"].as_str()),
        (Some("2026-01-05"), Some("date")),
        "{c}"
    );
    assert_eq!(
        r["was"],
        json!([{ "row": 0, "col": 1, "input": "", "fmt": "general" }]),
        "{r}"
    );
    m.apply(1, book, 0, &back).unwrap();
    let c = typed(&m, book, 1, "250");
    assert_eq!(
        (c["shown"].as_str(), c["fmt"].as_str()),
        (Some("250"), Some("general")),
        "{c}"
    );

    // A cell with a format of its own gets that format back.
    m.set_format(1, book, 0, 0, 2, SheetFormat::Number2)
        .unwrap();
    let r = m.set_cell(1, book, 0, 0, 2, "7").unwrap();
    assert_eq!(r["was"][0]["fmt"], "number2", "{r}");
    let back: Vec<SheetEdit> = serde_json::from_value(r["was"].clone()).unwrap();
    let r = m.apply(1, book, 0, &back).unwrap();
    assert_eq!(at(&r, 2)["fmt"], "number2", "{r}");
    // Undo of a suggestion with a date takes its format back too.
    let r = m.apply(1, book, 0, &[edit(3, "25/12/2026", None)]).unwrap();
    let back: Vec<SheetEdit> = serde_json::from_value(r["was"].clone()).unwrap();
    m.apply(1, book, 0, &back).unwrap();
    let c = typed(&m, book, 3, "250");
    assert_eq!(c["fmt"], "general", "{c}");
}
