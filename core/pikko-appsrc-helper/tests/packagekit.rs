//! The Ubuntu source, against a fake PackageKit on a private connection and a small
//! DEP-11 AppStream catalogue written to a temp folder.
#[path = "../src/packagekit.rs"]
#[allow(dead_code)]
mod packagekit;

#[path = "fake_packagekit.rs"]
mod fake;

use fake::*;
use packagekit::{Config, PackageKitBackend};
use pikko_appsrc::{AppRef, Level, Progress, Source, SourceBackend, SourceError};
use std::path::{Path, PathBuf};

const YAML: &str = r#"---
File: DEP-11
Version: '1.0'
Origin: resolute-main
MediaBaseUrl: https://example.invalid/media
---
Type: desktop-application
ID: org.example.FakeApp.desktop
Package: fakeapp
Name:
  C: Fake App
  de: Falsche App
Summary:
  C: A fake app for tests
ProjectLicense: MIT
Developer:
  name:
    C: Fake makers
Description:
  C: >-
    <p>Does   nothing &amp; does it well.</p>
    <ul><li>Quickly</li></ul>
  de: <p>Nichts</p>
Screenshots:
  - default: true
    caption:
      C: The window
    thumbnails:
      - url: org/example/fake/image-1_752x423.png
        width: 752
        height: 423
    source-image:
      url: org/example/fake/image-1_orig.png
      width: 1600
      height: 900
Releases:
  - version: '1.1'
    unix-timestamp: 1700000000
  - version: '1.10'
    unix-timestamp: 1766016000
    description:
      C: <p>Even less.</p>
Categories:
  - Utility
  - Office
Icon:
  cached:
    - name: fakeapp_fakeapp.png
      width: 64
      height: 64
---
Type: addon
ID: org.example.FakeAddon
Package: fakeapp-data
Name:
  C: Fake data
Summary:
  C: Not an app
---
Type: desktop-application
ID: org.example.Installed.desktop
Package: installedapp
Name:
  C: Installed App
Summary:
  C: An app already here
"#;

fn write_catalogue(gz: bool) -> tempdir::Dir {
    let d = tempdir::Dir::new();
    let yaml = d.path().join("yaml");
    std::fs::create_dir_all(&yaml).unwrap();
    if gz {
        use std::io::Write;
        let f = std::fs::File::create(yaml.join("main_dep11_Components-amd64.yml.gz")).unwrap();
        let mut w = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        w.write_all(YAML.as_bytes()).unwrap();
        w.finish().unwrap();
    } else {
        std::fs::write(yaml.join("main.yml"), YAML).unwrap();
    }
    let icons = d.path().join("icons/resolute-main/64x64");
    std::fs::create_dir_all(&icons).unwrap();
    std::fs::write(icons.join("fakeapp_fakeapp.png"), b"\x89PNG fake").unwrap();
    d
}

