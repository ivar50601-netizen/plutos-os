//! apps-gen: reads `desktop/apps/*/app.toml` and writes every registry of
//! the framework apps (see [`outputs`] for the list). The manifests ask for
//! namespaces; the hand-written table in `pikko-ipc` gives them, and
//! generation stops, writing nothing, when it doesn't.
//!
//! Every path here is relative to the repository's root.

mod outputs;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use pikko_app_bridge::LEGACY_COMMANDS;
use plutos_app::manifest::Manifest;
pub use plutos_app::rights::Grants;

const APPS_DIR: &str = "desktop/apps";
const DATA_DIR: &str = "desktop/apps/data";
const HOST_TOML: &str = "desktop/app-host/Cargo.toml";
const RC_XML: &str = "desktop/session/data/labwc/rc.xml";
const APP_NS_TS: &str = "desktop/ui/src/gen/apps/AppNs.ts";
const APP_CALL_TS: &str = "desktop/ui/src/gen/apps/AppCall.ts";

/// One folder of `desktop/apps` with a manifest that reads.
struct App {
    /// The folder's name.
    dir: String,
    manifest: Manifest,
    /// The namespaces its backend answers.
    owns: Vec<String>,
    backend: Option<Backend>,
    /// Whether it has `ui/index.tsx`.
    has_page: bool,
    /// Whether `BUILTIN_APPS` lists its id.
    builtin: bool,
}

/// An app's `backend/` crate.
struct Backend {
    /// Its package name, for cargo.
    package: String,
    /// Its library's name, for Rust.
    lib: String,
    /// Whether it has a `test-hooks` feature, which the app host's turns on.
    test_hooks: bool,
    /// Whether its library has `pub fn parse_launch(`, for its flags.
    parse_launch: bool,
}

/// Every output, by its path under `root`; `None` deletes the file. Nothing
/// is written: see [`write`]. Each mistake found is one message.
pub fn generate(
    root: &Path,
    grants: &Grants,
    builtin: &[&str],
) -> Result<Vec<(PathBuf, Option<String>)>, Vec<String>> {
    let mut errors = Vec::new();
    let (apps, all_read) = read_apps(root, builtin, &mut errors);
    check_words(&apps, &mut errors);
    check_legacy(root, &apps, &mut errors);
    // A manifest that didn't read would only add an Orphan line here.
    if all_read {
        let claims: Vec<(String, Vec<String>)> = apps
            .iter()
            .map(|a| (a.manifest.id.clone(), a.owns.clone()))
            .collect();
        if let Err(wrong) = plutos_app::rights::check(&claims, grants) {
            errors.extend(wrong.iter().map(ToString::to_string));
        }
    }
    let host = match fs::read_to_string(root.join(HOST_TOML)) {
        Ok(text) => match outputs::host_toml(&text, &apps) {
            Ok(text) => Some(text),
            Err(e) => {
                errors.push(format!("{HOST_TOML}: {e}"));
                None
            }
        },
        Err(e) => {
            errors.push(format!("{HOST_TOML}: can't read it: {e}"));
            None
        }
    };
    let rc = match fs::read_to_string(root.join(RC_XML)) {
        Ok(text) => match outputs::rc_xml(&text, &apps) {
            Ok(text) => Some(text),
            Err(e) => {
                errors.push(format!("{RC_XML}: {e}"));
                None
            }
        },
        Err(e) => {
            errors.push(format!("{RC_XML}: can't read it: {e}"));
            None
        }
    };
    let stale = stale_entries(root, &apps, &mut errors);
    check_hand_written(root, &apps, &mut errors);
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut out = vec![
        (
            PathBuf::from(outputs::REGISTRY_TOML),
            Some(outputs::registry_toml(&apps)),
        ),
        (
            PathBuf::from(outputs::REGISTRY_RS),
            Some(outputs::registry_rs(&apps)),
        ),
    ];
    for app in &apps {
        out.push((entry_path(app), Some(outputs::desktop_entry(app))));
    }
    out.extend(stale.into_iter().map(|path| (path, None)));
    out.push((PathBuf::from(HOST_TOML), host));
    out.push((PathBuf::from(RC_XML), rc));
    out.push((PathBuf::from(outputs::JSON), Some(outputs::json(&apps))));
    out.push((PathBuf::from(outputs::SH), Some(outputs::sh(&apps))));
    Ok(out)
}

