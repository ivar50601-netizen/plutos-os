use std::path::Path;

use pikko_agent::prefs::{self, PrefError, Prefs};
use pikko_ipc::{AiPref, Formality, Tone};

#[test]
fn defaults_are_window_sort_on_show_how_off() {
    let p = Prefs::default();
    assert!(p.window_sort);
    assert!(!p.show_me_how);
    assert_eq!(p.tone, Tone::Brief);
    assert_eq!(p.formality, Formality::Friendly);
    assert_eq!(p.assistant_name, "Plutos");
    assert!(p.cloud_folders.is_empty());
}

#[test]
fn bad_model_id_refused() {
    let mut p = Prefs::default();
    for bad in ["", "has space", "semi;colon", "new\nline", &"a".repeat(81)] {
        assert!(
            matches!(
                prefs::apply(&mut p, AiPref::CloudModel(bad.into())),
                Err(PrefError::BadModel)
            ),
            "{bad:?}"
        );
    }
    // A router alias picks the model per request, so it is refused too.
    assert!(matches!(
        prefs::apply(&mut p, AiPref::CloudModel("openrouter/auto".into())),
        Err(PrefError::BadModel)
    ));
    prefs::apply(&mut p, AiPref::CloudModel("mistralai/mistral-small".into())).unwrap();
    assert_eq!(p.cloud_model, "mistralai/mistral-small");
    prefs::apply(
        &mut p,
        AiPref::CloudModel("anthropic/claude-3.5:beta".into()),
    )
    .unwrap();
}

#[test]
fn cap_and_name_are_checked() {
    let mut p = Prefs::default();
    for bad in [-1.0, 1000.5, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            prefs::apply(&mut p, AiPref::SpendCapUsd(bad)),
            Err(PrefError::BadCap)
        ));
    }
    prefs::apply(&mut p, AiPref::SpendCapUsd(0.0)).unwrap();
    prefs::apply(&mut p, AiPref::SpendCapUsd(1000.0)).unwrap();
    assert_eq!(p.spend_cap_usd, 1000.0);
    for bad in ["", "   ", "x\u{7}y", "a\u{202e}b", &"n".repeat(25)] {
        assert!(
            matches!(
                prefs::apply(&mut p, AiPref::AssistantName(bad.into())),
                Err(PrefError::BadName)
            ),
            "{bad:?}"
        );
    }
    prefs::apply(&mut p, AiPref::AssistantName("தமிழ்".into())).unwrap();
    assert_eq!(p.assistant_name, "தமிழ்");
    prefs::apply(&mut p, AiPref::AssistantName(" Ravi ".into())).unwrap();
    assert_eq!(p.assistant_name, "Ravi");
}

#[test]
fn folder_must_exist_and_be_absolute() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    std::fs::write(&file, "x").unwrap();
    let mut p = Prefs::default();
    let s = |p: &Path| p.to_str().unwrap().to_string();
    assert!(matches!(
        prefs::apply(&mut p, AiPref::CloudFolderAdd("relative/dir".into())),
        Err(PrefError::BadFolder)
    ));
    assert!(matches!(
        prefs::apply(&mut p, AiPref::CloudFolderAdd(s(&dir.path().join("nope")))),
        Err(PrefError::BadFolder)
    ));
    assert!(matches!(
        prefs::apply(&mut p, AiPref::CloudFolderAdd(s(&file))),
        Err(PrefError::BadFolder)
    ));
    prefs::apply(&mut p, AiPref::CloudFolderAdd(s(dir.path()))).unwrap();
    prefs::apply(&mut p, AiPref::CloudFolderAdd(s(dir.path()))).unwrap();
    assert_eq!(p.cloud_folders.len(), 1, "no duplicates");
    prefs::apply(&mut p, AiPref::CloudFolderRemove(s(dir.path()))).unwrap();
    assert!(p.cloud_folders.is_empty());
}

#[test]
fn style_line_brief_says_short() {
    let mut p = Prefs::default();
    let line = prefs::style_line(&p);
    assert!(line.contains("Keep answers short."), "{line}");
    assert!(line.contains("Be friendly and plain."), "{line}");
    assert!(line.contains("Your name is Plutos."), "{line}");
    p.tone = Tone::Chatty;
    p.formality = Formality::Formal;
    p.assistant_name = "Ravi".into();
    let line = prefs::style_line(&p);
    assert!(!line.contains("Keep answers short."), "{line}");
    assert!(line.contains("Your name is Ravi."), "{line}");
    assert!(line.contains("Be polite and formal."), "{line}");
}

#[test]
fn cloud_may_read_only_listed_folders() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let docs = dir.path().join("Docs");
    std::fs::create_dir(&docs).unwrap();
    std::fs::write(docs.join("a.txt"), "x").unwrap();
    std::fs::write(other.path().join("b.txt"), "x").unwrap();
    let mut p = Prefs::default();
    assert!(
        !prefs::cloud_may_read(&p, &docs.join("a.txt")),
        "nothing listed, nothing readable"
    );
    prefs::apply(
        &mut p,
        AiPref::CloudFolderAdd(docs.to_str().unwrap().into()),
    )
    .unwrap();
    assert!(prefs::cloud_may_read(&p, &docs.join("a.txt")));
    assert!(prefs::cloud_may_read(&p, &docs));
    assert!(!prefs::cloud_may_read(&p, &other.path().join("b.txt")));
    // A sibling that only shares a name prefix, and a dot-dot escape.
    let sib = dir.path().join("Docs2");
    std::fs::create_dir(&sib).unwrap();
    assert!(!prefs::cloud_may_read(&p, &sib));
    assert!(!prefs::cloud_may_read(&p, &docs.join("../Docs2")));
    assert!(!prefs::cloud_may_read(&p, Path::new("relative.txt")));
}

