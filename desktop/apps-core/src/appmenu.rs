//! The menus the built-in apps publish to the menu bar (Task 24): the model,
//! its limits, and the fixed models (`desktop/apps/data/menus/*.json`,
//! built into the binary so no file has to be found at run time).
//!
//! Everything here is text the shell will show; none of it is trusted until
//! [`validate`] has passed. The shell checks again, whatever the app sent.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// The most groups (menus) an app may publish.
pub const MAX_GROUPS: usize = 8;
/// The most items in one group.
pub const MAX_ITEMS: usize = 40;
/// The longest item id.
pub const MAX_ID: usize = 64;
/// The longest label or shortcut text, in characters.
pub const MAX_LABEL: usize = 60;
/// The most JSON the whole menu may be, in bytes.
pub const MAX_JSON: usize = 32 * 1024;

/// One menu of an app ("File", "Edit").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuGroup {
    pub label: String,
    pub items: Vec<MenuItem>,
}

/// One line of a menu. `id` is what comes back when it is chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub shortcut: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// `Some` for an item that is on or off (a tick); `None` for the rest.
    #[serde(default)]
    pub checked: Option<bool>,
    /// A line between items (its label is empty).
    #[serde(default)]
    pub separator: bool,
}

fn yes() -> bool {
    true
}

/// Why a menu was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuError {
    TooManyGroups,
    TooManyItems,
    BadId,
    DuplicateId,
    BadLabel,
    TooBig,
    NotJson,
}

impl MenuError {
    pub fn words(&self) -> &'static str {
        match self {
            MenuError::TooManyGroups => "That menu has too many groups.",
            MenuError::TooManyItems => "A group in that menu has too many items.",
            MenuError::BadId => "An item in that menu has an id that isn't allowed.",
            MenuError::DuplicateId => "Two items in that menu share an id.",
            MenuError::BadLabel => "A label in that menu isn't plain text or is too long.",
            MenuError::TooBig => "That menu is too big.",
            MenuError::NotJson => "That menu isn't in the form a menu must be.",
        }
    }
}

impl fmt::Display for MenuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.words())
    }
}

impl std::error::Error for MenuError {}

/// Control characters, and the invisible marks that reorder or hide text.
fn is_plain(c: char) -> bool {
    !c.is_control()
        && !matches!(c,
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

fn plain_label(s: &str, allow_empty: bool) -> bool {
    (allow_empty || !s.trim().is_empty())
        && s.chars().count() <= MAX_LABEL
        && s.chars().all(is_plain)
}

fn good_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

/// Checks a menu against the limits: at most 8 groups and 40 items each, ids
/// of at most 64 characters from `[a-z0-9_.-]` (each used once), labels of at
/// most 60 characters with no control characters, and at most 32 KB of JSON.
pub fn validate(groups: &[MenuGroup]) -> Result<(), MenuError> {
    if groups.len() > MAX_GROUPS {
        return Err(MenuError::TooManyGroups);
    }
    let mut seen = HashSet::new();
    for g in groups {
        if g.items.len() > MAX_ITEMS {
            return Err(MenuError::TooManyItems);
        }
        if !plain_label(&g.label, false) {
            return Err(MenuError::BadLabel);
        }
        for i in &g.items {
            if !good_id(&i.id) {
                return Err(MenuError::BadId);
            }
            if !seen.insert(i.id.as_str()) {
                return Err(MenuError::DuplicateId);
            }
            if !plain_label(&i.label, i.separator) {
                return Err(MenuError::BadLabel);
            }
            if let Some(s) = &i.shortcut
                && !plain_label(s, false)
            {
                return Err(MenuError::BadLabel);
            }
        }
    }
    let json = serde_json::to_vec(groups).map_err(|_| MenuError::NotJson)?;
    if json.len() > MAX_JSON {
        return Err(MenuError::TooBig);
    }
    Ok(())
}

/// Reads and checks a menu sent as JSON text (the size is checked before
/// anything is parsed).
pub fn parse(json: &str) -> Result<Vec<MenuGroup>, MenuError> {
    if json.len() > MAX_JSON {
        return Err(MenuError::TooBig);
    }
    let groups: Vec<MenuGroup> = serde_json::from_str(json).map_err(|_| MenuError::NotJson)?;
    validate(&groups)?;
    Ok(groups)
}

/// The app ids that may publish a menu: the built-in apps that have one.
pub const APP_IDS: [&str; 7] = [
    "org.pikkoos.Calculator",
    "org.pikkoos.Clock",
    "org.pikkoos.Notes",
    "org.pikkoos.Files",
    "org.pikkoos.Viewer",
    "org.pikkoos.Editor",
    "org.pikkoos.Terminal",
];

/// The fixed menu of the built-in app `app_id`.
pub fn builtin(app_id: &str) -> Option<Vec<MenuGroup>> {
    let json = match app_id {
        "org.pikkoos.Calculator" => include_str!("../../apps/data/menus/calculator.json"),
        "org.pikkoos.Clock" => include_str!("../../apps/data/menus/clock.json"),
        "org.pikkoos.Notes" => include_str!("../../apps/data/menus/notes.json"),
        "org.pikkoos.Files" => include_str!("../../apps/data/menus/files.json"),
        "org.pikkoos.Viewer" => include_str!("../../apps/data/menus/viewer.json"),
        "org.pikkoos.Editor" => include_str!("../../apps/data/menus/editor.json"),
        "org.pikkoos.Terminal" => include_str!("../../apps/data/menus/terminal.json"),
        _ => return None,
    };
    // The files are ours and checked when the app starts; a bad one is a
    // build mistake, and the app then has no menu.
    parse(json).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fixed_menu_passes_the_check() {
        for id in APP_IDS {
            assert!(builtin(id).is_some_and(|menu| !menu.is_empty()), "{id}");
        }
        assert_eq!(builtin("org.pikkoos.Settings"), None);
    }

    #[test]
    fn the_menu_of_clock() {
        let menu = builtin("org.pikkoos.Clock").expect("a menu");
        let groups: Vec<_> = menu.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(groups, ["File", "View"]);
        let items = menu.iter().flat_map(|g| &g.items).filter(|i| !i.separator);
        let ids: Vec<_> = items.map(|i| i.id.as_str()).collect();
        // The page and the host go by these.
        let wanted = [
            "file.new_alarm",
            "file.new_timer",
            "file.close",
            "view.alarms",
            "view.stopwatch",
            "view.world",
        ];
        assert_eq!(ids, wanted);
        // The page takes Ctrl+N as well.
        let new_alarm = &menu[0].items[0];
        assert_eq!(new_alarm.shortcut.as_deref(), Some("Ctrl+N"));
    }
}
