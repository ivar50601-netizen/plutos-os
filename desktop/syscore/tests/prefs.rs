use pikko_syscore::prefs::*;

fn s(v: &str) -> PrefValue {
    PrefValue::Str(v.to_string())
}

#[test]
fn every_key_has_a_spec_and_defaults_validate() {
    let mut seen = std::collections::HashSet::new();
    for k in PrefKey::ALL {
        let sp = k.spec();
        assert!(!sp.schema.is_empty() && !sp.key.is_empty());
        assert!(seen.insert((sp.schema, sp.key)), "duplicate {:?}", k);
        match k.default_value() {
            Some(d) => assert_eq!(validate(k, &d), Ok(()), "{k:?} default"),
            None => assert_eq!(k, PrefKey::WallpaperPhoto),
        }
    }
    assert_eq!(seen.len(), PrefKey::ALL.len());
    for k in KEYS_OWNED_ELSEWHERE {
        assert!(PrefKey::ALL.contains(k));
    }
}

#[test]
fn wrong_type_rejected() {
    assert_eq!(
        validate(PrefKey::TextScale, &PrefValue::Bool(true)),
        Err(PrefError::WrongType)
    );
    assert_eq!(
        validate(PrefKey::TextScale, &PrefValue::Double(1.0)),
        Ok(())
    );
    assert_eq!(
        validate(PrefKey::TextScale, &PrefValue::Double(f64::NAN)),
        Err(PrefError::OutOfRange)
    );
}

#[test]
fn enum_outside_choices_rejected() {
    assert_eq!(
        validate(PrefKey::DockPosition, &s("top")),
        Err(PrefError::NotAChoice)
    );
    assert_eq!(validate(PrefKey::DockPosition, &s("left")), Ok(()));
}

#[test]
fn int_out_of_range_rejected() {
    assert_eq!(
        validate(PrefKey::SleepAcMinutes, &PrefValue::Int(121)),
        Err(PrefError::OutOfRange)
    );
    assert_eq!(
        validate(PrefKey::SleepAcMinutes, &PrefValue::Int(120)),
        Ok(())
    );
    assert_eq!(
        validate(PrefKey::SleepAcMinutes, &PrefValue::Int(-1)),
        Err(PrefError::OutOfRange)
    );
}

#[test]
fn name_with_slash_rejected() {
    assert_eq!(
        validate(PrefKey::WallpaperPhoto, &s("../x.png")),
        Err(PrefError::BadName)
    );
    assert_eq!(validate(PrefKey::WallpaperPhoto, &s("x.png")), Ok(()));
    assert_eq!(
        validate(PrefKey::WallpaperPhoto, &s("")),
        Err(PrefError::BadName)
    );
    assert_eq!(
        validate(PrefKey::WallpaperPhoto, &s("a\u{7}b")),
        Err(PrefError::BadName)
    );
    assert_eq!(
        validate(PrefKey::WallpaperPhoto, &s(&"a".repeat(81))),
        Err(PrefError::BadName)
    );
}

#[test]
fn bundled_wallpaper_is_exactly_the_four_names() {
    assert_eq!(BUNDLED_WALLPAPERS, ["sunrise", "dawn", "night", "monsoon"]);
    assert_eq!(validate(PrefKey::BundledWallpaper, &s("night")), Ok(()));
    assert!(validate(PrefKey::BundledWallpaper, &s("../x")).is_err());
    assert!(validate(PrefKey::BundledWallpaper, &s("Night")).is_err());
}

#[test]
fn idle_keys_are_seconds_not_minutes() {
    for k in [
        PrefKey::ScreenOffBattery,
        PrefKey::ScreenOffPower,
        PrefKey::LockAfterOff,
    ] {
        assert_eq!(validate(k, &PrefValue::Int(300)), Ok(()));
        assert_eq!(validate(k, &PrefValue::Int(0)), Ok(()));
        assert_eq!(validate(k, &PrefValue::Int(7200)), Ok(()));
        assert_eq!(
            validate(k, &PrefValue::Int(7201)),
            Err(PrefError::OutOfRange)
        );
    }
}

#[test]
fn time_must_be_hh_mm() {
    for bad in ["25:00", "7:5", "07:60", "0700", "07:0a", "07:000", ""] {
        assert_eq!(
            validate(PrefKey::QuietFrom, &s(bad)),
            Err(PrefError::BadTime),
            "{bad}"
        );
    }
    for good in ["00:00", "07:05", "23:59"] {
        assert_eq!(validate(PrefKey::NightLightTo, &s(good)), Ok(()), "{good}");
    }
}

#[test]
fn no_key_is_a_path_or_command() {
    for k in PrefKey::ALL {
        if k.spec().ty == PrefType::Name {
            assert!(
                validate(k, &s("/etc/passwd")).is_err(),
                "{k:?} accepted a path"
            );
            assert!(validate(k, &s("a/b")).is_err(), "{k:?} accepted a slash");
        }
    }
    // Fonts have spaces ("Inter 11"); the rule is no slash and no control characters.
    assert_eq!(
        validate(PrefKey::FontName, &s("Noto Sans Tamil 11")),
        Ok(())
    );
}

#[test]
fn the_dock_hides_itself_unless_told_not_to() {
    assert_eq!(
        PrefKey::DockAutohide.default_value(),
        Some(PrefValue::Bool(true))
    );
}

/// GNOME 50 keeps `reduced-motion` as a choice of two words; the page still
/// says yes or no. No other key has words.
#[test]
fn reduce_motion_is_kept_as_gnomes_words() {
    assert_eq!(
        PrefKey::ReduceMotion.stored_words(),
        Some(("reduce", "no-preference"))
    );
    assert_eq!(PrefKey::ReduceMotion.spec().ty, PrefType::Bool);
    for k in PrefKey::ALL {
        if k != PrefKey::ReduceMotion {
            assert_eq!(k.stored_words(), None, "{k:?}");
        }
    }
}
