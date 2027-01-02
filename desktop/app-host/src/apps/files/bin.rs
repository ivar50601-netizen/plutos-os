//! The Bin window's calls: the list (with "Moved by Pikko"), put back, Empty
//! Bin (asked first, then done for exactly the items counted) and Delete
//! forever. All trash work goes through `TrashStore` (ruling 22); SP1's
//! `pikko_shell_core::bin` supplies the 30-day and 7-day rules.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk4::{gio, glib};
use pikko_app_bridge::{BinEmptyAsk, BinItem, BinListReply, FilesDone, MovedItem};
use pikko_apps_core::files::display_name;
use pikko_ipc::{Request, Response};
use pikko_shell_core::bin as rules;

use super::list::folder_text;
use super::ops::{ALREADY_THERE, restore_words};
use super::trash::TrashEntry;
use super::{Files, Via, check};
use crate::backend::{AppCtx, TokenTarget};

const ONLY_IN_BIN: &str = "Delete forever only works in the Bin.";

fn state_home() -> PathBuf {
    match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => glib::home_dir().join(".local/state"),
    }
}

/// When Pikko first started, read only (the shell writes it): `None` while
/// the clock isn't trusted or the file isn't a good number, so no item then
/// says when it goes.
fn first_start(now: SystemTime) -> Option<SystemTime> {
    let synced = Path::new(rules::TIME_SYNCED_FILE).exists();
    if !rules::clock_trusted(now, synced) {
        return None;
    }
    let text = std::fs::read_to_string(state_home().join(rules::FIRST_START_FILE)).ok()?;
    let secs: u64 = text.trim().parse().ok()?;
    (secs >= rules::TIME_FLOOR_UNIX).then(|| UNIX_EPOCH + Duration::from_secs(secs))
}

/// A folder for people: from `~` inside home, else drive-relative.
fn original_dir(ctx: &AppCtx, item: &TrashEntry) -> String {
    let Some(parent) = item.original.as_deref().and_then(Path::parent) else {
        return String::new();
    };
    match parent.strip_prefix(&ctx.roots.home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", display_name(rest.as_os_str())),
        Err(_) => folder_text(&ctx.roots, parent),
    }
}

fn secs(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
}