#[cfg(unix)]
#[test]
fn symlink_out_of_a_listed_folder_is_not_readable() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "x").unwrap();
    let docs = dir.path().join("Docs");
    std::fs::create_dir(&docs).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), docs.join("link.txt")).unwrap();
    let mut p = Prefs::default();
    prefs::apply(
        &mut p,
        AiPref::CloudFolderAdd(docs.to_str().unwrap().into()),
    )
    .unwrap();
    assert!(!prefs::cloud_may_read(&p, &docs.join("link.txt")));
}

#[test]
fn prefs_save_and_load_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sub/prefs.toml");
    let p = Prefs {
        tone: Tone::Chatty,
        show_me_how: true,
        assistant_name: "Ravi".into(),
        ..Prefs::default()
    };
    p.save(&file).unwrap();
    let (back, note) = Prefs::load(&file);
    assert_eq!(back, p);
    assert!(note.is_none());
    let (missing, note) = Prefs::load(&dir.path().join("none.toml"));
    assert_eq!(missing, Prefs::default());
    assert!(note.is_none(), "a missing file is normal");
}

#[test]
fn prefs_file_corrupt_falls_back_to_defaults_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prefs.toml");
    std::fs::write(&file, "this is [not toml ===").unwrap();
    let (p, note) = Prefs::load(&file);
    assert_eq!(p, Prefs::default());
    let note = note.expect("says so");
    assert!(!note.is_empty());
}

#[test]
fn a_damaged_file_is_kept_beside_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.toml");
    let damaged = dir.path().join("prefs.toml.damaged");
    let text = "tone = \"chatty\"\nspend_cap_usd = = 7\n";
    std::fs::write(&path, text).unwrap();
    let (p, note) = Prefs::load(&path);
    assert_eq!(p, Prefs::default());
    let note = note.unwrap();
    assert!(note.contains(damaged.to_str().unwrap()), "{note}");
    assert_eq!(std::fs::read_to_string(&damaged).unwrap(), text);
    // The next change in Settings replaces the file, and the copy stays.
    p.save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&damaged).unwrap(), text);
    let (again, note) = Prefs::load(&path);
    assert_eq!(again, p);
    assert_eq!(note, None);
}

#[test]
fn a_missing_or_good_file_makes_no_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.toml");
    let (p, note) = Prefs::load(&path);
    assert_eq!((p, note), (Prefs::default(), None));
    assert!(!dir.path().join("prefs.toml.damaged").exists());
    std::fs::write(&path, "tone = \"chatty\"\n").unwrap();
    let (_, note) = Prefs::load(&path);
    assert_eq!(note, None);
    assert!(!dir.path().join("prefs.toml.damaged").exists());
}

fn load_text(text: &str) -> (Prefs, Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.toml");
    std::fs::write(&path, text).unwrap();
    Prefs::load(&path)
}

#[test]
fn loading_puts_back_a_cap_that_apply_would_refuse() {
    for bad in ["50000.0", "-3.0", "inf", "nan"] {
        let (p, note) = load_text(&format!("spend_cap_usd = {bad}\ntone = \"chatty\"\n"));
        assert_eq!(p.spend_cap_usd, 5.0, "{bad}");
        assert_eq!(p.tone, Tone::Chatty, "the rest of the file is kept: {bad}");
        assert!(note.unwrap().contains("the monthly limit"), "{bad}");
    }
}

#[test]
fn loading_puts_back_a_bad_model_id() {
    for bad in ["bad id!", "", "semi;colon"] {
        let (p, note) = load_text(&format!("cloud_model = \"{bad}\"\n"));
        assert_eq!(p.cloud_model, Prefs::default().cloud_model, "{bad:?}");
        assert!(note.unwrap().contains("the model"), "{bad:?}");
    }
}

#[test]
fn loading_puts_back_a_name_over_the_limit() {
    let (p, note) = load_text(&format!("assistant_name = \"{}\"\n", "n".repeat(25)));
    assert_eq!(p.assistant_name, "Plutos");
    assert!(note.unwrap().contains("the assistant's name"));
    // A name that apply would take (it trims) is taken.
    let (p, note) = load_text("assistant_name = \" Ravi \"\n");
    assert_eq!(p.assistant_name, "Ravi");
    assert_eq!(note, None);
}

#[test]
fn loading_drops_a_relative_folder_and_keeps_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().to_str().unwrap();
    let (p, note) = load_text(&format!("cloud_folders = [\"relative/dir\", \"{good}\"]\n"));
    assert_eq!(p.cloud_folders, vec![good.to_string()]);
    assert!(note.unwrap().contains("a folder"));
}

#[test]
fn loading_a_good_file_says_nothing() {
    let (p, note) = load_text("spend_cap_usd = 20.0\ncloud_model = \"mistralai/mistral-small\"\n");
    assert_eq!(p.spend_cap_usd, 20.0);
    assert_eq!(p.cloud_model, "mistralai/mistral-small");
    assert_eq!(note, None);
}

#[test]
fn loading_names_every_choice_it_put_back() {
    let (_, note) = load_text("spend_cap_usd = 50000.0\ncloud_model = \"bad id!\"\n");
    let note = note.unwrap();
    assert!(
        note.contains("the model") && note.contains("the monthly limit"),
        "{note}"
    );
}
