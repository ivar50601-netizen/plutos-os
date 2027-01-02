//! One probe per part. Each reads the machine through `Sys` and answers in
//! plain words. A probe that cannot look says "Couldn't check", never a pass.

use crate::tools;
use crate::verdict::{Fix, Part, PartResult, Sys, Verdict};
use serde_json::Value;

/// 8 GB, in bytes (decimal, as on the box). A machine sold as 8 GB reports
/// a little more than this once the hardware's own share is counted.
const MIN_MEMORY_BYTES: u64 = 8_000_000_000;

/// The libfprint package's udev id list (found with `dpkg -L libfprint-2-2`).
const FPRINT_IDS: &str = "/usr/lib/udev/hwdb.d/60-autosuspend-libfprint-2.hwdb";

/// Every part except sleep and wake is looked at; sleep and wake says it
/// runs only when asked.
pub fn check(s: &dyn Sys) -> Vec<PartResult> {
    let mut v = base(s);
    v.insert(10, sleep_not_asked());
    v
}

/// What sleep and wake says when the person has not asked for the test.
pub fn sleep_not_asked() -> PartResult {
    PartResult::new(
        Part::SleepWake,
        Verdict::WontWorkYet,
        "Couldn't check yet. Sleep and wake is tested only when you ask, because the computer goes to sleep for a few seconds.",
    )
}

/// Looks at one part. Sleep and wake really sleeps, so call it for that part
/// only when the person asked, and not while other probes run.
pub fn probe(s: &dyn Sys, part: Part) -> PartResult {
    match part {
        Part::Cpu => cpu(s),
        Part::Memory => memory(s),
        Part::Storage => storage(s),
        Part::Wifi => wifi(s),
        Part::Bluetooth => bluetooth(s),
        Part::Sound => sound(s),
        Part::Camera => camera(s),
        Part::Touchpad => touchpad(s),
        Part::Displays => displays(s),
        Part::Graphics => graphics(s),
        Part::SleepWake => sleep_wake(s),
        Part::Fingerprint => fingerprint(s),
        Part::NetworkPrinters => printers(s),
        Part::SecureBoot => secure_boot(s),
        Part::FirmwareUpdates => firmware(s),
    }
}

/// As `check`, and also puts the computer to sleep for ten seconds.
pub fn check_with_sleep(s: &dyn Sys) -> Vec<PartResult> {
    let mut v = base(s);
    v.insert(10, sleep_wake(s));
    v
}

/// The fourteen parts that need no sleep, in `Part::ALL` order minus SleepWake.
fn base(s: &dyn Sys) -> Vec<PartResult> {
    vec![
        cpu(s),
        memory(s),
        storage(s),
        wifi(s),
        bluetooth(s),
        sound(s),
        camera(s),
        touchpad(s),
        displays(s),
        graphics(s),
        fingerprint(s),
        printers(s),
        secure_boot(s),
        firmware(s),
    ]
}

fn ok(p: Part, w: impl Into<String>) -> PartResult {
    PartResult::new(p, Verdict::Works, w)
}
fn no(p: Part, w: impl Into<String>) -> PartResult {
    PartResult::new(p, Verdict::WontWorkYet, w)
}

fn dir_entries(s: &dyn Sys, path: &str) -> Option<Vec<String>> {
    s.read(path).map(|t| {
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    })
}

fn cpu(s: &dyn Sys) -> PartResult {
    let Some(t) = s.read("/proc/cpuinfo") else {
        return PartResult::unknown(Part::Cpu);
    };
    let cores = t.lines().filter(|l| l.starts_with("processor")).count();
    let name = t
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, n)| n.trim().to_string())
        .unwrap_or_else(|| "this processor".into());
    let is_64 = t
        .lines()
        .find(|l| l.starts_with("flags"))
        .map(|l| l.split_whitespace().any(|f| f == "lm"))
        .unwrap_or(false);
    if cores == 0 {
        PartResult::unknown(Part::Cpu)
    } else if is_64 {
        ok(
            Part::Cpu,
            format!("{name}, {cores} processing units. Works."),
        )
    } else {
        no(
            Part::Cpu,
            "This is an older 32-bit processor. Plutos OS needs a 64-bit one.",
        )
    }
}

