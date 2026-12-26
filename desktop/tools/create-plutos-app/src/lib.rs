//! create-plutos-app: writes a new app's folder, as the app framework lays
//! it out (`desktop/apps/README.md`): `app.toml`, `icon.svg`, `backend/`,
//! `ui/` and `tests/`. The app it makes keeps a short list: a field, an Add
//! button and the list, which an assistant can use as a person does.
//!
//! - A built-in app goes in `desktop/apps/<name>/`, with a backend unless
//!   `--page-only`. Its rights are two lines a person reviews; this tool only
//!   prints them, and never edits the files they go in.
//! - An outside app (`--outside <folder>`) is page-only: no backend, no
//!   namespace of its own, and an id of its maker's own.
//!
//! A name an app already has, an old app's command word, or an id or
//! namespace already given is refused, and nothing is written.

mod templates;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use plutos_app::manifest::Manifest;

const APPS_DIR: &str = "desktop/apps";
const DATA_DIR: &str = "desktop/apps/data";
const APP_NS_TS: &str = "desktop/ui/src/gen/apps/AppNs.ts";
const LOCK: &str = "desktop/Cargo.lock";
const APP_RIGHTS: &str = "core/pikko-ipc/src/app_rights.rs";
const PAP_RIGHTS: &str = "core/pikko-ipc/src/pap_rights.rs";
/// Built-in apps' ids start so; an outside app's never does.
const BUILTIN_PREFIXES: [&str; 2] = ["org.pikkoos.", "org.plutos."];

/// What the repository already gives out, from `pikko-ipc` and the bridge.
pub struct Known<'a> {
    /// `BUILTIN_APPS`: ids with built-in PAP rights.
    pub builtin: &'a [&'a str],
    /// `APP_NAMESPACES`: each built-in id and the namespaces it may own.
    pub namespaces: &'a [(&'a str, &'a [&'a str])],
    /// `LEGACY_COMMANDS`: the old apps' command words.
    pub legacy_commands: &'a [&'a str],
}

/// Which kind of app to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// In `desktop/apps/<name>`; `backend` unless `--page-only`.
    BuiltIn { backend: bool },
    /// In `<folder>/<name>`, page-only.
    Outside { folder: PathBuf },
}

/// One app to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The folder's name and the command word: `voice-memo`.
    pub name: String,
    pub kind: Kind,
    /// Reverse-DNS. A built-in app's is `org.pikkoos.<Name>` unless given;
    /// an outside app must give its own.
    pub id: Option<String>,
    /// The window title and the launcher's name; from the name unless given.
    pub title: Option<String>,
}

/// The names one app goes by, worked out from a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    /// `voice-memo`: the folder and `pikko-app voice-memo`.
    pub command: String,
    /// `voice_memo`: its namespace, and its calls' prefix.
    pub ns: String,
    /// `VoiceMemo`: its Rust and TypeScript types.
    pub pascal: String,
    /// `Voice memo`.
    pub title: String,
    /// `org.pikkoos.VoiceMemo`.
    pub id: String,
    /// `pikko-voice-memo`, its backend's package.
    pub package: String,
    /// `pikko_voice_memo`, that package as Rust names it.
    pub lib: String,
}

/// What will be made: every file by its path, and the two rights lines a
/// built-in app needs (none for an outside one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub names: Names,
    pub kind: Kind,
    /// The new folder.
    pub folder: PathBuf,
    /// Each file, by its path under `folder`.
    pub files: Vec<(PathBuf, String)>,
    /// `APP_NAMESPACES`'s new line, then `BUILTIN_APPS`'s.
    pub rights: Option<(String, String)>,
}

