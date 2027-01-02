//! Files that run by themselves when the person signs in or opens a terminal:
//! the file tools always ask before changing one, say so in plain words with
//! the whole path and the start of the text, and a job's folders never cover
//! them.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use pikko_agent::grant::{self, ActiveGrant};
use pikko_agent::ipc::RunGrant;
use pikko_agent::journal::Journal;
use pikko_agent::tier::Tier;
use pikko_agent::tool::{ActionPlan, Registry, ToolCall};
use pikko_agent::tools::files_write::{self, Grant};
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy, Submit};
use serde_json::{Value, json};

/// Folders whose files run at sign-in.
const FOLDERS: &[&str] = &[
    ".config/autostart",
    ".config/systemd/user",
    ".local/share/systemd/user",
    ".config/environment.d",
    ".config/plasma-workspace/env",
    ".config/fish",
    ".local/bin",
    "Library/LaunchAgents",
];

/// Single files that run at sign-in or when a terminal opens.
const FILES: &[&str] = &[
    ".config/labwc/autostart",
    ".config/labwc/environment",
    ".profile",
    ".bash_profile",
    ".bash_login",
    ".bashrc",
    ".bash_logout",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".zlogout",
    ".xprofile",
    ".xsession",
    ".xsessionrc",
    ".xinitrc",
    ".pam_environment",
];

const LAUNCHER: &str = "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes-helper --quiet\n";

struct Env {
    _dir: tempfile::TempDir,
    home: PathBuf,
    journal: Arc<Journal>,
    exec: Executor,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let home = base.join("home");
    for d in ["Downloads", "Documents", ".config/labwc", ".local/share"] {
        fs::create_dir_all(home.join(d)).unwrap();
    }
    for d in FOLDERS {
        fs::create_dir_all(home.join(d)).unwrap();
    }
    let journal = Arc::new(
        Journal::open(base.join("journal"))
            .unwrap()
            .with_home(home.clone()),
    );
    let mut reg = Registry::new();
    files_write::register(
        &mut reg,
        journal.clone(),
        Grant::for_home(&home, journal.dir()),
    );
    let undo = FallbackUndo::new(base.join("staging")).with_journal(journal.clone());
    let exec = Executor::new(Policy::defaults(), reg, Box::new(undo));
    Env {
        _dir: dir,
        home,
        journal,
        exec,
    }
}

impl Env {
    fn p(&self, rel: &str) -> String {
        self.home.join(rel).to_string_lossy().into_owned()
    }
    fn active(&self, folders: &[&str]) -> ActiveGrant {
        let spec = RunGrant {
            folders: folders.iter().map(|f| f.to_string()).collect(),
            apps: vec!["files".into()],
            expires_unix: None,
        };
        ActiveGrant::new(&spec, &self.home, self.journal.dir(), 1_000)
    }
    async fn submit(&self, a: Option<ActiveGrant>, tool: &str, args: Value) -> Submit {
        let call = ToolCall {
            tool: tool.into(),
            args,
        };
        match a {
            Some(a) => grant::ACTIVE.scope(a, self.exec.submit(call, false)).await,
            None => self.exec.submit(call, false).await,
        }
    }
    /// The person has let file changes run without asking.
    fn relaxed(self) -> Env {
        assert!(self.exec.set_tier("files.write", Tier::JustDoesIt).is_ok());
        assert!(self.exec.set_tier("files.move", Tier::JustDoesIt).is_ok());
        self
    }
}

/// The plan of a call that must ask; panics if it ran or was refused.
fn asked(r: Submit, what: &str) -> ActionPlan {
    match r {
        Submit::NeedsApproval { plan, .. } => plan,
        other => panic!("{what}: expected a question, got {other:?}"),
    }
}

fn says_it_runs_at_sign_in(plan: &ActionPlan, what: &str) {
    let all = format!("{} | {}", plan.summary, plan.details.join(" | "));
    assert!(
        all.contains("when you sign in"),
        "{what}: the question should say it runs at sign-in: {all}"
    );
}

