//! `pikko-mem`: how much memory Pikko's desktop uses, in plain words, and the
//! CI memory gate.
//!
//! Memory is PSS (proportional set size, `Pss:` in `/proc/<pid>/smaps_rollup`):
//! a shared library's pages are split between the processes that map them,
//! so the groups add up to what the desktop really costs.
//!
//! Groups, by process name (`/proc/<pid>/status` `Name:`, which the kernel
//! cuts to 15 bytes):
//! - Compositor ("screen manager"): `labwc`, `pikko-labwc`.
//! - Shell ("desktop"): `pikko-shell`.
//! - WebPages / WebNetwork ("pages" / "network"): `WebKitWebProcess` /
//!   `WebKitNetworkProcess` whose ancestor is the shell (WebKit starts them
//!   below bubblewrap, so not always as direct children). Another app's
//!   WebKit processes are Other.
//! - Assistant: `agentd`.
//! - Browser ("Plutos Browser"): `pikko-browser`, and `WebKitWebProcess` /
//!   `WebKitNetworkProcess` whose ancestor is `pikko-browser`.
//! - Other: everything else the user runs.
//!
//! Figures are kept in kB and shown in MB rounded to the nearest. The desktop
//! total is the sum of its four rounded parts, so the sentence adds up, and
//! the gate compares that same total.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde_json::json;

/// One process of the user's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcMem {
    pub pid: u32,
    pub ppid: u32,
    pub comm: String,
    pub pss_kb: u64,
}

/// Where a process's memory is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Compositor,
    Shell,
    WebPages,
    WebNetwork,
    Assistant,
    Browser,
    Other,
}

impl Group {
    pub const ALL: [Group; 7] = [
        Group::Compositor,
        Group::Shell,
        Group::WebPages,
        Group::WebNetwork,
        Group::Assistant,
        Group::Browser,
        Group::Other,
    ];

    /// The group's name in `pikko-mem --json`.
    pub fn key(self) -> &'static str {
        match self {
            Group::Compositor => "compositor",
            Group::Shell => "shell",
            Group::WebPages => "web_pages",
            Group::WebNetwork => "web_network",
            Group::Assistant => "assistant",
            Group::Browser => "browser",
            Group::Other => "other",
        }
    }
}

/// PSS in kB by group (every group present, 0 if empty), and the largest
/// Other processes, largest first (at most [`TOP_OTHER`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemSummary {
    pub by_group: BTreeMap<Group, u64>,
    pub top_other: Vec<(String, u64)>,
}

/// How many Other processes [`MemSummary::top_other`] keeps.
pub const TOP_OTHER: usize = 5;

/// An Other process above this (kB) is named in the sentence.
const NAME_OTHER_ABOVE_KB: u64 = 100 * 1024;

/// The one gate `pikko-mem --gate` knows: `shell+compositor=<MB>`.
pub const GATE_NAME: &str = "shell+compositor";

/// The whole-system gate: `system=<MB>`.
pub const SYSTEM_GATE_NAME: &str = "system";

/// The kernel keeps 15 bytes of a process name.
const WEB_PROCESS: &str = "WebKitWebProces";
const NETWORK_PROCESS: &str = "WebKitNetworkPr";
const SHELL: &str = "pikko-shell";
const BROWSER: &str = "pikko-browser";

/// kB to MB, rounded to the nearest.
pub fn mb(kb: u64) -> u64 {
    kb.saturating_add(512) / 1024
}

impl MemSummary {
    /// The group's PSS in kB.
    pub fn kb(&self, g: Group) -> u64 {
        self.by_group.get(&g).copied().unwrap_or(0)
    }

    /// The group's PSS in MB, rounded.
    pub fn mb(&self, g: Group) -> u64 {
        mb(self.kb(g))
    }

    /// Shell + compositor: the screen manager, the desktop, its pages and its
    /// network process, in MB (the sum of the rounded parts).
    pub fn desktop_mb(&self) -> u64 {
        [
            Group::Compositor,
            Group::Shell,
            Group::WebPages,
            Group::WebNetwork,
        ]
        .into_iter()
        .map(|g| self.mb(g))
        .sum()
    }
}

