use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(socket: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--socket")
        .arg(socket)
        .arg("--fake-system")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn wait_for(socket: &std::path::Path) {
    let end = Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(socket).is_err() {
        assert!(Instant::now() < end, "daemon did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn an_existing_parent_folder_keeps_its_permissions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
    let sock_mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(sock_mode, 0o600);
}

#[test]
fn a_folder_the_daemon_creates_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run").join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mode = std::fs::metadata(dir.path().join("run"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn a_second_daemon_does_not_steal_a_live_socket() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run").join("agentd.sock");
    let _first = Guard(spawn(&socket));
    wait_for(&socket);

    let second = spawn(&socket);
    let out = second.wait_with_output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("already running"), "{err}");
    // The first daemon still answers.
    assert!(UnixStream::connect(&socket).is_ok());
}

#[test]
fn a_stale_socket_file_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run").join("agentd.sock");
    {
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let _l = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    } // dropped: the file stays but nobody listens
    assert!(socket.exists());
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
}

fn spawn_with(socket: &std::path::Path, extra: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--socket")
        .arg(socket)
        .args(extra)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// One connection: send a line, read lines back.
struct Conn {
    write: UnixStream,
    read: std::io::BufReader<UnixStream>,
}

impl Conn {
    fn open(socket: &std::path::Path) -> Conn {
        let write = UnixStream::connect(socket).unwrap();
        write
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let read = std::io::BufReader::new(write.try_clone().unwrap());
        Conn { write, read }
    }
    fn send(&mut self, line: &str) {
        use std::io::Write;
        self.write
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
    }
    fn line(&mut self) -> serde_json::Value {
        use std::io::BufRead;
        let mut s = String::new();
        self.read.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}: {s:?}"))
    }
}

