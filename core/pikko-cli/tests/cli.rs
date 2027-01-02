//! Starts the real daemon in its fake-system mode and drives it with `pikko`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

struct Daemon {
    child: Child,
    socket: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn agentd_binary() -> PathBuf {
    // Built once for the whole run: the tests run side by side, and each
    // starting its own `cargo build` made them queue on cargo's lock.
    static AGENTD: OnceLock<PathBuf> = OnceLock::new();
    AGENTD.get_or_init(build_agentd).clone()
}

fn build_agentd() -> PathBuf {
    // The daemon lives in another package, so make sure it is built, and ask
    // Cargo where it put the program: the test program's own folder differs
    // between Cargo versions.
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["build", "-p", "agentd", "--quiet", "--message-format=json"])
        .stderr(Stdio::inherit())
        .output()
        .expect("run cargo");
    assert!(out.status.success(), "could not build agentd");
    agentd_from_cargo_messages(&String::from_utf8_lossy(&out.stdout))
        .expect("cargo did not say where it put agentd")
}

/// The path of the `agentd` program in the output of
/// `cargo build --message-format=json`.
fn agentd_from_cargo_messages(messages: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "agentd")
        .filter(|m| m["target"]["kind"] == serde_json::json!(["bin"]))
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
}

#[test]
fn agentd_is_found_from_cargos_own_words() {
    let messages = [
        r#"{"reason":"compiler-artifact","target":{"name":"pikko-agent","kind":["lib"]},"executable":null}"#,
        r#"{"reason":"compiler-artifact","target":{"name":"agentd","kind":["bin"]},"executable":"/x/target/debug/agentd"}"#,
        r#"{"reason":"build-finished","success":true}"#,
        "not json at all",
    ]
    .join("\n");
    assert_eq!(
        agentd_from_cargo_messages(&messages),
        Some(PathBuf::from("/x/target/debug/agentd"))
    );
    assert_eq!(agentd_from_cargo_messages("{}"), None);
}

fn start() -> Daemon {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run").join("agentd.sock");
    let log = dir.path().join("agentd.log");
    let mut child = Command::new(agentd_binary())
        .arg("--socket")
        .arg(&socket)
        .arg("--fake-system")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).expect("agentd log"))
        .spawn()
        .expect("start agentd");
    // Generous: a busy CI machine can take a while to start a debug build.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !socket.exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!(
                "agentd exited early ({status}): {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
        }
        assert!(
            Instant::now() < deadline,
            "agentd did not start: {}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Daemon {
        child,
        socket,
        _dir: dir,
    }
}

fn pikko(socket: &Path, args: &[&str]) -> (i32, String) {
    let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--socket")
        .arg(socket)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
    )
}

fn approval_id(output: &str) -> String {
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Approval id:"))
        .expect("an approval id line")
        .trim()
        .to_string()
}

