use pikko_agent::{Policy, Tier};

#[test]
fn defaults_match_spec() {
    let p = Policy::defaults();
    assert_eq!(p.tier_for("audio.volume"), Tier::JustDoesIt);
    assert_eq!(p.tier_for("display.brightness"), Tier::JustDoesIt);
    assert_eq!(p.tier_for("network.wifi.connect"), Tier::JustDoesIt);
    assert_eq!(p.tier_for("storage.delete"), Tier::AsksFirst);
    assert_eq!(p.tier_for("apps.install"), Tier::AsksFirst);
    assert_eq!(p.tier_for("online.send"), Tier::AsksFirst);
    assert_eq!(p.tier_for("auth.password"), Tier::UserOnly);
}

#[test]
fn unknown_action_is_asks_first() {
    assert_eq!(Policy::defaults().tier_for("x.y"), Tier::AsksFirst);
}

#[test]
fn user_only_cannot_be_changed() {
    let mut p = Policy::defaults();
    assert!(p.set("auth.password", Tier::JustDoesIt).is_err());
    assert!(p.set("storage.delete", Tier::UserOnly).is_err());
}

#[test]
fn user_override_round_trips_through_toml() {
    let mut p = Policy::defaults();
    p.set("display.brightness", Tier::AsksFirst).unwrap();
    assert_eq!(
        Policy::from_toml(&p.to_toml())
            .unwrap()
            .tier_for("display.brightness"),
        Tier::AsksFirst
    );
}

#[test]
fn storage_delete_can_never_just_do_it() {
    let mut p = Policy::defaults();
    p.set("storage.delete", Tier::JustDoesIt).unwrap();
    assert_eq!(p.tier_for("storage.delete"), Tier::AsksFirst);
    p.set("storage.*", Tier::JustDoesIt).unwrap();
    assert_eq!(p.tier_for("storage.delete"), Tier::AsksFirst);
    assert_eq!(p.tier_for("storage.purge"), Tier::AsksFirst);
    assert_eq!(p.tier_for("apps.install"), Tier::AsksFirst);
}

#[test]
fn a_file_that_runs_at_sign_in_can_never_just_do_it() {
    let mut p = Policy::defaults();
    // It isn't a setting of its own, so it can't be set on its own...
    assert!(p.set("files.startup", Tier::JustDoesIt).is_err());
    assert_eq!(p.tier_for("files.startup"), Tier::AsksFirst);
    // ...and letting all of files "just do it" still leaves it asking first.
    p.set("files.*", Tier::JustDoesIt).unwrap();
    assert_eq!(p.tier_for("files.startup"), Tier::AsksFirst);
    // And a request to let it "just do it" is told that it always asks.
    assert!(pikko_agent::tier::always_asks("files.startup"));
    assert!(pikko_agent::tier::always_asks("files.*"));
}

#[test]
fn wildcard_override_never_beats_a_more_specific_default() {
    let mut p = Policy::defaults();
    p.set("storage.*", Tier::Off).unwrap();
    assert_eq!(p.tier_for("storage.delete"), Tier::AsksFirst);
    p.set("display.*", Tier::Off).unwrap();
    // Same specificity as the default, so the user's choice wins.
    assert_eq!(p.tier_for("display.brightness"), Tier::Off);
    p.set("audio.*", Tier::AsksFirst).unwrap();
    assert_eq!(p.tier_for("audio.volume"), Tier::AsksFirst);
}

#[test]
fn a_bad_entry_does_not_reset_the_other_settings() {
    let text = r#"
[tiers]
"auth.password" = "just_does_it"
"audio.volume" = "off"
"display.brightness" = "user_only"
"printers.*" = "asks_first"
"#;
    let p = Policy::from_toml(text).unwrap();
    assert_eq!(p.tier_for("auth.password"), Tier::UserOnly);
    assert_eq!(p.tier_for("audio.volume"), Tier::Off);
    assert_eq!(p.tier_for("display.brightness"), Tier::JustDoesIt);
    assert_eq!(p.tier_for("printers.add"), Tier::AsksFirst);
}

#[test]
fn unknown_tier_words_are_skipped_too() {
    let p = Policy::from_toml(
        "[tiers]\n\"audio.volume\" = \"sometimes\"\n\"display.brightness\" = \"off\"\n",
    )
    .unwrap();
    assert_eq!(p.tier_for("audio.volume"), Tier::JustDoesIt);
    assert_eq!(p.tier_for("display.brightness"), Tier::Off);
}

mod damaged_settings_file {
    use pikko_agent::tier::{Policy, Tier, load_policy, save_policy};

