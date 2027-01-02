//! The command line of pap-conformance (see main.rs for what it means).
//! Off Linux nothing runs it but the unit tests.

/// What the command line asked for.
#[derive(Debug, PartialEq)]
pub struct Args {
    pub provider: String,
    pub json: bool,
    pub app_id: Option<String>,
    pub wait: u64,
    pub dump: Option<u64>,
    pub raw: Option<String>,
    pub observe_after: u64,
    pub web: Option<String>,
    pub report: bool,
    pub browser: Option<String>,
    pub bench: Option<crate::bench::Spec>,
}

pub const USAGE: &str = "usage: pap-conformance --provider CMD [--json] [--app-id ID] [--wait SECONDS] \
                     [--dump SECONDS [--raw FILE] [--observe-after SECONDS]]\n       \
                     pap-conformance --web URL [--report] [--json] [--browser CMD] \
                     [--wait SECONDS] [--raw FILE]\n       \
                     pap-conformance --provider CMD --bench SPEC [--app-id ID] [--wait SECONDS]";

/// What the command line came to: a help request, or a run to make.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    Help,
    Run(Args),
}

/// Reads the arguments after the program's name. `--help` and `-h` ask for
/// the usage; anything the usage doesn't allow is an error holding it.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Parsed, String> {
    let mut out = Args {
        provider: String::new(),
        json: false,
        app_id: None,
        wait: 60,
        dump: None,
        raw: None,
        observe_after: 0,
        web: None,
        report: false,
        browser: None,
        bench: None,
    };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--provider" => out.provider = it.next().ok_or(USAGE)?,
            "--help" | "-h" => return Ok(Parsed::Help),
            "--json" => out.json = true,
            "--app-id" => out.app_id = Some(it.next().ok_or(USAGE)?),
            "--wait" => {
                out.wait = it.next().and_then(|s| s.parse().ok()).ok_or(USAGE)?;
            }
            "--dump" => {
                out.dump = Some(it.next().and_then(|s| s.parse().ok()).ok_or(USAGE)?);
            }
            "--raw" => out.raw = Some(it.next().ok_or(USAGE)?),
            "--observe-after" => {
                out.observe_after = it.next().and_then(|s| s.parse().ok()).ok_or(USAGE)?;
            }
            "--web" => out.web = Some(it.next().ok_or(USAGE)?),
            "--report" => out.report = true,
            "--browser" => out.browser = Some(it.next().ok_or(USAGE)?),
            "--bench" => {
                out.bench = Some(crate::bench::Spec::parse(&it.next().ok_or(USAGE)?)?);
            }
            _ => return Err(USAGE.to_string()),
        }
    }
    if out.web.is_some() {
        if out.bench.is_some()
            || !out.provider.is_empty()
            || out.dump.is_some()
            || out.app_id.is_some()
            || out.observe_after > 0
        {
            return Err(USAGE.to_string());
        }
        return Ok(Parsed::Run(out));
    }
    if out.provider.is_empty()
        || out.report
        || out.browser.is_some()
        || ((out.raw.is_some() || out.observe_after > 0) && out.dump.is_none())
        || (out.bench.is_some() && (out.dump.is_some() || out.json))
    {
        return Err(USAGE.to_string());
    }
    Ok(Parsed::Run(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Parsed, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    fn ok(args: &[&str]) -> Args {
        match run(args) {
            Ok(Parsed::Run(a)) => a,
            other => panic!("{args:?} gave {other:?}"),
        }
    }

    #[test]
    fn a_provider_line_is_read() {
        let a = ok(&[
            "--provider",
            "my-app --flag",
            "--json",
            "--app-id",
            "org.example.App",
            "--wait",
            "5",
        ]);
        assert_eq!(a.provider, "my-app --flag");
        assert!(a.json);
        assert_eq!(a.app_id.as_deref(), Some("org.example.App"));
        assert_eq!(a.wait, 5);
        assert_eq!(a.dump, None);
        assert_eq!(a.web, None);
    }

    #[test]
    fn the_wait_has_a_default() {
        assert_eq!(ok(&["--provider", "x"]).wait, 60);
    }

    #[test]
    fn a_dump_may_take_raw_and_observe_after() {
        let a = ok(&[
            "--provider",
            "x",
            "--dump",
            "3",
            "--raw",
            "/tmp/frames",
            "--observe-after",
            "2",
        ]);
        assert_eq!(a.dump, Some(3));
        assert_eq!(a.raw.as_deref(), Some("/tmp/frames"));
        assert_eq!(a.observe_after, 2);
    }

    #[test]
    fn web_alone_is_read() {
        let a = ok(&["--web", "http://localhost/", "--report", "--browser", "ff"]);
        assert_eq!(a.web.as_deref(), Some("http://localhost/"));
        assert!(a.report);
        assert_eq!(a.browser.as_deref(), Some("ff"));
    }

    #[test]
    fn web_with_dump_is_refused() {
        assert_eq!(
            run(&["--web", "http://localhost/", "--dump", "3"]),
            Err(USAGE.to_string())
        );
    }

    #[test]
    fn web_with_provider_app_id_or_observe_after_is_refused() {
        for extra in [
            ["--provider", "x"],
            ["--app-id", "a"],
            ["--observe-after", "1"],
        ] {
            let mut args = vec!["--web", "http://localhost/"];
            args.extend(extra);
            assert_eq!(run(&args), Err(USAGE.to_string()), "{args:?}");
        }
    }

    #[test]
    fn raw_without_dump_is_refused() {
        assert_eq!(
            run(&["--provider", "x", "--raw", "/tmp/frames"]),
            Err(USAGE.to_string())
        );
        assert_eq!(
            run(&["--provider", "x", "--observe-after", "2"]),
            Err(USAGE.to_string())
        );
    }

    #[test]
    fn a_wait_that_is_not_a_number_is_refused() {
        assert_eq!(
            run(&["--provider", "x", "--wait", "soon"]),
            Err(USAGE.to_string())
        );
        assert_eq!(run(&["--provider", "x", "--wait"]), Err(USAGE.to_string()));
    }

    #[test]
    fn a_missing_provider_or_an_unknown_flag_is_refused() {
        assert_eq!(run(&[]), Err(USAGE.to_string()));
        assert_eq!(run(&["--json"]), Err(USAGE.to_string()));
        assert_eq!(run(&["--provider", "x", "--nope"]), Err(USAGE.to_string()));
        assert_eq!(
            run(&["--provider", "x", "--report"]),
            Err(USAGE.to_string())
        );
    }

    #[test]
    fn a_bench_line_is_read_and_its_rules_hold() {
        let a = ok(&["--provider", "x", "--bench", "snapshot=5,flood=100"]);
        let spec = a.bench.unwrap();
        assert_eq!((spec.snapshots, spec.flood_bytes), (5, Some(100)));
        for bad in [
            &["--provider", "x", "--bench"][..],
            &["--bench", "invoke=1"],
            &["--provider", "x", "--bench", "invoke=1", "--json"],
            &["--provider", "x", "--bench", "invoke=1", "--dump", "3"],
            &["--web", "http://localhost/", "--bench", "invoke=1"],
        ] {
            assert_eq!(run(bad), Err(USAGE.to_string()), "{bad:?}");
        }
        // A bad SPEC says what is wrong with it.
        let err = run(&["--provider", "x", "--bench", "nope=1"]).unwrap_err();
        assert!(err.contains("nope"), "{err}");
    }

    #[test]
    fn help_is_asked_for_with_either_flag() {
        assert_eq!(run(&["--help"]), Ok(Parsed::Help));
        assert_eq!(run(&["-h"]), Ok(Parsed::Help));
        assert_eq!(run(&["--provider", "x", "--help"]), Ok(Parsed::Help));
    }
}
