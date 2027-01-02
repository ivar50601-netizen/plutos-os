//! Voice recorder's calls on the host's path, without a window: routed,
//! decoded only in their exact shape, then answered by the app, with a fake
//! desktop in place of GStreamer, the permission store and the Trash.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pikko_recorder::{Desktop, Heard, Played, Recorder, RecorderCall, RecorderMicrophone};
use plutos_app::testing::{Harness, call_rule_problems};
use serde_json::{Value, json};

const OWNS: &[&str] = &["recorder"];

type Hear = Rc<RefCell<Option<Box<dyn Fn(Heard)>>>>;
type Play = Rc<RefCell<Option<Box<dyn Fn(Played)>>>>;

/// What the fake desktop was asked, and what it holds.
#[derive(Clone, Default)]
struct Fake {
    log: Rc<RefCell<Vec<String>>>,
    consent: Rc<Cell<Option<bool>>>,
    heard: Hear,
    played: Play,
}

impl Desktop for Fake {
    fn consent(&self) -> impl Future<Output = Result<Option<bool>, String>> {
        std::future::ready(Ok(self.consent.get()))
    }

    fn set_consent(&self, allow: bool) -> impl Future<Output = Result<(), String>> {
        self.consent.set(Some(allow));
        self.log.borrow_mut().push(format!("consent {allow}"));
        std::future::ready(Ok(()))
    }

    fn microphones(&self) -> Vec<RecorderMicrophone> {
        vec![
            RecorderMicrophone {
                id: "built-in".into(),
                name: "Built-in microphone".into(),
            },
            RecorderMicrophone {
                id: "usb".into(),
                name: "USB headset".into(),
            },
        ]
    }

    fn record(
        &self,
        mic: Option<&str>,
        file: &Path,
        heard: Box<dyn Fn(Heard)>,
    ) -> Result<(), String> {
        // What a recording writes first: its first page.
        fs::write(file, b"OggS").map_err(|e| e.to_string())?;
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        self.log
            .borrow_mut()
            .push(format!("record {} {name}", mic.unwrap_or("default")));
        *self.heard.borrow_mut() = Some(heard);
        Ok(())
    }

    fn pause_recording(&self, paused: bool) -> Result<(), String> {
        self.log.borrow_mut().push(format!("pause {paused}"));
        Ok(())
    }

    fn finish_recording(&self) -> Result<(), String> {
        self.log.borrow_mut().push("finish".into());
        Ok(())
    }

    fn play(&self, file: &Path, played: Box<dyn Fn(Played)>) -> Result<(), String> {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        self.log.borrow_mut().push(format!("play {name}"));
        *self.played.borrow_mut() = Some(played);
        Ok(())
    }

    fn pause_playing(&self, paused: bool) {
        self.log.borrow_mut().push(format!("play-pause {paused}"));
    }

    fn seek(&self, seconds: u32) {
        self.log.borrow_mut().push(format!("seek {seconds}"));
    }

    fn stop_playing(&self) {
        self.log.borrow_mut().push("play-stop".into());
    }

    fn trash(&self, file: &Path) -> Result<(), String> {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        self.log.borrow_mut().push(format!("trash {name}"));
        fs::remove_file(file).map_err(|e| e.to_string())
    }
}

fn app(dir: &Path) -> (Harness, Fake) {
    let fake = Fake::default();
    let h = Harness::new(Recorder::new(dir.to_path_buf(), fake.clone()), OWNS);
    (h, fake)
}

fn ask(h: &Harness, id: u32, body: Value) -> Value {
    h.call(&json!({ "id": id, "body": body }).to_string())
}

fn ok(h: &Harness, body: Value) -> Value {
    let r = ask(h, 7, body.clone());
    assert_eq!(r["err"], Value::Null, "{body} → {r}");
    r["ok"].clone()
}

fn err(h: &Harness, body: Value) -> String {
    let r = ask(h, 8, body.clone());
    assert_eq!(r["ok"], Value::Null, "{body} → {r}");
    r["err"].as_str().unwrap_or_default().to_owned()
}

