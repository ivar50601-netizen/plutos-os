//! `pikko-mem`: how much memory Pikko's desktop is using, in plain words.
//!
//!     pikko-mem [--json] [--gate shell+compositor=<MB> | --gate system=<MB>]
//!
//! Reads `/proc/*/smaps_rollup` (PSS) for this user's processes and prints one
//! sentence (or, with `--json`, the numbers as one JSON object). With `--gate`, exits 1 when the
//! shell and compositor together use more than `<MB>`, or when no shell is
//! running. `--gate system=<MB>` instead compares the whole machine's use
//! (`MemTotal - MemAvailable`, read once) after waiting 120 s so the machine
//! has sat idle; `--idle <s>` or `PIKKO_MEM_IDLE=<s>` changes the wait (0 skips
//! it, for callers that already waited). Exits 2 on a usage error. Reads only; changes nothing.

use std::path::Path;
use std::process::ExitCode;

use pikko_shell_core::mem::{
    GateSpec, gate, gate_system, parse_gate_spec, read_procs, summarize, system_used_mb, to_json,
    words,
};

const USAGE: &str =
    "usage: pikko-mem [--json] [--idle <s>] [--gate shell+compositor=<MB> | --gate system=<MB>]";

const DEFAULT_IDLE_S: u64 = 120;

fn usage(msg: &str) -> ExitCode {
    eprintln!("pikko-mem: {msg}\n{USAGE}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut json = false;
    let mut limit = None;
    let mut idle_s = DEFAULT_IDLE_S;
    if let Ok(v) = std::env::var("PIKKO_MEM_IDLE") {
        match v.trim().parse() {
            Ok(n) => idle_s = n,
            Err(_) => eprintln!(
                "pikko-mem: PIKKO_MEM_IDLE isn't a number of seconds, so it is ignored: {v:?}"
            ),
        }
    }
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = match arg.as_str() {
            "--json" => {
                json = true;
                continue;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--idle" => {
                match args.next().and_then(|v| v.parse::<u64>().ok()) {
                    Some(n) => idle_s = n,
                    None => return usage("--idle needs a number of seconds"),
                }
                continue;
            }
            "--gate" => match args.next() {
                Some(v) => v,
                None => return usage("--gate needs shell+compositor=<MB> or system=<MB>"),
            },
            a => match a.strip_prefix("--gate=") {
                Some(v) => v.to_string(),
                None => return usage(&format!("unknown argument {a:?}")),
            },
        };
        match parse_gate_spec(&value) {
            Ok(spec) => limit = Some(spec),
            Err(e) => return usage(&e),
        }
    }

    // The system figure only means something once the machine has sat idle.
    if matches!(limit, Some(GateSpec::System(_))) && idle_s > 0 {
        eprintln!("pikko-mem: waiting {idle_s} s for the machine to settle (--idle 0 skips)");
        std::thread::sleep(std::time::Duration::from_secs(idle_s));
    }

    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let summary = summarize(&read_procs(Path::new("/proc"), uid), None);
    let system_mb = match limit {
        Some(GateSpec::System(_)) => std::fs::read_to_string("/proc/meminfo")
            .ok()
            .as_deref()
            .and_then(system_used_mb),
        _ => None,
    };
    if json {
        println!("{}", to_json(&summary, system_mb));
    } else {
        println!("{}", words(&summary));
        if let Some(x) = system_mb {
            println!("The whole system is using {x} MB.");
        }
    }
    let result = match limit {
        None => Ok(()),
        Some(GateSpec::Desktop(mb)) => gate(&summary, mb),
        Some(GateSpec::System(mb)) => gate_system(system_mb, mb),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
