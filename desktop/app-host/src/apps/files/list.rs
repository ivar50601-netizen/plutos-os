//! Places, folder pages, search and smart folders.
//!
//! A folder is read in pages of [`PAGE`] with `enumerate_children_async`, so
//! the window stays responsive however many files it holds. An open
//! enumerator is kept for the next page of the same folder; asking for a page
//! out of turn starts again and skips. Each page is sorted on its own
//! (folders first, natural name order). Search and smart folders walk the
//! tree on a worker thread within [`SMART_BUDGET`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk4::gio::{self, prelude::*};
use gtk4::glib;
use pikko_app_bridge::roots::Roots;
use pikko_app_bridge::{
    Crumb, Entry, FileKind, Listing, Place as PlaceView, PlaceKind, SmartFolder,
};
use pikko_apps_core::files::{
    EntryMeta, Kind, SMART_BUDGET, ScanBudget, SmartFolder as CoreSmart, SortKey, SortSpec,
    display_name, kind_of, smart_matches, sort_by_meta,
};

use super::{Files, NOT_A_FOLDER, Via, resolve};
use crate::backend::{AppCtx, TokenTarget};

/// Entries per page.
pub const PAGE: u32 = 500;
/// The most matches a search or smart folder returns.
const MAX_MATCHES: usize = 500;
/// How many matches are gathered before sorting and cutting to [`MAX_MATCHES`].
const GATHER: usize = 4_000;
/// How long counting what the folders of one page hold may take. A folder
/// that isn't reached in time has no count.
const COUNT_TIME: Duration = Duration::from_millis(150);

const ATTRS: &str = "standard::name,standard::type,standard::size,standard::is-symlink,\
standard::is-hidden,standard::fast-content-type,time::modified";

pub fn file_kind(k: Kind) -> FileKind {
    match k {
        Kind::Folder => FileKind::Folder,
        Kind::Pdf => FileKind::Pdf,
        Kind::Document => FileKind::Document,
        Kind::Spreadsheet => FileKind::Spreadsheet,
        Kind::Presentation => FileKind::Presentation,
        Kind::Image => FileKind::Image,
        Kind::Archive => FileKind::Archive,
        Kind::Audio => FileKind::Audio,
        Kind::Video => FileKind::Video,
        Kind::Text => FileKind::Text,
        Kind::Other => FileKind::Other,
    }
}

/// The open enumerator of the folder last paged.
#[derive(Default)]
pub struct Cursor(RefCell<Option<Cur>>);

struct Cur {
    dir: PathBuf,
    next: u32,
    en: gio::FileEnumerator,
}

fn read_words(e: &glib::Error) -> String {
    if e.matches(gio::IOErrorEnum::PermissionDenied) {
        "You don't have permission to open that folder.".to_owned()
    } else if e.matches(gio::IOErrorEnum::NotFound) {
        super::NOT_THERE.to_owned()
    } else {
        "I couldn't read that folder.".to_owned()
    }
}

// ------------------------------------------------------------------ places

/// One of the person's own folders (Downloads, Music..). None when it isn't
/// there, is home itself (the setting is unset), or leads outside home.
pub(super) fn special(roots: &Roots, dir: glib::UserDirectory) -> Option<PathBuf> {
    let canon = std::fs::canonicalize(glib::user_special_dir(dir)?).ok()?;
    (canon != roots.home && roots.contains(&canon) && canon.is_dir()).then_some(canon)
}

pub fn places(ctx: &AppCtx) -> Vec<PlaceView> {
    let mut out = Vec::new();
    let mut tokens = ctx.tokens.borrow_mut();
    let mut push = |id: &str, label: &str, kind: PlaceKind, target: TokenTarget| {
        out.push(PlaceView {
            id: id.to_owned(),
            label: label.to_owned(),
            kind,
            token: tokens.issue(target),
        });
    };
    push(
        "home",
        "Home",
        PlaceKind::Home,
        TokenTarget::Place("home".into()),
    );
    let dirs = [
        (
            "desktop",
            "Desktop",
            PlaceKind::Desktop,
            glib::UserDirectory::Desktop,
        ),
        (
            "documents",
            "Documents",
            PlaceKind::Documents,
            glib::UserDirectory::Documents,
        ),
        (
            "downloads",
            "Downloads",
            PlaceKind::Downloads,
            glib::UserDirectory::Downloads,
        ),
        (
            "pictures",
            "Pictures",
            PlaceKind::Pictures,
            glib::UserDirectory::Pictures,
        ),
        (
            "music",
            "Music",
            PlaceKind::Music,
            glib::UserDirectory::Music,
        ),
        (
            "videos",
            "Videos",
            PlaceKind::Videos,
            glib::UserDirectory::Videos,
        ),
    ];
    for (id, label, kind, dir) in dirs {
        if let Some(canon) = special(&ctx.roots, dir) {
            push(id, label, kind, TokenTarget::Path(canon));
        }
    }
    push(
        "recent",
        "Recent",
        PlaceKind::Recent,
        TokenTarget::Place("recent".into()),
    );
    push(
        "bin",
        "Bin",
        PlaceKind::Bin,
        TokenTarget::Place("bin".into()),
    );
    out
}