/// The outputs that differ from the files under `root`.
pub fn changed(root: &Path, outputs: &[(PathBuf, Option<String>)]) -> Vec<PathBuf> {
    outputs
        .iter()
        .filter(|(path, text)| {
            let path = root.join(path);
            match text {
                Some(text) => fs::read(&path).ok().as_deref() != Some(text.as_bytes()),
                None => path.exists(),
            }
        })
        .map(|(path, _)| path.clone())
        .collect()
}

/// Writes the outputs that differ, and deletes the stale ones; returns their
/// paths.
pub fn write(root: &Path, outputs: &[(PathBuf, Option<String>)]) -> std::io::Result<Vec<PathBuf>> {
    let stale = changed(root, outputs);
    for (path, text) in outputs.iter().filter(|(p, _)| stale.contains(p)) {
        let full = root.join(path);
        match text {
            Some(text) => {
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&full, text)?;
            }
            None => fs::remove_file(&full)?,
        }
    }
    Ok(stale)
}

const USAGE: &str = "usage: apps-gen [--root <repository>] [--check]\n\
    Writes the framework apps' registries from desktop/apps/*/app.toml.\n\
    --check writes nothing: it prints each file that would change, and fails if any would.\n";

/// `apps-gen [--root <repo>] [--check]`; returns the exit code: 0 done (or
/// nothing to change), 1 a mistake or, with `--check`, a file to change, 2 a
/// wrong command line.
pub fn cli(
    args: &[String],
    default_root: &Path,
    grants: &Grants,
    builtin: &[&str],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut root = default_root.to_path_buf();
    let mut check = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--root" => match args.next() {
                Some(path) => root = PathBuf::from(path),
                None => {
                    let _ = write!(err, "apps-gen: --root needs a folder\n{USAGE}");
                    return 2;
                }
            },
            "-h" | "--help" => {
                let _ = write!(out, "{USAGE}");
                return 0;
            }
            other => {
                let _ = write!(err, "apps-gen: unknown argument {other:?}\n{USAGE}");
                return 2;
            }
        }
    }

    let outputs = match generate(&root, grants, builtin) {
        Ok(outputs) => outputs,
        Err(errors) => {
            for e in &errors {
                let _ = writeln!(err, "{e}");
            }
            let _ = writeln!(err, "apps-gen: nothing was written");
            return 1;
        }
    };
    if check {
        let stale = changed(&root, &outputs);
        for path in &stale {
            let _ = writeln!(out, "{}", path.display());
        }
        if stale.is_empty() {
            return 0;
        }
        let _ = writeln!(
            err,
            "apps-gen: these files are out of date; run `npm run apps:gen` in desktop/ui and commit them"
        );
        return 1;
    }
    match write(&root, &outputs) {
        Ok(done) => {
            for path in done {
                let _ = writeln!(out, "wrote {}", path.display());
            }
            0
        }
        Err(e) => {
            let _ = writeln!(err, "apps-gen: {e}");
            1
        }
    }
}

