//! What Sheets takes for a number while you work (5%, 1,000, +5, a date) is saved in an Excel file as
//! that number, not as the text that was typed.
mod common;
use common::*;
use pikko_doc::{CellEntry, NumFmt};
use pikko_ooxml::*;

const TODAY: i32 = 20_800;

fn put(row: u32, input: &str) -> CellEntry {
    CellEntry {
        row,
        col: 0,
        input: input.into(),
        fmt: NumFmt::General,
        bold: false,
    }
}

#[test]
fn typed_numbers_are_saved_as_numbers() {
    let mut f = XlsxFile::open(&fixture("excel-minimal.xlsx")).unwrap();
    let old = f.view().unwrap();
    let mut new = old.clone();
    let typed = [
        "5%",
        "1,000",
        "+5",
        "2026-12-25",
        "12",
        "1.5",
        "1e3",
        "hello",
        "'5%",
        "5 apples",
    ];
    for (i, t) in typed.iter().enumerate() {
        new.sheets[0].cells.push(put(5 + i as u32, t));
    }
    f.apply_view(&old, &new, TODAY).unwrap();
    let bytes = f.save().unwrap();
    let sheet = text(&bytes, "xl/worksheets/sheet1.xml");
    let cell = |n: u32| {
        let at = sheet
            .find(&format!("<c r=\"A{n}\""))
            .unwrap_or_else(|| panic!("A{n} in {sheet}"));
        let end = sheet[at..].find("</c>").unwrap() + at;
        sheet[at..end].to_string()
    };
    // Numbers: no text type, and the value as the engine reads it.
    for (n, want) in [
        (6, "0.05"),
        (7, "1000"),
        (8, "5"),
        (9, "46381"),
        (10, "12"),
        (11, "1.5"),
        (12, "1e3"),
    ] {
        let c = cell(n);
        assert!(!c.contains("inlineStr"), "A{n}: {c}");
        assert!(c.contains(&format!("<v>{want}</v>")), "A{n}: {c}");
    }
    // Text stays text, and a typed apostrophe is not part of it.
    for (n, want) in [(13, ">hello</t>"), (14, ">5%</t>"), (15, ">5 apples</t>")] {
        let c = cell(n);
        assert!(c.contains("inlineStr") && c.contains(want), "A{n}: {c}");
    }
}
