//! Typed numbers (#465) and text that looks like something else (#469) work together: what is
//! saved reads back as it was typed, and a file read, saved again and edited once is never refused.
mod common;
use common::*;
use pikko_doc::{CellEntry, NumFmt, Workbook};
use pikko_ooxml::*;
use std::io::{Cursor, Read, Write};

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

fn input(wb: &Workbook, row: u32) -> String {
    wb.sheets[0]
        .cells
        .iter()
        .find(|c| c.row == row && c.col == 0)
        .map(|c| c.input.clone())
        .unwrap_or_default()
}

#[test]
fn text_with_an_apostrophe_and_numbers_typed_together_save_and_read_back() {
    let mut f = XlsxFile::open(&fixture("excel-minimal.xlsx")).unwrap();
    let old = f.view().unwrap();
    let mut new = old.clone();
    let typed = [
        "'00456",
        "'5%",
        "'hello",
        "'5 apples",
        "5%",
        "00456",
        "1,000",
        "'=1+1",
    ];
    for (i, t) in typed.iter().enumerate() {
        new.sheets[0].cells.push(put(5 + i as u32, t));
    }
    f.apply_view(&old, &new, TODAY)
        .expect("a save of these is not refused");
    let bytes = f.save().unwrap();
    let sheet = text(&bytes, "xl/worksheets/sheet1.xml");
    // The marked ones are text in the file, with no apostrophe in it.
    for want in [
        ">00456</t>",
        ">5%</t>",
        ">hello</t>",
        ">5 apples</t>",
        ">=1+1</t>",
    ] {
        assert!(sheet.contains(want), "{want} in {sheet}");
    }
    let mut again = XlsxFile::open(&bytes).unwrap();
    let back = again.view().unwrap();
    // Text that could be taken for something else comes back marked, so the engine reads text.
    assert_eq!(input(&back, 5), "'00456");
    assert_eq!(input(&back, 6), "'5%");
    assert_eq!(input(&back, 7), "hello");
    assert_eq!(input(&back, 8), "5 apples");
    assert_eq!(input(&back, 9), "0.05");
    // A plain number typed with zeros stays a number: the file holds it, and the engine reads 456.
    assert_eq!(input(&back, 10), "00456");
    assert_eq!(
        pikko_calc::Engine::new(&back, TODAY).value(0, 10, 0),
        pikko_calc::Value::Number(456.0)
    );
    assert_eq!(input(&back, 11), "1000");
    assert_eq!(input(&back, 12), "'=1+1");
    // Saved again unchanged, and with one edit: neither is refused.
    again.apply_view(&back, &back, TODAY).unwrap();
    let mut edited = back.clone();
    edited.sheets[0].cells.push(put(20, "'007"));
    again.apply_view(&back, &edited, TODAY).unwrap();
}

/// A zip with `parts` added to (or put in place of those in) `bytes`.
fn with_parts(bytes: &[u8], parts: &[(&str, String)]) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().to_string();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        w.start_file(name.clone(), opt).unwrap();
        match parts.iter().find(|(n, _)| *n == name) {
            Some((_, data)) => w.write_all(data.as_bytes()).unwrap(),
            None => w.write_all(&b).unwrap(),
        }
    }
    for (name, data) in parts {
        if z.by_name(name).is_err() {
            w.start_file(*name, opt).unwrap();
            w.write_all(data.as_bytes()).unwrap();
        }
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn shared_strings_with_rich_text_runs_are_text_and_save_without_a_refusal() {
    let sst = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"6\" uniqueCount=\"6\">\
        <si><t>00123</t></si>\
        <si><t>=1+1</t></si>\
        <si><t>5%</t></si>\
        <si><r><t>00</t></r><r><t>7</t></r></si>\
        <si><t>hello</t></si>\
        <si><r><rPr><b/></rPr><t>he</t></r><r><t>llo</t></r></si>\
        </sst>"
        .to_string();
    let cells: String = (0..6)
        .map(|i| format!("<c r=\"A{}\" t=\"s\"><v>{i}</v></c>", i + 1))
        .map(|c| format!("<row r=\"x\">{c}</row>"))
        .enumerate()
        .map(|(i, r)| r.replace("\"x\"", &format!("\"{}\"", i + 1)))
        .collect();
    let sheet = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{cells}</sheetData></worksheet>"
    );
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/></Relationships>".to_string();
    let types = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/><Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/></Types>".to_string();
    let file = with_parts(
        &fixture("excel-minimal.xlsx"),
        &[
            ("xl/sharedStrings.xml", sst),
            ("xl/worksheets/sheet1.xml", sheet),
            ("xl/_rels/workbook.xml.rels", rels),
            ("[Content_Types].xml", types),
        ],
    );
    let mut f = XlsxFile::open(&file).unwrap();
    let wb = f.view().unwrap();
    // Text that could be taken for a number, a formula or a percentage is marked; plain text is not.
    for (row, want) in [
        (0, "'00123"),
        (1, "'=1+1"),
        (2, "'5%"),
        (3, "'007"),
        (4, "hello"),
        (5, "hello"),
    ] {
        assert_eq!(input(&wb, row), want, "A{}", row + 1);
    }
    // Saved again, and after one edit, neither is refused.
    f.apply_view(&wb, &wb, TODAY).unwrap();
    let mut edited = wb.clone();
    edited.sheets[0].cells.push(put(10, "one more"));
    f.apply_view(&wb, &edited, TODAY).unwrap();
    let bytes = f.save().unwrap();
    let back = XlsxFile::open(&bytes).unwrap().view().unwrap();
    assert_eq!(input(&back, 3), "'007");
    assert_eq!(input(&back, 10), "one more");
}
