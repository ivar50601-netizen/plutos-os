use std::cell::{Cell, RefCell};

use pikko_app_bridge::PodcastsWhich;
use pikko_music_core::source::{Fault as Trouble, Source, SourceEvent};

use super::player::{Sound, find};
use super::*;

const DAY: i64 = 86_400;
/// Tue, 08 Jun 2027 06:00:00 GMT.
const TODAY: i64 = 1_812_434_400;

fn feed_of(name: &str, picture: &str, episodes: &[&str]) -> Vec<u8> {
    let items: String = episodes
        .iter()
        .map(|e| {
            format!(
                "<item><title>{e}</title><guid>{e}</guid><description>About {e}.</description>\
                 <enclosure url=\"http://a.example/{e}.mp3\" type=\"audio/mpeg\"/></item>"
            )
        })
        .collect();
    format!(
        "<rss version=\"2.0\"><channel><title>{name}</title><description>Made up.</description>\
         <image><url>{picture}</url></image>{items}</channel></rss>"
    )
    .into_bytes()
}

fn got(status: u16, body: Vec<u8>) -> Given {
    moved(status, body, None)
}

fn moved(status: u16, body: Vec<u8>, to: Option<&str>) -> Given {
    Given::read(Got {
        status,
        headers: vec![("etag".into(), "\"one\"".into())],
        body,
        url: String::new(),
        moved_to: to.map(str::to_owned),
    })
}

/// A computer that can't play AAC.
fn plays(kind: &str) -> bool {
    kind != "m4a"
}

struct Shows {
    home: tempfile::TempDir,
    core: PodcastsCore,
}

impl Shows {
    fn new() -> Shows {
        let home = tempfile::tempdir().expect("a folder");
        let core = Shows::open(&home);
        Shows { home, core }
    }

    fn open(home: &tempfile::TempDir) -> PodcastsCore {
        let folders = Folders::of(home.path(), |_| None);
        PodcastsCore::open(folders, Some(SystemTime::now()), plays).expect("the shows")
    }

    /// The program ends and starts again.
    fn again(&mut self) {
        self.core = Shows::open(&self.home);
    }

    fn garden(&mut self) -> Uuid {
        let feed = feed_of("Garden", "https://a.example/g.png", &["Soil", "Seeds"]);
        let done = self
            .core
            .follow("https://a.example/garden", got(200, feed), TODAY);
        done.expect("followed").show
    }

    fn list(&self, which: PodcastsWhich) -> Vec<(String, u32, bool)> {
        let list = self.core.list(&which, 100).expect("a list").episodes;
        list.into_iter()
            .map(|e| (e.title, e.position_s, e.played))
            .collect()
    }
}

#[test]
fn an_address_in_any_form() {
    for typed in [
        "https://A.example/feed",
        "  a.example/feed ",
        "feed:https://a.example/feed",
        "HTTPS://a.example/feed#top",
    ] {
        let url = address(typed);
        assert_eq!(url.as_deref(), Some("https://a.example/feed"), "{typed}");
    }
    for typed in [
        "",
        "garden talk",
        "garden",
        "file:///etc/passwd",
        "javascript:a.b",
        "/a.b",
    ] {
        assert_eq!(address(typed), None, "{typed}");
    }
    assert_eq!(
        address("a.example:8443/f").as_deref(),
        Some("https://a.example:8443/f")
    );
    assert_eq!(secure("http://a.example/x"), "https://a.example/x");
    assert_eq!(
        secure("http://127.0.0.1.example/x"),
        "https://127.0.0.1.example/x"
    );
}

#[test]
fn only_a_show_is_followed_and_only_once() {
    let mut s = Shows::new();
    let page = got(200, b"<html><body>Our show</body></html>".to_vec());
    let feed = feed_of("Garden", "", &["Soil"]);
    for (gave, says) in [
        (page, "RSS"),
        (got(404, feed.clone()), "nothing at that address"),
        (got(403, feed.clone()), "didn't let Plutos in"),
        (got(503, feed.clone()), "Try again later"),
    ] {
        let no = s.core.follow("https://a.example/garden", gave, TODAY);
        let no = no.expect_err("not a show");
        assert!(no.contains(says), "{no}");
        assert!(s.core.rows().shows.is_empty());
    }

    let show = s.garden();
    assert_eq!(s.core.rows().shows[0].name, "Garden");
    for url in ["https://a.example/garden", "http://a.example/garden"] {
        let same = s.core.follow(url, got(200, feed.clone()), TODAY);
        let same = same.expect("known");
        assert_eq!((same.show, same.already), (show, true));
    }
    assert_eq!(s.core.rows().shows.len(), 1);
}