fn memory(s: &dyn Sys) -> PartResult {
    let kb = s.read("/proc/meminfo").and_then(|t| {
        t.lines()
            .find(|l| l.starts_with("MemTotal:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<u64>().ok())
    });
    let Some(kb) = kb else {
        return PartResult::unknown(Part::Memory);
    };
    let bytes = kb.saturating_mul(1024);
    let gb = sticker_gb(kb);
    if bytes >= MIN_MEMORY_BYTES {
        ok(Part::Memory, format!("{gb} GB of memory. Plenty."))
    } else if gb >= 8 {
        // Under the limit, but it would round to "8 GB", the size it needs.
        no(
            Part::Memory,
            "This computer has a little less than 8 GB of memory. Plutos OS needs at least 8 GB.",
        )
    } else {
        no(
            Part::Memory,
            format!("This computer has {gb} GB of memory. Plutos OS needs at least 8 GB."),
        )
    }
}

/// Memory as it is sold: `MemTotal` is a little under the real size (the
/// firmware and kernel keep a share), and sellers count memory in binary
/// gigabytes, so round KiB up to the next whole GiB. 15.4 GiB reads 16.
fn sticker_gb(kib: u64) -> u64 {
    kib.div_ceil(1 << 20)
}

fn storage(s: &dyn Sys) -> PartResult {
    let Some(j) = s
        .run(tools::LSBLK)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return PartResult::unknown(Part::Storage);
    };
    let disks: Vec<&Value> = j["blockdevices"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|d| d["type"] == "disk" && d["rm"] != true)
                .collect()
        })
        .unwrap_or_default();
    let Some(d) = disks.first() else {
        return no(Part::Storage, "No disk found inside this computer.");
    };
    let name = d["name"].as_str().unwrap_or("");
    // "The 512 GB disk" / "512 GB disk" when the size is known.
    let (the, lead) = match disk_bytes(&d["size"]).map(sold_size) {
        Some(size) => (format!("The {size} disk"), format!("{size} disk")),
        None => ("The disk".to_string(), "A disk".to_string()),
    };
    let health = tools::smartctl(name)
        .and_then(|a| s.run(&a.iter().map(String::as_str).collect::<Vec<_>>()))
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["smart_status"]["passed"].as_bool());
    match health {
        Some(false) => no(
            Part::Storage,
            format!("{the} says it is failing. Back up your files before you do anything else."),
        ),
        Some(true) => ok(
            Part::Storage,
            format!("{lead}, and it reports being healthy."),
        ),
        None => ok(
            Part::Storage,
            format!("{lead}. Its health couldn't be read."),
        ),
    }
}

/// The disk size from `lsblk -b`: a number, or on older `lsblk` a string of
/// digits. Anything else (or zero) is not a size.
fn disk_bytes(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|t| t.parse().ok()))
        .filter(|&b| b > 0)
}

/// A disk size as its maker sells it: decimal gigabytes, whole, under a
/// terabyte ("512 GB"); decimal terabytes with up to two decimals above
/// ("1 TB", "1.92 TB").
fn sold_size(bytes: u64) -> String {
    let gb = (bytes as f64 / 1e9).round() as u64;
    if gb < 1000 {
        return format!("{gb} GB");
    }
    let tb = format!("{:.2}", bytes as f64 / 1e12);
    let tb = tb.trim_end_matches('0').trim_end_matches('.');
    format!("{tb} TB")
}

fn pci_lines<'a>(t: &'a str, class: &str) -> Vec<&'a str> {
    t.lines().filter(|l| l.contains(class)).collect()
}

fn wifi(s: &dyn Sys) -> PartResult {
    let Some(nets) = dir_entries(s, "/sys/class/net") else {
        return PartResult::unknown(Part::Wifi);
    };
    let has = nets
        .iter()
        .any(|n| s.read(&format!("/sys/class/net/{n}/wireless")).is_some());
    if has {
        return ok(Part::Wifi, "Wi-Fi found.");
    }
    let chip = s
        .run(tools::LSPCI)
        .map(|t| !pci_lines(&t, "[0280]").is_empty())
        .unwrap_or(false);
    if chip {
        PartResult::new(
            Part::Wifi,
            Verdict::WorksAfterFix(Fix::NewerKernel),
            "There is a Wi-Fi chip, but it needs newer system software. Plutos OS can fetch it while installing, if you connect with a cable.",
        )
    } else {
        no(Part::Wifi, "No Wi-Fi found. A cable still works.")
    }
}

/// The rfkill switches of one kind ("bluetooth", "wlan"): (soft-blocked, hard-blocked) for each.
fn rfkill(s: &dyn Sys, kind: &str) -> Vec<(bool, bool)> {
    let on = |p: String| s.read(&p).is_some_and(|t| t.trim() == "1");
    dir_entries(s, "/sys/class/rfkill")
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            s.read(&format!("/sys/class/rfkill/{r}/type"))
                .is_some_and(|t| t.trim() == kind)
        })
        .map(|r| {
            (
                on(format!("/sys/class/rfkill/{r}/soft")),
                on(format!("/sys/class/rfkill/{r}/hard")),
            )
        })
        .collect()
}

