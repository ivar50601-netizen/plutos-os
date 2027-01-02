#![allow(clippy::type_complexity)]
//! The Snap Store source, against `fake_snapd.py` on a temp socket, recorded fixtures for the
//! store's public endpoint, a stub for the apt side and a stub for the network.
#[path = "../src/events.rs"]
#[allow(dead_code)]
mod events;
#[path = "../src/protocol.rs"]
#[allow(dead_code)]
mod protocol;
#[path = "../src/ratings.rs"]
#[allow(dead_code)]
mod ratings;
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
use snap::{AptSide, Config, SnapBackend};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use web::{Fetch, FetchError, sha_hex};

const STORE: &str = "https://api.snapcraft.io/v2/snaps/find";
const VLC_ICON: &str = "https://dashboard.snapcraft.io/site_media/appmedia/2016/07/vlc.png";
const HTTP_ICON: &str = "http://example.invalid/insecure.png";

fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}
fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(tests_dir().join("fixtures").join(name)).unwrap()
}

// ---- a short temp dir (unix socket paths are short on macOS) ----
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "pks{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn p(&self, f: &str) -> PathBuf {
        self.0.join(f)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- the fake snapd process ----
struct Fake(Child);
impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn start_fake(sock: &Path, log: &Path, mode: &str) -> Fake {
    let child = Command::new("python3")
        .arg(tests_dir().join("fake_snapd.py"))
        .arg(sock)
        .arg(tests_dir().join("fixtures"))
        .arg(log)
        .arg(mode)
        .stdout(Stdio::null())
        .spawn()
        .expect("python3 to run the fake snapd");
    // The socket file appears at bind(), before listen(): a connect in that
    // gap is refused and the backend would find snapd "not there". Wait until
    // a connection is accepted (the fake ignores one that sends nothing).
    let t = Instant::now();
    while std::os::unix::net::UnixStream::connect(sock).is_err() {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "fake snapd did not come up"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    Fake(child)
}
fn log_lines(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

// ---- the apt side: a stub that records what it was asked to install ----
#[derive(Clone, Default)]
struct StubApt {
    installs: Arc<Mutex<Vec<String>>>,
    fail: Option<SourceError>,
    on_install: Option<Arc<dyn Fn() + Send + Sync>>,
}
impl AptSide for StubApt {
    fn download_size(&self, pkg: &str) -> Result<u64, SourceError> {
        assert_eq!(pkg, "snapd");
        Ok(12_345_678)
    }
    fn install(&self, pkg: &str, progress: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        self.installs.lock().unwrap().push(pkg.to_string());
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        progress(Progress {
            step: "apt".into(),
            percent: Some(100),
        });
        if let Some(f) = &self.on_install {
            f();
        }
        Ok(())
    }
}

// ---- the network: answers by url prefix, and a record of every request ----
#[derive(Clone, Default)]
struct Net {
    answers: Arc<Mutex<Vec<(String, Result<Vec<u8>, FetchError>)>>>,
    seen: Arc<Mutex<Vec<(String, bool, usize)>>>,
}
impl Net {
    fn on(&self, prefix: &str, a: Result<Vec<u8>, FetchError>) -> &Net {
        let mut v = self.answers.lock().unwrap();
        v.retain(|(p, _)| p != prefix);
        v.push((prefix.to_string(), a));
        self
    }
    fn fetcher(&self) -> web::Fetcher {
        let me = self.clone();
        Arc::new(move |r: &Fetch| {
            me.seen
                .lock()
                .unwrap()
                .push((r.url.to_string(), r.store_header, r.max_bytes));
            for (pre, a) in me.answers.lock().unwrap().iter() {
                if r.url.starts_with(pre) {
                    return a.clone();
                }
            }
            Err(FetchError::Offline)
        })
    }
    fn urls(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.0.clone())
            .collect()
    }
}

fn png() -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    v.extend_from_slice(&[0u8; 64]);
    v
}
fn jpeg() -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xe0];
    v.extend_from_slice(&[0u8; 64]);
    v
}