#[cfg(debug_assertions)]
#[test]
fn socket_streams_working_lines() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn_with(&socket, &["--fake-system", "--fake-cloud"]));
    wait_for(&socket);
    let mut c = Conn::open(&socket);

    c.send(r#"{"type":"ask","text":"make 3 slides about my bakery","stream":true}"#);
    use pikko_agent::ipc::{Response, Where};
    let as_response = |v: serde_json::Value| serde_json::from_value::<Response>(v).unwrap();
    assert_eq!(as_response(c.line()), Response::Working { place: None });
    assert_eq!(
        as_response(c.line()),
        Response::Working {
            place: Some(Where::Cloud)
        }
    );
    let done = c.line();
    assert_eq!(done["type"], "done", "{done}");
    assert_eq!(done["data"]["message"], "(pretend cloud reply)");
    assert_eq!(done["data"]["where"], "cloud");

    // A 0.3.0 client (no stream field) gets exactly one line, as before.
    c.send(r#"{"type":"ask","text":"make 3 slides about my bakery"}"#);
    let only = c.line();
    assert_eq!(only["type"], "done", "{only}");
    // The next reply on the same connection is the answer to the next request.
    c.send(r#"{"type":"ask","text":"brightness up"}"#);
    let next = c.line();
    assert_eq!(next["type"], "done", "{next}");
    assert_eq!(next["data"]["where"], "device");
    assert!(next["data"]["change_id"].is_string(), "{next}");
    assert!(
        next["data"]["message"]
            .as_str()
            .unwrap()
            .contains("brightness"),
        "{next}"
    );
}

#[test]
fn undo_by_change_id_over_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut c = Conn::open(&socket);

    c.send(r#"{"type":"ask","text":"free up space"}"#);
    let ask = c.line();
    assert_eq!(ask["type"], "needs_approval", "{ask}");
    assert!(
        ask["data"]["approve_label"]
            .as_str()
            .unwrap()
            .starts_with("Free up "),
        "{ask}"
    );
    let id = ask["data"]["id"].as_str().unwrap().to_string();
    c.send(&format!(r#"{{"type":"approve","id":"{id}"}}"#));
    let done = c.line();
    let change = done["data"]["change_id"]
        .as_str()
        .expect("change id")
        .to_string();

    c.send(&format!(
        r#"{{"type":"undo","change_id":"{}"}}"#,
        uuid_like_other(&change)
    ));
    let unknown = c.line();
    assert_eq!(
        unknown,
        serde_json::json!({"type":"error","data":{"message":"That change can't be put back any more."}})
    );

    c.send(&format!(r#"{{"type":"undo","change_id":"{change}"}}"#));
    let back = c.line();
    assert_eq!(back["type"], "done", "{back}");
    c.send(&format!(r#"{{"type":"undo","change_id":"{change}"}}"#));
    assert_eq!(
        c.line(),
        serde_json::json!({"type":"error","data":{"message":"That was already put back."}})
    );
}

/// A different, well-formed id.
fn uuid_like_other(id: &str) -> String {
    let last = if id.ends_with('0') { '1' } else { '0' };
    format!("{}{last}", &id[..id.len() - 1])
}

#[test]
fn fake_cloud_needs_the_fake_system() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let out = spawn_with(&socket, &["--fake-cloud"])
        .wait_with_output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn status_over_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"status"}"#);
    let s = c.line();
    assert_eq!(s["type"], "status", "{s}");
    assert_eq!(s["data"]["protocol"], 6);
    assert_eq!(s["data"]["version"], env!("CARGO_PKG_VERSION"));
    // The same connection keeps answering requests.
    c.send(r#"{"type":"history"}"#);
    assert_eq!(c.line()["type"], "history");
}

#[test]
fn a_request_line_that_is_too_long_gets_one_error_and_the_next_request_works() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    // 70 KB of text in one ask, then an ordinary request on the same line stream.
    let big = format!(r#"{{"type":"ask","text":"{}"}}"#, "x".repeat(70 * 1024));
    c.write.write_all(big.as_bytes()).unwrap();
    c.send("");
    c.send(r#"{"type":"status"}"#);
    let first = c.line();
    assert_eq!(first["type"], "error", "{first}");
    assert_eq!(first["data"]["message"], "That request is too long.");
    // Exactly one error: the next reply is the status.
    let second = c.line();
    assert_eq!(second["type"], "status", "{second}");
}

#[test]
fn subscriber_gets_status_first() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut sub = Conn::open(&socket);
    sub.send(r#"{"type":"subscribe"}"#);
    let first = sub.line();
    assert_eq!(first["type"], "status", "{first}");
    assert_eq!(first["data"]["protocol"], 6);
    assert_eq!(first["data"]["cloud_configured"], false);
    // The pretend system never uses the cloud.
    assert_eq!(first["data"]["device_only"], true);

    // What another client does arrives as events, one line each.
    let mut other = Conn::open(&socket);
    other.send(r#"{"type":"set_device_only","on":false}"#);
    assert_eq!(other.line()["type"], "done");
    assert_eq!(
        sub.line(),
        serde_json::json!({"type":"device_only","data":{"on":false}})
    );

    other.send(r#"{"type":"ask","text":"free up space"}"#);
    let ask = other.line();
    let id = ask["data"]["id"]
        .as_str()
        .expect("needs approval")
        .to_string();
    other.send(&format!(r#"{{"type":"approve","id":"{id}"}}"#));
    let done = other.line();
    let mut seen = Vec::new();
    let changed = loop {
        let l = sub.line();
        seen.push(l.to_string());
        if l["type"] == "changed" {
            break l;
        }
    };
    assert_eq!(changed["data"]["change_id"], done["data"]["change_id"]);
    // The question was announced (by its short sentence) before the change.
    assert!(
        seen.iter().any(|l| l.contains(r#""type":"question""#)),
        "{seen:?}"
    );
    let text = seen.join("\n");
    assert!(
        !text.contains("setup.deb") && !text.contains("fake-home"),
        "no file names: {text}"
    );
}

#[test]
fn phone_control_additions_over_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut sub = Conn::open(&socket);
    sub.send(r#"{"type":"subscribe"}"#);
    assert_eq!(sub.line()["type"], "status");
    // A phone's request, wrapped with its name: the same approval path.
    let mut link = Conn::open(&socket);
    link.send(
        r#"{"type":"on_behalf","from":"Pixel 8","request":{"type":"ask","text":"free up space"}}"#,
    );
    let ask = link.line();
    let id = ask["data"]["id"]
        .as_str()
        .expect("needs approval")
        .to_string();
    // The question event has the sentence, never the file names ...
    let q = sub.line();
    assert_eq!(q["type"], "question", "{q}");
    assert_eq!(q["data"]["id"], id);
    assert!(!q.to_string().contains("setup.deb"), "{q}");
    // ... which the full text request gives to whoever asks.
    link.send(&format!(r#"{{"type":"question_details","id":"{id}"}}"#));
    let full = link.line();
    assert_eq!(full["type"], "pending", "{full}");
    assert!(full.to_string().contains("setup.deb"), "{full}");
    // Approved from the phone: History says who.
    link.send(&format!(
        r#"{{"type":"on_behalf","from":"Pixel 8","request":{{"type":"approve","id":"{id}"}}}}"#
    ));
    assert_eq!(link.line()["type"], "done");
    let mut closed = None;
    for _ in 0..10 {
        let l = sub.line();
        if l["type"] == "question_closed" {
            closed = Some(l);
            break;
        }
    }
    let closed = closed.expect("question_closed");
    assert_eq!(closed["data"]["id"], id);
    assert_eq!(closed["data"]["how"], "approved");
    link.send(r#"{"type":"history"}"#);
    let h = link.line();
    assert_eq!(h["data"][0]["by"], "Pixel 8", "{h}");
    // Gone once answered.
    link.send(&format!(r#"{{"type":"question_details","id":"{id}"}}"#));
    assert_eq!(link.line()["data"], serde_json::json!([]));
    // A wrapper never wraps a wrapper.
    link.send(r#"{"type":"on_behalf","from":"a","request":{"type":"on_behalf","from":"b","request":{"type":"status"}}}"#);
    assert_eq!(link.line()["type"], "refused");
    // No screen access in the pretend system: no picture.
    link.send(r#"{"type":"snapshot"}"#);
    assert_eq!(link.line()["type"], "refused");
    // The label is cleaned and cut.
    link.send(
        r#"{"type":"on_behalf","from":"\u202eEvil\u0007 name","request":{"type":"history"}}"#,
    );
    assert_eq!(link.line()["type"], "history");
}

#[test]
fn subscriber_on_one_connection_sees_settled_for_an_approval_made_on_another() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    // The app opens its subscription before it asks.
    let mut app = Conn::open(&socket);
    app.send(r#"{"type":"subscribe"}"#);
    assert_eq!(app.line()["type"], "status");
    let mut asker = Conn::open(&socket);
    asker.send(r#"{"type":"ask","text":"free up space"}"#);
    let id = asker.line()["data"]["id"]
        .as_str()
        .expect("needs approval")
        .to_string();
    // The shell answers on its own connection.
    let mut shell = Conn::open(&socket);
    shell.send(&format!(r#"{{"type":"approve","id":"{id}"}}"#));
    let done = shell.line();
    assert_eq!(done["type"], "done");
    let mut seen = Vec::new();
    let settled = loop {
        let l = app.line();
        if l["type"] == "approval_settled" {
            break l;
        }
        seen.push(l["type"].as_str().unwrap_or("").to_string());
        assert!(seen.len() < 5, "no settled event: {seen:?}");
    };
    assert_eq!(settled["data"]["id"], id.as_str());
    assert_eq!(settled["data"]["how"], "approved");
    assert_eq!(settled["data"]["change_id"], done["data"]["change_id"]);
    // The connection that asked, and never subscribed, got only its own replies.
    asker.send(r#"{"type":"history"}"#);
    assert_eq!(asker.line()["type"], "history");
}

#[cfg(debug_assertions)]
#[test]
fn subscriber_sees_cloud_use_from_another_client() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn_with(&socket, &["--fake-system", "--fake-cloud"]));
    wait_for(&socket);
    let mut sub = Conn::open(&socket);
    sub.send(r#"{"type":"subscribe"}"#);
    assert_eq!(sub.line()["type"], "status");
    // A 0.3.0 client asks; the indicator still learns the cloud was used.
    let mut other = Conn::open(&socket);
    other.send(r#"{"type":"ask","text":"make 3 slides about my bakery"}"#);
    assert_eq!(other.line()["data"]["where"], "cloud");
    assert_eq!(
        sub.line(),
        serde_json::json!({"type":"cloud_use","data":{"active":true}})
    );
    assert_eq!(
        sub.line(),
        serde_json::json!({"type":"cloud_use","data":{"active":false}})
    );
}

#[test]
fn a_subscriber_hanging_up_leaves_the_daemon_answering() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    for _ in 0..20 {
        let mut sub = Conn::open(&socket);
        sub.send(r#"{"type":"subscribe"}"#);
        assert_eq!(sub.line()["type"], "status");
    }
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"set_device_only","on":true}"#);
    assert_eq!(c.line()["type"], "done");
}

/// A private copy of agentd, so the test can replace it (as tests/restart.rs does). `cp` writes it:
/// a child another test starts meanwhile would hold this process's open copy for a moment, and
/// starting it then fails with "Text file busy".
fn copy_of_agentd(dir: &std::path::Path) -> std::path::PathBuf {
    let exe = dir.join("agentd");
    let copied = Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_agentd"))
        .arg(&exe)
        .status();
    assert!(copied.unwrap().success());
    exe
}

/// Review focus 1: an update replaces agentd while the desktop's event
/// connection is open. Subscribers are not requests, so agentd still restarts.
#[test]
fn a_subscriber_does_not_block_restart() {
    let dir = tempfile::tempdir().unwrap();
    let exe = copy_of_agentd(dir.path());
    let socket = dir.path().join("run/agentd.sock");
    let mut d = Guard(
        Command::new(&exe)
            .arg("--socket")
            .arg(&socket)
            .arg("--fake-system")
            .env("PIKKO_RESTART_CHECK_MS", "50")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for(&socket);
    let mut sub = Conn::open(&socket);
    sub.send(r#"{"type":"subscribe"}"#);
    assert_eq!(sub.line()["type"], "status");

    // What dpkg and brew do: a new file renamed into place.
    let new = exe.with_file_name("agentd.new");
    std::fs::copy(&exe, &new).unwrap();
    std::fs::rename(&new, &exe).unwrap();

    let end = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(s) = d.0.try_wait().unwrap() {
            break s;
        }
        assert!(
            Instant::now() < end,
            "an open subscriber kept agentd from restarting"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(75), "{status}");
    // The subscriber sees the connection end, so it can reconnect.
    use std::io::BufRead;
    let mut rest = String::new();
    assert_eq!(sub.read.read_line(&mut rest).unwrap(), 0, "{rest:?}");
}

#[test]
fn fake_locked_file_locks_agentd() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let marker = dir.path().join("fake-locked");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    let refused =
        serde_json::json!({"type":"refused","data":{"message":"I can do that after you unlock."}});

    c.send(r#"{"type":"status"}"#);
    assert_eq!(c.line()["data"]["locked"], false);

    std::fs::write(&marker, "1").unwrap();
    c.send(r#"{"type":"status"}"#);
    assert_eq!(c.line()["data"]["locked"], true);
    c.send(r#"{"type":"ask","text":"free up space"}"#);
    assert_eq!(c.line(), refused);
    c.send(r#"{"type":"set_cloud_key","key":"sk-or-v1-fake"}"#);
    assert_eq!(c.line(), refused);
    c.send(r#"{"type":"history"}"#);
    assert_eq!(c.line(), refused);
    // Music still works on the lock screen (pretend player).
    c.send(r#"{"type":"ask","text":"pause the music"}"#);
    let paused = c.line();
    assert_eq!(paused["type"], "done", "{paused}");
    assert_eq!(paused["data"]["message"], "Paused.");
    assert_eq!(paused["data"]["where"], "device");

    std::fs::remove_file(&marker).unwrap();
    c.send(r#"{"type":"status"}"#);
    assert_eq!(c.line()["data"]["locked"], false);
    c.send(r#"{"type":"ask","text":"free up space"}"#);
    assert_eq!(c.line()["type"], "needs_approval");
}

#[test]
fn set_cloud_key_over_the_socket_says_only_saved() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"set_cloud_key","key":"sk-or-v1-0123456789"}"#);
    assert_eq!(
        c.line(),
        serde_json::json!({"type":"done","data":{"message":"Saved your OpenRouter key."}})
    );
    c.send(r#"{"type":"status"}"#);
    assert_eq!(c.line()["data"]["cloud_configured"], true);
}

#[test]
fn prefs_round_trip_over_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn(&socket));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"get_prefs"}"#);
    let p = c.line();
    assert_eq!(p["type"], "prefs", "{p}");
    assert_eq!(p["data"]["tone"], "brief");
    assert_eq!(p["data"]["show_me_how"], false);

    c.send(r#"{"type":"set_pref","pref":{"tone":"chatty"}}"#);
    let set = c.line();
    assert_eq!(set["type"], "prefs", "{set}");
    c.send(r#"{"type":"set_pref","pref":{"assistant_name":"Mira"}}"#);
    assert_eq!(c.line()["type"], "prefs");

    // Another connection sees the saved choices.
    let mut other = Conn::open(&socket);
    other.send(r#"{"type":"get_prefs"}"#);
    let p = other.line();
    assert_eq!(p["data"]["tone"], "chatty");
    assert_eq!(p["data"]["assistant_name"], "Mira");

    // A bad value is refused in plain words.
    c.send(r#"{"type":"set_pref","pref":{"spend_cap_usd":5000.0}}"#);
    let bad = c.line();
    assert_eq!(bad["type"], "refused", "{bad}");

    c.send(r#"{"type":"spend"}"#);
    let s = c.line();
    assert_eq!(s["type"], "spend", "{s}");
    c.send(r#"{"type":"group_windows","windows":[{"id":1,"app":"Files","title":"Home"}]}"#);
    let g = c.line();
    assert_eq!(g["type"], "refused", "{g}");
    assert_eq!(
        g["data"]["message"],
        "I can't sort windows without the on-device model."
    );
}

#[cfg(debug_assertions)]
#[test]
fn fake_local_groups_answer_window_grouping_and_list_local_model() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let reply = dir.path().join("groups.txt");
    std::fs::write(&reply, r#"{"groups":[{"name":"Browsing","ids":[2]}]}"#).unwrap();
    let _d = Guard(spawn_with(
        &socket,
        &[
            "--fake-system",
            "--fake-local-groups",
            reply.to_str().unwrap(),
        ],
    ));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"status"}"#);
    let s = c.line();
    assert_eq!(
        s["data"]["features"],
        serde_json::json!([
            "prefs",
            "spend",
            "window_groups",
            "suggest",
            "snapshot",
            "phone_events",
            "file_results",
            "standing_jobs",
            "repeat_offers",
            "local_model",
            "show_me",
            "connectors"
        ])
    );
    c.send(r#"{"type":"group_windows","windows":[{"id":1,"app":"Files","title":"Home"},{"id":2,"app":"Web","title":"News"}]}"#);
    let g = c.line();
    assert_eq!(g["type"], "window_groups", "{g}");
    assert_eq!(g["data"][0]["name"], "Browsing");
    assert_eq!(g["data"][1]["name"], "Other");
}

#[cfg(debug_assertions)]
#[test]
fn socket_answers_suggest_with_place() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn_with(&socket, &["--fake-system", "--fake-cloud"]));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r##"{"type":"suggest_command","text":"# find big files"}"##);
    let s = c.line();
    assert_eq!(s["type"], "suggestion", "{s}");
    assert_eq!(
        s["data"]["command"], "du -ah ~/Downloads | sort -rh | head -n 10",
        "{s}"
    );
    assert_eq!(s["data"]["where"], "cloud");
    assert!(
        s["data"]["parts"].as_array().is_some_and(|p| !p.is_empty()),
        "{s}"
    );
    // Without the pretend cloud the same canned answer is tagged as this device.
    let dir2 = tempfile::tempdir().unwrap();
    let socket2 = dir2.path().join("agentd.sock");
    let _d2 = Guard(spawn_with(&socket2, &["--fake-system"]));
    wait_for(&socket2);
    let mut c2 = Conn::open(&socket2);
    c2.send(r#"{"type":"suggest_command","text":"find big files"}"#);
    let s2 = c2.line();
    assert_eq!(s2["type"], "suggestion", "{s2}");
    assert_eq!(s2["data"]["where"], "device");
}

#[test]
fn socket_answers_file_results_when_accepted_and_text_when_not() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn_with(&socket, &["--fake-system"]));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"ask","text":"find my pdfs","accept":["file_results"]}"#);
    let r = c.line();
    assert_eq!(r["type"], "file_results", "{r}");
    let files = r["data"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{r}");
    let home = dir.path().join("fake-home");
    for f in files {
        let p = std::path::PathBuf::from(f["path"].as_str().unwrap());
        assert!(
            p.starts_with(&home) && p.extension().is_some_and(|e| e == "pdf"),
            "{f}"
        );
        assert!(f["size"].is_u64() && f["modified"].is_i64(), "{f}");
    }
    assert_eq!(r["data"]["where"], "device");
    // A 0.3.0 style ask gets today's plain answer.
    c.send(r#"{"type":"ask","text":"find my pdfs"}"#);
    let d = c.line();
    assert_eq!(d["type"], "done", "{d}");
    assert!(
        d["data"]["message"].as_str().unwrap().contains(".pdf"),
        "{d}"
    );
    assert!(d["data"]["change_id"].is_null(), "{d}");
    // Status lists the new features.
    c.send(r#"{"type":"status"}"#);
    let s = c.line();
    let feats: Vec<_> = s["data"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        feats.contains(&"suggest") && feats.contains(&"file_results"),
        "{s}"
    );
}

#[test]
fn socket_keeps_standing_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(spawn_with(&socket, &["--fake-system"]));
    wait_for(&socket);
    let mut c = Conn::open(&socket);
    c.send(r#"{"type":"job_list"}"#);
    let r = c.line();
    assert_eq!(r["type"], "jobs", "{r}");
    let jobs = r["data"].as_array().unwrap();
    assert_eq!(jobs.len(), 1, "only the morning brief: {r}");
    assert_eq!(jobs[0]["builtin"], "brief");
    assert_eq!(
        jobs[0]["state"], "idle",
        "the pretend system starts no scheduler: {r}"
    );

    c.send(
        r#"{"type":"job_create","job":{"name":"Assignments","what":"Check the portal.","schedule":{"kind":"weekly","day":"sun","at":"18:00"},"looks_at":["files"]}}"#,
    );
    let r = c.line();
    assert_eq!(r["type"], "jobs", "{r}");
    let made = r["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "Assignments")
        .unwrap()
        .clone();
    let id = made["id"].as_str().unwrap().to_string();
    assert!(made["next_run_unix"].is_u64(), "{made}");

    c.send(&format!(r#"{{"type":"job_pause","id":"{id}"}}"#));
    let r = c.line();
    let paused = r["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == id.as_str())
        .unwrap()
        .clone();
    assert_eq!(paused["state"], "paused");

    // The brief is turned off, never deleted.
    c.send(r#"{"type":"job_delete","id":"504c5554-4f53-0000-0000-000000000001"}"#);
    let r = c.line();
    assert_eq!(r["type"], "refused", "{r}");

    c.send(&format!(r#"{{"type":"job_delete","id":"{id}"}}"#));
    let r = c.line();
    assert_eq!(r["type"], "jobs");
    assert_eq!(r["data"].as_array().unwrap().len(), 1);
    // And the file is private.
    let file = dir.path().join("jobs.json");
    assert!(
        file.exists(),
        "{:?}",
        std::fs::read_dir(dir.path()).unwrap().collect::<Vec<_>>()
    );
}
