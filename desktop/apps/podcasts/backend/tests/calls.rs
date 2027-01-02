//! Podcasts' calls on the host's path, without a window, with a fake
//! network, player and file chooser: what goes online, and when.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pikko_podcasts::{Desktop, Fault, Hop, PlayerState, Podcasts, PodcastsCall};
use plutos_app::testing::{Harness, call_rule_problems};
use serde_json::{Value, json};

const OWNS: &[&str] = &["podcasts"];
const NOW: i64 = 1_766_620_800; // 25 December 2025, 00:00 UTC

/// One address asked, with the headers sent.
type Asked = (String, Vec<(String, String)>);

#[derive(Default)]
struct World {
    /// What each address answers.
    pages: RefCell<HashMap<String, Hop>>,
    /// Every address asked, in order, with its headers.
    asked: RefCell<Vec<Asked>>,
    offline: Cell<bool>,
    player: RefCell<PlayerState>,
    played: RefCell<Vec<(PathBuf, u32, u16)>>,
    speeds: RefCell<Vec<u16>>,
    seeks: RefCell<Vec<u32>>,
    stopped: Cell<u32>,
    list: RefCell<Option<Vec<u8>>>,
    saved: RefCell<Option<String>>,
    now: Cell<i64>,
}

impl World {
    fn page(&self, address: &str, status: u16, body: &str) {
        self.serve(
            address,
            Hop {
                status,
                body: body.as_bytes().to_vec(),
                ..Hop::default()
            },
        );
    }

    fn serve(&self, address: &str, hop: Hop) {
        self.pages.borrow_mut().insert(address.to_owned(), hop);
    }

    fn sound(&self, address: &str, bytes: usize, kind: &str) {
        self.serve(
            address,
            Hop {
                status: 200,
                content_type: Some(kind.to_owned()),
                body: vec![7; bytes],
                ..Hop::default()
            },
        );
    }

    fn asked(&self) -> Vec<String> {
        self.asked.borrow().iter().map(|(a, _)| a.clone()).collect()
    }
}

struct Fake(Rc<World>);

impl Fake {
    fn answer(&self, address: &str, headers: &[(String, String)]) -> Result<Hop, Fault> {
        self.0
            .asked
            .borrow_mut()
            .push((address.to_owned(), headers.to_vec()));
        if self.0.offline.get() {
            return Err(Fault::Offline);
        }
        Ok(self.0.pages.borrow().get(address).cloned().unwrap_or(Hop {
            status: 404,
            ..Hop::default()
        }))
    }
}

impl Desktop for Fake {
    async fn get(
        &self,
        address: &str,
        headers: &[(String, String)],
        max: usize,
    ) -> Result<Hop, Fault> {
        let hop = self.answer(address, headers)?;
        if hop.body.len() > max {
            return Err(Fault::TooBig);
        }
        Ok(hop)
    }

