//! Agent mode through the real agentd (the pretend system, debug builds): a
//! standing "tidy my Downloads" job moves files and makes a folder, one review
//! lists them, Undo one / Undo all / Accept all work, and a kill in the middle
//! of a run leaves every file moved or not.
#![cfg(debug_assertions)]

use std::io::{BufRead, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Rig {
    dir: tempfile::TempDir,
    script: PathBuf,
}

impl Rig {
    fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        Rig {
            script: dir.path().join("script.json"),
            dir,
        }
    }
    fn socket(&self) -> PathBuf {
        self.dir.path().join("run").join("agentd.sock")
    }
    fn home(&self) -> PathBuf {
        self.dir.path().join("run").join("fake-home")
    }
    fn spawn(&self, failpoint: Option<&str>) -> Guard {
        let mut c = Command::new(env!("CARGO_BIN_EXE_agentd"));
        c.arg("--socket")
            .arg(self.socket())
            .arg("--fake-system")
            .env("PIKKO_AGENT_MODE", "1")
            .env("PIKKO_TEST_AGENT_JOBS", "1")
            .env("PIKKO_TEST_JOB_SCRIPT", &self.script)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(f) = failpoint {
            c.env("PIKKO_JOURNAL_FAILPOINT", f);
        }
        let g = Guard(c.spawn().unwrap());
        let end = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(self.socket()).is_err() {
            assert!(Instant::now() < end, "daemon did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        g
    }
    fn conn(&self) -> Conn {
        let write = UnixStream::connect(self.socket()).unwrap();
        write
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let read = std::io::BufReader::new(write.try_clone().unwrap());
        Conn { write, read }
    }
    /// Puts three PDFs in Downloads and a script that tidies them.
    fn seed(&self) {
        let d = self.home().join("Downloads");
        std::fs::create_dir_all(&d).unwrap();
        for n in ["a.pdf", "b.pdf", "c.pdf"] {
            std::fs::write(d.join(n), n.as_bytes()).unwrap();
        }
        let to = self.home().join("Documents/PDFs");
        let moves: Vec<Value> = ["a.pdf", "b.pdf", "c.pdf"]
            .iter()
            .map(|n| json!({"from": d.join(n), "to_folder": to}))
            .collect();
        std::fs::write(
            &self.script,
            serde_json::to_vec(&json!([{"tool": "files.move", "args": {"moves": moves}}])).unwrap(),
        )
        .unwrap();
    }
}

struct Conn {
    write: UnixStream,
    read: std::io::BufReader<UnixStream>,
}

impl Conn {
    fn send(&mut self, v: Value) {
        self.write.write_all(format!("{v}\n").as_bytes()).unwrap();
    }
    fn line(&mut self) -> Option<Value> {
        let mut s = String::new();
        match self.read.read_line(&mut s) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}: {s:?}"))),
        }
    }
    fn ask(&mut self, v: Value) -> Value {
        self.send(v);
        self.line().expect("an answer")
    }
    /// Reads events until one is a job event of this kind; returns it.
    fn until_job_event(&mut self, kind: &str) -> Value {
        self.until_job_event_with(kind, "")
    }
    /// Like [`until_job_event`], and the text must also contain `text`.
    fn until_job_event_with(&mut self, kind: &str, text: &str) -> Value {
        loop {
            let v = self
                .line()
                .unwrap_or_else(|| panic!("the stream ended before a {kind} event"));
            if v["type"] == "job_event"
                && v["data"]["kind"] == kind
                && v["data"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(text)
            {
                return v["data"].clone();
            }
        }
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Makes the tidy job and runs it once; returns (job, run, approval).
fn start_run(rig: &Rig, sub: &mut Conn, c: &mut Conn) -> (String, String, String) {
    sub.send(json!({"type": "subscribe"}));
    let status = sub.line().unwrap();
    assert_eq!(status["type"], "status");
    assert!(
        status["data"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "agent_mode"),
        "agent_mode is announced when it is on: {status}"
    );
    let r = c.ask(json!({"type": "job_create", "job": {
        "name": "Tidy my Downloads", "what": "Put my PDFs in Documents/PDFs.",
        "schedule": {"kind": "manual"}, "looks_at": ["files"]}}));
    let job = r["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "Tidy my Downloads")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    c.ask(json!({"type": "job_run_now", "id": job}));
    let started = sub.until_job_event("started");
    let run = started["run"].as_str().unwrap().to_string();
    let q = sub.until_job_event("question");
    let approval = q["approval"].as_str().unwrap().to_string();
    // Nothing moved before the person said yes, and nothing is journaled yet.
    assert_eq!(
        names(&rig.home().join("Downloads"))
            .iter()
            .filter(|n| n.ends_with(".pdf"))
            .count(),
        3
    );
    (job, run, approval)
}

#[test]
fn a_tidy_job_gets_one_review_and_undo_one_undo_all_and_accept_work() {
    let rig = Rig::new();
    let _d = rig.spawn(None);
    rig.seed();
    let (mut sub, mut c) = (rig.conn(), rig.conn());
    let (_job, run, approval) = start_run(&rig, &mut sub, &mut c);

    let done = c.ask(json!({"type": "approve", "id": approval}));
    assert_eq!(done["type"], "done", "{done}");
    // One Review event for the run, with a count and no file name.
    let ev = sub.until_job_event_with("review", "4 changes");
    assert_eq!(ev["run"], run.as_str());
    assert_eq!(ev["text"], "4 changes", "{ev}");

    let r = c.ask(json!({"type": "review_open", "run": run}));
    assert_eq!(r["type"], "review_state", "{r}");
    let v = &r["data"];
    assert_eq!(v["state"], "open");
    assert_eq!(v["label"], "Tidy my Downloads");
    let lines = v["lines"].as_array().unwrap();
    let whats: Vec<&str> = lines.iter().map(|l| l["what"].as_str().unwrap()).collect();
    assert_eq!(whats, ["created", "moved", "moved", "moved"]);
    assert_eq!(lines[0]["label"], "PDFs");
    assert_eq!(lines[1]["from_dir"], "Downloads");
    assert_eq!(lines[1]["to_dir"], "Documents/PDFs");
    assert!(lines.iter().all(|l| l["state"] == "kept"));
    let pdfs = rig.home().join("Documents/PDFs");
    assert_eq!(names(&pdfs), ["a.pdf", "b.pdf", "c.pdf"]);

    // Undo one: a.pdf goes back, the rest stay, the card stays open.
    let a_line = lines[1]["id"].as_str().unwrap();
    let r = c.ask(json!({"type": "review_undo", "run": run, "line": a_line}));
    assert_eq!(r["type"], "review_state", "{r}");
    assert_eq!(r["data"]["state"], "open");
    assert_eq!(r["data"]["lines"][1]["state"], "undone");
    assert_eq!(r["data"]["lines"][2]["state"], "kept");
    assert!(rig.home().join("Downloads/a.pdf").exists());
    assert_eq!(names(&pdfs), ["b.pdf", "c.pdf"]);

    // Undo all: everything returns, the folder it made goes away, the card closes.
    let r = c.ask(json!({"type": "review_undo", "run": run}));
    assert_eq!(r["data"]["state"], "all_undone", "{r}");
    for n in ["a.pdf", "b.pdf", "c.pdf"] {
        assert_eq!(
            std::fs::read(rig.home().join("Downloads").join(n)).unwrap(),
            n.as_bytes()
        );
    }
    assert!(!pdfs.exists());
    // It is the same after the journal is read again (a restart of the UI).
    let again = c.ask(json!({"type": "review_open", "run": run}));
    assert_eq!(again["data"]["state"], "all_undone");
}

#[test]
fn accept_all_closes_the_card_and_starts_the_clock() {
    let rig = Rig::new();
    let _d = rig.spawn(None);
    rig.seed();
    let (mut sub, mut c) = (rig.conn(), rig.conn());
    let (_job, run, approval) = start_run(&rig, &mut sub, &mut c);
    c.ask(json!({"type": "approve", "id": approval}));
    sub.until_job_event_with("review", "4 changes");
    let r = c.ask(json!({"type": "review_accept", "run": run}));
    assert_eq!(r["type"], "review_state", "{r}");
    assert_eq!(r["data"]["state"], "accepted");
    let until = r["data"]["keep_until_unix"]
        .as_u64()
        .expect("the 30-day clock started");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(
        until > now + 29 * 86_400 && until < now + 31 * 86_400,
        "{until} vs {now}"
    );
    // Nothing on disk changed.
    assert_eq!(
        names(&rig.home().join("Documents/PDFs")),
        ["a.pdf", "b.pdf", "c.pdf"]
    );
    // And Undo still works inside the 30 days.
    let r = c.ask(json!({"type": "review_undo", "run": run}));
    assert_eq!(
        r["data"]["state"], "accepted",
        "an answered card keeps its answer"
    );
    assert!(
        r["data"]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["state"] == "undone")
    );
    assert!(rig.home().join("Downloads/c.pdf").exists());
}

#[test]
fn killing_agentd_in_the_middle_of_a_run_leaves_every_file_moved_or_not() {
    let rig = Rig::new();
    // The third journaled change (the folder, then a.pdf, then b.pdf) is
    // cut off right after b.pdf was renamed and before it was written down.
    let d = rig.spawn(Some("after_apply:3"));
    rig.seed();
    let (mut sub, mut c) = (rig.conn(), rig.conn());
    let (_job, run, approval) = start_run(&rig, &mut sub, &mut c);
    c.send(json!({"type": "approve", "id": approval}));
    // The process is gone: the answer never comes.
    assert!(c.line().is_none(), "agentd was killed in the middle");
    let mut d = d;
    let status = d.0.wait().unwrap();
    assert!(!status.success());
    drop(d);

    // Restart. Nothing is half done: a and b are moved, c never was.
    let _d2 = rig.spawn(None);
    let mut c = rig.conn();
    let pdfs = rig.home().join("Documents/PDFs");
    assert_eq!(names(&pdfs), ["a.pdf", "b.pdf"]);
    assert_eq!(
        names(&rig.home().join("Downloads"))
            .into_iter()
            .filter(|n| n.ends_with(".pdf") || n.contains("tmp"))
            .collect::<Vec<_>>(),
        ["c.pdf"]
    );
    // The card is still there, open, and lists exactly what happened.
    let r = c.ask(json!({"type": "review_open", "run": run}));
    assert_eq!(r["type"], "review_state", "{r}");
    assert_eq!(r["data"]["state"], "open");
    let whats: Vec<&str> = r["data"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["what"].as_str().unwrap())
        .collect();
    assert_eq!(whats, ["created", "moved", "moved"]);
    // And Undo all brings it back to the start.
    let r = c.ask(json!({"type": "review_undo", "run": run}));
    assert_eq!(r["data"]["state"], "all_undone", "{r}");
    assert!(!pdfs.exists());
    assert_eq!(
        names(&rig.home().join("Downloads"))
            .iter()
            .filter(|n| n.ends_with(".pdf"))
            .count(),
        3
    );
}

#[test]
fn agent_mode_is_off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agentd.sock");
    let _d = Guard(
        Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--socket")
            .arg(&socket)
            .arg("--fake-system")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let end = Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
    let write = UnixStream::connect(&socket).unwrap();
    write
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut c = Conn {
        read: std::io::BufReader::new(write.try_clone().unwrap()),
        write,
    };
    let s = c.ask(json!({"type": "status"}));
    assert!(
        !s["data"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "agent_mode")
    );
    let r = c.ask(json!({"type": "review_open", "run": "00000000-0000-0000-0000-000000000001"}));
    assert_eq!(r["type"], "error", "{r}");
    // Stop all jobs is part of agent mode too.
    let r = c.ask(json!({"type": "stop_all"}));
    assert_eq!(r["type"], "error", "{r}");
    // The file tools are not offered at all.
    let r = c.ask(json!({"type": "invoke", "tool": "files.trash", "args": {"paths": ["/x"]}}));
    assert_ne!(r["type"], "needs_approval", "{r}");
}

/// Makes the tidy job with a grant over the two folders it works in.
fn start_granted_run(rig: &Rig, sub: &mut Conn, c: &mut Conn) -> (String, String) {
    sub.send(json!({"type": "subscribe"}));
    assert_eq!(sub.line().unwrap()["type"], "status");
    let r = c.ask(json!({"type": "job_create", "job": {
        "name": "Tidy my Downloads", "what": "Put my PDFs in Documents/PDFs.",
        "schedule": {"kind": "manual"}, "looks_at": ["files"],
        "grant": {"folders": ["~/Downloads", "~/Documents/PDFs"], "apps": ["files"]}}}));
    assert_eq!(r["type"], "jobs", "{r}");
    let job = r["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "Tidy my Downloads")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        r["data"].to_string().contains("~/Documents/PDFs"),
        "the grant is listed with the job: {r}"
    );
    c.ask(json!({"type": "job_run_now", "id": job}));
    let started = sub.until_job_event("started");
    let _ = rig;
    (job, started["run"].as_str().unwrap().to_string())
}

#[test]
fn a_job_with_a_grant_tidies_downloads_with_no_question_and_one_review() {
    let rig = Rig::new();
    let _d = rig.spawn(None);
    rig.seed();
    let (mut sub, mut c) = (rig.conn(), rig.conn());
    let (_job, run) = start_granted_run(&rig, &mut sub, &mut c);
    // No question: the loop ran the move, saw the result, and answered.
    let result = sub.until_job_event("result");
    assert_eq!(result["run"], run.as_str());
    assert_eq!(
        names(&rig.home().join("Documents/PDFs")),
        ["a.pdf", "b.pdf", "c.pdf"]
    );
    let r = c.ask(json!({"type": "review_open", "run": run}));
    assert_eq!(r["data"]["state"], "open", "{r}");
    assert_eq!(r["data"]["lines"].as_array().unwrap().len(), 4);
    // Undo all puts everything back.
    let r = c.ask(json!({"type": "review_undo", "run": run}));
    assert_eq!(r["data"]["state"], "all_undone", "{r}");
    assert!(rig.home().join("Downloads/a.pdf").exists());
}

#[test]
fn a_grant_that_does_not_cover_the_destination_still_asks() {
    let rig = Rig::new();
    let _d = rig.spawn(None);
    rig.seed();
    let (mut sub, mut c) = (rig.conn(), rig.conn());
    sub.send(json!({"type": "subscribe"}));
    sub.line().unwrap();
    let r = c.ask(json!({"type": "job_create", "job": {
        "name": "Tidy my Downloads", "what": "x",
        "schedule": {"kind": "manual"}, "looks_at": ["files"],
        "grant": {"folders": ["~/Downloads"], "apps": ["files"]}}}));
    let job = r["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "Tidy my Downloads")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    c.ask(json!({"type": "job_run_now", "id": job}));
    sub.until_job_event("question");
    assert!(!rig.home().join("Documents/PDFs").exists());
}

#[test]
fn stop_all_through_the_socket_pauses_the_jobs() {
    let rig = Rig::new();
    let _d = rig.spawn(None);
    rig.seed();
    let mut c = rig.conn();
    c.ask(json!({"type": "job_create", "job": {
        "name": "Tidy", "what": "x", "schedule": {"kind": "manual"}, "looks_at": ["files"]}}));
    let r = c.ask(json!({"type": "stop_all"}));
    assert_eq!(r["type"], "all_stopped", "{r}");
    assert_eq!(r["data"]["jobs"], 2);
    assert_eq!(r["data"]["runs"], 0);
    let list = c.ask(json!({"type": "job_list"}));
    assert!(
        list["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["state"] == "paused"),
        "{list}"
    );
}