/// Works out the app and checks it against what `root` (the repository) and
/// `known` already have. Each problem is one message; nothing is written.
pub fn plan(root: &Path, req: &Request, known: &Known) -> Result<Plan, Vec<String>> {
    let mut errors = Vec::new();
    let name = req.name.as_str();
    if !is_name(name) {
        return Err(vec![format!(
            "{name:?}: a name is 2 to 31 of a-z, 0-9 and -, with a letter first and after each -, as voice-memo"
        )]);
    }
    let pascal: String = name.split('-').map(capitalized).collect();
    let builtin = matches!(req.kind, Kind::BuiltIn { .. });
    let id = match (&req.id, builtin) {
        (Some(id), _) => id.clone(),
        (None, true) => format!("org.pikkoos.{pascal}"),
        (None, false) => {
            errors.push(
                "--id: an outside app needs an id of your own, as com.example.App".to_string(),
            );
            String::new()
        }
    };
    if !builtin && BUILTIN_PREFIXES.iter().any(|p| id.starts_with(p)) {
        errors.push(format!(
            "--id: {id} is a built-in app's kind of id; an outside app has one of its maker's own"
        ));
    }
    let title = req
        .title
        .clone()
        .unwrap_or_else(|| capitalized(&name.replace('-', " ")));
    let names = Names {
        command: name.to_string(),
        ns: name.replace('-', "_"),
        pascal,
        title,
        id,
        package: format!("pikko-{name}"),
        lib: format!("pikko_{}", name.replace('-', "_")),
    };
    let backend = matches!(req.kind, Kind::BuiltIn { backend: true });

    check_clashes(root, &names, builtin, backend, known, &mut errors);

    let folder = match &req.kind {
        Kind::BuiltIn { .. } => root.join(APPS_DIR).join(name),
        Kind::Outside { folder } => folder.join(name),
    };
    if !builtin && folder.exists() {
        errors.push(format!(
            "{}: there is something there already",
            folder.display()
        ));
    }

    let files = templates::files(&names, &req.kind);
    // The manifest made must be one the framework takes.
    let manifest = files
        .iter()
        .find(|(p, _)| p == Path::new("app.toml"))
        .map(|(_, text)| text.as_str())
        .unwrap_or_default();
    if errors.is_empty()
        && let Err(wrong) = Manifest::parse(manifest)
    {
        errors.extend(wrong.iter().map(|e| format!("app.toml: {e}")));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let rights = builtin.then(|| {
        let owns = if backend {
            format!("&[\"{}\"]", names.ns)
        } else {
            "&[]".to_string()
        };
        (
            format!("(\"{}\", {owns}),", names.id),
            format!("\"{}\",", names.id),
        )
    });
    Ok(Plan {
        names,
        kind: req.kind.clone(),
        folder,
        files,
        rights,
    })
}

/// Writes the plan's files. The folder must not exist yet.
pub fn write(plan: &Plan) -> std::io::Result<()> {
    if plan.folder.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} is there already", plan.folder.display()),
        ));
    }
    for (path, text) in &plan.files {
        let full = plan.folder.join(path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(full, text)?;
    }
    Ok(())
}

/// What the person does next, rights lines first.
pub fn next_steps(plan: &Plan) -> String {
    let n = &plan.names;
    let mut out = format!("Made {}.\n", plan.folder.display());
    match &plan.kind {
        Kind::BuiltIn { backend } => {
            let (ns_line, builtin_line) = plan.rights.clone().unwrap_or_default();
            out += &format!(
                "\n\
                 Its rights are two lines that a person reviews. This tool doesn't write\n\
                 them: add them by hand, each in id order, in the same pull request.\n\
                 \n\
                 1. {APP_RIGHTS}, in APP_NAMESPACES (the namespaces it may own):\n\
                 \x20      {ns_line}\n\
                 \n\
                 2. {PAP_RIGHTS}, in BUILTIN_APPS. This line gives the app\n\
                 \x20  built-in PAP rights: a separate choice, reviewed on its own.\n\
                 \x20      {builtin_line}\n\
                 \n\
                 Then, from the repository's root:\n\
                 \x20 cd desktop/ui && npm run apps:gen\n\
                 \x20     (the registries, its desktop entry, Cargo.lock and the icon list)\n"
            );
            if *backend {
                out += &format!(
                    "  cargo test --manifest-path ../Cargo.toml -p {}\n\
                     \x20     (its backend's tests; they also write ui/gen, the page's types)\n",
                    n.package
                );
            }
            out += &format!(
                "  npx playwright test --project=apps {}\n\
                 \x20     (its page's tests)\n\
                 Commit the folder, the two lines and what apps:gen changed.\n",
                n.command
            );
        }
        Kind::Outside { .. } => {
            out += "\n\
                 It is page-only: the host answers its App and PAP calls, and it has no\n\
                 namespace of its own. It never gets built-in rights: the person is asked\n\
                 the first time an assistant wants to use it.\n\
                 \n\
                 Not ready yet: the host can't run an app from a folder of its own (the\n\
                 planned `pikko-app dev` and `pikko-app install`), and the @plutos/app\n\
                 package isn't on npm. Its README.md says the same.\n";
        }
    }
    out
}

pub const USAGE: &str = "\
usage: create-plutos-app <name> [--page-only] [--title <words>] [--id <id>] [--root <repository>]
       create-plutos-app <name> --outside <folder> --id <id> [--title <words>]
