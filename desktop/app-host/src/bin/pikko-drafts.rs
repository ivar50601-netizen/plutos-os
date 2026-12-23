//! `pikko-drafts --scan`: at sign-in, tells the user once if Notes or Text editor kept unsaved
//! work from last time. A tiny binary (no GTK). It only reads: it never applies or clears a draft
//! (the app's start-up does that), never opens an app, and the notification carries counts only,
//! never any text. With nothing to recover it exits silently.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pikko_apps_core::drafts::{Draft, pid_alive, scan_orphans};
use pikko_apps_core::editor::unpack;
use pikko_apps_core::notes::{NotesStore, pending_recoveries};
use zbus::Variant;

const TITLE: &str = "I kept your unsaved work";

/// An app that brings its unsaved texts back when it is opened.
struct App {
    name: &'static str,
    desktop_id: &'static str,
    action: (&'static str, &'static str),
    /// One, and more.
    nouns: (&'static str, &'static str),
}

const NOTES: App = App {
    name: "Notes",
    desktop_id: "org.pikkoos.Notes",
    action: ("open-notes", "Open Notes"),
    nouns: ("note", "notes"),
};
const EDITOR: App = App {
    name: "Text editor",
    desktop_id: "org.pikkoos.Editor",
    action: ("open-editor", "Open Text editor"),
    nouns: ("text", "texts"),
};

/// `$XDG_*` when absolute, else `$HOME/<fallback>`; then `pikko/<leaf>` (as Notes does).
fn dir(var: &str, home: &Path, fallback: &str, leaf: &str) -> PathBuf {
    let base = match std::env::var(var) {
        Ok(p) if Path::new(&p).is_absolute() => PathBuf::from(p),
        _ => home.join(fallback),
    };
    base.join("pikko").join(leaf)
}

fn body(app: &App, n: usize) -> String {
    let noun = if n == 1 { app.nouns.0 } else { app.nouns.1 };
    format!(
        "{n} unsaved {noun} from last time. Open {} to see them.",
        app.name
    )
}

/// How many Notes kept, and how many Text editor did.
fn count_pending(home: &Path) -> (usize, usize) {
    let drafts = dir("XDG_STATE_HOME", home, ".local/state", "drafts");
    let orphans = scan_orphans(&drafts, &pid_alive);
    let texts = texts_in(&orphans);
    if orphans.len() == texts {
        return (0, texts);
    }
    let notes = dir("XDG_DATA_HOME", home, ".local/share", "notes");
    let notes = match NotesStore::open(&notes) {
        Ok(store) => pending_recoveries(&store, orphans).len(),
        Err(_) => 0,
    };
    (notes, texts)
}

fn texts_in(orphans: &[Draft]) -> usize {
    let kept = |d: &&Draft| d.app == "editor" && unpack(&d.text).is_some();
    orphans.iter().filter(kept).count()
}

fn notify(app: &App, n: usize) -> zbus::Result<()> {
    zbus::block_on(notify_async(app, n))
}

async fn notify_async(app: &App, n: usize) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let mut hints: HashMap<&str, Variant> = HashMap::new();
    hints.insert("desktop-entry", Variant::from(app.desktop_id));
    let actions = vec![app.action.0, app.action.1];
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            app.name,
            0u32,
            "",
            TITLE,
            body(app, n),
            actions,
            hints,
            -1i32,
        ),
    )
    .await?;
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--scan") || args.next().is_some() {
        eprintln!("usage: pikko-drafts --scan");
        return ExitCode::from(2);
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return ExitCode::SUCCESS;
    };
    let (notes, texts) = count_pending(&home);
    for (app, n) in [(NOTES, notes), (EDITOR, texts)] {
        if n > 0
            && let Err(e) = notify(&app, n)
        {
            // The drafts stay where they are; the app recovers them when opened.
            eprintln!("pikko-drafts: could not post the notification: {e}");
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use pikko_apps_core::drafts::DraftStore;
    use pikko_apps_core::editor::{Format, Origin, pack};

    #[test]
    fn the_editors_kept_texts_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let origin = Origin {
            path: None,
            stamp: None,
            format: Format::new_file(),
            lossy: false,
        };
        let text = pack(&origin, "tea").unwrap();
        for (app, doc, text) in [
            ("editor", "a", text.as_str()),
            ("editor", "b", text.as_str()),
            ("editor", "c", "not one"),
            ("notes", "d", "a note"),
        ] {
            let store = DraftStore::new(dir.path(), app, 1, 1);
            store.write(doc, text, 1).unwrap();
        }
        assert_eq!(texts_in(&scan_orphans(dir.path(), &|_, _| false)), 2);
        assert_eq!(
            body(&EDITOR, 2),
            "2 unsaved texts from last time. Open Text editor to see them."
        );
        assert_eq!(
            body(&NOTES, 1),
            "1 unsaved note from last time. Open Notes to see them."
        );
    }
}
