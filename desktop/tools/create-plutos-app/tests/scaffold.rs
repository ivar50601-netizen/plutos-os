//! create-plutos-app on a copy of the repository: what it makes passes
//! apps-gen once its two rights lines are added (and not before), what it
//! refuses leaves everything as it was, and it never writes a rights line.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use create_plutos_app::{Known, cli};
use pikko_apps_gen::Grants;
use pikko_ipc::{app_rights, pap_rights};
use plutos_app::manifest::Manifest;

fn known() -> Known<'static> {
    Known {
        builtin: pap_rights::BUILTIN_APPS,
        namespaces: app_rights::APP_NAMESPACES,
        legacy_commands: &pikko_app_bridge::LEGACY_COMMANDS,
    }
}

fn real_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What the tool and apps-gen read, copied out of the real repository.
fn real_copy() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let real = real_root();
    for part in [
        "desktop/apps",
        "desktop/apps-registry",
        "desktop/app-host/Cargo.toml",
        "desktop/session/data/labwc/rc.xml",
        "desktop/ui/src/gen/apps/AppNs.ts",
        "desktop/ui/src/gen/apps/AppCall.ts",
        "desktop/Cargo.lock",
    ] {
        copy_tree(&real.join(part), &dir.path().join(part));
    }
    dir
}

fn copy_tree(from: &Path, to: &Path) {
    if from.is_dir() {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            copy_tree(&entry.path(), &to.join(entry.file_name()));
        }
    } else if from.is_file() {
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(from, to).unwrap();
    }
}