#[test]
fn simple_command_runs_without_a_model() {
    let d = start();
    let (code, out) = pikko(&d.socket, &["ask", "brightness up"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Set brightness to"), "{out}");
}

#[test]
fn cleanup_asks_then_undo_puts_back() {
    let d = start();
    let (code, out) = pikko(&d.socket, &["ask", "free up space"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Moves"), "{out}");
    let id = approval_id(&out);

    let (code, out) = pikko(&d.socket, &["approve", &id]);
    assert_eq!(code, 0, "{out}");

    // Approving the same request again must not run it again.
    let (code, _) = pikko(&d.socket, &["approve", &id]);
    assert_ne!(code, 0);

    let (code, out) = pikko(&d.socket, &["undo"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Put back"), "{out}");

    let (_, out) = pikko(&d.socket, &["history"]);
    assert!(out.contains("Moves"), "{out}");
}

#[test]
fn tiers_can_be_listed_and_changed_but_not_user_only() {
    let d = start();
    let (code, out) = pikko(&d.socket, &["tiers"]);
    assert_eq!(code, 0);
    assert!(out.contains("storage.delete"));
    let (code, _) = pikko(
        &d.socket,
        &["tiers", "set", "display.brightness", "asks", "first"],
    );
    assert_eq!(code, 0);
    // Brightness now needs approval.
    let (_, out) = pikko(&d.socket, &["ask", "brightness up"]);
    assert!(out.contains("Approval id:"), "{out}");
    let (code, _) = pikko(
        &d.socket,
        &["tiers", "set", "auth.password", "just_does_it"],
    );
    assert_ne!(code, 0);
}

#[test]
fn user_only_is_rejected_before_contacting_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--socket")
        .arg(dir.path().join("nope.sock"))
        .args(["tiers", "set", "display.brightness", "user_only"])
        .assert()
        .code(1)
        .stderr("Pick one of: just_does_it, asks_first, off.\n");
}

#[test]
fn missing_daemon_gives_a_plain_message() {
    let dir = tempfile::tempdir().unwrap();
    let (code, _) = pikko(&dir.path().join("nope.sock"), &["ask", "mute"]);
    assert_eq!(code, 1);
}

#[test]
fn emptying_the_recoverable_area_asks_and_says_it_cannot_be_undone() {
    let d = start();
    // Nothing has been moved aside yet.
    let (code, out) = pikko(&d.socket, &["empty-staging"]);
    assert_eq!(code, 2, "{out}");
    let (_, out) = pikko(&d.socket, &["ask", "free up space"]);
    let id = approval_id(&out);
    assert_eq!(pikko(&d.socket, &["approve", &id]).0, 0);

    let (code, out) = pikko(&d.socket, &["empty-staging"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("can't be undone"), "{out}");
    let id = approval_id(&out);
    let (code, _) = pikko(&d.socket, &["approve", &id]);
    assert_eq!(code, 0);
    // The cleanup can no longer be put back.
    let (code, _) = pikko(&d.socket, &["undo"]);
    assert_ne!(code, 0);
}

#[test]
fn device_only_switch_works_from_the_command_line() {
    let d = start();
    let (code, out) = pikko(&d.socket, &["device-only", "on"]);
    assert_eq!(code, 0, "{out}");
    let (code, _) = pikko(&d.socket, &["device-only", "off"]);
    assert_eq!(code, 0);
}

#[test]
fn control_sequences_from_the_daemon_never_reach_the_terminal() {
    let d = start();
    let downloads = d.socket.parent().unwrap().join("fake-home/Downloads");
    // The daemon seeds its pretend home just after it starts listening.
    let seeded = Instant::now() + Duration::from_secs(30);
    while !downloads.join("setup.deb").exists() {
        assert!(Instant::now() < seeded, "fake home was not seeded");
        std::thread::sleep(Duration::from_millis(20));
    }
    let evil = downloads.join("evil\u{1b}[2Jname.iso");
    std::fs::write(&evil, b"x").unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(&evil).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(60 * 86_400))
        .unwrap();
    let (code, out) = pikko(&d.socket, &["ask", "free up space"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("evilname.iso"), "{out}");
    assert!(
        !out.contains('\u{1b}'),
        "escape character reached the terminal"
    );
}

// ---- look, pending and screen-access (fake daemon with a canned reply) ----

use pikko_ipc::{PendingQuestion, Response, Where};
use std::io::{BufRead, Write};

/// Answers every request with `reply`, on a socket in a temporary folder.
fn canned(reply: Response) -> (PathBuf, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fake.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let line = serde_json::to_string(&reply).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut r = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            let _ = r.read_line(&mut req);
            let mut w = stream;
            let _ = writeln!(w, "{line}");
        }
    });
    (path, dir)
}

#[test]
fn look_prints_description_and_place() {
    let (sock, _d) = canned(Response::Looked {
        description: "A calculator window.".into(),
        place: Some(Where::Cloud),
    });
    let (code, out) = pikko(&sock, &["look"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "A calculator window.\n(looked using the cloud)\n");
    let (sock, _d) = canned(Response::Looked {
        description: "Mail.".into(),
        place: Some(Where::Device),
    });
    let (_, out) = pikko(&sock, &["look", "--window", "Mail"]);
    assert!(out.ends_with("(looked on this device)\n"), "{out}");
}

#[test]
fn look_needs_approval_exits_3_and_prints_the_command() {
    let id = uuid::Uuid::new_v4();
    let (sock, _d) = canned(Response::NeedsApproval {
        id,
        summary: "Let me look at your screen?".into(),
        details: vec!["It goes to the cloud.".into()],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Cloud),
    });
    let (code, out) = pikko(&sock, &["look"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("It goes to the cloud."), "{out}");
    assert!(out.contains(&format!("Run: pikko approve {id}")), "{out}");
}

fn two_questions() -> (uuid::Uuid, uuid::Uuid, Response) {
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let q = |id, s: &str, d: &[&str]| PendingQuestion {
        id,
        summary: s.into(),
        details: d.iter().map(|x| x.to_string()).collect(),
        approve_label: None,
        place: None,
    };
    (
        a,
        b,
        Response::Pending(vec![
            q(a, "Send the email?", &["To: Sam", "Subject: Hi"]),
            q(b, "Close Mail?", &[]),
        ]),
    )
}

#[test]
fn pending_prints_id_and_summary_lines() {
    let (a, b, resp) = two_questions();
    let (sock, _d) = canned(resp);
    let (code, out) = pikko(&sock, &["pending"]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        format!("{a}  Send the email?\n  To: Sam\n  Subject: Hi\n{b}  Close Mail?\n")
    );
}

#[test]
fn pending_ids_prints_only_ids() {
    let (a, b, resp) = two_questions();
    let (sock, _d) = canned(resp);
    let (_, out) = pikko(&sock, &["pending", "--ids"]);
    assert_eq!(out, format!("{a}\n{b}\n"));
}

#[test]
fn pending_empty_says_nothing_is_waiting() {
    let (sock, _d) = canned(Response::Pending(vec![]));
    let (code, out) = pikko(&sock, &["pending"]);
    assert_eq!(code, 0);
    assert_eq!(out, "Nothing is waiting for you.\n");
}

#[test]
fn screen_access_status_defaults_to_off() {
    // No settings tool on the path means the answer is off, never on.
    let empty = tempfile::tempdir().unwrap();
    let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .env("PATH", empty.path())
        .args(["screen-access", "status"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Screen access is off.\n"
    );
}

// ---- do and stop ----

/// Like `canned`, but also hands back every request line the fake daemon saw.
fn recording(
    reply: Response,
) -> (
    PathBuf,
    tempfile::TempDir,
    std::sync::mpsc::Receiver<String>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rec.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let line = serde_json::to_string(&reply).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut r = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            let _ = r.read_line(&mut req);
            let _ = tx.send(req.trim().to_string());
            let mut w = stream;
            let _ = writeln!(w, "{line}");
        }
    });
    (path, dir, rx)
}

fn goal_approval(id: uuid::Uuid) -> Response {
    Response::NeedsApproval {
        id,
        summary: "Let me do this on your screen?".into(),
        details: vec![
            "Goal: open the calculator".into(),
            "I will look at your screen.".into(),
        ],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Cloud),
    }
}

#[test]
fn do_prints_goal_details_and_the_approve_command_and_exits_3() {
    let id = uuid::Uuid::new_v4();
    let (sock, _d, rx) = recording(goal_approval(id));
    let (code, out) = pikko(&sock, &["do", "open the calculator"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("Goal: open the calculator"), "{out}");
    assert!(out.contains(&format!("Run: pikko approve {id}")), "{out}");
    let req: serde_json::Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
    assert_eq!(req["type"], "do");
    assert_eq!(req["goal"], "open the calculator");
    assert!(req.get("allow_while_shared").is_none(), "{req}");
    assert!(req.get("show_me").is_none(), "{req}");
}

#[test]
fn do_even_while_sharing_sets_the_flag() {
    let (sock, _d, rx) = recording(goal_approval(uuid::Uuid::new_v4()));
    let (code, _) = pikko(
        &sock,
        &["do", "--even-while-sharing", "open", "the", "calculator"],
    );
    assert_eq!(code, 3);
    let req: serde_json::Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
    assert_eq!(req["goal"], "open the calculator");
    assert_eq!(req["allow_while_shared"], true);
}

/// A fake daemon that answers `status` with `features` and anything else
/// with `reply`, and hands back every request line it saw.
fn with_features(
    features: &[&str],
    reply: Response,
) -> (
    PathBuf,
    tempfile::TempDir,
    std::sync::mpsc::Receiver<String>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lesson.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    // From JSON, so a field a later protocol adds needs no change here.
    let info: pikko_ipc::StatusInfo = serde_json::from_value(serde_json::json!({
        "protocol": pikko_ipc::PROTOCOL_VERSION,
        "version": "test",
        "device_only": false,
        "cloud_configured": true,
        "safe_mode": null,
        "locked": false,
        "features": features,
    }))
    .unwrap();
    let status = serde_json::to_string(&Response::Status(info)).unwrap();
    let line = serde_json::to_string(&reply).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut r = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            let _ = r.read_line(&mut req);
            let req = req.trim().to_string();
            let answer = if req == r#"{"type":"status"}"# {
                &status
            } else {
                &line
            };
            let _ = tx.send(req);
            let mut w = stream;
            let _ = writeln!(w, "{answer}");
        }
    });
    (path, dir, rx)
}

