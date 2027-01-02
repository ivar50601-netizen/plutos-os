//! The front page, a category and an app's own page: the helper's answers as
//! the page gets them. Everything is read into the shared types and cleaned
//! again here, and a picture is only ever a file the helper kept, by token.

use std::path::Path;

use pikko_appsrc::details::{
    BLOCKS_MAX, NOTE_BLOCKS_MAX, PICTURES_MAX, RELEASES_MAX, is_list, main_category, tidy,
};
use pikko_appsrc::{AppEntry, AppRef, Block, Details};
use serde_json::{Value, json};

use crate::helper::{Output, SHELF_TIMEOUT};
use crate::{StoreModule, reach, source_word};

const MAX_CARDS: usize = 12;
/// The pictures at the top of a list.
const LIST_CARDS: usize = 3;
const MAX_LISTED: usize = 60;
const MAX_CHART: usize = 10;
const MAX_EVENTS: usize = 24;
const MAX_NEWS: usize = 3;
const MAX_COLLECTIONS: usize = 6;
const MAX_UPDATES: usize = 200;

pub const OLD_LINE: &str = "The store can't be reached right now. Showing the last list.";
const NO_LIST: &str = "I couldn't get that list right now. Please try again.";
const NO_UPDATES: &str = "I couldn't look for updates. Please try again.";
const NO_DETAILS: &str = "I couldn't get the details for that app.";
const NO_CATEGORY: &str = "I don't know that category.";

/// The helper's answer, or its words for why there is none.
fn answer(out: &Output, fallback: &str) -> Result<Value, String> {
    match (&out.ok, &out.error) {
        (Some(v), _) => Ok(v.clone()),
        (None, Some((_, m))) if !m.is_empty() => Err(m.clone()),
        _ => Err(fallback.to_owned()),
    }
}

/// An entry with an id every source would accept.
fn entry(v: &Value) -> Option<AppEntry> {
    let e: AppEntry = serde_json::from_value(v.clone()).ok()?;
    AppRef::parse(e.app.source, &e.app.id).ok()?;
    Some(e)
}

/// Stars as the page shows them: from 1 to 5, and by somebody.
fn stars(v: &Value) -> Option<Value> {
    let average = v["average"].as_f64().filter(|a| (1.0..=5.0).contains(a))?;
    let count = v["count"].as_u64().filter(|n| *n > 0)?;
    Some(json!({"average": average, "count": count}))
}

fn blocks(list: &[Block], max: usize) -> Vec<Value> {
    list.iter()
        .take(max)
        .map(|b| json!({ "kind": b.kind, "text": tidy(&b.text, 1000) }))
        .collect()
}

impl StoreModule {
    fn picture(&self, v: &Value) -> Option<Value> {
        let file = Path::new(v["file"].as_str()?);
        let src = self.icons.lock().ok()?.picture_url(file)?;
        Some(json!({
            "src": src,
            "caption": tidy(v["caption"].as_str().unwrap_or(""), 200),
            "width": v["width"].as_u64()?,
            "height": v["height"].as_u64()?,
        }))
    }

    fn card(&self, v: &Value) -> Option<Value> {
        let mut card = self.entry_json(&entry(&v["entry"])?);
        card["picture"] = json!(self.picture(&v["picture"]));
        Some(card)
    }

    fn entries(&self, v: &Value, max: usize) -> Vec<Value> {
        let list = v.as_array().into_iter().flatten();
        list.filter_map(entry)
            .take(max)
            .map(|e| self.entry_json(&e))
            .collect()
    }

    /// A new version, in its maker's own words, with a picture if there is one.
    fn event(&self, v: &Value) -> Option<Value> {
        let mut row = self.card(v)?;
        let line = tidy(v["line"].as_str()?, 300);
        if line.is_empty() {
            return None;
        }
        let notes: Vec<Block> = serde_json::from_value(v["notes"].clone()).ok()?;
        row["version"] = json!(tidy(v["version"].as_str()?, 60));
        row["date_unix"] = json!(v["date_unix"].as_i64()?);
        row["week"] = json!(v["week"] == true);
        row["line"] = json!(line);
        row["notes"] = json!(blocks(&notes, NOTE_BLOCKS_MAX));
        Some(row)
    }

