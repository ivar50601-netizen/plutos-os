//! UEFI boot entries through `efibootmgr`: reading them, adding ours at the
//! front of the boot order, and proving that nothing that was there before has
//! gone. The only writing forms started from here are `--create`, `-o` (the
//! order, with every existing number kept) and `--bootnext`; there is no code
//! path that deletes, renames or edits an entry.

use pikko_os_core::Runner;
use std::path::{Path, PathBuf};

/// The label of our firmware entry, as the computer's own boot menu shows it.
pub const PIKKO_LABEL: &str = "Plutos OS";
/// Labels our entry had before. An entry with one of these, pointing at our shim, is still
/// ours: it is used as it is (entries are never renamed) and no second one is added.
pub const OLD_PIKKO_LABELS: &[&str] = &["Pikko OS"];
/// Where our shim lives on the ESP (firmware path syntax, as efibootmgr wants it).
pub const PIKKO_LOADER: &str = "\\EFI\\pikko\\shimx64.efi";
/// Windows' loader on the ESP, in the path form GRUB and the file system use.
pub const WINDOWS_LOADER: &str = "EFI/Microsoft/Boot/bootmgfw.efi";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootEntry {
    pub num: u16,
    pub active: bool,
    pub label: String,
    /// Everything after the label (the device path), as printed.
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootState {
    pub current: Option<u16>,
    pub next: Option<u16>,
    pub order: Vec<u16>,
    pub entries: Vec<BootEntry>,
}

fn hex4(s: &str) -> Option<u16> {
    (s.len() == 4)
        .then(|| u16::from_str_radix(s, 16).ok())
        .flatten()
}

/// Parse `efibootmgr -v` (or plain `efibootmgr`) output.
pub fn parse(text: &str) -> BootState {
    let mut st = BootState::default();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("BootCurrent:") {
            st.current = hex4(v.trim());
        } else if let Some(v) = line.strip_prefix("BootNext:") {
            st.next = hex4(v.trim());
        } else if let Some(v) = line.strip_prefix("BootOrder:") {
            st.order = v.split(',').filter_map(|n| hex4(n.trim())).collect();
        } else if let Some(rest) = line.strip_prefix("Boot")
            && let Some(num) = rest.get(..4).and_then(hex4)
        {
            let rest = &rest[4..];
            let (active, rest) = match rest.strip_prefix('*') {
                Some(r) => (true, r),
                None => (false, rest),
            };
            if !rest.starts_with(' ') && !rest.starts_with('\t') {
                continue;
            }
            let rest = rest.trim_start();
            let (label, detail) = match rest.split_once('\t') {
                Some((l, d)) => (l.trim_end(), d.trim()),
                None => (rest.trim_end(), ""),
            };
            st.entries.push(BootEntry {
                num,
                active,
                label: label.to_string(),
                detail: detail.to_string(),
            });
        }
    }
    st
}

/// A firmware entry that starts Windows: Windows' own label, or a path to its loader.
pub fn is_windows(e: &BootEntry) -> bool {
    e.label.eq_ignore_ascii_case("Windows Boot Manager")
        || e.detail.to_ascii_lowercase().contains("bootmgfw.efi")
}

impl BootState {
    pub fn windows(&self) -> Option<&BootEntry> {
        self.entries.iter().find(|e| is_windows(e))
    }

    pub fn entry(&self, num: u16) -> Option<&BootEntry> {
        self.entries.iter().find(|e| e.num == num)
    }

    /// Our entry: our label (or one it had before), pointing at our shim.
    pub fn pikko(&self) -> Option<&BootEntry> {
        self.entries.iter().find(|e| {
            (e.label == PIKKO_LABEL || OLD_PIKKO_LABELS.contains(&e.label.as_str()))
                && e.detail
                    .to_ascii_lowercase()
                    .replace('/', "\\")
                    .contains(&PIKKO_LOADER.to_ascii_lowercase())
        })
    }
}

/// True when the entry's device path has the node `HD(<part>,GPT,<guid>,...)` for this
/// partition number and GUID, compared without regard to case. Only the nodes before
/// `File(` count: text inside the file path is not where the entry points.
fn on_partition(e: &BootEntry, part: u32, partuuid: &str) -> bool {
    let want = partuuid.trim().to_ascii_lowercase();
    let path = e.detail.to_ascii_lowercase();
    let nodes = path.split("file(").next().unwrap_or_default();
    !want.is_empty()
        && nodes.split('/').any(|node| {
            let Some(args) = node.trim().strip_prefix("hd(") else {
                return false;
            };
            let mut f = args.split(',');
            f.next().and_then(|n| n.parse::<u32>().ok()) == Some(part)
                && f.next() == Some("gpt")
                && f.next() == Some(want.as_str())
                && f.next().is_some()
        })
}