mod tempdir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    pub struct Dir(PathBuf);
    impl Dir {
        pub fn new() -> Dir {
            let p = std::env::temp_dir().join(format!(
                "pikko-pk-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn backend(f: &Fake, root: &Path) -> PackageKitBackend {
    PackageKitBackend::with_config(Config {
        bus_address: f.endpoint.address.clone(),
        p2p: f.endpoint.p2p,
        catalogue_roots: vec![root.to_path_buf()],
        stock_icon_roots: vec![],
    })
}

fn app(id: &str) -> AppRef {
    AppRef {
        source: Source::Apt,
        id: id.to_string(),
    }
}

fn calls_starting(f: &Fake, p: &str) -> Vec<String> {
    f.calls().into_iter().filter(|c| c.starts_with(p)).collect()
}

#[test]
fn search_names_maps_to_entries_with_appstream_icons() {
    for gz in [false, true] {
        let cat = write_catalogue(gz);
        let f = start(Scenario::default(), true);
        let b = backend(&f, cat.path());
        let found = b.search("fake", 10).unwrap();
        assert_eq!(found.len(), 1, "gz={gz}: {found:?}");
        let e = &found[0];
        assert_eq!(e.app, app("fakeapp"));
        assert_eq!(e.name, "Fake App", "the C name, not another language");
        assert_eq!(e.summary, "A fake app for tests");
        assert_eq!(e.categories, vec!["Utility", "Office"]);
        assert_eq!(e.version, "1.2.3");
        assert_eq!(e.download_size, 1_000_000, "sizes come from PackageKit");
        let icon: PathBuf = e.icon.clone().expect("an icon");
        assert!(icon.is_file(), "{icon:?} is a file in the local cache");
        assert!(icon.starts_with(cat.path()));
        assert!(calls_starting(&f, "SearchNames").len() == 1);
    }
}

#[test]
fn libraries_without_a_desktop_component_never_appear() {
    let cat = write_catalogue(false);
    let f = start(Scenario::default(), true);
    let found = backend(&f, cat.path()).search("fake", 10).unwrap();
    let ids: Vec<&str> = found.iter().map(|e| e.app.id.as_str()).collect();
    // libfake1 has no component at all; fakeapp-data has one of another type.
    assert_eq!(ids, vec!["fakeapp"]);
}

#[test]
fn search_without_any_appstream_data_falls_back_to_the_gui_filter() {
    let empty = tempdir::Dir::new();
    let f = start(Scenario::default(), true);
    let found = backend(&f, empty.path()).search("fake", 10).unwrap();
    let ids: Vec<&str> = found.iter().map(|e| e.app.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["fakeapp"],
        "the library is left out by the gui filter"
    );
    assert!(found[0].icon.is_none(), "generic icon");
    assert_eq!(found[0].summary, "A fake app");
    let search = &calls_starting(&f, "SearchNames")[0];
    assert!(search.contains("filter="));
    let filter: u64 = search
        .split("filter=")
        .nth(1)
        .unwrap()
        .split(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(filter & (1 << 6) != 0, "gui bit set: {filter}");
}

#[test]
fn plan_sums_simulated_dependencies() {
    let cat = write_catalogue(false);
    let f = start(Scenario::default(), true);
    let plan = backend(&f, cat.path()).plan(&app("fakeapp")).unwrap();
    assert_eq!(plan.name, "Fake App");
    // fakeapp 1_000_000 plus fakeapp-data 500_000
    assert_eq!(plan.download_size, 1_500_000);
    assert!(!plan.needs_snapd);
    assert_eq!(plan.permissions.len(), 1);
    assert_eq!(plan.permissions[0].level, Level::Strong);
    assert!(plan.permissions[0].words.starts_with("Not sandboxed"));
    let installs = calls_starting(&f, "InstallPackages");
    assert_eq!(installs.len(), 1);
    assert!(
        installs[0].contains("flags=") && {
            let flags: u64 = installs[0]
                .split("flags=")
                .nth(1)
                .unwrap()
                .split(':')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            flags & (1 << 2) != 0
        },
        "the simulate flag is set: {installs:?}"
    );
    assert!(calls_starting(&f, "RemovePackages").is_empty());
}

#[test]
fn install_maps_progress_and_finished() {
    let cat = write_catalogue(false);
    let f = start(Scenario::default(), true);
    let mut seen: Vec<Progress> = Vec::new();
    backend(&f, cat.path())
        .install(&app("fakeapp"), &mut |p| seen.push(p))
        .unwrap();
    assert!(
        seen.iter()
            .any(|p| p.step == "Downloading" && p.percent == Some(40)),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|p| p.step == "Installing" && p.percent == Some(100)),
        "{seen:?}"
    );
    let installs = calls_starting(&f, "InstallPackages");
    assert_eq!(installs.len(), 1);
    let flags: u64 = installs[0]
        .split("flags=")
        .nth(1)
        .unwrap()
        .split(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(flags & (1 << 2), 0, "a real install is not a simulation");
    assert!(flags & (1 << 1) != 0, "only trusted packages");
    assert!(
        f.calls()
            .iter()
            .any(|c| c.starts_with("SetHints:") && c.contains("interactive=true")),
        "polkit needs the interactive hint to show its window: {:?}",
        f.calls()
    );
}

fn install_fails_with(code: u32) -> (SourceError, Vec<String>) {
    let cat = write_catalogue(false);
    let f = start(
        Scenario {
            fail_with: Some(code),
            ..Scenario::default()
        },
        true,
    );
    let e = backend(&f, cat.path())
        .install(&app("fakeapp"), &mut |_| {})
        .unwrap_err();
    (e, f.calls())
}

#[test]
fn no_network_maps_to_offline() {
    assert_eq!(install_fails_with(ERR_NO_NETWORK).0, SourceError::Offline);
}

#[test]
fn not_authorized_maps_to_denied() {
    assert_eq!(
        install_fails_with(ERR_NOT_AUTHORIZED).0,
        SourceError::Denied
    );
}

#[test]
fn lock_maps_to_busy() {
    assert_eq!(install_fails_with(ERR_CANNOT_GET_LOCK).0, SourceError::Busy);
}

#[test]
fn cancelled_maps_to_interrupted() {
    assert_eq!(
        install_fails_with(ERR_TRANSACTION_CANCELLED).0,
        SourceError::Interrupted
    );
}

#[test]
fn full_disk_and_missing_package_map_too() {
    assert_eq!(
        install_fails_with(ERR_NO_SPACE_ON_DEVICE).0,
        SourceError::DiskFull
    );
    assert_eq!(
        install_fails_with(ERR_PACKAGE_NOT_FOUND).0,
        SourceError::NotFound
    );
}

#[test]
fn any_other_error_is_other_and_keeps_packagekits_text_out() {
    let (e, _) = install_fails_with(ERR_INTERNAL);
    let SourceError::Other(msg) = &e else {
        panic!("{e:?}")
    };
    assert!(
        !msg.contains("SECRET") && !msg.contains("dpkg") && !msg.contains("lock"),
        "{msg}"
    );
    assert!(!e.to_string().contains("SECRET"));
}

#[test]
fn remove_with_dependents_refuses_in_plain_words() {
    let cat = write_catalogue(false);
    let f = start(
        Scenario {
            has_dependents: true,
            ..Scenario::default()
        },
        true,
    );
    let e = backend(&f, cat.path())
        .uninstall(&app("installedapp"))
        .unwrap_err();
    let SourceError::Other(msg) = &e else {
        panic!("{e:?}")
    };
    assert!(msg.contains("Other apps need"), "{msg}");
    assert!(!msg.contains("SECRET"));
    let removes = calls_starting(&f, "RemovePackages");
    assert_eq!(removes.len(), 1);
    assert!(
        removes[0].contains("allow_deps=false") && removes[0].contains("autoremove=false"),
        "{removes:?}"
    );
    assert!(
        removes[0].contains("installedapp;2.0;amd64;installed:ubuntu"),
        "the installed id: {removes:?}"
    );
}

#[test]
fn remove_without_dependents_succeeds() {
    let cat = write_catalogue(false);
    let f = start(Scenario::default(), true);
    backend(&f, cat.path())
        .uninstall(&app("installedapp"))
        .unwrap();
    // an app that is not installed is simply not found
    let e = backend(&f, cat.path())
        .uninstall(&app("fakeapp"))
        .unwrap_err();
    assert_eq!(e, SourceError::NotFound);
}

#[test]
fn installed_lists_only_apps() {
    let cat = write_catalogue(false);
    let f = start(Scenario::default(), true);
    let list = backend(&f, cat.path()).installed().unwrap();
    let ids: Vec<&str> = list.iter().map(|i| i.app.id.as_str()).collect();
    assert_eq!(ids, vec!["installedapp"]);
    assert_eq!(list[0].name, "Installed App");
}

#[test]
fn option_looking_package_name_refused() {
    let cat = write_catalogue(false);
    let f = start(Scenario::default(), true);
    let b = backend(&f, cat.path());
    for bad in ["-oAPT::Get::Assume-Yes=true", "a b", "--help", "x;y"] {
        assert_eq!(
            b.plan(&app(bad)).unwrap_err(),
            SourceError::NotFound,
            "{bad}"
        );
        assert_eq!(
            b.install(&app(bad), &mut |_| {}).unwrap_err(),
            SourceError::NotFound,
            "{bad}"
        );
        assert_eq!(
            b.uninstall(&app(bad)).unwrap_err(),
            SourceError::NotFound,
            "{bad}"
        );
    }
    assert!(
        f.calls().is_empty(),
        "nothing reached PackageKit: {:?}",
        f.calls()
    );
}

#[test]
fn no_packagekit_on_the_bus_says_unavailable() {
    let cat = write_catalogue(false);
    // a bus (or socket) is there, but nothing answers as PackageKit
    let f = start(Scenario::default(), false);
    let b = backend(&f, cat.path());
    assert_eq!(
        b.search("fake", 5).unwrap_err(),
        SourceError::Unavailable(Source::Apt)
    );
    assert_eq!(
        b.plan(&app("fakeapp")).unwrap_err(),
        SourceError::Unavailable(Source::Apt)
    );
    assert_eq!(
        b.installed().unwrap_err(),
        SourceError::Unavailable(Source::Apt)
    );
    // and no bus at all
    let none = PackageKitBackend::with_config(Config {
        bus_address: "unix:path=/nonexistent/pikko-test-bus".into(),
        p2p: false,
        catalogue_roots: vec![cat.path().to_path_buf()],
        stock_icon_roots: vec![],
    });
    assert_eq!(
        none.search("fake", 5).unwrap_err(),
        SourceError::Unavailable(Source::Apt)
    );
}

#[test]
fn details_come_from_the_catalogue_without_asking_packagekit() {
    let d = write_catalogue(true);
    let backend = PackageKitBackend::with_config(Config {
        bus_address: "unix:path=/nonexistent/bus".into(),
        p2p: false,
        catalogue_roots: vec![d.path().to_path_buf()],
        stock_icon_roots: vec![],
    });
    let ids = ["installedapp".to_string(), "fakeapp".into(), "gone".into()];
    let found = backend.details(&ids).unwrap();
    let names: Vec<&str> = found.iter().map(|d| d.entry.name.as_str()).collect();
    assert_eq!(
        names,
        ["Installed App", "Fake App"],
        "in the order asked for"
    );
    let f = &found[1];
    let text: Vec<&str> = f.description.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(text, ["Does nothing & does it well.", "Quickly"]);
    assert_eq!(f.entry.publisher.as_deref(), Some("Fake makers"));
    assert_eq!(f.license.as_deref(), Some("MIT"));
    assert_eq!(f.releases[0].version, "1.10");
    assert_eq!(f.releases[0].notes[0].text, "Even less.");
    assert_eq!(
        f.pictures[0].best(700).unwrap().url,
        "https://example.invalid/media/org/example/fake/image-1_752x423.png"
    );
    assert_eq!(f.pictures[0].caption, "The window");
}

#[test]
fn details_with_no_catalogue_say_the_source_is_unavailable() {
    let backend = PackageKitBackend::with_config(Config {
        bus_address: "unix:path=/nonexistent/bus".into(),
        p2p: false,
        catalogue_roots: vec!["/nonexistent".into()],
        stock_icon_roots: vec![],
    });
    assert_eq!(
        backend.details(&["fakeapp".to_string()]),
        Err(SourceError::Unavailable(Source::Apt))
    );
}
