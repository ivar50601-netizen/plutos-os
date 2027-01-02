mod common;
use common::*;
use pikko_calc::{Engine, Value};
use pikko_doc::{NumFmt, Workbook};
use pikko_ooxml::dom::Xml;
use pikko_ooxml::*;

const TODAY: i32 = 20_800;

fn open(name: &str) -> XlsxFile {
    XlsxFile::open(&fixture(name)).expect("opens")
}

fn cell<'a>(wb: &'a Workbook, sheet: &str, a1: &str) -> Option<&'a pikko_doc::CellEntry> {
    let (r, c) = pikko_ooxml::a1::parse_cell(a1).unwrap();
    wb.sheets
        .iter()
        .find(|s| s.name == sheet)?
        .cells
        .iter()
        .find(|e| e.row == r && e.col == c)
}

fn input(wb: &Workbook, sheet: &str, a1: &str) -> String {
    cell(wb, sheet, a1)
        .map(|c| c.input.clone())
        .unwrap_or_default()
}

fn reopen(f: &mut XlsxFile) -> (Vec<u8>, XlsxFile) {
    let b = f.save().expect("saves");
    let again = XlsxFile::open(&b).expect("reopens");
    (b, again)
}

fn sheet_cells(bytes: &[u8], part: &str) -> Vec<(String, String)> {
    let x = Xml::parse(&parts(bytes)[part]).unwrap();
    let mut out = Vec::new();
    for r in x.root().unwrap().child("sheetData").unwrap().elems() {
        for c in r.elems() {
            let mut s = String::new();
            // serialise through a one-node tree
            let t = Xml {
                bom: false,
                nodes: vec![pikko_ooxml::dom::Node::Elem(c.clone())],
            };
            s.push_str(&String::from_utf8(t.to_bytes()).unwrap());
            out.push((c.attr("r").unwrap_or_default(), s));
        }
    }
    out
}

#[test]
fn opening_and_saving_with_no_edit_gives_the_same_file() {
    for name in ["excel-budget.xlsx", "excel-minimal.xlsx"] {
        let original = fixture(name);
        let mut f = XlsxFile::open(&original).unwrap();
        let _ = f.view().unwrap();
        let _ = f.info().unwrap();
        assert_eq!(f.save().unwrap(), original, "{name}");
    }
}

#[test]
fn the_budget_reads_into_the_sheet_model() {
    let mut f = open("excel-budget.xlsx");
    let wb = f.view().unwrap();
    assert_eq!(wb.title, "Class budget");
    assert_eq!(
        wb.sheets
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["Sheet1", "Summary"]
    );
    assert_eq!(input(&wb, "Sheet1", "A1"), "Item");
    assert!(cell(&wb, "Sheet1", "A1").unwrap().bold);
    assert_eq!(input(&wb, "Sheet1", "A2"), "Pens");
    assert_eq!(input(&wb, "Sheet1", "B2"), "10");
    // Number formats.
    assert_eq!(cell(&wb, "Sheet1", "C2").unwrap().fmt, NumFmt::Rupee);
    assert_eq!(cell(&wb, "Sheet1", "E2").unwrap().fmt, NumFmt::Percent);
    assert_eq!(cell(&wb, "Sheet1", "B7").unwrap().fmt, NumFmt::Date);
    // Formulas stay formulas, shared ones are spelled out per cell.
    assert_eq!(input(&wb, "Sheet1", "D2"), "=B2*C2");
    assert_eq!(input(&wb, "Sheet1", "D3"), "=B3*C3");
    assert_eq!(input(&wb, "Sheet1", "D4"), "=B4*C4");
    assert_eq!(input(&wb, "Sheet1", "E3"), "=D3/$D$5");
    assert_eq!(input(&wb, "Sheet1", "B8"), "=CONCAT(A2,\" \",A3)");
    assert_eq!(input(&wb, "Summary", "B1"), "=Sheet1!D5");
    assert_eq!(input(&wb, "Summary", "A2"), "Half");
    assert_eq!(input(&wb, "Summary", "A3"), "TRUE");
    // Column widths: A is 19 wide, C and D 12.
    assert_eq!(wb.sheets[0].col_widths, [19, 0, 12, 12]);
    // Merged cells and what Plutos keeps without showing.
    let info = f.info().unwrap();
    assert_eq!(info.merges, [("Sheet1".to_string(), "A9:D9".to_string())]);
    for k in ["charts", "conditional formatting", "data validation"] {
        assert!(
            info.kept_untouched.iter().any(|x| x == k),
            "{k}: {:?}",
            info.kept_untouched
        );
    }
    // The model is a valid Plutos workbook except where the file uses what Plutos does not
    // support (the error formula 1/0 is fine; nothing here is outside the function list).
    let c = pikko_doc::Container {
        kind: pikko_doc::Kind::Sheet,
        body: pikko_doc::Body::Sheet(wb),
        assets: Default::default(),
    };
    pikko_doc::validate(&c).expect("valid");
}

