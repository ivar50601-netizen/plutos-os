//! The system monitor's backend. On each `MonitorView` it reads every unit
//! of the person's systemd manager (`user@<uid>.service` in the cgroup tree:
//! `cpu.stat`, `memory.current`, `io.stat`) and `/proc/stat` and
//! `/proc/meminfo`; `pikko_apps_core::sysmon` does the sums. A unit is an
//! app's when the shell named it so ([`forcequit::unit_app_id`]), the same
//! rule Force quit uses; everything else is the background.
//!
//! Nothing is quit here: `MonitorForceQuit` opens the menu bar's Force quit
//! dialog (`Shell1.ForceQuit`), which asks first.
//!
//! `MonitorCore` has no toolkit in it, so its tests need no display.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use async_trait::async_trait;
use gtk4::gio;
use gtk4::prelude::*;
use pikko_app_bridge::{AppCall, AppId, MonitorApp, MonitorPoint, MonitorViewReply};
use pikko_apps_core::sysmon::{self, Monitor, Reading, UnitReading, Use};
use pikko_shell_core::forcequit::{self, MAX_NAME};
use pikko_shell_core::menubar::plain_text;
use serde_json::Value;

use crate::backend::{AppBackend, AppCtx};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
/// How deep under the manager units are looked for (slices in slices).
const MAX_DEPTH: usize = 4;
const BACKGROUND: &str = "Background";
const CANT_READ: &str = "I can't see what apps are using on this computer.";
const CANT_OPEN: &str = "I couldn't open Force quit. Try Ctrl+Alt+Esc.";

/// The cgroup folder of the systemd manager this process runs under, from
/// the text of `/proc/self/cgroup` (`0::/user.slice/…/user@1000.service/…`).
pub fn manager_cgroup(self_cgroup: &str) -> Option<PathBuf> {
    let path = self_cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let mut out = PathBuf::from(CGROUP_ROOT);
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if part == ".." || part == "." {
            return None;
        }
        out.push(part);
        if part.starts_with("user@") && part.ends_with(".service") {
            return Some(out);
        }
    }
    None
}

/// Every unit folder (`*.service`, `*.scope`) under `root`, through slices.
pub fn unit_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if name.ends_with(".service") || name.ends_with(".scope") {
            out.push((name, e.path()));
        } else if name.ends_with(".slice") && depth < MAX_DEPTH {
            walk(&e.path(), depth + 1, out);
        }
    }
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// One unit's counters; `None` when it has no `cpu.stat` (gone meanwhile).
pub fn read_unit(name: &str, dir: &Path) -> Option<UnitReading> {
    let cpu_usec = sysmon::cpu_usec(&read(&dir.join("cpu.stat"))?)?;
    let memory = read(&dir.join("memory.current"))
        .and_then(|t| sysmon::memory_bytes(&t))
        .unwrap_or(0);
    let (read_b, written) = read(&dir.join("io.stat"))
        .map(|t| sysmon::io_bytes(&t))
        .unwrap_or((0, 0));
    Some(UnitReading {
        unit: name.to_owned(),
        cpu_usec,
        memory,
        read: read_b,
        written,
    })
}

/// An app's name from its desktop id.
type NameOf = Box<dyn Fn(&str) -> Option<String>>;

pub struct MonitorCore {
    manager: Option<PathBuf>,
    proc: PathBuf,
    started: Instant,
    monitor: RefCell<Monitor>,
    names: RefCell<HashMap<String, String>>,
    name_of: NameOf,
}

impl MonitorCore {
    /// `manager`: the systemd manager's cgroup folder; `proc`: where `stat`
    /// and `meminfo` are; `name_of`: an app's name from its desktop id.
    pub fn new(
        manager: Option<PathBuf>,
        proc: PathBuf,
        name_of: impl Fn(&str) -> Option<String> + 'static,
    ) -> Self {
        MonitorCore {
            manager,
            proc,
            started: Instant::now(),
            monitor: RefCell::new(Monitor::new()),
            names: RefCell::new(HashMap::new()),
            name_of: Box::new(name_of),
        }
    }