/// Sorts processes into groups. `shell_pid` names the shell whose WebKit
/// processes are the desktop's; without it, every process named
/// `pikko-shell` counts as a shell.
pub fn summarize(procs: &[ProcMem], shell_pid: Option<u32>) -> MemSummary {
    let parent: HashMap<u32, u32> = procs.iter().map(|p| (p.pid, p.ppid)).collect();
    let shells: HashSet<u32> = match shell_pid {
        Some(s) => HashSet::from([s]),
        None => procs
            .iter()
            .filter(|p| p.comm == SHELL)
            .map(|p| p.pid)
            .collect(),
    };
    let browsers: HashSet<u32> = procs
        .iter()
        .filter(|p| p.comm == BROWSER)
        .map(|p| p.pid)
        .collect();
    // Walks up the parents, at most as many steps as there are processes
    // (a loop in made-up data ends there).
    let under = |pid: u32, tops: &HashSet<u32>| {
        let mut cur = parent.get(&pid).copied();
        for _ in 0..procs.len() {
            match cur {
                Some(p) if p != 0 => {
                    if tops.contains(&p) {
                        return true;
                    }
                    cur = parent.get(&p).copied();
                }
                _ => return false,
            }
        }
        false
    };
    let under_shell = |pid: u32| under(pid, &shells);
    let under_browser = |pid: u32| under(pid, &browsers);

    let mut by_group: BTreeMap<Group, u64> = Group::ALL.iter().map(|&g| (g, 0)).collect();
    let mut other: Vec<(String, u64)> = Vec::new();
    for p in procs {
        let g = match p.comm.as_str() {
            "labwc" | "pikko-labwc" => Group::Compositor,
            SHELL if shell_pid.is_none_or(|s| s == p.pid) => Group::Shell,
            "agentd" => Group::Assistant,
            BROWSER => Group::Browser,
            c if c.starts_with(WEB_PROCESS) && under_shell(p.pid) => Group::WebPages,
            c if c.starts_with(NETWORK_PROCESS) && under_shell(p.pid) => Group::WebNetwork,
            c if (c.starts_with(WEB_PROCESS) || c.starts_with(NETWORK_PROCESS))
                && under_browser(p.pid) =>
            {
                Group::Browser
            }
            _ => Group::Other,
        };
        *by_group.entry(g).or_insert(0) += p.pss_kb;
        if g == Group::Other && p.pss_kb > 0 {
            other.push((p.comm.clone(), p.pss_kb));
        }
    }
    other.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    other.truncate(TOP_OTHER);
    MemSummary {
        by_group,
        top_other: other,
    }
}

/// The summary in plain words.
pub fn words(s: &MemSummary) -> String {
    let mut out = format!(
        "Plutos's desktop is using {} MB (screen manager {} MB, desktop {} MB, pages {} MB, \
         network {} MB). The assistant is using {} MB.",
        s.desktop_mb(),
        s.mb(Group::Compositor),
        s.mb(Group::Shell),
        s.mb(Group::WebPages),
        s.mb(Group::WebNetwork),
        s.mb(Group::Assistant),
    );
    if s.kb(Group::Browser) > 0 {
        out.push_str(&format!(
            " Plutos Browser is using {} MB.",
            s.mb(Group::Browser)
        ));
    }
    if let Some((name, kb)) = s.top_other.first()
        && *kb > NAME_OTHER_ABOVE_KB
    {
        out.push_str(&format!(
            " {name} is using the most of everything else ({} MB).",
            mb(*kb)
        ));
    }
    out
}

/// `shell+compositor=<MB>` to the limit in MB.
pub fn parse_gate(arg: &str) -> Result<u64, String> {
    let bad = || format!("--gate takes {GATE_NAME}=<MB>, not {arg:?}");
    let (name, limit) = arg.split_once('=').ok_or_else(bad)?;
    if name != GATE_NAME || limit.is_empty() || !limit.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    limit.parse().map_err(|_| bad())
}

/// A gate asked for on the command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateSpec {
    /// `shell+compositor=<MB>`.
    Desktop(u64),
    /// `system=<MB>`.
    System(u64),
}

/// `shell+compositor=<MB>` or `system=<MB>`.
pub fn parse_gate_spec(arg: &str) -> Result<GateSpec, String> {
    if let Some(limit) = arg.strip_prefix("system=") {
        if limit.is_empty() || !limit.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("--gate takes {SYSTEM_GATE_NAME}=<MB>, not {arg:?}"));
        }
        return limit
            .parse()
            .map(GateSpec::System)
            .map_err(|_| format!("--gate takes {SYSTEM_GATE_NAME}=<MB>, not {arg:?}"));
    }
    parse_gate(arg).map(GateSpec::Desktop).map_err(|_| {
        format!("--gate takes {GATE_NAME}=<MB> or {SYSTEM_GATE_NAME}=<MB>, not {arg:?}")
    })
}

