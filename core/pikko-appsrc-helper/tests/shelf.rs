//! What the store shows first, against saved answers: no test goes online.
#[path = "../src/events.rs"]
#[allow(dead_code)]
mod events;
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

use events::Collection;
use pikko_appsrc::{
    AppEntry, AppRef, Block, BlockKind, Details, InstallPlan, InstalledApp, Picture, PictureFile,
    Progress, Release, Source, SourceBackend, SourceError,
};
use serde_json::{Value, json};
use shelf::{Shelf, utc_day};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use web::{Fetch, FetchError, Web, WebConfig, gunzip, http_fetch, https_host, trim_folder};

/// 25 December 2026, 10:00 UTC.
const NOW: i64 = 1_798_192_800;
const DAY_URL: &str = "https://flathub.org/api/v2/app-picks/app-of-the-day/";
const WEEK_URL: &str = "https://flathub.org/api/v2/app-picks/apps-of-the-week/";
const SNAP_URL: &str = "https://api.snapcraft.io/v2/snaps/find?featured=true&fields=";
const GAMES_URL: &str = "https://flathub.org/api/v2/collection/category/game?page=1&per_page=60";
const GRAPHICS_URL: &str =
    "https://flathub.org/api/v2/collection/category/graphics?page=1&per_page=60";
const POPULAR_URL: &str = "https://flathub.org/api/v2/collection/popular?page=1&per_page=60";
const RATINGS_URL: &str = "https://odrs.gnome.org/1.0/reviews/api/ratings";
const PICTURES: &str = "https://dl.flathub.org/media/";

