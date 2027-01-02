//! `pikko-usb [--list | --write <iso> <device> | --help]`. Fixed options only.
//! Release builds have no other options. With the `test-hooks` feature (tests only) there are
//! also `--allow-file` (treat a plain file as the stick) and `--pubkey FILE` (throwaway key).

use pikko_usbtool::devices::os_devices;
use pikko_usbtool::verify::{verify, verify_with_key};
use pikko_usbtool::write::{Confirm, write};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str =
    "usage: pikko-usb --list\n       pikko-usb --write <iso> <device>\n       pikko-usb --help\n";

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    /// `--help` or `-h`: print the usage on stdout and exit 0.
    Help,
    List,
    Write {
        iso: PathBuf,
        device: String,
        allow_file: bool,
        pubkey: Option<PathBuf>,
    },
}

fn parse(args: &[String]) -> Option<Cmd> {
    let mut it = args.iter().map(String::as_str);
    let first = it.next()?;
    let rest: Vec<&str> = it.collect();
    match (first, rest.as_slice()) {
        ("--help" | "-h", []) => Some(Cmd::Help),
        ("--list", []) => Some(Cmd::List),
        ("--write", [iso, device]) => Some(Cmd::Write {
            iso: iso.into(),
            device: device.to_string(),
            allow_file: false,
            pubkey: None,
        }),
        #[cfg(feature = "test-hooks")]
        ("--allow-file", rest) => {
            // --allow-file [--pubkey FILE] --write <iso> <file>
            let (pubkey, rest) = match rest {
                ["--pubkey", k, rest @ ..] => (Some(PathBuf::from(k)), rest),
                rest => (None, rest),
            };
            match rest {
                ["--write", iso, device] => Some(Cmd::Write {
                    iso: iso.into(),
                    device: device.to_string(),
                    allow_file: true,
                    pubkey,
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = parse(&args) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cmd: Cmd) -> Result<(), String> {
    match cmd {
        Cmd::Help => {
            print!("{USAGE}");
            Ok(())
        }
        Cmd::List => {
            for d in os_devices().removable() {
                let note = if d.is_system {
                    "  (this computer runs from it; cannot be used)"
                } else {
                    ""
                };
                println!(
                    "{}\t{}\t{:.1} GB{}",
                    d.id,
                    d.name,
                    d.size_bytes as f64 / 1e9,
                    note
                );
            }
            Ok(())
        }
        Cmd::Write {
            iso,
            device,
            allow_file,
            pubkey,
        } => {
            let dir = iso
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let (sums, sig) = (dir.join("SHA256SUMS"), dir.join("SHA256SUMS.minisig"));
            // Verify first: nothing is opened for writing before the image is proven good.
            match &pubkey {
                Some(file) => {
                    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
                    let key = pikko_usbtool::key::parse_key_file_text(&text)
                        .map_err(|e| e.to_string())?;
                    verify_with_key(&key, &iso, &sums, &sig)
                }
                None => verify(&iso, &sums, &sig),
            }
            .map_err(|e| e.to_string())?;
            eprintln!("Image checked: it is the one Plutos signed.");

            let dev = if allow_file {
                test_file_device(&device)?
            } else {
                os_devices().removable().into_iter().find(|d| d.id == device).ok_or("That disk is not in the list of USB sticks (pikko-usb --list). Nothing was written.")?
            };
            if dev.is_system {
                return Err(pikko_usbtool::WriteError::SystemDisk.to_string());
            }
            eprint!(
                "This erases everything on {} ({:.1} GB). Type its name exactly to continue: ",
                dev.name,
                dev.size_bytes as f64 / 1e9
            );
            std::io::stderr().flush().ok();
            let mut typed = String::new();
            std::io::stdin()
                .lock()
                .read_line(&mut typed)
                .map_err(|e| e.to_string())?;
            let confirm = Confirm {
                typed_device_name: typed.trim_end_matches(['\r', '\n']).to_string(),
            };
            let progress = |n: u64| eprint!("\rWritten {} MB", n / 1_000_000);
            let result = if allow_file {
                write_file_hook(&iso, &dev, &confirm, &progress)
            } else {
                write(&iso, &dev, &confirm, &progress)
            };
            eprintln!();
            result.map_err(|e| e.to_string())?;
            println!("Done. The stick was read back and matches the image.");
            Ok(())
        }
    }
}

#[cfg(feature = "test-hooks")]
fn test_file_device(path: &str) -> Result<pikko_usbtool::UsbDevice, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("--allow-file takes a plain file".into());
    }
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string();
    Ok(pikko_usbtool::UsbDevice {
        id: path.into(),
        name,
        size_bytes: meta.len(),
        removable: true,
        is_system: false,
    })
}

#[cfg(not(feature = "test-hooks"))]
fn test_file_device(_: &str) -> Result<pikko_usbtool::UsbDevice, String> {
    Err("not available".into())
}

#[cfg(feature = "test-hooks")]
fn write_file_hook(
    iso: &Path,
    dev: &pikko_usbtool::UsbDevice,
    c: &Confirm,
    p: &dyn Fn(u64),
) -> Result<(), pikko_usbtool::WriteError> {
    use pikko_usbtool::write::{Target, write_with};
    let open = |d: &pikko_usbtool::UsbDevice, w: bool| -> std::io::Result<Box<dyn Target>> {
        Ok(Box::new(
            std::fs::OpenOptions::new()
                .read(true)
                .write(w)
                .open(&d.id)?,
        ))
    };
    write_with(iso, dev, c, p, &open)
}

#[cfg(not(feature = "test-hooks"))]
fn write_file_hook(
    _: &Path,
    _: &pikko_usbtool::UsbDevice,
    _: &Confirm,
    _: &dyn Fn(u64),
) -> Result<(), pikko_usbtool::WriteError> {
    unreachable!("--allow-file does not exist in this build")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn only_fixed_options_parse() {
        assert_eq!(parse(&a(&["--list"])), Some(Cmd::List));
        assert!(parse(&a(&["--write", "x.iso", "/dev/sdb"])).is_some());
        assert!(parse(&a(&[])).is_none());
        assert!(parse(&a(&["--list", "extra"])).is_none());
        assert!(parse(&a(&["--write", "x.iso"])).is_none());
        assert!(parse(&a(&["--exec", "rm"])).is_none());
    }

    #[test]
    fn help_and_h_ask_for_the_usage() {
        assert_eq!(parse(&a(&["--help"])), Some(Cmd::Help));
        assert_eq!(parse(&a(&["-h"])), Some(Cmd::Help));
    }

    #[test]
    fn help_with_anything_after_it_is_still_a_mistake() {
        assert!(parse(&a(&["--help", "--list"])).is_none());
        assert!(parse(&a(&["-h", "x"])).is_none());
        assert!(parse(&a(&["--list", "--help"])).is_none());
        assert!(parse(&a(&["-help"])).is_none());
    }

    #[cfg(not(feature = "test-hooks"))]
    #[test]
    fn allow_file_does_not_exist_in_release_builds() {
        assert!(parse(&a(&["--allow-file", "--write", "x.iso", "f"])).is_none());
    }
}
