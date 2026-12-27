mod common;
use common::{Fake, part};
use pikko_hwcheck::{Fix, Part, Verdict, check, results_text};

#[test]
fn eight_gb_boundary() {
    let r = check(&Fake::laptop().mem_bytes(7_900_000_000));
    let m = part(&r, Part::Memory);
    assert_eq!(m.verdict, Verdict::WontWorkYet);
    assert!(m.words.contains("8 GB"), "{}", m.words);
    let r = check(&Fake::laptop().mem_bytes(8_000_000_000));
    assert_eq!(part(&r, Part::Memory).verdict, Verdict::Works);
}

/// `/proc/meminfo` as the kernel writes it: `MemTotal` in KiB, a little
/// under the sticker size because the firmware and kernel keep a share.
fn mem_kib(kib: u64) -> Fake {
    Fake::laptop().file(
        "/proc/meminfo",
        &format!("MemTotal:       {kib} kB\nMemFree: 1 kB\n"),
    )
}

#[test]
fn memory_reads_as_the_size_on_the_sticker() {
    // MemTotal values from machines sold as 8, 16 and 32 GB.
    for (kib, sticker) in [
        (7_990_000, "8 GB"),
        (8_046_000, "8 GB"),
        (16_223_000, "16 GB"),
        (16_340_000, "16 GB"),
        (32_648_000, "32 GB"),
        (32_852_000, "32 GB"),
    ] {
        let r = check(&mem_kib(kib));
        let m = part(&r, Part::Memory);
        assert_eq!(m.verdict, Verdict::Works, "{kib}");
        assert_eq!(m.words, format!("{sticker} of memory. Plenty."), "{kib}");
    }
}

#[test]
fn too_little_memory_names_the_size_on_the_sticker() {
    // A 4 GB machine.
    let r = check(&mem_kib(3_920_000));
    let m = part(&r, Part::Memory);
    assert_eq!(m.verdict, Verdict::WontWorkYet);
    assert_eq!(
        m.words,
        "This computer has 4 GB of memory. Plutos OS needs at least 8 GB."
    );
}

#[test]
fn just_under_the_limit_never_reads_as_8_gb() {
    // 7.3 GiB is under the 8 000 000 000-byte limit but rounds up to 8:
    // "has 8 GB ... needs at least 8 GB" would make no sense.
    let r = check(&mem_kib(7_650_000));
    let m = part(&r, Part::Memory);
    assert_eq!(m.verdict, Verdict::WontWorkYet);
    assert_eq!(
        m.words,
        "This computer has a little less than 8 GB of memory. Plutos OS needs at least 8 GB."
    );
}

#[test]
fn nvidia_gpu_is_works_after_fix() {
    let s = Fake::laptop().cmd(&["lspci", "-nn"], include_str!("fixtures/lspci_nvidia.txt"));
    let r = check(&s);
    assert_eq!(
        part(&r, Part::Graphics).verdict,
        Verdict::WorksAfterFix(Fix::NvidiaDriver)
    );
    let r = check(&Fake::laptop());
    assert_eq!(part(&r, Part::Graphics).verdict, Verdict::Works);
}

#[test]
fn no_wifi_device_wont_work_yet_in_plain_words() {
    let s = Fake::laptop().file("/sys/class/net", "lo\nenp3s0").cmd(
        &["lspci", "-nn"],
        "00:02.0 VGA compatible controller [0300]: Intel Corporation Iris Xe [8086:46a8]\n",
    );
    let r = check(&s);
    let w = part(&r, Part::Wifi);
    assert_eq!(w.verdict, Verdict::WontWorkYet);
    assert!(w.words.contains("Wi-Fi"), "{}", w.words);
    // A Wi-Fi chip is there but nothing drives it: a newer kernel may fix it.
    let s = Fake::laptop().file("/sys/class/net", "lo\nenp3s0").cmd(
        &["lspci", "-nn"],
        include_str!("fixtures/lspci_wifi_no_driver.txt"),
    );
    let r = check(&s);
    assert_eq!(
        part(&r, Part::Wifi).verdict,
        Verdict::WorksAfterFix(Fix::NewerKernel)
    );
}