// ---- a temp folder ----
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("shelf{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- the network: answers by the start of the address, and every address asked ----
type Answers = Vec<(&'static str, Result<Vec<u8>, FetchError>)>;
#[derive(Clone, Default)]
struct Net {
    answers: Arc<Mutex<Answers>>,
    seen: Arc<Mutex<Vec<String>>>,
}
impl Net {
    fn on(&self, start: &'static str, a: Result<Vec<u8>, FetchError>) {
        let mut v = self.answers.lock().unwrap();
        v.retain(|(p, _)| *p != start);
        v.push((start, a));
    }
    fn json(&self, start: &'static str, v: Value) {
        self.on(start, Ok(v.to_string().into_bytes()));
    }
    fn offline(&self) {
        self.answers.lock().unwrap().clear();
    }
    /// The addresses asked since the last time.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend([0, 0, 0, 0]);
    v.extend(b"IDAT");
    v
}

// ---- Flathub's catalogue on this computer ----
struct Local(Vec<Details>);
impl SourceBackend for Local {
    fn source(&self) -> Source {
        Source::Flatpak
    }
    fn refresh(&self) -> Result<(), SourceError> {
        unreachable!()
    }
    fn search(&self, _: &str, _: usize) -> Result<Vec<AppEntry>, SourceError> {
        unreachable!()
    }
    fn plan(&self, _: &AppRef) -> Result<InstallPlan, SourceError> {
        unreachable!()
    }
    fn install(&self, _: &AppRef, _: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        unreachable!()
    }
    fn uninstall(&self, _: &AppRef) -> Result<(), SourceError> {
        unreachable!()
    }
    /// Nothing here may look at what is installed: it could reach a service.
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        unreachable!()
    }
    fn details(&self, ids: &[String]) -> Result<Vec<Details>, SourceError> {
        Ok(ids
            .iter()
            .filter_map(|id| self.0.iter().find(|d| d.entry.app.id == *id).cloned())
            .collect())
    }
}

fn app(id: &str, pictures: &[&str]) -> Details {
    let r = AppRef::parse(Source::Flatpak, id).unwrap();
    let mut d = Details::new(AppEntry::new(r, &format!("App {id}"), "A test app"));
    d.entry.icon = Some("/catalogue/icon.png".into());
    d.pictures = pictures
        .iter()
        .map(|u| Picture {
            caption: "The window".into(),
            files: vec![PictureFile {
                url: u.to_string(),
                width: 1248,
            }],
        })
        .collect();
    d
}

struct Rig {
    dir: Dir,
    net: Net,
    backends: Vec<Box<dyn SourceBackend>>,
}

impl Rig {
    fn new() -> Rig {
        let net = Net::default();
        net.json(
            DAY_URL,
            json!({"app_id": "org.example.Day", "day": "2026-12-25"}),
        );
        net.json(
            WEEK_URL,
            json!({"apps": [
                {"app_id": "org.example.One", "position": 1},
                {"app_id": "org.example.Day", "position": 2},
                {"app_id": "../../etc/passwd", "position": 3},
                {"app_id": "org.example.NotInTheCatalogue", "position": 4},
                {"app_id": "org.example.Two", "position": 5},
            ]}),
        );
        net.on(
            SNAP_URL,
            Ok(include_bytes!("fixtures/snap-featured.json").to_vec()),
        );
        net.json(POPULAR_URL, json!({"hits": []}));
        net.on("https://dl.flathub.org/", Ok(png(1248, 702)));
        net.on("https://dashboard.snapcraft.io/", Ok(png(256, 256)));
        Rig {
            dir: Dir::new(),
            net,
            backends: vec![Box::new(Local(vec![
                app("org.example.Day", &["https://dl.flathub.org/media/day.png"]),
                app("org.example.One", &["https://dl.flathub.org/media/one.png"]),
                app("org.example.Two", &[]),
            ]))],
        }
    }

    fn at(&self, now: i64) -> Shelf {
        let net = self.net.clone();
        let web = Web::new(WebConfig {
            fetch: Arc::new(move |r: &Fetch| {
                assert!(r.hosts.is_some(), "every request names its hosts");
                net.seen.lock().unwrap().push(r.url.to_string());
                let answers = net.answers.lock().unwrap();
                let a = answers.iter().find(|(p, _)| r.url.starts_with(p));
                let got = a.map_or(Err(FetchError::Offline), |(_, a)| a.clone())?;
                if got.len() > r.max_bytes {
                    return Err(FetchError::TooBig);
                }
                Ok(got)
            }),
            cache: self.dir.0.clone(),
            budget: Duration::from_secs(60),
        });
        Shelf::new(web, now)
    }

    fn today(&self, now: i64) -> Value {
        self.at(now).today(&self.backends).unwrap().value
    }
}

fn names(v: &Value) -> Vec<&str> {
    let list = v.as_array().unwrap().iter();
    list.map(|a| a.get("entry").unwrap_or(a)["app"]["id"].as_str().unwrap())
        .collect()
}

#[test]
fn today_has_the_app_of_the_day_the_picks_and_featured_snaps() {
    let r = Rig::new();
    let v = r.today(NOW);
    assert_eq!(v["day"], "2026-12-25");
    assert_eq!(v["old"], false);
    let day = &v["app_of_the_day"];
    assert_eq!(day["entry"]["app"]["id"], "org.example.Day");
    assert_eq!(day["picture"]["width"], 1248);
    assert!(Path::new(day["picture"]["file"].as_str().unwrap()).is_file());
    // Not the app of the day again, no bad id, nothing the catalogue doesn't have.
    assert_eq!(names(&v["picks"]), ["org.example.One", "org.example.Two"]);
    assert_eq!(v["picks"][1]["picture"], Value::Null);
    // A snap that needs the whole computer can't be installed from here.
    assert_eq!(names(&v["featured"]), ["paint-box"]);
    let icon = v["featured"][0]["icon"].as_str().unwrap();
    assert!(Path::new(icon).is_file());
    // The page never gets an address.
    assert!(!v.to_string().contains("https:"), "{v}");
}

#[test]
fn a_request_names_the_day_and_nothing_about_the_person() {
    let r = Rig::new();
    r.today(NOW);
    let asked = r.net.asked();
    let fields = snap::STORE_FIELDS;
    assert_eq!(
        asked,
        [
            format!("{DAY_URL}2026-12-25"),
            format!("{WEEK_URL}2026-12-25"),
            format!("{SNAP_URL}{fields}"),
            POPULAR_URL.to_string(),
            format!("{PICTURES}day.png"),
            format!("{PICTURES}one.png"),
            "https://dashboard.snapcraft.io/site_media/appmedia/2026/01/icon.png".to_string(),
        ]
    );
}

#[test]
fn the_same_day_is_read_from_the_copy() {
    let r = Rig::new();
    let first = r.today(NOW);
    r.net.asked();
    assert_eq!(r.today(NOW + 60), first);
    assert!(r.net.asked().is_empty());
}

#[test]
fn offline_shows_the_last_copy_and_says_so() {
    let r = Rig::new();
    r.today(NOW);
    r.net.offline();
    let v = r.today(NOW + 86_400);
    assert_eq!(v["old"], true);
    assert_eq!(v["day"], "2026-12-25");
    assert_eq!(names(&v["picks"]), ["org.example.One", "org.example.Two"]);
}

#[test]
fn offline_the_first_time_is_an_error_and_asks_each_host_once() {
    let r = Rig::new();
    r.net.offline();
    let e = r.at(NOW).today(&r.backends).err();
    assert_eq!(e, Some(SourceError::Offline));
    let asked = r.net.asked();
    assert_eq!(asked.len(), 2, "{asked:?}");
}

#[test]
fn a_broken_answer_never_replaces_a_good_copy() {
    let r = Rig::new();
    r.today(NOW);
    for broken in [
        &b"<html>busy</html>"[..],
        b"{\"detail\":\"Not Found\"}",
        b"[]",
        b"",
        b"{\"app_id\":\"no\",\"day\":\"2026-12-26\"}",
    ] {
        r.net.on(DAY_URL, Ok(broken.to_vec()));
        let v = r.today(NOW + 86_400);
        assert_eq!(v["app_of_the_day"]["entry"]["app"]["id"], "org.example.Day");
        assert_eq!(v["old"], true);
    }
}

#[test]
fn one_source_down_leaves_the_other() {
    let r = Rig::new();
    r.net.on(SNAP_URL, Err(FetchError::Other));
    let shown = r.at(NOW).today(&r.backends).unwrap();
    assert_eq!(shown.value["featured"], json!([]));
    assert!(shown.value["app_of_the_day"].is_object());
    assert_eq!(
        shown.failed,
        [(Source::Snap, SourceError::Unavailable(Source::Snap))]
    );
}

#[test]
fn a_category_keeps_flathubs_order_and_the_catalogues_words() {
    let r = Rig::new();
    r.net.json(
        GAMES_URL,
        json!({"hits": [
            {"app_id": "org.example.Two", "name": "<b>Not this name</b>", "installs_last_month": 9},
            {"app_id": "org.example.One", "installs_last_month": 5},
            {"app_id": "org.example.Two"},
            {"name": "no id"},
        ]}),
    );
    let v = r.at(NOW).category(&r.backends, "game").unwrap();
    assert_eq!(names(&v["apps"]), ["org.example.Two", "org.example.One"]);
    assert_eq!(v["apps"][0]["name"], "App org.example.Two");
    let e = r.at(NOW).category(&r.backends, "games").err();
    assert_eq!(e, Some(SourceError::NotFound));
}

/// Eight games, the second without a picture; every other list has them too.
fn eight(r: &mut Rig) {
    let id = |n: usize| format!("org.example.G{n}");
    let hits: Vec<Value> = (1..=8).map(|n| json!({"app_id": id(n)})).collect();
    for list in [GAMES_URL, POPULAR_URL, GRAPHICS_URL] {
        r.net.json(list, json!({"hits": hits}));
    }
    let apps = (1..=8).map(|n| {
        let picture = |k: usize| format!("{PICTURES}g{n}-{k}.png");
        let (a, b) = (picture(1), picture(2));
        let both = [a.as_str(), b.as_str()];
        app(&id(n), if n == 2 { &[] } else { &both[..] })
    });
    r.backends = vec![Box::new(Local(apps.collect()))];
}

#[test]
fn games_and_popular_apps_open_with_the_first_three_that_have_a_picture() {
    for (word, url) in [("game", GAMES_URL), ("popular", POPULAR_URL)] {
        let mut r = Rig::new();
        eight(&mut r);
        let v = r.at(NOW).category(&r.backends, word).unwrap();
        assert_eq!(
            names(&v["cards"]),
            ["org.example.G1", "org.example.G3", "org.example.G4"]
        );
        let file = v["cards"][0]["picture"]["file"].as_str().unwrap();
        assert!(Path::new(file).is_file());
        assert_eq!(v["apps"].as_array().unwrap().len(), 8, "the list is whole");
        assert!(!v.to_string().contains("https:"), "{v}");
        // The list everyone gets, and one picture for each of the three.
        assert_eq!(
            r.net.asked(),
            [
                url.to_string(),
                format!("{PICTURES}g1-1.png"),
                format!("{PICTURES}g3-1.png"),
                format!("{PICTURES}g4-1.png"),
            ]
        );
        // From the copies: nothing is asked again, and offline is the same.
        assert_eq!(r.at(NOW + 60).category(&r.backends, word).unwrap(), v);
        assert!(r.net.asked().is_empty());
        r.net.offline();
        // A copy's age is its file's: two days.
        let copy = r.dir.0.join(format!("lists/category-{word}.json"));
        let f = std::fs::File::options().append(true).open(copy).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(2 * 86_400))
            .unwrap();
        let later = r.at(NOW).category(&r.backends, word).unwrap();
        assert_eq!(later["old"], true);
        assert_eq!(later["cards"], v["cards"]);
    }
}