fn view(h: &Harness) -> Value {
    ok(h, json!({ "call": "recorder_view" }))
}

fn names(v: &Value) -> Vec<String> {
    v["recordings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap().to_owned())
        .collect()
}

fn dir() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("Recordings");
    (t, d)
}

#[test]
fn nothing_records_before_the_person_says_yes() {
    let (_t, d) = dir();
    let (h, fake) = app(&d);

    let v = view(&h);
    assert_eq!(v["consent"], "ask");
    assert_eq!(v["recording"], Value::Null);
    assert_eq!(v["recordings"], json!([]));
    assert_eq!(
        v["microphones"][1],
        json!({ "id": "usb", "name": "USB headset" })
    );

    let no = "Voice recorder may not use the microphone. Allow it here, or in Settings, Apps.";
    assert_eq!(err(&h, json!({ "call": "recorder_start" })), no);
    ok(
        &h,
        json!({ "call": "recorder_allow", "args": { "allow": false } }),
    );
    assert_eq!(view(&h)["consent"], "denied");
    assert_eq!(err(&h, json!({ "call": "recorder_start" })), no);
    assert!(!fake.log.borrow().iter().any(|l| l.starts_with("record")));
    assert!(!d.exists(), "not even the folder is made");

    ok(
        &h,
        json!({ "call": "recorder_allow", "args": { "allow": true } }),
    );
    assert_eq!(view(&h)["consent"], "allowed");
    let v = ok(&h, json!({ "call": "recorder_start" }));
    assert_eq!(v["recording"]["name"], "Recording 1");
    assert_eq!(v["recording"]["paused"], false);
    assert_eq!(
        fake.log.borrow().last().unwrap(),
        "record default .Recording 1.ogg.part"
    );
}

#[test]
fn record_pause_stop_and_save() {
    let (_t, d) = dir();
    let (h, fake) = app(&d);
    fake.consent.set(Some(true));

    ok(&h, json!({ "call": "recorder_start" }));
    assert!(d.join(".Recording 1.ogg.part").is_file());
    assert_eq!(
        err(&h, json!({ "call": "recorder_start" })),
        "Voice recorder is already recording."
    );

    // The meter goes to the page that started it, with the time.
    (fake.heard.borrow().as_ref().unwrap())(Heard::Level(140));
    let events = h.events();
    assert_eq!(events.last().unwrap().0, "recorder_level");
    assert_eq!(events.last().unwrap().1["level"], 100);
    assert_eq!(events.last().unwrap().1["seconds"], 0);

    let v = ok(
        &h,
        json!({ "call": "recorder_pause", "args": { "paused": true } }),
    );
    assert_eq!(v["recording"]["paused"], true);
    ok(
        &h,
        json!({ "call": "recorder_pause", "args": { "paused": false } }),
    );

    let v = ok(&h, json!({ "call": "recorder_stop" }));
    assert_eq!(v["recording"], Value::Null);
    assert_eq!(names(&v), ["Recording 1"]);
    assert!(d.join("Recording 1.ogg").is_file());
    assert_eq!(
        fake.log.borrow()[1..],
        ["pause true", "pause false", "finish"].map(String::from)
    );

    // A late report from the ended recording is dropped.
    (fake.heard.borrow().as_ref().unwrap())(Heard::Level(50));
    assert_eq!(h.events().len(), events.len());
    assert_eq!(
        err(&h, json!({ "call": "recorder_stop" })),
        "Nothing is being recorded."
    );
    assert_eq!(
        err(
            &h,
            json!({ "call": "recorder_pause", "args": { "paused": true } })
        ),
        "Nothing is being recorded."
    );

    ok(&h, json!({ "call": "recorder_start" }));
    let v = ok(&h, json!({ "call": "recorder_stop" }));
    assert_eq!(names(&v).len(), 2);
    assert!(names(&v).contains(&"Recording 2".to_owned()));
}

