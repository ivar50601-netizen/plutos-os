//! The Bin, behind a small trait (ruling 22): the rest of Files never calls
//! GIO's trash directly. `GioTrash` is the real one (gvfs's `trash:///`, which
//! covers the home Bin and each drive's). A directory-backed stand-in for the
//! rig is not written (ruling P36: no tests).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use gtk4::gio::{self, prelude::*};
use gtk4::glib;

/// One item in the Bin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashEntry {
    /// What names it for `restore` and `delete` (for gvfs, its `trash:///` URI).
    pub id: String,
    /// The name it has in the Bin, as stored.
    pub name: PathBuf,
    /// Where it was.
    pub original: Option<PathBuf>,
    pub deleted_at: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashError {
    /// This place has no Bin (some drives); the caller may offer
    /// "Delete forever" instead.
    Unsupported,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    /// Something is already at the place it goes back to.
    Exists,
    /// It isn't in the Bin any more.
    Gone,
    Failed(String),
}

#[async_trait(?Send)]
pub trait TrashStore {
    /// Moves each path to the Bin. Per path: the Bin's id for it (`None` when
    /// it went but the id can't be told, so no Undo is offered), or why not.
    async fn trash(&self, paths: &[PathBuf]) -> Vec<Result<Option<String>, TrashError>>;

    /// Everything in the Bin.
    async fn list(&self) -> Result<Vec<TrashEntry>, String>;

    /// Puts an item at `to` (the caller has checked `to` is where it may go).
    /// Never overwrites.
    async fn restore(&self, id: &str, to: &Path) -> Result<(), RestoreError>;

    /// Deletes one item for good (a folder with what is in it).
    async fn delete(&self, id: &str) -> Result<(), String>;

    /// Whether `id` is an item this Bin holds.
    fn owns(&self, id: &str) -> bool;

    /// Whether the drive `path` is on has a Bin. Only a drive that says it
    /// can't have one answers false; one that can't be asked has one.
    async fn has_bin(&self, path: &Path) -> bool;
}

const TRASH_ROOT: &str = "trash:///";
const ATTRS: &str = "standard::name,trash::orig-path,trash::deletion-date";

pub struct GioTrash;

fn exists(f: &gio::File) -> bool {
    f.query_exists(gio::Cancellable::NONE)
}

