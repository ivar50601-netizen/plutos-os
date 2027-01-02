//! A save never reads a whole file into memory: a file far bigger than the
//! editor opens (Save as over a film, say) costs a few buffers, not its size.
//! Its own test binary, so the process's peak memory is this file's alone.

use pikko_apps_core::editor::*;
use std::fs::{self, File};
use std::path::Path;

/// A sparse file: this size on paper, next to no room on disk.
const BIG: u64 = 512 * 1024 * 1024;
/// More than a save may add to the process's peak memory.
const ROOM: u64 = 64 * 1024 * 1024;

/// The process's peak resident memory so far, in bytes (Linux).
fn peak() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    let kb: u64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kb * 1024
}

fn big_file(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("film.txt");
    File::create(&path).unwrap().set_len(BIG).unwrap();
    path
}

#[test]
fn a_big_file_is_not_read_whole_to_save_or_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = big_file(dir.path());
    let before = peak();

    // Not what was opened: refused, without reading it.
    let r = save(&path, b"mine", Some(stamp(b"what was opened")), || Ok(()));
    assert!(matches!(r, Err(SaveError::ChangedOnDisk)), "{r:?}");
    assert!(!stamp(b"what was opened").is_still(&path).unwrap());
    assert_eq!(fs::metadata(&path).unwrap().len(), BIG);

    let grew = peak().saturating_sub(before);
    assert!(grew < ROOM, "a save read {grew} bytes into memory");
}

#[test]
fn save_as_over_a_big_file_reads_it_in_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let path = big_file(dir.path());
    let before = peak();

    // Save as over it: its stamp, then the save, each in pieces.
    let was = stamp_file(&path).unwrap();
    assert!(was.is_still(&path).unwrap());
    let saved = save(&path, b"mine", Some(was), || Ok(())).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    assert_eq!(saved, stamp_file(&path).unwrap());
    assert!(!was.is_still(&path).unwrap());

    let grew = peak().saturating_sub(before);
    assert!(grew < ROOM, "a save read {grew} bytes into memory");
}
