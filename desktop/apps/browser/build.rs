//! Builds the web UI (`npm ci && node build.mjs` in desktop/ui) and embeds
//! the browser's pages only, `dist/apps/browser/**` (the chrome and the
//! popover), as `static ASSETS: &[(&str, &[u8], &str)]`
//! (key, bytes, mime), key `<app>/<path>` (`calculator/index.html`), and
//! the page-world script `dist/pap-outside.js` as `PAP_OUTSIDE_JS`. With
//! `PIKKO_UI_DIST` set to a prebuilt `dist/`, npm is skipped and that folder
//! is embedded (the test rig has no npm; desktop/docker/ui-run.sh builds it).
//! A dist with no
//! apps yet embeds nothing (every page is then a 404).

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(cmd: &mut Command) {
    let status = cmd.status().unwrap_or_else(|e| {
        panic!("could not run {cmd:?}: {e} (set PIKKO_UI_DIST to a prebuilt desktop/ui/dist)")
    });
    assert!(status.success(), "{cmd:?} failed: {status}");
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("json") => "application/json",
        Some("woff2") => "font/woff2",
        _ => panic!(
            "{}: no mime type for this kind of file in the UI build",
            path.display()
        ),
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ui = manifest.join("../../ui");
    println!("cargo:rerun-if-env-changed=PIKKO_UI_DIST");
    let dist = match env::var_os("PIKKO_UI_DIST") {
        Some(d) => PathBuf::from(d),
        None => {
            for f in [
                "src",
                "packages",
                "../apps/apps.gen.json",
                "package.json",
                "package-lock.json",
                "build.mjs",
                "tsconfig.json",
            ] {
                println!("cargo:rerun-if-changed={}", ui.join(f).display());
            }
            // The pages of the apps in their own folders (desktop/apps/<dir>/ui).
            if let Ok(dirs) = fs::read_dir(ui.join("../apps")) {
                for dir in dirs.flatten() {
                    let page = dir.path().join("ui");
                    if page.is_dir() {
                        println!("cargo:rerun-if-changed={}", page.display());
                    }
                }
            }
            run(Command::new("npm").arg("ci").current_dir(&ui));
            run(Command::new("node").arg("build.mjs").current_dir(&ui));
            ui.join("dist")
        }
    };
    let dist = dist
        .canonicalize()
        .unwrap_or_else(|e| panic!("UI build {}: {e}", dist.display()));
    println!("cargo:rerun-if-changed={}", dist.display());

    let apps = dist.join("apps");
    let mut files = Vec::new();
    if apps.is_dir() {
        collect(&apps, &mut files);
    }
    // This binary shows one page (its chrome, Task 45b); the other apps' pages
    // are not its to carry.
    files.retain(|f| f.starts_with(apps.join("browser")));
    let mut code = String::from(
        "/// The apps' pages, embedded: (key, bytes, mime).\npub static ASSETS: &[(&str, &[u8], &str)] = &[\n",
    );
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
        let key = f
            .strip_prefix(&apps)
            .expect("under dist/apps")
            .components()
            .map(|c| c.as_os_str().to_str().expect("UTF-8 file name"))
            .collect::<Vec<_>>()
            .join("/");
        let path = f.to_str().expect("UTF-8 path");
        writeln!(
            code,
            "    ({key:?}, include_bytes!({path:?}), {:?}),",
            mime(f)
        )
        .unwrap();
    }
    code.push_str("];\n");
    // The page-world script (Task 45g, `inject.rs`): dist/pap-outside.js,
    // which no page serves. A dist without it reads no page.
    let outside = dist.join("pap-outside.js");
    if outside.is_file() {
        println!("cargo:rerun-if-changed={}", outside.display());
        let path = outside.to_str().expect("UTF-8 path");
        writeln!(
            code,
            "/// The page-world script, `dist/pap-outside.js`.\npub static PAP_OUTSIDE_JS: &str = include_str!({path:?});"
        )
        .unwrap();
    } else {
        println!(
            "cargo:warning=no {} in the UI build: no page will be read",
            outside.display()
        );
        code.push_str(
            "/// No page-world script in this UI build.\npub static PAP_OUTSIDE_JS: &str = \"\";\n",
        );
    }
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("assets.rs");
    fs::write(out, code).expect("write assets.rs");
}
