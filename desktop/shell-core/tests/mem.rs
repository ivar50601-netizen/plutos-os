use std::fs;
use std::path::Path;

use pikko_shell_core::mem::{
    GATE_NAME, Group, MemSummary, ProcMem, gate, mb, parse_gate, parse_smaps_rollup, parse_status,
    read_procs, summarize, to_json, words,
};

fn p(pid: u32, ppid: u32, comm: &str, mb: u64) -> ProcMem {
    ProcMem {
        pid,
        ppid,
        comm: comm.into(),
        pss_kb: mb * 1024,
    }
}

/// A session as `/proc` shows it: WebKit's processes sit below bubblewrap,
/// and the kernel cuts names to 15 bytes.
fn session() -> Vec<ProcMem> {
    vec![
        p(1, 0, "systemd", 10),
        p(100, 1, "labwc", 31),
        p(200, 1, "pikko-shell", 60),
        p(201, 200, "bwrap", 1),
        p(202, 201, "bwrap", 1),
        p(203, 202, "WebKitWebProces", 128),
        p(204, 200, "WebKitNetworkPr", 20),
        p(300, 1, "agentd", 40),
        // A browser's own WebKit processes are not the desktop's.
        p(400, 1, "epiphany", 90),
        p(401, 400, "WebKitWebProces", 150),
        p(402, 400, "WebKitNetworkPr", 30),
    ]
}

#[test]
fn summarize_groups_webkit_children_of_shell_only() {
    let s = summarize(&session(), Some(200));
    assert_eq!(s.kb(Group::Compositor), 31 * 1024);
    assert_eq!(s.kb(Group::Shell), 60 * 1024);
    assert_eq!(
        s.kb(Group::WebPages),
        128 * 1024,
        "a grandchild under bwrap counts"
    );
    assert_eq!(s.kb(Group::WebNetwork), 20 * 1024);
    assert_eq!(s.kb(Group::Assistant), 40 * 1024);
    // systemd + 2 bwrap + epiphany + its two WebKit processes.
    assert_eq!(s.kb(Group::Other), (10 + 2 + 90 + 150 + 30) * 1024);
    assert_eq!(
        s.top_other.first(),
        Some(&("WebKitWebProces".to_string(), 150 * 1024)),
        "another app's web process is someone else's"
    );
}

#[test]
fn summarize_without_a_pid_finds_the_shell_by_name() {
    assert_eq!(
        summarize(&session(), None),
        summarize(&session(), Some(200))
    );
}

#[test]
fn summarize_with_another_pid_leaves_the_named_shell_alone() {
    // Some(pid) names the shell; WebKit under a different pikko-shell is Other.
    let s = summarize(&session(), Some(999));
    assert_eq!(s.kb(Group::WebPages), 0);
    assert_eq!(s.kb(Group::WebNetwork), 0);
}

#[test]
fn pikko_labwc_is_the_compositor_too() {
    let s = summarize(&[p(1, 0, "pikko-labwc", 30), p(2, 0, "labwc", 5)], None);
    assert_eq!(s.kb(Group::Compositor), 35 * 1024);
}

#[test]
fn a_parent_loop_does_not_hang() {
    let procs = [p(5, 6, "WebKitWebProces", 1), p(6, 5, "bwrap", 1)];
    let s = summarize(&procs, Some(200));
    assert_eq!(s.kb(Group::Other), 2 * 1024);
}

#[test]
fn top_other_is_largest_first_and_short() {
    let procs: Vec<ProcMem> = (1..=9)
        .map(|i| p(i, 0, &format!("app{i}"), u64::from(i)))
        .collect();
    let s = summarize(&procs, None);
    let names: Vec<&str> = s.top_other.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["app9", "app8", "app7", "app6", "app5"]);
}

#[test]
fn words_exact_sentence() {
    let s = summarize(&session()[..9], Some(200));
    assert_eq!(
        words(&s),
        "Plutos's desktop is using 239 MB (screen manager 31 MB, desktop 60 MB, pages 128 MB, \
         network 20 MB). The assistant is using 40 MB."
    );
}

#[test]
fn words_names_the_biggest_other_process_over_100_mb() {
    let mut procs = session();
    procs.push(p(500, 1, "firefox", 412));
    let s = summarize(&procs, Some(200));
    assert!(
        words(&s).ends_with(
            "The assistant is using 40 MB. firefox is using the most of everything else (412 MB)."
        ),
        "{}",
        words(&s)
    );
}

#[test]
fn words_stays_quiet_at_100_mb_or_less() {
    let mut procs = session()[..9].to_vec();
    procs.push(p(500, 1, "firefox", 100));
    assert!(words(&summarize(&procs, Some(200))).ends_with("The assistant is using 40 MB."));
}