#[test]
fn formulas_are_evaluated_by_the_plutos_engine() {
    let mut f = open("excel-budget.xlsx");
    let wb = f.view().unwrap();
    let e = Engine::new(&wb, TODAY);
    assert_eq!(e.value(0, 1, 3), Value::Number(125.0)); // D2
    assert_eq!(e.value(0, 2, 3), Value::Number(160.0));
    assert_eq!(e.value(0, 3, 3), Value::Number(136.5));
    assert_eq!(e.value(0, 4, 3), Value::Number(421.5)); // D5
    assert_eq!(e.value(0, 4, 1), Value::Number(20.0)); // B5
    assert_eq!(e.value(1, 0, 1), Value::Number(421.5)); // Summary!B1 across sheets
    assert_eq!(e.value(1, 1, 1), Value::Number(210.75));
    assert_eq!(e.value(0, 7, 1), Value::Text("Pens Notebooks".into()));
    assert_eq!(e.value(1, 2, 1), Value::Error("#DIV/0!"));
    assert_eq!(e.shown(0, 1, 4, NumFmt::Percent), "29.66%");
    assert_eq!(e.shown(0, 6, 1, NumFmt::Date), "2025-12-09");
}

#[test]
fn a_formula_the_engine_does_not_support_stays_in_the_file_and_reads_as_an_error() {
    // Excel files use functions Plutos does not list. They are kept as formulas.
    let original = fixture("excel-minimal.xlsx");
    let sheet =
        text(&original, "xl/worksheets/sheet1.xml").replace("A1+B1", "XLOOKUP(A1,B1:B2,C1:C2)");
    let bytes = with_part(&original, "xl/worksheets/sheet1.xml", sheet.as_bytes());
    let mut f = XlsxFile::open(&bytes).unwrap();
    let wb = f.view().unwrap();
    assert_eq!(input(&wb, "Data", "C1"), "=XLOOKUP(A1,B1:B2,C1:C2)");
    let e = Engine::new(&wb, TODAY);
    assert_eq!(e.value(0, 0, 2), Value::Error("#NAME?"));
    // Editing another cell leaves that formula and its saved value as they were.
    f.apply_ops(
        &[SheetOp::SetCells {
            sheet: "Data".into(),
            cells: vec![("A2".into(), "7".into())],
        }],
        TODAY,
    )
    .unwrap();
    let out = f.save().unwrap();
    let x = text(&out, "xl/worksheets/sheet1.xml");
    assert!(x.contains("<f>XLOOKUP(A1,B1:B2,C1:C2)</f><v>5</v>"), "{x}");
}

