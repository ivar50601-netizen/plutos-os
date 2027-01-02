//! A program that leaves many connections open must not make agentd spin.

use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// agentd's CPU time so far, in seconds, from `ps`.
fn cpu_seconds(pid: u32) -> f64 {
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    parse_cpu_time(String::from_utf8_lossy(&out.stdout).trim())
}

/// `[[dd-]hh:]mm:ss[.ss]`, as `ps` prints it.
fn parse_cpu_time(text: &str) -> f64 {
    let (days, rest) = text
        .split_once('-')
        .map_or((0.0, text), |(d, r)| (d.parse::<f64>().unwrap_or(0.0), r));
    days * 86_400.0
        + rest.split(':').fold(0.0, |acc, part| {
            acc * 60.0 + part.parse::<f64>().unwrap_or(0.0)
        })
}

#[test]
fn cpu_time_text_is_read_in_both_layouts() {
    assert_eq!(parse_cpu_time("0:03.50"), 3.5);
    assert_eq!(parse_cpu_time("00:00:07"), 7.0);
    assert_eq!(parse_cpu_time("1-02:03:04"), 86_400.0 + 7_384.0);
}

#[test]
fn running_out_of_open_files_does_not_use_a_whole_cpu_core() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run").join("agentd.sock");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentd"));
    cmd.arg("--socket")
        .arg(&socket)
        .arg("--fake-system")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A low limit, as in `ulimit -n 64`, so a few dozen connections reach it.
    unsafe {
        cmd.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    let daemon = Guard(cmd.spawn().unwrap());
    let end = Instant::now() + Duration::from_secs(20);
    while UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < end, "daemon did not start");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Leave 200 connections idle: more than the daemon may have open.
    let held: Vec<UnixStream> = (0..200)
        .filter_map(|_| UnixStream::connect(&socket).ok())
        .collect();
    assert!(held.len() > 100, "only {} connected", held.len());
    std::thread::sleep(Duration::from_millis(500));

    let pid = daemon.0.id();
    let before = cpu_seconds(pid);
    std::thread::sleep(Duration::from_secs(5));
    let used = cpu_seconds(pid) - before;
    // `ps` gives whole seconds on Linux, so two readings can differ by one
    // second with nothing used; a spinning daemon uses about all 5.
    assert!(used < 2.0, "agentd used {used}s of CPU in 5s while waiting");
    drop(held);
}
