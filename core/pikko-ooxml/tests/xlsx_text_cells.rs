//! Cells an Excel file holds as text stay text when they are read: a post code with its zeros, text
//! that starts with "=", and text that looks like a number or a yes/no.
mod common;
use common::*;
use pikko_calc::{Engine, Value};
use pikko_doc::Workbook;
use pikko_ooxml::*;

const TODAY: i32 = 20_800;

fn book_with(cells: &str) -> Vec<u8> {
    let sheet = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\">{cells}</row></sheetData></worksheet>"
    );
    with_part(
        &fixture("excel-minimal.xlsx"),
        "xl/worksheets/sheet1.xml",
        sheet.as_bytes(),
    )
}

fn input(wb: &Workbook, a1: &str) -> String {
    let (r, c) = pikko_ooxml::a1::parse_cell(a1).unwrap();
    wb.sheets[0]
        .cells
        .iter()
        .find(|e| e.row == r && e.col == c)
        .map(|e| e.input.clone())
        .unwrap_or_default()
}

fn inline(r: &str, text: &str) -> String {
    format!("<c r=\"{r}\" t=\"inlineStr\"><is><t>{text}</t></is></c>")
}

#[test]
fn text_that_could_be_taken_for_something_else_is_kept_as_text() {
    let cells = [
        inline("A1", "00123"),
        inline("B1", "=1+1"),
        inline("C1", "3E5"),
        inline("D1", "TRUE"),
        inline("E1", "5%"),
        inline("F1", "2026-12-25"),
        inline("G1", "1,000"),
        "<c r=\"H1\" t=\"str\"><v>007</v></c>".to_string(),
        inline("I1", "hello"),
        inline("J1", "'quoted"),
    ]
    .concat();
    let mut f = XlsxFile::open(&book_with(&cells)).unwrap();
    let wb = f.view().unwrap();
    for (a1, want) in [
        ("A1", "'00123"),
        ("B1", "'=1+1"),
        ("C1", "'3E5"),
        ("D1", "'TRUE"),
        ("E1", "'5%"),
        ("F1", "'2026-12-25"),
        ("G1", "'1,000"),
        ("H1", "'007"),
        ("I1", "hello"),
        ("J1", "''quoted"),
    ] {
        assert_eq!(input(&wb, a1), want, "{a1}");
    }
    // The engine shows what the file held.
    let e = Engine::new(&wb, TODAY);
    for (col, want) in [
        (0, "00123"),
        (1, "=1+1"),
        (2, "3E5"),
        (3, "TRUE"),
        (7, "007"),
        (8, "hello"),
        (9, "'quoted"),
    ] {
        assert_eq!(e.value(0, 0, col), Value::Text(want.into()), "col {col}");
    }
}

#[test]
fn numbers_and_formulas_are_not_taken_for_text_and_a_save_changes_nothing() {
    let original = book_with("<c r=\"A1\"><v>2</v></c><c r=\"B1\"><f>A1*3</f><v>6</v></c>");
    let mut f = XlsxFile::open(&original).unwrap();
    let old = f.view().unwrap();
    assert_eq!(input(&old, "A1"), "2");
    assert_eq!(input(&old, "B1"), "=A1*3");
    // Text read as text and saved unchanged is the same file.
    let text = book_with(&inline("A1", "00123"));
    let mut g = XlsxFile::open(&text).unwrap();
    let before = g.view().unwrap();
    g.apply_view(&before, &before, TODAY).unwrap();
    assert_eq!(g.save().unwrap(), text);
}

#[test]
fn a_typed_apostrophe_is_saved_as_text_without_it() {
    let mut f = XlsxFile::open(&book_with(&inline("A1", "old"))).unwrap();
    let old = f.view().unwrap();
    let mut new = old.clone();
    new.sheets[0].cells[0].input = "'00456".into();
    f.apply_view(&old, &new, TODAY).unwrap();
    let bytes = f.save().unwrap();
    let sheet = text(&bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains(">00456</t>"), "{sheet}");
    assert!(
        !sheet.contains("&apos;00456") && !sheet.contains("'00456"),
        "{sheet}"
    );
    let again = XlsxFile::open(&bytes).unwrap().view().unwrap();
    assert_eq!(input(&again, "A1"), "'00456");
}
