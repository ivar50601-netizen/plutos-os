//! Ten workbooks, each modelled on an everyday spreadsheet (all content original, CC0).

use crate::{Sample, sheet_sample};
use pikko_doc::{CellEntry, Chart, ChartKind, FORMAT_VERSION, NumFmt, Series, Sheet, Workbook};

struct B {
    cells: Vec<CellEntry>,
}

impl B {
    fn new() -> B {
        B { cells: vec![] }
    }
    fn put(&mut self, row: u32, col: u32, input: &str, fmt: NumFmt, bold: bool) {
        self.cells.push(CellEntry {
            row,
            col,
            input: input.to_string(),
            fmt,
            bold,
        });
    }
    fn t(&mut self, row: u32, col: u32, s: &str) {
        self.put(row, col, s, NumFmt::General, false);
    }
    fn head(&mut self, row: u32, names: &[&str]) {
        for (i, n) in names.iter().enumerate() {
            self.put(row, i as u32, n, NumFmt::General, true);
        }
    }
    fn n(&mut self, row: u32, col: u32, s: &str, fmt: NumFmt) {
        self.put(row, col, s, fmt, false);
    }
}

fn book(title: &str, name: &str, widths: &[u16], b: B, charts: Vec<Chart>) -> Workbook {
    Workbook {
        format_version: FORMAT_VERSION,
        title: title.to_string(),
        sheets: vec![Sheet {
            name: name.to_string(),
            col_widths: widths.to_vec(),
            cells: b.cells,
            charts,
        }],
    }
}

fn series(name: &str, values: &str, labels: &str) -> Series {
    Series {
        name: name.to_string(),
        values: values.to_string(),
        labels: Some(labels.to_string()),
    }
}

fn budget() -> Workbook {
    let mut b = B::new();
    b.head(0, &["Item", "Amount"]);
    let items = [
        ("Rent", "12000"),
        ("Groceries", "6500"),
        ("Electricity", "1450"),
        ("Water", "300"),
        ("School fees", "4200"),
        ("Transport", "1800"),
        ("Phone and internet", "999"),
        ("Savings", "5000"),
    ];
    for (i, (n, a)) in items.iter().enumerate() {
        b.t(i as u32 + 1, 0, n);
        b.n(i as u32 + 1, 1, a, NumFmt::Rupee);
    }
    b.put(9, 0, "Total", NumFmt::General, true);
    b.put(9, 1, "=SUM(B2:B9)", NumFmt::Rupee, true);
    book("Household budget", "Budget", &[24, 14], b, vec![])
}

fn lakh_crore() -> Workbook {
    let mut b = B::new();
    b.head(0, &["Region", "Sales", "Target"]);
    let rows = [
        ("North", "12345678", "15000000"),
        ("South", "23456789", "22000000"),
        ("East", "9876543", "10000000"),
        ("West", "34567890", "30000000"),
    ];
    for (i, (r, s, t)) in rows.iter().enumerate() {
        let row = i as u32 + 1;
        b.t(row, 0, r);
        b.n(row, 1, s, NumFmt::RupeeLakh);
        b.n(row, 2, t, NumFmt::RupeeLakh);
    }
    b.put(5, 0, "Total", NumFmt::General, true);
    b.put(5, 1, "=SUM(B2:B5)", NumFmt::RupeeLakh, true);
    b.put(5, 2, "=SUM(C2:C5)", NumFmt::RupeeLakh, true);
    b.t(6, 0, "Average");
    b.n(6, 1, "=AVERAGE(B2:B5)", NumFmt::RupeeLakh);
    b.t(7, 0, "Share of target");
    b.n(7, 1, "=B6/C6", NumFmt::Percent);
    book("Sales in lakh and crore", "Sales", &[18, 20, 20], b, vec![])
}

fn timetable() -> Workbook {
    let mut b = B::new();
    b.head(
        0,
        &[
            "Period",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
        ],
    );
    let subjects = [
        "Tamil", "English", "Maths", "Science", "Social", "Hindi", "Games", "Art",
    ];
    for p in 0..6u32 {
        b.t(p + 1, 0, &format!("Period {}", p + 1));
        for d in 0..5u32 {
            b.t(p + 1, d + 1, subjects[((p * 3 + d * 2) % 8) as usize]);
        }
    }
    book(
        "Class timetable",
        "Timetable",
        &[12, 12, 12, 12, 12, 12],
        b,
        vec![],
    )
}