/// Every folder of `desktop/apps` with an `app.toml`, sorted by name, and
/// whether every manifest read.
fn read_apps(root: &Path, builtin: &[&str], errors: &mut Vec<String>) -> (Vec<App>, bool) {
    let mut dirs: Vec<String> = Vec::new();
    match fs::read_dir(root.join(APPS_DIR)) {
        Ok(entries) => {
            for entry in entries.flatten() {
                if !entry.path().join("app.toml").is_file() {
                    continue;
                }
                match entry.file_name().into_string() {
                    Ok(name) => dirs.push(name),
                    Err(name) => errors.push(format!(
                        "{APPS_DIR}/{}: an app's folder name must be lowercase letters, digits and -",
                        name.to_string_lossy()
                    )),
                }
            }
        }
        Err(e) => errors.push(format!("{APPS_DIR}: can't read it: {e}")),
    }
    dirs.sort();

    let mut apps = Vec::new();
    let mut all_read = true;
    for dir in dirs {
        let base = format!("{APPS_DIR}/{dir}");
        if !is_folder_name(&dir) {
            errors.push(format!(
                "{base}: an app's folder name must be lowercase letters, digits and -, starting with a letter"
            ));
            all_read = false;
            continue;
        }
        let at = format!("{base}/app.toml");
        let manifest = match fs::read_to_string(root.join(&at)) {
            Ok(text) => Manifest::parse(&text),
            Err(e) => Err(vec![format!("can't read it: {e}")]),
        };
        let manifest = match manifest {
            Ok(m) => m,
            Err(wrong) => {
                errors.extend(wrong.iter().map(|e| format!("{at}: {e}")));
                all_read = false;
                continue;
            }
        };

        // Ruling 6: what the host can't honour yet.
        let phase_two = [
            ("framed_pages", manifest.framed_pages),
            ("csp", manifest.csp != "default"),
            // The host has no way yet to hand the files to the app.
            ("targets", manifest.targets),
        ];
        for (field, set) in phase_two {
            if set {
                errors.push(format!(
                    "{at}: {field}: this key isn't supported yet; leave it out. \
                     See \"Not supported yet\" in desktop/apps/README.md"
                ));
            }
        }

        if !builtin.contains(&manifest.id.as_str()) {
            errors.push(format!(
                "{at}: id: {} has no line in BUILTIN_APPS (core/pikko-ipc/src/pap_rights.rs); \
                 every app here needs one, as well as its APP_NAMESPACES line. That line gives \
                 the app built-in PAP rights: a separate choice, reviewed on its own",
                manifest.id
            ));
        }
        for word in std::iter::once(&manifest.command).chain(&manifest.aliases) {
            if LEGACY_COMMANDS.contains(&word.as_str()) {
                errors.push(format!(
                    "{at}: `pikko-app {word}` runs an old app (LEGACY_COMMANDS, in \
                     desktop/app-bridge/src/call.rs); pick another word"
                ));
            }
        }

        if !root.join(&base).join("icon.svg").is_file() {
            errors.push(format!(
                "{base}/icon.svg: missing; every app has its own icon"
            ));
        }
        let backend = if root.join(&base).join("backend/Cargo.toml").is_file() {
            Some(read_backend(root, &base, errors))
        } else {
            None
        };
        // The backend reads the flags, and names the tabs.
        if !manifest.flags.is_empty() {
            match &backend {
                None => errors.push(format!(
                    "{at}: flags: only a backend ({base}/backend) can read them"
                )),
                Some(b) if !b.parse_launch => errors.push(format!(
                    "{base}/backend: needs `pub fn parse_launch(flags: &[(String, String)]) -> \
                     Result<serde_json::Value, String>` in its library, for its flags"
                )),
                Some(_) => {}
            }
        }
        if manifest.top_tabs && backend.is_none() {
            errors.push(format!(
                "{at}: top_tabs: only a backend ({base}/backend) can name the tabs (App::top_tabs)"
            ));
        }
        let owns = manifest.owns_resolved(backend.is_some());
        if backend.is_none() && !owns.is_empty() {
            errors.push(format!(
                "{at}: owns: names namespaces, but there is no backend ({base}/backend) to answer them"
            ));
        }
        apps.push(App {
            has_page: root.join(&base).join("ui/index.tsx").is_file(),
            builtin: builtin.contains(&manifest.id.as_str()),
            dir,
            manifest,
            owns,
            backend,
        });
    }
    (apps, all_read)
}

