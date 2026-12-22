//! System monitor: what each app uses (processor, memory, disk) and the
//! computer's totals over the last few minutes. Parsing and sums only: the
//! host reads each app unit's cgroup files and `/proc/stat` and
//! `/proc/meminfo`, and says which app a unit belongs to.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;

/// How far back the totals go.
pub const HISTORY: Duration = Duration::from_secs(5 * 60);

/// `usage_usec` from a cgroup's `cpu.stat`.
pub fn cpu_usec(cpu_stat: &str) -> Option<u64> {
    field(cpu_stat.lines(), "usage_usec")
}

/// A cgroup's `memory.current`.
pub fn memory_bytes(memory_current: &str) -> Option<u64> {
    memory_current.trim().parse().ok()
}

/// Bytes read and written, summed over the devices of a cgroup's `io.stat`.
pub fn io_bytes(io_stat: &str) -> (u64, u64) {
    let (mut read, mut written) = (0u64, 0u64);
    for line in io_stat.lines() {
        let words = line.split_whitespace().skip(1);
        read = read.saturating_add(field(words.clone(), "rbytes").unwrap_or(0));
        written = written.saturating_add(field(words, "wbytes").unwrap_or(0));
    }
    (read, written)
}

fn field<'a>(mut words: impl Iterator<Item = &'a str>, key: &str) -> Option<u64> {
    words.find_map(|w| {
        let w = w.trim();
        let rest = w.strip_prefix(key)?;
        rest.strip_prefix(['=', ' '])?.trim().parse().ok()
    })
}

/// The whole processor, from `/proc/stat`: time busy and in all, in ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cpu {
    pub busy: u64,
    pub total: u64,
    pub cores: u32,
}

/// The `cpu` line of `/proc/stat`, and how many `cpuN` lines follow it.
pub fn proc_stat(text: &str) -> Option<Cpu> {
    let mut cpu = None;
    let mut cores = 0;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("cpu") => {
                let n: Vec<u64> = words
                    .take(8)
                    .map(|w| w.parse().ok())
                    .collect::<Option<_>>()?;
                if n.len() < 4 {
                    return None;
                }
                let total: u64 = n.iter().sum();
                let idle = n[3] + n.get(4).copied().unwrap_or(0);
                cpu = Some((total - idle, total));
            }
            Some(w)
                if w.strip_prefix("cpu")
                    .is_some_and(|d| d.parse::<u32>().is_ok()) =>
            {
                cores += 1
            }
            _ => {}
        }
    }
    let (busy, total) = cpu?;
    Some(Cpu {
        busy,
        total,
        cores: cores.max(1),
    })
}

/// The computer's memory, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
}

impl Memory {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
}

/// `MemTotal` and `MemAvailable` from `/proc/meminfo`.
pub fn meminfo(text: &str) -> Option<Memory> {
    let kb = |key: &str| {
        text.lines().find_map(|l| {
            let rest = l.strip_prefix(key)?.strip_prefix(':')?;
            let n: u64 = rest.split_whitespace().next()?.parse().ok()?;
            n.checked_mul(1024)
        })
    };
    Some(Memory {
        total: kb("MemTotal")?,
        available: kb("MemAvailable")?,
    })
}

/// One systemd unit's counters at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitReading {
    pub unit: String,
    pub cpu_usec: u64,
    pub memory: u64,
    pub read: u64,
    pub written: u64,
}

/// Everything read at one moment. `at` is monotonic time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    pub at: Duration,
    pub cpu: Cpu,
    pub memory: Memory,
    pub units: Vec<UnitReading>,
}

/// What an app, or the background, uses now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Use {
    /// The app's desktop id; `None` for the background.
    pub app: Option<String>,
    pub units: usize,
    /// Share of the whole processor, 0 to 100.
    pub cpu_percent: f64,
    pub memory: u64,
    /// Bytes read and written a second.
    pub disk_per_sec: u64,
}

/// The computer's totals at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub at: Duration,
    pub cpu_percent: f64,
    pub memory_used: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    /// Busiest first.
    pub apps: Vec<Use>,
    pub background: Use,
    pub cpu_percent: f64,
    pub memory: Memory,
    /// Oldest first, at most [`HISTORY`] long.
    pub history: Vec<Point>,
}

/// Keeps the last reading and the history, and turns each new reading into
/// a [`View`].
#[derive(Debug, Default)]
pub struct Monitor {
    last: Option<Reading>,
    history: VecDeque<Point>,
}

impl Monitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes a new reading. `app_of` gives a unit's app, or `None` for the
    /// background. Rates need an earlier reading: the first one, and any unit
    /// that is new or restarted since, show 0 until the next.
    pub fn push(&mut self, now: Reading, app_of: impl Fn(&str) -> Option<String>) -> View {
        let last = self.last.take().filter(|l| l.at < now.at);
        let elapsed = last.as_ref().map_or(Duration::ZERO, |l| now.at - l.at);
        let before: HashMap<&str, &UnitReading> = last
            .as_ref()
            .map(|l| l.units.iter().map(|u| (u.unit.as_str(), u)).collect())
            .unwrap_or_default();

        let mut groups: BTreeMap<Option<String>, Use> = BTreeMap::new();
        for u in &now.units {
            let app = app_of(&u.unit);
            let g = groups.entry(app.clone()).or_insert_with(|| Use {
                app,
                ..Use::default()
            });
            g.units += 1;
            g.memory = g.memory.saturating_add(u.memory);
            let Some(b) = before.get(u.unit.as_str()) else {
                continue;
            };
            if elapsed.is_zero() || u.cpu_usec < b.cpu_usec {
                continue;
            }
            let cores = now.cpu.cores.max(1) as f64;
            let cpu = (u.cpu_usec - b.cpu_usec) as f64 / (elapsed.as_micros() as f64 * cores);
            g.cpu_percent += cpu * 100.0;
            let disk =
                (u.read.saturating_sub(b.read)).saturating_add(u.written.saturating_sub(b.written));
            g.disk_per_sec = g
                .disk_per_sec
                .saturating_add((disk as f64 / elapsed.as_secs_f64()) as u64);
        }
        for g in groups.values_mut() {
            g.cpu_percent = g.cpu_percent.min(100.0);
        }
        let background = groups.remove(&None).unwrap_or_default();
        let mut apps: Vec<Use> = groups.into_values().collect();
        apps.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then(b.memory.cmp(&a.memory))
        });

        let cpu_percent = match &last {
            Some(l) if now.cpu.total > l.cpu.total && now.cpu.busy >= l.cpu.busy => {
                let busy = (now.cpu.busy - l.cpu.busy) as f64;
                (busy / (now.cpu.total - l.cpu.total) as f64 * 100.0).min(100.0)
            }
            _ => 0.0,
        };
        if last.is_some() {
            self.history.push_back(Point {
                at: now.at,
                cpu_percent,
                memory_used: now.memory.used(),
            });
        }
        while self
            .history
            .front()
            .is_some_and(|p| now.at.saturating_sub(p.at) > HISTORY)
        {
            self.history.pop_front();
        }

        let view = View {
            apps,
            background,
            cpu_percent,
            memory: now.memory,
            history: self.history.iter().copied().collect(),
        };
        self.last = Some(now);
        view
    }
}
