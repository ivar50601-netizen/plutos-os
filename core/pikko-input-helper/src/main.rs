//! pikko-input-helper: the only Pikko process that sees the screen and sends
//! mouse and keyboard input. agentd starts it as its own child and talks to
//! it over a socket pair passed as fd 3; it exits when agentd closes it. On
//! Linux a second pair, fd 4 (`--pap-fd 4`), takes the frames of the app trees
//! agentd asks for.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod logic;
#[cfg(target_os = "macos")]
mod mac;
#[cfg_attr(target_os = "macos", allow(dead_code))]
// the Pikko backend is Linux; only its pure parts build here
mod pikko;
// `PapRead` (Task 4); the Mac helper stays on screenshots.
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod pap;
#[cfg(target_os = "macos")]
mod selftest;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod server;
mod walk;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    println!("Computer control on this system comes later.");
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::main()
}

#[cfg(target_os = "macos")]
const USAGE: &str = "I'm started by the Plutos service (agentd), not by hand. \
To check permissions and screens, run: pikko-input-helper --selftest";

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--fd", n] => match n.parse().ok().and_then(server::take_socket) {
            Some(stream) => serve(stream),
            None => {
                eprintln!("{USAGE}");
                std::process::ExitCode::from(2)
            }
        },
        ["--selftest"] => selftest::run(),
        ["--help" | "-h"] => {
            println!("{USAGE}");
            std::process::ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}

/// Reads `~/.config/pikko/never-show.toml` on top of the built-in list.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn load_never_show() -> Result<pikko_agent::computer::NeverShow, String> {
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
        return Ok(pikko_agent::computer::NeverShow::default());
    };
    let path = std::path::PathBuf::from(home).join(".config/pikko/never-show.toml");
    logic::never_show_from(std::fs::read_to_string(path))
}