fn sheet_ops_for_budget() -> Vec<(&'static str, Vec<SheetOp>)> {
    let set = |sheet: &str, cells: &[(&str, &str)]| SheetOp::SetCells {
        sheet: sheet.into(),
        cells: cells
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    };
    vec![
        ("set a number", vec![set("Sheet1", &[("B2", "20")])]),
        (
            "set text and a new cell",
            vec![set("Sheet1", &[("A2", "Gel pens"), ("A10", "Added later")])],
        ),
        (
            "a new row",
            vec![set(
                "Sheet1",
                &[
                    ("A12", "Rulers"),
                    ("B12", "5"),
                    ("C12", "8.5"),
                    ("D12", "=B12*C12"),
                ],
            )],
        ),
        ("clear a cell", vec![set("Sheet1", &[("B3", "")])]),
        (
            "overwrite a shared formula master",
            vec![set("Sheet1", &[("D2", "=B2*C2+1")])],
        ),
        (
            "overwrite a shared formula child with text",
            vec![set("Sheet1", &[("D3", "n/a")])],
        ),
        (
            "set a formula",
            vec![SheetOp::SetFormula {
                sheet: "Summary".into(),
                cell: "B4".into(),
                formula: "=SUM(Sheet1!B2:B4)".into(),
            }],
        ),
        (
            "formula without equals",
            vec![SheetOp::SetFormula {
                sheet: "Summary".into(),
                cell: "B5".into(),
                formula: "ROUND(B2,0)".into(),
            }],
        ),
        (
            "add a column of values",
            vec![SheetOp::AddColumn {
                sheet: "Sheet1".into(),
                header: "Notes".into(),
                fill: ColumnFill::Values(vec!["ok".into(), "low".into(), "".into(), "3".into()]),
            }],
        ),
        (
            "add a column of formulas",
            vec![SheetOp::AddColumn {
                sheet: "Sheet1".into(),
                header: "Double".into(),
                fill: ColumnFill::Formula("=D{row}*2".into()),
            }],
        ),
        (
            "rename a sheet",
            vec![SheetOp::RenameSheet {
                from: "Sheet1".into(),
                to: "Budget 2026".into(),
            }],
        ),
        (
            "format a cell",
            vec![SheetOp::SetFormat {
                sheet: "Sheet1".into(),
                cell: "B2".into(),
                fmt: Some(NumFmt::Number2),
                bold: Some(true),
            }],
        ),
        (
            "format a new cell",
            vec![SheetOp::SetFormat {
                sheet: "Sheet1".into(),
                cell: "F9".into(),
                fmt: Some(NumFmt::RupeeLakh),
                bold: None,
            }],
        ),
        (
            "column width",
            vec![
                SheetOp::SetColumnWidth {
                    sheet: "Sheet1".into(),
                    col: 3,
                    width: 20,
                },
                SheetOp::SetColumnWidth {
                    sheet: "Sheet1".into(),
                    col: 1,
                    width: 9,
                },
            ],
        ),
        (
            "several",
            vec![
                set("Sheet1", &[("B2", "3")]),
                SheetOp::RenameSheet {
                    from: "Summary".into(),
                    to: "Totals".into(),
                },
                set("Totals", &[("A5", "x")]),
            ],
        ),
    ]
}

#[test]
fn every_operation_works_the_same_on_an_excel_file_and_on_a_plutos_workbook() {
    for (label, ops) in sheet_ops_for_budget() {
        let mut f = open("excel-budget.xlsx");
        let mut plutos = f.view().unwrap();
        let want = apply_sheet_ops(&mut plutos, &ops, TODAY)
            .unwrap_or_else(|e| panic!("{label}: plutos: {e}"));
        let got = f
            .apply_ops(&ops, TODAY)
            .unwrap_or_else(|e| panic!("{label}: xlsx: {e}"));
        assert_eq!(got, want, "{label}: changes");
        assert!(
            !want.cells.is_empty()
                || !want.renamed.is_empty()
                || label.contains("format")
                || label.contains("width"),
            "{label}: changed something"
        );
        let (bytes, mut again) = reopen(&mut f);
        let after = again.view().unwrap();
        let same = |a: &Workbook, b: &Workbook| {
            a.sheets.len() == b.sheets.len()
                && a.sheets.iter().zip(&b.sheets).all(|(x, y)| {
                    let mut xc = x.cells.clone();
                    let mut yc = y.cells.clone();
                    xc.sort_by_key(|c| (c.row, c.col));
                    yc.sort_by_key(|c| (c.row, c.col));
                    x.name == y.name && xc == yc && x.col_widths == y.col_widths
                })
        };
        assert!(
            same(&after, &plutos),
            "{label}: reads back the same\n{after:#?}\n{plutos:#?}"
        );
        // The package still has every part it had.
        let n = parts(&bytes).len();
        let before = parts(&fixture("excel-budget.xlsx")).len();
        assert!(
            n == before || n + 1 == before,
            "{label}: only the calculation chain may go ({n} of {before})"
        );
    }
}