struct Rig {
    _dir: Dir,
    sock: PathBuf,
    log: PathBuf,
    icons: PathBuf,
    net: Net,
    apt: StubApt,
}
impl Rig {
    fn new() -> Rig {
        let dir = Dir::new();
        let net = Net::default();
        net.on(VLC_ICON, Ok(png()));
        Rig {
            sock: dir.p("s"),
            log: dir.p("log"),
            icons: dir.p("icons"),
            _dir: dir,
            net,
            apt: StubApt::default(),
        }
    }
    fn config(&self) -> Config {
        Config {
            socket: self.sock.clone(),
            store_url: STORE.to_string(),
            icon_dir: self.icons.clone(),
            fetch: self.net.fetcher(),
            snapd_wait: Duration::from_millis(600),
            poll: Duration::from_millis(10),
            change_timeout: Duration::from_secs(30),
        }
    }
    fn backend(&self) -> SnapBackend {
        SnapBackend::with_config(self.config(), Box::new(self.apt.clone()))
    }
    fn fake(&self, mode: &str) -> Fake {
        start_fake(&self.sock, &self.log, mode)
    }
    fn installs(&self) -> Vec<String> {
        self.apt.installs.lock().unwrap().clone()
    }
}
fn snap_ref(id: &str) -> AppRef {
    AppRef {
        source: Source::Snap,
        id: id.to_string(),
    }
}
fn by_id<'a>(v: &'a [AppEntry], id: &str) -> &'a AppEntry {
    v.iter().find(|e| e.app.id == id).unwrap_or_else(|| {
        panic!(
            "no {id} in {:?}",
            v.iter().map(|e| &e.app.id).collect::<Vec<_>>()
        )
    })
}

#[test]
fn find_parses_confinement_publisher_and_sizes() {
    let r = Rig::new();
    let _f = r.fake("done");
    let b = r.backend();
    let found = b.search("vlc", 10).unwrap();
    // the base snap and the badly named one are dropped
    let ids: Vec<&str> = found.iter().map(|e| e.app.id.as_str()).collect();
    assert_eq!(ids, vec!["vlc", "fancy-editor"]);
    let v = by_id(&found, "vlc");
    assert_eq!(v.name, "VLC");
    assert_eq!(v.summary, "The ultimate media player");
    assert_eq!(v.publisher.as_deref(), Some("VideoLAN"));
    assert!(v.verified);
    assert_eq!(v.version, "3.0.24-rc1");
    assert_eq!(v.download_size, 277_643_264);
    assert_eq!(v.installed_size, 620_756_992);
    assert_eq!(
        v.updated_unix,
        Some(1_772_446_530),
        "stable channel release time"
    );
    assert_eq!(v.categories, vec!["photo-and-video".to_string()]);
    let f = by_id(&found, "fancy-editor");
    assert!(!f.verified);
    assert_eq!(f.publisher.as_deref(), Some("Someone"));
    assert_eq!(f.installed_size, 0);
    assert_eq!(f.updated_unix, None);
    // snapd was asked, the store was not
    assert!(
        log_lines(&r.log)
            .iter()
            .any(|l| l.starts_with("GET /v2/find?q=vlc"))
    );
    assert!(r.net.urls().iter().all(|u| !u.starts_with(STORE)));
    // confinement shows in the permissions of a plan
    let strict = b.plan(&snap_ref("vlc")).unwrap();
    assert!(!strict.needs_snapd);
    assert_eq!(strict.download_size, 277_643_264);
    assert_eq!(strict.installed_size, 620_756_992);
    assert!(
        strict
            .permissions
            .iter()
            .all(|p| p.level != pikko_appsrc::Level::Strong)
    );
    assert!(!strict.permissions.is_empty());
    let classic = b.plan(&snap_ref("fancy-editor")).unwrap();
    assert!(classic.permissions[0].words.starts_with("Not sandboxed"));
    assert_eq!(classic.permissions[0].level, pikko_appsrc::Level::Strong);
    assert!(
        log_lines(&r.log)
            .iter()
            .any(|l| l.starts_with("GET /v2/find?name=fancy-editor"))
    );
    // a plan changes nothing
    assert!(!log_lines(&r.log).iter().any(|l| l.starts_with("POST")));
}

#[test]
fn store_find_fixture_parses_without_snapd() {
    let r = Rig::new();
    r.net.on(STORE, Ok(fixture("store-find.json")));
    let found = r.backend().search("vlc", 10).unwrap();
    let ids: Vec<&str> = found.iter().map(|e| e.app.id.as_str()).collect();
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert_eq!(ids[0], "vlc");
    let v = by_id(&found, "vlc");
    assert_eq!(v.name, "VLC");
    assert!(v.verified);
    assert_eq!(v.publisher.as_deref(), Some("VideoLAN"));
    assert_eq!(v.download_size, 277_643_264);
    assert_eq!(v.version, "3.0.24-rc1");
    assert_eq!(v.categories, vec!["photo-and-video".to_string()]);
    assert_eq!(
        v.updated_unix, None,
        "the public endpoint carries no release time"
    );
    assert!(
        !by_id(&found, "mjpg-streamer").verified,
        "starred is not verified"
    );
    // the request: the public endpoint, the series header, the fields we read, nothing installed
    let seen = r.net.seen.lock().unwrap().clone();
    let (url, header, _) = &seen[0];
    assert!(url.starts_with(&format!("{STORE}?q=vlc")), "{url}");
    assert!(url.contains("fields="));
    assert!(*header, "Snap-Device-Series header");
    assert!(r.installs().is_empty());
    assert!(!r.sock.exists());
}