#[test]
fn a_check_sends_what_the_server_said_and_brings_what_is_new() {
    let mut s = Shows::new();
    let show = s.garden();
    assert!(s.list(PodcastsWhich::New).is_empty(), "all old at first");
    let (due, next) = s.core.due(TODAY).expect("read");
    assert_eq!((due.len(), next), (0, Some(TODAY + 4 * 3600)));

    let later = TODAY + DAY;
    let (due, _) = s.core.due(later).expect("read");
    assert_eq!(due[0].headers, [("If-None-Match", "\"one\"".to_owned())]);
    let before = s.core.rows();
    let same = got(304, Vec::new());
    s.core.answered(show, Some(same), later).expect("kept");
    assert_eq!(s.core.rows(), before, "nothing to show again");

    let feed = feed_of("Garden", "", &["Roots", "Soil", "Seeds"]);
    let later = later + DAY;
    s.core
        .answered(show, Some(got(200, feed)), later)
        .expect("kept");
    assert_eq!(s.list(PodcastsWhich::New), [("Roots".to_owned(), 0, false)]);
    let rows = s.core.rows();
    assert_eq!((rows.new, rows.shows[0].new), (1, 1));
    assert_ne!(rows.revision, before.revision);
    s.core.clear_new().expect("emptied");
    assert_eq!(s.core.rows().new, 0);
    assert_eq!(s.list(PodcastsWhich::Show(show)).len(), 3);
}

#[test]
fn a_show_says_when_it_cant_be_checked() {
    let mut s = Shows::new();
    let show = s.garden();
    let problem = |c: &PodcastsCore| {
        let list = c.list(&PodcastsWhich::Show(show), 1).expect("a list");
        list.about.expect("about it").problem
    };
    let mut at = TODAY;
    for failures in 1..=3 {
        assert_eq!(problem(&s.core), None, "after {failures} failures");
        at += 8 * DAY;
        s.core.answered(show, None, at).expect("kept");
    }
    assert!(problem(&s.core).expect("words").contains("keeps trying"));
    let fine = got(304, Vec::new());
    s.core
        .answered(show, Some(fine), at + 8 * DAY)
        .expect("kept");
    assert_eq!(problem(&s.core), None);
    let gone = got(410, Vec::new());
    s.core
        .answered(show, Some(gone), at + 16 * DAY)
        .expect("kept");
    assert!(problem(&s.core).expect("words").contains("closed for good"));
}

#[test]
fn a_picture_is_kept_until_the_show_has_another() {
    let mut s = Shows::new();
    let show = s.garden();
    assert_eq!(s.core.rows().shows[0].art, None);
    let first = s.core.picture(show).expect("one to fetch");
    assert_eq!(first.url, "https://a.example/g.png");
    assert!(is_picture(&first.name), "{}", first.name);
    s.core.keep_picture(&first, b"small").expect("kept");
    assert_eq!(s.core.picture(show), None);
    s.again();
    let art = s.core.rows().shows[0].art.clone().expect("a picture");
    assert_eq!(art, format!("art/{}", first.name));

    let feed = feed_of("Garden", "https://a.example/new.png", &["Soil"]);
    s.core
        .answered(show, Some(got(200, feed)), TODAY + DAY)
        .expect("kept");
    let second = s.core.picture(show).expect("another");
    // The first one comes late.
    s.core.keep_picture(&first, b"small").expect("no harm");
    assert_eq!(s.core.rows().shows[0].art, None);
    s.core.no_picture(&first);
    assert_eq!(s.core.picture(show).as_ref(), Some(&second));
    s.core.no_picture(&second);
    assert_eq!(s.core.picture(show), None, "not fetched at every check");
    s.again();
    assert_eq!(s.core.picture(show), None);
    assert_eq!(s.core.rows().shows[0].art, None);
    let folder = Folders::of(s.home.path(), |_| None).art;
    make_old(&folder.join(&second.name), 8);
    s.again();
    assert_eq!(s.core.picture(show).as_ref(), Some(&second), "in a week");
    s.core.keep_picture(&second, b"small").expect("kept");
    let files = || std::fs::read_dir(&folder).expect("a folder").count();
    assert_eq!(files(), 1);
    s.core.unfollow(show).expect("unfollowed");
    s.again();
    assert_eq!(files(), 0);

    for bad in ["", "x.jpg", "../../x-00000000.jpg", "a/b"] {
        assert!(!is_picture(bad), "{bad}");
    }
    assert!(!is_picture(&first.name.replace(".jpg", "/jpg")));
    assert!(!is_picture(&format!("{}{}", first.name, ".jpg")));
}