#[test]
fn pikko_do_show_me_parses() {
    let id = uuid::Uuid::new_v4();
    let (sock, _d, rx) = with_features(&["show_me"], goal_approval(id));
    let (code, out) = pikko(&sock, &["do", "--show-me", "export", "as", "PDF"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains(&format!("Run: pikko approve {id}")), "{out}");
    // It asks whether the assistant can, then sends the lesson.
    assert_eq!(rx.recv().unwrap(), r#"{"type":"status"}"#);
    assert_eq!(
        rx.recv().unwrap(),
        r#"{"type":"do","goal":"export as PDF","show_me":true}"#
    );
}

#[test]
fn show_me_is_never_sent_to_an_assistant_without_it() {
    // An older assistant would read it as an ordinary `do`, and act.
    let (sock, _d, rx) = with_features(&["prefs"], goal_approval(uuid::Uuid::new_v4()));
    let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--socket")
        .arg(&sock)
        .args(["do", "--show-me", "export as PDF"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "This version of Plutos can't show you the steps yet. Update Plutos and try again.\n"
    );
    assert_eq!(rx.recv().unwrap(), r#"{"type":"status"}"#);
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "no do is sent"
    );
}

#[test]
fn stop_with_no_session_says_nothing_to_stop() {
    let (sock, _d, rx) = recording(Response::Done {
        message: "There is nothing to stop.".into(),
        place: None,
        change_id: None,
        result: None,
    });
    let (code, out) = pikko(&sock, &["stop"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "There is nothing to stop.\n");
    assert_eq!(rx.recv().unwrap(), r#"{"type":"stop"}"#);
}

#[test]
fn unknown_flag_is_refused() {
    let (sock, _d, rx) = recording(goal_approval(uuid::Uuid::new_v4()));
    let (code, _) = pikko(&sock, &["do", "--sudo-mode", "open the calculator"]);
    assert_ne!(code, 0);
    assert_ne!(code, 3);
    assert!(
        rx.try_recv().is_err(),
        "nothing may be sent for an unknown flag"
    );
}

#[test]
fn decline_with_an_id_sends_decline() {
    let id = uuid::Uuid::new_v4();
    let (sock, _d, rx) = recording(Response::Done {
        message: "Okay, I won't.".into(),
        place: None,
        change_id: None,
        result: None,
    });
    let (code, out) = pikko(&sock, &["decline", &id.to_string()]);
    assert_eq!(code, 0, "{out}");
    let req: serde_json::Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
    assert_eq!(req["type"], "decline");
    assert_eq!(req["id"], id.to_string());
}

#[test]
fn version_flag_prints_the_crate_version() {
    let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "unexpected output: {stdout}"
    );
}

#[test]
fn completions_print_a_script_for_each_shell() {
    // Each shell gets its own kind of script, and it knows the commands.
    for (shell, marker) in [
        ("bash", "complete -F _pikko"),
        ("zsh", "#compdef pikko"),
        ("fish", "complete -c pikko"),
    ] {
        let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(out.status.success(), "{shell}: {out:?}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(
            stdout.contains(marker),
            "{shell}: no `{marker}` in\n{stdout}"
        );
        assert!(
            stdout.contains("device-only"),
            "{shell}: no `device-only` in\n{stdout}"
        );
    }
}

#[test]
fn completions_reject_an_unknown_shell() {
    let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .args(["completions", "tcsh"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

// ---- long approvals ----

fn ten_details(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("Detail {i}")).collect()
}

#[test]
fn do_says_how_many_details_it_left_out() {
    let id = uuid::Uuid::new_v4();
    let (sock, _d) = canned(Response::NeedsApproval {
        id,
        summary: "Let me do this on your screen?".into(),
        details: ten_details(10),
        not_run: vec!["Open Mail".into(), "Send it".into()],
        approve_label: None,
        place: Some(Where::Cloud),
    });
    let (code, out) = pikko(&sock, &["do", "open", "mail"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("  Detail 8\n"), "{out}");
    assert!(!out.contains("Detail 9"), "{out}");
    assert!(out.contains("  ...and 2 more\n"), "{out}");
    assert!(out.contains("Not run yet: Open Mail, Send it\n"), "{out}");
}

#[test]
fn look_with_a_short_approval_has_no_overflow_line() {
    let (sock, _d) = canned(Response::NeedsApproval {
        id: uuid::Uuid::new_v4(),
        summary: "Let me look at your screen?".into(),
        details: ten_details(8),
        not_run: vec![],
        approve_label: None,
        place: None,
    });
    let (_, out) = pikko(&sock, &["look"]);
    assert!(out.contains("Detail 8"), "{out}");
    assert!(!out.contains("more"), "{out}");
    assert!(!out.contains("Not run yet"), "{out}");
}

#[test]
fn pending_says_how_many_details_it_left_out() {
    let id = uuid::Uuid::new_v4();
    let (sock, _d) = canned(Response::Pending(vec![PendingQuestion {
        id,
        summary: "Clean up?".into(),
        details: ten_details(10),
        approve_label: None,
        place: None,
    }]));
    let (code, out) = pikko(&sock, &["pending"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  Detail 8\n"), "{out}");
    assert!(!out.contains("Detail 9"), "{out}");
    assert!(out.contains("  ...and 2 more\n"), "{out}");
}

#[test]
fn a_mistyped_approval_id_gets_plain_words() {
    for cmd in ["approve", "decline"] {
        let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
            .args([cmd, "not-an-id"])
            .output()
            .unwrap();
        assert_ne!(out.status.code(), Some(0), "{cmd}");
        assert!(out.stdout.is_empty(), "{cmd}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("That isn't an approval id. Run pikko pending to see them."),
            "{cmd}: {err}"
        );
        assert!(!err.contains("urn:uuid"), "{cmd}: {err}");
    }
}

#[test]
fn declining_something_already_approved_is_not_okay() {
    let d = start();
    let (_, out) = pikko(&d.socket, &["ask", "free up space"]);
    let id = approval_id(&out);
    let (code, out) = pikko(&d.socket, &["approve", &id]);
    assert_eq!(code, 0, "{out}");
    let decline = |id: &str| {
        let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
            .arg("--socket")
            .arg(&d.socket)
            .args(["decline", id])
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // It was carried out: not "Okay, I won't do that.", and not "nothing was changed".
    let (code, out, err) = decline(&id);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("nothing to decline"), "{err}");
    assert!(!err.contains("nothing was changed"), "{err}");
    // And an id nobody was asked about.
    let (code, _, err) = decline(&uuid::Uuid::new_v4().to_string());
    assert_eq!(code, Some(1), "{err}");
}

// ---- pikko models set ----

fn models_set(home: &Path, args: &[&str]) -> std::process::Output {
    assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
        .env("HOME", home)
        .args(["models", "set"])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn models_set_writes_the_file_and_says_okay() {
    let home = tempfile::tempdir().unwrap();
    let out = models_set(home.path(), &["cloud_vision_model", "acme/vision-1"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Okay, cloud_vision_model is now acme/vision-1.\n"
    );
    assert!(out.stderr.is_empty());
    let file = std::fs::read_to_string(home.path().join(".config/pikko/models.toml")).unwrap();
    assert!(file.contains("cloud_vision_model"), "{file}");
    assert!(file.contains("acme/vision-1"), "{file}");
}

#[test]
fn models_set_with_an_unknown_key_says_so_on_stderr_and_exits_2() {
    let home = tempfile::tempdir().unwrap();
    let out = models_set(home.path(), &["nonsense_model", "x"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("I only know cloud_vision_model and local_agent_model"),
        "{err}"
    );
    assert!(!home.path().join(".config/pikko/models.toml").exists());
}

// ---- pikko pending, with approvals the assistant holds ----

/// A fake daemon that answers `pending` with `screen` and `pending_approvals`
/// with `held` (or, like an older assistant, with an error when `old`).
fn pending_daemon(
    screen: Vec<PendingQuestion>,
    held: Vec<PendingQuestion>,
    old: bool,
) -> (PathBuf, tempfile::TempDir) {
    pending_daemon_answering(screen, held, move || {
        if old {
            Response::Error {
                message: "I didn't understand that request.".into(),
            }
        } else {
            Response::Pending(vec![])
        }
    })
}

/// Like `pending_daemon`; `held_reply` answers `pending_approvals` when it is
/// not the list (the list answers when `held_reply` gives `Pending([])` and
/// `held` is not empty).
fn pending_daemon_answering(
    screen: Vec<PendingQuestion>,
    held: Vec<PendingQuestion>,
    held_reply: impl Fn() -> Response + Send + 'static,
) -> (PathBuf, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut r = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            let _ = r.read_line(&mut req);
            let reply = if req.contains("pending_approvals") {
                match held_reply() {
                    Response::Pending(_) => Response::Pending(held.clone()),
                    other => other,
                }
            } else {
                Response::Pending(screen.clone())
            };
            let mut w = stream;
            let _ = writeln!(w, "{}", serde_json::to_string(&reply).unwrap());
        }
    });
    (path, dir)
}

fn question(id: uuid::Uuid, summary: &str) -> PendingQuestion {
    PendingQuestion {
        id,
        summary: summary.into(),
        details: vec![],
        approve_label: None,
        place: None,
    }
}

#[test]
fn pending_lists_approvals_the_assistant_holds_with_the_screen_questions() {
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let (sock, _d) = pending_daemon(
        vec![question(a, "Click Send?")],
        vec![question(b, "Move 12 files?")],
        false,
    );
    let (code, out) = pikko(&sock, &["pending"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, format!("{b}  Move 12 files?\n{a}  Click Send?\n"));
    let (_, out) = pikko(&sock, &["pending", "--ids"]);
    assert_eq!(out, format!("{b}\n{a}\n"));
}

#[test]
fn pending_works_with_an_assistant_that_has_no_approvals_list() {
    let a = uuid::Uuid::new_v4();
    let (sock, _d) = pending_daemon(vec![question(a, "Click Send?")], vec![], true);
    let (code, out) = pikko(&sock, &["pending"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, format!("{a}  Click Send?\n"));
    let (sock, _d) = pending_daemon(vec![], vec![], true);
    let (_, out) = pikko(&sock, &["pending"]);
    assert_eq!(out, "Nothing is waiting for you.\n");
}

#[test]
fn pending_does_not_list_a_question_twice() {
    let a = uuid::Uuid::new_v4();
    let (sock, _d) = pending_daemon(vec![question(a, "Same")], vec![question(a, "Same")], false);
    let (_, out) = pikko(&sock, &["pending", "--ids"]);
    assert_eq!(out, format!("{a}\n"));
}

#[test]
fn pending_finds_a_cleanup_that_is_waiting_for_an_ok() {
    let d = start();
    let (_, out) = pikko(&d.socket, &["ask", "free up space"]);
    let id = approval_id(&out);
    let (code, out) = pikko(&d.socket, &["pending", "--ids"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, format!("{id}\n"));
    let (_, out) = pikko(&d.socket, &["pending"]);
    assert!(out.starts_with(&id), "{out}");
    // Answered, it is no longer listed.
    pikko(&d.socket, &["approve", &id]);
    let (_, out) = pikko(&d.socket, &["pending"]);
    assert_eq!(out, "Nothing is waiting for you.\n");
}

#[test]
fn pending_says_so_when_the_approvals_cannot_be_listed() {
    // Not "Nothing is waiting for you": an approval may be waiting.
    let a = uuid::Uuid::new_v4();
    for failure in [
        Response::Refused {
            message: "That isn't allowed now.".into(),
            place: None,
        },
        Response::Error {
            message: "Something went wrong.".into(),
        },
    ] {
        let (sock, _d) =
            pending_daemon_answering(vec![], vec![question(a, "x")], move || failure.clone());
        let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_pikko"))
            .arg("--socket")
            .arg(&sock)
            .arg("pending")
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_ne!(out.status.code(), Some(0), "{said}");
        assert!(!said.contains("Nothing is waiting"), "{said}");
        assert!(!said.is_empty());
    }
}

// ---- output that can't be written ----

/// A fake daemon that waits for `go` before it answers, so the test can
/// close the reader first.
fn slow_daemon(reply: Response) -> (PathBuf, tempfile::TempDir, std::sync::mpsc::Sender<()>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slow.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let line = serde_json::to_string(&reply).unwrap();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut r = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            let _ = r.read_line(&mut req);
            let _ = wait.recv();
            let mut w = stream;
            let _ = writeln!(w, "{line}");
        }
    });
    (path, dir, go)
}

fn history_item(summary: String) -> pikko_ipc::HistoryItem {
    pikko_ipc::HistoryItem {
        at_unix: 0,
        summary,
        undoable: false,
        change_id: None,
        kind: None,
        by: None,
    }
}

fn many_history_lines() -> Response {
    Response::History(
        (0..2000)
            .map(|i| history_item(format!("Change {i}")))
            .collect(),
    )
}

/// Runs `pikko args` with `reply` from a fake daemon and its output pipe
/// already closed; returns the exit code and what it said on stderr.
fn run_into_a_closed_pipe(reply: Response, args: &[&str]) -> (Option<i32>, String) {
    let (sock, _d, go) = slow_daemon(reply);
    let mut child = Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--socket")
        .arg(&sock)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Like `pikko ... | head -0`: the reader is gone before the answer.
    drop(child.stdout.take());
    go.send(()).unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_closed_pipe_stops_quietly() {
    let (code, err) = run_into_a_closed_pipe(many_history_lines(), &["history"]);
    assert!(!err.contains("panicked"), "{err}");
    assert_eq!(code, Some(0), "{err}");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn a_closed_pipe_keeps_the_exit_code_the_command_would_give() {
    // Waiting for an OK is 3, and a refusal is 2, with or without a reader.
    let approval = Response::NeedsApproval {
        id: uuid::Uuid::new_v4(),
        summary: "Let me do this on your screen?".into(),
        details: (1..=10).map(|i| format!("Detail {i}")).collect(),
        not_run: vec![],
        approve_label: None,
        place: None,
    };
    let (code, err) = run_into_a_closed_pipe(approval, &["do", "open", "mail"]);
    assert_eq!(code, Some(3), "{err}");
    assert!(err.is_empty(), "{err}");
    let refused = Response::Refused {
        message: "No.".into(),
        place: None,
    };
    let (code, err) = run_into_a_closed_pipe(refused, &["ask", "something"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn a_closed_standard_error_does_not_panic_either() {
    // Nothing is listening, so pikko has an error to print on stderr.
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--socket")
        .arg(dir.path().join("none.sock"))
        .arg("history")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    // Give it time to hit the closed pipe, as `2>&1 | head -1` would.
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{:?}", out.status);
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_gets_a_plain_message() {
    let (sock, _d) = canned(Response::History(vec![history_item("One".into())]));
    let out = Command::new(env!("CARGO_BIN_EXE_pikko"))
        .arg("--socket")
        .arg(&sock)
        .arg("history")
        .stdout(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "{err}");
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("no space left"), "{err}");
}