#[test]
fn a_kinds_list_asks_for_no_pictures() {
    let mut r = Rig::new();
    eight(&mut r);
    let v = r.at(NOW).category(&r.backends, "graphics").unwrap();
    assert_eq!(v["cards"], json!([]));
    assert_eq!(v["apps"].as_array().unwrap().len(), 8);
    assert_eq!(r.net.asked(), [GRAPHICS_URL]);
}

#[test]
fn pictures_that_cannot_be_had_stop_after_a_few_and_leave_the_list() {
    let mut r = Rig::new();
    eight(&mut r);
    r.net
        .on("https://dl.flathub.org/", Ok(b"<html>busy</html>".to_vec()));
    let v = r.at(NOW).category(&r.backends, "game").unwrap();
    assert_eq!(v["cards"], json!([]));
    assert_eq!(v["apps"].as_array().unwrap().len(), 8);
    let asked = r.net.asked();
    assert_eq!(asked.len(), 1 + 6, "{asked:?}");
}

const A_DAY: i64 = 86_400;
/// Today at midnight, as release dates are written.
const TODAY: i64 = NOW - NOW % A_DAY;

fn block(kind: BlockKind, text: &str) -> Block {
    let text = text.to_string();
    Block { kind, text }
}

/// An app whose newest version came out this many days ago (none: no date).
fn released(name: &str, days: Option<i64>, notes: Vec<Block>) -> Details {
    let picture = format!("{PICTURES}{name}.png");
    let mut d = app(&format!("org.example.{name}"), &[&picture]);
    d.releases = vec![
        Release {
            version: "2.0".into(),
            date_unix: days.map(|n| TODAY - n * A_DAY),
            notes,
        },
        Release {
            version: "1.0".into(),
            date_unix: Some(TODAY - A_DAY),
            notes: vec![block(BlockKind::Text, "The version before")],
        },
    ];
    d
}