#[test]
fn the_place_outlives_the_program() {
    let mut s = Shows::new();
    let show = s.garden();
    let mut place = Place {
        show,
        episode: "Soil".into(),
        at: 700,
        length: Some(1800),
        ended: false,
    };
    s.core.keep_place(&place).expect("kept");
    place.at = 730;
    // The program ends before the show has this one.
    s.core.note_place(&place);
    s.core.set_speed(150);
    assert_eq!(s.list(PodcastsWhich::Show(show))[0].1, 700);
    s.again();
    assert_eq!(s.list(PodcastsWhich::Show(show))[0].1, 730);
    let last = s.core.last().expect("the last one");
    assert_eq!(
        (last.at, last.length, s.core.speed()),
        (730, Some(1800), 150)
    );
    assert_eq!(last.url, "https://a.example/Soil.mp3");

    place.ended = true;
    s.core.keep_place(&place).expect("kept");
    s.again();
    assert_eq!(
        s.list(PodcastsWhich::Show(show))[0],
        ("Soil".into(), 0, true)
    );
    assert_eq!(s.core.last(), None);

    s.core.unfollow(show).expect("unfollowed");
    s.core.keep_place(&place).expect("no harm");
}

#[test]
fn a_file_that_cant_be_read_is_no_reason_to_stop() {
    let mut s = Shows::new();
    s.garden();
    let kept = Folders::of(s.home.path(), |_| None).kept;
    std::fs::create_dir_all(kept.parent().expect("a folder")).expect("made");
    std::fs::write(kept, "{\"speed\":").expect("written");
    s.again();
    assert_eq!((s.core.speed(), s.core.last()), (100, None));
    assert_eq!(s.core.rows().shows.len(), 1);
}

#[test]
fn nothing_is_deleted_when_what_was_chosen_cant_be_read() {
    let mut s = Shows::new();
    let show = s.garden();
    let soil = s.download(show, "Soil");
    s.core.set_played(show, "Soil", true).expect("marked");
    s.core.want(show, "Seeds").expect("wanted");
    let part = s.part("Seeds").part;
    s.core.set_keep_days(None).expect("kept");
    let kept = Folders::of(s.home.path(), |_| None).kept;
    std::fs::write(kept, "{\"speed\":").expect("written");
    s.again();
    assert_eq!(s.core.rows().keep_days, None);
    s.core.tidy(TODAY + 99 * DAY, None);
    assert!(soil.exists() && part.exists());
}

#[test]
fn a_choice_that_cant_be_kept_is_said_and_not_shown() {
    let mut s = Shows::new();
    s.garden();
    let kept = Folders::of(s.home.path(), |_| None).kept;
    let folder = kept.parent().expect("a folder").to_owned();
    std::fs::create_dir_all(folder.parent().expect("a folder")).expect("made");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::write(&folder, "in the way").expect("written");
    assert!(s.core.set_keep_days(None).is_err());
    assert_eq!(s.core.rows().keep_days, Some(7));
}

#[test]
fn an_unsure_clock_empties_no_bin() {
    let mut s = Shows::new();
    let show = s.garden();
    s.core.unfollow(show).expect("unfollowed");
    let folders = Folders::of(s.home.path(), |_| None);
    let file = folders.library.join(format!("deleted/{show}.json"));
    make_old(&file, 90);
    s.core = PodcastsCore::open(folders, None, plays).expect("the shows");
    s.core.restore(show).expect("still there");
}

#[test]
fn a_show_followed_again_has_its_places_and_downloads() {
    let mut s = Shows::new();
    let show = s.garden();
    let soil = s.download(show, "Soil");
    let place = Place {
        show,
        episode: "Seeds".into(),
        at: 700,
        length: Some(1800),
        ended: false,
    };
    s.core.keep_place(&place).expect("kept");
    s.core.unfollow(show).expect("unfollowed");
    s.again();
    assert_eq!(s.garden(), show);
    let track = s.core.track(show, "Soil").expect("an episode");
    assert_eq!(track.file, Some(soil));
    assert_eq!(s.core.track(show, "Seeds").expect("an episode").at, 700);
}