#[test]
fn plan_without_snapd_lists_the_snapd_step_and_both_sizes() {
    let r = Rig::new();
    r.net.on(STORE, Ok(fixture("store-find.json")));
    let p = r.backend().plan(&snap_ref("vlc")).unwrap();
    assert!(p.needs_snapd);
    assert_eq!(
        p.steps,
        vec![
            "Install the Snap service".to_string(),
            "Install VLC".to_string()
        ]
    );
    assert_eq!(p.download_size, 12_345_678 + 277_643_264);
    assert_eq!(p.name, "VLC");
    assert!(r.installs().is_empty(), "a plan installs nothing");
    assert!(!r.sock.exists());
}

#[test]
fn install_polls_the_change_until_done() {
    let r = Rig::new();
    let _f = r.fake("done");
    let b = r.backend();
    let mut steps: Vec<Progress> = Vec::new();
    b.install(&snap_ref("vlc"), &mut |p| steps.push(p)).unwrap();
    let log = log_lines(&r.log);
    assert!(
        log.contains(&"POST /v2/snaps/vlc {\"action\":\"install\"}".to_string()),
        "{log:?}"
    );
    assert!(
        log.iter()
            .filter(|l| l.starts_with("GET /v2/changes/42"))
            .count()
            >= 2,
        "{log:?}"
    );
    assert!(!steps.is_empty());
    assert!(steps.iter().any(|p| p.percent == Some(50)), "{steps:?}");
    assert!(r.installs().is_empty(), "snapd was already there");
    let listed: Vec<InstalledApp> = b.installed().unwrap();
    assert_eq!(
        listed.iter().map(|a| a.app.id.as_str()).collect::<Vec<_>>(),
        vec!["vlc"]
    );
    b.uninstall(&snap_ref("vlc")).unwrap();
    assert!(log_lines(&r.log).contains(&"POST /v2/snaps/vlc {\"action\":\"remove\"}".to_string()));
    assert!(b.installed().unwrap().is_empty());
}

#[test]
fn change_error_maps_to_plain_words() {
    let r = Rig::new();
    let f = r.fake("error");
    let e = r
        .backend()
        .install(&snap_ref("vlc"), &mut |_| {})
        .unwrap_err();
    assert_eq!(e, SourceError::Offline);
    assert!(!e.to_string().contains("dial tcp"));
    drop(f);
    let r = Rig::new();
    let _f = r.fake("nospace");
    let e = r
        .backend()
        .install(&snap_ref("vlc"), &mut |_| {})
        .unwrap_err();
    assert_eq!(e, SourceError::DiskFull);
    assert_eq!(e.to_string(), "There isn't enough space.");
}

#[test]
fn a_change_that_never_ends_is_interrupted_at_the_timeout() {
    let r = Rig::new();
    let _f = r.fake("stuck");
    let mut cfg = r.config();
    cfg.change_timeout = Duration::from_millis(150);
    let b = SnapBackend::with_config(cfg, Box::new(r.apt.clone()));
    let e = b.install(&snap_ref("vlc"), &mut |_| {}).unwrap_err();
    assert_eq!(e, SourceError::Interrupted);
}

#[test]
fn install_after_snapd_step_failure_installs_nothing_else() {
    let mut r = Rig::new();
    r.apt.fail = Some(SourceError::Denied);
    let e = r
        .backend()
        .install(&snap_ref("vlc"), &mut |_| {})
        .unwrap_err();
    assert_eq!(e, SourceError::Denied);
    assert_eq!(r.installs(), vec!["snapd".to_string()]);
    assert!(!r.log.exists(), "no snapd request was made");
    assert!(r.net.urls().is_empty());
}

#[test]
fn snapd_socket_that_never_appears_installs_no_app() {
    let r = Rig::new();
    let e = r
        .backend()
        .install(&snap_ref("vlc"), &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, SourceError::Other(_)), "{e:?}");
    assert!(e.to_string().contains("Snap service"), "{e}");
    assert_eq!(r.installs(), vec!["snapd".to_string()]);
    assert!(!r.log.exists());
}

