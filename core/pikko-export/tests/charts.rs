//! A chart covers the same cells in the Excel file as on the grid in Sheets.
use pikko_doc::{
    Body, CellEntry, Chart, ChartKind, Container, FORMAT_VERSION, Kind, NumFmt, Series, Sheet,
    Workbook,
};
use pikko_export::{ExportOptions, Format, export};
use std::collections::BTreeMap;
use std::io::Read;

fn chart(anchor: (u32, u32), size: Option<(u32, u32)>) -> Chart {
    Chart {
        kind: ChartKind::Bar,
        title: "Loaves".into(),
        series: vec![Series {
            name: "Loaves".into(),
            values: "A1:A3".into(),
            labels: None,
        }],
        anchor,
        size,
    }
}

/// The corners (row, column) of each chart in the drawing.
fn corners(charts: Vec<Chart>) -> Vec<((u32, u32), (u32, u32))> {
    let c = Container {
        kind: Kind::Sheet,
        body: Body::Sheet(Workbook {
            format_version: FORMAT_VERSION,
            title: "".into(),
            sheets: vec![Sheet {
                name: "Sheet1".into(),
                col_widths: vec![],
                cells: (0..3)
                    .map(|row| CellEntry {
                        row,
                        col: 0,
                        input: "5".into(),
                        fmt: NumFmt::General,
                        bold: false,
                    })
                    .collect(),
                charts,
            }],
        }),
        assets: BTreeMap::new(),
    };
    let bytes = export(&c, Format::Xlsx, &ExportOptions { today_days: 20_800 }).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("xl/drawings/drawing1.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    let numbers = |tag: &str| -> Vec<u32> {
        xml.split(&format!("<xdr:{tag}>"))
            .skip(1)
            .map(|s| s.split('<').next().unwrap().parse().unwrap())
            .collect()
    };
    let (rows, cols) = (numbers("row"), numbers("col"));
    rows.chunks(2)
        .zip(cols.chunks(2))
        .map(|(r, c)| ((r[0], c[0]), (r[1], c[1])))
        .collect()
}

#[test]
fn a_moved_and_resized_chart_covers_the_same_cells_in_excel() {
    assert_eq!(
        corners(vec![chart((2, 5), Some((12, 6)))]),
        [((2, 5), (14, 11))]
    );
}

#[test]
fn charts_from_older_files_do_not_cover_each_other_in_excel() {
    assert_eq!(
        corners(vec![chart((4, 0), None), chart((4, 0), None)]),
        [((4, 0), (13, 4)), ((4, 5), (13, 9))]
    );
}