Writes a new app's folder: app.toml, icon.svg, backend/ (not with --page-only
or --outside), ui/ and tests/.
  <name>             the folder and the command word: a-z, 0-9 and -, as voice-memo
  --page-only        a built-in app with no backend
  --outside <folder> an app that isn't built in, in <folder>/<name>; page-only
  --id <id>          reverse-DNS (built in: org.pikkoos.<Name> unless given)
  --title <words>    the window title and the launcher's name
  --root <repo>      the plutos-os repository (the one this tool was built in)
A built-in app needs two rights lines that a person reviews; they are printed,
never written.
";

/// The command line; returns the exit code: 0 made, 1 refused or failed,
/// 2 a wrong command line.
pub fn cli(
    args: &[String],
    default_root: &Path,
    known: &Known,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut root = default_root.to_path_buf();
    let mut name = None;
    let mut page_only = false;
    let mut outside = None;
    let mut id = None;
    let mut title = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| match args.next() {
            Some(v) => Ok(v.clone()),
            None => Err(format!("{flag} needs a value")),
        };
        let got = match arg.as_str() {
            "-h" | "--help" => {
                let _ = write!(out, "{USAGE}");
                return 0;
            }
            "--page-only" => {
                page_only = true;
                Ok(())
            }
            "--outside" => value("--outside").map(|v| outside = Some(PathBuf::from(v))),
            "--id" => value("--id").map(|v| id = Some(v)),
            "--title" => value("--title").map(|v| title = Some(v)),
            "--root" => value("--root").map(|v| root = PathBuf::from(v)),
            other if other.starts_with('-') => Err(format!("unknown option {other:?}")),
            other if name.is_none() => {
                name = Some(other.to_string());
                Ok(())
            }
            other => Err(format!("one name only (also got {other:?})")),
        };
        if let Err(e) = got {
            let _ = write!(err, "create-plutos-app: {e}\n{USAGE}");
            return 2;
        }
    }
    let Some(name) = name else {
        let _ = write!(err, "create-plutos-app: name the app\n{USAGE}");
        return 2;
    };
    let kind = match (outside, page_only) {
        (Some(_), true) => {
            let _ = write!(
                err,
                "create-plutos-app: an outside app is page-only already; leave out --page-only\n{USAGE}"
            );
            return 2;
        }
        (Some(folder), false) => Kind::Outside { folder },
        (None, page_only) => Kind::BuiltIn {
            backend: !page_only,
        },
    };
    let req = Request {
        name,
        kind,
        id,
        title,
    };
    let plan = match plan(&root, &req, known) {
        Ok(plan) => plan,
        Err(errors) => {
            for e in &errors {
                let _ = writeln!(err, "create-plutos-app: {e}");
            }
            let _ = writeln!(err, "create-plutos-app: nothing was written");
            return 1;
        }
    };
    if let Err(e) = write(&plan) {
        let _ = writeln!(err, "create-plutos-app: {e}");
        return 1;
    }
    let _ = write!(out, "{}", next_steps(&plan));
    if !format_rust(&plan) {
        let _ = writeln!(
            out,
            "rustfmt didn't run: run cargo fmt on the backend before you commit it."
        );
    }
    0
}

/// Formats the backend's Rust as `cargo fmt` would: its lines depend on the
/// name's length. False when rustfmt isn't there or fails.
fn format_rust(plan: &Plan) -> bool {
    let files: Vec<PathBuf> = plan
        .files
        .iter()
        .filter(|(path, _)| path.extension().is_some_and(|e| e == "rs"))
        .map(|(path, _)| plan.folder.join(path))
        .collect();
    if files.is_empty() {
        return true;
    }
    std::process::Command::new("rustfmt")
        .args(["--edition", "2024"])
        .args(&files)
        .status()
        .is_ok_and(|s| s.success())
}