pub async fn list(files: &Files, ctx: &AppCtx) -> Result<BinListReply, String> {
    let mut entries = files.trash.list().await?;
    // Newest first; undated last.
    entries.sort_by(|a, b| {
        b.deleted_at
            .cmp(&a.deleted_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    let now = SystemTime::now();
    let first = first_start(now);
    let items = entries
        .iter()
        .map(|e| BinItem {
            token: ctx
                .tokens
                .borrow_mut()
                .issue(TokenTarget::Uri(e.id.clone())),
            name: display_name(
                e.original
                    .as_deref()
                    .and_then(Path::file_name)
                    .unwrap_or(e.name.as_os_str()),
            ),
            original_dir: original_dir(ctx, e),
            deleted_at: e.deleted_at.and_then(secs),
            goes_in_days: rules::goes_in_days(e.deleted_at, first, now),
        })
        .collect();
    Ok(BinListReply {
        items,
        moved: moved(files, ctx, now).await,
    })
}

/// "Moved by Pikko: undo works for 7 days": agentd's history through SP1's
/// rule. Empty when agentd isn't running.
async fn moved(files: &Files, ctx: &AppCtx, now: SystemTime) -> Vec<MovedItem> {
    let Ok(rt) = files.rt() else {
        return Vec::new();
    };
    let client = ctx.agent.clone();
    let asked = rt
        .spawn(async move { client.call(Request::History).await })
        .await;
    let Ok(Ok(Response::History(history))) = asked else {
        return Vec::new();
    };
    let now_unix = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    rules::moved_by_pikko(&history, now_unix)
        .into_iter()
        .map(|m| MovedItem {
            change_id: m.change_id,
            summary: m.summary,
            at: m.when,
        })
        .collect()
}

/// The Bin id a token stands for.
fn bin_id(files: &Files, ctx: &AppCtx, token: &str) -> Result<String, String> {
    match ctx.tokens.borrow().get(token) {
        Some(TokenTarget::Uri(id)) if files.trash.owns(id) => Ok(id.clone()),
        _ => Err(rules::NOT_IN_BIN.to_owned()),
    }
}

/// Puts a Bin item back where it came from, only if that is inside home or a
/// drive, its folder is still there, and nothing is in the way.
pub async fn put_back(files: &Files, ctx: &AppCtx, item: &TrashEntry) -> Result<(), String> {
    let orig = item
        .original
        .as_deref()
        .ok_or_else(|| rules::NO_ORIGIN.to_owned())?;
    let name = orig
        .file_name()
        .ok_or_else(|| rules::NO_ORIGIN.to_owned())?;
    let parent = orig.parent().ok_or_else(|| rules::NO_ORIGIN.to_owned())?;
    let parent = std::fs::canonicalize(parent).map_err(|_| rules::FOLDER_GONE.to_owned())?;
    if !ctx.roots.contains(&parent) {
        return Err(rules::CANT_RESTORE.to_owned());
    }
    let to = parent.join(name);
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(ALREADY_THERE.to_owned());
    }
    files
        .trash
        .restore(&item.id, &to)
        .await
        .map_err(|e| restore_words(&e))
}

pub async fn restore(files: &Files, ctx: &AppCtx, token: &str) -> Result<FilesDone, String> {
    let id = bin_id(files, ctx, token)?;
    let item = files
        .trash
        .list()
        .await?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| rules::NOT_IN_BIN.to_owned())?;
    put_back(files, ctx, &item).await?;
    ctx.tokens.borrow_mut().forget(token);
    Ok(FilesDone {
        message: "Put back.".into(),
        count: 1,
        failed: 0,
        undoable: false,
    })
}

fn forever_words(n: usize) -> String {
    if n == 1 {
        "Delete 1 item forever? Snapshots don't cover the bin, so this can't be undone.".into()
    } else {
        format!("Delete {n} items forever? Snapshots don't cover the bin, so this can't be undone.")
    }
}

/// How many items Empty Bin would delete; remembers which, so the confirm
/// deletes exactly those (nothing binned after the question).
pub async fn empty_request(files: &Files) -> Result<BinEmptyAsk, String> {
    let ids: Vec<String> = files
        .trash
        .list()
        .await?
        .into_iter()
        .map(|e| e.id)
        .collect();
    let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
    if ids.is_empty() {
        files.empty_ask.borrow_mut().take();
        return Ok(BinEmptyAsk {
            count: 0,
            message: "The Bin is empty.".into(),
            confirm: String::new(),
            cancel: "Keep them".into(),
        });
    }
    let message = forever_words(ids.len());
    *files.empty_ask.borrow_mut() = Some(ids);
    Ok(BinEmptyAsk {
        count,
        message,
        confirm: "Delete forever".into(),
        cancel: "Keep them".into(),
    })
}

pub async fn empty_confirm(files: &Files) -> Result<FilesDone, String> {
    let ids = files
        .empty_ask
        .borrow_mut()
        .take()
        .ok_or_else(|| "Ask first: nothing is waiting to be emptied.".to_owned())?;
    let (mut ok, mut failed) = (0u32, 0u32);
    for id in ids {
        match files.trash.delete(&id).await {
            Ok(()) => ok += 1,
            Err(_) => failed += 1,
        }
    }
    let message = match (ok, failed) {
        (1, 0) => "Deleted 1 item.".to_owned(),
        (n, 0) => format!("Deleted {n} items."),
        (0, f) => format!("Plutos couldn't delete {f} items."),
        (n, f) => format!("Deleted {n} items; {f} couldn't be deleted."),
    };
    Ok(FilesDone {
        message,
        count: ok,
        failed,
        undoable: false,
    })
}

/// Delete for good: only inside the Bin, or on a drive that has no Bin.
pub async fn delete_forever(
    files: &Files,
    ctx: &AppCtx,
    tokens: &[String],
) -> Result<FilesDone, String> {
    let (mut ok, mut failed) = (0u32, 0u32);
    let mut why: Option<String> = None;
    for token in tokens {
        let target = ctx.tokens.borrow().get(token).cloned();
        let result: Result<(), String> = match target {
            Some(TokenTarget::Uri(id)) if files.trash.owns(&id) => files.trash.delete(&id).await,
            Some(TokenTarget::Path(p)) => no_bin_delete(files, ctx, &p).await,
            Some(_) => Err(ONLY_IN_BIN.to_owned()),
            None => Err(super::NOT_THERE.to_owned()),
        };
        match result {
            Ok(()) => {
                ok += 1;
                ctx.tokens.borrow_mut().forget(token);
            }
            Err(e) => {
                failed += 1;
                why.get_or_insert(e);
            }
        }
    }
    let mut message = match ok {
        0 => String::new(),
        1 => "Deleted 1 item.".to_owned(),
        n => format!("Deleted {n} items."),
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
        undoable: false,
    })
}

/// A path on a drive whose Bin is unsupported: deleted, never followed
/// through a link. Anything in home, or on a drive that has a Bin, is refused.
async fn no_bin_delete(files: &Files, ctx: &AppCtx, raw: &Path) -> Result<(), String> {
    let item = check(&ctx.roots, raw, Via::Link)?;
    if !ctx.roots.drives.iter().any(|d| item.starts_with(d)) {
        return Err(ONLY_IN_BIN.to_owned());
    }
    // Only a drive that says it can't have a Bin; if it can't be asked, it can.
    if files.trash.has_bin(&item).await {
        return Err(ONLY_IN_BIN.to_owned());
    }
    // A big folder on a slow network drive takes a while: on a worker thread,
    // so the window keeps answering (as a copy does).
    let gone = gio::spawn_blocking(move || -> Result<(), String> {
        // The folder it is in is still the one `check` found: nothing put a
        // link in the place of one on its way while the drive was asked.
        let parent = item.parent().ok_or_else(|| super::NOT_THERE.to_owned())?;
        if std::fs::canonicalize(parent).ok().as_deref() != Some(parent) {
            return Err(super::NOT_THERE.to_owned());
        }
        // remove_dir_all doesn't follow links inside what it deletes.
        let md = std::fs::symlink_metadata(&item).map_err(|e| super::ops::io_words(&e))?;
        let done = if md.is_dir() {
            std::fs::remove_dir_all(&item)
        } else {
            std::fs::remove_file(&item)
        };
        done.map_err(|e| super::ops::io_words(&e))
    })
    .await;
    gone.unwrap_or_else(|_| Err("That didn't work.".into()))
}