// ------------------------------------------------------------------ crumbs

fn root_of<'a>(roots: &'a Roots, dir: &Path) -> Option<&'a Path> {
    std::iter::once(&roots.home)
        .chain(roots.drives.iter())
        .map(PathBuf::as_path)
        .filter(|r| dir.starts_with(r))
        .max_by_key(|r| r.components().count())
}

/// Home (or the drive) and each folder down to `dir`, each with a token.
fn crumbs(ctx: &AppCtx, dir: &Path) -> Vec<Crumb> {
    let Some(root) = root_of(&ctx.roots, dir) else {
        return Vec::new();
    };
    let mut tokens = ctx.tokens.borrow_mut();
    let mut out = Vec::new();
    if root == ctx.roots.home {
        out.push(Crumb {
            label: "Home".into(),
            token: tokens.issue(TokenTarget::Place("home".into())),
        });
    } else {
        out.push(Crumb {
            label: root
                .file_name()
                .map(display_name)
                .unwrap_or_else(|| "Drive".into()),
            token: tokens.issue(TokenTarget::Path(root.to_path_buf())),
        });
    }
    let mut at = root.to_path_buf();
    if let Ok(rest) = dir.strip_prefix(root) {
        for part in rest.components() {
            at.push(part);
            out.push(Crumb {
                label: display_name(part.as_os_str()),
                token: tokens.issue(TokenTarget::Path(at.clone())),
            });
        }
    }
    out
}

/// A folder as text for people, relative to home (or its drive). Never a
/// full path.
pub fn folder_text(roots: &Roots, dir: &Path) -> String {
    let Some(root) = root_of(roots, dir) else {
        return String::new();
    };
    let rel = dir.strip_prefix(root).unwrap_or(Path::new(""));
    let rel_text = display_name(rel.as_os_str());
    if root == roots.home {
        if rel_text.is_empty() {
            "Home".into()
        } else {
            rel_text
        }
    } else {
        let drive = root.file_name().map(display_name).unwrap_or_default();
        if rel_text.is_empty() {
            drive
        } else {
            format!("{drive}/{rel_text}")
        }
    }
}

// ------------------------------------------------------------------ a folder

