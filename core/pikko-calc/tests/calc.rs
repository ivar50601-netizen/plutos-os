use pikko_calc::*;
use pikko_doc::{CellEntry, NumFmt, Sheet, Workbook};

// 2026-11-30 is 20_787 days after 1970-01-01.
const TODAY: i32 = 20_787;

fn wb(cells: &[(u32, u32, &str)]) -> Workbook {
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

fn num(v: Value) -> f64 {
    match v {
        Value::Number(n) => n,
        other => panic!("expected a number, got {other:?}"),
    }
}

#[test]
fn sum_average_if_vlookup_sumif_values() {
    // Column A = 1..4 (rows 0..3), column B = 10, 20, 30, 40.
    let mut cells: Vec<(u32, u32, String)> = vec![];
    for i in 0..4u32 {
        cells.push((i, 0, (i + 1).to_string()));
        cells.push((i, 1, ((i + 1) * 10).to_string()));
    }
    let owned: Vec<(u32, u32, &str)> = cells.iter().map(|(r, c, s)| (*r, *c, s.as_str())).collect();
    let mut e = Engine::new(&wb(&owned), TODAY);
    let put = |e: &mut Engine, r: u32, f: &str| e.set(0, r, 3, f).unwrap();
    put(&mut e, 0, "=SUM(A1:A4)");
    put(&mut e, 1, "=AVERAGE(B1:B4)");
    put(&mut e, 2, "=IF(A1>0,\"yes\",\"no\")");
    put(&mut e, 3, "=VLOOKUP(3,A1:B4,2,FALSE)");
    put(&mut e, 4, "=SUMIF(A1:A4,\">2\",B1:B4)");
    put(&mut e, 5, "=COUNTIF(A1:A4,\">=2\")");
    assert_eq!(num(e.value(0, 0, 3)), 10.0);
    assert_eq!(num(e.value(0, 1, 3)), 25.0);
    assert_eq!(e.value(0, 2, 3), Value::Text("yes".into()));
    assert_eq!(num(e.value(0, 3, 3)), 30.0);
    assert_eq!(num(e.value(0, 4, 3)), 70.0);
    assert_eq!(num(e.value(0, 5, 3)), 3.0);
    // Values given in the workbook are evaluated at load.
    let e2 = Engine::new(&wb(&[(0, 0, "2"), (0, 1, "=A1*3")]), TODAY);
    assert_eq!(num(e2.value(0, 0, 1)), 6.0);
}

#[test]
fn editing_a_cell_returns_every_dependent() {
    let mut e = Engine::new(&wb(&[(0, 0, "1"), (0, 1, "=A1*2"), (0, 2, "=B1+1")]), TODAY);
    assert_eq!(num(e.value(0, 0, 2)), 3.0);
    let changed = e.set(0, 0, 0, "5").unwrap();
    let at = |r, c| {
        changed
            .iter()
            .find(|x| x.sheet == 0 && x.row == r && x.col == c)
    };
    assert!(at(0, 0).is_some(), "A1 itself");
    assert_eq!(at(0, 1).unwrap().value, Value::Number(10.0));
    assert_eq!(at(0, 2).unwrap().value, Value::Number(11.0));
    assert_eq!(at(0, 2).unwrap().shown, "11");
    assert_eq!(changed.len(), 3);
}

#[test]
fn cycle_is_an_error_not_a_hang() {
    let mut e = Engine::new(&wb(&[(0, 0, "1"), (0, 1, "=A1+1")]), TODAY);
    let r = e.set(0, 0, 0, "=B1+1");
    assert_eq!(r, Err(CalcError::Cycle));
    // The refused edit leaves the sheet as it was.
    assert_eq!(num(e.value(0, 0, 0)), 1.0);
    assert_eq!(num(e.value(0, 0, 1)), 2.0);
    // A self reference is a cycle too.
    assert_eq!(e.set(0, 3, 3, "=D4"), Err(CalcError::Cycle));
}

#[test]
fn unsupported_function_is_unsupported() {
    let mut e = Engine::new(&wb(&[]), TODAY);
    assert_eq!(
        e.set(0, 0, 0, "=FOO(1)"),
        Err(CalcError::Unsupported("FOO".into()))
    );
    assert!(matches!(
        e.set(0, 0, 0, "=INDIRECT(\"A1\")"),
        Err(CalcError::BadFormula(_))
    ));
    assert_eq!(e.value(0, 0, 0), Value::Empty);
    assert_eq!(SUPPORTED, pikko_doc::ALLOWED_FUNCTIONS);
    assert!(std::ptr::eq(SUPPORTED, pikko_doc::ALLOWED_FUNCTIONS));
}

#[test]
fn rupee_lakh_grouping() {
    let e = Engine::new(
        &wb(&[(0, 0, "1234567.5"), (0, 1, "-1234567.5"), (0, 2, "12")]),
        TODAY,
    );
    assert_eq!(e.shown(0, 0, 0, NumFmt::RupeeLakh), "₹12,34,567.50");
    assert_eq!(e.shown(0, 0, 0, NumFmt::Rupee), "₹1,234,567.50");
    assert_eq!(e.shown(0, 0, 1, NumFmt::RupeeLakh), "-₹12,34,567.50");
    assert_eq!(e.shown(0, 0, 2, NumFmt::RupeeLakh), "₹12.00");
    assert_eq!(e.shown(0, 0, 0, NumFmt::Number2), "1234567.50");
    assert_eq!(e.shown(0, 0, 2, NumFmt::Percent), "1200.00%");
    assert_eq!(e.shown(0, 0, 2, NumFmt::General), "12");
}

#[test]
fn percent_keeps_sign_for_small_negatives() {
    let e = Engine::new(
        &wb(&[
            (0, 0, "-0.004"),
            (0, 1, "-0.001"),
            (0, 2, "-0.00004"),
            (0, 3, "0.004"),
        ]),
        TODAY,
    );
    assert_eq!(e.shown(0, 0, 0, NumFmt::Percent), "-0.40%");
    assert_eq!(e.shown(0, 0, 1, NumFmt::Percent), "-0.10%");
    // -0.004% is below the two decimals shown, so the sign goes with it.
    assert_eq!(e.shown(0, 0, 2, NumFmt::Percent), "0.00%");
    assert_eq!(e.shown(0, 0, 3, NumFmt::Percent), "0.40%");
}

#[test]
fn division_by_zero_is_error_value() {
    let e = Engine::new(&wb(&[(0, 0, "=1/0"), (0, 1, "=A1+1")]), TODAY);
    assert_eq!(e.value(0, 0, 0), Value::Error("#DIV/0!"));
    assert_eq!(e.value(0, 0, 1), Value::Error("#DIV/0!"));
    assert_eq!(e.shown(0, 0, 0, NumFmt::Rupee), "#DIV/0!");
}

#[test]
fn tamil_text_cells_concat_without_mangling() {
    let mut e = Engine::new(&wb(&[(0, 0, "அ")]), TODAY);
    e.set(0, 1, 0, "=CONCAT(\"வணக்கம்\",\" \",A1)").unwrap();
    assert_eq!(e.value(0, 1, 0), Value::Text("வணக்கம் அ".into()));
    assert_eq!(e.value(0, 0, 0), Value::Text("அ".into()));
    e.set(0, 2, 0, "=LEN(\"வணக்கம்\")").unwrap();
    assert_eq!(num(e.value(0, 2, 0)), "வணக்கம்".chars().count() as f64);
}

#[test]
fn every_allowed_function_evaluates() {
    let sample = |name: &str| -> String {
        match name {
            "SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNT" | "COUNTA" => format!("={name}(A1:A3)"),
            "IF" => "=IF(TRUE,1,2)".into(),
            "AND" | "OR" => format!("={name}(TRUE,FALSE)"),
            "ROUND" => "=ROUND(2.567,1)".into(),
            "ABS" => "=ABS(-3)".into(),
            "VLOOKUP" => "=VLOOKUP(2,A1:B3,2,FALSE)".into(),
            "SUMIF" => "=SUMIF(A1:A3,\">1\",B1:B3)".into(),
            "COUNTIF" => "=COUNTIF(A1:A3,\">1\")".into(),
            "CONCAT" => "=CONCAT(\"a\",\"b\")".into(),
            "LEFT" | "RIGHT" => format!("={name}(\"abc\",2)"),
            "LEN" => "=LEN(\"abc\")".into(),
            "TODAY" => "=TODAY()".into(),
            other => panic!("no sample formula for {other}"),
        }
    };
    let mut e = Engine::new(
        &wb(&[
            (0, 0, "1"),
            (1, 0, "2"),
            (2, 0, "3"),
            (0, 1, "10"),
            (1, 1, "20"),
            (2, 1, "30"),
        ]),
        TODAY,
    );
    for (i, name) in SUPPORTED.iter().enumerate() {
        let f = sample(name);
        let r = e.set(0, 10 + i as u32, 5, &f);
        assert!(r.is_ok(), "{name}: {r:?}");
        let v = e.value(0, 10 + i as u32, 5);
        assert!(
            !matches!(v, Value::Error(_) | Value::Empty),
            "{name} gave {v:?}"
        );
    }
}

#[test]
fn today_uses_the_injected_date() {
    let w = wb(&[
        (0, 0, "=TODAY()"),
        (0, 1, "=today()+1"),
        (0, 2, "=\"TODAY()\""),
    ]);
    let a = Engine::new(&w, TODAY);
    let b = Engine::new(&w, TODAY);
    assert_eq!(a.value(0, 0, 0), b.value(0, 0, 0));
    // Excel serial: days since 1899-12-30 = unix days + 25569.
    assert_eq!(num(a.value(0, 0, 0)), (TODAY + 25_569) as f64);
    assert_eq!(num(a.value(0, 0, 1)), (TODAY + 25_570) as f64);
    // Text that only looks like TODAY() is left alone.
    assert_eq!(a.value(0, 0, 2), Value::Text("TODAY()".into()));
    let c = Engine::new(&w, TODAY + 1);
    assert_ne!(a.value(0, 0, 0), c.value(0, 0, 0));
    assert_eq!(num(c.value(0, 0, 0)), (TODAY + 1 + 25_569) as f64);
    assert_eq!(a.shown(0, 0, 0, NumFmt::Date), "2026-11-30");
}

#[test]
fn ten_thousand_cells_stay_under_twenty_megabytes() {
    fn rss_kb() -> u64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
    }
    let mut cells: Vec<(u32, u32, String)> = vec![];
    for r in 0..2000u32 {
        cells.push((r, 0, r.to_string()));
        cells.push((r, 1, "7".into()));
        cells.push((r, 2, format!("=A{}*B{}", r + 1, r + 1)));
        cells.push((r, 3, format!("=SUM(A1:A{})", r + 1)));
        cells.push((r, 4, "word".into()));
    }
    let owned: Vec<(u32, u32, &str)> = cells.iter().map(|(r, c, s)| (*r, *c, s.as_str())).collect();
    let w = wb(&owned);
    let before = rss_kb();
    let e = Engine::new(&w, TODAY);
    let after = rss_kb();
    assert_eq!(num(e.value(0, 1999, 3)), (0..2000u32).sum::<u32>() as f64);
    eprintln!(
        "rss before {before} kB, after {after} kB, delta {} kB",
        after.saturating_sub(before)
    );
    assert!(after < 20 * 1024, "process resident set {after} kB");
}

#[test]
fn two_decimals_round_halves_up_like_round() {
    let e = Engine::new(
        &wb(&[
            (0, 0, "1.005"),
            (0, 1, "2.675"),
            (0, 2, "0.125"),
            (0, 3, "-1.005"),
        ]),
        TODAY,
    );
    // ROUND(1.005,2) gives 1.01 in the sheet; the two-decimal format must agree.
    assert_eq!(e.shown(0, 0, 0, NumFmt::Number2), "1.01");
    assert_eq!(e.shown(0, 0, 1, NumFmt::Number2), "2.68");
    assert_eq!(e.shown(0, 0, 2, NumFmt::Number2), "0.13");
    assert_eq!(e.shown(0, 0, 3, NumFmt::Number2), "-1.01");
}
