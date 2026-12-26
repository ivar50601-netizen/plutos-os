//! Programs that run what is typed into them, besides those `rules` knows
//! by a word of their app id: by their whole app id, by the terminal role,
//! or by their desktop entry's `TerminalEmulator` category. And the
//! buttons there that only the person presses.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// Whole app ids (any capitals, with or without `.desktop`) of programs
/// that run what is typed into them, whose ids hold none of `rules`'
/// words: their own words are too common to match inside other ids.
pub const COMMAND_APP_IDS: &[&str] = &[
    "dev.warp.warp",
    "sakura",
    "terminology",
    "tilda",
    "termite",
    "hyper",
    "tabby",
    "org.tabby",
    "rio",
    "cool-retro-term",
    "com.raggesilver.blackbox",
    "org.contourterminal.contour",
    "com.github.amezin.ddterm",
];

/// More whole words of an app id that name such a program, as `rules`'
/// list: Ghostty (`com.mitchellh.ghostty`), QTerminal, LXTerminal, Guake,
/// Yakuake (`org.kde.yakuake`), GNOME Console's old id (`kgx`), COSMIC's
/// terminal (`com.system76.CosmicTerm`), mlterm and ddterm.
pub const MORE_COMMAND_APP_WORDS: &[&str] = &[
    "ghostty",
    "qterminal",
    "lxterminal",
    "guake",
    "yakuake",
    "kgx",
    "cosmicterm",
    "mlterm",
    "ddterm",
];

/// The desktop entries' folders: `$XDG_DATA_HOME` (or `~/.local/share`),
/// each of `$XDG_DATA_DIRS` (or `/usr/local/share:/usr/share`), and
/// Flatpak's exports, each with `applications`.
fn entry_dirs() -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(h) => bases.push(PathBuf::from(h)),
        None => {
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                bases.push(Path::new(&home).join(".local/share"));
            }
        }
    }
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    bases.extend(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    bases.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        bases.push(Path::new(&home).join(".local/share/flatpak/exports/share"));
    }
    bases.into_iter().map(|b| b.join("applications")).collect()
}

/// At most this much of a desktop entry is read.
const MAX_ENTRY_BYTES: u64 = 64 * 1024;

/// Whether the text of a desktop entry lists `TerminalEmulator` among the
/// `Categories` of its `[Desktop Entry]` group.
pub fn entry_says_terminal(text: &str) -> bool {
    let mut in_main = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim() == "Categories"
            && v.split(';').any(|c| c.trim() == "TerminalEmulator")
        {
            return true;
        }
    }
    false
}

/// Whether `id` (an app id, `.desktop` taken off) can name a file: letters,
/// digits, `.`, `-` and `_` only, and no leading dot.
fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id.len() <= 255
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Whether a desktop entry named for `id` in one of `dirs` lists the
/// `TerminalEmulator` category: `<id>.desktop`, as written or in small
/// letters.
pub fn terminal_by_entry_in(id: &str, dirs: &[PathBuf]) -> bool {
    if !plain_id(id) {
        return false;
    }
    let lower = id.to_lowercase();
    let names: Vec<String> = if lower == id {
        vec![format!("{id}.desktop")]
    } else {
        vec![format!("{id}.desktop"), format!("{lower}.desktop")]
    };
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .any(|p| read_entry(&p).is_some_and(|t| entry_says_terminal(&t)))
}

fn read_entry(p: &Path) -> Option<String> {
    use std::io::Read;
    let f = std::fs::File::open(p).ok()?;
    let mut text = String::new();
    f.take(MAX_ENTRY_BYTES).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The app ids found to be terminals by their desktop entry, so far.
static FOUND: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Whether the installed desktop entry for `id` says it is a terminal. One
/// found is remembered; one not found is looked for again next time.
pub fn terminal_by_entry(id: &str) -> bool {
    if FOUND.lock().is_ok_and(|f| f.contains(id)) {
        return true;
    }
    let yes = terminal_by_entry_in(id, &entry_dirs());
    if yes && let Ok(mut f) = FOUND.lock() {
        f.insert(id.to_string());
    }
    yes
}

/// Whether `id` (lower case, `.desktop` taken off) is one of
/// [`COMMAND_APP_IDS`], or its words hold one of [`MORE_COMMAND_APP_WORDS`].
pub fn named_command_app(id: &str) -> bool {
    COMMAND_APP_IDS.contains(&id)
        || id
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| MORE_COMMAND_APP_WORDS.contains(&w))
}

/// Whether `role` (as an element gives it) is a terminal's.
pub fn terminal_role(role: &str) -> bool {
    role.trim().eq_ignore_ascii_case("terminal")
}

/// What a hand-over says for a button only the person presses there.
pub const PERSONS_BUTTON_WORDS: &str =
    "This needs you: that button goes ahead with what was held back for you to check.";

/// Whether a button called `name`, in a program that runs commands, is the
/// person's alone: one that goes ahead "anyway" past a warning that was
/// shown to them.
pub fn persons_button(name: &str) -> bool {
    pap_tree::readings(name).iter().any(|t| {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "anyway")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_are_read_from_the_main_group_only() {
        assert!(entry_says_terminal(
            "[Desktop Entry]\nName=X\nCategories=System;TerminalEmulator;\n"
        ));
        assert!(entry_says_terminal(
            "[Desktop Entry]\nCategories = GTK;TerminalEmulator\n"
        ));
        assert!(!entry_says_terminal(
            "[Desktop Entry]\nCategories=Utility;\n[Desktop Action x]\nCategories=TerminalEmulator;\n"
        ));
        assert!(!entry_says_terminal(
            "[Desktop Entry]\nCategories=Development;IDE;\n"
        ));
        assert!(!entry_says_terminal("Categories=TerminalEmulator;\n"));
    }

    #[test]
    fn an_entry_is_found_by_its_id_as_written_or_small() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join("org.example.shell.desktop"),
            "[Desktop Entry]\nCategories=System;TerminalEmulator;\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("org.example.notes.desktop"),
            "[Desktop Entry]\nCategories=Office;\n",
        )
        .unwrap();
        let dirs = vec![PathBuf::from("/nonexistent-dir"), apps];
        assert!(terminal_by_entry_in("org.example.shell", &dirs));
        assert!(terminal_by_entry_in("org.example.Shell", &dirs));
        assert!(!terminal_by_entry_in("org.example.notes", &dirs));
        assert!(!terminal_by_entry_in("org.example.missing", &dirs));
        assert!(!terminal_by_entry_in(
            "../applications/org.example.shell",
            &dirs
        ));
        assert!(!terminal_by_entry_in("", &dirs));
    }

    #[test]
    fn the_persons_buttons_say_anyway() {
        assert!(persons_button("Run anyway"));
        assert!(persons_button("Paste anyway"));
        assert!(persons_button("Run any\u{ad}way"));
        assert!(!persons_button("Run again"));
        assert!(!persons_button("Anyways"));
    }
}