#[test]
fn first_snap_install_installs_snapd_then_the_app() {
    let mut r = Rig::new();
    let (sock, log) = (r.sock.clone(), r.log.clone());
    let holder: Arc<Mutex<Option<Fake>>> = Arc::new(Mutex::new(None));
    let h2 = holder.clone();
    // the package install brings the socket up, as systemd's socket unit would
    r.apt.on_install = Some(Arc::new(move || {
        *h2.lock().unwrap() = Some(start_fake(&sock, &log, "done"));
    }));
    let mut steps = Vec::new();
    r.backend()
        .install(&snap_ref("vlc"), &mut |p| steps.push(p.step))
        .unwrap();
    assert_eq!(r.installs(), vec!["snapd".to_string()]);
    assert!(log_lines(&r.log).contains(&"POST /v2/snaps/vlc {\"action\":\"install\"}".to_string()));
    assert!(
        steps.iter().any(|s| s.contains("Snap service")),
        "{steps:?}"
    );
}

#[test]
fn snapd_installed_but_app_failed_says_so() {
    let mut r = Rig::new();
    let (sock, log) = (r.sock.clone(), r.log.clone());
    let holder: Arc<Mutex<Option<Fake>>> = Arc::new(Mutex::new(None));
    let h2 = holder.clone();
    r.apt.on_install = Some(Arc::new(move || {
        *h2.lock().unwrap() = Some(start_fake(&sock, &log, "error"));
    }));
    let e = r
        .backend()
        .install(&snap_ref("vlc"), &mut |_| {})
        .unwrap_err();
    assert_eq!(e, SourceError::SnapdReadyAppFailed);
    assert_eq!(
        e.to_string(),
        "The Snap service is installed. The app isn't yet. Please try again."
    );
    assert_eq!(e.kind(), "snapd_ready_app_failed");
    assert_eq!(r.installs(), vec!["snapd".to_string()]);
}

struct Rest;
impl SourceBackend for Rest {
    fn source(&self) -> Source {
        Source::Apt
    }
    fn refresh(&self) -> Result<(), SourceError> {
        Ok(())
    }
    fn search(&self, _q: &str, _l: usize) -> Result<Vec<AppEntry>, SourceError> {
        Ok(vec![AppEntry::new(
            AppRef {
                source: Source::Apt,
                id: "vlc".into(),
            },
            "VLC media player",
            "From Ubuntu",
        )])
    }
    fn plan(&self, _a: &AppRef) -> Result<InstallPlan, SourceError> {
        Err(SourceError::NotFound)
    }
    fn install(&self, _a: &AppRef, _p: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        Ok(())
    }
    fn uninstall(&self, _a: &AppRef) -> Result<(), SourceError> {
        Ok(())
    }
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        Ok(vec![])
    }
}