    fn reading(&self) -> Result<Reading, String> {
        let cpu = read(&self.proc.join("stat"))
            .as_deref()
            .and_then(sysmon::proc_stat)
            .ok_or(CANT_READ)?;
        let memory = read(&self.proc.join("meminfo"))
            .as_deref()
            .and_then(sysmon::meminfo)
            .ok_or(CANT_READ)?;
        let manager = self.manager.as_deref().ok_or(CANT_READ)?;
        let units = unit_dirs(manager)
            .iter()
            .filter_map(|(name, dir)| read_unit(name, dir))
            .collect();
        Ok(Reading {
            at: self.started.elapsed(),
            cpu,
            memory,
            units,
        })
    }

    /// An app's name: its launcher's, plain, at most [`MAX_NAME`] characters;
    /// the id when it has none. Kept, as names don't change while running.
    fn name(&self, id: &str) -> String {
        if let Some(n) = self.names.borrow().get(id) {
            return n.clone();
        }
        let name = (self.name_of)(id)
            .map(|n| plain_text(&n, MAX_NAME))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.strip_suffix(".desktop").unwrap_or(id).to_owned());
        self.names.borrow_mut().insert(id.to_owned(), name.clone());
        name
    }

    fn row(&self, u: &Use) -> MonitorApp {
        MonitorApp {
            id: u.app.clone(),
            name: match &u.app {
                Some(id) => self.name(id),
                None => BACKGROUND.to_owned(),
            },
            cpu: u.cpu_percent,
            memory: u.memory,
            disk: u.disk_per_sec,
        }
    }

    pub fn view(&self) -> Result<MonitorViewReply, String> {
        let reading = self.reading()?;
        let v = self
            .monitor
            .borrow_mut()
            .push(reading, forcequit::unit_app_id);
        Ok(MonitorViewReply {
            apps: v.apps.iter().map(|u| self.row(u)).collect(),
            background: self.row(&v.background),
            now: MonitorPoint {
                cpu: v.cpu_percent,
                memory: v.memory.used(),
            },
            memory_total: v.memory.total,
            history: v
                .history
                .iter()
                .map(|p| MonitorPoint {
                    cpu: p.cpu_percent,
                    memory: p.memory_used,
                })
                .collect(),
        })
    }
}

/// The installed app `desktop_id`'s name, if the launcher shows it.
fn launcher_name(desktop_id: &str) -> Option<String> {
    gio::AppInfo::all()
        .into_iter()
        .find(|a| a.should_show() && a.id().is_some_and(|id| id == desktop_id))
        .map(|a| a.name().to_string())
}

pub struct SystemMonitor {
    core: MonitorCore,
}

impl SystemMonitor {
    pub fn new() -> Self {
        // The app tests' rig has no user manager: they point at a made-up tree.
        let test_tree = if cfg!(feature = "test-hooks") {
            std::env::var_os("PIKKO_TEST_MONITOR_CGROUP").map(PathBuf::from)
        } else {
            None
        };
        let manager = test_tree
            .or_else(|| read(Path::new("/proc/self/cgroup")).and_then(|t| manager_cgroup(&t)));
        SystemMonitor {
            core: MonitorCore::new(manager, PathBuf::from("/proc"), launcher_name),
        }
    }
}

async fn open_force_quit() -> Result<(), String> {
    let conn = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|_| CANT_OPEN.to_owned())?;
    conn.call_future(
        Some(pikko_shell_core::shellctl::BUS_NAME),
        pikko_shell_core::shellctl::PATH,
        pikko_shell_core::shellctl::INTERFACE,
        "ForceQuit",
        None,
        None,
        gio::DBusCallFlags::NONE,
        5000,
    )
    .await
    .map(|_| ())
    .map_err(|_| CANT_OPEN.to_owned())
}

#[async_trait(?Send)]
impl AppBackend for SystemMonitor {
    fn app(&self) -> AppId {
        AppId::Monitor
    }