impl BootState {
    /// Our entry for the ESP, partition `part` with this GUID: ours by `pikko`'s test (label and shim)
    /// and on that partition. An entry of ours for a partition that is gone (a Replace install
    /// writes a new partition table; an install onto another disk) is someone else's as far as
    /// this install goes: it is left alone, and a new entry is made (#623).
    /// The label and shim test is `pikko`'s own, asked of one entry at a time, so it lives in one place.
    pub fn pikko_on(&self, part: u32, partuuid: &str) -> Option<&BootEntry> {
        self.entries.iter().find(|e| {
            on_partition(e, part, partuuid)
                && BootState {
                    entries: vec![(*e).clone()],
                    ..BootState::default()
                }
                .pikko()
                .is_some()
        })
    }
}

/// The partition GUID of partition `part` of `disk` (the ESP), from `sfdisk -J`, which only
/// reads. A firmware entry is ours only if it points at this partition.
pub fn esp_partuuid(r: &dyn Runner, disk: &str, part: u32) -> Result<String, String> {
    let unread = |why: String| {
        efi_err(format!(
            "the EFI system partition's ID could not be read, so its boot entry could not be checked ({why})"
        ))
    };
    let o = r
        .run(&["sfdisk", "-J", disk])
        .map_err(|e| unread(format!("sfdisk could not start: {e}")))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        return Err(unread(err.trim().chars().take(200).collect()));
    }
    let v: serde_json::Value = serde_json::from_slice(&o.stdout)
        .map_err(|_| unread("sfdisk gave no partition table".into()))?;
    let found = v["partitiontable"]["partitions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| {
            p["node"]
                .as_str()
                .and_then(super::split_partition)
                .is_some_and(|(d, n)| d == disk && n == part)
        })
        .and_then(|p| p["uuid"].as_str())
        .map(str::trim)
        .filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    found.map(str::to_string).ok_or_else(|| {
        unread(format!(
            "partition {part} of {disk} has no GPT partition ID"
        ))
    })
}

fn efi_err(msg: impl Into<String>) -> String {
    msg.into()
}

/// `efibootmgr -v`, parsed. A failure says what to tell the person.
pub fn read_state(r: &dyn Runner) -> Result<BootState, String> {
    let o = r
        .run(&["efibootmgr", "-v"])
        .map_err(|e| efi_err(format!("efibootmgr could not start: {e}")))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        let err: String = err.trim().chars().take(200).collect();
        return Err(efi_err(format!(
            "the firmware's boot entries could not be read ({err})"
        )));
    }
    Ok(parse(&String::from_utf8_lossy(&o.stdout)))
}

/// Every entry of `before` is in `after` with the same number, label and
/// device path, and the old entries are still in the same relative order of the
/// boot order. Additions are fine. Our own entry for this ESP (`pikko_on`: our
/// label, our shim and the ESP's partition GUID) may move, but only to the
/// front of the old entries: putting it first again is what installing again is
/// for (#623). Any other entry that is lost from the order or moves still stops
/// the install.
pub fn check_only_additions(
    before: &BootState,
    after: &BootState,
    esp_part: u32,
    esp_partuuid: &str,
) -> Result<(), String> {
    for e in &before.entries {
        match after.entry(e.num) {
            None => {
                return Err(format!(
                    "boot entry {:04X} ({}) is gone from the firmware",
                    e.num, e.label
                ));
            }
            Some(a) if a.label != e.label || a.detail != e.detail => {
                return Err(format!(
                    "boot entry {:04X} ({}) was changed in the firmware",
                    e.num, e.label
                ));
            }
            _ => {}
        }
    }
    let kept: Vec<u16> = after
        .order
        .iter()
        .copied()
        .filter(|n| before.order.contains(n))
        .collect();
    let ours_first = before
        .pikko_on(esp_part, esp_partuuid)
        .map(|e| e.num)
        .filter(|n| before.order.contains(n))
        .map(|n| {
            let mut o = vec![n];
            o.extend(before.order.iter().copied().filter(|x| *x != n));
            o
        });
    if kept != before.order && Some(&kept) != ours_first.as_ref() {
        return Err("the firmware's boot order lost or reordered an old entry".into());
    }
    Ok(())
}