#[test]
fn megabytes_round_to_the_nearest() {
    assert_eq!(mb(0), 0);
    assert_eq!(mb(511), 0);
    assert_eq!(mb(512), 1);
    assert_eq!(mb(1535), 1);
    assert_eq!(mb(1536), 2);
}

#[test]
fn the_total_is_the_sum_the_sentence_shows() {
    // 4 x 1.5 MB: each part reads 2 MB, so the total reads 8, not 6.
    let procs = [
        ProcMem {
            pid: 1,
            ppid: 0,
            comm: "labwc".into(),
            pss_kb: 1536,
        },
        ProcMem {
            pid: 2,
            ppid: 0,
            comm: "pikko-shell".into(),
            pss_kb: 1536,
        },
        ProcMem {
            pid: 3,
            ppid: 2,
            comm: "WebKitWebProces".into(),
            pss_kb: 1536,
        },
        ProcMem {
            pid: 4,
            ppid: 2,
            comm: "WebKitNetworkPr".into(),
            pss_kb: 1536,
        },
    ];
    let s = summarize(&procs, None);
    assert_eq!(s.desktop_mb(), 8);
    assert!(words(&s).starts_with("Plutos's desktop is using 8 MB (screen manager 2 MB,"));
}

#[test]
fn gate_fails_over_limit() {
    let s = summarize(&session(), Some(200));
    assert_eq!(s.desktop_mb(), 239);
    assert_eq!(gate(&s, 239), Ok(()));
    assert_eq!(gate(&s, 420), Ok(()));
    assert_eq!(
        gate(&s, 238),
        Err("Over the limit: shell + compositor 239 MB > 238 MB".to_string())
    );
}

#[test]
fn gate_fails_when_no_shell_is_running() {
    let s = summarize(&[p(100, 1, "labwc", 31)], None);
    assert_eq!(
        gate(&s, 420),
        Err("No Plutos shell is running, so there is nothing to measure.".to_string())
    );
}

#[test]
fn gate_fails_when_no_compositor_is_running() {
    let s = summarize(&[p(200, 1, "pikko-shell", 60)], None);
    assert_eq!(
        gate(&s, 420),
        Err("No screen manager (labwc) is running, so there is nothing to measure.".to_string())
    );
}

#[test]
fn gate_argument() {
    assert_eq!(GATE_NAME, "shell+compositor");
    assert_eq!(parse_gate("shell+compositor=420"), Ok(420));
    for bad in [
        "shell=420",
        "shell+compositor=",
        "shell+compositor=-1",
        "shell+compositor=4x",
        "420",
    ] {
        assert!(parse_gate(bad).is_err(), "{bad} is refused");
    }
}

#[test]
fn smaps_rollup_pss() {
    let text = "55d0c0000000-7ffd5a7f0000 ---p 00000000 00:00 0                          [rollup]\n\
                Rss:              120000 kB\n\
                Pss:               98765 kB\n\
                Pss_Dirty:         50000 kB\n\
                Pss_Anon:          40000 kB\n";
    assert_eq!(parse_smaps_rollup(text), Some(98765));
    assert_eq!(parse_smaps_rollup("Rss: 1 kB\n"), None);
}

#[test]
fn status_name_ppid_and_uid() {
    let text = "Name:\tWebKitWebProces\nUmask:\t0022\nState:\tS (sleeping)\nTgid:\t203\n\
                Ngid:\t0\nPid:\t203\nPPid:\t202\nTracerPid:\t0\nUid:\t1000\t1000\t1000\t1000\n\
                Gid:\t1000\t1000\t1000\t1000\n";
    assert_eq!(
        parse_status(text),
        Some(("WebKitWebProces".to_string(), 202, 1000))
    );
    assert_eq!(parse_status("Name:\tx\nPPid:\t1\n"), None);
}

fn fake_proc(root: &Path, pid: u32, name: &str, ppid: u32, uid: u32, pss: Option<u64>) {
    let d = root.join(pid.to_string());
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("status"),
        format!("Name:\t{name}\nPPid:\t{ppid}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
    )
    .unwrap();
    if let Some(kb) = pss {
        fs::write(
            d.join("smaps_rollup"),
            format!("Rss: {kb} kB\nPss: {kb} kB\n"),
        )
        .unwrap();
    }
}