fn said() -> Vec<Block> {
    vec![block(BlockKind::Item, "Faster")]
}

fn listed(r: &Rig, url: &'static str, names: &[&str]) {
    let hits = names.iter();
    let hits = hits.map(|n| json!({"app_id": format!("org.example.{n}")}));
    r.net.json(url, json!({"hits": hits.collect::<Vec<_>>()}));
}

#[test]
fn an_event_is_a_new_version_with_a_day_and_notes() {
    let mut r = Rig::new();
    listed(
        &r,
        POPULAR_URL,
        &[
            "Month",
            "Week",
            "Today",
            "Older",
            "Undated",
            "ToCome",
            "Silent",
            "OnlyStart",
            "Never",
        ],
    );
    // One is in both lists; the games' own come after on the same day.
    listed(&r, GAMES_URL, &["Game", "Today"]);
    let mut never = app("org.example.Never", &[]);
    never.releases = Vec::new();
    let start = vec![
        block(BlockKind::Heading, "News"),
        block(BlockKind::Text, "Changes:"),
    ];
    r.backends = vec![Box::new(Local(vec![
        released("Month", Some(30), said()),
        released("Week", Some(7), said()),
        released("Today", Some(0), said()),
        released("Older", Some(31), said()),
        released("Undated", None, said()),
        released("ToCome", Some(-1), said()),
        released("Silent", Some(1), Vec::new()),
        released("OnlyStart", Some(1), start),
        released("Game", Some(0), said()),
        never,
    ]))];
    let v = r.at(NOW).events(&r.backends, &[]).unwrap();
    // No older version stands in for one that is left out.
    assert_eq!(
        names(&v["events"]),
        [
            "org.example.Today",
            "org.example.Game",
            "org.example.Week",
            "org.example.Month"
        ]
    );
    let week: Vec<bool> = v["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["week"] == true)
        .collect();
    assert_eq!(week, [true, true, true, false]);
    let e = &v["events"][0];
    assert_eq!(
        (&e["version"], &e["date_unix"]),
        (&json!("2.0"), &json!(TODAY))
    );
    assert_eq!(v["collections"], json!([]));
    assert!(!v.to_string().contains("https:"), "{v}");
    // Two lists everyone gets, and a picture for each event.
    assert_eq!(
        r.net.asked(),
        [
            POPULAR_URL.to_string(),
            GAMES_URL.to_string(),
            format!("{PICTURES}Today.png"),
            format!("{PICTURES}Game.png"),
            format!("{PICTURES}Week.png"),
            format!("{PICTURES}Month.png"),
        ]
    );
    // The same from the copies, and at the end of the day.
    let late = r.at(TODAY + A_DAY - 1).events(&r.backends, &[]).unwrap();
    assert_eq!(late, v);
    assert!(r.net.asked().is_empty());
}

#[test]
fn an_event_says_the_first_real_point_of_the_notes() {
    use BlockKind::{Heading, Item, Text};
    let of = |notes: Vec<Block>| {
        let apps = [released("One", Some(0), notes)];
        let all = events::events(apps.iter(), NOW);
        all.first().map(|e| e.line.to_string())
    };
    let changes = block(Text, "Changes:");
    let point = block(Item, "Opens <b>big</b> files");
    let head = block(Heading, "Version 2");
    let text = block(Text, "This release fixes two bugs.");
    let line = of(vec![head.clone(), changes.clone(), point]);
    assert_eq!(line.as_deref(), Some("Opens <b>big</b> files"));
    let line = of(vec![head.clone(), changes.clone(), text]);
    assert_eq!(line.as_deref(), Some("This release fixes two bugs."));
    assert_eq!(of(vec![head, changes]), None);
}

#[test]
fn events_are_few_and_their_pictures_fewer() {
    let mut r = Rig::new();
    let names_: Vec<String> = (10..50).map(|n| format!("E{n}")).collect();
    let refs: Vec<&str> = names_.iter().map(String::as_str).collect();
    listed(&r, POPULAR_URL, &refs);
    listed(&r, GAMES_URL, &[]);
    let apps = names_.iter().map(|n| released(n, Some(2), said()));
    r.backends = vec![Box::new(Local(apps.collect()))];
    let v = r.at(NOW).events(&r.backends, &[]).unwrap();
    let shown = v["events"].as_array().unwrap();
    assert_eq!(shown.len(), 24);
    assert_eq!(shown.iter().filter(|e| e["picture"].is_object()).count(), 6);
    assert_eq!(r.net.asked().len(), 2 + 6);

    // Pictures that can't be had: a few tries, and the events are all there.
    let mut r2 = Rig::new();
    listed(&r2, POPULAR_URL, &refs);
    listed(&r2, GAMES_URL, &[]);
    r2.net
        .on("https://dl.flathub.org/", Ok(b"<html>busy</html>".to_vec()));
    std::mem::swap(&mut r2.backends, &mut r.backends);
    let v = r2.at(NOW).events(&r2.backends, &[]).unwrap();
    assert_eq!(v["events"].as_array().unwrap().len(), 24);
    assert_eq!(r2.net.asked().len(), 2 + 8);
}

#[test]
fn events_offline_come_from_the_copy_and_one_list_is_enough() {
    let mut r = Rig::new();
    r.backends = vec![Box::new(Local(vec![released("One", Some(3), said())]))];
    r.net.offline();
    let e = r.at(NOW).events(&r.backends, &[]).err();
    assert_eq!(e, Some(SourceError::Offline));
    // Only the games' list answers.
    listed(&r, GAMES_URL, &["One"]);
    r.net.on(POPULAR_URL, Err(FetchError::Other));
    let v = r.at(NOW).events(&r.backends, &[]).unwrap();
    assert_eq!(names(&v["events"]), ["org.example.One"]);
    assert_eq!(v["old"], false);
    // Two days later, offline: the last copy, and it says so.
    r.net.offline();
    let copy = r.dir.0.join("lists/category-game.json");
    let f = std::fs::File::options().append(true).open(copy).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(2 * 86_400))
        .unwrap();
    let v = r.at(NOW).events(&r.backends, &[]).unwrap();
    assert_eq!(names(&v["events"]), ["org.example.One"]);
    assert_eq!(v["old"], true);
}