#[test]
fn an_episode_of_a_kind_that_cant_be_played_says_so() {
    let mut s = Shows::new();
    let feed = feed_of("Garden", "", &["Soil", "Seeds"]);
    let feed = String::from_utf8(feed).expect("text");
    let feed = feed.replace("Seeds.mp3", "Seeds.m4a").into_bytes();
    let done = s.core.follow("https://a.example/x", got(200, feed), TODAY);
    let show = PodcastsWhich::Show(done.expect("followed").show);
    let list = s.core.list(&show, 9).expect("a list").episodes;
    let can: Vec<bool> = list.iter().map(|e| e.can_play).collect();
    assert_eq!(can, [true, false]);
}

fn make_old(file: &Path, days: u64) {
    let then = SystemTime::now() - Duration::from_secs(days * 86_400);
    let file = File::options().write(true).open(file).expect("a file");
    file.set_modified(then).expect("aged");
}

#[test]
fn a_show_that_moved_for_good_is_followed_where_it_is_now() {
    let mut s = Shows::new();
    let show = s.garden();
    let feed = feed_of("Garden", "", &["Soil"]);
    let new = "https://b.example/garden";
    let there = || moved(200, feed.clone(), Some(new));
    s.core
        .answered(show, Some(there()), TODAY + DAY)
        .expect("kept");
    s.again();
    assert_eq!(s.core.followed(new), Some(show));
    // Its old address leads to the show that is there.
    let old = "https://a.example/garden";
    assert_eq!(s.core.followed(old), None);
    let same = s.core.follow(old, there(), TODAY + DAY).expect("it");
    assert_eq!((same.show, same.already), (show, true));
}

#[test]
fn a_server_that_cant_be_found_doesnt_make_the_computer_offline() {
    assert_eq!(really(Fault::Offline, true), Fault::Failed);
    assert_eq!(really(Fault::Offline, false), Fault::Offline);
    assert_eq!(really(Fault::Refused, true), Fault::Refused);
}

#[test]
fn what_plays_is_a_file_or_on_the_internet() {
    let file = "file:///music/rye.mp3";
    assert_eq!(find(file).as_deref(), Ok(file));
    let near = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    near.set_nonblocking(true).expect("no waiting");
    let port = near.local_addr().expect("its address").port();
    for url in [
        format!("https://127.0.0.1:{port}/rye.mp3"),
        format!("https://localhost:{port}/rye.mp3"),
        "http://a.example/rye.mp3".to_owned(),
    ] {
        assert_eq!(find(&url), Err(Trouble::Refused), "{url}");
    }
    assert!(near.accept().is_err());
}

impl Shows {
    /// The first download in the queue, with this much of it here.
    fn part(&self, of: &str) -> Order {
        let order = self.core.next_download(|w| w.episode == of);
        let order = order.expect("one to download");
        std::fs::write(&order.part, "so far").expect("written");
        order
    }

    fn download(&mut self, show: Uuid, episode: &str) -> PathBuf {
        self.core.want(show, episode).expect("wanted");
        let order = self.part(episode);
        self.core.arrived(&order, TODAY).expect("here")
    }

    fn wanted(&self) -> Vec<String> {
        let wanted = self.core.rows().wanted.into_iter();
        wanted.map(|w| w.episode).collect()
    }
}

