//! What a person saves outside `/etc` and `/home` while an update waits for a restart.
//!
//! The update is prepared in a copy of the whole root, so anything written afterwards to
//! `/var/lib`, `/var/mail`, `/var/spool`, `/var/www`, `/opt`, `/usr/local`, `/root` or `/srv`
//! would be missing from the root the next start uses. `prepare` records what those folders hold (`list`), just before the copy is
//! made. At shutdown, `changes` compares the running root and the copy with that record: what
//! the person added, changed or deleted is carried into the copy (`carry`), unless the update
//! changed the same path too, in which case the update is dropped and made again later.
//!
//! Package state (`/var/lib/dpkg`, `/var/lib/apt`) is left out: the package check covers it.
//! So is the update tool's own state (`/var/lib/pikko`). Anything mounted on its own (another
//! btrfs subvolume, such as `/var/lib/flatpak`) is not part of the copy and is left out too.
use pikko_os_core::Runner;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The folders of the root copy that people and programs write to.
pub const KEPT: [&str; 8] = [
    "var/lib",
    "var/mail",
    "var/spool",
    "var/www",
    "opt",
    "usr/local",
    "root",
    "srv",
];

/// Inside `KEPT`, never carried and never compared.
pub const NOT_KEPT: [&str; 3] = ["var/lib/dpkg", "var/lib/apt", "var/lib/pikko"];

/// Under `/var/lib` and `/var/spool`, folders that change on their own all day. Carried like
/// everything else; only left out of the words after a rollback, so they name what a person saved.
const QUIET: [&str; 12] = [
    "var/lib/systemd",
    "var/lib/dhcp",
    "var/lib/NetworkManager",
    "var/lib/upower",
    "var/lib/logrotate",
    "var/lib/sudo",
    "var/lib/PackageKit",
    "var/lib/fwupd",
    "var/lib/ucf",
    "var/lib/private",
    "var/spool/anacron",
    "var/spool/cups",
];

/// One name: its kind (`f` file, `d` folder, `l` link, `o` other), owner and mode, and for a
/// file its size and modification time, for a link where it points. A folder's size and time
/// are left out: they change whenever something inside does, which is compared on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: char,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub mtime_ns: i128,
    pub link: String,
}

pub type List = BTreeMap<String, Entry>;

