//! A cell that uses the result of a formula Plutos cannot calculate is an error too, not a number
//! worked out as if that cell were empty.
use pikko_calc::*;
use pikko_doc::{CellEntry, NumFmt, Sheet, Workbook};

const TODAY: i32 = 20_787;

fn book(cells: &[(u32, u32, &str)]) -> Workbook {
    Workbook {
        format_version: pikko_doc::FORMAT_VERSION,
        title: "T".into(),
        sheets: vec![Sheet {
            name: "Sheet1".into(),
            col_widths: vec![],
            cells: cells
                .iter()
                .map(|(r, c, i)| CellEntry {
                    row: *r,
                    col: *c,
                    input: (*i).into(),
                    fmt: NumFmt::General,
                    bold: false,
                })
                .collect(),
            charts: vec![],
        }],
    }
}

#[test]
fn cells_that_use_an_unsupported_formula_are_errors_too() {
    // D1:D2 hold 10 and 20; A1 is MEDIAN (not supported), and B1, C1, E1 use it.
    let e = Engine::new(
        &book(&[
            (0, 3, "10"),
            (1, 3, "20"),
            (0, 0, "=MEDIAN(D1:D2)"),
            (0, 1, "=IF(A1>5,\"over\",\"under\")"),
            (0, 2, "=A1*2"),
            (0, 4, "=SUM(A1:A3)"),
            (0, 5, "=D1+D2"),
        ]),
        TODAY,
    );
    assert_eq!(e.value(0, 0, 0), Value::Error("#NAME?"));
    for (col, what) in [(1, "IF"), (2, "A1*2"), (4, "SUM")] {
        assert!(
            matches!(e.value(0, 0, col), Value::Error(_)),
            "{what}: {:?}",
            e.value(0, 0, col)
        );
        assert!(!e.shown(0, 0, col, NumFmt::General).is_empty());
    }
    // Cells that do not use it are as they were.
    assert_eq!(e.value(0, 0, 5), Value::Number(30.0));
}

#[test]
fn an_unsupported_formula_no_longer_in_the_way_once_the_cell_is_replaced() {
    let mut e = Engine::new(&book(&[(0, 0, "=MEDIAN(1,2)"), (0, 1, "=A1*2")]), TODAY);
    assert!(matches!(e.value(0, 0, 1), Value::Error(_)));
    e.set(0, 0, 0, "4").unwrap();
    assert_eq!(e.value(0, 0, 0), Value::Number(4.0));
    assert_eq!(e.value(0, 0, 1), Value::Number(8.0));
}

#[test]
fn a_refused_cycle_on_an_unsupported_cell_leaves_its_dependents_errors() {
    // A1 cannot be calculated, B1 uses it; typing =B1 into A1 is a cycle and is refused.
    let mut e = Engine::new(&book(&[(0, 0, "=MEDIAN(1,2)"), (0, 1, "=A1*2")]), TODAY);
    assert!(matches!(e.value(0, 0, 1), Value::Error(_)));
    assert!(matches!(e.set(0, 0, 0, "=B1"), Err(CalcError::Cycle)));
    assert_eq!(e.value(0, 0, 0), Value::Error("#NAME?"));
    assert!(
        matches!(e.value(0, 0, 1), Value::Error(_)),
        "B1 went back to a number: {:?}",
        e.value(0, 0, 1)
    );
}