#[test]
fn a_download_goes_on_after_a_restart_and_then_is_played() {
    let mut s = Shows::new();
    let show = s.garden();
    for episode in ["Soil", "Seeds", "Soil"] {
        s.core.want(show, episode).expect("wanted");
    }
    assert!(s.core.want(show, "Stones").is_err());
    assert_eq!(s.wanted(), ["Soil", "Seeds"]);
    let order = s.part("Soil");
    assert_eq!(order.url, "https://a.example/Soil.mp3");
    s.core.tagged(&order, Some("\"one\"".into()));

    s.again();
    assert_eq!(s.wanted(), ["Soil", "Seeds"]);
    let first = s.core.next_download(|_| true).expect("the same");
    assert_eq!(first.wanted.tag.as_deref(), Some("\"one\""));
    assert_eq!(std::fs::read(&first.part).expect("a part"), b"so far");
    let file = s.core.arrived(&first, TODAY).expect("here");
    assert!(!first.part.exists());
    assert_eq!((s.wanted(), s.core.rows().space), (vec!["Seeds".into()], 6));
    assert_eq!(s.list(PodcastsWhich::Downloads).len(), 2);
    let track = s.core.track(show, "Soil").expect("an episode");
    assert_eq!(track.file, Some(file.clone()));
    s.core.want(show, "Soil").expect("it is here");
    assert_eq!(s.wanted(), ["Seeds"]);

    // Someone deletes it by hand.
    std::fs::remove_file(file).expect("deleted");
    assert_eq!(s.core.track(show, "Soil").expect("an episode").file, None);
    assert_eq!(s.core.rows().space, 0);
}

#[test]
fn a_download_is_removed_wherever_it_is() {
    let mut s = Shows::new();
    let show = s.garden();
    let file = s.download(show, "Soil");
    s.core.want(show, "Seeds").expect("wanted");
    let part = s.part("Seeds").part;
    for episode in ["Soil", "Seeds"] {
        s.core.remove_download(show, episode).expect("removed");
    }
    assert!(!file.exists() && !part.exists());
    assert!(s.list(PodcastsWhich::Downloads).is_empty());
    assert_eq!((s.wanted().len(), s.core.rows().space), (0, 0));

    s.core.want(show, "Seeds").expect("wanted");
    let part = s.part("Seeds").part;
    s.core.unfollow(show).expect("unfollowed");
    assert_eq!(
        (s.wanted().len(), s.core.next_download(|_| true)),
        (0, None)
    );
    s.core.restore(show).expect("followed");
    assert_eq!(s.wanted(), ["Seeds"], "Undo brings it back");
    s.core.unfollow(show).expect("unfollowed");
    s.again();
    assert!(!part.exists());
}

#[test]
fn played_downloads_go_after_a_while_but_not_what_is_on() {
    let mut s = Shows::new();
    let show = s.garden();
    let (soil, seeds) = (s.download(show, "Soil"), s.download(show, "Seeds"));
    s.core.set_played(show, "Soil", true).expect("marked");
    let on = (show, "Soil".to_owned());
    s.core.tidy(TODAY + 6 * DAY, None);
    s.core.tidy(TODAY + 8 * DAY, Some(&on));
    s.core.set_keep_days(None).expect("kept");
    s.core.tidy(TODAY + 99 * DAY, None);
    assert!(soil.exists() && seeds.exists());
    s.core.set_keep_days(Some(30)).expect("kept");
    s.again();
    assert_eq!(s.core.rows().keep_days, Some(30));
    s.core.tidy(TODAY + 29 * DAY, None);
    assert!(soil.exists());
    s.core.tidy(TODAY + 31 * DAY, None);
    assert!(!soil.exists() && seeds.exists());
    assert_eq!(s.core.rows().space, 6);
}

#[test]
fn why_a_download_stopped() {
    let status = |s| why_not(NotSaved::Status(s), MAX_EPISODE);
    assert_eq!([status(404), status(403)], [IS_GONE, NOT_GIVEN]);
    assert_eq!([status(503), status(429)], [BROKEN_OFF, BROKEN_OFF]);
    let fault = |f, most| why_not(NotSaved::Fault(f), most);
    assert_eq!(fault(Fault::TooBig, MAX_EPISODE), TOO_BIG);
    assert_eq!(fault(Fault::TooBig, 10), NO_ROOM);
    assert_eq!(fault(Fault::Offline, 10), NO_INTERNET);
    let full = glib::Error::new(gio::IOErrorEnum::NoSpace, "");
    assert_eq!(why_not(NotSaved::Disk(full), 10), NO_ROOM);
}

/// A made-up sound card.
#[derive(Default)]
struct Fake {
    opened: RefCell<Vec<Source>>,
    does: RefCell<Vec<String>>,
    place: Cell<Option<u32>>,
    stuck: Cell<bool>,
}