/// Everything already taken that the new app would clash with.
fn check_clashes(
    root: &Path,
    n: &Names,
    builtin: bool,
    backend: bool,
    known: &Known,
    errors: &mut Vec<String>,
) {
    let command = n.command.as_str();
    if known.legacy_commands.contains(&command) {
        errors.push(format!(
            "{command}: `pikko-app {command}` runs an old app (LEGACY_COMMANDS, in desktop/app-bridge/src/call.rs); pick another name"
        ));
    }
    if builtin && root.join(APPS_DIR).join(command).exists() {
        errors.push(format!(
            "{command}: {APPS_DIR}/{command} is there already; pick another name"
        ));
    }

    // The apps in their own folders: their ids, words and namespaces.
    let mut owned: Vec<(String, String)> = Vec::new();
    match fs::read_dir(root.join(APPS_DIR)) {
        Ok(entries) => {
            let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            dirs.sort();
            for dir in dirs {
                let at = dir.join("app.toml");
                let Ok(text) = fs::read_to_string(&at) else {
                    continue;
                };
                let Ok(table) = text.parse::<toml::Table>() else {
                    errors.push(format!(
                        "{}: doesn't read; mend it first",
                        at.strip_prefix(root).unwrap_or(&at).display()
                    ));
                    continue;
                };
                let folder = dir.file_name().unwrap_or_default().to_string_lossy();
                let text_of = |key: &str| {
                    table
                        .get(key)
                        .and_then(toml::Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                let list_of = |key: &str| -> Vec<String> {
                    table
                        .get(key)
                        .and_then(toml::Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let their_command = text_of("command");
                if text_of("id") == n.id {
                    errors.push(format!(
                        "--id: {APPS_DIR}/{folder} has the id {} already",
                        n.id
                    ));
                }
                if their_command == command || list_of("aliases").iter().any(|a| a == command) {
                    errors.push(format!(
                        "{command}: {APPS_DIR}/{folder} runs as `pikko-app {command}` already; pick another name"
                    ));
                }
                let owns = match table.get("owns") {
                    Some(_) => list_of("owns"),
                    None if dir.join("backend/Cargo.toml").is_file() => {
                        vec![their_command.replace('-', "_")]
                    }
                    None => Vec::new(),
                };
                owned.extend(owns.into_iter().map(|ns| (ns, folder.to_string())));
            }
        }
        Err(e) => errors.push(format!("{APPS_DIR}: can't read it: {e}")),
    }

    if !builtin {
        // An outside app has no namespace and no built-in rights to clash.
        return;
    }
    if known.builtin.contains(&n.id.as_str())
        || known.namespaces.iter().any(|(id, _)| *id == n.id)
        || root
            .join(DATA_DIR)
            .join(format!("{}.desktop", n.id))
            .exists()
    {
        errors.push(format!(
            "--id: {} is another app's id already (BUILTIN_APPS, APP_NAMESPACES or {DATA_DIR}); pick another name or --id",
            n.id
        ));
    }
    if !backend {
        return;
    }
    let ns = n.ns.as_str();
    if let Some((_, folder)) = owned.iter().find(|(o, _)| o == ns) {
        errors.push(format!(
            "{command}: {APPS_DIR}/{folder} owns the namespace {ns} already; pick another name"
        ));
    }
    if let Some((id, _)) = known
        .namespaces
        .iter()
        .find(|(_, given)| given.contains(&ns))
    {
        errors.push(format!(
            "{command}: the namespace {ns} is {id}'s ({APP_RIGHTS}); pick another name"
        ));
    }
    match fs::read_to_string(root.join(APP_NS_TS)) {
        Ok(text) if old_namespaces(&text).iter().any(|o| o == ns) => errors.push(format!(
            "{command}: the old apps' calls use the namespace {ns} ({APP_NS_TS}); pick another name"
        )),
        Ok(_) => {}
        Err(e) => errors.push(format!("{APP_NS_TS}: can't read it: {e}")),
    }
    match fs::read_to_string(root.join(LOCK)) {
        Ok(text) if text.contains(&format!("\nname = \"{}\"\n", n.package)) => {
            errors.push(format!(
                "{command}: a crate is named {} already ({LOCK}); pick another name",
                n.package
            ))
        }
        Ok(_) => {}
        Err(e) => errors.push(format!("{LOCK}: can't read it: {e}")),
    }
}

/// The namespaces in `AppNs.ts` (`export type AppNs = "app" | "calc" | …;`).
fn old_namespaces(text: &str) -> Vec<String> {
    let Some(at) = text.find("export type AppNs") else {
        return Vec::new();
    };
    let rest = &text[at..];
    let rest = &rest[..rest.find(';').unwrap_or(rest.len())];
    rest.split('"')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect()
}

/// A command word that is also a folder, a crate's name and, with `_` for
/// `-`, a namespace and the prefix of its calls' Rust names:
/// `[a-z][a-z0-9]*(-[a-z][a-z0-9]*)*`, 2 to 31 long.
fn is_name(name: &str) -> bool {
    (2..=31).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.split('-').all(|w| {
            w.starts_with(|c: char| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// `memo` → `Memo`; `voice memo` → `Voice memo`.
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
        .unwrap_or_default()
}