#[test]
fn today_games_and_apps_have_the_three_newest_versions() {
    let mut r = Rig::new();
    let all = ["Old", "Chess", "New", "Mid", "Quiet"];
    listed(&r, POPULAR_URL, &all);
    listed(&r, GAMES_URL, &["Chess"]);
    let mut chess = released("Chess", Some(1), said());
    chess.entry.categories = vec!["Game".into()];
    r.backends = vec![Box::new(Local(vec![
        released("Old", Some(9), said()),
        chess,
        released("New", Some(0), said()),
        released("Mid", Some(5), said()),
        released("Quiet", Some(0), Vec::new()),
    ]))];
    let v = r.today(NOW);
    assert_eq!(
        names(&v["news"]),
        ["org.example.New", "org.example.Chess", "org.example.Mid"]
    );
    assert_eq!(v["news"][0]["picture"], Value::Null);
    let v = r.at(NOW).category(&r.backends, "popular").unwrap();
    assert_eq!(
        names(&v["news"]),
        ["org.example.New", "org.example.Mid", "org.example.Old"],
        "games have their own page"
    );
    r.net.asked();
    let v = r.at(NOW).category(&r.backends, "game").unwrap();
    assert_eq!(names(&v["news"]), ["org.example.Chess"]);
    // Nothing is asked for them beyond the page's own list and pictures.
    assert_eq!(
        r.net.asked(),
        [GAMES_URL.to_string()],
        "its picture is here already"
    );
}

#[test]
fn our_collections_ship_empty_and_name_only_apps_the_catalogue_has() {
    assert!(
        events::collections().is_empty(),
        "add a real one with its own test"
    );
    let mut r = Rig::new();
    listed(&r, POPULAR_URL, &["One"]);
    listed(&r, GAMES_URL, &[]);
    r.backends = vec![Box::new(Local(vec![
        released("One", Some(3), said()),
        released("Two", Some(3), said()),
    ]))];
    let ours = [Collection {
        title: "Quiet games".into(),
        line: "Nothing rushes you".into(),
        apps: ["org.example.Two", "org.example.Gone"]
            .map(String::from)
            .to_vec(),
    }];
    let v = r.at(NOW).events(&r.backends, &ours).unwrap();
    let c = &v["collections"][0];
    assert_eq!(
        (&c["title"], &c["line"]),
        (&json!("Quiet games"), &json!("Nothing rushes you"))
    );
    assert_eq!(names(&c["apps"]), ["org.example.Two"]);
    // Being in a collection makes no event of it.
    assert_eq!(names(&v["events"]), ["org.example.One"]);
}

/// `n` ratings of this many stars, and one of one star.
fn stars(stars: usize, n: u64) -> Value {
    let mut v =
        json!({"star0": 0, "star1": 1, "star2": 0, "star3": 0, "star4": 0, "star5": 0, "total": 7});
    v[format!("star{stars}")] = json!(n);
    v
}

/// Five apps in Flathub's lists, two of them games, and their stars.
fn charted(r: &mut Rig) {
    let hit = |id: &str, n: u64, kind: &str| json!({"app_id": format!("org.example.{id}"), "installs_last_month": n, "main_categories": kind});
    r.net.json(
        GAMES_URL,
        json!({"hits": [
            hit("Boat", 900, "game"), hit("Chess", 950, "game"), hit("Boat", 5, "game"),
        ]}),
    );
    r.net.json(
        POPULAR_URL,
        json!({"hits": [
            hit("Chess", 950, "game"), hit("Boat", 900, "game"), hit("Paint", 800, "graphics"),
            hit("Cook", 700, "utility"), hit("Map", 700, "education"),
            {"app_id": "org.example.NoCount", "main_categories": "utility"},
            {"app_id": "org.example.Minus", "installs_last_month": -4},
            {"app_id": "../../etc/passwd", "installs_last_month": 9},
        ]}),
    );
    r.net.json(
        RATINGS_URL,
        json!({
            "org.example.Chess": stars(5, 60),
            "org.example.Boat": stars(4, 60),
            // The same average as Cook's from half as many.
            "org.example.Paint": stars(3, 29),
            "org.example.Cook": {"star0": 9, "star1": 2, "star2": 0, "star3": 58, "star4": 0, "star5": 0, "total": 1},
            // One rating short.
            "org.example.Map": stars(5, 28),
            // Alike is not the same.
            "org.example.Map.desktop": stars(5, 900),
            "org.example.map": stars(5, 900),
            "Map": stars(5, 900),
        }),
    );
    let ids = ["Boat", "Chess", "Paint", "Cook", "Map", "NoCount", "Minus"];
    let apps = ids.map(|id| app(&format!("org.example.{id}"), &[]));
    r.backends = vec![Box::new(Local(apps.to_vec()))];
}