pub async fn list(
    files: &Files,
    ctx: &AppCtx,
    token: &str,
    offset: u32,
) -> Result<Listing, String> {
    let target = ctx.tokens.borrow().get(token).cloned();
    match target {
        Some(TokenTarget::Place(p)) if p == "recent" => {
            return smart(ctx, SmartFolder::Recent).await;
        }
        Some(TokenTarget::Place(p)) if p == "bin" => {
            // The Bin has its own call; this keeps a page that asks for it
            // from failing.
            return Ok(Listing {
                crumbs: vec![Crumb {
                    label: "Bin".into(),
                    token: token.to_owned(),
                }],
                entries: Vec::new(),
                next_offset: None,
            });
        }
        _ => {}
    }
    let mut dir = resolve(ctx, token, Via::Target)?;
    if !dir.is_dir() {
        // A file's token (an Ask Files result) shows the folder it is in;
        // the page selects the file by its name. Only when that folder is
        // inside home or a drive too.
        dir = dir
            .parent()
            .map(Path::to_path_buf)
            .filter(|d| ctx.roots.contains(d))
            .ok_or_else(|| NOT_A_FOLDER.to_owned())?;
    }
    let cur = files
        .list
        .0
        .borrow_mut()
        .take()
        .filter(|c| c.dir == dir && c.next == offset);
    let en = match cur {
        Some(c) => c.en,
        None => {
            let en = gio::File::for_path(&dir)
                .enumerate_children_future(
                    ATTRS,
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await
                .map_err(|e| read_words(&e))?;
            let mut skip = offset;
            while skip > 0 {
                let n = skip.min(PAGE);
                let got = en
                    .next_files_future(n as i32, glib::Priority::DEFAULT)
                    .await
                    .map_err(|e| read_words(&e))?;
                if got.is_empty() {
                    break;
                }
                skip = skip.saturating_sub(got.len() as u32);
            }
            en
        }
    };
    let infos = en
        .next_files_future(PAGE as i32, glib::Priority::DEFAULT)
        .await
        .map_err(|e| read_words(&e))?;
    let full = infos.len() as u32 >= PAGE;
    let mut rows: Vec<(EntryMeta, Entry)> = infos.iter().map(|i| row(ctx, &dir, i)).collect();
    // Only in home: a drive or a server may be slow to answer.
    if dir.starts_with(&ctx.roots.home) {
        let folders: Vec<Option<PathBuf>> = infos
            .iter()
            .map(|i| {
                (i.file_type() == gio::FileType::Directory && !i.is_symlink())
                    .then(|| dir.join(i.name()))
            })
            .collect();
        for (row, n) in rows.iter_mut().zip(counts(folders).await) {
            row.1.items = n;
        }
    }
    sort_by_meta(
        &mut rows,
        SortSpec {
            key: SortKey::Name,
            descending: false,
        },
        |r| &r.0,
    );
    let next = offset.saturating_add(PAGE);
    if full {
        *files.list.0.borrow_mut() = Some(Cur {
            dir: dir.clone(),
            next,
            en,
        });
    }
    Ok(Listing {
        crumbs: crumbs(ctx, &dir),
        entries: rows.into_iter().map(|r| r.1).collect(),
        next_offset: full.then_some(next),
    })
}

/// How many things each folder holds, counted on a worker thread. The list
/// waits [`COUNT_TIME`] at the most, also when a folder never answers.
async fn counts(folders: Vec<Option<PathBuf>>) -> Vec<Option<u32>> {
    let deadline = Instant::now() + COUNT_TIME;
    let work = gio::spawn_blocking(move || {
        folders
            .iter()
            .map(|f| f.as_deref().and_then(|f| count_items(f, deadline)))
            .collect::<Vec<_>>()
    });
    match glib::future_with_timeout(COUNT_TIME * 2, work).await {
        Ok(Ok(n)) => n,
        _ => Vec::new(),
    }
}

/// How many things `dir` holds, hidden ones not counted. None when it can't
/// be read, or not by `deadline`.
fn count_items(dir: &Path, deadline: Instant) -> Option<u32> {
    if Instant::now() > deadline {
        return None;
    }
    let mut n = 0u32;
    for (i, entry) in std::fs::read_dir(dir).ok()?.enumerate() {
        if i % 64 == 63 && Instant::now() > deadline {
            return None;
        }
        if !entry.ok()?.file_name().as_encoded_bytes().starts_with(b".") {
            n += 1;
        }
    }
    Some(n)
}

/// One folder entry as the page sees it, with its token.
fn row(ctx: &AppCtx, dir: &Path, info: &gio::FileInfo) -> (EntryMeta, Entry) {
    let raw = info.name();
    let child = dir.join(&raw);
    let name = display_name(raw.as_os_str());
    let mut link_outside = false;
    if info.is_symlink() {
        // A link to nothing is shown (and can be trashed); one that leads out
        // of home and drives is marked and refused everywhere but Trash and
        // Rename.
        link_outside = std::fs::canonicalize(&child).is_ok_and(|c| !ctx.roots.contains(&c));
    }
    let is_dir = !link_outside && info.file_type() == gio::FileType::Directory;
    let kind = if is_dir {
        Kind::Folder
    } else {
        let ct = info.attribute_string("standard::fast-content-type");
        kind_of(&name, ct.as_deref())
    };
    let size = u64::try_from(info.size()).unwrap_or(0);
    let modified = info
        .modification_date_time()
        .map(|d| d.to_unix())
        .unwrap_or(0);
    let hidden = info.is_hidden() || name.starts_with('.');
    let token = ctx.tokens.borrow_mut().issue(TokenTarget::Path(child));
    (
        EntryMeta {
            name: name.clone(),
            is_dir,
            size,
            modified,
            kind,
            hidden,
        },
        Entry {
            token,
            name,
            kind: file_kind(kind),
            size,
            modified,
            is_dir,
            hidden,
            link_outside,
            items: None,
        },
    )
}

// ------------------------------------------------------------------ search

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// Walks `roots` breadth first within `budget` (depth, entries, time) and
/// returns what `keep` takes. Links are never followed and hidden folders are
/// not entered, so the walk stays inside the roots it was given.
fn walk(
    roots: Vec<PathBuf>,
    budget: ScanBudget,
    keep: impl Fn(&EntryMeta) -> bool,
    gather: usize,
) -> Vec<(PathBuf, EntryMeta)> {
    let deadline = Instant::now() + budget.max_time;
    let mut seen = 0u32;
    let mut out = Vec::new();
    let mut queue: VecDeque<(PathBuf, u32)> = roots.into_iter().map(|r| (r, 0)).collect();
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > budget.max_entries || (seen.is_multiple_of(64) && Instant::now() > deadline) {
                return out;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let raw = entry.file_name();
            let name = display_name(&raw);
            if name.starts_with('.') {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            let is_dir = ft.is_dir();
            if !is_dir && !ft.is_file() {
                continue;
            }
            let modified = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_secs()).ok())
                .unwrap_or(0);
            let meta = EntryMeta {
                kind: if is_dir {
                    Kind::Folder
                } else {
                    kind_of(&name, None)
                },
                name,
                is_dir,
                size: if is_dir { 0 } else { md.len() },
                modified,
                hidden: false,
            };
            let path = dir.join(&raw);
            if keep(&meta) {
                out.push((path.clone(), meta));
                if out.len() >= gather {
                    return out;
                }
            }
            if is_dir && depth + 1 < budget.max_depth {
                queue.push_back((path, depth + 1));
            }
        }
    }
    out
}

