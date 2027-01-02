//! Copy and paste in Files, and taking them back, without a window.

use std::fs;

use pikko_app_bridge::{AppCall, TrashDone};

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

/// A stick that has no Bin, with `a.txt`, `b.txt` and `stay.txt` on it, and
/// `keep.txt` in home.
fn stick_without_a_bin(desk: &mut Desk) -> PathBuf {
    let stick = desk.root.join("media/STICK");
    fs::create_dir_all(&stick).unwrap();
    for name in ["a.txt", "b.txt", "stay.txt"] {
        fs::write(stick.join(name), name).unwrap();
    }
    fs::write(desk.home.join("keep.txt"), "Soup").unwrap();
    desk.stick(Some(&stick));
    desk.no_bin(&stick);
    stick
}

/// Delete on a drive with no Bin (#478): the reply names what couldn't go,
/// and nothing is deleted until the person says so.
#[test]
fn trash_on_a_drive_without_a_bin_names_what_stays() {
    let mut desk = Desk::new();
    let stick = stick_without_a_bin(&mut desk);
    let keep = desk.token(&desk.home.join("keep.txt"));
    let a = desk.token(&stick.join("a.txt"));
    let b = desk.token(&stick.join("b.txt"));
    let tokens = vec![keep, a.clone(), b.clone()];
    let done: TrashDone = desk.call(AppCall::FilesTrash { tokens }).unwrap();
    assert_eq!(done.no_bin, [a, b]);
    assert_eq!((done.count, done.failed), (1, 2));
    // The page asks about those in its own words.
    assert_eq!(done.message, "Moved 1 item to the Bin.");
    assert_eq!(done.no_bin_drives, 1);
    assert_eq!(desk.tree("bin"), ["keep.txt"]);
    let mut left = desk.tree("media");
    left.sort();
    assert_eq!(
        left,
        ["STICK", "STICK/a.txt", "STICK/b.txt", "STICK/stay.txt"]
    );
}

/// The yes: exactly what the reply named is deleted, and what went to the
/// Bin stays there.
#[test]
fn delete_forever_takes_only_what_had_no_bin() {
    let mut desk = Desk::new();
    let stick = stick_without_a_bin(&mut desk);
    let keep = desk.token(&desk.home.join("keep.txt"));
    let a = desk.token(&stick.join("a.txt"));
    let b = desk.token(&stick.join("b.txt"));
    let tokens = vec![keep, a, b];
    let done: TrashDone = desk.call(AppCall::FilesTrash { tokens }).unwrap();
    let tokens = done.no_bin;
    let gone: FilesDone = desk.call(AppCall::FilesDeleteForever { tokens }).unwrap();
    assert_eq!((gone.count, gone.failed), (2, 0));
    assert_eq!(gone.message, "Deleted 2 items.");
    assert_eq!(desk.tree("media"), ["STICK", "STICK/stay.txt"]);
    assert_eq!(desk.tree("bin"), ["keep.txt"]);
}

/// Delete forever outside the Bin is only for a drive that has none: a file
/// in home, or on a stick that has a Bin, stays where it is.
#[test]
fn delete_forever_leaves_what_could_go_to_the_bin() {
    let mut desk = Desk::new();
    let stick = desk.root.join("media/STICK");
    fs::create_dir_all(&stick).unwrap();
    fs::write(stick.join("a.txt"), "a").unwrap();
    fs::write(desk.home.join("keep.txt"), "Soup").unwrap();
    desk.stick(Some(&stick));
    let tokens = vec![
        desk.token(&desk.home.join("keep.txt")),
        desk.token(&stick.join("a.txt")),
    ];
    let gone: FilesDone = desk.call(AppCall::FilesDeleteForever { tokens }).unwrap();
    assert_eq!((gone.count, gone.failed), (0, 2));
    assert_eq!(desk.tree("media"), ["STICK", "STICK/a.txt"]);
    assert_eq!(desk.tree("home"), ["keep.txt"]);
}

/// Items on two drives that have no Bin: the reply says two, so the page
/// doesn't say "This drive".
#[test]
fn trash_counts_the_drives_without_a_bin() {
    let mut desk = Desk::new();
    let (one, two) = (desk.root.join("media/ONE"), desk.root.join("media/TWO"));
    for stick in [&one, &two] {
        fs::create_dir_all(stick).unwrap();
        fs::write(stick.join("a.txt"), "a").unwrap();
        desk.no_bin(stick);
    }
    desk.sticks(&[&one, &two]);
    let tokens = vec![
        desk.token(&one.join("a.txt")),
        desk.token(&two.join("a.txt")),
    ];
    let done: TrashDone = desk.call(AppCall::FilesTrash { tokens }).unwrap();
    assert_eq!((done.no_bin.len(), done.no_bin_drives), (2, 2));
    assert_eq!((done.count, done.message.as_str()), (0, ""));
    let mut left = desk.tree("media");
    left.sort();
    assert_eq!(left, ["ONE", "ONE/a.txt", "TWO", "TWO/a.txt"]);
}