#[test]
fn charts_are_last_months_installs_and_the_stars_of_those_apps() {
    let mut r = Rig::new();
    charted(&mut r);
    let v = r.at(NOW).charts(&r.backends, true).unwrap();
    assert_eq!(
        names(&v["installed"]),
        ["org.example.Chess", "org.example.Boat"]
    );
    assert_eq!(v["installed"][0]["installs"], 950);
    assert_eq!(v["installed"][1]["installs"], 900, "the first count stays");
    assert_eq!(
        names(&v["rated"]),
        ["org.example.Chess", "org.example.Boat"]
    );
    assert_eq!(v["rated"][0]["rating"]["count"], 61, "counted here");
    let average = v["rated"][0]["rating"]["average"].as_f64().unwrap();
    assert!((average - 301.0 / 61.0).abs() < 1e-9);
    assert_eq!(v["old"], false);
    // The list the Games page asks for, and every app's stars at once.
    assert_eq!(r.net.asked(), [GAMES_URL, RATINGS_URL]);

    // Apps: no games, nothing without a count, equal installs in Flathub's
    // order; and the stars are not asked for again.
    let v = r.at(NOW).charts(&r.backends, false).unwrap();
    assert_eq!(
        names(&v["installed"]),
        ["org.example.Paint", "org.example.Cook", "org.example.Map"]
    );
    assert_eq!(
        names(&v["rated"]),
        ["org.example.Cook", "org.example.Paint"]
    );
    assert_eq!(v["rated"][1]["rating"]["count"], 30);
    assert_eq!(r.net.asked(), [POPULAR_URL]);
    assert!(!v.to_string().contains("https:"), "{v}");
}

#[test]
fn an_apps_stars_are_asked_for_without_naming_it() {
    let mut r = Rig::new();
    charted(&mut r);
    let of = |r: &Rig, source, id: &str| {
        let app = AppRef::parse(source, id).unwrap();
        r.at(NOW).rating(&app).unwrap()
    };
    let v = of(&r, Source::Flatpak, "org.example.Boat");
    assert_eq!(v["count"], 61);
    assert_eq!(r.net.asked(), [RATINGS_URL]);
    // Too few, and none under exactly this id.
    assert_eq!(of(&r, Source::Flatpak, "org.example.Map"), Value::Null);
    assert_eq!(of(&r, Source::Flatpak, "org.example.boat"), Value::Null);
    assert!(r.net.asked().is_empty());
    // Of an app that isn't from Flathub nothing is asked at all.
    let r = Rig::new();
    assert_eq!(of(&r, Source::Apt, "gimp"), Value::Null);
    assert_eq!(of(&r, Source::Snap, "gimp"), Value::Null);
    assert!(r.net.asked().is_empty());
}

#[test]
fn without_ratings_the_installs_are_still_there() {
    let mut r = Rig::new();
    charted(&mut r);
    r.net.on(RATINGS_URL, Err(FetchError::Other));
    let v = r.at(NOW).charts(&r.backends, true).unwrap();
    assert_eq!(v["installed"].as_array().unwrap().len(), 2);
    assert_eq!(v["rated"], Value::Null);
    r.net.offline();
    let boat = AppRef::parse(Source::Flatpak, "org.example.Boat").unwrap();
    assert_eq!(r.at(NOW).rating(&boat).err(), Some(SourceError::Offline));
    // Nothing at all: why.
    let r = Rig::new();
    r.net.offline();
    let e = r.at(NOW).charts(&r.backends, true).err();
    assert_eq!(e, Some(SourceError::Offline));
}

