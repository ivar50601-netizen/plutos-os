//! pikko-app: the host that runs one of Pikko's built-in web apps.
//!
//! `pikko-app <calculator|notes|files|viewer> [--place <home|recent|bin>] [FILE_OR_URI…]`,
//! plus `store [--detail <source>:<id>]`, `docs|sheets|slides|photos|music [FILE_OR_URI…]`
//! and `made <id>` (sub-project 7).
//! and `pikko-app settings [--page <id>]`, and `pikko-app clock [--alarm <id>]`.
//! Fixed arguments only (5.3.2); anything else exits 2 before any toolkit
//! starts. One process per app (GApplication id `org.pikkoos.<App>`): a second
//! launch hands its arguments to the running one. Each process has its own
//! WebKit context, so each app has its own web process, which goes when the
//! app is hidden.

// Files' agent calls use it (Task 10).
#[allow(dead_code)]
mod agentcard;
mod app;
mod apps;
mod backend;
mod cli;
mod contrast;
mod events;
mod framework;
mod host_app;
mod pam_change;
// Settings' pages use these (Tasks 12, 17, 22, 37).
#[allow(dead_code)]
mod pick;
#[allow(dead_code)]
mod secret_dialog;
#[cfg(feature = "test-hooks")]
mod test_hooks;
mod top;
mod window;

use gtk4::prelude::*;

fn main() -> gtk4::glib::ExitCode {
    // Refuse anything but the fixed command line before any toolkit starts.
    let words: Vec<String> = std::env::args().skip(1).collect();
    let args = match cli::Args::parse(&words) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("pikko-app: {e}");
            eprintln!("{}", cli::usage());
            std::process::exit(2);
        }
    };
    // SAFETY: first thing in main, before GTK, WebKit or any other thread.
    unsafe { pikko_web_host::view::scrub_inspector_env() };
    // A made app that is not in the store never starts a window.
    if let Some(id) = &args.made
        && !apps::madeapp::exists(id)
    {
        eprintln!("pikko-app: there is no made app '{id}'");
        std::process::exit(1);
    }
    app::build(args.app, args.made.as_deref()).run()
}