impl Sound for Fake {
    fn open(&self, s: &Source) {
        self.opened.borrow_mut().push(s.clone());
        self.place.set(None);
    }
    fn listen(&self, on: bool) {
        self.does.borrow_mut().push(format!("listen {on}"));
    }
    fn jump(&self, to: u32) -> bool {
        self.does.borrow_mut().push(format!("jump {to}"));
        !self.stuck.get()
    }
    fn speed(&self, percent: u32) -> bool {
        self.does.borrow_mut().push(format!("speed {percent}"));
        !self.stuck.get()
    }
    fn place(&self) -> Option<u32> {
        self.place.get()
    }
    fn stop(&self) {
        self.does.borrow_mut().push("stop".into());
    }
}

fn track(episode: &str, at: u32) -> Track {
    Track {
        show: Uuid::from_u128(7),
        episode: episode.into(),
        title: episode.into(),
        show_name: "Garden".into(),
        url: format!("https://a.example/{episode}.mp3"),
        file: None,
        length: Some(1800),
        at,
    }
}

#[allow(clippy::arc_with_non_send_sync)]
fn player(last: Option<Track>) -> (Player, Arc<Fake>) {
    let sound = Arc::new(Fake::default());
    let mut player = Player::new("Plutos", 100, last);
    player.plug(sound.clone());
    (player, sound)
}

/// Where it is, what it does and whether something is wrong.
fn how(p: &Player) -> (u32, PodcastsPlay, bool) {
    let v = p.view(None).expect("an episode");
    (v.position_s, v.play, v.problem.is_some())
}

#[test]
fn it_goes_on_from_the_place_of_last_time() {
    let (mut p, sound) = player(Some(track("Soil", 600)));
    assert_eq!(how(&p), (600, PodcastsPlay::Paused, false));
    assert!(sound.opened.borrow().is_empty(), "nothing is asked for yet");
    assert_eq!(p.skip(-15).map(|p| p.at), Some(585));
    p.set_speed(150);
    p.resume();
    let s = sound.opened.borrow()[0].clone();
    assert_eq!((s.start_s, s.speed, s.agent.as_str()), (585, 150, "Plutos"));
    assert_eq!(how(&p), (585, PodcastsPlay::Waiting, false));
    p.hear(s.id, SourceEvent::Playing);
    sound.place.set(Some(590));
    assert_eq!(how(&p), (590, PodcastsPlay::Playing, false));
    assert_eq!(p.pause().map(|p| p.at), Some(590));
    assert_eq!(p.pause(), None, "it was held already");
    p.resume();
    assert_eq!(how(&p), (590, PodcastsPlay::Playing, false));
    assert_eq!(sound.opened.borrow().len(), 1);

    p.pause();
    p.rest();
    assert_eq!(sound.does.borrow().last().map(String::as_str), Some("stop"));
    p.resume();
    assert_eq!(sound.opened.borrow()[1].start_s, 590);
}

#[test]
fn another_episode_keeps_the_place_in_the_one_before() {
    let (mut p, sound) = player(None);
    assert_eq!(p.start(track("Soil", 0)), None);
    let first = sound.opened.borrow()[0].id;
    p.hear(first, SourceEvent::Playing);
    sound.place.set(Some(42));
    // Held and moved, which the show doesn't know yet.
    p.pause();
    sound.place.set(None);
    p.go(50);
    let before = p.start(track("Seeds", 5)).expect("the one before");
    assert_eq!((before.episode.as_str(), before.at), ("Soil", 50));
    assert_eq!(
        p.hear(first, SourceEvent::Ended),
        None,
        "it isn't on any more"
    );
    assert!(p.is_on(Uuid::from_u128(7), "Seeds"));
    assert_eq!(p.leave().map(|p| p.at), Some(5));
    assert_eq!(p.view(None), None);
}

#[test]
fn it_never_goes_past_an_end() {
    let (mut p, sound) = player(Some(track("Soil", 5)));
    p.resume();
    assert_eq!(p.skip(-15).map(|p| p.at), Some(0));
    assert_eq!(p.go(9999).map(|p| p.at), Some(1799));
    assert_eq!(*sound.does.borrow(), ["jump 0", "jump 1799"]);
    let run = sound.opened.borrow()[0].id;
    let end = p.hear(run, SourceEvent::Ended).expect("a place");
    assert!(end.ended);
    assert_eq!(how(&p), (0, PodcastsPlay::Paused, false));
    p.resume();
    assert_eq!(sound.opened.borrow()[1].start_s, 0, "from the start again");
    for (asked, is) in [(0, 80), (90, 90), (u32::MAX, 200)] {
        assert_eq!(p.set_speed(asked), Some(is));
    }
}

