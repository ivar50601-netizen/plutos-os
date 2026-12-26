//! Where charts sit on the grid: files from before charts had a size open unchanged, and no
//! chart opens over filled cells or over another one.
use pikko_doc::{
    Body, CellEntry, Chart, ChartKind, ChartSpot, Container, FORMAT_VERSION, Kind, NumFmt, Series,
    Sheet, Workbook, free_chart_spot, load, save, settle_charts,
};
use std::collections::BTreeMap;

fn cell(row: u32, col: u32, input: &str) -> CellEntry {
    CellEntry {
        row,
        col,
        input: input.into(),
        fmt: NumFmt::General,
        bold: false,
    }
}

/// `rows` rows of `cols` filled columns.
fn filled(rows: u32, cols: u32) -> Vec<CellEntry> {
    (0..rows)
        .flat_map(|r| (0..cols).map(move |c| cell(r, c, "1")))
        .collect()
}

fn chart(anchor: (u32, u32), size: Option<(u32, u32)>) -> Chart {
    Chart {
        kind: ChartKind::Bar,
        title: "Loaves".into(),
        series: vec![Series {
            name: "Loaves".into(),
            values: "B1:B3".into(),
            labels: None,
        }],
        anchor,
        size,
    }
}

fn apart(charts: &[Chart]) -> bool {
    let spots: Vec<ChartSpot> = charts.iter().map(Chart::spot).collect();
    spots.iter().enumerate().all(|(i, a)| {
        spots[i + 1..].iter().all(|b| {
            a.row + a.rows <= b.row
                || b.row + b.rows <= a.row
                || a.col + a.cols <= b.col
                || b.col + b.cols <= a.col
        })
    })
}

#[test]
fn a_chart_without_a_size_reads_and_writes_as_before() {
    let old = r#"{"kind":"Bar","title":"T","series":[{"name":"S","values":"A1:A3","labels":null}],"anchor":[4,0]}"#;
    let c: Chart = serde_json::from_str(old).unwrap();
    assert_eq!(c.size, None);
    assert_eq!(serde_json::to_string(&c).unwrap(), old);
}

#[test]
fn a_size_is_kept_in_the_file() {
    let c = Container {
        kind: Kind::Sheet,
        body: Body::Sheet(Workbook {
            format_version: FORMAT_VERSION,
            title: "".into(),
            sheets: vec![Sheet {
                name: "Sheet1".into(),
                col_widths: vec![],
                cells: filled(3, 2),
                charts: vec![chart((1, 5), Some((12, 6))), chart((20, 0), None)],
            }],
        }),
        assets: BTreeMap::new(),
    };
    assert_eq!(load(&save(&c).unwrap()).unwrap(), c);
}

#[test]
fn a_chart_in_nobodys_way_stays() {
    let mut charts = vec![chart((0, 3), None), chart((4, 8), Some((5, 3)))];
    let before = charts.clone();
    settle_charts(&filled(4, 2), &mut charts);
    assert_eq!(charts, before);
}

#[test]
fn charts_with_one_place_are_put_apart() {
    // The side panel gave every chart made from the same cells the same place.
    let mut charts = vec![chart((5, 0), None); 50];
    settle_charts(&filled(4, 2), &mut charts);
    assert_eq!(charts[0].anchor, (5, 0));
    assert!(apart(&charts));
    let settled = charts.clone();
    settle_charts(&filled(4, 2), &mut charts);
    assert_eq!(charts, settled, "settled once, they stay");
}

#[test]
fn a_chart_over_filled_cells_moves_only_when_nobody_placed_it() {
    let cells = filled(12, 2);
    let mut charts = vec![chart((5, 0), None), chart((0, 0), Some((9, 4)))];
    settle_charts(&cells, &mut charts);
    assert_eq!(charts[0].anchor, (13, 0), "under the cells");
    assert_eq!(charts[1].anchor, (0, 0), "a person put it there");
    // A cell that is only formatted is not in the way.
    let mut one = vec![chart((5, 0), None)];
    settle_charts(&[cell(6, 0, "")], &mut one);
    assert_eq!(one[0].anchor, (5, 0));
}

#[test]
fn a_new_chart_goes_under_the_cells_or_beside_many_rows() {
    let at = |cells: &[CellEntry], taken: &[ChartSpot]| {
        let s = free_chart_spot(cells, taken);
        (s.row, s.col)
    };
    assert_eq!(at(&[], &[]), (1, 0));
    let first = free_chart_spot(&filled(4, 3), &[]);
    assert_eq!((first.row, first.col), (5, 0));
    assert_eq!(at(&filled(4, 3), &[first]), (5, 5));
    assert_eq!(at(&filled(500, 3), &[]), (1, 4));
    assert_eq!(at(&filled(500, 11), &[]), (501, 0), "too wide to be beside");
    // Nothing is free past the last row.
    assert_eq!(at(&[cell(1_048_575, 20, "1")], &[]), (1_048_567, 0));
}

#[test]
fn an_impossible_place_or_size_becomes_the_nearest_one() {
    let s = chart((u32::MAX, u32::MAX), Some((0, u32::MAX))).spot();
    assert_eq!(
        s,
        ChartSpot {
            row: 1_048_572,
            col: 16_344,
            rows: 4,
            cols: 40
        }
    );
}
