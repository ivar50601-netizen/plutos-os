//! Every polkit policy in the repository links to the project's website. The password
//! dialog and `pkaction --verbose` show this link, and `pikkoos.org` doesn't resolve.
//! Lives here because this crate's tests run in the snapup tests; it checks every
//! `.policy` file, not only this crate's.

use std::fs;
use std::path::{Path, PathBuf};

const WEBSITE: &str = "https://plutos-os.com";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `*.policy` file under `dir`, leaving out build output and dependencies.
fn policy_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            if !(name.starts_with('.') || name == "target" || name == "node_modules") {
                policy_files(&path, out);
            }
        } else if kind.is_file() && name.ends_with(".policy") {
            out.push(path);
        }
    }
}

fn all_policies() -> Vec<PathBuf> {
    let mut v = Vec::new();
    policy_files(&repo_root(), &mut v);
    v.sort();
    v
}

#[test]
fn the_known_policy_files_are_found() {
    let root = repo_root().canonicalize().unwrap();
    let found: Vec<String> = all_policies()
        .iter()
        .map(|p| {
            p.canonicalize()
                .unwrap()
                .strip_prefix(&root)
                .unwrap()
                .display()
                .to_string()
        })
        .collect();
    for known in [
        "os/live/org.pikkoos.installer.policy",
        "os/packaging/pikko-convert/org.pikkoos.convert.policy",
        "os/packaging/pikko-os/org.pikkoos.bootctl.policy",
        "os/packaging/pikko-os/org.pikkoos.updates.policy",
        "os/snapup/data/org.pikkoos.snapup.policy",
    ] {
        assert!(found.iter().any(|f| f == known), "{known} not in {found:?}");
    }
}

#[test]
fn no_policy_names_the_old_domain() {
    for p in all_policies() {
        let text = fs::read_to_string(&p).unwrap();
        assert!(
            !text.contains("pikkoos.org"),
            "{} still names pikkoos.org",
            p.display()
        );
    }
}

#[test]
fn every_policy_vendor_url_is_the_website() {
    for p in all_policies() {
        let text = fs::read_to_string(&p).unwrap();
        let urls: Vec<&str> = text
            .split("<vendor_url>")
            .skip(1)
            .map(|rest| rest.split("</vendor_url>").next().unwrap_or("").trim())
            .collect();
        assert!(!urls.is_empty(), "{} has no vendor_url", p.display());
        for u in urls {
            assert_eq!(u, WEBSITE, "{}", p.display());
        }
    }
}