/// A USB Bluetooth controller (interface class e0, subclass 01, protocol 01): how Intel,
/// Realtek, MediaTek and Qualcomm laptop cards show their Bluetooth half.
fn usb_bluetooth_chip(s: &dyn Sys) -> bool {
    let f = |d: &str, k: &str| {
        s.read(&format!("/sys/bus/usb/devices/{d}/{k}"))
            .map(|t| t.trim().to_ascii_lowercase())
    };
    dir_entries(s, "/sys/bus/usb/devices")
        .unwrap_or_default()
        .iter()
        .filter(|d| d.contains(':'))
        .any(|d| {
            f(d, "bInterfaceClass").as_deref() == Some("e0")
                && f(d, "bInterfaceSubClass").as_deref() == Some("01")
                && f(d, "bInterfaceProtocol").as_deref() == Some("01")
        })
}

fn bluetooth(s: &dyn Sys) -> PartResult {
    // /sys/class/bluetooth only exists once the Bluetooth driver is loaded, and the kernel loads
    // it only for Bluetooth hardware: a missing folder is "none", not "couldn't check".
    let adapters = dir_entries(s, "/sys/class/bluetooth");
    if adapters.is_none() && dir_entries(s, "/sys/bus/usb/devices").is_none() {
        // Nothing of the device tree can be read: that is "couldn't check".
        return PartResult::unknown(Part::Bluetooth);
    }
    let adapters = adapters.unwrap_or_default();
    let switches = rfkill(s, "bluetooth");
    if !adapters.is_empty() {
        if switches.iter().any(|&(_, hard)| hard) {
            return ok(
                Part::Bluetooth,
                "Bluetooth found. It's switched off by a key or switch on the computer (often the airplane key).",
            );
        }
        if !switches.is_empty() && switches.iter().all(|&(soft, _)| soft) {
            return ok(
                Part::Bluetooth,
                "Bluetooth found. It's turned off now; you can turn it on in Settings.",
            );
        }
        return ok(Part::Bluetooth, "Bluetooth found.");
    }
    if usb_bluetooth_chip(s) || !switches.is_empty() {
        return PartResult::new(
            Part::Bluetooth,
            Verdict::WorksAfterFix(Fix::NewerKernel),
            "There is a Bluetooth chip, but it isn't starting. It may need newer system software, which Plutos OS can fetch while installing.",
        );
    }
    no(Part::Bluetooth, "No Bluetooth found.")
}

fn sound(s: &dyn Sys) -> PartResult {
    match s.read("/proc/asound/cards") {
        None => PartResult::unknown(Part::Sound),
        Some(t) if t.trim().is_empty() || t.contains("no soundcards") => {
            no(Part::Sound, "No sound found.")
        }
        Some(_) => ok(Part::Sound, "Sound found."),
    }
}

fn camera(s: &dyn Sys) -> PartResult {
    match dir_entries(s, "/sys/class/video4linux") {
        None => PartResult::unknown(Part::Camera),
        Some(v) if v.is_empty() => no(Part::Camera, "No camera found."),
        Some(_) => ok(Part::Camera, "Camera found."),
    }
}

fn touchpad(s: &dyn Sys) -> PartResult {
    let Some(t) = s.run(tools::LIBINPUT) else {
        return PartResult::unknown(Part::Touchpad);
    };
    let found = t.lines().any(|l| {
        let l = l.to_lowercase();
        (l.starts_with("device:") && l.contains("touchpad"))
            || (l.starts_with("tap-to-click:") && !l.contains("n/a"))
    });
    if found {
        ok(Part::Touchpad, "Touchpad found.")
    } else {
        no(Part::Touchpad, "No touchpad found. A mouse works.")
    }
}

fn displays(s: &dyn Sys) -> PartResult {
    let Some(entries) = dir_entries(s, "/sys/class/drm") else {
        return PartResult::unknown(Part::Displays);
    };
    let connected = entries
        .iter()
        .filter(|e| e.contains('-'))
        .filter(|e| {
            s.read(&format!("/sys/class/drm/{e}/status"))
                .is_some_and(|t| t.trim() == "connected")
        })
        .count();
    match connected {
        0 => no(Part::Displays, "No screen found."),
        1 => ok(Part::Displays, "1 screen found."),
        n => ok(Part::Displays, format!("{n} screens found.")),
    }
}

fn graphics(s: &dyn Sys) -> PartResult {
    let Some(t) = s.run(tools::LSPCI) else {
        return PartResult::unknown(Part::Graphics);
    };
    let cards: Vec<&str> = t
        .lines()
        .filter(|l| ["[0300]", "[0302]", "[0380]"].iter().any(|c| l.contains(c)))
        .collect();
    if cards.is_empty() {
        return PartResult::unknown(Part::Graphics);
    }
    if cards.iter().any(|l| l.contains("[10de:")) {
        PartResult::new(
            Part::Graphics,
            Verdict::WorksAfterFix(Fix::NvidiaDriver),
            "NVIDIA graphics. It works as it is, and runs best with NVIDIA's own driver, which Plutos OS can add while installing.",
        )
    } else {
        ok(Part::Graphics, "Graphics found. Works.")
    }
}