#[cfg(target_os = "macos")]
fn serve(stream: std::os::unix::net::UnixStream) -> std::process::ExitCode {
    // A broken never-show list stops the helper: guessing could show a hidden app.
    let never_show = match load_never_show() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("{e} Fix ~/.config/pikko/never-show.toml and start me again.");
            return std::process::ExitCode::from(1);
        }
    };
    let helper = mac::MacHelper::new(never_show);
    // agentd is served from a second thread; the main thread is left to macOS
    // (dispatch_main) so callbacks aimed at the main queue still run.
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("I couldn't start: {e}");
                std::process::exit(1);
            }
        };
        runtime.block_on(server::run(stream, None, &helper));
        // agentd closed its end or went away: nothing more to do.
        std::process::exit(0);
    });
    unsafe extern "C" {
        /// Parks the main thread serving the main dispatch queue; never returns.
        fn dispatch_main() -> !;
    }
    // SAFETY: called once, from the main thread, which has nothing else to do.
    unsafe { dispatch_main() }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::process::ExitCode;

    use crate::pikko::PikkoHelper;
    use crate::pikko::config::PikkoConfig;

    const USAGE: &str = "I'm started by the Plutos service (agentd), not by hand. \
To check the desktop session, run: pikko-input-helper --selftest";

    #[cfg_attr(test, derive(Debug, PartialEq, Eq))]
    enum Mode {
        Serve(i32),
        Selftest,
        Help,
    }

    #[cfg_attr(test, derive(Debug, PartialEq, Eq))]
    struct Args {
        mode: Mode,
        /// Where the frames of app trees go (`--pap-fd`).
        pap_fd: Option<i32>,
        #[cfg(feature = "test-hooks")]
        fake_guard: Option<std::path::PathBuf>,
    }

    fn parse_fd(flag: &str, value: Option<&str>) -> Result<i32, String> {
        let raw = value.ok_or_else(|| format!("{flag} needs a file descriptor number."))?;
        raw.parse::<i32>()
            .map_err(|_| format!("{flag} must be a number, not '{raw}'."))
    }

    fn parse(args: &[String]) -> Result<Args, String> {
        let mut mode = None;
        let mut pap_fd = None;
        #[cfg(feature = "test-hooks")]
        let mut fake_guard = None;
        let mut it = args.iter().map(String::as_str);
        while let Some(a) = it.next() {
            match a {
                "--fd" => {
                    if matches!(mode, Some(Mode::Serve(_))) {
                        return Err("--fd was given more than once.".into());
                    }
                    if mode.is_some() {
                        return Err("--fd can't be combined with another mode.".into());
                    }
                    mode = Some(Mode::Serve(parse_fd("--fd", it.next())?));
                }
                "--pap-fd" => {
                    if pap_fd.is_some() {
                        return Err("--pap-fd was given more than once.".into());
                    }
                    pap_fd = Some(parse_fd("--pap-fd", it.next())?);
                }
                "--selftest" => {
                    if matches!(mode, Some(Mode::Selftest)) {
                        return Err("--selftest was given more than once.".into());
                    }
                    if mode.is_some() {
                        return Err("--selftest can't be combined with another mode.".into());
                    }
                    mode = Some(Mode::Selftest);
                }
                "--help" | "-h" => {
                    if matches!(mode, Some(Mode::Help)) {
                        return Err(format!("{a} was given more than once."));
                    }
                    if mode.is_some() {
                        return Err(format!("{a} can't be combined with another mode."));
                    }
                    mode = Some(Mode::Help);
                }
                #[cfg(feature = "test-hooks")]
                "--fake-guard" => {
                    if fake_guard.is_some() {
                        return Err("--fake-guard was given more than once.".into());
                    }
                    let path = it
                        .next()
                        .ok_or_else(|| "--fake-guard needs a path.".to_string())?;
                    fake_guard = Some(path.into());
                }
                _ => return Err(format!("Unknown argument: {a}.")),
            }
        }
        let mode = mode.ok_or_else(|| "Missing --fd <n>.".to_string())?;
        // Taking the line's own fd twice would close it twice.
        if let (Mode::Serve(fd), Some(pap)) = (&mode, pap_fd)
            && pap == *fd
        {
            return Err(format!(
                "--pap-fd ({pap}) must be different from --fd ({fd})."
            ));
        }
        Ok(Args {
            mode,
            pap_fd,
            #[cfg(feature = "test-hooks")]
            fake_guard,
        })
    }

    /// The config, or what to tell the person. A broken never-show file stops
    /// the helper first: guessing could show a hidden app.
    fn config() -> Result<PikkoConfig, String> {
        let never_show = crate::load_never_show()
            .map_err(|e| format!("{e} Fix ~/.config/pikko/never-show.toml and start me again."))?;
        PikkoConfig::from_env(|k| std::env::var_os(k), never_show)
    }

    fn helper(config: PikkoConfig, _args: &Args) -> PikkoHelper {
        let helper = PikkoHelper::new(config).with_guard(std::sync::Arc::new(
            crate::pikko::shellbus::DBusShellGuard::new(),
        ));
        #[cfg(feature = "test-hooks")]
        let helper = match &_args.fake_guard {
            Some(f) => helper.with_fake_guard(f.clone()),
            None => helper,
        };
        helper
    }

    pub fn main() -> ExitCode {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        let args = match parse(&argv) {
            Ok(args) => args,
            Err(reason) => {
                eprintln!("{reason}");
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        };
        match args.mode {
            Mode::Help => {
                println!("{USAGE}");
                ExitCode::SUCCESS
            }
            Mode::Selftest => selftest(&args),
            Mode::Serve(fd) => {
                // Session and never-show problems come first: they are what
                // the person can fix.
                let config = match config() {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::from(1);
                    }
                };
                let Some(stream) = crate::server::take_socket(fd) else {
                    eprintln!("--fd {fd} is not an open socket.");
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                let pap = match args.pap_fd {
                    None => None,
                    Some(n) => match crate::server::take_socket(n) {
                        Some(s) => Some(s),
                        None => {
                            eprintln!("--pap-fd {n} is not an open socket.");
                            eprintln!("{USAGE}");
                            return ExitCode::from(2);
                        }
                    },
                };
                serve(stream, pap, config, &args)
            }
        }
    }

    fn selftest(args: &Args) -> ExitCode {
        let config = match config() {
            Ok(c) => c,
            Err(e) => {
                println!("{e}");
                return ExitCode::from(1);
            }
        };
        let helper = helper(config, args);
        if helper.display_reachable() {
            println!("permissions: ok");
            if crate::pikko::selftest::run(&helper.config().display, &helper.config().never_show) {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        } else {
            println!(
                "permissions: problem. I can't reach the Plutos desktop's screen socket, so I can't see or control anything."
            );
            ExitCode::from(1)
        }
    }

    fn serve(
        stream: std::os::unix::net::UnixStream,
        pap: Option<std::os::unix::net::UnixStream>,
        config: PikkoConfig,
        args: &Args,
    ) -> ExitCode {
        let helper = helper(config, args);
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("I couldn't start: {e}");
                return ExitCode::from(1);
            }
        };
        // Returns when agentd closes its end or goes away: nothing more to do.
        runtime.block_on(async {
            crate::server::run(stream, pap, &helper).await;
        });
        ExitCode::SUCCESS
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn argv(items: &[&str]) -> Vec<String> {
            items.iter().map(|s| (*s).to_string()).collect()
        }

        #[test]
        fn parses_fd_only() {
            let args = parse(&argv(&["--fd", "3"])).unwrap();
            assert_eq!(args.mode, Mode::Serve(3));
            assert_eq!(args.pap_fd, None);
        }

        #[test]
        fn parses_fd_and_pap_fd() {
            let args = parse(&argv(&["--fd", "3", "--pap-fd", "4"])).unwrap();
            assert_eq!(args.mode, Mode::Serve(3));
            assert_eq!(args.pap_fd, Some(4));
        }

        #[test]
        fn parses_help() {
            assert_eq!(parse(&argv(&["--help"])).unwrap().mode, Mode::Help);
            assert_eq!(parse(&argv(&["-h"])).unwrap().mode, Mode::Help);
        }

        #[test]
        fn rejects_missing_value() {
            let err = parse(&argv(&["--fd"])).unwrap_err();
            assert!(err.contains("--fd"), "unexpected error: {err}");
            let err = parse(&argv(&["--fd", "3", "--pap-fd"])).unwrap_err();
            assert!(err.contains("--pap-fd"), "unexpected error: {err}");
        }

        #[test]
        fn rejects_non_number_fd() {
            let err = parse(&argv(&["--fd", "abc"])).unwrap_err();
            assert!(
                err.contains("--fd") && err.contains("abc"),
                "unexpected error: {err}"
            );
            let err = parse(&argv(&["--fd", "3", "--pap-fd", "xyz"])).unwrap_err();
            assert!(
                err.contains("--pap-fd") && err.contains("xyz"),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn rejects_repeated_flags() {
            let err = parse(&argv(&["--fd", "3", "--fd", "4"])).unwrap_err();
            assert!(err.contains("--fd"), "unexpected error: {err}");
            let err = parse(&argv(&["--fd", "3", "--pap-fd", "4", "--pap-fd", "5"])).unwrap_err();
            assert!(err.contains("--pap-fd"), "unexpected error: {err}");
        }

        #[test]
        fn rejects_pap_fd_alone() {
            let err = parse(&argv(&["--pap-fd", "4"])).unwrap_err();
            assert!(err.contains("--fd"), "unexpected error: {err}");
        }

        #[test]
        fn rejects_unknown_flag() {
            let err = parse(&argv(&["--nope"])).unwrap_err();
            assert!(err.contains("--nope"), "unexpected error: {err}");
        }

        #[test]
        fn rejects_equal_fd_and_pap_fd() {
            let err = parse(&argv(&["--fd", "3", "--pap-fd", "3"])).unwrap_err();
            assert!(
                err.contains("--pap-fd") && err.contains("--fd"),
                "unexpected error: {err}"
            );
        }

        #[cfg(feature = "test-hooks")]
        #[test]
        fn parses_fake_guard_with_test_hooks() {
            let args = parse(&argv(&["--fd", "3", "--fake-guard", "/tmp/guard"])).unwrap();
            assert_eq!(
                args.fake_guard,
                Some(std::path::PathBuf::from("/tmp/guard"))
            );
        }

        #[cfg(not(feature = "test-hooks"))]
        #[test]
        fn rejects_fake_guard_without_test_hooks() {
            let err = parse(&argv(&["--fd", "3", "--fake-guard", "/tmp/guard"])).unwrap_err();
            assert!(err.contains("--fake-guard"), "unexpected error: {err}");
        }
    }
}