/// Memory in use across the whole machine, in MB: `MemTotal - MemAvailable`
/// from `/proc/meminfo` (the kernel's own view, which leaves out cache it can
/// give back). `None` when either line is missing or unreadable, never 0, so
/// a gate cannot pass on nothing.
pub fn system_used_mb(meminfo: &str) -> Option<u64> {
    let field = |k: &str| -> Option<u64> {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    Some(mb(total.saturating_sub(available)))
}

/// Whole system at or under `limit_mb`. `used_mb` is `None` when meminfo
/// could not be read, which fails (a gate must not pass on nothing).
pub fn gate_system(used_mb: Option<u64>, limit_mb: u64) -> Result<(), String> {
    let Some(x) = used_mb else {
        return Err(
            "Could not read the system's memory use, so there is nothing to measure.".into(),
        );
    };
    if x > limit_mb {
        return Err(format!(
            "Over the limit: whole system {x} MB > {limit_mb} MB"
        ));
    }
    Ok(())
}

/// Shell + compositor at or under `limit_mb`. With no shell or no compositor
/// running there is nothing to measure, and that fails too (a gate must not
/// pass on nothing).
pub fn gate(s: &MemSummary, limit_mb: u64) -> Result<(), String> {
    if s.kb(Group::Shell) == 0 {
        return Err("No Plutos shell is running, so there is nothing to measure.".into());
    }
    if s.kb(Group::Compositor) == 0 {
        return Err("No screen manager (labwc) is running, so there is nothing to measure.".into());
    }
    let x = s.desktop_mb();
    if x > limit_mb {
        return Err(format!(
            "Over the limit: shell + compositor {x} MB > {limit_mb} MB"
        ));
    }
    Ok(())
}

/// `Pss:` of `/proc/<pid>/smaps_rollup`, in kB.
pub fn parse_smaps_rollup(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("Pss:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
}

/// `Name:`, `PPid:` and the real uid (`Uid:`, first field) of
/// `/proc/<pid>/status`.
pub fn parse_status(text: &str) -> Option<(String, u32, u32)> {
    let field = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .map(|v| v.trim_start_matches([' ', '\t']))
    };
    let name = field("Name:")?.to_string();
    let ppid = field("PPid:")?.trim().parse().ok()?;
    let uid = field("Uid:")?.split_whitespace().next()?.parse().ok()?;
    Some((name, ppid, uid))
}

/// Every process under `proc_root` (normally `/proc`) whose `status` can be
/// read, so the parent chain is whole: a WebKit process below a setuid
/// bwrap (whose `smaps_rollup` this user may not read) is still the shell's.
/// Only `uid`'s readable memory counts: another user's process, or one whose
/// `smaps_rollup` can't be read, is listed with `pss_kb: 0`. Processes that
/// end while being read are left out.
pub fn read_procs(proc_root: &Path, uid: u32) -> Vec<ProcMem> {
    let Ok(dir) = fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let path = entry.path();
        let Some((comm, ppid, owner)) = fs::read_to_string(path.join("status"))
            .ok()
            .as_deref()
            .and_then(parse_status)
        else {
            continue;
        };
        let pss_kb = if owner == uid {
            fs::read_to_string(path.join("smaps_rollup"))
                .ok()
                .as_deref()
                .and_then(parse_smaps_rollup)
                .unwrap_or(0)
        } else {
            0
        };
        out.push(ProcMem {
            pid,
            ppid,
            comm,
            pss_kb,
        });
    }
    out
}

/// `pikko-mem --json`. `system_mb`, the whole system's use, is there only when
/// it was measured (`--gate system=<MB>`).
pub fn to_json(s: &MemSummary, system_mb: Option<u64>) -> String {
    let groups_kb: serde_json::Map<String, serde_json::Value> = Group::ALL
        .iter()
        .map(|&g| (g.key().to_string(), json!(s.kb(g))))
        .collect();
    let groups_mb: serde_json::Map<String, serde_json::Value> = Group::ALL
        .iter()
        .map(|&g| (g.key().to_string(), json!(s.mb(g))))
        .collect();
    let top: Vec<serde_json::Value> = s
        .top_other
        .iter()
        .map(|(name, kb)| json!({ "name": name, "kb": kb, "mb": mb(*kb) }))
        .collect();
    let mut out = json!({
        "desktop_mb": s.desktop_mb(),
        "groups_kb": groups_kb,
        "groups_mb": groups_mb,
        "top_other": top,
        "sentence": words(s),
    });
    if let Some(mb) = system_mb {
        out["system_mb"] = json!(mb);
    }
    out.to_string()
}