#[test]
fn a_cell_edit_changes_only_that_cell_and_what_must_follow() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    f.apply_ops(
        &[SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("A2".into(), "Gel pens".into())],
        }],
        TODAY,
    )
    .unwrap();
    let edited = f.save().unwrap();
    // The sheet and the workbook (a recalculate-on-open flag) changed; nothing else did.
    assert_eq!(
        changed_parts(&original, &edited),
        ["xl/workbook.xml", "xl/worksheets/sheet1.xml"]
    );
    // Every other cell is the same XML.
    let (a, b) = (
        sheet_cells(&original, "xl/worksheets/sheet1.xml"),
        sheet_cells(&edited, "xl/worksheets/sheet1.xml"),
    );
    let diffs: Vec<&str> = a
        .iter()
        .zip(&b)
        .filter(|(x, y)| x != y)
        .map(|(x, _)| x.0.as_str())
        .collect();
    assert_eq!(
        diffs,
        ["A2", "B8"],
        "the edited cell and the formula that reads it"
    );
    assert_eq!(a.len(), b.len());
    // The workbook's only change is the calculation flag.
    let w0 = text(&original, "xl/workbook.xml");
    let w1 = text(&edited, "xl/workbook.xml");
    assert_eq!(
        w1,
        w0.replace(
            "<calcPr calcId=\"191029\"/>",
            "<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/>"
        )
    );
    // The chart, drawing, theme, strings and styles are the same bytes.
    for k in [
        "xl/charts/chart1.xml",
        "xl/drawings/drawing1.xml",
        "xl/theme/theme1.xml",
        "xl/sharedStrings.xml",
        "xl/styles.xml",
        "xl/calcChain.xml",
    ] {
        assert_eq!(parts(&original)[k], parts(&edited)[k], "{k}");
    }
    // Sheet-level markup outside the cells is untouched.
    let s = text(&edited, "xl/worksheets/sheet1.xml");
    for keep in [
        "<pane ySplit=\"1\"",
        "<mergeCell ref=\"A9:D9\"/>",
        "dataValidations",
        "conditionalFormatting",
        "<drawing r:id=\"rId1\"/>",
        "x14ac:dyDescent",
    ] {
        assert!(s.contains(keep), "lost {keep}");
    }
}

#[test]
fn changing_a_number_recalculates_what_depends_on_it() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    let changes = f
        .apply_ops(
            &[SheetOp::SetCells {
                sheet: "Sheet1".into(),
                cells: vec![("B2".into(), "20".into())],
            }],
            TODAY,
        )
        .unwrap();
    let direct = changes.cells.iter().find(|c| !c.recalculated).unwrap();
    assert_eq!(
        (
            direct.cell.as_str(),
            direct.before.as_str(),
            direct.after.as_str()
        ),
        ("B2", "10", "20")
    );
    let d2 = changes
        .cells
        .iter()
        .find(|c| c.cell == "D2")
        .expect("D2 recalculated");
    assert!(d2.recalculated);
    assert_eq!(
        (d2.before_shown.as_str(), d2.after_shown.as_str()),
        ("₹125.00", "₹250.00")
    );
    assert!(
        changes
            .cells
            .iter()
            .any(|c| c.sheet == "Summary" && c.cell == "B1" && c.after_shown == "₹546.50")
    );
    let edited = f.save().unwrap();
    let x = text(&edited, "xl/worksheets/sheet1.xml");
    assert!(
        x.contains("<f t=\"shared\" ref=\"D2:D4\" si=\"0\">B2*C2</f><v>250</v>"),
        "{x}"
    );
    let y = text(&edited, "xl/worksheets/sheet2.xml");
    assert!(y.contains("<f>Sheet1!D5</f><v>546.5</v>"), "{y}");
    // Excel is asked to recalculate on open too.
    assert!(text(&edited, "xl/workbook.xml").contains("fullCalcOnLoad=\"1\""));
}

