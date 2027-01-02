//! What Files does to files: open, new folder, rename, copy and move (paste
//! and drag and drop), move to the Bin, and undo.
//!
//! Rules that hold everywhere here: copy and move never replace anything (the
//! later item becomes `name (2).ext`, `FileCopyFlags::NONE`); a copy is
//! written to `name.pikko-part` and renamed once it is whole, so an
//! interrupted copy never leaves a half file under its real name; nothing is
//! deleted for good (trash goes to the Bin, and undo of a copy sends the copy
//! to the Bin); every operation that changes something leaves an `UndoStep`.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::gio::{self, prelude::*};
use gtk4::glib;
use pikko_app_bridge::token::TokenTable;
use pikko_app_bridge::{Entry, FilesDone, OpenReply, OpenWithApp, PasteMode, TrashDone};
use pikko_apps_core::files::{
    Copied, FileId, Kind, UndoStep, display_name, kind_of, unique_name, valid_new_name,
};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags, Stat, fchmod, fstat, mkdirat, openat,
    openat2, readlinkat, statat, symlinkat,
};
use rustix::io::Errno;

use super::trash::{RestoreError, TrashError};
use super::zip::ZIP;
use super::{Files, NOT_A_FOLDER, NOT_THERE, Via, check, resolve};
use crate::backend::{AppCtx, ClipEntry, TokenTarget};

/// Restore and move-back found something at the old place.
pub const ALREADY_THERE: &str = pikko_shell_core::bin::ALREADY_THERE;
const ALREADY_MOVED: &str = "That was already moved.";
pub(super) const DRIVE_IS_GONE: &str = "The drive was removed, so that can't be undone.";
const NO_ROOM_FOR_FOLDER: &str = "You can't put a folder inside itself.";
const NO_PROGRAM: &str = "Plutos couldn't find a program to open that.";

pub fn io_words(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "You don't have permission to do that here.".into(),
        io::ErrorKind::AlreadyExists => ALREADY_THERE.into(),
        io::ErrorKind::NotFound => NOT_THERE.into(),
        io::ErrorKind::StorageFull => "There isn't enough room for that.".into(),
        io::ErrorKind::ReadOnlyFilesystem => "That place is read-only.".into(),
        _ => "That didn't work.".into(),
    }
}

fn gio_words(e: &glib::Error) -> String {
    if e.matches(gio::IOErrorEnum::Exists) {
        ALREADY_THERE.into()
    } else if e.matches(gio::IOErrorEnum::PermissionDenied) {
        "You don't have permission to do that here.".into()
    } else if e.matches(gio::IOErrorEnum::NotFound) {
        NOT_THERE.into()
    } else if e.matches(gio::IOErrorEnum::NoSpace) {
        "There isn't enough room for that.".into()
    } else if e.matches(gio::IOErrorEnum::ReadOnly) {
        "That place is read-only.".into()
    } else {
        "That didn't work.".into()
    }
}

pub(super) fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn count_words(n: u32) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

// -------------------------------------------------------------------- open