    fn with_off_volume() -> Policy {
        let mut p = Policy::defaults();
        p.set("audio.volume", Tier::Off).unwrap();
        p
    }

    #[test]
    fn broken_file_falls_back_to_last_saved_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        save_policy(&path, &with_off_volume()).unwrap();
        save_policy(&path, &with_off_volume()).unwrap(); // second save leaves a .bak of the first
        std::fs::write(&path, "tiers = { \"audio.volume\" = ").unwrap(); // half-written by a power cut
        let (p, notice) = load_policy(&path);
        assert_eq!(
            p.tier_for("audio.volume"),
            Tier::Off,
            "the user's Off must survive"
        );
        assert!(notice.unwrap().contains("last saved"));
    }

    #[test]
    fn broken_file_without_backup_asks_before_everything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        std::fs::write(&path, "not [valid toml").unwrap();
        let (p, notice) = load_policy(&path);
        assert_eq!(p.tier_for("audio.volume"), Tier::AsksFirst);
        assert_eq!(p.tier_for("display.brightness"), Tier::AsksFirst);
        assert!(notice.unwrap().contains("ask before"));
        assert!(
            dir.path().join("policy.toml.broken").exists(),
            "the damaged file is kept for inspection"
        );
    }

    #[test]
    fn missing_file_uses_defaults_quietly() {
        let dir = tempfile::tempdir().unwrap();
        let (p, notice) = load_policy(&dir.path().join("policy.toml"));
        assert_eq!(p.tier_for("audio.volume"), Tier::JustDoesIt);
        assert!(notice.is_none());
    }

    #[test]
    fn save_is_atomic_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        save_policy(&path, &with_off_volume()).unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        assert_eq!(load_policy(&path).0.tier_for("audio.volume"), Tier::Off);
    }
}

mod safe_mode {
    use pikko_agent::tier::{Tier, load_policy, save_policy};

    #[test]
    fn an_unreadable_file_is_treated_as_damaged_not_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x80]).unwrap(); // not valid UTF-8
        let (p, notice) = load_policy(&path);
        assert_eq!(p.tier_for("audio.volume"), Tier::AsksFirst);
        assert!(notice.is_some());
        assert!(dir.path().join("policy.toml.broken").exists());
    }

    #[test]
    fn safe_mode_survives_set_tier_and_restarts_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        std::fs::write(&path, "not [valid").unwrap();
        let (mut p, _) = load_policy(&path);
        assert!(p.is_safe_mode());
        // An ordinary change does not leave safe mode.
        p.set("audio.volume", Tier::JustDoesIt).unwrap();
        p.set("display.brightness", Tier::JustDoesIt).unwrap();
        assert_eq!(p.tier_for("audio.volume"), Tier::AsksFirst);
        save_policy(&path, &p).unwrap();
        // Not even after a restart, and not when the broken file is gone.
        let (again, _) = load_policy(&path);
        assert_eq!(again.tier_for("audio.volume"), Tier::AsksFirst);
        // Even the first restart after detection (no new save) keeps it.
        std::fs::write(&path, "not [valid").unwrap();
        let _ = load_policy(&path);
        let (third, _) = load_policy(&path);
        assert!(third.is_safe_mode());
        // Only the user's confirmation clears it.
        let mut p = again;
        p.clear_safe_mode();
        assert_eq!(p.tier_for("audio.volume"), Tier::JustDoesIt);
        save_policy(&path, &p).unwrap();
        assert!(!load_policy(&path).0.is_safe_mode());
    }
}

mod action_names {
    use async_trait::async_trait;
    use pikko_agent::executor::Executor;
    use pikko_agent::tool::{ActionPlan, Outcome, Registry, Tool, ToolError};
    use pikko_agent::undo::FallbackUndo;
    use pikko_agent::{Policy, PolicyError, Tier};
    use serde_json::{Value, json};

    fn refused(name: &str, suggestion: Option<&str>) -> String {
        match suggestion {
            Some(s) => format!(
                "I don't know an action called \"{name}\", so I didn't save it. Did you mean \"{s}\"?"
            ),
            None => format!(
                "I don't know an action called \"{name}\", so I didn't save it. \"pikko tiers\" lists the names I know."
            ),
        }
    }