async fn run_walk(
    roots: Vec<PathBuf>,
    keep: impl Fn(&EntryMeta) -> bool + Send + 'static,
) -> Result<Vec<(PathBuf, EntryMeta)>, String> {
    gio::spawn_blocking(move || walk(roots, SMART_BUDGET, keep, GATHER))
        .await
        .map_err(|_| "The search stopped before it finished.".to_owned())
}

fn listing_of(
    ctx: &AppCtx,
    crumbs: Vec<Crumb>,
    mut found: Vec<(PathBuf, EntryMeta)>,
    key: SortKey,
    descending: bool,
) -> Listing {
    sort_by_meta(&mut found, SortSpec { key, descending }, |f| &f.1);
    found.truncate(MAX_MATCHES);
    let mut tokens = ctx.tokens.borrow_mut();
    let entries = found
        .into_iter()
        .map(|(path, m)| Entry {
            token: tokens.issue(TokenTarget::Path(path)),
            name: m.name,
            kind: file_kind(m.kind),
            size: m.size,
            modified: m.modified,
            is_dir: m.is_dir,
            hidden: false,
            link_outside: false,
            items: None,
        })
        .collect();
    Listing {
        crumbs,
        entries,
        next_offset: None,
    }
}

/// Names under the folder `token` names that contain `text` (any case).
pub async fn search(ctx: &AppCtx, token: &str, text: &str) -> Result<Listing, String> {
    let dir = resolve(ctx, token, Via::Target)?;
    if !dir.is_dir() {
        return Err(NOT_A_FOLDER.to_owned());
    }
    let needle = text.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(Listing {
            crumbs: crumbs(ctx, &dir),
            entries: Vec::new(),
            next_offset: None,
        });
    }
    let found = run_walk(vec![dir.clone()], move |m| {
        m.name.to_lowercase().contains(&needle)
    })
    .await?;
    Ok(listing_of(
        ctx,
        crumbs(ctx, &dir),
        found,
        SortKey::Name,
        false,
    ))
}

/// A smart folder: deterministic local rules over home and drives.
pub async fn smart(ctx: &AppCtx, which: SmartFolder) -> Result<Listing, String> {
    let core = match which {
        SmartFolder::Recent => CoreSmart::Recent,
        SmartFolder::Pictures => CoreSmart::Pictures,
        SmartFolder::Documents => CoreSmart::Documents,
        SmartFolder::LargeFiles => CoreSmart::LargeFiles,
    };
    let now = now_unix();
    let roots: Vec<PathBuf> = std::iter::once(ctx.roots.home.clone())
        .chain(ctx.roots.drives.iter().cloned())
        .collect();
    let found = run_walk(roots, move |m| smart_matches(core, m, now)).await?;
    let (key, descending) = match which {
        SmartFolder::Recent => (SortKey::Modified, true),
        SmartFolder::LargeFiles => (SortKey::Size, true),
        _ => (SortKey::Name, false),
    };
    // Only Recent is a place of its own; the others are views the page names.
    let crumbs = match which {
        SmartFolder::Recent => vec![Crumb {
            label: "Recent".into(),
            token: ctx
                .tokens
                .borrow_mut()
                .issue(TokenTarget::Place("recent".into())),
        }],
        _ => Vec::new(),
    };
    Ok(listing_of(ctx, crumbs, found, key, descending))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_counts_what_it_shows() {
        let dir = std::env::temp_dir().join(format!("pikko-count-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a folder")).unwrap();
        let soon = Instant::now() + Duration::from_secs(60);
        assert_eq!(count_items(&dir.join("a folder"), soon), Some(0));
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join(".hidden"), "h").unwrap();
        assert_eq!(count_items(&dir, soon), Some(2));
        // What can't be read, or not in time, has no count.
        assert_eq!(count_items(&dir.join("gone"), soon), None);
        let past = Instant::now();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(count_items(&dir, past), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
