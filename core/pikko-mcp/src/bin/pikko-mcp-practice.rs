//! The practice MCP server for the rig's cc test (`t_connectors.sh`):
//!   pikko-mcp-practice --port-file FILE --log FILE [--legacy] [--token-file FILE]
//! Listens on 127.0.0.1 at a free port, writes the port to FILE once it
//! listens, and appends one JSON line per tool call to the log. Never shipped.

use std::path::PathBuf;

use pikko_mcp::practice::{Era, Options, Practice};

fn value_of(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(port_file) = value_of(&args, "--port-file") else {
        eprintln!(
            "usage: pikko-mcp-practice --port-file FILE [--log FILE] [--legacy] [--token-file FILE]"
        );
        std::process::exit(2);
    };
    let token = match value_of(&args, "--token-file") {
        Some(f) => Some(std::fs::read_to_string(f)?.trim().to_owned()),
        None => None,
    };
    let opts = Options {
        era: if args.iter().any(|a| a == "--legacy") {
            Era::Legacy
        } else {
            Era::Modern
        },
        token,
        log: value_of(&args, "--log").map(PathBuf::from),
        ..Options::default()
    };
    let practice = Practice::start(opts).await?;
    let tmp = format!("{port_file}.tmp");
    std::fs::write(&tmp, practice.port().to_string())?;
    std::fs::rename(&tmp, &port_file)?;
    eprintln!("pikko-mcp-practice: listening on port {}", practice.port());
    std::future::pending::<()>().await;
    Ok(())
}