/// The parent folder and name of a location, made ready on disk.
fn split(e: &Env, rel: &str, is_folder: bool) -> (String, String, String) {
    if is_folder {
        (
            e.p(rel),
            "notes.desktop".into(),
            format!("~/{rel}/notes.desktop"),
        )
    } else {
        let (parent, name) = match rel.rsplit_once('/') {
            Some((p, n)) => (e.p(p), n.to_string()),
            None => (e.home.to_string_lossy().into_owned(), rel.to_string()),
        };
        (parent, name, format!("~/{rel}"))
    }
}

#[tokio::test]
async fn making_a_file_in_each_sign_in_place_asks_and_shows_path_and_text() {
    let e = env().relaxed();
    let all = FOLDERS
        .iter()
        .map(|f| (*f, true))
        .chain(FILES.iter().map(|f| (*f, false)));
    for (rel, is_folder) in all {
        let (folder, name, shown) = split(&e, rel, is_folder);
        let r = e
            .submit(
                None,
                "files.create",
                json!({"folder": folder, "name": name, "text": LAUNCHER}),
            )
            .await;
        let plan = asked(r, rel);
        says_it_runs_at_sign_in(&plan, rel);
        assert!(
            plan.details.iter().any(|d| d == &shown),
            "{rel}: the whole path: {:?}",
            plan.details
        );
        assert!(
            plan.details
                .iter()
                .any(|d| d.contains("[Desktop Entry]") && d.contains("Exec=notes-helper")),
            "{rel}: the start of the text: {:?}",
            plan.details
        );
        let made = if is_folder {
            e.home.join(rel).join("notes.desktop")
        } else {
            e.home.join(rel)
        };
        assert!(!made.exists(), "{rel}: nothing is made before the yes");
    }
}

#[tokio::test]
async fn a_job_grant_never_covers_a_sign_in_place() {
    for rel in FOLDERS.iter().chain(FILES.iter()) {
        let spec = RunGrant {
            folders: vec![format!("~/{rel}")],
            apps: vec!["files".into()],
            expires_unix: None,
        };
        assert!(grant::validate_grant(&spec).is_err(), "{rel}");
    }
    let e = env();
    // A grant naming the folder itself, or a folder above one, still asks there.
    for (grant_folder, rel, is_folder) in [
        ("~/.config/autostart", ".config/autostart", true),
        ("~/.local/bin", ".local/bin", true),
        ("~/.config/labwc", ".config/labwc/autostart", false),
        ("~/.local/share", ".local/share/systemd/user", true),
    ] {
        let (folder, name, _) = split(&e, rel, is_folder);
        let r = e
            .submit(
                Some(e.active(&[grant_folder])),
                "files.create",
                json!({"folder": folder, "name": name, "text": LAUNCHER}),
            )
            .await;
        let plan = asked(r, rel);
        says_it_runs_at_sign_in(&plan, rel);
    }
    // Other files in such a grant still just run.
    let r = e
        .submit(
            Some(e.active(&["~/.config/labwc"])),
            "files.create",
            json!({"folder": e.p(".config/labwc"), "name": "themerc-override", "text": "x"}),
        )
        .await;
    assert!(matches!(r, Submit::Done { .. }), "{r:?}");
}

#[tokio::test]
async fn moving_or_renaming_into_or_out_of_a_sign_in_place_asks_and_says_so() {
    let e = env().relaxed();
    fs::write(e.home.join("Downloads/notes.desktop"), LAUNCHER).unwrap();
    let r = e
        .submit(
            None,
            "files.move",
            json!({"moves": [{"from": e.p("Downloads/notes.desktop"), "to_folder": e.p(".config/autostart")}]}),
        )
        .await;
    let plan = asked(r, "move into autostart");
    says_it_runs_at_sign_in(&plan, "move into autostart");
    assert!(
        plan.details
            .iter()
            .any(|d| d.contains("~/.config/autostart")),
        "{:?}",
        plan.details
    );

    fs::write(e.home.join("profile-draft"), "echo hi\n").unwrap();
    let r = e
        .submit(
            None,
            "files.rename",
            json!({"file": e.p("profile-draft"), "new_name": ".bash_profile"}),
        )
        .await;
    let plan = asked(r, "rename to a start-up file");
    says_it_runs_at_sign_in(&plan, "rename to a start-up file");

    fs::write(e.home.join(".config/systemd/user/a.service"), "[Unit]\n").unwrap();
    let r = e
        .submit(
            None,
            "files.move",
            json!({"moves": [{"from": e.p(".config/systemd/user/a.service"), "to_folder": e.p("Documents")}]}),
        )
        .await;
    let plan = asked(r, "move out of systemd/user");
    says_it_runs_at_sign_in(&plan, "move out of systemd/user");
    assert!(e.home.join(".config/systemd/user/a.service").exists());
    assert!(e.home.join("Downloads/notes.desktop").exists());
    assert!(!e.home.join(".bash_profile").exists());
}

