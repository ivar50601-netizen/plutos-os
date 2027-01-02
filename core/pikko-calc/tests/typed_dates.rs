//! A date typed with the day and month in some order (5/1/2026) is read the way the
//! person's region writes dates, and kept as yyyy-mm-dd, which reads the same everywhere.
use pikko_calc::*;
use pikko_doc::{Sheet, Workbook};

use DateOrder::{DayFirst, MonthFirst};

fn iso(input: &str, order: DateOrder) -> Option<String> {
    typed_date_as_iso(input, order)
}

#[test]
fn the_region_decides_which_comes_first() {
    for day_first in [
        "en_IN.UTF-8",
        "ta_IN.UTF-8",
        "en_GB.UTF-8",
        "de_DE.UTF-8",
        "fr_FR",
        "en_AU.UTF-8",
        "pt_BR.UTF-8@euro",
    ] {
        assert_eq!(date_order_for_locale(day_first), DayFirst, "{day_first}");
    }
    // The United States and the few places that write dates its way, and the C locale
    // (whose own date order is month first), as Sheets always read dates before.
    for month_first in [
        "en_US.UTF-8",
        "es_US",
        "en_PH.UTF-8",
        "C",
        "C.UTF-8",
        "POSIX",
        "",
    ] {
        assert_eq!(
            date_order_for_locale(month_first),
            MonthFirst,
            "{month_first}"
        );
    }
}

#[test]
fn an_ambiguous_date_follows_the_region() {
    assert_eq!(iso("5/1/2026", DayFirst).as_deref(), Some("2026-01-05"));
    assert_eq!(iso("5/1/2026", MonthFirst).as_deref(), Some("2026-05-01"));
    assert_eq!(iso("05/01/2026", DayFirst).as_deref(), Some("2026-01-05"));
    assert_eq!(iso("5-1-2026", DayFirst).as_deref(), Some("2026-01-05"));
    assert_eq!(iso("5.1.2026", DayFirst).as_deref(), Some("2026-01-05"));
}

#[test]
fn a_version_or_section_number_is_not_a_date() {
    // 1.2.10 is as often a version or a section as a date. With full stops, only a date
    // with a four-digit year, in a region that writes the day first, is read as a date.
    for order in [DayFirst, MonthFirst] {
        for input in [
            "1.2.10", "1.2.26", "10.0.99", "1.2.3", "2.0.1", "12.25.26", "25.12.26",
        ] {
            assert_eq!(iso(input, order), None, "{input:?} {order:?}");
        }
    }
    // A region that writes the month first does not write dates with full stops.
    assert_eq!(iso("5.1.2026", MonthFirst), None);
    assert_eq!(iso("12.25.2026", MonthFirst), None);
    assert_eq!(iso("25.12.2026", MonthFirst), None);
}

#[test]
fn a_dotted_date_with_a_four_digit_year_is_a_date_where_the_day_comes_first() {
    assert_eq!(iso("25.12.2026", DayFirst).as_deref(), Some("2026-12-25"));
    assert_eq!(iso("5.1.2026", DayFirst).as_deref(), Some("2026-01-05"));
    assert_eq!(iso("05.01.2026", DayFirst).as_deref(), Some("2026-01-05"));
    // The one real reading, as with slashes.
    assert_eq!(iso("1.25.2026", DayFirst).as_deref(), Some("2026-01-25"));
}

#[test]
fn a_date_with_only_one_reading_is_that_date_in_every_region() {
    for order in [DayFirst, MonthFirst] {
        assert_eq!(iso("25/1/2026", order).as_deref(), Some("2026-01-25"));
        assert_eq!(iso("1/25/2026", order).as_deref(), Some("2026-01-25"));
        assert_eq!(iso("25/12/2026", order).as_deref(), Some("2026-12-25"));
        assert_eq!(iso("12/25/2026", order).as_deref(), Some("2026-12-25"));
    }
}