fn sleep_wake(s: &dyn Sys) -> PartResult {
    match s.run(tools::RTCWAKE) {
        Some(_) => ok(
            Part::SleepWake,
            "The computer went to sleep and woke up again.",
        ),
        None => no(
            Part::SleepWake,
            "The computer couldn't go to sleep and wake up again.",
        ),
    }
}

/// `(vendor, product)` pairs from the libfprint list: lines `usb:v06CBp009A*`.
fn fprint_ids(list: &str) -> Vec<(String, String)> {
    list.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("usb:v")?;
            let (v, rest) = rest.split_once('p')?;
            let p = rest.trim_end_matches('*');
            (v.len() == 4 && p.len() == 4).then(|| (v.to_lowercase(), p.to_lowercase()))
        })
        .collect()
}

fn fingerprint(s: &dyn Sys) -> PartResult {
    let Some(rules) = s.read(FPRINT_IDS) else {
        return PartResult::unknown(Part::Fingerprint);
    };
    let Some(devs) = dir_entries(s, "/sys/bus/usb/devices") else {
        return PartResult::unknown(Part::Fingerprint);
    };
    let known = fprint_ids(&rules);
    if known.is_empty() {
        return PartResult::unknown(Part::Fingerprint);
    }
    let attached: Vec<(String, String)> = devs
        .iter()
        .filter_map(|d| {
            let v = s.read(&format!("/sys/bus/usb/devices/{d}/idVendor"))?;
            let p = s.read(&format!("/sys/bus/usb/devices/{d}/idProduct"))?;
            Some((v.trim().to_lowercase(), p.trim().to_lowercase()))
        })
        .collect();
    if attached.iter().any(|a| known.contains(a)) {
        ok(
            Part::Fingerprint,
            "Fingerprint reader found, and it is supported.",
        )
    } else {
        no(Part::Fingerprint, "No supported fingerprint reader found.")
    }
}

fn printers(s: &dyn Sys) -> PartResult {
    let Some(t) = s.run(tools::PRINTERS) else {
        return PartResult::unknown(Part::NetworkPrinters);
    };
    let n = t.lines().filter(|l| l.starts_with('=')).count();
    match n {
        0 => no(Part::NetworkPrinters, "No printers found on your network."),
        1 => ok(Part::NetworkPrinters, "1 printer found on your network."),
        n => ok(
            Part::NetworkPrinters,
            format!("{n} printers found on your network."),
        ),
    }
}

fn secure_boot(s: &dyn Sys) -> PartResult {
    let Some(t) = s.run(tools::SB_STATE) else {
        return PartResult::unknown(Part::SecureBoot);
    };
    let t = t.to_lowercase();
    if t.contains("enabled") {
        ok(
            Part::SecureBoot,
            "Secure Boot is on. Plutos OS works with it on.",
        )
    } else if t.contains("disabled") {
        ok(
            Part::SecureBoot,
            "Secure Boot is off. Plutos OS works either way. You can turn it on in the computer's settings for extra safety.",
        )
    } else {
        ok(Part::SecureBoot, "This computer doesn't use Secure Boot.")
    }
}

fn firmware(s: &dyn Sys) -> PartResult {
    let Some(t) = s.run(tools::FWUPD) else {
        return PartResult::unknown(Part::FirmwareUpdates);
    };
    let n = serde_json::from_str::<Value>(&t)
        .ok()
        .and_then(|v| v["Devices"].as_array().map(Vec::len))
        .unwrap_or(0);
    match n {
        0 => ok(Part::FirmwareUpdates, "Nothing to update."),
        1 => ok(
            Part::FirmwareUpdates,
            "1 update is available. Plutos OS offers it once you are installed and plugged in.",
        ),
        n => ok(
            Part::FirmwareUpdates,
            format!(
                "{n} updates are available. Plutos OS offers them once you are installed and plugged in."
            ),
        ),
    }
}

pub(crate) fn verdict_label(v: Verdict) -> &'static str {
    match v {
        Verdict::Works => "Works",
        Verdict::WorksAfterFix(_) => "Works after a fix",
        Verdict::WontWorkYet => "Won't work yet",
    }
}

/// Plain text for "Save results".
pub fn results_text(r: &[PartResult]) -> String {
    let mut out = String::from("Plutos OS hardware check\n\n");
    for x in r {
        out.push_str(&format!(
            "{}: {}\n  {}\n",
            x.part.label(),
            verdict_label(x.verdict),
            x.words
        ));
    }
    out.push_str("\nThese results stayed on this computer.\n");
    out
}