#[test]
fn a_broken_ratings_list_never_replaces_a_good_one_and_a_broken_app_is_skipped() {
    let mut r = Rig::new();
    charted(&mut r);
    let first = r.at(NOW).charts(&r.backends, true).unwrap();
    let copy = r.dir.0.join("lists/ratings.json");
    let age = |days: u64| {
        let f = std::fs::File::options().append(true).open(&copy).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
            .unwrap();
    };
    r.net.asked();
    age(2);
    r.at(NOW).charts(&r.backends, true).unwrap();
    assert!(r.net.asked().is_empty(), "two days old will do");
    let mut huge = b"{\"a\":\"".to_vec();
    huge.resize(8 * 1024 * 1024 + 1, b'a');
    for broken in [
        &b"<html>busy</html>"[..],
        b"[]",
        b"{}",
        b"",
        b"{\"detail\":\"no\"}",
        b"{\"org.example.Boat\":{\"star1\":1",
        &huge,
    ] {
        age(4);
        r.net.on(RATINGS_URL, Ok(broken.to_vec()));
        let v = r.at(NOW).charts(&r.backends, true).unwrap();
        assert_eq!(v["old"], true);
        assert_eq!(v["rated"], first["rated"]);
        assert_eq!(r.net.asked(), [RATINGS_URL]);
    }
    // Past thirty days even the copy goes.
    age(31);
    let v = r.at(NOW).charts(&r.backends, true).unwrap();
    assert_eq!(v["rated"], Value::Null);

    // Wrong numbers cost only the app they are about.
    let with = |key: &str, n: Value| {
        let mut v = stars(5, 60);
        v[key] = n;
        v
    };
    let mut missing = stars(5, 60);
    missing.as_object_mut().unwrap().remove("star2");
    let id = |n: usize| format!("org.example.B{n}");
    let bad = [
        with("star5", json!(-60)),
        with("star5", json!(u64::MAX)),
        with("star5", json!(60.5)),
        with("star5", json!("60")),
        with("star3", Value::Null),
        missing,
        json!(null),
        json!([60, 60]),
        json!("five"),
    ];
    let mut list = json!({"org.example.Boat": stars(4, 60)});
    for (n, v) in bad.iter().enumerate() {
        list[id(n)] = v.clone();
    }
    r.net.json(RATINGS_URL, list);
    for (n, wrong) in bad.iter().enumerate() {
        let app = AppRef::parse(Source::Flatpak, &id(n)).unwrap();
        assert_eq!(r.at(NOW).rating(&app).unwrap(), Value::Null, "{wrong}");
    }
    let v = r.at(NOW).charts(&r.backends, true).unwrap();
    assert_eq!(names(&v["rated"]), ["org.example.Boat"]);
}

#[test]
fn a_ratings_list_of_forty_thousand_apps_is_read() {
    let mut r = Rig::new();
    charted(&mut r);
    let mut all = serde_json::Map::new();
    for n in 0..40_000 {
        all.insert(format!("org.example.Filler{n}"), stars(5, 40));
    }
    all.insert("org.example.Boat".into(), stars(4, 60));
    let text = Value::Object(all).to_string();
    assert!(text.len() > 2 * 1024 * 1024, "over the usual limit");
    r.net.on(RATINGS_URL, Ok(text.into_bytes()));
    let v = r.at(NOW).charts(&r.backends, true).unwrap();
    assert_eq!(names(&v["rated"]), ["org.example.Boat"]);
}

#[test]
fn a_packed_answer_is_unpacked_up_to_its_limit() {
    let pack = |bytes: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut e, bytes).unwrap();
        e.finish().unwrap()
    };
    assert_eq!(gunzip(&pack(b"{}"), 2).unwrap(), b"{}");
    assert_eq!(gunzip(&pack(b"{ }"), 2), Err(FetchError::TooBig));
    // A small answer that unpacks to a great deal stops at the limit.
    let bomb = pack(&vec![b' '; 50 * 1024 * 1024]);
    assert!(bomb.len() < 100 * 1024);
    assert_eq!(gunzip(&bomb, 8 * 1024 * 1024), Err(FetchError::TooBig));
    let mut cut = pack(&[b'a'; 1000]);
    cut.truncate(cut.len() - 6);
    assert_eq!(gunzip(&cut, 2000), Err(FetchError::Other));
    assert_eq!(gunzip(b"plain", 100), Err(FetchError::Other));
}

/// Flathub's catalogue, and what is installed from Flathub.
struct Having(Local, Vec<&'static str>);
impl SourceBackend for Having {
    fn source(&self) -> Source {
        Source::Flatpak
    }
    fn refresh(&self) -> Result<(), SourceError> {
        unreachable!()
    }
    fn search(&self, _: &str, _: usize) -> Result<Vec<AppEntry>, SourceError> {
        unreachable!()
    }
    fn plan(&self, _: &AppRef) -> Result<InstallPlan, SourceError> {
        unreachable!()
    }
    fn install(&self, _: &AppRef, _: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        unreachable!()
    }
    fn uninstall(&self, _: &AppRef) -> Result<(), SourceError> {
        unreachable!()
    }
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        let app = |id: &&str| AppRef::parse(Source::Flatpak, id).unwrap();
        Ok(self
            .1
            .iter()
            .map(|id| InstalledApp {
                app: app(id),
                name: id.to_string(),
            })
            .collect())
    }
    fn details(&self, ids: &[String]) -> Result<Vec<Details>, SourceError> {
        self.0.details(ids)
    }
}

