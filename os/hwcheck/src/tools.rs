//! Every program the check starts, as fixed argv. Nothing is built from
//! user or device text except a disk name that passed `safe_disk_name`.

use crate::verdict::{Fix, Sys};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `-b`: sizes in bytes, so the disk can be named as its maker sells it.
pub const LSBLK: &[&str] = &["lsblk", "-J", "-b", "-o", "NAME,TYPE,SIZE,RM,ROTA"];
pub const LSPCI: &[&str] = &["lspci", "-nn"];
pub const LIBINPUT: &[&str] = &["libinput", "list-devices"];
pub const SB_STATE: &[&str] = &["mokutil", "--sb-state"];
pub const FWUPD: &[&str] = &["fwupdmgr", "get-updates", "--json"];
/// Limited to five seconds.
pub const PRINTERS: &[&str] = &["timeout", "5", "avahi-browse", "-t", "-r", "_ipp._tcp"];
/// Sleep and wake, only on request: suspend, wake after ten seconds.
pub const RTCWAKE: &[&str] = &["rtcwake", "-m", "mem", "-s", "10"];

/// `smartctl -H -j /dev/<name>` for a disk name from `lsblk`.
pub fn smartctl(disk: &str) -> Option<Vec<String>> {
    safe_disk_name(disk).then(|| {
        vec![
            "smartctl".into(),
            "-H".into(),
            "-j".into(),
            format!("/dev/{disk}"),
        ]
    })
}

pub fn safe_disk_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 32
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What the installer runs to apply a fix. The only two it knows.
pub fn fix_argv(f: Fix) -> &'static [&'static str] {
    match f {
        Fix::NvidiaDriver => &["ubuntu-drivers", "install"],
        // Task 3 chose `linux-generic`; the newer kernel is its HWE meta-package.
        Fix::NewerKernel => &["apt-get", "install", "-y", "linux-generic-hwe-26.04"],
    }
}

/// No probe program may run longer than this; it is killed and the part says
/// "Couldn't check".
pub const PROBE_LIMIT_SECS: u64 = 8;

/// How long to wait for a program's output once it has exited or been killed.
/// A helper it left behind may still hold the pipe open.
const DRAIN_SECS: u64 = 1;

/// The real machine.
pub struct RealSys;

impl Sys for RealSys {
    fn read(&self, path: &str) -> Option<String> {
        let p = std::path::Path::new(path);
        if p.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(p)
                .ok()?
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            return Some(names.join("\n"));
        }
        std::fs::read_to_string(p).ok()
    }

    fn run(&self, argv: &[&str]) -> Option<String> {
        let (prog, args) = argv.split_first()?;
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        // Sleep and wake takes 10 s plus waking; everything else is quick.
        let name = std::path::Path::new(prog)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let is_rtcwake = name == "rtcwake";
        let limit = if is_rtcwake { 60 } else { PROBE_LIMIT_SECS };
        let start = Instant::now();
        let mut out = child.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            let _ = tx.send(s);
        });
        // A program that had to be killed gave no answer. A nonzero exit is a
        // failure only for rtcwake (the sleep test); other tools such as
        // smartctl report findings through the exit code and still print
        // their answer.
        let ok = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success() || !is_rtcwake,
                Ok(None) if start.elapsed() > Duration::from_secs(limit) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return None,
            }
        };
        let out = rx.recv_timeout(Duration::from_secs(DRAIN_SECS)).ok()?;
        ok.then_some(out)
    }
}
