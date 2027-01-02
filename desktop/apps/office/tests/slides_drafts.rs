//! Slides keeps an unsaved deck the way Docs and Sheets keep theirs: a draft
//! in the state folder, offered again after a crash, gone once the deck is
//! saved or the person says to drop it.
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use pikko_app_bridge::roots::Roots;
use pikko_apps_core::drafts::{DraftStore, current_pid_start};
use pikko_office::slides::PresentingHold;
use pikko_office::{DocsModule, SlidesModule};
use serde_json::{Value, json};

struct NoHold;
impl PresentingHold for NoHold {
    fn set_presenting(
        &self,
        _on: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
}

struct Home {
    roots: Roots,
    drafts: PathBuf,
}

impl Home {
    fn new(dir: &Path) -> Home {
        let home = std::fs::canonicalize(dir).unwrap();
        Home {
            drafts: home.join("state/drafts"),
            roots: Roots {
                home,
                drives: vec![],
            },
        }
    }

    /// A Slides module of this process, which a later one sees as running.
    fn slides(&self) -> Arc<SlidesModule> {
        let maker = DocsModule::new_with_agent_mode(
            self.drafts.clone(),
            std::process::id(),
            current_pid_start(),
            PathBuf::from("/nonexistent"),
            false,
        );
        SlidesModule::new(maker, PathBuf::from("/nonexistent"), Arc::new(NoHold))
    }

    /// What window `win` of this process has kept, if anything.
    fn kept(&self, win: u32) -> Option<String> {
        let pid = std::process::id();
        DraftStore::new(&self.drafts, "slides", pid, current_pid_start())
            .read(&format!("w{pid}-{win}"))
            .map(|d| d.text)
    }

    /// What was set aside for window `win` of this process, if anything.
    fn aside(&self, win: u32) -> Option<String> {
        let pid = std::process::id();
        DraftStore::new(&self.drafts, "slides", pid, current_pid_start())
            .read(&format!("w{pid}-{win}-unread"))
            .map(|d| d.text)
    }

    /// The draft of window `win` as a run that is gone left it.
    fn orphaned(&self, win: u32) {
        let text = self.kept(win).expect("something was kept");
        DraftStore::new(&self.drafts, "slides", u32::MAX - 1, 1)
            .write("w0-1", &text, 1)
            .unwrap();
        let pid = std::process::id();
        DraftStore::new(&self.drafts, "slides", pid, current_pid_start())
            .clear(&format!("w{pid}-{win}"))
            .unwrap();
    }
}

/// A real, 1 by 1 picture: Slides checks a picture's header.
const ONE_PIXEL_PNG: [u8; 69] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

fn num(r: &Value, key: &str) -> u32 {
    r[key].as_u64().unwrap_or_else(|| panic!("{key} in {r}")) as u32
}

fn deck_text(title: &str) -> String {
    let mut d = pikko_office::slides::blank();
    d.title = title.to_owned();
    serde_json::to_string(&d).unwrap()
}

/// Sends `text` up as an upload for deck `doc` of window `win` and ends it with `end`.
fn upload(
    m: &SlidesModule,
    win: u32,
    doc: u32,
    text: &str,
    end: impl FnOnce(u32) -> Result<Value, String>,
) -> Result<Value, String> {
    let begun = m.save_begin(win, doc, text.len() as u32)?;
    let up = num(&begun, "upload");
    m.save_chunk(win, doc, up, 0, text)?;
    end(up)
}

fn page_script(m: &SlidesModule, reply: &Value) -> String {
    let key = reply["body_url"]
        .as_str()
        .unwrap()
        .strip_prefix("pikko://app/")
        .unwrap();
    String::from_utf8(m.content(key).unwrap().0).unwrap()
}

#[test]
fn an_unsaved_deck_kept_by_an_earlier_run_can_be_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    assert_eq!(m.recover_find(1), json!({ "found": false }));
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("Quarterly plan"), |u| {
        m.draft_end(1, doc, u)
    })
    .unwrap();
    h.orphaned(1);

    let after_crash = h.slides();
    let found = after_crash.recover_find(1);
    assert_eq!(found["found"], true);
    assert_eq!(found["message"], "I kept your unsaved deck.");
    let reply = after_crash.recover_take(1).unwrap();
    assert_eq!(reply["name"], "Recovered deck");
    assert_eq!(reply["saved"], false);
    assert_eq!(reply["pictures_lost"], 0);
    assert!(page_script(&after_crash, &reply).contains("Quarterly plan"));
    // Opened: nothing is left to offer.
    assert_eq!(after_crash.recover_find(1), json!({ "found": false }));
}