    async fn download(
        &self,
        address: &str,
        to: &Path,
        max: u64,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<Hop, Fault> {
        let mut hop = self.answer(address, &[])?;
        if hop.status == 200 {
            if hop.body.len() as u64 > max {
                return Err(Fault::TooBig);
            }
            progress(hop.body.len() as u64 / 2, Some(hop.body.len() as u64));
            fs::write(to, &hop.body).unwrap();
            hop.written = hop.body.len() as u64;
            hop.body.clear();
        }
        Ok(hop)
    }

    fn play(&self, file: &Path, from: u32, speed: u16) -> Result<(), String> {
        assert!(file.is_file(), "plays a file that is there: {file:?}");
        self.0
            .played
            .borrow_mut()
            .push((file.to_owned(), from, speed));
        *self.0.player.borrow_mut() = PlayerState {
            position: from,
            duration: Some(600),
            ..PlayerState::default()
        };
        Ok(())
    }

    fn pause(&self) {
        self.0.player.borrow_mut().paused = true;
    }

    fn resume(&self) {
        self.0.player.borrow_mut().paused = false;
    }

    fn seek(&self, seconds: u32) {
        self.0.seeks.borrow_mut().push(seconds);
        self.0.player.borrow_mut().position = seconds;
    }

    fn speed(&self, percent: u16) {
        self.0.speeds.borrow_mut().push(percent);
    }

    fn stop(&self) {
        self.0.stopped.set(self.0.stopped.get() + 1);
    }

    fn player(&self) -> PlayerState {
        self.0.player.borrow().clone()
    }

    async fn pick_list(&self) -> Option<Vec<u8>> {
        self.0.list.borrow_mut().take()
    }

    async fn save_list(&self, text: String) -> Result<bool, String> {
        *self.0.saved.borrow_mut() = Some(text);
        Ok(true)
    }

    fn now(&self) -> i64 {
        self.0.now.get()
    }
}

const FEED: &str = "https://podcasts.test/history/feed.xml";

fn feed(title: &str, items: &[(&str, &str, &str)]) -> String {
    let items: String = items
        .iter()
        .map(|(guid, name, audio)| {
            format!(
                "<item><guid>{guid}</guid><title>{name}</title>\
                 <description>&lt;p&gt;About {name}&lt;/p&gt;</description>\
                 <pubDate>Mon, 22 Dec 2025 08:00:00 GMT</pubDate>\
                 <itunes:duration>10:00</itunes:duration>\
                 <enclosure url=\"{audio}\" type=\"audio/mpeg\" length=\"1000\"/></item>"
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\" \
         xmlns:itunes=\"http://www.itunes.com/dtds/podcast-1.0.dtd\"><channel>\
         <title>{title}</title><itunes:author>Ann</itunes:author>\
         <description>Old things.</description>{items}</channel></rss>"
    )
}

fn history() -> String {
    feed(
        "History Hour",
        &[
            (
                "ep-2",
                "Bread in Rome",
                "http://podcasts.test/history/2.mp3",
            ),
            (
                "ep-1",
                "The first ovens",
                "https://podcasts.test/history/1.mp3",
            ),
        ],
    )
}

struct Rig {
    world: Rc<World>,
    h: Harness,
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("podcasts");
    let world = Rc::new(World::default());
    world.now.set(NOW);
    let app = Podcasts::open(&root, Fake(Rc::clone(&world))).unwrap();
    Rig {
        world,
        h: Harness::new(app, OWNS),
        _dir: dir,
        root,
    }
}

impl Rig {
    fn call(&self, body: Value) -> Value {
        let raw = json!({ "id": 7, "body": body }).to_string();
        self.h.call(&raw)
    }

    fn ok(&self, body: Value) -> Value {
        let r = self.call(body.clone());
        assert_eq!(r["err"], Value::Null, "{body} → {r}");
        r["ok"].clone()
    }

    fn err(&self, body: Value) -> String {
        let r = self.call(body.clone());
        r["err"]
            .as_str()
            .unwrap_or_else(|| panic!("{body} worked: {r}"))
            .to_owned()
    }

    fn follow(&self) -> String {
        self.world.page(FEED, 200, &history());
        let ok = self.ok(json!({"call": "podcasts_follow", "args": {"address": "http://podcasts.test/history/feed.xml"}}));
        ok["show"].as_str().unwrap().to_owned()
    }
}

#[test]
fn nothing_goes_online_before_the_person_acts() {
    let r = rig();
    let v = r.ok(json!({"call": "podcasts_view"}));
    assert_eq!(v["shows"], json!([]));
    assert_eq!(v["space"], 0);
    r.ok(json!({"call": "podcasts_now"}));
    r.ok(json!({"call": "podcasts_search", "args": {"text": "bread"}}));
    let checked = r.ok(json!({"call": "podcasts_check"}));
    assert_eq!(checked["checked"], 0);
    assert!(r.world.asked().is_empty(), "{:?}", r.world.asked());
}

#[test]
fn following_fetches_that_show_over_https_and_reads_it() {
    let r = rig();
    let show = r.follow();
    assert_eq!(r.world.asked(), [FEED]);
    let v = r.ok(json!({"call": "podcasts_view"}));
    assert_eq!(v["shows"][0]["name"], "History Hour", "{v}");
    assert_eq!(v["shows"][0]["author"], "Ann");
    assert_eq!(v["shows"][0]["note"], Value::Null);
    // A show's past isn't "new".
    assert_eq!(v["new"], json!([]));
    let s = r.ok(json!({"call": "podcasts_show", "args": {"show": show}}));
    let titles: Vec<&str> = s["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Bread in Rome", "The first ovens"]);
    assert_eq!(
        s["episodes"][0]["about"], "About Bread in Rome",
        "plain text, never HTML"
    );
    assert_eq!(s["episodes"][0]["duration"], 600);

    assert_eq!(
        r.err(json!({"call": "podcasts_follow", "args": {"address": "https://podcasts.test/history/feed.xml"}})),
        "You already follow this show."
    );
}

#[test]
fn addresses_that_arent_https_shows_are_refused_without_going_online() {
    let r = rig();
    for (address, words) in [
        ("file:///etc/passwd", "This address isn't secure"),
        ("ftp://podcasts.test/feed", "This address isn't secure"),
        ("bread podcast", "That isn't a show's address"),
    ] {
        let e = r.err(json!({"call": "podcasts_follow", "args": {"address": address}}));
        assert!(e.starts_with(words), "{address}: {e}");
    }
    assert!(r.world.asked().is_empty());

    // A page that isn't a feed isn't kept.
    r.world.page(
        "https://podcasts.test/page",
        200,
        "<html><body>Sign in</body></html>",
    );
    let e = r
        .err(json!({"call": "podcasts_follow", "args": {"address": "https://podcasts.test/page"}}));
    assert_eq!(e, "That address isn't a podcast feed.");
    assert_eq!(r.ok(json!({"call": "podcasts_view"}))["shows"], json!([]));
}

#[test]
fn a_redirect_never_leaves_https() {
    let r = rig();
    r.world.serve(
        FEED,
        Hop {
            status: 302,
            location: Some("http://elsewhere.test/feed.xml".into()),
            ..Hop::default()
        },
    );
    r.err(json!({"call": "podcasts_follow", "args": {"address": FEED}}));
    assert_eq!(r.world.asked(), [FEED], "the http address is never asked");

    // An https one is followed, and a permanent one moves the show.
    let r = rig();
    r.world.serve(
        FEED,
        Hop {
            status: 301,
            location: Some("/history/new.xml".into()),
            ..Hop::default()
        },
    );
    r.world
        .page("https://podcasts.test/history/new.xml", 200, &history());
    let show = r.ok(json!({"call": "podcasts_follow", "args": {"address": FEED}}))["show"].clone();
    assert_eq!(
        r.world.asked(),
        [FEED, "https://podcasts.test/history/new.xml"]
    );
    let v = r.ok(json!({"call": "podcasts_show", "args": {"show": show}}));
    assert_eq!(v["name"], "History Hour");
    r.world.now.set(NOW + 5 * 3600);
    r.ok(json!({"call": "podcasts_check"}));
    assert_eq!(
        r.world.asked().last().map(String::as_str),
        Some("https://podcasts.test/history/new.xml"),
        "checked where it moved"
    );
}

#[test]
fn checks_only_shows_that_are_due_and_sends_what_the_server_said() {
    let r = rig();
    r.world.serve(
        FEED,
        Hop {
            status: 200,
            etag: Some("\"v1\"".into()),
            body: history().into_bytes(),
            ..Hop::default()
        },
    );
    r.ok(json!({"call": "podcasts_follow", "args": {"address": FEED}}));
    assert_eq!(r.world.asked().len(), 1);

    // Asked again at once: not due, so nothing goes online.
    let c = r.ok(json!({"call": "podcasts_check"}));
    assert_eq!(c["checked"], 0);
    assert_eq!(r.world.asked().len(), 1);

    // Four hours later it is due, and the server's ETag goes back.
    r.world.now.set(NOW + 4 * 3600 + 1);
    let more = feed(
        "History Hour",
        &[
            ("ep-3", "Salt", "https://podcasts.test/history/3.mp3"),
            (
                "ep-2",
                "Bread in Rome",
                "http://podcasts.test/history/2.mp3",
            ),
            (
                "ep-1",
                "The first ovens",
                "https://podcasts.test/history/1.mp3",
            ),
        ],
    )
    .replace("Mon, 22 Dec 2025", "Wed, 24 Dec 2025");
    r.world.page(FEED, 200, &more);
    let c = r.ok(json!({"call": "podcasts_check"}));
    assert_eq!(
        (c["checked"].clone(), c["new"].clone()),
        (json!(1), json!(1)),
        "{c}"
    );
    let headers = r.world.asked.borrow().last().unwrap().1.clone();
    assert_eq!(headers, [("If-None-Match".to_owned(), "\"v1\"".to_owned())]);
    let v = r.ok(json!({"call": "podcasts_view"}));
    assert_eq!(v["new"][0]["title"], "Salt");
    assert_eq!(v["shows"][0]["new"], 1);
    r.ok(json!({"call": "podcasts_clear_new"}));
    assert_eq!(r.ok(json!({"call": "podcasts_view"}))["new"], json!([]));

    // Offline: it says so, and backs off.
    r.world.now.set(NOW + 9 * 3600);
    r.world.offline.set(true);
    let c = r.ok(json!({"call": "podcasts_check"}));
    assert_eq!(c["failed"], json!(["History Hour"]));
    assert_eq!(
        r.ok(json!({"call": "podcasts_now"}))["problem"],
        "You're offline. Try again when you're connected."
    );
    let asked = r.world.asked().len();
    r.world.now.set(NOW + 9 * 3600 + 60);
    r.ok(json!({"call": "podcasts_check"}));
    assert_eq!(r.world.asked().len(), asked, "not asked again so soon");
}

#[test]
fn downloads_go_over_https_and_keep_only_sound() {
    let r = rig();
    let show = r.follow();
    r.world
        .sound("https://podcasts.test/history/2.mp3", 1234, "audio/mpeg");
    r.ok(json!({"call": "podcasts_download", "args": {"show": show, "episode": "ep-2"}}));
    assert_eq!(
        r.world.asked().last().unwrap(),
        "https://podcasts.test/history/2.mp3"
    );
    let v = r.ok(json!({"call": "podcasts_view"}));
    assert_eq!(v["space"], 1234);
    assert_eq!(v["downloads"][0]["episode"], "ep-2");
    assert_eq!(v["downloads"][0]["downloaded"], 1234);
    let files: Vec<_> = walk(&r.root.join("downloads"));
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].to_string_lossy().ends_with(".mp3"), "{files:?}");