#[test]
fn counts_only_this_users_memory_but_keeps_every_parent() {
    let root = std::env::temp_dir().join(format!("pikko-mem-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fake_proc(&root, 10, "pikko-shell", 1, 1000, Some(4096));
    fake_proc(&root, 11, "labwc", 1, 1000, Some(2048));
    // Another user's process: a parent like any other, but its memory isn't ours.
    fake_proc(&root, 12, "Xwayland", 1, 0, Some(9999));
    // Readable status, unreadable smaps_rollup (a setuid bwrap): a parent, 0 kB.
    fake_proc(&root, 13, "bwrap", 10, 1000, None);
    fake_proc(&root, 14, "WebKitWebProces", 13, 1000, Some(8192));
    fs::create_dir_all(root.join("self")).unwrap(); // not a pid
    fs::create_dir_all(root.join("15")).unwrap(); // ended while being read: no status
    fs::write(root.join("meminfo"), "MemTotal: 1 kB\n").unwrap();

    let mut got = read_procs(&root, 1000);
    got.sort_by_key(|p| p.pid);
    fs::remove_dir_all(&root).unwrap();
    let mem = |pid: u32, ppid: u32, comm: &str, pss_kb: u64| ProcMem {
        pid,
        ppid,
        comm: comm.into(),
        pss_kb,
    };
    assert_eq!(
        got,
        vec![
            mem(10, 1, "pikko-shell", 4096),
            mem(11, 1, "labwc", 2048),
            mem(12, 1, "Xwayland", 0),
            mem(13, 10, "bwrap", 0),
            mem(14, 13, "WebKitWebProces", 8192),
        ]
    );
    // The page below the unreadable bwrap is still the shell's.
    let s = summarize(&got, None);
    assert_eq!(s.kb(Group::WebPages), 8192);
    assert_eq!(s.kb(Group::Other), 0);
    assert!(s.top_other.is_empty(), "0 kB processes are never named");
}

#[test]
fn json_has_the_numbers_and_the_sentence() {
    let s: MemSummary = summarize(&session(), Some(200));
    let v: serde_json::Value = serde_json::from_str(&to_json(&s, None)).unwrap();
    assert_eq!(v["desktop_mb"], 239);
    assert_eq!(v["groups_kb"]["compositor"], 31 * 1024);
    assert_eq!(v["groups_kb"]["web_pages"], 128 * 1024);
    assert_eq!(v["groups_mb"]["assistant"], 40);
    assert_eq!(v["top_other"][0]["name"], "WebKitWebProces");
    assert_eq!(v["top_other"][0]["mb"], 150);
    assert_eq!(v["sentence"], words(&s));
    assert!(v.get("system_mb").is_none(), "not measured, not said");
    let with = to_json(&s, Some(2048));
    let v: serde_json::Value = serde_json::from_str(&with).expect("one JSON object");
    assert_eq!(v["system_mb"], 2048);
    assert_eq!(v["desktop_mb"], 239);
}

#[test]
fn browser_group_counts_its_web_processes() {
    // Plutos Browser beside the desktop: its WebKit processes (below bwrap,
    // or straight below it like the network process) are the Browser's, the
    // shell's stay the desktop's, and another browser's stay Other.
    let mut procs = session();
    procs.extend([
        p(600, 1, "pikko-browser", 140),
        p(601, 600, "bwrap", 1),
        p(602, 601, "bwrap", 1),
        p(603, 602, "WebKitWebProces", 210),
        p(604, 601, "bwrap", 1),
        p(605, 604, "WebKitWebProces", 180),
        p(606, 600, "WebKitNetworkPr", 25),
    ]);
    let s = summarize(&procs, Some(200));
    assert_eq!(
        s.kb(Group::Browser),
        (140 + 210 + 180 + 25) * 1024,
        "the browser, its pages and its network"
    );
    assert_eq!(
        s.kb(Group::WebPages),
        128 * 1024,
        "the shell's pages are unchanged"
    );
    assert_eq!(s.kb(Group::WebNetwork), 20 * 1024);
    // The bwraps between are Other, as the shell's are; epiphany's are Other.
    assert_eq!(s.kb(Group::Other), (10 + 2 + 90 + 150 + 30 + 3) * 1024);
    assert_eq!(s.desktop_mb(), 239, "the browser is not the desktop");
    let v: serde_json::Value = serde_json::from_str(&to_json(&s, None)).unwrap();
    assert_eq!(v["groups_kb"]["browser"], 555 * 1024);
    assert_eq!(v["groups_mb"]["browser"], 555);
    assert!(
        words(&s).contains("The assistant is using 40 MB. Plutos Browser is using 555 MB."),
        "{}",
        words(&s)
    );
    // Without a browser the sentence is as before.
    assert!(
        words(&summarize(&session()[..9], Some(200))).ends_with("The assistant is using 40 MB.")
    );
}