#[test]
fn a_saved_deck_leaves_no_draft_behind() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("v1"), |u| m.draft_end(1, doc, u)).unwrap();
    assert!(h.kept(1).is_some());
    m.choose_target(1, doc, h.roots.home.join("a.pikkoslides"))
        .unwrap();
    upload(&m, 1, doc, &deck_text("v1"), |u| {
        m.save_end(1, doc, u, &h.roots)
    })
    .unwrap();
    assert_eq!(h.kept(1), None);
}

#[test]
fn a_draft_is_not_carried_over_to_the_next_deck() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("first"), |u| m.draft_end(1, doc, u)).unwrap();
    m.new_deck(1).unwrap();
    assert_eq!(h.kept(1), None);
    // The deck that went is refused, not kept over the new one's slot.
    let refused = upload(&m, 1, doc, &deck_text("late"), |u| m.draft_end(1, doc, u));
    assert_eq!(
        refused.unwrap_err(),
        "Another deck is open here now, so nothing was saved."
    );
    assert_eq!(h.kept(1), None);
}

#[test]
fn closing_a_tab_without_saving_drops_its_draft_but_a_closing_window_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    for win in [1, 2] {
        let doc = num(&m.new_deck(win).unwrap(), "doc");
        upload(&m, win, doc, &deck_text("unsaved"), |u| {
            m.draft_end(win, doc, u)
        })
        .unwrap();
    }
    m.forget(1, false);
    m.forget(2, true);
    assert_eq!(h.kept(1), None, "the person said not to save it");
    assert!(h.kept(2).is_some(), "nobody was asked about it");
}

#[test]
fn a_deck_too_big_for_the_draft_journal_is_not_cut_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    let big = deck_text(&"x".repeat(1_100_000));
    let begun = num(&m.save_begin(1, doc, big.len() as u32).unwrap(), "upload");
    for (seq, piece) in big.as_bytes().chunks(40_000).enumerate() {
        m.save_chunk(
            1,
            doc,
            begun,
            seq as u32,
            std::str::from_utf8(piece).unwrap(),
        )
        .unwrap();
    }
    assert_eq!(
        m.draft_end(1, doc, begun).unwrap_err(),
        "Autosave is off for this large deck."
    );
    assert_eq!(h.kept(1), None);
}

#[test]
fn a_picture_that_was_never_in_the_draft_is_left_out_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    let mut deck: Value = serde_json::from_str(&deck_text("With a picture")).unwrap();
    deck["slides"][0]["layout"] = json!("Picture");
    deck["slides"][0]["image"] = json!("a".repeat(64));
    upload(&m, 1, doc, &deck.to_string(), |u| m.draft_end(1, doc, u)).unwrap();
    h.orphaned(1);

    let after_crash = h.slides();
    let reply = after_crash.recover_take(1).unwrap();
    assert_eq!(reply["pictures_lost"], 1);
    assert!(page_script(&after_crash, &reply).contains("With a picture"));
}

#[test]
fn kept_decks_can_be_thrown_away_and_a_missing_one_is_said_plainly() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("gone soon"), |u| {
        m.draft_end(1, doc, u)
    })
    .unwrap();
    h.orphaned(1);
    let after_crash = h.slides();
    assert_eq!(after_crash.recover_find(1)["found"], true);
    after_crash.recover_drop(1);
    assert_eq!(after_crash.recover_find(1), json!({ "found": false }));
    assert_eq!(
        after_crash.recover_take(1).unwrap_err(),
        "There's no kept deck to open."
    );
}

#[test]
fn text_that_is_not_a_deck_is_left_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    DraftStore::new(&h.drafts, "slides", u32::MAX - 1, 1)
        .write("w0-1", "{ not a deck", 1)
        .unwrap();
    let m = h.slides();
    assert_eq!(
        m.recover_take(1).unwrap_err(),
        "The kept deck couldn't be read, so I left it where it is."
    );
    assert_eq!(m.recover_find(1)["found"], true);
}