    fn event_list(&self, v: &Value, max: usize) -> Vec<Value> {
        let list = v.as_array().into_iter().flatten();
        list.filter_map(|e| self.event(e)).take(max).collect()
    }

    pub(crate) async fn events(&self) -> Result<Value, String> {
        let out = self.helper.run(&["events"], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        let ours = v["collections"].as_array().into_iter().flatten();
        let ours = ours.filter_map(|c| {
            let title = tidy(c["title"].as_str()?, 100);
            let apps = self.entries(&c["apps"], MAX_CARDS);
            let line = tidy(c["line"].as_str().unwrap_or(""), 200);
            let real = !title.is_empty() && !apps.is_empty();
            real.then(|| json!({"title": title, "line": line, "apps": apps}))
        });
        Ok(json!({
            "old_line": (v["old"] == true).then_some(OLD_LINE),
            "events": self.event_list(&v["events"], MAX_EVENTS),
            "collections": ours.take(MAX_COLLECTIONS).collect::<Vec<_>>(),
        }))
    }

    pub(crate) async fn today(&self) -> Result<Value, String> {
        let out = self.helper.run(&["today"], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        let picks = v["picks"].as_array().into_iter().flatten();
        let picks: Vec<Value> = picks.filter_map(|p| self.card(p)).take(MAX_CARDS).collect();
        let old = v["old"] == true;
        let mut reply = reach(&out);
        reply["day"] = json!(v["day"].as_str().map(|d| tidy(d, 10)));
        reply["old_line"] = json!(old.then_some(OLD_LINE));
        reply["app_of_the_day"] = json!(self.card(&v["app_of_the_day"]));
        reply["picks"] = json!(picks);
        reply["news"] = json!(self.event_list(&v["news"], MAX_NEWS));
        reply["featured"] = json!(self.entries(&v["featured"], MAX_CARDS));
        Ok(reply)
    }

    pub(crate) async fn category(&self, word: &str) -> Result<Value, String> {
        if !is_list(word) {
            return Err(NO_CATEGORY.into());
        }
        let out = self.helper.run(&["category", word], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        let old = v["old"] == true;
        let cards = v["cards"].as_array().into_iter().flatten();
        // A card here is its picture: without one the app is only in the list.
        let cards: Vec<Value> = cards
            .filter_map(|c| self.card(c))
            .filter(|c| c["picture"].is_object())
            .take(LIST_CARDS)
            .collect();
        Ok(json!({
            "category": word,
            "cards": cards,
            "news": self.event_list(&v["news"], MAX_NEWS),
            "old_line": old.then_some(OLD_LINE),
            "apps": self.entries(&v["apps"], MAX_LISTED),
        }))
    }

    pub(crate) async fn page(&self, app: &AppRef) -> Result<Value, String> {
        let out = self
            .helper
            .run(
                &["details", source_word(app.source), &app.id],
                SHELF_TIMEOUT,
            )
            .await?;
        let v = answer(&out, NO_DETAILS)?;
        let count = v["pictures"].as_u64().unwrap_or(0).min(PICTURES_MAX as u64);
        let d: Details = serde_json::from_value(v).map_err(|_| NO_DETAILS.to_owned())?;
        if d.entry.app != *app {
            return Err(NO_DETAILS.into());
        }
        let releases: Vec<Value> = d
            .releases
            .iter()
            .take(RELEASES_MAX)
            .map(|r| {
                json!({
                    "version": tidy(&r.version, 60),
                    "date_unix": r.date_unix,
                    "notes": blocks(&r.notes, NOTE_BLOCKS_MAX),
                })
            })
            .collect();
        let mut page = self.entry_json(&d.entry);
        page["publisher"] = json!(d.entry.publisher.as_deref().map(|p| tidy(p, 100)));
        page["version"] = json!(tidy(&d.entry.version, 60));
        page["updated_unix"] = json!(d.entry.updated_unix);
        page["license"] = json!(d.license.as_deref().map(|l| tidy(l, 200)));
        page["description"] = json!(blocks(&d.description, BLOCKS_MAX));
        page["releases"] = json!(releases);
        page["picture_count"] = json!(count);
        page["category"] = json!(main_category(&d.entry.categories));
        Ok(page)
    }

    /// A few popular apps of the kinds already installed; none is no error.
    pub(crate) async fn picked(&self) -> Result<Value, String> {
        let out = self.helper.run(&["picked"], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        Ok(json!({ "apps": self.entries(&v, MAX_CARDS) }))
    }

    /// `rated` is null when no ratings could be had.
    pub(crate) async fn charts(&self, kind: &str) -> Result<Value, String> {
        if !["games", "apps"].contains(&kind) {
            return Err(NO_CATEGORY.into());
        }
        let out = self.helper.run(&["charts", kind], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        let rows = |list: &Value, add: &dyn Fn(&Value, &mut Value) -> Option<()>| {
            let list = list.as_array().into_iter().flatten();
            list.filter_map(|r| {
                let mut row = self.entry_json(&entry(&r["entry"])?);
                add(r, &mut row)?;
                Some(row)
            })
            .take(MAX_CHART)
            .collect::<Vec<_>>()
        };
        let installed = rows(&v["installed"], &|r, row| {
            row["installs"] = json!(r["installs"].as_u64()?);
            Some(())
        });
        let rated = v["rated"].is_array().then(|| {
            rows(&v["rated"], &|r, row| {
                row["rating"] = stars(&r["rating"])?;
                Some(())
            })
        });
        Ok(json!({
            "old_line": (v["old"] == true).then_some(OLD_LINE),
            "installed": installed,
            "rated": rated,
        }))
    }

    pub(crate) async fn rating(&self, app: &AppRef) -> Result<Value, String> {
        let args = ["rating", source_word(app.source), &app.id];
        let out = self.helper.run(&args, SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        Ok(json!({ "rating": stars(&v) }))
    }

    pub(crate) async fn updates(&self) -> Result<Value, String> {
        let out = self.helper.run(&["updates"], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_UPDATES)?;
        let list = v.as_array().into_iter().flatten().filter_map(|u| {
            let app: AppRef = serde_json::from_value(u["app"].clone()).ok()?;
            AppRef::parse(app.source, &app.id).ok()?;
            let notes: Vec<Block> = serde_json::from_value(u["notes"].clone()).unwrap_or_default();
            let mut row = self.row(&app, u);
            row["version"] = json!(u["version"].as_str().map(|v| tidy(v, 60)));
            row["notes"] = json!(blocks(&notes, NOTE_BLOCKS_MAX));
            Some(row)
        });
        // One source that can't be asked is said, so "up to date" is never
        // claimed for apps nobody could check.
        Ok(json!({
            "apps": list.take(MAX_UPDATES).collect::<Vec<_>>(),
            "unsure": !out.source_errors.is_empty(),
        }))
    }

    pub(crate) async fn pictures(&self, app: &AppRef) -> Result<Value, String> {
        let out = self
            .helper
            .run(
                &["pictures", source_word(app.source), &app.id],
                SHELF_TIMEOUT,
            )
            .await?;
        let v = answer(&out, NO_DETAILS)?;
        let list = v.as_array().into_iter().flatten();
        let pictures: Vec<Value> = list
            .filter_map(|p| self.picture(p))
            .take(PICTURES_MAX)
            .collect();
        Ok(json!({ "pictures": pictures }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorePaths;
    use crate::helper::Helper;
    use pikko_appsrc::Source;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::Arc;

    /// A folder with a "helper" that prints `<command>.json` and notes its
    /// arguments.
    struct Rig {
        dir: PathBuf,
        store: Arc<StoreModule>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Rig {
        fn new() -> Rig {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let dir = std::env::temp_dir().join(format!("store-shelf-{id}"));
            std::fs::create_dir_all(&dir).unwrap();
            let program = dir.join("helper.sh");
            let d = dir.display();
            let script = format!("#!/bin/sh\necho \"$*\" >> {d}/asked\ncat \"{d}/$1.json\"\n");
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let (tx, _) = tokio::sync::mpsc::unbounded_channel();
            let paths = StorePaths {
                launchers: dir.join("launchers"),
                made: pikko_genapp::Store::new(dir.join("made")),
                browser: None,
                apps: crate::open::AppDirs {
                    launchers: vec![dir.join("launchers")],
                    packages: dir.join("packages"),
                },
                saved: dir.join("data/store-saved.json"),
            };
            let store = StoreModule::new(Helper::with_program(program), paths, tx);
            Rig { dir, store }
        }

        fn answers(&self, command: &str, lines: &[Value]) {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(self.dir.join(format!("{command}.json")), text).unwrap();
        }

        fn asked(&self) -> String {
            std::fs::read_to_string(self.dir.join("asked")).unwrap_or_default()
        }

        fn png(&self, name: &str, side: u32) -> PathBuf {
            let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            v.extend(13u32.to_be_bytes());
            v.extend(b"IHDR");
            v.extend(side.to_be_bytes());
            v.extend(side.to_be_bytes());
            v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            v.extend(b"IDAT");
            let file = self.dir.join(name);
            std::fs::write(&file, v).unwrap();
            file
        }
    }

    fn wait<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    fn app(id: &str) -> Value {
        json!({
            "app": {"source": "flatpak", "id": id}, "name": "Paint box", "summary": "<b>Paint</b>",
            "icon": null, "categories": [], "download_size": 0, "installed_size": 0,
            "version": "2.1", "updated_unix": 1_766_016_000, "publisher": "Example makers",
            "verified": true, "appstream_id": null,
        })
    }

    #[test]
    fn today_gives_cards_with_pictures_from_the_cache() {
        let r = Rig::new();
        let good = r.png("good", 800);
        let huge = r.png("huge", 40_000);
        let pic = |f: &PathBuf| json!({"file": f, "caption": "Main", "width": 800, "height": 800});
        r.answers(
            "today",
            &[
                json!({"source_error": {"source": "snap", "kind": "unavailable"}}),
                json!({"ok": {
                    "day": "2026-12-25", "old": true,
                    "app_of_the_day": {"entry": app("org.example.Day"), "picture": pic(&good)},
                    "picks": [
                        {"entry": app("org.example.One"), "picture": pic(&huge)},
                        {"entry": app("../../etc"), "picture": null},
                    ],
                    "featured": [],
                }}),
            ],
        );
        let v = wait(r.store.today()).unwrap();
        assert_eq!(v["snap_down"], true);
        assert_eq!(v["old_line"], OLD_LINE);
        let src = v["app_of_the_day"]["picture"]["src"].as_str().unwrap();
        let key = src.strip_prefix("pikko://app/").unwrap();
        assert!(key.starts_with("store/picture/"));
        assert_eq!(r.store.content(key).unwrap().1, "image/png");
        // Too big to unpack: the card stays, without a picture.
        let picks = v["picks"].as_array().unwrap();
        assert_eq!(picks.len(), 1);
        assert_eq!(picks[0]["picture"], Value::Null);
        // No path of this computer reaches the page.
        assert!(!v.to_string().contains(r.dir.to_str().unwrap()));
        assert!(r.store.content("store/picture/../../etc/passwd").is_none());
    }

    #[test]
    fn a_failed_front_page_says_why() {
        let r = Rig::new();
        r.answers(
            "today",
            &[json!({"error": {"kind": "offline", "message": "You're offline."}})],
        );
        assert_eq!(wait(r.store.today()).unwrap_err(), "You're offline.");
        r.answers("today", &[]);
        assert_eq!(wait(r.store.today()).unwrap_err(), NO_LIST);
    }

    #[test]
    fn a_list_opens_with_at_most_three_cards_and_only_with_pictures() {
        let r = Rig::new();
        let good = r.png("good", 800);
        let huge = r.png("huge", 40_000);
        let card = |id: &str, f: &PathBuf| {
            json!({
                "entry": app(id),
                "picture": {"file": f, "caption": "", "width": 800, "height": 800},
            })
        };
        let bad = [
            card("org.example.Huge", &huge),
            card("../../etc", &good),
            json!({"entry": app("org.example.None"), "picture": null}),
        ];
        let four =
            ["One", "Two", "Three", "Four"].map(|n| card(&format!("org.example.{n}"), &good));
        let cards: Vec<Value> = bad.into_iter().chain(four).collect();
        r.answers(
            "category",
            &[json!({"ok": {"old": false, "cards": cards, "apps": [app("org.example.One")]}})],
        );
        let v = wait(r.store.category("game")).unwrap();
        let cards = v["cards"].as_array().unwrap();
        let ids: Vec<&str> = cards.iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            ["org.example.One", "org.example.Two", "org.example.Three"]
        );
        let src = cards[0]["picture"]["src"].as_str().unwrap();
        assert!(src.starts_with("pikko://app/store/picture/"));
        assert!(!v.to_string().contains(r.dir.to_str().unwrap()));
    }

    #[test]
    fn charts_and_stars_are_numbers_that_can_be_true() {
        let r = Rig::new();
        let installed = |id: &str, n: Value| json!({"entry": app(id), "installs": n});
        let rated = |id: &str, a: Value, n: Value| json!({"entry": app(id), "rating": {"average": a, "count": n}});
        r.answers(
            "charts",
            &[json!({"ok": {
                "old": true,
                "installed": [
                    installed("org.example.One", json!(950)),
                    installed("org.example.Two", json!(-1)),
                    installed("../../etc", json!(9)),
                ],
                "rated": [
                    rated("org.example.One", json!(4.5), json!(61)),
                    rated("org.example.Two", json!(5.1), json!(61)),
                    rated("org.example.Three", json!(4.5), json!(0)),
                ],
            }})],
        );
        let v = wait(r.store.charts("games")).unwrap();
        assert_eq!(v["old_line"], OLD_LINE);
        assert_eq!(v["installed"].as_array().unwrap().len(), 1);
        assert_eq!(v["installed"][0]["installs"], 950);
        assert_eq!(v["rated"].as_array().unwrap().len(), 1);
        assert_eq!(
            v["rated"][0]["rating"],
            json!({"average": 4.5, "count": 61})
        );
        assert_eq!(wait(r.store.charts("--x")).unwrap_err(), NO_CATEGORY);
        r.answers(
            "charts",
            &[json!({"ok": {"old": false, "installed": [], "rated": null}})],
        );
        let v = wait(r.store.charts("apps")).unwrap();
        assert_eq!(v["rated"], Value::Null, "not had is not none");
        assert_eq!(r.asked(), "charts games\ncharts apps\n");

        let one = AppRef::parse(pikko_appsrc::Source::Flatpak, "org.example.One").unwrap();
        for (said, shown) in [
            (
                json!({"average": 4.5, "count": 61}),
                json!({"average": 4.5, "count": 61}),
            ),
            (Value::Null, Value::Null),
            (json!({"average": "5", "count": 61}), Value::Null),
        ] {
            r.answers("rating", &[json!({ "ok": said })]);
            assert_eq!(wait(r.store.rating(&one)).unwrap()["rating"], shown);
        }
    }

    #[test]
    fn events_are_plain_text_and_whole() {
        let r = Rig::new();
        let good = r.png("good", 800);
        let long = vec![json!({"kind": "item", "text": "x".repeat(5000)}); 50];
        let event = |id: &str| {
            json!({
                "entry": app(id), "version": "2.1", "date_unix": 1_766_016_000, "week": true,
                "line": "<b>Faster</b>\u{202E} now", "notes": long,
                "picture": {"file": good, "caption": "", "width": 800, "height": 800},
            })
        };
        let without = |key: &str| {
            let mut e = event("org.example.Bad");
            e[key] = Value::Null;
            e
        };
        let events = [
            event("org.example.One"),
            event("../../etc"),
            without("date_unix"),
            without("line"),
            without("notes"),
            without("picture"),
        ];
        let ours = json!([
            {"title": "Quiet games", "line": "", "apps": [app("org.example.One")]},
            {"title": "Nothing in it", "line": "", "apps": []},
        ]);
        r.answers(
            "events",
            &[json!({"ok": {"old": true, "events": events, "collections": ours}})],
        );
        let v = wait(r.store.events()).unwrap();
        assert_eq!(v["old_line"], OLD_LINE);
        let shown = v["events"].as_array().unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0]["line"], "<b>Faster</b> now");
        let notes = shown[0]["notes"].as_array().unwrap();
        assert_eq!(notes.len(), NOTE_BLOCKS_MAX);
        assert!(notes[0]["text"].as_str().unwrap().chars().count() <= 1000);
        let src = shown[0]["picture"]["src"].as_str().unwrap();
        assert!(src.starts_with("pikko://app/store/picture/"));
        assert_eq!(shown[1]["picture"], Value::Null, "still an event");
        assert_eq!(v["collections"].as_array().unwrap().len(), 1);
        assert!(!v.to_string().contains(r.dir.to_str().unwrap()));
        assert_eq!(r.asked(), "events\n", "nothing about what is installed");
        r.answers(
            "events",
            &[json!({"error": {"kind": "offline", "message": "You're offline."}})],
        );
        assert_eq!(wait(r.store.events()).unwrap_err(), "You're offline.");
    }

    #[test]
    fn a_category_must_be_a_known_word() {
        let r = Rig::new();
        r.answers(
            "category",
            &[json!({"ok": {"old": false, "apps": [app("org.example.One")]}})],
        );
        let v = wait(r.store.category("game")).unwrap();
        assert_eq!(v["apps"][0]["id"], "org.example.One");
        assert_eq!(v["cards"], json!([]));
        assert_eq!(v["old_line"], Value::Null);
        assert_eq!(wait(r.store.category("--limit")).unwrap_err(), NO_CATEGORY);
        assert_eq!(r.asked(), "category game\n", "asked only for the good one");
    }

    #[test]
    fn a_page_is_plain_text_about_the_app_asked_for() {
        let r = Rig::new();
        let ok = json!({"ok": {
            "entry": app("org.example.One"),
            "description": [{"kind": "text", "text": "One\u{202E} <i>two</i>"}],
            "releases": [{"version": "2.1", "date_unix": 1_766_016_000,
                          "notes": [{"kind": "item", "text": "Faster"}]}],
            "license": "MIT", "pictures": 3,
        }});
        r.answers("details", &[ok]);
        let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
        let v = wait(r.store.page(&one)).unwrap();
        assert_eq!(v["description"][0]["text"], "One <i>two</i>");
        assert_eq!(v["releases"][0]["notes"][0]["kind"], "item");
        assert_eq!(v["publisher"], "Example makers");
        assert_eq!(v["picture_count"], 3);
        // An answer about another app is not shown as this one's.
        let two = AppRef::parse(Source::Flatpak, "org.example.Two").unwrap();
        assert_eq!(wait(r.store.page(&two)).unwrap_err(), NO_DETAILS);
    }

    #[test]
    fn updates_say_what_is_new_and_when_a_source_could_not_be_asked() {
        let r = Rig::new();
        let ok = json!({"ok": [
            {"app": {"source": "flatpak", "id": "org.example.One"}, "name": "Paint box",
             "icon": null, "version": "2.2", "notes": [{"kind": "text", "text": "Faster"}]},
            {"app": {"source": "flatpak", "id": "org.example.Two"}, "name": "Two",
             "icon": null, "version": null, "notes": null},
            {"app": {"source": "flatpak", "id": "--user"}, "name": "Bad"},
        ]});
        r.answers("updates", std::slice::from_ref(&ok));
        let v = wait(r.store.updates()).unwrap();
        let apps = v["apps"].as_array().unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0]["version"], "2.2");
        assert_eq!(apps[0]["notes"][0]["text"], "Faster");
        assert_eq!(apps[1]["version"], Value::Null);
        assert_eq!(apps[1]["notes"], json!([]));
        assert_eq!(v["unsure"], false);
        let down = json!({"source_error": {"source": "flatpak", "kind": "offline"}});
        r.answers("updates", &[down, json!({"ok": []})]);
        assert_eq!(wait(r.store.updates()).unwrap()["unsure"], true);
        r.answers("updates", &[]);
        assert_eq!(wait(r.store.updates()).unwrap_err(), NO_UPDATES);
    }

    #[test]
    fn save_keeps_the_words_the_store_showed() {
        let r = Rig::new();
        r.answers("picked", &[json!({"ok": [app("org.example.One")]})]);
        let v = wait(r.store.picked()).unwrap();
        assert_eq!(v["apps"][0]["name"], "Paint box");
        let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
        let v = wait(r.store.save(one.clone(), true)).unwrap();
        assert_eq!(v["saved"][0]["name"], "Paint box");
        assert_eq!(r.asked(), "picked\n", "nothing more was asked");
        // An app it hasn't shown is looked up first; one that isn't there isn't kept.
        let two = AppRef::parse(Source::Flatpak, "org.example.Two").unwrap();
        r.answers(
            "details",
            &[json!({"ok": {"entry": app("org.example.Two"),
            "description": [], "releases": [], "license": null, "pictures": 0}})],
        );
        let v = wait(r.store.save(two, true)).unwrap();
        assert_eq!(v["saved"].as_array().unwrap().len(), 2);
        let gone = AppRef::parse(Source::Flatpak, "org.example.Gone").unwrap();
        assert!(wait(r.store.save(gone, true)).is_err());
        let v = wait(r.store.save(one, false)).unwrap();
        assert_eq!(v["saved"][0]["id"], "org.example.Two");
        // The installed list has them too, and says what can be opened.
        r.answers("installed", &[json!({"ok": [
            {"app": {"source": "flatpak", "id": "org.example.One"}, "name": "Paint box", "icon": null},
        ]})]);
        let v = wait(r.store.installed());
        assert_eq!(v["saved"][0]["id"], "org.example.Two");
        assert_eq!(v["apps"][0]["can_open"], false);
    }

    #[test]
    fn an_app_without_a_launcher_is_not_opened() {
        let r = Rig::new();
        let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
        let e = wait(r.store.open(&one)).unwrap_err();
        assert_eq!(e, "That app has nothing to open.");
    }

    #[test]
    fn pictures_that_cannot_be_shown_are_left_out() {
        let r = Rig::new();
        let good = r.png("good", 700);
        let missing = r.dir.join("missing");
        let pic = |f: &PathBuf| json!({"file": f, "caption": "", "width": 700, "height": 700});
        r.answers("pictures", &[json!({"ok": [pic(&missing), pic(&good)]})]);
        let one = AppRef::parse(Source::Flatpak, "org.example.One").unwrap();
        let v = wait(r.store.pictures(&one)).unwrap();
        assert_eq!(v["pictures"].as_array().unwrap().len(), 1);
    }
}