#[test]
fn a_failing_microphone_tells_the_page_and_stop_keeps_what_was_recorded() {
    let (_t, d) = dir();
    let (h, fake) = app(&d);
    fake.consent.set(Some(true));
    ok(&h, json!({ "call": "recorder_start" }));
    (fake.heard.borrow().as_ref().unwrap())(Heard::Failed("The microphone went away.".into()));
    let (event, data) = h.events().last().unwrap().clone();
    assert_eq!(
        (event.as_str(), data),
        (
            "recorder_failed",
            json!({ "message": "The microphone went away." })
        )
    );
    let v = ok(&h, json!({ "call": "recorder_stop" }));
    assert_eq!(names(&v), ["Recording 1"]);
}

#[test]
fn choose_the_microphone() {
    let (_t, d) = dir();
    let (h, fake) = app(&d);
    fake.consent.set(Some(true));
    let v = ok(
        &h,
        json!({ "call": "recorder_microphone", "args": { "id": "usb" } }),
    );
    assert_eq!(v["microphone"], "usb");
    assert_eq!(
        err(
            &h,
            json!({ "call": "recorder_microphone", "args": { "id": "gone" } })
        ),
        "That microphone isn't connected any more."
    );
    ok(&h, json!({ "call": "recorder_start" }));
    assert_eq!(
        fake.log.borrow().last().unwrap(),
        "record usb .Recording 1.ogg.part"
    );
    assert_eq!(
        err(
            &h,
            json!({ "call": "recorder_microphone", "args": { "id": null } })
        ),
        "Voice recorder is already recording."
    );
    ok(&h, json!({ "call": "recorder_stop" }));
    let v = ok(
        &h,
        json!({ "call": "recorder_microphone", "args": { "id": null } }),
    );
    assert_eq!(v["microphone"], Value::Null);
}

#[test]
fn play_pause_seek_and_the_end() {
    let (_t, d) = dir();
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("Idea.ogg"), b"OggS").unwrap();
    let (h, fake) = app(&d);

    let v = ok(
        &h,
        json!({ "call": "recorder_play", "args": { "name": "Idea" } }),
    );
    assert_eq!(
        v["playing"],
        json!({ "name": "Idea", "seconds": 0, "length": 0, "paused": false })
    );
    (fake.played.borrow().as_ref().unwrap())(Played::At {
        seconds: 3,
        length: 9,
    });
    assert_eq!(
        h.events().last().unwrap().clone(),
        (
            "recorder_playing".to_owned(),
            json!({ "name": "Idea", "seconds": 3, "length": 9, "paused": false })
        )
    );
    let v = ok(
        &h,
        json!({ "call": "recorder_play_pause", "args": { "paused": true } }),
    );
    assert_eq!(v["playing"]["paused"], true);
    assert_eq!(
        ok(
            &h,
            json!({ "call": "recorder_seek", "args": { "seconds": 60 } })
        ),
        Value::Null
    );
    (fake.played.borrow().as_ref().unwrap())(Played::Ended);
    assert_eq!(
        h.events().last().unwrap().clone(),
        ("recorder_played".to_owned(), json!({ "name": "Idea" }))
    );
    assert_eq!(view(&h)["playing"], Value::Null);
    assert_eq!(
        fake.log.borrow()[..],
        ["play Idea.ogg", "play-pause true", "seek 9"].map(String::from)
    );
    assert_eq!(
        err(
            &h,
            json!({ "call": "recorder_seek", "args": { "seconds": 1 } })
        ),
        "Nothing is playing."
    );

    // Recording stops what plays.
    ok(
        &h,
        json!({ "call": "recorder_play", "args": { "name": "Idea" } }),
    );
    fake.consent.set(Some(true));
    ok(&h, json!({ "call": "recorder_start" }));
    assert_eq!(
        fake.log
            .borrow()
            .iter()
            .filter(|l| *l == "play-stop")
            .count(),
        1
    );
    assert_eq!(view(&h)["playing"], Value::Null);
    assert_eq!(
        err(
            &h,
            json!({ "call": "recorder_play", "args": { "name": "Idea" } })
        ),
        "Voice recorder is already recording."
    );
}

