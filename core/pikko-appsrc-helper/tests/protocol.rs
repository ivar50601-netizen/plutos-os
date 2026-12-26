//! The helper's fixed command line and JSON-lines output, against fake backends.
#[path = "../src/protocol.rs"]
#[allow(dead_code)]
mod protocol;
#[path = "../src/shelf.rs"]
#[allow(dead_code)]
mod shelf;
#[path = "../src/snap.rs"]
#[allow(dead_code)]
mod snap;
#[path = "../src/web.rs"]
#[allow(dead_code)]
mod web;

use pikko_appsrc::{
    AppEntry, AppRef, InstallPlan, InstalledApp, Progress, Source, SourceBackend, SourceError,
};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fake {
    source: Source,
    fail: Option<SourceError>,
    calls: Arc<AtomicUsize>,
}

impl SourceBackend for Fake {
    fn source(&self) -> Source {
        self.source
    }
    fn refresh(&self) -> Result<(), SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match &self.fail {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
    fn search(&self, q: &str, _l: usize) -> Result<Vec<AppEntry>, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        let id = match self.source {
            Source::Flatpak => "org.example.Fake",
            Source::Snap => "fakesnap",
            Source::Apt => "fakeapt",
        };
        Ok(vec![AppEntry::new(
            AppRef::parse(self.source, id).unwrap(),
            &format!("Fake {q}"),
            "A fake.",
        )])
    }
    fn plan(&self, app: &AppRef) -> Result<InstallPlan, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(InstallPlan {
            app: app.clone(),
            name: "Fake".into(),
            download_size: 10,
            installed_size: 20,
            permissions: vec![],
            answers: vec![],
            needs_snapd: false,
            steps: vec!["Download".into()],
        })
    }
    fn install(&self, _a: &AppRef, p: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        p(Progress {
            step: "Downloading".into(),
            percent: Some(40),
        });
        Ok(())
    }
    fn uninstall(&self, _a: &AppRef) -> Result<(), SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![])
    }
}

/// A shelf that is never asked anything: its network fails the test.
fn no_shelf() -> shelf::Shelf {
    let web = web::Web::new(web::WebConfig {
        fetch: Arc::new(|r: &web::Fetch| panic!("asked for {}", r.url)),
        cache: "/nonexistent".into(),
        budget: std::time::Duration::from_secs(1),
    });
    shelf::Shelf::new(web, 0)
}

fn run(args: &[&str], backends: &[Box<dyn SourceBackend>]) -> (i32, Vec<serde_json::Value>) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    let code = protocol::run(&args, backends, &no_shelf(), &mut out);
    let lines = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("every output line is JSON"))
        .collect();
    (code, lines)
}

fn fakes(calls: &Arc<AtomicUsize>, snap_fail: bool) -> Vec<Box<dyn SourceBackend>> {
    vec![
        Box::new(Fake {
            source: Source::Flatpak,
            fail: None,
            calls: calls.clone(),
        }),
        Box::new(Fake {
            source: Source::Snap,
            fail: snap_fail.then_some(SourceError::Offline),
            calls: calls.clone(),
        }),
    ]
}

#[test]
fn unknown_subcommand_exits_2_with_no_output() {
    let bin = env!("CARGO_BIN_EXE_pikko-appsrc-helper");
    for args in [
        vec!["frobnicate"],
        vec![],
        vec!["installed", "extra"],
        vec!["search"],
        vec!["search", "x", "--limit"],
        vec!["search", "x", "--limit", "31"],
        vec!["search", "x", "--limit", "0"],
        vec!["search", "x", "--bogus", "1"],
        vec!["plan", "flatpak"],
        vec!["install", "flatpak", "org.a.b", "more"],
        vec!["refresh", "everything"],
        vec!["today", "2026-12-25"],
        vec!["category"],
        vec!["category", "games"],
        vec!["category", "../game"],
        vec!["details", "flatpak"],
        vec!["pictures", "flatpak", "../x"],
    ] {
        let o = Command::new(bin).args(&args).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(o.stdout.is_empty(), "{args:?} printed {:?}", o.stdout);
    }
}

#[test]
fn bad_id_refused_before_any_backend_runs() {
    let calls = Arc::new(AtomicUsize::new(0));
    let b = fakes(&calls, false);
    for verb in ["plan", "install", "uninstall", "details", "pictures"] {
        for id in ["org.x; rm -rf ~", "../x", "a b", "org.x"] {
            let (code, lines) = run(&[verb, "flatpak", id], &b);
            assert_eq!(code, 2, "{verb} {id}");
            assert!(lines.is_empty());
        }
    }
    let (code, _) = run(&["install", "apt", "-oAPT::Get::Assume-Yes=true"], &b);
    assert_eq!(code, 2);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "a backend ran");
}