fn entry(p: &Path, md: &std::fs::Metadata) -> Entry {
    let ft = md.file_type();
    let kind = if ft.is_symlink() {
        'l'
    } else if ft.is_dir() {
        'd'
    } else if ft.is_file() {
        'f'
    } else {
        'o'
    };
    let link = if kind == 'l' {
        std::fs::read_link(p)
            .map(|t| t.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let (size, mtime_ns) = match kind {
        'f' | 'o' => (
            md.size(),
            i128::from(md.mtime()) * 1_000_000_000 + i128::from(md.mtime_nsec()),
        ),
        _ => (0, 0),
    };
    Entry {
        kind,
        mode: if kind == 'l' { 0 } else { md.mode() },
        uid: md.uid(),
        gid: md.gid(),
        size,
        mtime_ns,
        link,
    }
}

/// Everything under the `KEPT` folders of `root`, by path relative to `root`.
pub fn list(root: &Path) -> List {
    let mut out = List::new();
    let Ok(top) = std::fs::metadata(root) else {
        return out;
    };
    for k in KEPT {
        walk(&root.join(k), k, top.dev(), &mut out);
    }
    out
}

/// The mark left for a folder holding a name that is not text: such a name cannot be recorded
/// or copied by name, so `has_unreadable_names` makes the caller drop the update instead.
const UNREADABLE: &str = "\u{0}";

pub fn has_unreadable_names(l: &List) -> bool {
    l.keys().any(|k| k.ends_with(UNREADABLE))
}

fn walk(p: &Path, rel: &str, dev: u64, out: &mut List) {
    if NOT_KEPT.contains(&rel) {
        return;
    }
    let Ok(md) = std::fs::symlink_metadata(p) else {
        return;
    };
    if md.dev() != dev {
        return; // mounted on its own: not part of the copy
    }
    if std::os::unix::fs::FileTypeExt::is_socket(&md.file_type()) {
        return; // a socket means nothing after a restart, and cannot be copied
    }
    out.insert(rel.to_string(), entry(p, &md));
    if !md.is_dir() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(p) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else {
            out.insert(format!("{rel}/{UNREADABLE}"), entry(p, &md));
            continue;
        };
        walk(&e.path(), &format!("{rel}/{name}"), dev, out);
    }
}

pub fn save(path: &Path, l: &List) -> io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(l).map_err(io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

pub fn load(path: &Path) -> Option<List> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The paths where `now` differs from `then`: added, changed or deleted.
pub fn diff(then: &List, now: &List) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (p, e) in now {
        if then.get(p) != Some(e) {
            out.insert(p.clone());
        }
    }
    for p in then.keys() {
        if !now.contains_key(p) {
            out.insert(p.clone());
        }
    }
    out
}

fn ancestors(p: &str) -> impl Iterator<Item = &str> {
    p.match_indices('/').map(move |(i, _)| &p[..i])
}

/// The paths both sides changed: the same path, or one inside the other.
pub fn conflicts(mine: &BTreeSet<String>, update: &BTreeSet<String>) -> Vec<String> {
    let mut out = BTreeSet::new();
    for p in mine {
        if update.contains(p) || ancestors(p).any(|a| update.contains(a)) {
            out.insert(p.clone());
        }
    }
    for p in update {
        if let Some(a) = ancestors(p).find(|a| mine.contains(*a)) {
            out.insert(a.to_string());
        }
    }
    out.into_iter().collect()
}

/// How many names one `cp` is given at most (well under the kernel's argument limit).
const CP_BATCH: usize = 1000;

/// Makes `to` hold what `from` holds at each of `paths` (relative to both): copies (a reflink
/// copy on btrfs, so a big file costs no time or room), folders, links and deletions. A path
/// inside one already copied whole, or deleted whole, is skipped. Any failure stops it.
///
/// Deletions, links and owner or mode changes are done first, one by one. The copies follow,
/// grouped by the folder they go into: one `cp -t` per folder and per `CP_BATCH` names, so
/// 50,000 new files in one folder take a few dozen programs, not 50,000 (plutos-os#743).
pub fn carry(
    r: &dyn Runner,
    from: &Path,
    to: &Path,
    now: &List,
    paths: &BTreeSet<String>,
) -> Result<usize, String> {
    let mut done: BTreeSet<&str> = BTreeSet::new();
    // The folder (relative) each copy goes into, and the names copied into it.
    let mut copies: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut n = 0;
    for p in paths {
        if ancestors(p).any(|a| done.contains(a)) {
            continue;
        }
        let dst = to.join(p);
        let old = std::fs::symlink_metadata(&dst).ok();
        let Some(e) = now.get(p) else {
            // deleted
            match old {
                Some(m) if m.is_dir() => std::fs::remove_dir_all(&dst),
                Some(_) => std::fs::remove_file(&dst),
                None => Ok(()),
            }
            .map_err(|e| format!("{p}: {e}"))?;
            done.insert(p);
            n += 1;
            continue;
        };
        let both_dirs = e.kind == 'd' && old.as_ref().is_some_and(|m| m.is_dir());
        if both_dirs {
            // only the folder's own owner or mode changed; what is inside is listed on its own
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(e.mode))
                .and_then(|_| std::os::unix::fs::chown(&dst, Some(e.uid), Some(e.gid)))
                .map_err(|err| format!("{p}: {err}"))?;
            n += 1;
            continue;
        }
        match old {
            Some(m) if m.is_dir() => std::fs::remove_dir_all(&dst),
            Some(_) => std::fs::remove_file(&dst),
            None => Ok(()),
        }
        .map_err(|err| format!("{p}: {err}"))?;
        if e.kind == 'l' {
            std::os::unix::fs::symlink(&e.link, &dst).map_err(|err| format!("{p}: {err}"))?;
        } else {
            let parent = p.rsplit_once('/').map_or("", |(d, _)| d);
            copies.entry(parent).or_default().push(p);
            if e.kind == 'd' {
                done.insert(p); // copied whole, with everything inside
            }
        }
        n += 1;
    }
    for (parent, names) in copies {
        let into = to.join(parent).to_string_lossy().into_owned();
        for chunk in names.chunks(CP_BATCH) {
            let srcs: Vec<String> = chunk
                .iter()
                .map(|p| from.join(p).to_string_lossy().into_owned())
                .collect();
            let mut argv = vec!["cp", "-a", "-x", "--reflink=auto", "-t", into.as_str()];
            argv.extend(srcs.iter().map(String::as_str));
            let out = r.run(&argv).map_err(|err| format!("{parent}: {err}"))?;
            if !out.status.success() {
                return Err(format!(
                    "{parent}: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
    }
    Ok(n)
}

/// The names to give a person going back to the root `target`: what they saved in the running
/// root `running` that `target` does not hold. A file is named by its place, e.g.
/// `/var/lib/bluetooth`, `/var/www/html`, `/opt/myapp`, `/usr/local/bin/mytool`. Folders that
/// change on their own all day are left out of the names.
pub fn saved_since(running: &Path, target: &Path) -> Vec<String> {
    let (now, then) = (list(running), list(target));
    let mut out = BTreeSet::new();
    for (p, e) in &now {
        if e.kind == 'd' || then.get(p) == Some(e) {
            continue;
        }
        if QUIET
            .iter()
            .any(|q| p == q || p.starts_with(&format!("{q}/")))
        {
            continue;
        }
        out.insert(place(p));
    }
    out.into_iter().collect()
}

fn place(p: &str) -> String {
    let depth = if p.starts_with("usr/local/") {
        4
    } else if p.starts_with("var/") {
        3
    } else {
        2
    };
    let short: Vec<&str> = p.split('/').take(depth).collect();
    format!("/{}", short.join("/"))
}
