#![allow(dead_code)]
use pikko_hwcheck::{Part, PartResult, Sys};
use std::collections::BTreeMap;

/// A fixture machine: files and program output keyed by path and joined argv.
#[derive(Default, Clone)]
pub struct Fake {
    files: BTreeMap<String, String>,
    cmds: BTreeMap<String, String>,
}

impl Fake {
    pub fn none() -> Self {
        Self::default()
    }
    pub fn file(mut self, p: &str, t: &str) -> Self {
        self.files.insert(p.into(), t.into());
        self
    }
    pub fn cmd(mut self, argv: &[&str], t: &str) -> Self {
        self.cmds.insert(argv.join(" "), t.into());
        self
    }
    pub fn mem_bytes(self, bytes: u64) -> Self {
        self.file(
            "/proc/meminfo",
            &format!("MemTotal:       {} kB\nMemFree: 1 kB\n", bytes / 1024),
        )
    }

    /// A healthy laptop with Intel graphics.
    pub fn laptop() -> Self {
        Fake::none()
            .file("/proc/cpuinfo", include_str!("../fixtures/cpuinfo.txt"))
            .mem_bytes(16_000_000_000)
            .cmd(
                &["lsblk", "-J", "-b", "-o", "NAME,TYPE,SIZE,RM,ROTA"],
                include_str!("../fixtures/lsblk.json"),
            )
            .cmd(
                &["smartctl", "-H", "-j", "/dev/nvme0n1"],
                r#"{"smart_status":{"passed":true}}"#,
            )
            .file("/sys/class/net", "lo\nwlp2s0\nenp3s0")
            .file("/sys/class/net/wlp2s0/wireless", "")
            .file("/sys/class/bluetooth", "hci0")
            .file(
                "/proc/asound/cards",
                " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n",
            )
            .file("/sys/class/video4linux", "video0\nvideo1")
            .cmd(
                &["libinput", "list-devices"],
                include_str!("../fixtures/libinput.txt"),
            )
            .file(
                "/sys/class/drm",
                "card0\ncard0-eDP-1\ncard0-HDMI-A-1\nversion",
            )
            .file("/sys/class/drm/card0-eDP-1/status", "connected\n")
            .file("/sys/class/drm/card0-HDMI-A-1/status", "disconnected\n")
            .cmd(
                &["lspci", "-nn"],
                include_str!("../fixtures/lspci_intel.txt"),
            )
            .file("/sys/bus/usb/devices", "1-1\nusb1")
            .file("/sys/bus/usb/devices/1-1/idVendor", "8087\n")
            .file("/sys/bus/usb/devices/1-1/idProduct", "0033\n")
            .file(
                "/usr/lib/udev/hwdb.d/60-autosuspend-libfprint-2.hwdb",
                include_str!("../fixtures/libfprint-autosuspend.hwdb"),
            )
            .cmd(&["mokutil", "--sb-state"], "SecureBoot enabled\n")
            .cmd(
                &["fwupdmgr", "get-updates", "--json"],
                r#"{"Devices":[{"Name":"UEFI dbx"}]}"#,
            )
            .cmd(
                &["timeout", "5", "avahi-browse", "-t", "-r", "_ipp._tcp"],
                "= eth0 IPv4 Office Printer _ipp._tcp local\n",
            )
    }
}

impl Sys for Fake {
    fn read(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }
    fn run(&self, argv: &[&str]) -> Option<String> {
        self.cmds.get(&argv.join(" ")).cloned()
    }
}

pub fn part(r: &[PartResult], p: Part) -> &PartResult {
    r.iter()
        .find(|x| x.part == p)
        .unwrap_or_else(|| panic!("no result for {p:?}"))
}