#[test]
fn removing_a_formula_drops_the_calculation_chain_cleanly() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    f.apply_ops(
        &[SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("B5".into(), "20".into())],
        }],
        TODAY,
    )
    .unwrap();
    let edited = f.save().unwrap();
    let p = parts(&edited);
    assert!(!p.contains_key("xl/calcChain.xml"));
    assert!(!text(&edited, "[Content_Types].xml").contains("calcChain"));
    assert!(!text(&edited, "xl/_rels/workbook.xml.rels").contains("calcChain"));
    assert!(XlsxFile::open(&edited).is_ok());
}

#[test]
fn a_new_formula_gets_a_saved_value_and_concat_gets_its_prefix() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    f.apply_ops(
        &[
            SheetOp::SetFormula {
                sheet: "Sheet1".into(),
                cell: "B9".into(),
                formula: "=CONCAT(A2,\"!\")".into(),
            },
            SheetOp::SetFormula {
                sheet: "Sheet1".into(),
                cell: "B10".into(),
                formula: "=SUM(B2:B4)".into(),
            },
        ],
        TODAY,
    )
    .unwrap();
    let x = text(&f.save().unwrap(), "xl/worksheets/sheet1.xml");
    assert!(
        x.contains("<f>_xlfn.CONCAT(A2,\"!\")</f><v>Pens!</v>"),
        "{x}"
    );
    assert!(x.contains("<f>SUM(B2:B4)</f><v>20</v>"), "{x}");
    assert!(x.contains("<dimension ref=\"A1:E10\"/>"), "{x}");
}

#[test]
fn renaming_a_sheet_follows_every_reference_to_it() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    f.apply_ops(
        &[SheetOp::RenameSheet {
            from: "Sheet1".into(),
            to: "Budget 2026".into(),
        }],
        TODAY,
    )
    .unwrap();
    let edited = f.save().unwrap();
    assert!(text(&edited, "xl/workbook.xml").contains("<sheet name=\"Budget 2026\" sheetId=\"1\""));
    assert!(
        text(&edited, "xl/workbook.xml")
            .contains("<definedName name=\"Total\">'Budget 2026'!$D$5</definedName>")
    );
    assert!(text(&edited, "xl/worksheets/sheet2.xml").contains("<f>'Budget 2026'!D5</f>"));
    assert!(text(&edited, "xl/charts/chart1.xml").contains("<c:f>'Budget 2026'!$D$2:$D$4</c:f>"));
    assert!(text(&edited, "docProps/app.xml").contains("<vt:lpstr>Budget 2026</vt:lpstr>"));
    // Nothing else moved.
    assert_eq!(
        changed_parts(&original, &edited),
        [
            "docProps/app.xml",
            "xl/charts/chart1.xml",
            "xl/workbook.xml",
            "xl/worksheets/sheet2.xml"
        ]
    );
    let mut again = XlsxFile::open(&edited).unwrap();
    let wb = again.view().unwrap();
    assert_eq!(input(&wb, "Summary", "B1"), "='Budget 2026'!D5");
    let e = Engine::new(&wb, TODAY);
    assert_eq!(e.value(1, 0, 1), Value::Number(421.5));
}

#[test]
fn a_failed_operation_changes_nothing() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    for bad in [
        vec![SheetOp::SetCells {
            sheet: "Nope".into(),
            cells: vec![("A1".into(), "x".into())],
        }],
        vec![SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("ZZZZ1".into(), "x".into())],
        }],
        vec![SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("A1".into(), "=WEBSERVICE(\"x\")".into())],
        }],
        vec![SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("A1".into(), "=XLOOKUP(1,2,3)".into())],
        }],
        vec![SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("A1".into(), "=[Other.xlsx]S!A1".into())],
        }],
        vec![SheetOp::SetCells {
            sheet: "Sheet1".into(),
            cells: vec![("A1".into(), "=A1".into())],
        }],
        vec![SheetOp::RenameSheet {
            from: "Sheet1".into(),
            to: "Summary".into(),
        }],
        vec![SheetOp::RenameSheet {
            from: "Sheet1".into(),
            to: "a/b".into(),
        }],
        vec![
            SheetOp::AddColumn {
                sheet: "Summary".into(),
                header: "x".into(),
                fill: ColumnFill::Formula("=A{row}".into()),
            },
            SheetOp::SetFormula {
                sheet: "Nope".into(),
                cell: "A1".into(),
                formula: "=1".into(),
            },
        ],
    ] {
        assert!(f.apply_ops(&bad, TODAY).is_err(), "{bad:?}");
    }
    assert_eq!(f.save().unwrap(), original);
}

