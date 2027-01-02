//! Numbers typed as text (environment variables) are checked before use.

use pikko_agent::prefs;

#[test]
fn a_typed_cap_is_a_finite_number_from_0_to_1000() {
    for (text, want) in [
        ("abc", None),
        ("", None),
        ("nan", None),
        ("NaN", None),
        ("inf", None),
        ("-1", None),
        ("1001", None),
        ("1e9", None),
        ("0", Some(0.0)),
        ("20", Some(20.0)),
        (" 7.5 ", Some(7.5)),
        ("1000", Some(1000.0)),
    ] {
        assert_eq!(prefs::parse_cap(text), want, "{text:?}");
    }
}

#[test]
fn a_typed_fallback_price_is_a_finite_number_of_0_or_more() {
    for (text, want) in [
        ("abc", None),
        ("nan", None),
        ("inf", None),
        ("-0.1", None),
        ("0", Some(0.0)),
        ("0.00001", Some(0.00001)),
    ] {
        assert_eq!(prefs::parse_fallback_price(text), want, "{text:?}");
    }
}
