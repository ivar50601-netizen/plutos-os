use chrono::NaiveDate;
use pikko_syscore::formats::*;

fn now() -> chrono::NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 11, 30)
        .unwrap()
        .and_hms_opt(14, 5, 0)
        .unwrap()
}

#[test]
fn indian_grouping() {
    assert_eq!(group_number(1234567, Grouping::Indian), "12,34,567");
    assert_eq!(group_number(1234567, Grouping::Western), "1,234,567");
    assert_eq!(group_number(999, Grouping::Indian), "999");
    assert_eq!(group_number(1000, Grouping::Indian), "1,000");
    assert_eq!(group_number(-123456, Grouping::Indian), "-1,23,456");
}

#[test]
fn samples_en_in_exact() {
    let s = samples("en_IN", now());
    assert_eq!(s.number, "12,34,567.50");
    assert_eq!(s.money, "₹12,34,567.50");
    assert_eq!(s.date, "30/11/2026");
    assert_eq!(s.time, "14:05");
    let s = samples("en_US", now());
    assert_eq!(s.number, "1,234,567.50");
    assert_eq!(s.money, "$1,234,567.50");
    assert_eq!(s.date, "11/30/2026");
    assert_eq!(s.time, "2:05 PM");
}

#[test]
fn unknown_region_falls_back() {
    assert_eq!(samples("", now()), samples("en_US", now()));
    assert_eq!(samples("C", now()), samples("en_US", now()));
    assert_eq!(samples("POSIX", now()), samples("en_US", now()));
    assert_eq!(samples("ta_IN.UTF-8", now()), samples("en_IN", now()));
    // A country Settings knows nothing else about still writes the day first, as Sheets reads it.
    let s = samples("xx_YY", now());
    assert_eq!(s.date, "30/11/2026");
    assert_eq!(
        (s.number, s.money, s.time),
        (
            "1,234,567.50".into(),
            "$1,234,567.50".into(),
            "2:05 PM".into()
        )
    );
}

#[test]
fn day_first_countries_show_the_day_first() {
    for region in [
        "de_DE.UTF-8",
        "fr_FR.UTF-8",
        "es_MX",
        "ar_AE.UTF-8",
        "en_GB",
        "en_IN",
    ] {
        assert_eq!(samples(region, now()).date, "30/11/2026", "{region}");
    }
    for region in ["en_US.UTF-8", "en_PH", "es_PR", "en_US@euro", "C.UTF-8"] {
        assert_eq!(samples(region, now()).date, "11/30/2026", "{region}");
    }
    assert_eq!(samples("en_GB", now()).time, "14:05");
}

/// Settings shows dates in the order Sheets reads them: the same countries write the month
/// first in both (the list is kept twice so Settings doesn't build the spreadsheet engine).
#[test]
fn the_date_order_is_the_one_sheets_reads() {
    let letters = || (b'A'..=b'Z').map(char::from);
    let mut regions: Vec<String> = ["", "C", "POSIX", "C.UTF-8", "en", "en_US@euro", "de-DE"]
        .map(String::from)
        .into();
    for a in letters() {
        for b in letters() {
            regions.push(format!("xx_{a}{b}.UTF-8"));
        }
    }
    for region in regions {
        let sheets = pikko_calc::date_order_for_locale(&region);
        let month_first = sheets == pikko_calc::DateOrder::MonthFirst;
        assert_eq!(writes_month_first(&region), month_first, "{region:?}");
    }
}
