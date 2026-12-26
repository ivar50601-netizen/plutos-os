//! Charts on the grid: moved, resized, taken off and put back, and what of that is in the file.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::{SheetChartKind, SheetExportFormat};
use pikko_doc::{Body, Chart, load, save};
use pikko_office::SheetsModule;
use pikko_office::sheets::ChartSpot;
use serde_json::{Value, json};

struct Book {
    m: Arc<SheetsModule>,
    roots: Roots,
    id: u32,
    file: PathBuf,
}

fn module(home: &Path, exporter: &str) -> Arc<SheetsModule> {
    SheetsModule::new_with_agent_mode(
        home.join("state/drafts"),
        std::process::id(),
        0,
        PathBuf::from(exporter),
        false,
    )
}

fn id_of(r: &Value) -> u32 {
    r["book"].as_u64().unwrap() as u32
}

impl Book {
    /// Four months in A1:B4, saved, open in window 1.
    fn new(dir: &Path) -> Book {
        let home = std::fs::canonicalize(dir).unwrap();
        let m = module(&home, "/bin/true");
        let id = id_of(&m.new_book(1).unwrap());
        for (r, (label, n)) in [
            ("Jan", "1050"),
            ("Feb", "1280"),
            ("Mar", "1540"),
            ("Apr", "1610"),
        ]
        .iter()
        .enumerate()
        {
            m.set_cell(1, id, 0, r as u32, 0, label).unwrap();
            m.set_cell(1, id, 0, r as u32, 1, n).unwrap();
        }
        let file = home.join("Orders.pikkosheet");
        m.choose_target(1, id, file.clone()).unwrap();
        let b = Book {
            m,
            roots: Roots {
                home,
                drives: vec![],
            },
            id,
            file,
        };
        b.save();
        b
    }

    fn save(&self) {
        self.m.save(1, self.id, &self.roots).unwrap();
    }

    /// Adds a bar chart of the months and returns its number.
    fn add(&self, title: &str) -> u32 {
        let r = self
            .m
            .chart_add(
                1,
                self.id,
                0,
                SheetChartKind::Bar,
                title,
                "B1:B4",
                Some("A1:A4"),
            )
            .unwrap();
        r["added"].as_u64().unwrap() as u32
    }

    fn place(&self, chart: u32, row: u32, col: u32, rows: u32, cols: u32) {
        let spot = ChartSpot {
            row,
            col,
            rows,
            cols,
        };
        self.m.chart_place(1, self.id, 0, chart, spot).unwrap();
    }

    fn charts(&self) -> Vec<Value> {
        self.m.charts(1, 0).unwrap()["charts"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn titles(&self) -> Vec<String> {
        self.charts()
            .iter()
            .map(|c| c["title"].as_str().unwrap().to_owned())
            .collect()
    }

    fn dirty(&self) -> bool {
        self.m.current(1).unwrap()["dirty"] == true
    }

    /// The charts in the file.
    fn in_file(&self) -> Vec<Chart> {
        match load(&std::fs::read(&self.file).unwrap()).unwrap().body {
            Body::Sheet(w) => w.sheets[0].charts.clone(),
            _ => panic!("not a workbook"),
        }
    }

    /// The file with its charts changed by `f`, opened again.
    fn reopened_with(&mut self, f: impl FnOnce(&mut Vec<Chart>)) {
        let mut c = load(&std::fs::read(&self.file).unwrap()).unwrap();
        match &mut c.body {
            Body::Sheet(w) => f(&mut w.sheets[0].charts),
            _ => panic!("not a workbook"),
        }
        std::fs::write(&self.file, save(&c).unwrap()).unwrap();
        self.id = id_of(&self.m.open(1, &self.file, &self.roots).unwrap());
    }
}

#[test]
fn a_new_chart_is_under_the_cells_and_the_next_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    b.add("One");
    b.add("Two");
    let at: Vec<_> = b
        .charts()
        .iter()
        .map(|c| (c["anchor"].clone(), c["size"].clone()))
        .collect();
    assert_eq!(
        at,
        [
            (json!([5, 0]), json!([9, 4])),
            (json!([5, 5]), json!([9, 4]))
        ]
    );
    assert_eq!(b.charts()[0]["series"][0]["range"], "B1:B4");
}

#[test]
fn a_moved_and_resized_chart_is_there_again_when_the_file_is_opened() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = Book::new(dir.path());
    let id = b.add("Loaves");
    b.save();
    assert!(!b.dirty());
    b.place(id, 1, 3, 12, 6);
    assert!(b.dirty(), "a move is a change to save");
    b.save();
    assert_eq!(b.in_file()[0].anchor, (1, 3));
    assert_eq!(b.in_file()[0].size, Some((12, 6)));
    b.reopened_with(|_| ());
    assert_eq!(b.charts()[0]["anchor"], json!([1, 3]));
    assert_eq!(b.charts()[0]["size"], json!([12, 6]));
}

