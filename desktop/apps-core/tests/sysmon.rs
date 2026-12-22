use pikko_apps_core::sysmon::*;
use std::time::Duration;

const PROC_STAT: &str = "\
cpu  100 0 50 800 50 0 0 0 0 0
cpu0 25 0 12 200 13 0 0 0 0 0
cpu1 25 0 13 200 12 0 0 0 0 0
cpu2 25 0 12 200 13 0 0 0 0 0
cpu3 25 0 13 200 12 0 0 0 0 0
intr 12345
ctxt 678
";

#[test]
fn reads_cgroup_files() {
    let stat = "usage_usec 1500000\nuser_usec 1000000\nsystem_usec 500000\n";
    assert_eq!(cpu_usec(stat), Some(1_500_000));
    assert_eq!(cpu_usec("user_usec 5\n"), None);
    assert_eq!(cpu_usec("usage_usec lots\n"), None);
    assert_eq!(memory_bytes("52428800\n"), Some(52_428_800));
    assert_eq!(memory_bytes(""), None);
    let io = "8:0 rbytes=1000 wbytes=200 rios=3 wios=1 dbytes=0 dios=0\n\
              259:0 rbytes=24 wbytes=6 rios=1 wios=1 dbytes=0 dios=0\n";
    assert_eq!(io_bytes(io), (1024, 206));
    assert_eq!(io_bytes(""), (0, 0));
    assert_eq!(io_bytes("8:0 rios=3 wbytes=x\n"), (0, 0));
}

#[test]
fn reads_proc_stat_and_meminfo() {
    let cpu = proc_stat(PROC_STAT).unwrap();
    assert_eq!(
        cpu,
        Cpu {
            busy: 150,
            total: 1000,
            cores: 4
        }
    );
    assert_eq!(proc_stat("cpu 1 2\n"), None);
    assert_eq!(proc_stat("intr 1\n"), None);
    assert_eq!(proc_stat("cpu 1 0 1 8\n").unwrap().cores, 1);

    let mem = meminfo("MemTotal:  8000000 kB\nMemFree:  1000000 kB\nMemAvailable:  3000000 kB\n")
        .unwrap();
    assert_eq!(mem.total, 8_000_000 * 1024);
    assert_eq!(mem.used(), 5_000_000 * 1024);
    assert_eq!(meminfo("MemTotal: 8000000 kB\n"), None);
}

fn unit(name: &str, cpu_usec: u64, memory: u64, read: u64, written: u64) -> UnitReading {
    UnitReading {
        unit: name.into(),
        cpu_usec,
        memory,
        read,
        written,
    }
}

fn reading(secs: u64, busy: u64, total: u64, units: Vec<UnitReading>) -> Reading {
    Reading {
        at: Duration::from_secs(secs),
        cpu: Cpu {
            busy,
            total,
            cores: 4,
        },
        memory: Memory {
            total: 8 << 30,
            available: 6 << 30,
        },
        units,
    }
}

fn app_of(unit: &str) -> Option<String> {
    let id = unit.strip_prefix("app-pikko-")?.split(['@', '-']).next()?;
    Some(format!("{id}.desktop"))
}

#[test]
fn the_first_reading_has_memory_but_no_rates() {
    let mut m = Monitor::new();
    let v = m.push(
        reading(
            10,
            100,
            1000,
            vec![unit(
                "app-pikko-notes@00000001.service",
                5_000_000,
                300,
                9,
                9,
            )],
        ),
        app_of,
    );
    assert_eq!(v.apps.len(), 1);
    assert_eq!(v.apps[0].memory, 300);
    assert_eq!(v.apps[0].cpu_percent, 0.0);
    assert_eq!(v.apps[0].disk_per_sec, 0);
    assert_eq!(v.cpu_percent, 0.0);
    assert!(v.history.is_empty());
}

#[test]
fn an_apps_units_add_up_and_the_rest_is_background() {
    let mut m = Monitor::new();
    let units = |n: u64| {
        vec![
            unit(
                "app-pikko-firefox@0000000a.service",
                n * 1_000_000,
                500,
                0,
                0,
            ),
            unit(
                "app-pikko-firefox-12345678.scope",
                n * 1_000_000,
                200,
                n * 1000,
                0,
            ),
            unit("app-pikko-notes@00000001.service", 0, 100, 0, 0),
            unit("pipewire.service", n * 200_000, 50, 0, 0),
            unit("wireplumber.service", 0, 30, 0, 0),
        ]
    };
    m.push(reading(0, 0, 0, units(0)), app_of);
    let v = m.push(reading(2, 600, 1000, units(2)), app_of);

    // Firefox: 4 s of processor in 2 s on 4 cores is half the computer.
    let ff = &v.apps[0];
    assert_eq!(ff.app.as_deref(), Some("firefox.desktop"));
    assert_eq!(ff.units, 2);
    assert!((ff.cpu_percent - 50.0).abs() < 1e-9, "{}", ff.cpu_percent);
    assert_eq!(ff.memory, 700);
    assert_eq!(ff.disk_per_sec, 1000);
    assert_eq!(v.apps[1].app.as_deref(), Some("notes.desktop"));

    assert_eq!(v.background.app, None);
    assert_eq!(v.background.units, 2);
    assert_eq!(v.background.memory, 80);
    assert!((v.background.cpu_percent - 5.0).abs() < 1e-9);

    assert!((v.cpu_percent - 60.0).abs() < 1e-9);
    assert_eq!(v.history.len(), 1);
    assert_eq!(v.history[0].memory_used, 2 << 30);
}

