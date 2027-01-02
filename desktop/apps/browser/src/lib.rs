//! Plutos Browser: Plutos's own web browser on Ubuntu's WebKitGTK, never
//! patched, with WebKit's bubblewrap sandbox always on.
//! Linux only.
//!
//! Task 45a, the sandbox check: [`env::scrub_env`] runs first in `main`;
//! [`doctor`] finds the browser's web process and checks it has its own pid
//! namespace and `Seccomp: 2`; [`PageGate`] turns that into the rule "no
//! sandbox, no web pages". `pikko-browser --doctor [--json]` prints it.
//!
//! Task 45b, the window: the browser's own buttons (the "chrome") are a
//! Plutos web app at `pikko://app/browser/`, in pikko-web-host's context;
//! each page is a native WebKit view placed over the chrome's page area, in
//! a context and a lasting network session of its own ([`views::PageViews`]).
//! The two never share a context, a session or a script.
//!
//! Task 45c, tabs: [`tabs::PageTabs`] keeps one WebKit view per tab in step
//! with `pikko_browser_core::tabs::Tabs`, saves the session, records history
//! and asks before a form is sent again; [`restore`] brings tabs back after a
//! crash or an update.
//!
//! Task 45d, tools: [`downloads`], [`find`], [`permissions`], [`popover`],
//! [`print`] and [`reader`] (and the bookmarks and zoom calls in
//! [`window`]); in test-hooks builds the rig's bus object (`test_hooks`).
//!
//! Task 45e: [`private`] windows (their own throwaway session, the app id
//! `org.pikkoos.Browser.Private`, a locked title) and the tracker list
//! ([`filters`]).
//!
//! Task 45f: background tabs [`sleep`] to save memory, and each web process
//! is held to a memory limit (the `pikko-browser-pages` web process
//! extension reports what each page uses).
//!
//! Task 45i, saved passwords (D1): [`passwords`] keeps sign-ins in the system
//! keyring and offers to save one after a person submits a form; [`fill`]
//! watches the page from its own script world and fills a sign-in only after
//! a person clicks it in the fill window, which the assistant never sees.
//!
//! Task 45j: Open in Firefox ([`compat`]): the menu item, the known-sites
//! bar and the refusal screen's button all hand Firefox the address alone,
//! started as an app unit of its own.
//!
//! Task 45g: the window as a PAP provider ([`pap`]): the chrome as source 0
//! and the front tab's page, read through the page-world script
//! ([`inject`]) only while its site is allowed ([`sites`]; a release build
//! reads none until Task 45h).
//!
//! [`webapp`]: a well-known website as an app of its own
//! (`pikko-browser --web-app github`), in one window on this same engine.
#![allow(clippy::collapsible_if, clippy::type_complexity)]

pub mod area;
pub mod bridge;
pub mod compat;
pub mod doctor;
pub mod downloads;
pub mod env;
pub mod errors;
pub mod fill;
pub mod filters;
pub mod find;
pub mod inject;
pub mod pap;
pub mod passwords;
pub mod permissions;
pub mod popover;
pub mod print;
pub mod private;
pub mod reader;
pub mod restore;
pub mod sendnet;
pub mod sites;
pub mod sleep;
pub mod tabs;
#[cfg(feature = "test-hooks")]
mod test_hooks;
#[cfg(feature = "test-hooks")]
pub mod testctl;
pub mod verbs;
pub mod views;
pub mod webapp;
pub mod window;

/// The browser's own page (its chrome), embedded from `dist/apps/browser`
/// by build.rs.
pub mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

pub use private::{PRIVATE_APP_ID, open_private_window};

use doctor::SandboxReport;

/// Whether this computer may show web pages, from the first web process's
/// [`SandboxReport`]: "No sandbox, no web pages" (design 3.1). On `Refuse`
/// the browser shows "This computer can't run web pages safely." and offers
/// Firefox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageGate {
    Allow,
    Refuse,
}

impl From<&SandboxReport> for PageGate {
    fn from(report: &SandboxReport) -> PageGate {
        if report.safe() {
            PageGate::Allow
        } else {
            PageGate::Refuse
        }
    }
}

impl PageGate {
    /// The window's rule: pages load only when there is at least one web
    /// process below the browser and every one of them is in the sandbox
    /// (the chrome's and the page views' alike).
    pub fn from_all(reports: &[SandboxReport]) -> PageGate {
        if !reports.is_empty() && reports.iter().all(SandboxReport::safe) {
            PageGate::Allow
        } else {
            PageGate::Refuse
        }
    }
}

/// What the command line asks for: `pikko-browser [--private-window] [URL]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Opening {
    pub private: bool,
    pub url: Option<String>,
}

/// Reads the arguments after the program's name. Only http and https
/// addresses are taken; anything else is left out.
pub fn parse_args(args: &[String]) -> Opening {
    let mut out = Opening::default();
    for a in args {
        match a.as_str() {
            "--private-window" => out.private = true,
            u if private::is_web_address(u) => out.url = Some(u.to_owned()),
            other => eprintln!(
                "pikko-browser: left out an argument: {}",
                other.chars().take(40).collect::<String>()
            ),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened_from_the_command_line() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            a(&["--private-window", "https://example.com/"]),
            Opening {
                private: true,
                url: Some("https://example.com/".into())
            }
        );
        assert_eq!(a(&["file:///etc/passwd"]).url, None);
        assert_eq!(a(&["javascript:alert(1)"]).url, None);
        assert_eq!(
            a(&["HTTP://example.com/"]).url.as_deref(),
            Some("HTTP://example.com/")
        );
        assert!(!a(&[]).private);
    }
}