#[test]
fn search_with_no_snapd_and_no_network_marks_snap_unavailable_and_the_rest_still_answer() {
    let r = Rig::new(); // no socket, and the store url answers "offline"
    let backends: Vec<Box<dyn SourceBackend>> = vec![Box::new(Rest), Box::new(r.backend())];
    let mut out: Vec<u8> = Vec::new();
    let code = protocol::run(
        &["search".into(), "vlc".into()],
        &backends,
        &no_shelf(),
        &mut out,
    );
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(code, 0, "{text}");
    assert!(
        lines
            .iter()
            .any(|l| l["source_error"]["source"] == "snap"
                && l["source_error"]["kind"] == "unavailable"),
        "{text}"
    );
    let last = lines.last().unwrap();
    assert_eq!(last["ok"][0]["name"], "VLC media player");
    assert!(r.installs().is_empty());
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

fn icon_rig(icon: Result<Vec<u8>, FetchError>) -> (Rig, Vec<AppEntry>) {
    let r = Rig::new();
    let _f = r.fake("done");
    r.net.on(VLC_ICON, icon);
    let found = r.backend().search("vlc", 10).unwrap();
    (r, found)
}
fn icon_files(r: &Rig) -> usize {
    std::fs::read_dir(&r.icons).map(|d| d.count()).unwrap_or(0)
}

#[test]
fn good_icons_land_in_the_cache_under_the_hash_of_their_url() {
    let (r, found) = icon_rig(Ok(jpeg()));
    let want = r.icons.join(format!("{}.png", sha_hex(VLC_ICON)));
    assert_eq!(by_id(&found, "vlc").icon.as_deref(), Some(want.as_path()));
    assert_eq!(std::fs::read(&want).unwrap(), jpeg());
    let (r, found) = icon_rig(Ok(png()));
    assert!(by_id(&found, "vlc").icon.as_ref().unwrap().is_file());
    assert_eq!(icon_files(&r), 1);
    // the icon request is capped at 200 KB and sends no store header
    let seen = r.net.seen.lock().unwrap().clone();
    let icon = seen.iter().find(|s| s.0 == VLC_ICON).unwrap();
    assert!(icon.2 <= 200 * 1024 + 1);
    assert!(!icon.1);
}

#[test]
fn non_image_icon_dropped() {
    for body in [
        b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>".to_vec(),
        b"<html>not an image</html>".to_vec(),
        vec![],
    ] {
        let (r, found) = icon_rig(Ok(body));
        assert!(by_id(&found, "vlc").icon.is_none());
        assert_eq!(icon_files(&r), 0);
    }
}

#[test]
fn oversized_icon_dropped() {
    let mut big = png();
    big.resize(200 * 1024 + 1, 0);
    let (r, found) = icon_rig(Ok(big));
    assert!(by_id(&found, "vlc").icon.is_none());
    assert_eq!(icon_files(&r), 0);
    let (r, found) = icon_rig(Err(FetchError::TooBig));
    assert!(by_id(&found, "vlc").icon.is_none());
    assert_eq!(icon_files(&r), 0);
    assert_eq!(found.len(), 2, "the search itself still answered");
}

#[test]
fn http_icon_url_ignored() {
    let (r, found) = icon_rig(Ok(png()));
    assert!(by_id(&found, "fancy-editor").icon.is_none());
    assert!(
        !r.net.urls().iter().any(|u| u == HTTP_ICON),
        "an http url is never requested"
    );
}

#[test]
fn snap_name_validated_before_any_request() {
    let r = Rig::new();
    let b = r.backend();
    let wrong_source = AppRef {
        source: Source::Apt,
        id: "vlc".into(),
    };
    for bad in [
        snap_ref("a/b"),
        snap_ref("a b"),
        snap_ref("../x"),
        snap_ref(""),
        wrong_source,
    ] {
        assert_eq!(b.plan(&bad).unwrap_err(), SourceError::NotFound, "{bad:?}");
        assert_eq!(
            b.install(&bad, &mut |_| {}).unwrap_err(),
            SourceError::NotFound
        );
        assert_eq!(b.uninstall(&bad).unwrap_err(), SourceError::NotFound);
    }
    assert!(!r.log.exists());
    assert!(r.net.urls().is_empty());
    assert!(r.installs().is_empty());
}

#[test]
fn helper_never_installs_snapd_for_search() {
    let r = Rig::new();
    r.net.on(STORE, Ok(fixture("store-find.json")));
    let b = r.backend();
    b.search("vlc", 5).unwrap();
    b.refresh().unwrap();
    assert!(b.installed().unwrap().is_empty(), "no snapd means no snaps");
    assert_eq!(
        b.uninstall(&snap_ref("vlc")).unwrap_err(),
        SourceError::Unavailable(Source::Snap)
    );
    assert!(b.plan(&snap_ref("vlc")).is_ok());
    assert!(r.installs().is_empty());
    assert!(!r.sock.exists());
}

#[test]
fn a_query_is_percent_encoded() {
    let r = Rig::new();
    r.net.on(STORE, Ok(fixture("store-find.json")));
    r.backend().search("a&b c/é", 5).unwrap();
    let url = r
        .net
        .urls()
        .into_iter()
        .find(|u| u.starts_with(STORE))
        .unwrap();
    assert!(url.contains("q=a%26b%20c%2F%C3%A9"), "{url}");
}

#[test]
fn details_from_the_store_are_plain_text_with_the_banner_first() {
    let r = Rig::new();
    r.net.on(STORE, Ok(fixture("snap-featured.json")));
    let ids = ["paint-box".to_string(), "not-there".to_string()];
    let d = r.backend().details(&ids).unwrap();
    assert_eq!(d.len(), 1, "one that isn't there is left out");
    let d = &d[0];
    assert_eq!(d.entry.name, "Paint box");
    assert_eq!(d.license.as_deref(), Some("GPL-3.0"));
    let text: Vec<&str> = d.description.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(text, ["Paint with <b>real</b> brushes.", "Ink", "Chalk"]);
    assert!(d.pictures[0].files[0].url.ends_with("/banner.png"));
    assert_eq!(d.pictures.len(), 2);
    assert!(d.releases.is_empty(), "the Snap Store has no release notes");
}