#[test]
fn a_new_or_restarted_unit_waits_for_its_next_reading() {
    let mut m = Monitor::new();
    m.push(
        reading(
            0,
            0,
            100,
            vec![unit(
                "app-pikko-music@00000001.service",
                9_000_000,
                10,
                5000,
                5000,
            )],
        ),
        app_of,
    );
    let v = m.push(
        reading(
            1,
            10,
            200,
            vec![
                unit("app-pikko-music@00000001.service", 1_000, 10, 0, 0),
                unit("app-pikko-photos@00000002.service", 7_000_000, 20, 0, 0),
            ],
        ),
        app_of,
    );
    for a in &v.apps {
        assert_eq!(a.cpu_percent, 0.0, "{:?}", a.app);
        assert_eq!(a.disk_per_sec, 0, "{:?}", a.app);
    }
    let v = m.push(
        reading(
            2,
            20,
            300,
            vec![
                unit("app-pikko-music@00000001.service", 401_000, 10, 0, 0),
                unit("app-pikko-photos@00000002.service", 7_800_000, 20, 0, 0),
            ],
        ),
        app_of,
    );
    assert_eq!(v.apps[0].app.as_deref(), Some("photos.desktop"));
    assert!((v.apps[0].cpu_percent - 20.0).abs() < 1e-9);
    assert!((v.apps[1].cpu_percent - 10.0).abs() < 1e-9);
}

#[test]
fn busiest_first_then_by_memory_then_by_name() {
    let mut m = Monitor::new();
    let units = |n: u64| {
        vec![
            unit("app-pikko-b@00000001.service", 0, 100, 0, 0),
            unit("app-pikko-a@00000001.service", 0, 100, 0, 0),
            unit("app-pikko-c@00000001.service", 0, 900, 0, 0),
            unit("app-pikko-d@00000001.service", n, 1, 0, 0),
        ]
    };
    m.push(reading(0, 0, 0, units(0)), app_of);
    let v = m.push(reading(1, 0, 100, units(1000)), app_of);
    let order: Vec<_> = v.apps.iter().map(|a| a.app.clone().unwrap()).collect();
    assert_eq!(order, ["d.desktop", "c.desktop", "a.desktop", "b.desktop"]);
}

#[test]
fn shares_are_capped_and_odd_readings_do_not_panic() {
    let mut m = Monitor::new();
    m.push(
        reading(
            5,
            0,
            100,
            vec![unit("app-pikko-x@00000001.service", 0, 1, 0, 0)],
        ),
        app_of,
    );
    // More processor time than the computer has, as a clock jump can give.
    let v = m.push(
        reading(
            6,
            500,
            50,
            vec![unit("app-pikko-x@00000001.service", 60_000_000, 1, 0, 0)],
        ),
        app_of,
    );
    assert_eq!(v.apps[0].cpu_percent, 100.0);
    assert_eq!(v.cpu_percent, 0.0);
    // The same moment again, then an earlier one: no rates, no panic.
    let v = m.push(
        reading(
            6,
            500,
            50,
            vec![unit("app-pikko-x@00000001.service", 60_000_000, 1, 0, 0)],
        ),
        app_of,
    );
    assert_eq!(v.apps[0].cpu_percent, 0.0);
    let v = m.push(reading(3, 0, 0, vec![]), app_of);
    assert!(v.apps.is_empty());
    assert_eq!(v.background.units, 0);
}

#[test]
fn the_history_keeps_five_minutes() {
    let mut m = Monitor::new();
    let mut last = View::default();
    for s in (0..=600).step_by(2) {
        last = m.push(reading(s, s, s * 4, vec![]), app_of);
    }
    let first = last.history.first().unwrap().at;
    let end = last.history.last().unwrap().at;
    assert_eq!(end, Duration::from_secs(600));
    assert_eq!(first, Duration::from_secs(300));
    assert_eq!(last.history.len(), 151);
    assert!(
        last.history
            .iter()
            .all(|p| (p.cpu_percent - 25.0).abs() < 1e-9)
    );
}
