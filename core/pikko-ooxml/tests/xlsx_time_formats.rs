//! A cell an Excel file shows as a time of day (h:mm, h:mm:ss, [h]:mm, h:mm AM/PM) is read as a
//! plain number, so it shows 0.4375 and never a date in 1899. Dates and dates with a time are
//! still dates.
mod common;
use common::*;
use pikko_doc::NumFmt;
use pikko_ooxml::*;
use std::io::{Cursor, Read, Write};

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

/// A workbook with one cell per format: custom codes from 164, then the built-in ones named.
fn book(codes: &[&str], builtin: &[u32]) -> Vec<u8> {
    let nums: String = codes
        .iter()
        .enumerate()
        .map(|(i, c)| format!("<numFmt numFmtId=\"{}\" formatCode=\"{c}\"/>", 164 + i))
        .collect();
    let ids: Vec<u32> = (0..codes.len() as u32)
        .map(|i| 164 + i)
        .chain(builtin.iter().copied())
        .collect();
    let xfs: String = ids
        .iter()
        .map(|id| format!("<xf numFmtId=\"{id}\" fontId=\"0\" fillId=\"0\" borderId=\"0\" applyNumberFormat=\"1\"/>"))
        .collect();
    let styles = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><numFmts count=\"{}\">{nums}</numFmts><fonts count=\"1\"><font><sz val=\"11\"/></font></fonts><fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills><borders count=\"1\"><border/></borders><cellXfs count=\"{}\">{xfs}</cellXfs></styleSheet>",
        codes.len(),
        ids.len()
    );
    let cells: String = (0..ids.len())
        .map(|i| {
            format!(
                "<row r=\"{0}\"><c r=\"A{0}\" s=\"{i}\"><v>0.4375</v></c></row>",
                i + 1
            )
        })
        .collect();
    let sheet = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{cells}</sheetData></worksheet>"
    );
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>".to_string();
    let types = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/></Types>".to_string();
    with_parts(
        &fixture("excel-minimal.xlsx"),
        &[
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", sheet),
            ("xl/_rels/workbook.xml.rels", rels),
            ("[Content_Types].xml", types),
        ],
    )
}

fn formats(bytes: &[u8]) -> Vec<NumFmt> {
    let wb = XlsxFile::open(bytes).unwrap().view().unwrap();
    let mut cells = wb.sheets[0].cells.clone();
    cells.sort_by_key(|c| c.row);
    cells.iter().map(|c| c.fmt).collect()
}

#[test]
fn times_of_day_are_read_as_plain_numbers_and_dates_stay_dates() {
    let codes = [
        "h:mm",
        "h:mm:ss",
        "[h]:mm",
        "[h]:mm:ss",
        "h:mm AM/PM",
        "h:mm:ss\\ AM/PM",
        "mm:ss",
        "hh:mm",
        "yyyy\\-mm\\-dd",
        "d/m/yyyy",
        "mmm\\ yyyy",
        "yyyy\\-mm\\-dd\\ h:mm",
        "d\\ mmm\\ yyyy\\ h:mm\\ AM/PM",
    ];
    // Built in: 14 is a date, 22 a date with a time, 18 to 21 are times, 45 to 47 are times.
    let builtin = [14, 22, 18, 19, 20, 21, 45, 46, 47];
    let got = formats(&book(&codes, &builtin));
    let want = [
        (NumFmt::General, "h:mm"),
        (NumFmt::General, "h:mm:ss"),
        (NumFmt::General, "[h]:mm"),
        (NumFmt::General, "[h]:mm:ss"),
        (NumFmt::General, "h:mm AM/PM"),
        (NumFmt::General, "h:mm:ss AM/PM"),
        (NumFmt::General, "mm:ss"),
        (NumFmt::General, "hh:mm"),
        (NumFmt::Date, "yyyy-mm-dd"),
        (NumFmt::Date, "d/m/yyyy"),
        (NumFmt::Date, "mmm yyyy"),
        (NumFmt::Date, "yyyy-mm-dd h:mm"),
        (NumFmt::Date, "d mmm yyyy h:mm AM/PM"),
        (NumFmt::Date, "built-in 14"),
        (NumFmt::Date, "built-in 22"),
        (NumFmt::General, "built-in 18"),
        (NumFmt::General, "built-in 19"),
        (NumFmt::General, "built-in 20"),
        (NumFmt::General, "built-in 21"),
        (NumFmt::General, "built-in 45"),
        (NumFmt::General, "built-in 46"),
        (NumFmt::General, "built-in 47"),
    ];
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (g, (w, what)) in got.iter().zip(want) {
        assert_eq!(*g, w, "{what}");
    }
}

#[test]
fn a_time_cell_shows_its_number_in_the_engine() {
    let wb = XlsxFile::open(&book(&["h:mm"], &[]))
        .unwrap()
        .view()
        .unwrap();
    let e = pikko_calc::Engine::new(&wb, 20_800);
    let cell = &wb.sheets[0].cells[0];
    assert_eq!(cell.input, "0.4375");
    assert_eq!(e.shown(0, cell.row, cell.col, cell.fmt), "0.4375");
}
