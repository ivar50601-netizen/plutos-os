//! The page-world script (Task 45g): pap-web with the rules for a page that
//! isn't ours (`dist/pap-outside.js`, built from
//! `desktop/ui/src/apps/browser/pap-outside.ts`), in a tab's page.
//!
//! - It goes into a page only while all three hold ([`should_inject`]): the
//!   tab is the one shown, someone observes the window, and the page's site
//!   is allowed ([`crate::sites`]). It is taken out as soon as one doesn't.
//! - It runs in the script world [`PAP_WORLD`], never in the page's own: the
//!   page's scripts can't see it, and its message handler, [`PAP_HANDLER`],
//!   is registered for that world alone.
//! - The browser wraps it with the site it read from its own view, as the
//!   network writes the origin ([`wrapped`]): in a document of any other
//!   origin (the tab moved on before the script came) it does nothing.
//! - It goes into the top frame only. A frame is read as one closed box.

use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_web_host::pap::Site;
use webkit6::prelude::*;
use webkit6::{UserContentInjectedFrames, UserScript, UserScriptInjectionTime, WebView};

/// The script world the page-world script runs in (web-host's carrier asks
/// its questions in the same one).
pub const PAP_WORLD: &str = "plutos-pap";
/// The message handler, visible only inside [`PAP_WORLD`].
pub const PAP_HANDLER: &str = "plutosPap";

/// Whether the page-world script may be in a tab's page: only while it is
/// the tab shown, someone observes the window, and its site is allowed.
pub fn should_inject(front: bool, observed: bool, site_allowed: bool) -> bool {
    front && observed && site_allowed
}

/// What the page's document's `location.origin` is when it is a page of
/// `site`: its scheme and its host (and port) as the network writes them.
pub fn origin_of(site: &Site) -> String {
    let scheme = site.as_str().split_once("://").map_or("https", |(s, _)| s);
    format!("{scheme}://{}", site.ascii_host())
}

/// The script for a page of `site`: `script` with the expected origin in
/// front of it, inside a function of its own, so the script may be run
/// again in the same document (it then does nothing).
pub fn wrapped(script: &str, site: &Site) -> String {
    let origin = serde_json::to_string(&origin_of(site)).unwrap_or_else(|_| "\"\"".into());
    format!("(() => {{ const PLUTOS_PAP_SITE = {origin};\n{script}\n}})();")
}

/// The page-world script in one view, while it is there.
pub struct Injected {
    view: WebView,
    script: UserScript,
}

impl Injected {
    /// Adds the script for a page of `site` to `view`: to every load from
    /// now on, and to the document there now. `None` when this build has no
    /// script, or the view no content manager.
    pub fn add(view: &WebView, script: &str, site: &Site) -> Option<Injected> {
        if script.is_empty() {
            return None;
        }
        let ucm = view.user_content_manager()?;
        let source = wrapped(script, site);
        let user = UserScript::for_world(
            &source,
            UserContentInjectedFrames::TopFrame,
            UserScriptInjectionTime::End,
            PAP_WORLD,
            &[],
            &[],
        );
        ucm.add_script(&user);
        // The document there now: it may have loaded long before the window
        // was observed. Run twice in one document, it does nothing more.
        view.evaluate_javascript(
            &source,
            Some(PAP_WORLD),
            None,
            gio::Cancellable::NONE,
            |_| {},
        );
        Some(Injected {
            view: view.clone(),
            script: user,
        })
    }

    pub fn view(&self) -> &WebView {
        &self.view
    }

    /// Takes the script out: from the next load, and stops the one running.
    pub fn remove(self) {
        if let Some(ucm) = self.view.user_content_manager() {
            ucm.remove_script(&self.script);
        }
        send(&self.view, r#"{"event":"stop"}"#);
    }
}

/// One event for the page-world script in `view` (an observed change, an
/// invoke, a resync), as JSON. Nothing reaches the page's own world.
pub fn send(view: &WebView, event_json: &str) {
    let args = glib::VariantDict::new(None);
    args.insert_value("e", &event_json.to_variant());
    view.call_async_javascript_function(
        "if (globalThis.plutosPapHost) globalThis.plutosPapHost(JSON.parse(e));",
        Some(&args.end()),
        Some(PAP_WORLD),
        None,
        gio::Cancellable::NONE,
        |_| {},
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_only_while_observed_front_allowed() {
        for front in [false, true] {
            for observed in [false, true] {
                for allowed in [false, true] {
                    assert_eq!(
                        should_inject(front, observed, allowed),
                        front && observed && allowed,
                        "front {front}, observed {observed}, allowed {allowed}"
                    );
                }
            }
        }
        assert!(should_inject(true, true, true));
    }

    #[test]
    fn the_expected_origin_is_the_networks() {
        let site = |s: &str| Site::from_url(s).unwrap();
        assert_eq!(
            origin_of(&site("https://mail.example/inbox")),
            "https://mail.example"
        );
        assert_eq!(
            origin_of(&site("http://localhost:8080/")),
            "http://localhost:8080"
        );
        assert_eq!(
            origin_of(&site("https://bücher.de")),
            "https://xn--bcher-kva.de"
        );
        let w = wrapped("start();", &site("https://mail.example"));
        assert!(w.starts_with("(() => { const PLUTOS_PAP_SITE = \"https://mail.example\";"));
        assert!(w.ends_with("start();\n})();"));
    }
}