/// Deletes `f` and, when it is a folder, everything in it.
fn delete_tree(f: gio::File) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>>>> {
    Box::pin(async move {
        let info = f
            .query_info_future(
                "standard::type",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await?;
        if info.file_type() == gio::FileType::Directory {
            let en = f
                .enumerate_children_future(
                    "standard::name",
                    gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    glib::Priority::DEFAULT,
                )
                .await?;
            loop {
                let batch = en.next_files_future(100, glib::Priority::DEFAULT).await?;
                if batch.is_empty() {
                    break;
                }
                for child in batch {
                    delete_tree(f.child(child.name())).await?;
                }
            }
        }
        f.delete_future(glib::Priority::DEFAULT).await
    })
}

fn entry_of(info: &gio::FileInfo) -> TrashEntry {
    let name = info.name();
    let original = info
        .attribute_byte_string("trash::orig-path")
        .map(|p| PathBuf::from(p.to_string()));
    let deleted_at = info
        .attribute_string("trash::deletion-date")
        .and_then(|s| glib::DateTime::from_iso8601(&s, Some(&glib::TimeZone::local())).ok())
        .and_then(|d| u64::try_from(d.to_unix()).ok())
        .map(|secs| UNIX_EPOCH + Duration::from_secs(secs));
    // The Bin's own URI for the item (names with spaces or marks escaped).
    let id = gio::File::for_uri(TRASH_ROOT)
        .child(&name)
        .uri()
        .to_string();
    TrashEntry {
        id,
        name,
        original,
        deleted_at,
    }
}

#[async_trait(?Send)]
impl TrashStore for GioTrash {
    async fn trash(&self, paths: &[PathBuf]) -> Vec<Result<Option<String>, TrashError>> {
        // The Bin gives no id for what it took, so find each new item by
        // what the Bin held before and where the item was.
        let before: std::collections::HashSet<String> = self
            .list()
            .await
            .map(|v| v.into_iter().map(|e| e.id).collect())
            .unwrap_or_default();
        let mut out: Vec<Result<Option<String>, TrashError>> = Vec::with_capacity(paths.len());
        for p in paths {
            let f = gio::File::for_path(p);
            out.push(match f.trash_future(glib::Priority::DEFAULT).await {
                Ok(()) => Ok(None),
                Err(e) if e.matches(gio::IOErrorEnum::NotSupported) => Err(TrashError::Unsupported),
                Err(e) => Err(TrashError::Failed(e.message().to_owned())),
            });
        }
        if out.iter().any(|r| r.is_ok()) {
            let after = self.list().await.unwrap_or_default();
            let mut taken = std::collections::HashSet::new();
            for (p, r) in paths.iter().zip(out.iter_mut()) {
                if matches!(r, Ok(None)) {
                    let found = after
                        .iter()
                        .filter(|e| !before.contains(&e.id) && !taken.contains(&e.id))
                        .filter(|e| e.original.as_deref() == Some(p.as_path()))
                        .max_by_key(|e| e.deleted_at)
                        .map(|e| e.id.clone());
                    if let Some(id) = &found {
                        taken.insert(id.clone());
                    }
                    *r = Ok(found);
                }
            }
        }
        out
    }

    async fn list(&self) -> Result<Vec<TrashEntry>, String> {
        let root = gio::File::for_uri(TRASH_ROOT);
        let en = root
            .enumerate_children_future(
                ATTRS,
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await
            .map_err(|_| "The Bin isn't available.".to_owned())?;
        let mut out = Vec::new();
        loop {
            let batch = en
                .next_files_future(500, glib::Priority::DEFAULT)
                .await
                .map_err(|_| "The Bin isn't available.".to_owned())?;
            if batch.is_empty() {
                break;
            }
            out.extend(batch.iter().map(entry_of));
        }
        Ok(out)
    }

    async fn restore(&self, id: &str, to: &Path) -> Result<(), RestoreError> {
        if !self.owns(id) {
            return Err(RestoreError::Gone);
        }
        let from = gio::File::for_uri(id);
        if !exists(&from) {
            return Err(RestoreError::Gone);
        }
        let dest = gio::File::for_path(to);
        // NONE: a move never replaces what is at `to`.
        match from
            .move_future(&dest, gio::FileCopyFlags::NONE, glib::Priority::DEFAULT)
            .0
            .await
        {
            Ok(()) => Ok(()),
            Err(e) if e.matches(gio::IOErrorEnum::Exists) => Err(RestoreError::Exists),
            Err(e) if e.matches(gio::IOErrorEnum::NotFound) => Err(RestoreError::Gone),
            Err(e) => Err(RestoreError::Failed(e.message().to_owned())),
        }
    }

    async fn delete(&self, id: &str) -> Result<(), String> {
        if !self.owns(id) {
            return Err("That isn't in the Bin any more.".into());
        }
        delete_tree(gio::File::for_uri(id))
            .await
            .map_err(|e| e.message().to_owned())
    }

    async fn has_bin(&self, path: &Path) -> bool {
        gio::File::for_path(path)
            .query_info_future(
                "access::can-trash",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await
            .map(|i| i.boolean("access::can-trash"))
            .unwrap_or(true)
    }

    fn owns(&self, id: &str) -> bool {
        // One name directly under the Bin's root, nothing that climbs.
        id.strip_prefix(TRASH_ROOT)
            .is_some_and(|n| !n.is_empty() && !n.contains('/') && n != "." && n != "..")
    }
}