    #[test]
    fn a_misspelled_name_is_refused_with_the_closest_name() {
        let mut p = Policy::defaults();
        let err = p.set("dispaly.brightness", Tier::Off).unwrap_err();
        assert!(matches!(err, PolicyError::Unknown { .. }), "{err:?}");
        assert_eq!(
            err.to_string(),
            refused("dispaly.brightness", Some("display.brightness"))
        );
        assert_eq!(
            p.set("files.delte", Tier::Off).unwrap_err().to_string(),
            refused("files.delte", Some("files.delete"))
        );
        assert_eq!(
            p.set("dispaly.*", Tier::Off).unwrap_err().to_string(),
            refused("dispaly.*", Some("display.*"))
        );
        // Nothing was saved.
        assert!(!p.to_toml().contains("dispaly"));
        assert!(!p.to_toml().contains("delte"));
    }

    #[test]
    fn a_name_like_nothing_known_is_refused_without_a_guess() {
        let mut p = Policy::defaults();
        for name in ["zzzz", "x.y", "*", "", ".*"] {
            assert_eq!(
                p.set(name, Tier::Off).unwrap_err().to_string(),
                refused(name, None),
                "{name}"
            );
        }
        // A family named without its ".*" is a near miss, not a name.
        for name in ["display", "display."] {
            assert_eq!(
                p.set(name, Tier::Off).unwrap_err().to_string(),
                refused(name, Some("display.*")),
                "{name}"
            );
        }
    }

    #[test]
    fn known_names_and_wildcards_keep_working() {
        let mut p = Policy::defaults();
        for name in [
            "display.*",
            "display.brightness",
            "audio.volume",
            "media.play",
            "network.wifi.connect",
            "network.wifi.*",
            "network.*",
            "storage.*",
            "screen.*",
            "files.find",
            "clock.*",
            "music.play_mix",
        ] {
            p.set(name, Tier::AsksFirst)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        assert_eq!(p.tier_for("display.brightness"), Tier::AsksFirst);
    }

    #[test]
    fn a_user_only_name_still_says_it_can_never_change() {
        let mut p = Policy::defaults();
        assert!(matches!(
            p.set("auth.password", Tier::Off),
            Err(PolicyError::UserOnly(_))
        ));
    }

    #[test]
    fn an_old_file_with_an_unknown_name_still_loads() {
        let text = "[tiers]\n\"dispaly.brightness\" = \"off\"\n\"audio.volume\" = \"off\"\n";
        let mut p = Policy::from_toml(text).unwrap();
        assert_eq!(p.tier_for("audio.volume"), Tier::Off);
        // The saved entry is kept, shown, and can still be changed.
        assert!(p.to_toml().contains("dispaly.brightness"));
        assert!(p.listing().iter().any(|(n, _)| n == "dispaly.brightness"));
        p.set("dispaly.brightness", Tier::AsksFirst).unwrap();
    }

    struct Named(&'static str, &'static str);

    #[async_trait]
    impl Tool for Named {
        fn name(&self) -> &'static str {
            self.0
        }
        fn action(&self) -> &'static str {
            self.1
        }
        fn schema(&self) -> Value {
            json!({"type": "object"})
        }
        async fn plan(&self, _: &Value) -> Result<ActionPlan, ToolError> {
            Err(ToolError::Failed("not used".into()))
        }
        async fn apply(&self, _: &ActionPlan, _: &Value) -> Result<Outcome, ToolError> {
            Err(ToolError::Failed("not used".into()))
        }
    }

    fn executor() -> Executor {
        let mut reg = Registry::new();
        reg.register(Box::new(Named(
            "display.set_brightness",
            "display.brightness",
        )));
        reg.register(Box::new(Named("notes.save", "notes.save")));
        Executor::new(
            Policy::defaults(),
            reg,
            Box::new(FallbackUndo::new("/tmp/pikko-tier-names".into())),
        )
    }

    #[test]
    fn set_tier_knows_the_registered_actions() {
        let e = executor();
        // A registered action outside the built-in list is accepted.
        e.set_tier("notes.save", Tier::Off).unwrap();
        assert_eq!(
            e.set_tier("notes.svae", Tier::Off).unwrap_err().to_string(),
            refused("notes.svae", Some("notes.save"))
        );
        // A slip inside a known family is caught when a real action is that close.
        assert_eq!(
            e.set_tier("display.brigthness", Tier::Off)
                .unwrap_err()
                .to_string(),
            refused("display.brigthness", Some("display.brightness"))
        );
        assert_eq!(
            e.set_tier("dispaly.brightness", Tier::Off)
                .unwrap_err()
                .to_string(),
            refused("dispaly.brightness", Some("display.brightness"))
        );
        let saved = e.set_tier("display.brightness", Tier::Off).unwrap();
        assert!(saved.contains("display.brightness"));
        assert!(!saved.contains("brigthness"));
    }
}