#[test]
fn rename_and_delete_only_recordings_in_the_folder() {
    let (t, d) = dir();
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("Recording 1.ogg"), b"OggS").unwrap();
    fs::write(t.path().join("outside.ogg"), b"keep").unwrap();
    let (h, fake) = app(&d);

    let v = ok(
        &h,
        json!({ "call": "recorder_rename", "args": { "name": "Recording 1", "to": "Ana" } }),
    );
    assert_eq!(names(&v), ["Ana"]);
    assert_eq!(
        err(
            &h,
            json!({ "call": "recorder_rename", "args": { "name": "Ana", "to": "../x" } })
        ),
        "A name can't start with a dot or have / in it."
    );
    for name in ["../outside", "Recording 1", ""] {
        assert_eq!(
            err(
                &h,
                json!({ "call": "recorder_delete", "args": { "name": name } })
            ),
            "That recording isn't there any more.",
            "{name}"
        );
    }
    let v = ok(
        &h,
        json!({ "call": "recorder_delete", "args": { "name": "Ana" } }),
    );
    assert_eq!(v["recordings"], json!([]));
    assert_eq!(fake.log.borrow()[..], ["trash Ana.ogg".to_owned()]);
    assert!(t.path().join("outside.ogg").is_file());
}

#[test]
fn a_recording_a_crash_left_is_named_at_start() {
    let (_t, d) = dir();
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join(".Recording 3.ogg.part"), b"OggS").unwrap();
    let (h, _fake) = app(&d);
    let v = view(&h);
    assert_eq!(v["recovered"], json!(["Recording 3 (recovered)"]));
    assert_eq!(names(&v), ["Recording 3 (recovered)"]);
}

#[test]
fn closing_while_recording_keeps_the_recording() {
    let (_t, d) = dir();
    let fake = Fake::default();
    fake.consent.set(Some(true));
    {
        let h = Harness::new(Recorder::new(d.clone(), fake.clone()), OWNS);
        ok(&h, json!({ "call": "recorder_start" }));
    }
    assert!(d.join("Recording 1.ogg").is_file());
    assert_eq!(fake.log.borrow().last().unwrap(), "finish");
}

#[test]
fn calls_stay_with_their_app_and_their_shape() {
    let (_t, d) = dir();
    let (h, fake) = app(&d);
    let e = |raw: &str| h.call(raw)["err"].clone();
    for raw in [
        r#"{"id":4,"body":{"call":"agent_ask","args":{"text":"hi"}}}"#,
        r#"{"id":5,"body":{"call":"monitor_view"}}"#,
        r#"{"id":6,"body":{"call":"notes_list"}}"#,
    ] {
        assert_eq!(e(raw), "This app can't do that.", "{raw}");
    }
    let long = "a".repeat(2000);
    for raw in [
        r#"{"id":7,"body":{"call":"recorder_view","args":{}}}"#.to_owned(),
        r#"{"id":8,"body":{"call":"recorder_allow"}}"#.to_owned(),
        r#"{"id":9,"body":{"call":"recorder_allow","args":{"allow":"yes"}}}"#.to_owned(),
        r#"{"id":10,"body":{"call":"recorder_play","args":{"name":"a","path":"/etc/passwd"}}}"#
            .to_owned(),
        r#"{"id":11,"body":{"call":"recorder_seek","args":{"seconds":-1}}}"#.to_owned(),
        r#"{"id":12,"body":{"call":"recorder_seek","args":{"seconds":1.5}}}"#.to_owned(),
        format!(
            r#"{{"id":13,"body":{{"call":"recorder_rename","args":{{"name":"a","to":"{long}"}}}}}}"#
        ),
        r#"{"id":14,"body":{"call":"recorder_record_secretly"}}"#.to_owned(),
    ] {
        assert_eq!(e(&raw), "I didn't understand that request.", "{raw}");
    }
    assert!(fake.log.borrow().is_empty());
}

#[test]
fn its_calls_keep_the_call_rules() {
    assert_eq!(call_rule_problems::<RecorderCall>(), Vec::<String>::new());
}