fn marks() -> Workbook {
    let mut b = B::new();
    b.head(
        0,
        &[
            "Student", "Tamil", "English", "Maths", "Science", "Social", "Total", "Average",
            "Result",
        ],
    );
    let students = [
        ("Arun", [78, 65, 90, 82, 74]),
        ("Meena", [88, 92, 95, 90, 85]),
        ("Kavin", [45, 38, 52, 40, 48]),
        ("Divya", [67, 71, 60, 66, 70]),
        ("Rajesh", [34, 50, 41, 55, 62]),
        ("Subha", [90, 84, 79, 88, 93]),
    ];
    for (i, (name, m)) in students.iter().enumerate() {
        let r = i as u32 + 1;
        let x = r + 1;
        b.t(r, 0, name);
        for (j, v) in m.iter().enumerate() {
            b.n(r, j as u32 + 1, &v.to_string(), NumFmt::General);
        }
        b.n(r, 6, &format!("=SUM(B{x}:F{x})"), NumFmt::General);
        b.n(
            r,
            7,
            &format!("=ROUND(AVERAGE(B{x}:F{x}),1)"),
            NumFmt::Number2,
        );
        b.t(r, 8, &format!("=IF(MIN(B{x}:F{x})>=35,\"Pass\",\"Fail\")"));
    }
    b.put(8, 0, "Class average", NumFmt::General, true);
    b.n(8, 6, "=ROUND(AVERAGE(G2:G7),1)", NumFmt::Number2);
    b.t(9, 0, "Passed");
    b.t(9, 6, "=COUNTIF(I2:I7,\"Pass\")");
    book(
        "Marks sheet",
        "Marks",
        &[14, 9, 9, 9, 9, 9, 9, 10, 9],
        b,
        vec![],
    )
}

fn chart_sheet(
    title: &str,
    name: &str,
    kind: ChartKind,
    head: &[&str],
    rows: &[(&str, &str)],
    fmt: NumFmt,
) -> Workbook {
    let mut b = B::new();
    b.head(0, head);
    for (i, (l, v)) in rows.iter().enumerate() {
        b.t(i as u32 + 1, 0, l);
        b.n(i as u32 + 1, 1, v, fmt);
    }
    let last = rows.len() + 1;
    let chart = Chart {
        kind,
        title: title.to_string(),
        series: vec![series(
            head[1],
            &format!("B2:B{last}"),
            &format!("A2:A{last}"),
        )],
        anchor: (0, 3),
        size: None,
    };
    book(title, name, &[16, 14], b, vec![chart])
}

fn tamil_headers() -> Workbook {
    let mut b = B::new();
    b.head(
        0,
        &["வ.எண்", "மாணவர் பெயர்", "தமிழ்", "ஆங்கிலம்", "கணிதம்", "மொத்தம்"],
    );
    let students = [
        ("அருண்", [78, 65, 90]),
        ("மீனா", [88, 92, 95]),
        ("கவின்", [45, 58, 52]),
        ("திவ்யா", [67, 71, 60]),
        ("ராஜேஷ்", [74, 50, 81]),
        ("சுபா", [90, 84, 79]),
    ];
    for (i, (name, m)) in students.iter().enumerate() {
        let r = i as u32 + 1;
        b.n(r, 0, &r.to_string(), NumFmt::General);
        b.t(r, 1, name);
        for (j, v) in m.iter().enumerate() {
            b.n(r, j as u32 + 2, &v.to_string(), NumFmt::General);
        }
        b.n(r, 5, &format!("=SUM(C{0}:E{0})", r + 1), NumFmt::General);
    }
    book(
        "தேர்வு மதிப்பெண்கள்",
        "மதிப்பெண்",
        &[8, 18, 10, 12, 10, 10],
        b,
        vec![],
    )
}