/// Every file under `root`, by its path relative to `root`.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_path_buf();
                out.insert(rel, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

/// Runs the tool's command line; returns the exit code and what it printed.
fn create(root: &Path, args: &[&str]) -> (i32, String, String) {
    let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    args.extend(["--root".to_string(), root.display().to_string()]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = cli(&args, Path::new("/nowhere"), &known(), &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// apps-gen's command line on `root`, with the real tables plus one app's
/// two lines; returns its exit code and what it said.
fn apps_gen(root: &Path, check: bool, line: Option<(&str, &[&str])>) -> (i32, String) {
    let mut namespaces = app_rights::APP_NAMESPACES.to_vec();
    let mut builtin = pap_rights::BUILTIN_APPS.to_vec();
    if let Some(line) = line {
        namespaces.push(line);
        builtin.push(line.0);
    }
    let grants = Grants {
        namespaces: &namespaces,
        exempt: app_rights::NOT_FRAMEWORK_APPS,
    };
    let mut args = vec!["--root".to_string(), root.display().to_string()];
    if check {
        args.push("--check".into());
    }
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = pikko_apps_gen::cli(
        &args,
        Path::new("/nowhere"),
        &grants,
        &builtin,
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).unwrap() + &String::from_utf8(err).unwrap(),
    )
}

fn manifest(folder: &Path) -> Manifest {
    Manifest::parse(&fs::read_to_string(folder.join("app.toml")).unwrap())
        .unwrap_or_else(|e| panic!("{e:#?}"))
}

#[test]
fn a_built_in_app_passes_apps_gen_with_its_two_lines() {
    let dir = real_copy();
    let root = dir.path();
    let before = snapshot(root);

    let (code, out, err) = create(root, &["voice-memo"]);
    assert_eq!(code, 0, "{err}");
    let folder = root.join("desktop/apps/voice-memo");
    for file in [
        "app.toml",
        "icon.svg",
        "backend/Cargo.toml",
        "backend/src/lib.rs",
        "backend/tests/calls.rs",
        "ui/index.tsx",
        "ui/items.ts",
        "ui/voice-memo.css",
        "tests/voice-memo.spec.ts",
    ] {
        assert!(folder.join(file).is_file(), "no {file}");
    }
    let m = manifest(&folder);
    assert_eq!(
        (m.id.as_str(), m.name.as_str(), m.command.as_str()),
        ("org.pikkoos.VoiceMemo", "Voice memo", "voice-memo")
    );
    assert_eq!(m.owns_resolved(true), ["voice_memo"]);
    let lib = fs::read_to_string(folder.join("backend/src/lib.rs")).unwrap();
    assert!(lib.contains("pub fn new("));
    assert!(lib.contains("VoiceMemoAdd { text: String }"));
    assert!(lib.contains("\"voice_memo\""));
    let page = fs::read_to_string(folder.join("ui/index.tsx")).unwrap();
    assert!(page.contains(r#"call: "voice_memo_add""#), "{page}");
    assert!(!out.contains("@"), "a word was left unfilled: {out}");
    for (path, text) in snapshot(&folder) {
        let text = String::from_utf8(text).unwrap();
        for word in [
            "@COMMAND@",
            "@NS@",
            "@PASCAL@",
            "@TITLE",
            "@ID@",
            "@PACKAGE@",
            "@LIB@",
        ] {
            assert!(!text.contains(word), "{} has {word}", path.display());
        }
    }

    // It printed the two lines, for a person to add; it wrote nothing else.
    assert!(out.contains("core/pikko-ipc/src/app_rights.rs"), "{out}");
    assert!(
        out.contains(r#"("org.pikkoos.VoiceMemo", &["voice_memo"]),"#),
        "{out}"
    );
    assert!(out.contains("core/pikko-ipc/src/pap_rights.rs"), "{out}");
    assert!(out.contains(r#""org.pikkoos.VoiceMemo","#), "{out}");
    assert!(out.contains("built-in PAP rights"), "{out}");
    let after = snapshot(root);
    let added: Vec<&PathBuf> = after.keys().filter(|p| !before.contains_key(*p)).collect();
    assert!(
        added
            .iter()
            .all(|p| p.starts_with("desktop/apps/voice-memo")),
        "{added:#?}"
    );
    assert!(before.iter().all(|(p, text)| after.get(p) == Some(text)));

    // Without its lines apps-gen refuses it, and with them it generates.
    let (code, said) = apps_gen(root, false, None);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("org.pikkoos.VoiceMemo"), "{said}");
    let line: (&str, &[&str]) = ("org.pikkoos.VoiceMemo", &["voice_memo"]);
    let (code, said) = apps_gen(root, false, Some(line));
    assert_eq!(code, 0, "{said}");
    let registry = fs::read_to_string(root.join("desktop/apps-registry/Cargo.toml")).unwrap();
    assert!(
        registry.contains("pikko-voice-memo = { path = \"../apps/voice-memo/backend\""),
        "{registry}"
    );
    let (code, said) = apps_gen(root, true, Some(line));
    assert_eq!(code, 0, "apps-gen --check: {said}");
}

#[test]
fn a_page_only_built_in_app_passes_apps_gen_too() {
    let dir = real_copy();
    let root = dir.path();
    let (code, out, err) = create(
        root,
        &["tally", "--page-only", "--title", "Tally \"cards\""],
    );
    assert_eq!(code, 0, "{err}");
    let folder = root.join("desktop/apps/tally");
    assert!(!folder.join("backend").exists());
    assert!(folder.join("ui/index.tsx").is_file());
    assert!(folder.join("tests/tally.spec.ts").is_file());
    let m = manifest(&folder);
    assert_eq!(m.name, "Tally \"cards\"");
    assert_eq!(m.owns_resolved(false), Vec::<String>::new());
    assert!(out.contains(r#"("org.pikkoos.Tally", &[]),"#), "{out}");
    assert!(out.contains(r#""org.pikkoos.Tally","#), "{out}");
    assert!(!out.contains("cargo test"), "{out}");

    let line: (&str, &[&str]) = ("org.pikkoos.Tally", &[]);
    let (code, said) = apps_gen(root, false, Some(line));
    assert_eq!(code, 0, "{said}");
    let (code, said) = apps_gen(root, true, Some(line));
    assert_eq!(code, 0, "apps-gen --check: {said}");
}

#[test]
fn names_already_taken_are_refused_and_nothing_is_written() {
    let dir = real_copy();
    let root = dir.path();
    let before = snapshot(root);
    for (args, words) in [
        // An app in its own folder, and an older app's folder.
        (
            &["monitor"][..],
            &["desktop/apps/monitor", "pick another name"][..],
        ),
        (&["camera"], &["desktop/apps/camera"]),
        // The old apps' command words (Files and Calculator: apps that are
        // moving to their own folders would leave the list).
        (&["files"], &["LEGACY_COMMANDS"]),
        (&["calculator"], &["LEGACY_COMMANDS"]),
        // A namespace the old path decodes.
        (&["calc"], &["namespace calc", "AppNs.ts"]),
        // An id another app has.
        (
            &["app-store"],
            &["org.pikkoos.AppStore", "another app's id"],
        ),
        (
            &["mine", "--id", "org.pikkoos.Files"],
            &["org.pikkoos.Files", "another app's id"],
        ),
        (
            &["mine", "--id", "org.pikkoos.Monitor"],
            &["org.pikkoos.Monitor", "desktop/apps/monitor"],
        ),
        // A crate's name in the workspace.
        (&["shell"], &["pikko-shell", "Cargo.lock"]),
        // Words that mean something else to pikko-app, and bad names.
        (&["dev"], &["command"]),
        (&["Memo"], &["a name is"]),
        (&["m"], &["a name is"]),
        (&["voice--memo"], &["a name is"]),
        (&["voice-"], &["a name is"]),
        (&["mp-3"], &["a name is"]),
    ] {
        let (code, out, err) = create(root, args);
        assert_eq!(code, 1, "{args:?}: {out}{err}");
        for word in words {
            assert!(err.contains(word), "{args:?}: no {word:?} in {err}");
        }
        assert!(err.contains("nothing was written"), "{args:?}: {err}");
        assert_eq!(snapshot(root), before, "{args:?} wrote something");
    }
}

#[test]
fn an_outside_app_is_page_only_with_an_id_of_its_own() {
    let real = real_root();
    let away = tempfile::tempdir().unwrap();
    let folder_arg = away.path().display().to_string();
    let (code, out, err) = create(
        &real,
        &["memo", "--outside", &folder_arg, "--id", "com.example.Memo"],
    );
    assert_eq!(code, 0, "{err}");
    let folder = away.path().join("memo");
    let files: Vec<PathBuf> = snapshot(&folder).into_keys().collect();
    assert_eq!(
        files,
        [
            "README.md",
            "app.toml",
            "icon.svg",
            "tests/items.spec.ts",
            "ui/index.tsx",
            "ui/items.ts",
            "ui/memo.css",
        ]
        .map(PathBuf::from)
    );
    let m = manifest(&folder);
    assert_eq!(m.id, "com.example.Memo");
    assert_eq!(m.owns, Some(Vec::new()));
    assert!(!out.contains("BUILTIN_APPS"), "{out}");
    assert!(out.contains("Not ready yet"), "{out}");
    let page = fs::read_to_string(folder.join("ui/index.tsx")).unwrap();
    assert!(
        !page.contains("appbridge"),
        "a page-only app asks no backend: {page}"
    );
    // Nothing landed in the repository.
    assert!(!real.join("desktop/apps/memo").exists());
}

#[test]
fn an_outside_app_is_refused_what_it_cant_have() {
    let real = real_root();
    let away = tempfile::tempdir().unwrap();
    let folder_arg = away.path().display().to_string();
    let outside = |extra: &[&str]| {
        let mut args = vec!["--outside", folder_arg.as_str()];
        args.extend_from_slice(extra);
        create(&real, &args)
    };
    for (extra, words) in [
        (&["memo"][..], &["--id", "id of your own"][..]),
        (
            &["memo", "--id", "org.pikkoos.Memo"],
            &["built-in app's kind of id"],
        ),
        (
            &["memo", "--id", "org.plutos.Memo"],
            &["built-in app's kind of id"],
        ),
        (
            &["files", "--id", "com.example.Files"],
            &["LEGACY_COMMANDS"],
        ),
        (
            &["monitor", "--id", "com.example.Mon"],
            &["desktop/apps/monitor"],
        ),
    ] {
        let (code, _, err) = outside(extra);
        assert_eq!(code, 1, "{extra:?}: {err}");
        for word in words {
            assert!(err.contains(word), "{extra:?}: no {word:?} in {err}");
        }
    }
    assert!(snapshot(away.path()).is_empty());

    // A folder that is there already is left alone.
    fs::create_dir_all(away.path().join("memo")).unwrap();
    fs::write(away.path().join("memo/mine.txt"), "keep").unwrap();
    let (code, _, err) = outside(&["memo", "--id", "com.example.Memo"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("there already"), "{err}");
    assert_eq!(snapshot(&away.path().join("memo")).len(), 1);

    // --page-only means nothing more here.
    let (code, _, err) = outside(&["memo2", "--id", "com.example.Memo", "--page-only"]);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn the_command_line_is_checked() {
    let real = real_root();
    assert_eq!(create(&real, &[]).0, 2);
    assert_eq!(create(&real, &["a-b", "c-d"]).0, 2);
    assert_eq!(create(&real, &["memo", "--frobnicate"]).0, 2);
    assert_eq!(create(&real, &["memo", "--id"]).0, 2);
    let (code, out, _) = create(&real, &["--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("usage: create-plutos-app"));
}