    // A web page in place of the sound isn't kept.
    r.world
        .sound("https://podcasts.test/history/1.mp3", 50, "text/html");
    r.ok(json!({"call": "podcasts_download", "args": {"show": show, "episode": "ep-1"}}));
    assert_eq!(
        r.ok(json!({"call": "podcasts_now"}))["problem"],
        "This episode isn't a sound file."
    );
    assert_eq!(walk(&r.root.join("downloads")).len(), 1);

    r.ok(json!({"call": "podcasts_delete_download", "args": {"show": show, "episode": "ep-2"}}));
    assert_eq!(r.ok(json!({"call": "podcasts_view"}))["space"], 0);
    assert!(walk(&r.root.join("downloads")).is_empty());
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}

#[test]
fn play_downloads_first_then_plays_from_the_file_and_remembers() {
    let r = rig();
    let show = r.follow();
    r.world
        .sound("https://podcasts.test/history/1.mp3", 2000, "audio/mpeg");
    let ok = r.ok(json!({"call": "podcasts_play", "args": {"show": show, "episode": "ep-1"}}));
    assert_eq!(ok["downloading"], true);
    let played = r.world.played.borrow().clone();
    assert_eq!(played.len(), 1, "played once it was in");
    assert_eq!((played[0].1, played[0].2), (0, 100));

    let now = r.ok(json!({"call": "podcasts_now"}));
    assert_eq!(now["playing"]["title"], "The first ovens");
    assert_eq!(now["playing"]["show_name"], "History Hour");

    r.ok(json!({"call": "podcasts_skip", "args": {"seconds": 30}}));
    r.ok(json!({"call": "podcasts_skip", "args": {"seconds": -15}}));
    r.ok(json!({"call": "podcasts_skip", "args": {"seconds": -600}}));
    assert_eq!(*r.world.seeks.borrow(), [30, 15, 0]);
    r.ok(json!({"call": "podcasts_seek", "args": {"seconds": 200}}));
    r.ok(json!({"call": "podcasts_speed", "args": {"percent": 150}}));
    assert_eq!(*r.world.speeds.borrow(), [150]);
    r.ok(json!({"call": "podcasts_pause"}));
    let s = r.ok(json!({"call": "podcasts_show", "args": {"show": show}}));
    assert_eq!(s["episodes"][1]["position"], 200, "kept on pause: {s}");

    // Played again later: from where it stopped, at the speed chosen.
    r.ok(json!({"call": "podcasts_play", "args": {"show": show, "episode": "ep-1"}}));
    let last = r.world.played.borrow().last().cloned().unwrap();
    assert_eq!((last.1, last.2), (200, 150));
    assert_eq!(
        r.world
            .asked()
            .iter()
            .filter(|a| a.ends_with("1.mp3"))
            .count(),
        1,
        "not downloaded twice"
    );

    // The sleep timer pauses it.
    r.ok(json!({"call": "podcasts_sleep", "args": {"minutes": 15}}));
    assert_eq!(
        r.ok(json!({"call": "podcasts_now"}))["playing"]["sleep_left"],
        900
    );
    r.world.now.set(NOW + 16 * 60);
    let now = r.ok(json!({"call": "podcasts_now"}));
    assert_eq!(now["playing"]["paused"], true);
    assert_eq!(now["playing"]["sleep_left"], Value::Null);

    // Played to the end: marked played.
    r.world.player.borrow_mut().ended = true;
    let now = r.ok(json!({"call": "podcasts_now"}));
    assert_eq!(now["playing"], Value::Null);
    let s = r.ok(json!({"call": "podcasts_show", "args": {"show": show}}));
    assert_eq!(s["episodes"][1]["played"], true);
}