#[test]
fn saving_the_view_back_changes_only_what_the_person_changed() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    let old = f.view().unwrap();
    let mut new = old.clone();
    let s = &mut new.sheets[0];
    s.cells
        .iter_mut()
        .find(|c| c.row == 1 && c.col == 1)
        .unwrap()
        .input = "12".into();
    s.cells
        .iter_mut()
        .find(|c| c.row == 0 && c.col == 0)
        .unwrap()
        .input = "Stationery".into();
    s.cells
        .iter_mut()
        .find(|c| c.row == 2 && c.col == 2)
        .unwrap()
        .fmt = NumFmt::Number2;
    s.cells
        .iter_mut()
        .find(|c| c.row == 3 && c.col == 0)
        .unwrap()
        .bold = true;
    s.cells.push(pikko_doc::CellEntry {
        row: 9,
        col: 0,
        input: "Note".into(),
        fmt: NumFmt::General,
        bold: true,
    });
    s.col_widths[1] = 14;
    new.sheets[1].name = "Totals".into();
    f.apply_view(&old, &new, TODAY).expect("saves the view");
    let (bytes, mut again) = reopen(&mut f);
    let got = again.view().unwrap();
    assert!(pikko_ooxml::xlsx_same(&got, &new));
    // The styles part gained styles; nothing was removed from it.
    let styles = text(&bytes, "xl/styles.xml");
    assert!(styles.contains("<cellXfs count=\"") && styles.contains("&quot;₹&quot;#,##0.00"));
    // Same file when nothing changed.
    let mut f2 = XlsxFile::open(&original).unwrap();
    f2.apply_view(&old, &old, TODAY).unwrap();
    assert_eq!(f2.save().unwrap(), original);
}