#[test]
fn a_lost_connection_keeps_the_place() {
    let (mut p, sound) = player(None);
    p.start(track("Soil", 100));
    let failed = |at| SourceEvent::Failed {
        why: Trouble::Unreachable,
        at,
    };
    p.hear(1, failed(None));
    assert_eq!(how(&p), (100, PodcastsPlay::Paused, true));
    let first = p.view(None).and_then(|v| v.problem).expect("words");
    assert!(first.contains("couldn't be reached"), "{first}");
    p.resume();
    assert_eq!(how(&p), (100, PodcastsPlay::Waiting, false));
    p.hear(2, SourceEvent::Playing);
    let kept = p.hear(2, failed(Some(130))).expect("a place");
    assert_eq!(kept.at, 130);
    let then = p.view(None).and_then(|v| v.problem).expect("words");
    assert!(then.contains("lost"), "{then}");
    p.resume();
    assert_eq!(sound.opened.borrow()[2].start_s, 130);
}

#[test]
fn a_server_that_only_gives_the_whole_of_it() {
    let (mut p, sound) = player(None);
    p.set_speed(150);
    p.start(track("Soil", 900));
    let no = SourceEvent::Failed {
        why: Trouble::NoSeeking,
        at: None,
    };
    assert_eq!(p.hear(1, no), None);
    let again = sound.opened.borrow()[1].clone();
    assert_eq!((again.start_s, again.speed), (0, 100));
    p.hear(again.id, SourceEvent::Playing);
    assert_eq!(how(&p), (0, PodcastsPlay::Playing, true), "and it says so");
    assert_eq!(p.view(None).map(|v| v.speed), Some(100));
    sound.place.set(Some(60));
    assert_eq!((p.skip(30), p.set_speed(200)), (None, None));
    assert_eq!(p.pause(), None, "the place from before is worth more");
    p.resume();
    sound.place.set(Some(901));
    assert_eq!(p.pause().map(|p| p.at), Some(901));

    let (mut p, sound) = player(None);
    p.start(track("Soil", 0));
    p.hear(1, SourceEvent::Playing);
    sound.place.set(Some(20));
    sound.stuck.set(true);
    assert_eq!((p.skip(30), p.set_speed(200)), (None, None));
    assert_eq!(how(&p), (20, PodcastsPlay::Playing, true));
    assert_eq!(p.view(None).map(|v| v.speed), Some(100));
}

#[test]
fn a_file_is_played_when_there_is_one() {
    let file = || Some(PathBuf::from("/a b/Soil.mp3"));
    let last = Track {
        file: file(),
        ..track("Soil", 600)
    };
    let (mut p, sound) = player(Some(last));
    p.resume();
    assert_eq!(sound.opened.borrow()[0].uri, "file:///a%20b/Soil.mp3");
    p.hear(1, SourceEvent::Playing);
    sound.place.set(Some(610));
    p.has_file(None);
    assert_eq!(how(&p), (610, PodcastsPlay::Playing, false), "it goes on");
    p.pause();
    p.has_file(None);
    p.resume();
    let s = sound.opened.borrow()[1].clone();
    assert_eq!(
        (s.uri.as_str(), s.start_s),
        ("https://a.example/Soil.mp3", 610)
    );

    // What its server can't do, its file can.
    let (mut p, sound) = player(None);
    p.start(track("Soil", 900));
    let no = SourceEvent::Failed {
        why: Trouble::NoSeeking,
        at: None,
    };
    p.hear(1, no);
    p.hear(2, SourceEvent::Playing);
    sound.place.set(Some(60));
    p.pause();
    p.has_file(file());
    p.resume();
    assert_eq!(sound.opened.borrow()[2].start_s, 900);
    assert_eq!(how(&p), (900, PodcastsPlay::Waiting, false));
}

#[test]
fn held_before_it_could_begin() {
    let (mut p, _) = player(None);
    p.start(track("Soil", 10));
    p.pause();
    p.hear(1, SourceEvent::Length(1799));
    p.hear(1, SourceEvent::Waiting);
    assert_eq!(how(&p), (10, PodcastsPlay::Paused, false));
    p.resume();
    assert_eq!(how(&p), (10, PodcastsPlay::Waiting, false));
    assert_eq!(
        p.view(Some(60)).map(|v| (v.length_s, v.sleep_s)),
        Some((Some(1799), Some(60)))
    );
}
