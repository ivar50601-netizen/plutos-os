//! The command bar's calculator: arithmetic, percentages, units, days until
//! a date and times in other places. Anything else is not a calculation
//! (`None`), so it never shows a Calculator result. No currency until
//! agentd publishes rates (ruling).

use chrono::{DateTime, Local, TimeZone};
use pikko_shell_core::calc::evaluate;

/// 30 November 2026, midday here.
fn now() -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap()
}

fn calc(input: &str) -> Option<String> {
    evaluate(input, now())
}

#[test]
fn arithmetic_follows_precedence() {
    assert_eq!(calc("2+3*4").as_deref(), Some("14"));
    assert_eq!(calc("(2 + 3) * 4").as_deref(), Some("20"));
    assert_eq!(calc("10 / 4").as_deref(), Some("2.5"));
    assert_eq!(calc("2^10").as_deref(), Some("1024"));
    assert_eq!(calc("-3 + 5").as_deref(), Some("2"));
    assert_eq!(calc("7 × 6").as_deref(), Some("42"));
    assert_eq!(calc("1/3").as_deref(), Some("0.3333333333"));
}

#[test]
fn very_small_answers_are_never_zero() {
    // Ten decimals would round these to 0, a wrong answer: they switch to
    // scientific form, as very large ones do.
    assert_eq!(calc("0.00001*0.000001").as_deref(), Some("1e-11"));
    assert_eq!(calc("-0.00001*0.000001").as_deref(), Some("-1e-11"));
    assert_eq!(calc("1/3000000000").as_deref(), Some("3.333333333e-10"));
    // A unit answer that two decimals would round to 0 gets more of them.
    assert_eq!(calc("1 m in km").as_deref(), Some("0.001 km"));
    assert_eq!(calc("1 mm in km").as_deref(), Some("0.000001 km"));
    assert_eq!(calc("0.1 mm in km").as_deref(), Some("1e-7 km"));
    // Small numbers that fit stay as they were, and 0 is still 0.
    assert_eq!(calc("0.001*0.001").as_deref(), Some("0.000001"));
    assert_eq!(calc("5 - 5").as_deref(), Some("0"));
}

#[test]
fn rounding_noise_near_zero_is_zero() {
    // Binary fractions leave a trace of the order of 1e-17 where the sum is
    // 0: that is noise, not a small answer.
    assert_eq!(calc("0.1+0.2-0.3").as_deref(), Some("0"));
    assert_eq!(calc("0.3-0.1-0.2").as_deref(), Some("0"));
    assert_eq!(calc("1.1-1-0.1").as_deref(), Some("0"));
    // Real small answers stay.
    assert_eq!(calc("4 mm in km").as_deref(), Some("0.000004 km"));
    assert_eq!(calc("0.0000001-0.00000005").as_deref(), Some("5e-8"));
    assert_eq!(calc("1.000001-1").as_deref(), Some("0.000001"));
}

#[test]
fn whole_and_long_sums_stay_exact() {
    // Whole numbers an f64 holds exactly are added exactly.
    assert_eq!(
        calc("1000000000000000-1").as_deref(),
        Some("999999999999999")
    );
    assert_eq!(
        calc("1000000000000001-1000000000000000").as_deref(),
        Some("1")
    );
    // The decimals that were typed are kept, past 15 digits of the larger one.
    assert_eq!(
        calc("1234567890.123456-1234567890").as_deref(),
        Some("0.123456")
    );
    // And the noise still goes.
    assert_eq!(calc("0.1+0.2-0.3").as_deref(), Some("0"));
}

#[test]
fn percentages() {
    assert_eq!(calc("15% of 2400").as_deref(), Some("360"));
    assert_eq!(calc("12.5 % of 80").as_deref(), Some("10"));
    assert_eq!(calc("50%*8").as_deref(), Some("4"));
}

#[test]
fn units_convert_with_two_decimals() {
    assert_eq!(calc("5 km in miles").as_deref(), Some("3.11 miles"));
    assert_eq!(calc("100 f in c").as_deref(), Some("37.78 °C"));
    assert_eq!(calc("0 c to f").as_deref(), Some("32 °F"));
    assert_eq!(calc("1 mile in km").as_deref(), Some("1.61 km"));
    assert_eq!(calc("2 kg in lb").as_deref(), Some("4.41 lb"));
    assert_eq!(calc("1500 mb in gb").as_deref(), Some("1.5 GB"));
    assert_eq!(calc("1 gib in mib").as_deref(), Some("1024 MiB"));
    assert_eq!(calc("1 foot in inches").as_deref(), Some("12 inches"));
    assert_eq!(calc("12 inches in feet").as_deref(), Some("1 foot"));
    // Different kinds of unit don't convert.
    assert_eq!(calc("5 km in kg"), None);
}

#[test]
fn days_until_a_date() {
    assert_eq!(calc("days until 14 Jan").as_deref(), Some("45 days"));
    assert_eq!(calc("days until Jan 14").as_deref(), Some("45 days"));
    assert_eq!(calc("days until 1 Dec").as_deref(), Some("1 day"));
    assert_eq!(
        calc("days until 25 December 2027").as_deref(),
        Some("390 days")
    );
    assert_eq!(calc("days until 2026-12-25").as_deref(), Some("25 days"));
    assert_eq!(calc("days until 30 Nov").as_deref(), Some("Today"));
    assert_eq!(calc("days until 31 Feb"), None);
}

#[test]
fn a_time_in_another_place() {
    assert_eq!(calc("10 am IST in London").as_deref(), Some("4:30 am GMT"));
    assert_eq!(
        calc("10:30 pm london in tokyo").as_deref(),
        Some("7:30 am JST tomorrow")
    );
    assert_eq!(
        calc("9am new york in chennai").as_deref(),
        Some("7:30 pm IST")
    );
    assert_eq!(calc("10 am IST in Atlantis"), None);
}

#[test]
fn anything_else_is_not_a_calculation() {
    for input in [
        "rm -rf /",
        "",
        "Test",
        "firefox",
        "5",
        "2 +",
        "1/0",
        "5 usd in inr",
        "$(reboot)",
        "9999999999^9999",
    ] {
        assert_eq!(calc(input), None, "{input:?}");
    }
}