#[test]
fn secure_boot_off_is_reported_not_failed() {
    let s = Fake::laptop().cmd(&["mokutil", "--sb-state"], "SecureBoot disabled\n");
    let r = check(&s);
    let sb = part(&r, Part::SecureBoot);
    assert_eq!(sb.verdict, Verdict::Works);
    assert!(sb.words.to_lowercase().contains("off"), "{}", sb.words);
    let r = check(&Fake::laptop());
    assert!(
        part(&r, Part::SecureBoot)
            .words
            .to_lowercase()
            .contains("on")
    );
}

#[test]
fn every_part_has_a_result_even_when_probes_fail() {
    let r = check(&Fake::none());
    assert_eq!(r.len(), 15);
    for p in Part::ALL {
        let x = part(&r, p);
        assert!(x.words.contains("Couldn't check"), "{p:?}: {}", x.words);
    }
}

#[test]
fn healthy_laptop_has_fifteen_results_in_order() {
    let r = check(&Fake::laptop());
    let parts: Vec<Part> = r.iter().map(|x| x.part).collect();
    assert_eq!(parts, Part::ALL.to_vec());
    assert_eq!(part(&r, Part::Cpu).verdict, Verdict::Works);
    assert_eq!(part(&r, Part::Storage).verdict, Verdict::Works);
    assert_eq!(part(&r, Part::Touchpad).verdict, Verdict::Works);
    assert_eq!(part(&r, Part::Displays).verdict, Verdict::Works);
    assert_eq!(part(&r, Part::NetworkPrinters).verdict, Verdict::Works);
}

#[test]
fn results_text_has_no_jargon_list_words() {
    let machines = [
        Fake::laptop(),
        Fake::none(),
        Fake::laptop()
            .cmd(&["lspci", "-nn"], include_str!("fixtures/lspci_nvidia.txt"))
            .mem_bytes(4_000_000_000),
        Fake::laptop().cmd(&["mokutil", "--sb-state"], "SecureBoot disabled\n"),
    ];
    for m in machines {
        let t = results_text(&check(&m)).to_lowercase();
        for bad in [
            "gpt",
            "esp",
            "luks",
            "subvolume",
            "initramfs",
            "grub",
            "fsck",
            "kernel",
            "uefi",
        ] {
            let hit = t.split(|c: char| !c.is_alphanumeric()).any(|w| w == bad);
            assert!(!hit, "jargon {bad:?} in:\n{t}");
        }
        assert!(t.contains("memory"));
    }
}

#[test]
fn crate_has_no_network_dependency() {
    let manifest = include_str!("../Cargo.toml");
    let lock = include_str!("../../Cargo.lock");
    let banned = [
        "reqwest",
        "hyper",
        "ureq",
        "curl",
        "isahc",
        "surf",
        "attohttpc",
        "tungstenite",
    ];
    for b in banned {
        assert!(!manifest.contains(b), "{b} in Cargo.toml");
    }
    // Walk the lock file from this crate through every dependency.
    let mut pkgs: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for block in lock.split("[[package]]") {
        let mut name = None;
        let mut deps = vec![];
        let mut in_deps = false;
        for l in block.lines() {
            if let Some(n) = l.strip_prefix("name = \"") {
                name = Some(n.trim_end_matches('"').to_string());
            } else if l.starts_with("dependencies = [") {
                in_deps = true;
            } else if in_deps {
                if l.starts_with(']') {
                    in_deps = false;
                } else {
                    let d = l.trim().trim_matches(|c| c == '"' || c == ',');
                    deps.push(d.split(' ').next().unwrap().to_string());
                }
            }
        }
        if let Some(n) = name {
            pkgs.insert(n, deps);
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec!["pikko-hwcheck".to_string()];
    while let Some(p) = todo.pop() {
        if !seen.insert(p.clone()) {
            continue;
        }
        todo.extend(pkgs.get(&p).cloned().unwrap_or_default());
    }
    assert!(seen.contains("serde"), "lock walk found nothing: {seen:?}");
    for b in banned {
        assert!(!seen.contains(b), "network crate {b} reachable");
    }
}

#[test]
fn fixes_are_the_two_the_installer_applies() {
    use pikko_hwcheck::tools::fix_argv;
    assert_eq!(fix_argv(Fix::NvidiaDriver), ["ubuntu-drivers", "install"]);
    assert!(fix_argv(Fix::NewerKernel).contains(&"linux-generic-hwe-26.04"));
}