#[test]
fn query_over_100_chars_refused() {
    let calls = Arc::new(AtomicUsize::new(0));
    let b = fakes(&calls, false);
    let long = "a".repeat(101);
    let (code, lines) = run(&["search", &long], &b);
    assert_eq!(code, 2);
    assert!(lines.is_empty());
    let ok = "a".repeat(100);
    let (code, _) = run(&["search", &ok], &b);
    assert_eq!(code, 0);
    let (code, _) = run(&["search", "x", "--limit", "30"], &b);
    assert_eq!(code, 0);
}

#[test]
fn search_prints_source_error_lines_and_still_succeeds() {
    let calls = Arc::new(AtomicUsize::new(0));
    let b = fakes(&calls, true);
    let (code, lines) = run(&["search", "fake"], &b);
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["source_error"]["source"], "snap");
    assert_eq!(lines[0]["source_error"]["kind"], "offline");
    let ok = lines[1]["ok"]
        .as_array()
        .expect("one ok line with the entries");
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0]["name"], "Fake fake");
    assert_eq!(ok[0]["app"]["source"], "flatpak");
}

#[test]
fn search_with_every_source_failing_is_one_error() {
    let b: Vec<Box<dyn SourceBackend>> = vec![Box::new(Fake {
        source: Source::Flatpak,
        fail: Some(SourceError::Offline),
        calls: Arc::new(AtomicUsize::new(0)),
    })];
    let (code, lines) = run(&["search", "fake"], &b);
    assert_eq!(code, 1);
    assert_eq!(lines.last().unwrap()["error"]["kind"], "offline");
    assert_eq!(lines.last().unwrap()["error"]["message"], "You're offline.");
}

#[test]
fn install_streams_progress_then_one_ok() {
    let calls = Arc::new(AtomicUsize::new(0));
    let b = fakes(&calls, false);
    let (code, lines) = run(&["install", "flatpak", "org.example.Fake"], &b);
    assert_eq!(code, 0);
    assert_eq!(lines[0]["progress"]["step"], "Downloading");
    assert_eq!(lines[0]["progress"]["percent"], 40);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1]["ok"], true);
}

#[test]
fn plan_prints_sizes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let b = fakes(&calls, false);
    let (code, lines) = run(&["plan", "flatpak", "org.example.Fake"], &b);
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["ok"]["download_size"], 10);
    assert_eq!(lines[0]["ok"]["installed_size"], 20);
    assert_eq!(lines[0]["ok"]["needs_snapd"], false);
}

#[test]
fn a_source_with_no_backend_is_unavailable() {
    let b: Vec<Box<dyn SourceBackend>> = vec![];
    let (code, lines) = run(&["install", "snap", "firefox"], &b);
    assert_eq!(code, 1);
    assert_eq!(lines[0]["error"]["kind"], "unavailable");
}

#[test]
fn installed_lists_and_exit_is_zero() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (code, lines) = run(&["installed"], &fakes(&calls, false));
    assert_eq!(code, 0);
    assert_eq!(lines.last().unwrap()["ok"].as_array().unwrap().len(), 0);
}

#[test]
fn installed_with_one_source_down_and_the_other_empty_is_an_empty_list_not_an_error() {
    let calls = Arc::new(AtomicUsize::new(0));
    // flatpak answers with nothing installed; snap fails
    struct Down(Arc<AtomicUsize>);
    impl SourceBackend for Down {
        fn source(&self) -> Source {
            Source::Apt
        }
        fn refresh(&self) -> Result<(), SourceError> {
            Err(SourceError::Unavailable(Source::Apt))
        }
        fn search(&self, _: &str, _: usize) -> Result<Vec<AppEntry>, SourceError> {
            Err(SourceError::Unavailable(Source::Apt))
        }
        fn plan(&self, _: &AppRef) -> Result<InstallPlan, SourceError> {
            Err(SourceError::Unavailable(Source::Apt))
        }
        fn install(&self, _: &AppRef, _: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
            Err(SourceError::Unavailable(Source::Apt))
        }
        fn uninstall(&self, _: &AppRef) -> Result<(), SourceError> {
            Err(SourceError::Unavailable(Source::Apt))
        }
        fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(SourceError::Unavailable(Source::Apt))
        }
    }
    let b: Vec<Box<dyn SourceBackend>> = vec![
        Box::new(Fake {
            source: Source::Flatpak,
            fail: None,
            calls: calls.clone(),
        }),
        Box::new(Down(calls.clone())),
    ];
    let (code, lines) = run(&["installed"], &b);
    assert_eq!(code, 0, "{lines:?}");
    assert_eq!(lines[0]["source_error"]["source"], "apt");
    assert_eq!(lines.last().unwrap()["ok"].as_array().unwrap().len(), 0);
}