#[test]
fn picks_are_popular_apps_of_the_kinds_installed_and_tell_nobody() {
    let r = Rig::new();
    let kind = |id: &str, k: &str| {
        let mut d = app(id, &[]);
        d.entry.categories = vec!["GTK".into(), k.into()];
        d
    };
    let all = || {
        Local(vec![
            kind("org.example.Mine", "Game"),
            kind("org.example.MineToo", "Game"),
            kind("org.example.Notes", "Office"),
            kind("org.example.Chess", "Game"),
            kind("org.example.Sheets", "Office"),
            kind("org.example.Radio", "AudioVideo"),
        ])
    };
    r.net.json(
        POPULAR_URL,
        json!({"hits": [
            {"app_id": "org.example.Radio"},
            {"app_id": "org.example.Sheets"},
            {"app_id": "org.example.Mine"},
            {"app_id": "org.example.Chess"},
        ]}),
    );
    let having = |ids: &[&'static str]| -> Vec<Box<dyn SourceBackend>> {
        vec![Box::new(Having(all(), ids.to_vec()))]
    };
    let mine = having(&[
        "org.example.Mine",
        "org.example.MineToo",
        "org.example.Notes",
    ]);
    let v = r.at(NOW).picked(&mine).unwrap();
    assert_eq!(names(&v), ["org.example.Chess", "org.example.Sheets"]);
    // Only the list everyone gets was asked for.
    assert_eq!(r.net.asked(), [POPULAR_URL]);
    // Nothing installed: no picks, and no request.
    let v = r.at(NOW).picked(&having(&[])).unwrap();
    assert_eq!(v, json!([]));
    assert!(r.net.asked().is_empty());
}

#[test]
fn a_flathub_apps_page_asks_nobody_until_its_pictures() {
    let r = Rig::new();
    let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
    let v = r.at(NOW).details(&r.backends, &one).unwrap();
    assert_eq!(v["pictures"], 1);
    assert!(r.net.asked().is_empty());
    let v = r.at(NOW).pictures(&r.backends, &one).unwrap();
    assert_eq!(v[0]["caption"], "The window");
    assert_eq!(r.net.asked(), [format!("{PICTURES}one.png")]);
    let gone = AppRef::parse(Source::Flatpak, "org.example.Gone").unwrap();
    let e = r.at(NOW).details(&r.backends, &gone).err();
    assert_eq!(e, Some(SourceError::NotFound));
}

#[test]
fn pictures_from_other_places_or_of_other_kinds_are_left_out() {
    let mut r = Rig::new();
    r.backends = vec![Box::new(Local(vec![app(
        "org.example.One",
        &[
            "https://example.invalid/tracker.png",
            "https://dl.flathub.org.example.invalid/x.png",
            "https://dl.flathub.org@example.invalid/x.png",
            "https://dl.flathub.org:8443/x.png",
            "https://dl.flathub.org/media/movie.gif",
            "https://dl.flathub.org/media/huge.png",
            "https://dl.flathub.org/media/good.png",
        ],
    )]))];
    r.net.offline();
    r.net
        .on("https://dl.flathub.org/media/movie", Ok(b"GIF89a".to_vec()));
    r.net
        .on("https://dl.flathub.org/media/huge", Ok(png(40_000, 40_000)));
    r.net
        .on("https://dl.flathub.org/media/good", Ok(png(752, 423)));
    let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
    let v = r.at(NOW).pictures(&r.backends, &one).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["width"], 752);
    let asked = r.net.asked();
    assert!(
        asked
            .iter()
            .all(|u| u.starts_with("https://dl.flathub.org/")),
        "{asked:?}"
    );
}

#[test]
fn no_pictures_offline_is_said() {
    let r = Rig::new();
    r.net.offline();
    let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
    let e = r.at(NOW).pictures(&r.backends, &one).err();
    assert_eq!(e, Some(SourceError::Offline));
}

#[test]
fn the_real_client_refuses_a_host_that_is_not_listed() {
    let ask = |url: &str| {
        http_fetch(&Fetch {
            url,
            max_bytes: 10,
            timeout: Duration::from_millis(1),
            store_header: false,
            gzip: false,
            hosts: Some(&["flathub.org"]),
        })
    };
    assert_eq!(ask("https://example.invalid/"), Err(FetchError::Other));
    assert_eq!(ask("http://flathub.org/"), Err(FetchError::Other));
}

#[test]
fn hosts_are_read_strictly() {
    assert_eq!(https_host("https://flathub.org/a?b"), Some("flathub.org"));
    for bad in [
        "http://flathub.org/",
        "https://",
        "https://a@flathub.org/",
        "https://flathub.org:443/",
        "https://flathub.org\\@example.invalid/",
        "//flathub.org/",
    ] {
        assert_eq!(https_host(bad), None, "{bad}");
    }
}

#[test]
fn days_are_utc_days() {
    assert_eq!(utc_day(0), "1970-01-01");
    assert_eq!(utc_day(NOW), "2026-12-25");
    assert_eq!(utc_day(1_709_164_800), "2024-02-29");
    assert_eq!(utc_day(1_798_761_599), "2026-12-31");
    assert_eq!(utc_day(1_798_761_600), "2027-01-01");
}

#[test]
fn the_picture_folder_loses_what_was_unused_longest() {
    let d = Dir::new();
    for (i, name) in ["new", "oldest", "old"].iter().enumerate() {
        let f = d.0.join(name);
        std::fs::write(&f, [0u8; 100]).unwrap();
        let age = [0, 200, 100][i];
        let f = std::fs::File::options().append(true).open(&f).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }
    trim_folder(&d.0, 300, 100);
    assert!(d.0.join("oldest").exists(), "not over the limit yet");
    trim_folder(&d.0, 299, 200);
    assert!(!d.0.join("oldest").exists());
    assert!(d.0.join("old").exists() && d.0.join("new").exists());
}
