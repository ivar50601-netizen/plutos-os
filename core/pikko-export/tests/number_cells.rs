//! Export to Excel: what Sheets takes for a number (5%, 1,000, +5, a date) is a number in the file;
//! codes with leading zeros stay text; a typed apostrophe is not part of the text.
use pikko_doc::{Body, CellEntry, Container, FORMAT_VERSION, Kind, NumFmt, Sheet, Workbook};
use pikko_export::{ExportOptions, Format, export};
use pikko_ooxml::XlsxFile;
use std::collections::BTreeMap;

const TODAY: i32 = 20_800;

#[test]
fn numbers_are_numbers_and_codes_stay_text() {
    let typed = [
        "5%",
        "1,000",
        "+5",
        "2026-12-25",
        "12",
        "007",
        "'quoted",
        "hello",
    ];
    let wb = Workbook {
        format_version: FORMAT_VERSION,
        title: "t".into(),
        sheets: vec![Sheet {
            name: "Sheet1".into(),
            col_widths: Vec::new(),
            cells: typed
                .iter()
                .enumerate()
                .map(|(i, t)| CellEntry {
                    row: i as u32,
                    col: 0,
                    input: (*t).into(),
                    fmt: NumFmt::General,
                    bold: false,
                })
                .collect(),
            charts: Vec::new(),
        }],
    };
    let c = Container {
        kind: Kind::Sheet,
        body: Body::Sheet(wb),
        assets: BTreeMap::new(),
    };
    let bytes = export(&c, Format::Xlsx, &ExportOptions { today_days: TODAY }).expect("exports");
    let back = XlsxFile::open(&bytes).unwrap().view().unwrap();
    let got: Vec<String> = (0..typed.len() as u32)
        .map(|r| {
            back.sheets[0]
                .cells
                .iter()
                .find(|c| c.row == r)
                .map(|c| c.input.clone())
                .unwrap_or_default()
        })
        .collect();
    // Numbers read back as the number; text as text (the reader marks "007" and "5%"-like text with an
    // apostrophe only where this crate's reader does so, so compare without it).
    let plain: Vec<&str> = got
        .iter()
        .map(|s| s.strip_prefix('\'').unwrap_or(s))
        .collect();
    assert_eq!(
        plain,
        ["0.05", "1000", "5", "46381", "12", "007", "quoted", "hello"],
        "{got:?}"
    );
    // 007 and the quoted text are text in the file, so the reader marks them (or not) but never turns them into numbers.
    assert_ne!(got[5], "7");
}