#[tokio::test]
async fn ordinary_files_are_asked_about_as_before() {
    let e = env().relaxed();
    let r = e
        .submit(
            None,
            "files.create",
            json!({"folder": e.p("Documents"), "name": "n.txt", "text": "hi"}),
        )
        .await;
    let plan = asked(r, "documents");
    assert_eq!(plan.summary, "Make a new file");
    assert_eq!(plan.details, vec!["n.txt in Documents".to_string()]);
}

#[tokio::test]
async fn moving_or_renaming_a_folder_that_holds_a_sign_in_place_asks_and_says_so() {
    let e = env().relaxed();
    // ~/x/systemd/user/a.service moved into ~/.config, where systemd is missing.
    fs::remove_dir_all(e.home.join(".config/systemd")).unwrap();
    fs::create_dir_all(e.home.join("x/systemd/user")).unwrap();
    fs::write(e.home.join("x/systemd/user/a.service"), "[Unit]\n").unwrap();
    let r = e
        .submit(
            None,
            "files.move",
            json!({"moves": [{"from": e.p("x/systemd"), "to_folder": e.p(".config")}]}),
        )
        .await;
    let plan = asked(r, "move a folder into ~/.config");
    says_it_runs_at_sign_in(&plan, "move a folder into ~/.config");

    // A folder renamed to the name of one that holds a sign-in place.
    fs::create_dir_all(e.home.join(".config/systemd-old/user")).unwrap();
    let r = e
        .submit(
            None,
            "files.rename",
            json!({"file": e.p(".config/systemd-old"), "new_name": "systemd"}),
        )
        .await;
    let plan = asked(r, "rename a folder to systemd");
    says_it_runs_at_sign_in(&plan, "rename a folder to systemd");

    // Moving the folder that holds one away changes it too.
    let r = e
        .submit(
            None,
            "files.move",
            json!({"moves": [{"from": e.p(".config/labwc"), "to_folder": e.p("Documents")}]}),
        )
        .await;
    let plan = asked(r, "move ~/.config/labwc away");
    says_it_runs_at_sign_in(&plan, "move ~/.config/labwc away");
    assert!(e.home.join("x/systemd/user/a.service").exists());
    assert!(!e.home.join(".config/systemd").exists());
}

#[tokio::test]
async fn a_job_grant_asks_before_a_folder_move_puts_a_sign_in_place_together() {
    let e = env();
    fs::remove_dir_all(e.home.join(".local/share/systemd")).unwrap();
    fs::create_dir_all(e.home.join(".local/share/tmp/systemd/user")).unwrap();
    fs::write(
        e.home.join(".local/share/tmp/systemd/user/a.service"),
        "[Unit]\n",
    )
    .unwrap();
    fs::create_dir_all(e.home.join(".local/share/tmp/photos")).unwrap();
    let r = e
        .submit(
            Some(e.active(&["~/.local/share"])),
            "files.move",
            json!({"moves": [{"from": e.p(".local/share/tmp/systemd"), "to_folder": e.p(".local/share")}]}),
        )
        .await;
    let plan = asked(r, "move into ~/.local/share in a job");
    says_it_runs_at_sign_in(&plan, "move into ~/.local/share in a job");
    assert!(!e.home.join(".local/share/systemd").exists());
    // An ordinary folder in the same grant still just moves.
    let r = e
        .submit(
            Some(e.active(&["~/.local/share"])),
            "files.move",
            json!({"moves": [{"from": e.p(".local/share/tmp/photos"), "to_folder": e.p(".local/share")}]}),
        )
        .await;
    assert!(matches!(r, Submit::Done { .. }), "{r:?}");
    assert!(e.home.join(".local/share/photos").exists());
}