#[test]
fn a_two_digit_year_is_read_as_spreadsheets_read_it() {
    // 00-29 is 2000-2029 and 30-99 is 1930-1999, as the engine and Excel read it.
    assert_eq!(iso("12/25/26", MonthFirst).as_deref(), Some("2026-12-25"));
    assert_eq!(iso("25/12/26", DayFirst).as_deref(), Some("2026-12-25"));
    assert_eq!(iso("5/1/26", DayFirst).as_deref(), Some("2026-01-05"));
    assert_eq!(iso("5/1/29", DayFirst).as_deref(), Some("2029-01-05"));
    assert_eq!(iso("5/1/30", DayFirst).as_deref(), Some("1930-01-05"));
    assert_eq!(iso("5/1/99", DayFirst).as_deref(), Some("1999-01-05"));
}

#[test]
fn what_is_not_a_day_and_month_is_left_as_typed() {
    for order in [DayFirst, MonthFirst] {
        for input in [
            "2026-12-25", // already year first: it reads the same everywhere
            "2026/1/5",
            "1-2",
            "1/2",
            "25/13/2026",
            "31/2/2026",
            "29/2/2026",
            "0/1/2026",
            "5/0/2026",
            "5/1/226",
            "5/1/02026",
            "123/1/2026",
            " 5/1/2026",
            "5/1/2026 ",
            "5/1-2026",
            "'5/1/2026",
            "=5/1/2026",
            "+5/1/2026",
            "5/1/2026/7",
            "a/b/cdef",
            "1,000",
            "",
        ] {
            assert_eq!(iso(input, order), None, "{input:?} {order:?}");
        }
    }
    assert_eq!(iso("29/2/2024", DayFirst).as_deref(), Some("2024-02-29"));
}

fn one_sheet() -> Workbook {
    Workbook {
        format_version: pikko_doc::FORMAT_VERSION,
        title: "T".into(),
        sheets: vec![Sheet {
            name: "Sheet1".into(),
            col_widths: vec![],
            cells: vec![],
            charts: vec![],
        }],
    }
}

#[test]
fn the_kept_date_is_the_day_the_person_meant() {
    let mut e = Engine::new(&one_sheet(), 0);
    let kept = iso("5/1/2026", DayFirst).unwrap();
    e.set(0, 0, 0, &kept).unwrap();
    // 46027 is 5 January 2026; 46143 (1 May) is what the engine reads in 5/1/2026 by itself.
    assert_eq!(e.value(0, 0, 0), Value::Number(46027.0));
    assert_eq!(e.shown(0, 0, 0, pikko_doc::NumFmt::Date), "2026-01-05");
    // Typed again, what the cell shows is the same day.
    let shown = e.shown(0, 0, 0, pikko_doc::NumFmt::Date);
    e.set(0, 1, 0, &shown).unwrap();
    assert_eq!(e.value(0, 1, 0), Value::Number(46027.0));
}

#[test]
fn the_engine_keeps_text_with_full_stops_as_typed() {
    // The engine would read 1.2.10 as 2 January 2010 by itself. Which of these are dates is
    // decided before (typed_date_as_iso, which keeps a date as yyyy-mm-dd), never by it.
    let mut e = Engine::new(&one_sheet(), 0);
    for (col, input) in ["1.2.10", "1.2.26", "1.2.2026", "25.12.2026", "10.0.99"]
        .into_iter()
        .enumerate()
    {
        e.set(0, 0, col as u32, input).unwrap();
        assert_eq!(
            e.value(0, 0, col as u32),
            Value::Text(input.into()),
            "{input}"
        );
        assert_eq!(e.shown(0, 0, col as u32, pikko_doc::NumFmt::General), input);
    }
    // A number with one full stop is still a number, and a person's own ' still makes text.
    e.set(0, 1, 0, "1.25").unwrap();
    assert_eq!(e.value(0, 1, 0), Value::Number(1.25));
    e.set(0, 1, 1, "'42").unwrap();
    assert_eq!(e.value(0, 1, 1), Value::Text("42".into()));
    // Typed over with a number, the cell is a number again.
    e.set(0, 0, 0, "7").unwrap();
    assert_eq!(e.value(0, 0, 0), Value::Number(7.0));
    // A saved workbook that holds one opens with it as text too.
    let mut wb = one_sheet();
    wb.sheets[0].cells.push(pikko_doc::CellEntry {
        row: 0,
        col: 0,
        input: "1.2.10".into(),
        fmt: pikko_doc::NumFmt::General,
        bold: false,
    });
    let e = Engine::new(&wb, 0);
    assert_eq!(e.value(0, 0, 0), Value::Text("1.2.10".into()));
}