#[test]
fn lists_of_shows_come_and_go_through_the_file_chooser() {
    let r = rig();
    *r.world.list.borrow_mut() = Some(
        br#"<?xml version="1.0"?><opml version="2.0"><body>
        <outline text="History Hour" type="rss" xmlUrl="http://podcasts.test/history/feed.xml"/>
        <outline text="Local" type="rss" xmlUrl="file:///etc/passwd"/>
        <outline text="Cooking" type="rss" xmlUrl="https://podcasts.test/cook.xml"/>
        </body></opml>"#
            .to_vec(),
    );
    let got = r.ok(json!({"call": "podcasts_import"}));
    assert_eq!(got, json!({"added": 2, "already": 0, "skipped": 1}));
    assert!(r.world.asked().is_empty(), "importing fetches nothing");
    let v = r.ok(json!({"call": "podcasts_view"}));
    assert_eq!(v["shows"][1]["name"], "History Hour");
    assert_eq!(v["shows"][1]["note"], "Not checked yet.");

    // Nothing picked.
    assert_eq!(r.ok(json!({"call": "podcasts_import"})), Value::Null);
    *r.world.list.borrow_mut() = Some(b"not a list".to_vec());
    assert_eq!(
        r.err(json!({"call": "podcasts_import"})),
        "That file isn't a list of shows (OPML)."
    );

    assert_eq!(r.ok(json!({"call": "podcasts_export"})), true);
    let text = r.world.saved.borrow().clone().unwrap();
    assert!(
        text.contains("https://podcasts.test/history/feed.xml"),
        "{text}"
    );
    assert!(!text.contains("passwd"), "{text}");
}

