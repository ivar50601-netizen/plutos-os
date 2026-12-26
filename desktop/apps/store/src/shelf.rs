//! The front page, a category and an app's own page: the helper's answers as
//! the page gets them. Everything is read into the shared types and cleaned
//! again here, and a picture is only ever a file the helper kept, by token.

use std::path::Path;

use pikko_appsrc::details::{
    BLOCKS_MAX, CATEGORIES, NOTE_BLOCKS_MAX, PICTURES_MAX, RELEASES_MAX, tidy,
};
use pikko_appsrc::{AppEntry, AppRef, Block, Details};
use serde_json::{Value, json};

use crate::helper::{Output, SHELF_TIMEOUT};
use crate::{StoreModule, reach, source_word};

const MAX_CARDS: usize = 12;
const MAX_LISTED: usize = 60;

pub const OLD_LINE: &str = "The store can't be reached right now. Showing the last list.";
const NO_LIST: &str = "I couldn't get that list right now. Please try again.";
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
        reply["featured"] = json!(self.entries(&v["featured"], MAX_CARDS));
        Ok(reply)
    }

    pub(crate) async fn category(&self, word: &str) -> Result<Value, String> {
        if !CATEGORIES.contains(&word) {
            return Err(NO_CATEGORY.into());
        }
        let out = self.helper.run(&["category", word], SHELF_TIMEOUT).await?;
        let v = answer(&out, NO_LIST)?;
        let old = v["old"] == true;
        Ok(json!({
            "category": word,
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
        Ok(page)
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
    fn a_category_must_be_a_known_word() {
        let r = Rig::new();
        r.answers(
            "category",
            &[json!({"ok": {"old": false, "apps": [app("org.example.One")]}})],
        );
        let v = wait(r.store.category("game")).unwrap();
        assert_eq!(v["apps"][0]["id"], "org.example.One");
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