#[test]
fn a_place_off_the_sheet_becomes_the_nearest_one() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    let id = b.add("Loaves");
    b.place(id, u32::MAX, u32::MAX, 0, 0);
    assert_eq!(b.charts()[0]["anchor"], json!([1_048_572, 16_382]));
    assert_eq!(b.charts()[0]["size"], json!([4, 2]));
    b.save();
    assert_eq!(b.in_file().len(), 1);
}

#[test]
fn a_chart_taken_off_is_put_back_in_its_place_among_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    b.add("One");
    let two = b.add("Two");
    b.add("Three");
    b.place(two, 2, 6, 7, 3);
    let before = b.charts();
    b.m.chart_remove(1, b.id, 0, two).unwrap();
    assert_eq!(b.titles(), ["One", "Three"]);
    b.save();
    assert_eq!(b.in_file().len(), 2);
    b.m.chart_restore(1, b.id, 0, two).unwrap();
    assert_eq!(b.charts(), before);
    b.save();
    assert_eq!(b.in_file()[1].anchor, (2, 6));
    // Once is enough.
    assert!(b.m.chart_restore(1, b.id, 0, two).is_err());
    assert_eq!(b.charts().len(), 3);
}

#[test]
fn a_chart_that_is_not_there_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    let spot = ChartSpot {
        row: 0,
        col: 0,
        rows: 9,
        cols: 4,
    };
    assert!(b.m.chart_place(1, b.id, 0, 7, spot).is_err());
    assert!(b.m.chart_remove(1, b.id, 0, 7).is_err());
    assert!(b.m.chart_remove(1, b.id, 9, 7).is_err());
    assert!(b.m.chart_restore(1, b.id, 0, 7).is_err());
    // Nor does a call made for the workbook that was here before.
    let id = b.add("Loaves");
    assert!(b.m.chart_remove(1, b.id + 1, 0, id).is_err());
    assert_eq!(b.charts().len(), 1);
}

#[test]
fn charts_from_an_older_file_open_apart_and_none_is_lost_on_saving() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = Book::new(dir.path());
    b.add("Loaves");
    b.save();
    // As the side panel wrote them: one place for all of them, and no size.
    b.reopened_with(|charts| {
        let mut c = charts[0].clone();
        c.anchor = (5, 0);
        c.size = None;
        *charts = vec![c; 3];
    });
    let at: Vec<_> = b.charts().iter().map(|c| c["anchor"].clone()).collect();
    assert_eq!(at, [json!([5, 0]), json!([5, 5]), json!([15, 0])]);
    assert!(!b.dirty(), "opening a file changes nothing");
    b.m.set_cell(1, b.id, 0, 0, 1, "9").unwrap();
    b.save();
    let kept = b.in_file();
    assert_eq!(kept.len(), 3);
    assert!(kept.iter().all(|c| c.size.is_none() && c.title == "Loaves"));
}

#[test]
fn a_chart_whose_numbers_are_gone_is_still_there() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    let id = b.add("Loaves");
    for row in 0..4 {
        b.m.set_cell(1, b.id, 0, row, 1, "").unwrap();
    }
    assert_eq!(
        b.charts()[0]["series"][0]["values"],
        json!([null, null, null, null])
    );
    b.place(id, 0, 3, 6, 3);
    b.save();
    assert_eq!(b.in_file().len(), 1);
}

#[test]
fn fifty_charts_and_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    let first = b.add("0");
    for i in 1..50 {
        b.add(&i.to_string());
    }
    let more =
        b.m.chart_add(1, b.id, 0, SheetChartKind::Pie, "", "B1:B4", None);
    assert!(more.is_err());
    b.m.chart_remove(1, b.id, 0, first).unwrap();
    b.add("another");
    assert!(b.m.chart_restore(1, b.id, 0, first).is_err(), "it is full");
    b.save();
    assert_eq!(b.in_file().len(), 50);
}

#[test]
fn a_pdf_says_that_the_charts_are_not_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let b = Book::new(dir.path());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let left_out = |format| {
        rt.block_on(b.m.export(1, b.id, format, &b.roots)).unwrap()["charts_left_out"].clone()
    };
    assert_eq!(left_out(SheetExportFormat::Pdf), false);
    b.add("Loaves");
    b.save();
    assert_eq!(left_out(SheetExportFormat::Pdf), true);
    assert_eq!(left_out(SheetExportFormat::Xlsx), false);
}