#[test]
fn a_view_change_that_cannot_be_written_is_refused() {
    let original = fixture("excel-budget.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    let old = f.view().unwrap();
    let mut new = old.clone();
    let extra = new.sheets[0].clone();
    new.sheets.push(pikko_doc::Sheet {
        name: "More".into(),
        ..extra
    });
    assert!(matches!(
        f.apply_view(&old, &new, TODAY),
        Err(OoxmlError::Unsupported(_))
    ));
    assert_eq!(f.save().unwrap(), original);
}

#[test]
fn macro_files_are_read_only() {
    let mut f = open("macro.xlsm");
    assert_eq!(f.read_only(), Some(ReadOnlyReason::Macros));
    assert_eq!(input(&f.view().unwrap(), "Sheet1", "A1"), "1");
    assert!(matches!(
        f.apply_ops(
            &[SheetOp::SetCells {
                sheet: "Sheet1".into(),
                cells: vec![("A1".into(), "2".into())]
            }],
            TODAY
        ),
        Err(OoxmlError::ReadOnly(_))
    ));
    assert!(matches!(f.save(), Err(OoxmlError::ReadOnly(_))));
}

#[test]
fn it_is_not_a_document() {
    assert!(XlsxFile::open(&fixture("word-minimal.docx")).is_err());
    assert!(XlsxFile::open(b"PK").is_err());
}

/// How many times `needle` is in the part `part` of `bytes`.
fn count_in(bytes: &[u8], part: &str, needle: &str) -> usize {
    text(bytes, part).matches(needle).count()
}

#[test]
fn a_format_in_a_file_with_no_styles_part_adds_one() {
    // Excel files may leave the styles part out; this one has none.
    let original = fixture("excel-minimal.xlsx");
    assert!(!parts(&original).contains_key("xl/styles.xml"));
    let mut f = XlsxFile::open(&original).unwrap();
    f.apply_ops(
        &[
            SheetOp::SetCells {
                sheet: "Data".into(),
                cells: vec![
                    ("D1".into(), "2026-12-25".into()),
                    ("E1".into(), "0.5".into()),
                ],
            },
            SheetOp::SetFormat {
                sheet: "Data".into(),
                cell: "D1".into(),
                fmt: Some(NumFmt::Date),
                bold: None,
            },
            SheetOp::SetFormat {
                sheet: "Data".into(),
                cell: "E1".into(),
                fmt: Some(NumFmt::Percent),
                bold: Some(true),
            },
        ],
        TODAY,
    )
    .expect("a format is added to a file with no styles part");
    let (bytes, mut again) = reopen(&mut f);

    // The formats are there when the file is opened again.
    let wb = again.view().unwrap();
    let d1 = cell(&wb, "Data", "D1").expect("D1");
    assert_eq!(d1.fmt, NumFmt::Date);
    let e1 = cell(&wb, "Data", "E1").expect("E1");
    assert_eq!(e1.fmt, NumFmt::Percent);
    assert!(e1.bold);
    let engine = Engine::new(&wb, TODAY);
    assert_eq!(engine.value(0, 0, 3), Value::Number(46381.0));
    assert_eq!(engine.value(0, 0, 4), Value::Number(0.5));
    // What was in the file is still there.
    assert_eq!(input(&wb, "Data", "A1"), "2");
    assert_eq!(input(&wb, "Data", "C1"), "=A1+B1");
    assert_eq!(engine.value(0, 0, 2), Value::Number(5.0));

    // A styles part, its relationship from the workbook and its content type; nothing else
    // changed but the sheet and the workbook (which asks for a full calculation).
    assert_eq!(
        changed_parts(&original, &bytes),
        [
            "[Content_Types].xml",
            "xl/_rels/workbook.xml.rels",
            "xl/styles.xml",
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml",
        ]
    );
    let rels = text(&bytes, "xl/_rels/workbook.xml.rels");
    assert!(rels.contains("Target=\"worksheets/sheet1.xml\""), "{rels}");
    assert_eq!(
        count_in(
            &bytes,
            "xl/_rels/workbook.xml.rels",
            "relationships/styles\""
        ),
        1,
        "{rels}"
    );
    assert!(rels.contains("Target=\"styles.xml\""), "{rels}");
    let types = text(&bytes, "[Content_Types].xml");
    assert!(
        types.contains("PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\""),
        "{types}"
    );
    assert!(
        types.contains("PartName=\"/xl/worksheets/sheet1.xml\""),
        "{types}"
    );

    // Another format later uses the same part: no second one.
    again
        .apply_ops(
            &[SheetOp::SetFormat {
                sheet: "Data".into(),
                cell: "A1".into(),
                fmt: Some(NumFmt::Number2),
                bold: None,
            }],
            TODAY,
        )
        .unwrap();
    let (bytes2, mut third) = reopen(&mut again);
    assert_eq!(
        count_in(
            &bytes2,
            "xl/_rels/workbook.xml.rels",
            "relationships/styles\""
        ),
        1
    );
    assert_eq!(
        count_in(&bytes2, "[Content_Types].xml", "/xl/styles.xml"),
        1
    );
    let wb3 = third.view().unwrap();
    assert_eq!(cell(&wb3, "Data", "A1").unwrap().fmt, NumFmt::Number2);
    assert_eq!(cell(&wb3, "Data", "D1").unwrap().fmt, NumFmt::Date);
}

#[test]
fn a_failed_operation_adds_no_styles_part() {
    let original = fixture("excel-minimal.xlsx");
    let mut f = XlsxFile::open(&original).unwrap();
    let r = f.apply_ops(
        &[
            SheetOp::SetFormat {
                sheet: "Data".into(),
                cell: "A1".into(),
                fmt: Some(NumFmt::Date),
                bold: None,
            },
            SheetOp::SetCells {
                sheet: "Nope".into(),
                cells: vec![("A1".into(), "x".into())],
            },
        ],
        TODAY,
    );
    assert!(r.is_err());
    assert_eq!(f.save().unwrap(), original);
}