/// Add our entry for this ESP (once) and make it first in the boot order, never
/// touching another entry. An entry of ours for another partition is left as it
/// is. Returns the state before and after.
pub fn register(
    r: &dyn Runner,
    disk: &str,
    part: u32,
    loader: &str,
) -> Result<(BootState, BootState), String> {
    let before = read_state(r)?;
    let guid = esp_partuuid(r, disk, part)?;
    let mut now = before.clone();
    if now.pikko_on(part, &guid).is_none() {
        let part_s = part.to_string();
        let o = r
            .run(&[
                "efibootmgr",
                "--create",
                "--disk",
                disk,
                "--part",
                &part_s,
                "--label",
                PIKKO_LABEL,
                "--loader",
                loader,
            ])
            .map_err(|e| efi_err(format!("efibootmgr could not start: {e}")))?;
        if !o.status.success() {
            let err = String::from_utf8_lossy(&o.stderr);
            let err: String = err.trim().chars().take(200).collect();
            return Err(efi_err(format!(
                "the firmware refused the new boot entry ({err})"
            )));
        }
        now = read_state(r)?;
    }
    let ours = now
        .pikko_on(part, &guid)
        .map(|e| e.num)
        .ok_or_else(|| efi_err("the new boot entry is not in the firmware's list"))?;
    if now.order.first() != Some(&ours) {
        let mut order = vec![ours];
        order.extend(now.order.iter().copied().filter(|n| *n != ours));
        let list = order
            .iter()
            .map(|n| format!("{n:04X}"))
            .collect::<Vec<_>>()
            .join(",");
        let o = r
            .run(&["efibootmgr", "--bootorder", &list])
            .map_err(|e| efi_err(format!("efibootmgr could not start: {e}")))?;
        if !o.status.success() {
            return Err(efi_err("the firmware refused the new boot order"));
        }
        now = read_state(r)?;
    }
    if now.order.first() != Some(&ours) {
        return Err(efi_err("the new boot entry is not first in the boot order"));
    }
    check_only_additions(&before, &now, part, &guid)?;
    Ok((before, now))
}

/// The file on the ESP, found without regard to case (FAT does not care).
pub fn find_ci(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = root.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let hit = std::fs::read_dir(&cur).ok()?.flatten().find(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(part))
        })?;
        cur = hit.path();
    }
    Some(cur)
}

/// What `pikko-install verify-boot` asserts: Windows' loader is still on the
/// ESP and, when the firmware has a Windows entry (or `need_nvram`), it is
/// still listed.
pub fn verify_windows(
    esp: &Path,
    state: Option<&BootState>,
    need_nvram: bool,
) -> Result<(), String> {
    if find_ci(esp, WINDOWS_LOADER).is_none() {
        return Err("Windows' boot file is gone from the EFI system partition".into());
    }
    if need_nvram && state.and_then(BootState::windows).is_none() {
        return Err("the firmware no longer lists Windows Boot Manager".into());
    }
    Ok(())
}

/// What was on the ESP (outside our own folders) before a tool that writes to
/// it ran. `grub-install` on Ubuntu may also drop a fallback copy under
/// `/EFI/BOOT/`; adding files is fine, but a file that was already there is
/// never left changed: small ones (the fallback folder) are put back, and
/// anything else changed or missing stops the install.
pub struct EspGuard {
    files: Vec<(PathBuf, [u8; 32], Option<Vec<u8>>)>,
}

const KEEP_BYTES_UNDER: &str = "EFI/BOOT";
const KEEP_MAX: u64 = 16 << 20;

fn ours(rel: &Path) -> bool {
    let mut it = rel.components();
    let (Some(a), Some(b)) = (it.next(), it.next()) else {
        return false;
    };
    a.as_os_str().eq_ignore_ascii_case("EFI")
        && (b.as_os_str().eq_ignore_ascii_case("pikko")
            || b.as_os_str().eq_ignore_ascii_case("pikko-install"))
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        let rel = p.strip_prefix(base).unwrap_or(&p).to_path_buf();
        if ours(&rel) {
            continue;
        }
        if p.is_dir() {
            walk(&p, base, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

fn hash_of(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}

impl EspGuard {
    pub fn snapshot(esp: &Path) -> std::io::Result<EspGuard> {
        let mut rels = vec![];
        walk(esp, esp, &mut rels)?;
        let mut files = vec![];
        for rel in rels {
            let p = esp.join(&rel);
            let bytes = std::fs::read(&p)?;
            let keep = rel
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with(&KEEP_BYTES_UNDER.to_ascii_lowercase())
                && (bytes.len() as u64) <= KEEP_MAX;
            let h = hash_of(&bytes);
            files.push((rel, h, keep.then_some(bytes)));
        }
        Ok(EspGuard { files })
    }

    /// Compare with the ESP now. Returns the files that were put back.
    pub fn check_and_restore(&self, esp: &Path) -> Result<Vec<PathBuf>, String> {
        let mut restored = vec![];
        for (rel, h, saved) in &self.files {
            let p = esp.join(rel);
            let same = std::fs::read(&p).is_ok_and(|b| hash_of(&b) == *h);
            if same {
                continue;
            }
            match saved {
                Some(bytes) => {
                    if let Some(d) = p.parent() {
                        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&p, bytes).map_err(|e| e.to_string())?;
                    restored.push(rel.clone());
                }
                None => {
                    return Err(format!(
                        "{} on the EFI system partition was changed by the boot loader setup",
                        rel.display()
                    ));
                }
            }
        }
        Ok(restored)
    }
}
