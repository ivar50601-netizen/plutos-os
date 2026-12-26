use crate::validate::{MAX_COLS, MAX_ROWS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NumFmt {
    #[default]
    General,
    Number2,
    Percent,
    Rupee,
    /// Indian digit grouping (12,34,567).
    RupeeLakh,
    Date,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellEntry {
    pub row: u32,
    pub col: u32,
    /// "12", "text", or "=SUM(A1:A3)".
    pub input: String,
    #[serde(default)]
    pub fmt: NumFmt,
    #[serde(default)]
    pub bold: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChartKind {
    Bar,
    Line,
    Pie,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub name: String,
    /// An A1 range.
    pub values: String,
    #[serde(default)]
    pub labels: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub kind: ChartKind,
    pub title: String,
    pub series: Vec<Series>,
    /// The cell its top left corner is on (row, column).
    pub anchor: (u32, u32),
    /// How many rows and columns it covers, once a person has placed it. A chart without one has
    /// the usual size, and keeps out of the way of the cells (see [`settle_charts`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
}

/// The rows and columns a chart covers until it is resized.
pub const CHART_SIZE: (u32, u32) = (9, 4);
/// The fewest and the most rows and columns a chart covers.
pub const CHART_MIN: (u32, u32) = (4, 2);
pub const CHART_MAX: (u32, u32) = (100, 40);
/// A sheet with more rows than this gets a new chart beside its cells, not under them.
const TALL_ROWS: u32 = 20;
/// The last column a chart beside the cells may end on, so that it is seen without scrolling far.
const BESIDE_COLS: u32 = 12;

/// The cells a chart covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartSpot {
    pub row: u32,
    pub col: u32,
    pub rows: u32,
    pub cols: u32,
}

impl ChartSpot {
    /// The nearest spot a chart may have: a sensible size, and all of it on the sheet.
    pub fn fitted(self) -> ChartSpot {
        let rows = self.rows.clamp(CHART_MIN.0, CHART_MAX.0);
        let cols = self.cols.clamp(CHART_MIN.1, CHART_MAX.1);
        ChartSpot {
            row: self.row.min(MAX_ROWS - rows),
            col: self.col.min(MAX_COLS - cols),
            rows,
            cols,
        }
    }

    fn overlaps(&self, o: &ChartSpot) -> bool {
        self.row < o.row + o.rows
            && o.row < self.row + self.rows
            && self.col < o.col + o.cols
            && o.col < self.col + self.cols
    }

    fn covers(&self, c: &CellEntry) -> bool {
        (self.row..self.row + self.rows).contains(&c.row)
            && (self.col..self.col + self.cols).contains(&c.col)
    }
}

impl Chart {
    /// The cells it covers.
    pub fn spot(&self) -> ChartSpot {
        let (rows, cols) = self.size.unwrap_or(CHART_SIZE);
        ChartSpot {
            row: self.anchor.0,
            col: self.anchor.1,
            rows,
            cols,
        }
        .fitted()
    }
}

/// Where a chart of the usual size goes so that it hides neither a filled cell nor another chart:
/// under the cells, or beside them when there are many rows.
pub fn free_chart_spot(cells: &[CellEntry], taken: &[ChartSpot]) -> ChartSpot {
    let filled = || cells.iter().filter(|c| !c.input.is_empty());
    let rows = filled().map(|c| c.row + 1).max().unwrap_or(0);
    let cols = filled().map(|c| c.col + 1).max().unwrap_or(0);
    let beside = rows > TALL_ROWS && cols + 1 + CHART_SIZE.1 <= BESIDE_COLS;
    let (top, left, across) = if beside {
        (1, cols + 1, 1)
    } else {
        (rows + 1, 0, 2)
    };
    let mut row = top;
    loop {
        for i in 0..across {
            let spot = ChartSpot {
                row,
                col: left + i * (CHART_SIZE.1 + 1),
                rows: CHART_SIZE.0,
                cols: CHART_SIZE.1,
            };
            // Past the last row there is no free place left: it goes at the very end.
            if row + spot.rows > MAX_ROWS || !taken.iter().any(|t| t.overlaps(&spot)) {
                return spot.fitted();
            }
        }
        row += CHART_SIZE.0 + 1;
    }
}

/// Moves the charts nobody has placed (they have no size) off filled cells and off each other.
/// Before charts sat on the grid their place was never seen: several could have the same one, and
/// cells could be filled in under them. A chart that is in nobody's way stays where it is.
pub fn settle_charts(cells: &[CellEntry], charts: &mut [Chart]) {
    let mut taken: Vec<ChartSpot> = charts
        .iter()
        .filter(|c| c.size.is_some())
        .map(Chart::spot)
        .collect();
    for ch in charts.iter_mut().filter(|c| c.size.is_none()) {
        let mut spot = ch.spot();
        let in_the_way = taken.iter().any(|t| t.overlaps(&spot))
            || cells.iter().any(|c| !c.input.is_empty() && spot.covers(c));
        if in_the_way {
            spot = free_chart_spot(cells, &taken);
        }
        ch.anchor = (spot.row, spot.col);
        taken.push(spot);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    pub name: String,
    pub col_widths: Vec<u16>,
    pub cells: Vec<CellEntry>,
    pub charts: Vec<Chart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workbook {
    pub format_version: u32,
    pub title: String,
    pub sheets: Vec<Sheet>,
}