#[test]
fn unfollow_waits_in_the_bin_and_comes_back() {
    let r = rig();
    let show = r.follow();
    r.ok(json!({"call": "podcasts_unfollow", "args": {"show": show}}));
    assert_eq!(r.ok(json!({"call": "podcasts_view"}))["shows"], json!([]));
    r.ok(json!({"call": "podcasts_restore", "args": {"show": show}}));
    assert_eq!(
        r.ok(json!({"call": "podcasts_view"}))["shows"][0]["name"],
        "History Hour"
    );
    assert_eq!(
        r.err(json!({"call": "podcasts_show", "args": {"show": "not-an-id"}})),
        "This show isn't there any more."
    );
}

#[test]
fn search_finds_shows_and_episodes() {
    let r = rig();
    let show = r.follow();
    let hits = r.ok(json!({"call": "podcasts_search", "args": {"text": "BREAD"}}));
    assert_eq!(
        hits,
        json!([{"show": show, "show_name": "History Hour", "episode": "ep-2", "title": "Bread in Rome"}])
    );
}

#[test]
fn played_downloads_go_after_the_days_chosen_and_partial_ones_at_start() {
    let r = rig();
    let show = r.follow();
    r.world
        .sound("https://podcasts.test/history/1.mp3", 10, "audio/mpeg");
    r.ok(json!({"call": "podcasts_download", "args": {"show": show, "episode": "ep-1"}}));
    r.ok(json!({"call": "podcasts_played", "args": {"show": show, "episode": "ep-1", "played": true}}));
    let stray = r.root.join("downloads").join(&show).join("x.mp3.part");
    fs::write(&stray, b"half").unwrap();
    r.ok(json!({"call": "podcasts_keep", "args": {"days": 7}}));
    assert_eq!(
        r.ok(json!({"call": "podcasts_view"}))["space"],
        10,
        "kept for 7 days"
    );
    assert!(!stray.exists(), "a partial download is gone");
    r.world.now.set(NOW + 8 * 86_400);
    r.ok(json!({"call": "app_ready"}));
    let v = r.ok(json!({"call": "podcasts_view"}));
    assert_eq!(
        (v["space"].clone(), v["keep_days"].clone()),
        (json!(0), json!(7))
    );
}