    async fn handle(&self, call: AppCall, _ctx: &AppCtx) -> Result<Value, String> {
        match call {
            AppCall::MonitorView => self
                .core
                .view()
                .map(|v| serde_json::to_value(v).unwrap_or(Value::Null)),
            AppCall::MonitorForceQuit => open_force_quit().await.map(|()| Value::Null),
            _ => Err("That isn't something the system monitor does.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_manager_from_its_own_cgroup() {
        let line = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-org.pikkoos.Monitor@0a1b2c3d.service\n";
        assert_eq!(
            manager_cgroup(line),
            Some(PathBuf::from(
                "/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service"
            ))
        );
        assert_eq!(manager_cgroup("0::/system.slice/foo.service\n"), None);
        assert_eq!(manager_cgroup("0::/user.slice/../user@1.service\n"), None);
        assert_eq!(manager_cgroup("1:name=systemd:/x\n"), None);
    }

    fn unit(root: &Path, rel: &str, usec: u64, mem: Option<u64>, io: Option<&str>) {
        let d = root.join(rel);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("cpu.stat"),
            format!("usage_usec {usec}\nuser_usec 0\n"),
        )
        .unwrap();
        if let Some(m) = mem {
            fs::write(d.join("memory.current"), format!("{m}\n")).unwrap();
        }
        if let Some(io) = io {
            fs::write(d.join("io.stat"), io).unwrap();
        }
    }

    fn proc_files(dir: &Path, busy: u64, idle: u64) {
        fs::write(
            dir.join("stat"),
            format!("cpu  {busy} 0 0 {idle} 0 0 0 0 0 0\ncpu0 0 0 0 0\ncpu1 0 0 0 0\n"),
        )
        .unwrap();
        fs::write(
            dir.join("meminfo"),
            "MemTotal: 8000000 kB\nMemAvailable: 6000000 kB\n",
        )
        .unwrap();
    }

    #[test]
    fn reads_units_through_slices_and_names_apps() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("user@1000.service");
        let proc = t.path().join("proc");
        fs::create_dir_all(&proc).unwrap();
        let fx = "app.slice/app-pikko-firefox@0000000a.service";
        unit(&root, fx, 0, Some(500), Some("8:0 rbytes=0 wbytes=0\n"));
        unit(
            &root,
            "app.slice/app-pikko-org.pikkoos.Notes-12345678.scope",
            0,
            Some(100),
            None,
        );
        unit(&root, "session.slice/pipewire.service", 0, Some(50), None);
        unit(&root, "init.scope", 0, None, None);
        // A folder that isn't a unit, and a unit gone before its cpu.stat.
        fs::create_dir_all(root.join("app.slice/notes")).unwrap();
        fs::create_dir_all(root.join("app.slice/gone.service")).unwrap();
        proc_files(&proc, 0, 0);

        let core = MonitorCore::new(Some(root.clone()), proc.clone(), |id| {
            (id == "firefox.desktop").then(|| "Firefox\u{202E} Web".to_owned())
        });
        let v = core.view().unwrap();
        assert_eq!(v.apps.len(), 2);
        assert_eq!(v.background.name, BACKGROUND);
        assert_eq!(v.background.memory, 50);
        assert_eq!(v.memory_total, 8_000_000 * 1024);
        assert!(v.history.is_empty());

        unit(
            &root,
            fx,
            4_000_000,
            Some(500),
            Some("8:0 rbytes=6000 wbytes=2000\n"),
        );
        proc_files(&proc, 50, 50);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let v = core.view().unwrap();
        let ff = &v.apps[0];
        assert_eq!(ff.id.as_deref(), Some("firefox.desktop"));
        assert!(!ff.name.contains('\u{202E}'), "{}", ff.name);
        assert!(ff.cpu > 0.0 && ff.cpu <= 100.0);
        assert!(ff.disk > 0);
        // No launcher name: the id stands in.
        assert_eq!(v.apps[1].name, "org.pikkoos.Notes");
        assert_eq!(v.now.cpu, 50.0);
        assert_eq!(v.history.len(), 1);
    }

    #[test]
    fn says_so_when_nothing_can_be_read() {
        let t = tempfile::tempdir().unwrap();
        let core = MonitorCore::new(None, t.path().to_path_buf(), |_| None);
        assert_eq!(core.view().unwrap_err(), CANT_READ);
        proc_files(t.path(), 1, 1);
        assert_eq!(core.view().unwrap_err(), CANT_READ);
    }
}