/// The file's content type (what decides its programs).
pub(super) async fn content_type(p: &Path) -> Option<String> {
    let info = gio::File::for_path(p)
        .query_info_future(
            "standard::content-type",
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .ok()?;
    info.content_type().map(|c| c.to_string())
}

fn uri_of(p: &Path) -> String {
    gio::File::for_path(p).uri().to_string()
}

/// Whether `app` is Files itself. It is the program for zips, so the system
/// offers it for everything that is a zip inside (a Word file, an e-book)
/// when there is no other. It would only show the same file again.
fn is_files(app: &gio::AppInfo) -> bool {
    app.id().is_some_and(|id| id == "org.pikkoos.Files.desktop")
}

pub async fn open(ctx: &AppCtx, token: &str) -> Result<OpenReply, String> {
    let p = resolve(ctx, token, Via::Target)?;
    let md = std::fs::metadata(&p).map_err(|e| io_words(&e))?;
    if md.is_dir() {
        return Ok(OpenReply::Folder);
    }
    if !md.is_file() {
        return Err("That can't be opened.".into());
    }
    let ct = content_type(&p).await.unwrap_or_default();
    if ct == ZIP {
        return Ok(OpenReply::Zip);
    }
    if gio::AppInfo::default_for_type(&ct, false).is_some_and(|a| is_files(&a)) {
        return Err(NO_PROGRAM.into());
    }
    gio::AppInfo::launch_default_for_uri_future(&uri_of(&p), None::<&gio::AppLaunchContext>)
        .await
        .map_err(|_| NO_PROGRAM.to_owned())?;
    Ok(OpenReply::Opened)
}

async fn programs_for(p: &Path) -> Vec<gio::AppInfo> {
    let Some(ct) = content_type(p).await else {
        return Vec::new();
    };
    gio::AppInfo::all_for_type(&ct)
        .into_iter()
        .filter(|a| a.should_show() && a.id().is_some() && !is_files(a))
        .collect()
}

pub async fn open_with_list(ctx: &AppCtx, token: &str) -> Result<Vec<OpenWithApp>, String> {
    let p = resolve(ctx, token, Via::Target)?;
    if !p.is_file() {
        return Err("That can't be opened.".into());
    }
    let mut seen = std::collections::HashSet::new();
    Ok(programs_for(&p)
        .await
        .into_iter()
        .filter_map(|a| {
            let id = a.id()?.to_string();
            seen.insert(id.clone()).then(|| OpenWithApp {
                desktop_id: id,
                name: display_name(OsStr::new(a.name().as_str())),
            })
        })
        .collect())
}

pub async fn open_with(ctx: &AppCtx, token: &str, desktop_id: &str) -> Result<OpenReply, String> {
    let p = resolve(ctx, token, Via::Target)?;
    if !p.is_file() {
        return Err("That can't be opened.".into());
    }
    // Only a program the list for this file offers.
    let app = programs_for(&p)
        .await
        .into_iter()
        .find(|a| a.id().is_some_and(|i| i.as_str() == desktop_id))
        .ok_or_else(|| "That program can't open this file.".to_owned())?;
    let uri = uri_of(&p);
    app.launch_uris_future(&[uri.as_str()], None::<&gio::AppLaunchContext>)
        .await
        .map_err(|_| "That program didn't start.".to_owned())?;
    Ok(OpenReply::Opened)
}

// ----------------------------------------------------- entries after a change

fn unix_secs(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// The entry for one `path` (which was just made or renamed, say), with its
/// token.
pub(super) fn entry_at(tokens: &RefCell<TokenTable<TokenTarget>>, path: &Path) -> Entry {
    let md = std::fs::metadata(path).or_else(|_| std::fs::symlink_metadata(path));
    let (is_dir, size, modified) = match &md {
        Ok(m) => (
            m.is_dir(),
            if m.is_dir() { 0 } else { m.len() },
            m.modified().map(unix_secs).unwrap_or(0),
        ),
        Err(_) => (false, 0, 0),
    };
    let name = path.file_name().map(display_name).unwrap_or_default();
    let kind = if is_dir {
        Kind::Folder
    } else {
        kind_of(&name, None)
    };
    Entry {
        token: tokens
            .borrow_mut()
            .issue(TokenTarget::Path(path.to_path_buf())),
        hidden: name.starts_with('.'),
        name,
        kind: super::list::file_kind(kind),
        size,
        modified,
        is_dir,
        link_outside: false,
        items: None,
    }
}

// ------------------------------------------------------------ new folder, rename

pub fn new_folder(files: &Files, ctx: &AppCtx, parent: &str, name: &str) -> Result<Entry, String> {
    let dir = resolve(ctx, parent, Via::Target)?;
    if !dir.is_dir() {
        return Err(NOT_A_FOLDER.into());
    }
    valid_new_name(name).map_err(|e| e.words().to_owned())?;
    let chosen = unique_name(name, &|n| exists(&dir.join(n)));
    let path = dir.join(&chosen);
    // `create_dir` fails if something appeared meanwhile; nothing is replaced.
    std::fs::create_dir(&path).map_err(|e| io_words(&e))?;
    files
        .undo
        .borrow_mut()
        .push(UndoStep::RemoveEmptyFolder { path: path.clone() });
    Ok(entry_at(&ctx.tokens, &path))
}

pub async fn rename(files: &Files, ctx: &AppCtx, token: &str, name: &str) -> Result<Entry, String> {
    // The item itself: a link is renamed, never followed.
    let item = resolve(ctx, token, Via::Link)?;
    valid_new_name(name).map_err(|e| e.words().to_owned())?;
    let parent = item.parent().ok_or_else(|| NOT_THERE.to_owned())?;
    let dest = parent.join(name);
    if dest == item {
        return Ok(entry_at(&ctx.tokens, &item));
    }
    if exists(&dest) {
        return Err(ALREADY_THERE.into());
    }
    gio::File::for_path(&item)
        .move_future(
            &gio::File::for_path(&dest),
            gio::FileCopyFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .0
        .await
        .map_err(|e| gio_words(&e))?;
    files.jobs.moved(&item, &dest);
    files.undo.borrow_mut().push(UndoStep::MoveBack {
        from: dest.clone(),
        to: item,
    });
    ctx.tokens.borrow_mut().forget(token);
    Ok(entry_at(&ctx.tokens, &dest))
}

// ------------------------------------------------------- clipboard and drag

#[derive(Clone, Copy)]
pub enum Slot {
    Clipboard,
    Drag,
}

/// Resolves the tokens to targets and holds them (replacing what was held).
pub fn hold(ctx: &AppCtx, items: &[String], mode: PasteMode, slot: Slot) -> Result<(), String> {
    let mut targets: Vec<TokenTarget> = Vec::new();
    for t in items {
        match resolve(ctx, t, Via::Item) {
            Ok(p) => {
                let t = TokenTarget::Path(p);
                if !targets.contains(&t) {
                    targets.push(t);
                }
            }
            // Gone since the page listed it: left out.
            Err(e) if e == NOT_THERE => {}
            Err(e) => return Err(e),
        }
    }
    if targets.is_empty() {
        return Err("Nothing is selected.".into());
    }
    let entry = Some(ClipEntry { targets, mode });
    match slot {
        Slot::Clipboard => *ctx.shared.clipboard.borrow_mut() = entry,
        Slot::Drag => *ctx.shared.drag.borrow_mut() = entry,
    }
    Ok(())
}

pub async fn paste(files: &Files, ctx: &AppCtx, dest: &str) -> Result<FilesDone, String> {
    let held = ctx.shared.clipboard.borrow().clone();
    let Some(held) = held else {
        return Err("Nothing to paste.".into());
    };
    let done = transfer(files, ctx, dest, &held.targets, held.mode).await?;
    if held.mode == PasteMode::Move && done.count > 0 {
        ctx.shared.clipboard.borrow_mut().take();
    }
    Ok(done)
}

pub async fn drop_on(
    files: &Files,
    ctx: &AppCtx,
    dest: &str,
    copy: bool,
) -> Result<FilesDone, String> {
    // A drop with no drag the host knows of is ignored.
    let held = ctx.shared.drag.borrow_mut().take();
    let Some(held) = held else {
        return Ok(FilesDone {
            message: String::new(),
            count: 0,
            failed: 0,
            undoable: false,
        });
    };
    let mode = if copy { PasteMode::Copy } else { held.mode };
    transfer(files, ctx, dest, &held.targets, mode).await
}

// -------------------------------------------------------------- copy and move

async fn transfer(
    files: &Files,
    ctx: &AppCtx,
    dest_token: &str,
    targets: &[TokenTarget],
    mode: PasteMode,
) -> Result<FilesDone, String> {
    let dest = resolve(ctx, dest_token, Via::Target)?;
    if !dest.is_dir() {
        return Err(NOT_A_FOLDER.into());
    }
    // A drive can't be ejected while this runs.
    let hub = files.hub(ctx).clone();
    let _busy = hub.begin();
    let mut steps = Vec::new();
    let (mut ok, mut failed) = (0u32, 0u32);
    let mut why: Option<String> = None;
    for t in targets {
        let TokenTarget::Path(raw) = t else {
            failed += 1;
            continue;
        };
        // The held target is checked again: it may have changed since.
        let src = match check(&ctx.roots, raw, Via::Item) {
            Ok(p) => p,
            Err(e) => {
                failed += 1;
                why.get_or_insert(e);
                continue;
            }
        };
        match one(files, &src, &dest, mode).await {
            Ok(step) => {
                ok += 1;
                steps.extend(step);
            }
            Err(e) => {
                failed += 1;
                // A copy that stopped because a stick was pulled out says so
                // (the `.pikko-part` file is already removed by `copy_any`;
                // on a drive that is gone there is nothing left to remove).
                let e = if hub.is_gone(&src) || hub.is_gone(&dest) {
                    super::drives::DRIVE_REMOVED.to_owned()
                } else {
                    e
                };
                why.get_or_insert(e);
            }
        }
    }
    let undoable = !steps.is_empty();
    if undoable {
        let step = if steps.len() == 1 {
            steps.remove(0)
        } else {
            UndoStep::Batch(steps)
        };
        files.undo.borrow_mut().push(step);
    }
    let verb = if mode == PasteMode::Copy {
        "Copied"
    } else {
        "Moved"
    };
    let mut message = if ok > 0 {
        format!("{verb} {}.", count_words(ok))
    } else {
        String::new()
    };
    if let Some(w) = why {
        if !message.is_empty() {
            message.push(' ');
        }
        message.push_str(&w);
    }
    Ok(FilesDone {
        message,
        count: ok,
        failed,
        undoable,
    })
}

/// Copies or moves one item into `dest`. The undo step, when there is one.
async fn one(
    files: &Files,
    src: &Path,
    dest: &Path,
    mode: PasteMode,
) -> Result<Option<UndoStep>, String> {
    let name = src.file_name().ok_or_else(|| NOT_THERE.to_owned())?;
    let md = std::fs::symlink_metadata(src).map_err(|e| io_words(&e))?;
    if md.is_dir() && dest.starts_with(src) {
        return Err(NO_ROOM_FOR_FOLDER.into());
    }
    if mode == PasteMode::Move && src.parent() == Some(dest) {
        // Already there.
        return Ok(None);
    }
    let target = dest.join(free_name(name, dest));
    match mode {
        PasteMode::Copy => {
            let id = copy_any(src, &target, &md).await?;
            Ok(Some(UndoStep::TrashCopies {
                copies: vec![Copied { path: target, id }],
            }))
        }
        PasteMode::Move => {
            let moved = gio::File::for_path(src)
                .move_future(
                    &gio::File::for_path(&target),
                    gio::FileCopyFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .0
                .await;
            match moved {
                Ok(()) => {
                    files.jobs.moved(src, &target);
                    Ok(Some(UndoStep::MoveBack {
                        from: target,
                        to: src.to_path_buf(),
                    }))
                }
                // A folder across drives: GIO can't move it in one go. Copy
                // it whole, then send the original to the Bin (never
                // delete it), so nothing is lost if anything fails.
                Err(e) if e.matches(gio::IOErrorEnum::WouldRecurse) && md.is_dir() => {
                    copy_any(src, &target, &md).await?;
                    match files.trash.trash(&[src.to_path_buf()]).await.pop() {
                        Some(Ok(_)) => {
                            files.jobs.moved(src, &target);
                            Ok(None)
                        }
                        _ => Err("I copied it, but couldn't remove the original.".into()),
                    }
                }
                Err(e) => Err(gio_words(&e)),
            }
        }
    }
}

/// `name`, or `name (2)`.. when `dest` already has it.
fn free_name(name: &OsStr, dest: &Path) -> OsString {
    if !exists(&dest.join(name)) {
        return name.to_os_string();
    }
    OsString::from(unique_name(&name.to_string_lossy(), &|n| {
        exists(&dest.join(n))
    }))
}

/// Where a copy is written until it is whole.
fn part_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut n = 1u32;
    loop {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("{n}")
        };
        let p = target.with_file_name(format!("{name}.pikko-part{suffix}"));
        if !exists(&p) {
            return p;
        }
        n += 1;
    }
}

/// Which file or folder the copy is: a new name keeps that.
async fn copy_any(src: &Path, target: &Path, md: &std::fs::Metadata) -> Result<FileId, String> {
    let part = part_path(target);
    let made = if md.file_type().is_symlink() {
        // A link is copied as a link (never the thing it leads to).
        std::fs::read_link(src)
            .and_then(|t| symlink(t, &part))
            .map_err(|e| io_words(&e))
    } else if md.is_dir() {
        copy_tree(src, &part).await
    } else if md.is_file() {
        gio::File::for_path(src)
            .copy_future(
                &gio::File::for_path(&part),
                gio::FileCopyFlags::NONE,
                glib::Priority::DEFAULT,
            )
            .0
            .await
            .map_err(|e| gio_words(&e))
    } else {
        Err("That kind of file can't be copied.".into())
    };
    // Read before it takes its name, which something else may have by then.
    let made = made.and_then(|()| {
        std::fs::symlink_metadata(&part)
            .map(|m| FileId::of(&m))
            .map_err(|e| io_words(&e))
    });
    let id = match made {
        Ok(id) => id,
        Err(e) => {
            remove_part(&part);
            return Err(e);
        }
    };
    // Whole: it takes its real name, replacing nothing.
    let renamed = gio::File::for_path(&part)
        .move_future(
            &gio::File::for_path(target),
            gio::FileCopyFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .0
        .await;
    if let Err(e) = renamed {
        remove_part(&part);
        return Err(gio_words(&e));
    }
    Ok(id)
}

/// Removes a partial copy this code made (and only that).
fn remove_part(part: &Path) {
    match std::fs::symlink_metadata(part) {
        Ok(m) if m.is_dir() => {
            // A copied read-only folder may need its mode back to be emptied.
            let _ = std::fs::remove_dir_all(part);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(part);
        }
        Err(_) => {}
    }
}

/// Copies a folder's contents into the new folder `part`. Links inside are
/// copied as links; anything but files, folders and links is skipped.
async fn copy_tree(src: &Path, part: &Path) -> Result<(), String> {
    let (src, part) = (src.to_path_buf(), part.to_path_buf());
    let copied = gio::spawn_blocking(move || copy_folder(&src, &part, &mut |_| {})).await;
    copied.unwrap_or_else(|_| Err("That didn't work.".into()))
}

/// [`copy_tree`] on a worker thread. `made` hears of each folder it made, before
/// anything is put in it.
///
/// All it writes is reached from the folder it made, held open, and never by a
/// whole path: another program can put a link in the place of a folder the copy
/// made, and the files would land wherever that leads. A folder that is no longer
/// the one it made ends the copy. What it reads is reached the same way.
fn copy_folder(src: &Path, part: &Path, made: &mut dyn FnMut(&Path)) -> Result<(), String> {
    let copied = (|| -> io::Result<()> {
        let (dest, name) = part
            .parent()
            .zip(part.file_name())
            .ok_or(io::ErrorKind::NotFound)?;
        // Both had no links in them when they were checked.
        let from = open_folder(CWD, src, ResolveFlags::NO_SYMLINKS)?;
        let dest = open_folder(CWD, dest, ResolveFlags::NO_SYMLINKS)?;
        let to = make_folder(&dest, name, part, &mut |_| {})?;
        fill(&from, &to, part, made)?;
        set_mode(&to, &fstat(&from)?);
        Ok(())
    })();
    copied.map_err(|e| io_words(&e))
}

/// Copies what is in the folder `from` into the new folder `to`, which is at
/// `at` (only for `made`). Links are copied as links; anything but files,
/// folders and links is left out. Folders get their modes once they are full,
/// so a read-only one can be filled.
fn fill(from: &OwnedFd, to: &OwnedFd, at: &Path, made: &mut dyn FnMut(&Path)) -> io::Result<()> {
    let mut names = Vec::new();
    let mut all = Dir::read_from(from)?;
    while let Some(entry) = all.read() {
        let name = OsStr::from_bytes(entry?.file_name().to_bytes()).to_owned();
        if name != "." && name != ".." {
            names.push(name);
        }
    }
    drop(all);
    for name in names {
        let facts = match statat(from, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(facts) => facts,
            // Deleted since the folder was read: it isn't in it any more.
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        match FileType::from_raw_mode(facts.st_mode) {
            FileType::Symlink => {
                let leads_to = readlinkat(from, &name, Vec::new())?;
                symlinkat(leads_to.as_c_str(), to, &name)?;
            }
            FileType::Directory => {
                let inner = open_folder(from, &name, ResolveFlags::NO_SYMLINKS)?;
                let to_inner = make_folder(to, &name, &at.join(&name), made)?;
                fill(&inner, &to_inner, &at.join(&name), made)?;
                set_mode(&to_inner, &fstat(&inner)?);
            }
            FileType::RegularFile => {
                // A pipe in a file's place isn't waited for.
                let how = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                let mut file = std::fs::File::from(openat(from, &name, how, Mode::empty())?);
                let facts = fstat(&file)?;
                if FileType::from_raw_mode(facts.st_mode) != FileType::RegularFile {
                    continue;
                }
                let new = OFlags::WRONLY
                    | OFlags::CREATE
                    | OFlags::EXCL
                    | OFlags::NOFOLLOW
                    | OFlags::CLOEXEC;
                let copy = openat(to, &name, new, Mode::RUSR | Mode::WUSR)?;
                let mut copy = std::fs::File::from(copy);
                io::copy(&mut file, &mut copy)?;
                set_mode(&copy, &facts);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Makes the folder `name` in `folder` and opens it. Where a link or anything
/// but a folder is in its place by then, it isn't there.
fn make_folder(
    folder: &OwnedFd,
    name: &OsStr,
    at: &Path,
    made: &mut dyn FnMut(&Path),
) -> io::Result<OwnedFd> {
    mkdirat(folder, name, Mode::RWXU)?;
    made(at);
    open_folder(folder, name, ResolveFlags::NO_SYMLINKS)
}

/// Opens a folder through no link. A link or a file in its place, or in the
/// place of one on the way, means it isn't there any more.
fn open_folder(from: impl AsFd, at: impl AsRef<Path>, by: ResolveFlags) -> io::Result<OwnedFd> {
    let how = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let by = by | ResolveFlags::NO_MAGICLINKS;
    match openat2(from, at.as_ref(), how, Mode::empty(), by) {
        Err(Errno::LOOP | Errno::NOTDIR | Errno::XDEV) => Err(io::ErrorKind::NotFound.into()),
        opened => Ok(opened?),
    }
}

/// Gives the copy the permissions of what `facts` are about. A disk that has
/// no permissions (a FAT stick) refuses, and the copy is no less whole.
fn set_mode(copy: impl AsFd, facts: &Stat) {
    let _ = fchmod(copy, Mode::from_raw_mode(facts.st_mode & 0o7777));
}

// --------------------------------------------------------------------- trash

pub async fn trash(files: &Files, ctx: &AppCtx, tokens: &[String]) -> Result<TrashDone, String> {
    let mut paths: Vec<(String, PathBuf)> = Vec::new();
    let mut failed = 0u32;
    let mut why: Option<String> = None;
    for t in tokens {
        match resolve(ctx, t, Via::Link) {
            Ok(p) => {
                if !paths.iter().any(|(_, q)| *q == p) {
                    paths.push((t.clone(), p));
                }
            }
            Err(e) => {
                failed += 1;
                why.get_or_insert(e);
            }
        }
    }
    if paths.is_empty() && failed == 0 {
        return Err("Nothing is selected.".into());
    }
    let just_paths: Vec<PathBuf> = paths.iter().map(|(_, p)| p.clone()).collect();
    let results = if just_paths.is_empty() {
        Vec::new()
    } else {
        files.trash.trash(&just_paths).await
    };
    let mut steps = Vec::new();
    let mut ok = 0u32;
    let mut no_bin = Vec::new();
    let mut no_bin_at: Vec<Option<&Path>> = Vec::new();
    for ((token, path), r) in paths.iter().zip(results) {
        match r {
            Ok(id) => {
                ok += 1;
                ctx.tokens.borrow_mut().forget(token);
                if let Some(bin_uri) = id {
                    steps.push(UndoStep::Restore { bin_uri });
                }
            }
            Err(TrashError::Unsupported) => {
                // The page asks whether to delete these for good, in its own
                // words: `message` doesn't speak of them.
                failed += 1;
                no_bin.push(token.clone());
                let drive = ctx
                    .roots
                    .drives
                    .iter()
                    .filter(|d| path.starts_with(d))
                    .max_by_key(|d| d.as_os_str().len())
                    .map(PathBuf::as_path);
                if !no_bin_at.contains(&drive) {
                    no_bin_at.push(drive);
                }
            }
            Err(TrashError::Failed(_)) => {
                failed += 1;
                why.get_or_insert("Plutos couldn't move that to the Bin.".into());
            }
        }
    }
    let undoable = !steps.is_empty();
    if undoable {
        let step = if steps.len() == 1 {
            steps.remove(0)
        } else {
            UndoStep::Batch(steps)
        };
        files.undo.borrow_mut().push(step);
    }
    let mut message = if ok > 0 {
        format!("Moved {} to the Bin.", count_words(ok))
    } else {
        String::new()
    };
    if let Some(w) = why {
        if !message.is_empty() {
            message.push(' ');
        }
        message.push_str(&w);
    }
    Ok(TrashDone {
        message,
        count: ok,
        failed,
        undoable,
        no_bin,
        no_bin_drives: u32::try_from(no_bin_at.len()).unwrap_or(u32::MAX),
    })
}

// ---------------------------------------------------------------------- undo

pub async fn undo(files: &Files, ctx: &AppCtx) -> Result<FilesDone, String> {
    let step = files.undo.borrow_mut().pop();
    if let Some(step) = &step {
        files.jobs.taken_back(step);
    }
    undo_step(files, ctx, step).await
}

/// Takes back one step, which is off the list already.
pub(super) async fn undo_step(
    files: &Files,
    ctx: &AppCtx,
    step: Option<UndoStep>,
) -> Result<FilesDone, String> {
    let Some(step) = step else {
        return Ok(FilesDone {
            message: "There's nothing to undo.".into(),
            count: 0,
            failed: 0,
            undoable: false,
        });
    };
    // A batch is undone last to first.
    let mut flat = Vec::new();
    flatten(step, &mut flat);
    flat.reverse();
    let (mut ok, mut failed) = (0u32, 0u32);
    let mut why: Option<String> = None;
    for s in flat {
        match undo_one(files, ctx, s).await {
            Ok(()) => ok += 1,
            Err(e) => {
                failed += 1;
                why.get_or_insert(e);
            }
        }
    }
    let message = match (&why, ok) {
        (None, _) => "Undone.".to_owned(),
        (Some(w), 0) => w.clone(),
        (Some(w), n) => format!("Undid {}. {w}", count_words(n)),
    };
    Ok(FilesDone {
        message,
        count: ok,
        failed,
        undoable: false,
    })
}

fn flatten(step: UndoStep, out: &mut Vec<UndoStep>) {
    match step {
        UndoStep::Batch(v) => v.into_iter().for_each(|s| flatten(s, out)),
        other => out.push(other),
    }
}

async fn undo_one(files: &Files, ctx: &AppCtx, step: UndoStep) -> Result<(), String> {
    match step {
        UndoStep::Batch(_) => Ok(()),
        UndoStep::DriveGone => Err(DRIVE_IS_GONE.into()),
        UndoStep::MoveBack { from, to } => {
            // Both ends are checked again: the folders may have changed.
            let from = check(&ctx.roots, &from, Via::Link).map_err(|e| {
                if e == NOT_THERE {
                    ALREADY_MOVED.to_owned()
                } else {
                    e
                }
            })?;
            let to_parent = to.parent().ok_or_else(|| NOT_THERE.to_owned())?;
            let to_parent = std::fs::canonicalize(to_parent)
                .map_err(|_| "The folder it came from isn't there any more.".to_owned())?;
            if !ctx.roots.contains(&to_parent) {
                return Err(super::OUTSIDE.into());
            }
            let to = to_parent.join(to.file_name().ok_or_else(|| NOT_THERE.to_owned())?);
            if exists(&to) {
                return Err(ALREADY_THERE.into());
            }
            gio::File::for_path(&from)
                .move_future(
                    &gio::File::for_path(&to),
                    gio::FileCopyFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .0
                .await
                .map_err(|e| gio_words(&e))?;
            files.jobs.moved(&from, &to);
            Ok(())
        }
        UndoStep::Restore { bin_uri } => {
            let item = files
                .trash
                .list()
                .await?
                .into_iter()
                .find(|e| e.id == bin_uri)
                .ok_or_else(|| ALREADY_MOVED.to_owned())?;
            super::bin::put_back(files, ctx, &item).await
        }
        UndoStep::TrashCopies { copies } => {
            let mut present = Vec::new();
            // Something else can have a copy's name by now. That one stays.
            let mut other = None;
            for c in copies {
                let Ok(p) = check(&ctx.roots, &c.path, Via::Link) else {
                    continue;
                };
                match std::fs::symlink_metadata(&p) {
                    Ok(now) if FileId::of(&now) == c.id => present.push(p),
                    Ok(_) => {
                        other.get_or_insert(c.path);
                    }
                    Err(_) => {}
                }
            }
            let left = other.map(|p| {
                let name = p.file_name().map(display_name).unwrap_or_default();
                format!("{name} isn't the copy that was made, so it was left as it is.")
            });
            if present.is_empty() {
                return Err(left.unwrap_or_else(|| "Those copies are already gone.".into()));
            }
            for r in files.trash.trash(&present).await {
                if r.is_err() {
                    return Err("Plutos couldn't move the copies to the Bin.".into());
                }
            }
            left.map_or(Ok(()), Err)
        }
        UndoStep::TrashMade { path, id, folder } => {
            let name = path.file_name().map(display_name).unwrap_or_default();
            let gone = || format!("{name} is already gone.");
            let at = check(&ctx.roots, &path, Via::Link)
                .map_err(|e| if e == NOT_THERE { gone() } else { e })?;
            // Something else can have its name by now. That one stays.
            let now = std::fs::symlink_metadata(&at).map_err(|_| gone())?;
            if FileId::of(&now) != id {
                let what = if folder { "folder" } else { "zip" };
                return Err(format!(
                    "{name} isn't the {what} that was made, so it was left as it is."
                ));
            }
            match files.trash.trash(&[at]).await.pop() {
                Some(Ok(_)) => Ok(()),
                _ => Err(format!("Plutos couldn't move {name} to the Bin.")),
            }
        }
        UndoStep::RemoveEmptyFolder { path } => {
            let path = check(&ctx.roots, &path, Via::Link)
                .map_err(|_| "That folder is already gone.".to_owned())?;
            match std::fs::remove_dir(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    Err("That folder is already gone.".into())
                }
                // Anything in it (or it is not a folder any more): left alone.
                Err(_) => Err("There's something in that folder now, so I left it.".into()),
            }
        }
    }
}

// Used by the Bin when a put-back says why it can't.
pub fn restore_words(e: &RestoreError) -> String {
    match e {
        RestoreError::Exists => ALREADY_THERE.to_owned(),
        RestoreError::Gone => pikko_shell_core::bin::NOT_IN_BIN.to_owned(),
        RestoreError::Failed(_) => pikko_shell_core::bin::CANT_RESTORE.to_owned(),
    }
}

#[cfg(test)]
mod tests;