/// The page was restarted (its web process died, or the app was hidden) while the
/// program went on: the window's own unsaved deck is still its own, not an orphan's.
#[test]
fn a_restarted_page_gets_its_own_unsaved_deck_back() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    assert_eq!(m.recover_find(1), json!({ "found": false }));
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("Unsaved plan"), |u| {
        m.draft_end(1, doc, u)
    })
    .unwrap();
    assert_eq!(m.recover_find(1), json!({ "found": false, "own": true }));
    let reply = m.recover_take(1).unwrap();
    assert_eq!(reply["resumed"], true);
    assert_eq!(num(&reply, "doc"), doc, "the same deck, still the window's");
    assert_eq!(reply["name"], "Untitled");
    assert_eq!(reply["saved"], false);
    assert!(page_script(&m, &reply).contains("Unsaved plan"));
    // Kept until a save clears it.
    assert!(h.kept(1).is_some());
    // And it can be saved by the window as before.
    m.choose_target(1, doc, h.roots.home.join("plan.pikkoslides"))
        .unwrap();
    upload(&m, 1, doc, &deck_text("Unsaved plan"), |u| {
        m.save_end(1, doc, u, &h.roots)
    })
    .unwrap();
    assert_eq!(h.kept(1), None);
}

#[test]
fn a_restarted_page_keeps_the_file_its_deck_was_saved_in() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    m.choose_target(1, doc, h.roots.home.join("talk.pikkoslides"))
        .unwrap();
    upload(&m, 1, doc, &deck_text("v1"), |u| {
        m.save_end(1, doc, u, &h.roots)
    })
    .unwrap();
    upload(&m, 1, doc, &deck_text("v2, edited"), |u| {
        m.draft_end(1, doc, u)
    })
    .unwrap();
    let reply = m.recover_take(1).unwrap();
    assert_eq!(reply["name"], "talk");
    assert_eq!(reply["saved"], true);
    assert!(page_script(&m, &reply).contains("v2, edited"));
}

/// Text that was handed back and never kept again is not thrown away by the next deck.
#[test]
fn a_deck_handed_back_is_set_aside_not_lost_when_another_takes_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("Unsaved plan"), |u| {
        m.draft_end(1, doc, u)
    })
    .unwrap();
    m.recover_take(1).unwrap();
    m.new_deck(1).unwrap();
    assert_eq!(h.kept(1), None);
    assert!(h.aside(1).unwrap().contains("Unsaved plan"));
}

/// ... but text the page has kept again since is its own to replace.
#[test]
fn a_draft_the_page_made_itself_goes_with_the_deck_it_belonged_to() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    upload(&m, 1, doc, &deck_text("one"), |u| m.draft_end(1, doc, u)).unwrap();
    m.recover_take(1).unwrap();
    upload(&m, 1, doc, &deck_text("two"), |u| m.draft_end(1, doc, u)).unwrap();
    m.new_deck(1).unwrap();
    assert_eq!(h.kept(1), None);
    assert_eq!(h.aside(1), None);
}

#[test]
fn an_own_deck_that_cannot_be_read_is_set_aside_and_said() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    m.new_deck(1).unwrap();
    let pid = std::process::id();
    DraftStore::new(&h.drafts, "slides", pid, current_pid_start())
        .write(&format!("w{pid}-1"), "{ not a deck", 1)
        .unwrap();
    assert_eq!(
        m.recover_take(1).unwrap_err(),
        "Your unsaved deck couldn't be read, so I left it where it is."
    );
    assert_eq!(h.kept(1), None);
    assert_eq!(h.aside(1).as_deref(), Some("{ not a deck"));
}

/// A picture the window still holds is kept; one it doesn't is left out and counted.
#[test]
fn pictures_the_window_still_holds_come_back_with_its_own_deck() {
    let dir = tempfile::tempdir().unwrap();
    let h = Home::new(dir.path());
    let m = h.slides();
    let doc = num(&m.new_deck(1).unwrap(), "doc");
    let png = h.roots.home.join("p.png");
    std::fs::write(&png, ONE_PIXEL_PNG).unwrap();
    let added = m.add_image(1, doc, &png, &h.roots).unwrap();
    let asset = added["asset"].as_str().unwrap().to_owned();
    let mut deck: Value = serde_json::from_str(&deck_text("Pictures")).unwrap();
    let mut second = deck["slides"][0].clone();
    for (slide, id) in [
        (&mut deck["slides"][0], asset.clone()),
        (&mut second, "b".repeat(64)),
    ] {
        slide["layout"] = json!("Picture");
        slide["image"] = json!(id);
    }
    deck["slides"].as_array_mut().unwrap().push(second);
    upload(&m, 1, doc, &deck.to_string(), |u| m.draft_end(1, doc, u)).unwrap();
    let reply = m.recover_take(1).unwrap();
    assert_eq!(reply["pictures_lost"], 1);
    assert!(page_script(&m, &reply).contains(&asset));
}