fn log5000() -> Workbook {
    let mut b = B::new();
    b.head(0, &["Time", "Level", "Service", "Message", "Milliseconds"]);
    let levels = ["INFO", "INFO", "INFO", "WARN", "ERROR"];
    let services = ["billing", "orders", "search", "login"];
    let messages = [
        "request completed",
        "slow response",
        "cache miss",
        "retry scheduled",
        "connection reset",
        "payment accepted",
    ];
    let mut seed: u32 = 12345;
    let mut next = move || {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        (seed >> 16) & 0x7fff
    };
    for i in 0..5000u32 {
        let r = i + 1;
        let secs = i * 7;
        b.t(
            r,
            0,
            &format!(
                "2026-01-15 {:02}:{:02}:{:02}",
                (secs / 3600) % 24,
                (secs / 60) % 60,
                secs % 60
            ),
        );
        b.t(r, 1, levels[(next() % 5) as usize]);
        b.t(r, 2, services[(next() % 4) as usize]);
        b.t(r, 3, messages[(next() % 6) as usize]);
        b.n(r, 4, &(next() % 900 + 10).to_string(), NumFmt::General);
    }
    book("Service log", "Log", &[22, 8, 12, 24, 14], b, vec![])
}

fn mixed() -> Workbook {
    let mut b = B::new();
    b.head(0, &["Kind", "Value"]);
    let rows: [(&str, &str, NumFmt); 7] = [
        ("General", "1234.5", NumFmt::General),
        ("Two decimals", "1234.5", NumFmt::Number2),
        ("Percent", "0.125", NumFmt::Percent),
        ("Rupee", "1234567.5", NumFmt::Rupee),
        ("Rupee, lakh grouping", "1234567.5", NumFmt::RupeeLakh),
        ("Date", "46037", NumFmt::Date),
        ("Today", "=TODAY()", NumFmt::Date),
    ];
    for (i, (l, v, f)) in rows.iter().enumerate() {
        b.t(i as u32 + 1, 0, l);
        b.n(i as u32 + 1, 1, v, *f);
    }
    b.t(9, 0, "Name and place");
    b.t(9, 1, "=CONCAT(\"Asha\",\" \",\"Rao\")");
    b.t(10, 0, "Length of the name");
    b.t(10, 1, "=LEN(B10)");
    b.t(11, 0, "First three letters");
    b.t(11, 1, "=LEFT(B10,3)");
    b.t(12, 0, "Last three letters");
    b.t(12, 1, "=RIGHT(B10,3)");
    b.t(13, 0, "Absolute value");
    b.t(13, 1, "=ABS(-42)");
    book("Mixed formats", "Formats", &[26, 18], b, vec![])
}

pub fn all() -> Vec<Sample> {
    vec![
        sheet_sample(1, budget()),
        sheet_sample(2, lakh_crore()),
        sheet_sample(3, timetable()),
        sheet_sample(4, marks()),
        sheet_sample(
            5,
            chart_sheet(
                "Quarterly sales",
                "Sales",
                ChartKind::Bar,
                &["Quarter", "Sales"],
                &[("Q1", "120"), ("Q2", "150"), ("Q3", "90"), ("Q4", "180")],
                NumFmt::General,
            ),
        ),
        sheet_sample(
            6,
            chart_sheet(
                "Monthly rainfall",
                "Rain",
                ChartKind::Line,
                &["Month", "Millimetres"],
                &[
                    ("Jun", "60"),
                    ("Jul", "85"),
                    ("Aug", "110"),
                    ("Sep", "95"),
                    ("Oct", "140"),
                    ("Nov", "120"),
                ],
                NumFmt::General,
            ),
        ),
        sheet_sample(
            7,
            chart_sheet(
                "Where the money goes",
                "Spending",
                ChartKind::Pie,
                &["Area", "Share"],
                &[
                    ("Food", "0.35"),
                    ("Rent", "0.30"),
                    ("Travel", "0.15"),
                    ("School", "0.12"),
                    ("Other", "0.08"),
                ],
                NumFmt::Percent,
            ),
        ),
        sheet_sample(8, tamil_headers()),
        sheet_sample(9, log5000()),
        sheet_sample(10, mixed()),
    ]
}