/// Reads `<base>/backend/Cargo.toml`: its package, its `host` feature (and
/// whether it has `test-hooks`) and its `pub fn new`.
fn read_backend(root: &Path, base: &str, errors: &mut Vec<String>) -> Backend {
    let at = format!("{base}/backend/Cargo.toml");
    let table = match fs::read_to_string(root.join(&at)) {
        Ok(text) => match text.parse::<toml::Table>() {
            Ok(table) => table,
            Err(e) => {
                errors.push(format!("{at}: {e}"));
                toml::Table::new()
            }
        },
        Err(e) => {
            errors.push(format!("{at}: can't read it: {e}"));
            toml::Table::new()
        }
    };
    let package = string_at(&table, &["package", "name"]);
    let package = match package {
        Some(name) if is_package_name(&name) => name,
        Some(name) => {
            errors.push(format!(
                "{at}: package.name {name:?} must be letters, digits, - and _"
            ));
            name
        }
        None => {
            errors.push(format!("{at}: needs package.name"));
            String::new()
        }
    };
    let features = table.get("features").and_then(toml::Value::as_table);
    let has_host = features.is_some_and(|f| f.contains_key("host"));
    let test_hooks = features.is_some_and(|f| f.contains_key("test-hooks"));
    if !has_host {
        errors.push(format!(
            "{at}: needs a `host` feature, which the registry turns on (it may be empty: host = [])"
        ));
    }
    let lib = string_at(&table, &["lib", "name"]).unwrap_or_else(|| package.replace('-', "_"));
    let lib_rs = format!(
        "{base}/backend/{}",
        string_at(&table, &["lib", "path"]).unwrap_or_else(|| "src/lib.rs".into())
    );
    let lib_text = fs::read_to_string(root.join(&lib_rs)).unwrap_or_default();
    let has_new = lib_text.contains("pub fn new(");
    if !has_new {
        errors.push(format!(
            "{lib_rs}: needs `pub fn new()`, which the registry calls to make the app"
        ));
    }
    Backend {
        package,
        lib,
        test_hooks,
        parse_launch: lib_text.contains("pub fn parse_launch("),
    }
}

/// The string at `path` in a TOML table, as `package.name`.
fn string_at(table: &toml::Table, path: &[&str]) -> Option<String> {
    let (last, parents) = path.split_last()?;
    let mut table = table;
    for key in parents {
        table = table.get(*key)?.as_table()?;
    }
    table.get(*last)?.as_str().map(String::from)
}

/// `[a-z][a-z0-9-]*`: it goes into paths, TOML, JSON and shell as it is.
fn is_folder_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// What cargo takes as a package name, and a bare TOML key.
fn is_package_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// No two apps share an id, a command word or a backend crate.
fn check_words(apps: &[App], errors: &mut Vec<String>) {
    let mut ids = Vec::new();
    let mut words = Vec::new();
    let mut crates = Vec::new();
    for app in apps {
        let m = &app.manifest;
        let dir = app.dir.as_str();
        let what = format!("have the id {}", m.id);
        once(&mut ids, &m.id, dir, &what, errors);
        for word in std::iter::once(&m.command).chain(&m.aliases) {
            let what = format!("run as `pikko-app {word}`");
            once(&mut words, word, dir, &what, errors);
        }
        if let Some(b) = &app.backend {
            let what = format!("have a backend named {}", b.package);
            once(&mut crates, &b.package, dir, &what, errors);
        }
    }
}

/// Notes `key` as `dir`'s, or says which folder had it first.
fn once<'a>(
    seen: &mut Vec<(&'a str, &'a str)>,
    key: &'a str,
    dir: &'a str,
    what: &str,
    errors: &mut Vec<String>,
) {
    match seen.iter().find(|(k, _)| *k == key) {
        Some((_, first)) => errors.push(format!(
            "{APPS_DIR}/{first}/app.toml and {APPS_DIR}/{dir}/app.toml both {what}"
        )),
        None => seen.push((key, dir)),
    }
}