#[test]
fn calls_only_in_their_exact_shape() {
    let r = rig();
    for body in [
        json!({"call": "podcasts_view", "args": {}}),
        json!({"call": "podcasts_follow"}),
        json!({"call": "podcasts_follow", "args": {"url": "https://podcasts.test/f"}}),
        json!({"call": "podcasts_speed", "args": {"percent": 300}}),
        json!({"call": "podcasts_speed", "args": {"percent": 1.5}}),
        json!({"call": "podcasts_keep", "args": {"days": 3}}),
        json!({"call": "podcasts_sleep", "args": {"minutes": 1000}}),
        json!({"call": "podcasts_search", "args": {"text": "x".repeat(300)}}),
        json!({"call": "podcasts_delete_everything"}),
    ] {
        assert_eq!(
            r.err(body.clone()),
            "I didn't understand that request.",
            "{body}"
        );
    }
    for body in [
        json!({"call": "agent_ask", "args": {"text": "hi"}}),
        json!({"call": "monitor_view"}),
        json!({"call": "notes_list"}),
    ] {
        assert_eq!(r.err(body.clone()), "This app can't do that.", "{body}");
    }
    assert!(r.world.asked().is_empty());
}

#[test]
fn its_calls_keep_the_call_rules() {
    assert_eq!(call_rule_problems::<PodcastsCall>(), Vec::<String>::new());
}
