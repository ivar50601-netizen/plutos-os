//! What the assistant may do with the browser itself (Task 45m): the
//! chrome's verbs, which its page registers (`desktop/ui/src/apps/browser/
//! verbs.ts`) and which come here as calls.
//!
//! - `browser.open {url, new_tab}` (change; undone by `browser.undo`): a
//!   website's address in the front tab, or in a new tab after it;
//! - `browser.download {link}` (change, no undo, so it asks first): a
//!   website's address into Downloads;
//! - `browser.print` (send: it asks first, and can't be undone);
//! - `browser.open_in_firefox` (change, no undo, so it asks first): only the
//!   front page's address goes, as the menu item's does (Task 45j).
//!
//! agentd judges each (`judge_open` for an open). Here an address is taken
//! only when it is a website's ([`target`]): https, or http on this computer,
//! as the sites' rights name them (`Site::from_url`), with no sign-in in it.
//! A private window has no verbs (its chrome never publishes a tree) and
//! refuses the calls too.
//!
//! No verb fills or reads a password, opens a private window or changes a
//! site's rights: [`VERBS`] is all there is.

use pikko_web_host::pap::Site;
use serde::{Deserialize, Serialize};

/// Every verb of the chrome's, as (id, risk, undo). The chrome registers
/// exactly these.
pub const VERBS: &[(&str, &str, &str)] = &[
    ("browser.open", "change", "app"),
    ("browser.download", "change", "none"),
    ("browser.print", "send", "none"),
    ("browser.open_in_firefox", "change", "none"),
    ("browser.undo", "change", "none"),
];

/// What a verb answers for an address that isn't a website's.
pub const NOT_A_SITE: &str =
    "I can open only a website's address: https, or a page on this computer.";
/// What the verbs answer in a private window.
pub const NOT_HERE: &str = "I can't use this window.";
/// What `browser.undo` answers for a token it doesn't know.
pub const CANT_UNDO: &str = "I can't take that back any more.";

/// The address `url` names, when it is one the assistant may open or
/// download: a website's (`Site::from_url`: https, or http on localhost),
/// without a sign-in in it, as written. Anything else (a file, data, a
/// script, plain http elsewhere) is refused with [`NOT_A_SITE`].
pub fn target(url: &str) -> Result<String, &'static str> {
    // As given: an address with a space or a line break in it, even at its
    // ends, is not taken.
    if url.is_empty()
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || Site::from_url(url).is_none()
    {
        return Err(NOT_A_SITE);
    }
    // A sign-in in the address (`https://user:pass@site`) never goes.
    let rest = url.split_once("//").map_or("", |(_, r)| r);
    let authority = &rest[..rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len())];
    if authority.contains('@') {
        return Err(NOT_A_SITE);
    }
    Ok(url.to_string())
}

/// What `browser.open` did, for `browser.undo`: the tab it opened the page
/// in, and whether it made that tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenToken {
    pub tab: u32,
    pub new: bool,
}

impl OpenToken {
    pub fn to_token(self) -> String {
        serde_json::to_string(&self).unwrap_or_default()
    }

    /// The token `browser.open` answered, or None.
    pub fn parse(token: &str) -> Option<OpenToken> {
        serde_json::from_str(token)
            .ok()
            .filter(|t: &OpenToken| t.tab != 0)
    }
}
