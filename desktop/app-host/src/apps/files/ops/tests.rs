//! Copy and paste in Files, and taking them back, without a window.

use std::fs;

use pikko_app_bridge::AppCall;

use super::*;
use crate::apps::files::zip::tests::Desk;

/// Copies `name` from home into the folder `Post` in it, as a paste does.
fn paste_copy(desk: &mut Desk, name: &str) -> FilesDone {
    let from = desk.home.join(name);
    *desk.ctx.shared.clipboard.borrow_mut() = Some(ClipEntry {
        targets: vec![TokenTarget::Path(from)],
        mode: PasteMode::Copy,
    });
    let dest = desk.token(&desk.home.join("Post"));
    desk.call(AppCall::FilesPaste { dest }).unwrap()
}

#[test]
fn undo_of_a_paste_bins_the_copy() {
    let mut desk = Desk::new();
    fs::create_dir(desk.home.join("Post")).unwrap();
    fs::write(desk.home.join("menu.txt"), "Soup").unwrap();
    assert_eq!(paste_copy(&mut desk, "menu.txt").count, 1);
    assert_eq!(desk.undo(AppCall::FilesUndo), ("Undone.".into(), 1));
    assert_eq!(desk.tree("home"), ["Post", "menu.txt"]);
    assert_eq!(desk.tree("bin"), ["menu.txt"]);
}

/// The copy is gone, and something else has its name by now: Ctrl+Z leaves
/// that one where it is.
#[test]
fn undo_of_a_paste_leaves_what_has_the_copys_name_now() {
    let mut desk = Desk::new();
    fs::create_dir(desk.home.join("Post")).unwrap();
    fs::write(desk.home.join("menu.txt"), "Soup").unwrap();
    assert_eq!(paste_copy(&mut desk, "menu.txt").count, 1);
    let copy = desk.home.join("Post/menu.txt");
    fs::rename(&copy, desk.home.join("old menu.txt")).unwrap();
    fs::write(&copy, "Another menu").unwrap();
    let left = "menu.txt isn't the copy that was made, so it was left as it is.";
    assert_eq!(desk.undo(AppCall::FilesUndo), (left.into(), 0));
    assert_eq!(fs::read_to_string(&copy).unwrap(), "Another menu");
    assert_eq!(desk.tree("bin"), [""; 0]);
}

/// A tree to copy: `Goa/day 1/beach.txt`, `Goa/day 2/boat.txt` and
/// `Goa/notes.txt`, in a folder of the test's own, which has no link on its way.
fn goa(dir: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let root = fs::canonicalize(dir.path()).unwrap();
    let goa = root.join("Goa");
    for day in ["day 1", "day 2"] {
        fs::create_dir_all(goa.join(day)).unwrap();
    }
    fs::write(goa.join("day 1/beach.txt"), "Sand").unwrap();
    fs::write(goa.join("day 2/boat.txt"), "Waves").unwrap();
    fs::write(goa.join("notes.txt"), "Towel").unwrap();
    (root, goa)
}

#[test]
fn a_folder_is_copied_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (root, goa) = goa(&dir);
    let part = root.join("Goa.pikko-part");
    copy_folder(&goa, &part, &mut |_| {}).unwrap();
    for (at, text) in [
        ("day 1/beach.txt", "Sand"),
        ("day 2/boat.txt", "Waves"),
        ("notes.txt", "Towel"),
    ] {
        assert_eq!(fs::read_to_string(part.join(at)).unwrap(), text, "{at}");
    }
}

/// Another program puts a link in the place of a folder the copy just made:
/// nothing is written where the link leads.
#[test]
fn a_link_in_a_new_folders_place_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let (root, goa) = goa(&dir);
    let mail = root.join("mail");
    fs::create_dir(&mail).unwrap();
    let part = root.join("Goa.pikko-part");
    let copied = copy_folder(&goa, &part, &mut |made| {
        let aside = made.with_file_name("aside");
        if !aside.exists() {
            fs::rename(made, &aside).unwrap();
            symlink(&mail, made).unwrap();
        }
    });
    assert!(copied.is_err(), "{copied:?}");
    assert_eq!(fs::read_dir(&mail).unwrap().count(), 0);
}