/// No app owns a namespace that the old central path (`AppCall` in
/// pikko-app-bridge) still decodes: the two would both answer it.
fn check_legacy(root: &Path, apps: &[App], errors: &mut Vec<String>) {
    let namespaces = legacy_names(
        root,
        APP_NS_TS,
        app_namespaces,
        "`export type AppNs = \"…\" | …`",
        errors,
    );
    let calls = legacy_names(
        root,
        APP_CALL_TS,
        call_names,
        "`\"call\": \"<name>\"`",
        errors,
    );
    for app in apps {
        for ns in &app.owns {
            let at = format!("{APPS_DIR}/{}/app.toml", app.dir);
            if namespaces.contains(ns) {
                errors.push(format!(
                    "{at}: owns: the old central path still decodes the namespace {ns} ({APP_NS_TS}); \
                     the app's calls leave it before its manifest can own them"
                ));
            } else if let Some(call) = calls.iter().find(|c| c.starts_with(&format!("{ns}_"))) {
                errors.push(format!(
                    "{at}: owns: the old central path still decodes {call}, in the namespace {ns} \
                     ({APP_CALL_TS}); the app's calls leave it before its manifest can own them"
                ));
            }
        }
    }
}

/// The names in one of the old path's files. It must read and give at
/// least one: a parse that finds none (the file's form changed) would let
/// every namespace through.
fn legacy_names(
    root: &Path,
    rel: &str,
    parse: fn(&str) -> Vec<String>,
    shape: &str,
    errors: &mut Vec<String>,
) -> Vec<String> {
    match fs::read_to_string(root.join(rel)) {
        Ok(text) => {
            let found = parse(&text);
            if found.is_empty() {
                errors.push(format!(
                    "{rel}: no names found; apps-gen reads them as {shape}, so if the file's form changed, change apps-gen to match"
                ));
            }
            found
        }
        Err(e) => {
            errors.push(format!("{rel}: can't read it: {e}"));
            Vec::new()
        }
    }
}

/// The namespaces in `AppNs.ts`.
fn app_namespaces(text: &str) -> Vec<String> {
    quoted_after(text, "export type AppNs")
}

/// Every `"…"` in `text` after `start` (a ts-rs union of strings).
fn quoted_after(text: &str, start: &str) -> Vec<String> {
    let Some(at) = text.find(start) else {
        return Vec::new();
    };
    text[at..]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect()
}

/// Every name in `"call": "<name>"` (a ts-rs union of tagged objects).
fn call_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("\"call\"") {
        rest = &rest[at + "\"call\"".len()..];
        let after = rest.trim_start();
        let Some(after) = after.strip_prefix(':') else {
            continue;
        };
        let Some(after) = after.trim_start().strip_prefix('"') else {
            continue;
        };
        if let Some(end) = after.find('"') {
            names.push(after[..end].to_string());
        }
    }
    names
}

/// `desktop/apps/data/<id>.desktop`.
fn entry_path(app: &App) -> PathBuf {
    Path::new(DATA_DIR).join(format!("{}.desktop", app.manifest.id))
}

/// A hand-written `.desktop` file where an app's generated one goes is
/// refused, not overwritten: it may hold lines the manifest doesn't.
fn check_hand_written(root: &Path, apps: &[App], errors: &mut Vec<String>) {
    for app in apps {
        let rel = entry_path(app);
        let Ok(text) = fs::read_to_string(root.join(&rel)) else {
            continue;
        };
        if !text.starts_with(outputs::DESKTOP_MARK) {
            errors.push(format!(
                "{}: written by hand, where apps-gen writes {}'s entry; remove the hand-written file in the same change",
                rel.display(),
                app.manifest.id
            ));
        }
    }
}

/// The `.desktop` files in `desktop/apps/data` that apps-gen made (their
/// first line says so) and that no manifest makes now.
fn stale_entries(root: &Path, apps: &[App], errors: &mut Vec<String>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(root.join(DATA_DIR)) {
        Ok(entries) => entries,
        // No folder yet: nothing is stale.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            errors.push(format!("{DATA_DIR}: can't read it: {e}"));
            return Vec::new();
        }
    };
    let mut stale: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".desktop"))
        .map(|name| Path::new(DATA_DIR).join(name))
        .filter(|rel| !apps.iter().any(|a| *rel == entry_path(a)))
        .filter(|rel| {
            fs::read_to_string(root.join(rel))
                .is_ok_and(|text| text.starts_with(outputs::DESKTOP_MARK))
        })
        .collect();
    stale.sort();
    stale
}
