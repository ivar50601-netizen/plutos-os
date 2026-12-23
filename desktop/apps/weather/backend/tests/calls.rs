//! Weather's calls on the host's path, with a made-up assistant's service and forecast.

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::rc::Rc;
use std::thread;

use chrono::{DateTime, TimeDelta, Utc};
use pikko_shell_core::agent::AgentClient;
use pikko_weather::last::{Fault, Reply, Trouble};
use pikko_weather::page::{WeatherCall, WeatherSite};
use pikko_weather::state::{FILE, WeatherCore};
use pikko_weather::{Desktop, NOT_SAVED, Weather};
use plutos_app::AppCtx;
use plutos_app::testing::{Harness, call_rule_problems};
use serde_json::{Value, json};

const OSLO: u32 = 3143244;
const MUMBAI: u32 = 1275339;
const SERVER: &str = "https://weather.example";
const CHANGED: &str = "Sun, 20 Dec 2026 11:20:00 GMT";

type Asked = Rc<RefCell<Vec<(String, Option<String>)>>>;

#[derive(Default, Clone)]
struct Fake {
    asked: Asked,
    /// What is answered in place of a forecast.
    odd: Rc<RefCell<Option<Result<Reply, Fault>>>>,
    back: Rc<Cell<bool>>,
    opened: Rc<RefCell<Vec<WeatherSite>>>,
}

impl Desktop for Fake {
    async fn get(&self, address: String, since: Option<String>) -> Result<Reply, Fault> {
        self.asked.borrow_mut().push((address, since));
        self.odd.borrow().clone().unwrap_or_else(|| Ok(forecast()))
    }

    async fn off<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        Some(work())
    }

    async fn open(&self, what: WeatherSite) -> Result<(), String> {
        self.opened.borrow_mut().push(what);
        Ok(())
    }

    fn listen(&self, _: &AppCtx) {}

    fn came_back(&self) -> bool {
        self.back.take()
    }

    fn h12(&self) -> bool {
        false
    }

    fn spread(&self) -> TimeDelta {
        TimeDelta::zero()
    }
}

/// Two days from this hour on, each hour like the others.
fn forecast() -> Reply {
    let from = Utc::now().timestamp().div_euclid(3600) * 3600;
    let step = |hour: i64| {
        json!({
            "time": DateTime::from_timestamp(from + hour * 3600, 0).unwrap(),
            "data": {
                "instant": {"details": {"air_temperature": -2.6, "wind_speed": 3.4}},
                "next_1_hours": {"summary": {"symbol_code": "lightsnow"},
                    "details": {"precipitation_amount": 0.4}},
            },
        })
    };
    let steps: Vec<Value> = (0..48).map(step).collect();
    let body = json!({"properties": {"meta": {"units": {}}, "timeseries": steps}});
    Reply {
        status: 200,
        date: Some("Sun, 20 Dec 2026 12:00:00 GMT".into()),
        expires: Some("Sun, 20 Dec 2026 12:30:00 GMT".into()),
        changed: Some(CHANGED.into()),
        body: body.to_string().into_bytes(),
    }
}

fn status(device_only: bool) -> String {
    json!({"type": "status", "data": {"protocol": 2, "version": "0.4.0",
        "device_only": device_only, "cloud_configured": false, "safe_mode": null,
        "locked": false}})
    .to_string()
}

/// The assistant's service, which says the same to everything.
fn agent(dir: &Path, reply: String) -> AgentClient {
    let socket = dir.join("agentd.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(c.try_clone().unwrap()).read_line(&mut line);
            assert!(line.contains("\"status\""), "{line}");
            let _ = writeln!(c, "{reply}");
        }
    });
    AgentClient::new(socket)
}

fn harness(dir: &Path, agent: AgentClient) -> (Harness, Fake) {
    let fake = Fake::default();
    let app = Weather::with(dir.join(FILE), SERVER.to_owned(), agent, fake.clone());
    (Harness::new(app, &["weather"]), fake)
}

/// Weather in `dir`, with "This device only" off.
fn weather(dir: &Path) -> (Harness, Fake) {
    harness(dir, agent(dir, status(false)))
}

/// What it answers, which is no refusal.
fn ok(h: &Harness, call: Value) -> Value {
    let reply = h.call(&json!({"id": 1, "body": call}).to_string());
    assert_eq!(reply["err"], Value::Null, "{reply}");
    reply["ok"].clone()
}

fn add(id: u32, at: Option<u8>) -> Value {
    json!({"call": "weather_add", "args": {"id": id, "at": at}})
}

fn show(id: u32) -> Value {
    json!({"call": "weather_show", "args": {"id": id}})
}

fn remove(id: u32) -> Value {
    json!({"call": "weather_remove", "args": {"id": id}})
}

fn refresh(again: bool) -> Value {
    json!({"call": "weather_refresh", "args": {"again": again}})
}

#[test]
fn a_place_is_added_asked_for_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (h, fake) = weather(dir.path());
    ok(&h, refresh(false));
    assert!(fake.asked.borrow().is_empty());
    let view = ok(&h, add(OSLO, None));
    assert_eq!(
        (&view["units"], &view["updated"]),
        (&json!("ms"), &Value::Null)
    );
    let view = ok(&h, refresh(false));
    // Where the city is, and nothing else.
    let address = format!("{SERVER}/weatherapi/locationforecast/2.0/complete?lat=59.91&lon=10.75");
    assert_eq!(*fake.asked.borrow(), [(address, None)]);

    assert_eq!(
        (&view["shown"], &view["trouble"]),
        (&json!(OSLO), &Value::Null)
    );
    assert_eq!(view["now"]["temperature"], "\u{2212}3°");
    assert_eq!(view["hours"].as_array().unwrap().len(), 24);
    let updated = view["updated"].as_str().unwrap();
    assert!(updated.starts_with("Updated today at "), "{updated}");
    let next = view["next_ms"].as_u64().unwrap();
    assert!((1000..=3_600_000).contains(&next), "{next}");

    // It isn't asked again so soon, not even when the person wants it.
    ok(&h, refresh(true));
    assert_eq!(fake.asked.borrow().len(), 1);

    // The next start has it all, and hands back the time the forecast is from.
    let now = Utc::now();
    let mut again = WeatherCore::open(dir.path().join(FILE), now);
    assert_eq!(again.view(now, false, &Utc).hours.len(), 24);
    assert_eq!(again.due(now, true), None);
    assert_eq!(again.due(now + TimeDelta::hours(1), false), Some(OSLO));
    let (_, since) = again.ask(OSLO, SERVER).unwrap();
    assert_eq!(since.as_deref(), Some(CHANGED));
}

#[test]
fn nothing_goes_out_unless_this_device_only_is_clearly_off() {
    let error = r#"{"type":"error","data":{"message":"unknown"}}"#.to_owned();
    for (reply, trouble) in [
        (Some(status(true)), Trouble::DeviceOnly),
        (Some(error), Trouble::CantTell),
        (Some("not a reply".to_owned()), Trouble::CantTell),
        (None, Trouble::CantTell),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let agent = match reply {
            Some(reply) => agent(dir.path(), reply),
            None => AgentClient::new(dir.path().join("no-agentd")),
        };
        let (h, fake) = harness(dir.path(), agent);
        ok(&h, add(OSLO, None));
        let view = ok(&h, refresh(true));
        assert!(fake.asked.borrow().is_empty(), "{trouble:?}");
        let said = &view["trouble"];
        assert_eq!(said["words"], trouble.words());
        assert_eq!(said["settings"], trouble == Trouble::DeviceOnly);
    }
}

#[test]
fn a_removed_place_leaves_nothing_and_undo_brings_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let (h, fake) = weather(dir.path());
    let file = dir.path().join("weather").join(format!("{OSLO}.json"));
    ok(&h, add(OSLO, None));
    ok(&h, add(MUMBAI, None));
    ok(&h, show(OSLO));
    ok(&h, refresh(false));
    assert!(file.exists());
    let view = ok(&h, remove(OSLO));
    assert!(!file.exists());
    let kept = fs::read_to_string(dir.path().join(FILE)).unwrap();
    assert!(!kept.contains(&OSLO.to_string()), "{kept}");
    assert_eq!(
        (&view["shown"], &view["updated"]),
        (&json!(MUMBAI), &Value::Null)
    );

    let view = ok(&h, add(OSLO, Some(0)));
    assert_eq!(view["places"][0]["id"], OSLO);
    assert!(view["updated"].is_string() && file.exists(), "{view}");
    assert_eq!(fake.asked.borrow().len(), 1);
}

#[test]
fn what_cannot_be_saved_is_not_done_and_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _) = weather(dir.path());
    ok(&h, add(OSLO, None));
    ok(&h, add(MUMBAI, None));
    // A folder in its place can't be written over.
    fs::remove_file(dir.path().join(FILE)).unwrap();
    fs::create_dir(dir.path().join(FILE)).unwrap();
    fs::write(dir.path().join("weather"), "").unwrap();
    let reply = h.call(&json!({"id": 1, "body": remove(OSLO)}).to_string());
    assert_eq!(reply["err"], NOT_SAVED);
    let view = ok(&h, json!({"call": "weather_view"}));
    assert_eq!(view["places"].as_array().unwrap().len(), 2);
    assert_eq!(ok(&h, show(OSLO))["shown"], OSLO);

    let view = ok(&h, refresh(false));
    assert!(view["now"].is_object(), "{view}");
    assert_eq!(view["trouble"]["words"], Trouble::NotSaved.words());
}

#[test]
fn a_refusal_counts_after_a_restart_too() {
    let dir = tempfile::tempdir().unwrap();
    let agent = agent(dir.path(), status(false));
    let (h, fake) = harness(dir.path(), agent.clone());
    ok(&h, add(OSLO, None));
    let refusal = Reply {
        status: 403,
        ..forecast()
    };
    fake.odd.replace(Some(Ok(refusal)));
    ok(&h, refresh(false));
    assert_eq!(fake.asked.borrow().len(), 1);

    let (h, fake) = harness(dir.path(), agent.clone());
    let view = ok(&h, refresh(true));
    assert!(fake.asked.borrow().is_empty());
    assert_eq!(view["trouble"]["words"], Trouble::Busy.words());

    // Once it is over it is asked again, and a forecast ends it.
    let file = dir.path().join("weather/rest.json");
    let mut rest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    rest["until"] = rest["since"].clone();
    fs::write(&file, rest.to_string()).unwrap();
    let (h, fake) = harness(dir.path(), agent);
    let view = ok(&h, refresh(false));
    assert_eq!(fake.asked.borrow().len(), 1);
    assert!(view["now"].is_object() && !file.exists(), "{view}");
}

#[test]
fn it_asks_at_once_when_the_network_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let (h, fake) = weather(dir.path());
    ok(&h, add(OSLO, None));
    for (fault, asks) in [(Fault::Offline, 2), (Fault::NoAnswer, 1)] {
        fake.odd.replace(Some(Err(fault)));
        ok(&h, refresh(true));
        fake.asked.borrow_mut().clear();
        ok(&h, refresh(false));
        assert!(fake.asked.borrow().is_empty(), "{fault:?}");
        fake.back.set(true);
        ok(&h, refresh(false));
        // Only being offline ends with that.
        assert_eq!(fake.asked.borrow().len(), asks - 1, "{fault:?}");
    }
}

#[test]
fn a_full_disk_does_not_hide_that_it_is_offline() {
    let dir = tempfile::tempdir().unwrap();
    let agent = agent(dir.path(), status(false));
    let (h, _) = harness(dir.path(), agent.clone());
    ok(&h, add(OSLO, None));
    ok(&h, refresh(false));
    let file = dir.path().join(format!("weather/{OSLO}.json"));
    let mut last: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    last["until"] = last["checked"].clone();
    fs::write(&file, last.to_string()).unwrap();

    let (h, fake) = harness(dir.path(), agent);
    fs::remove_dir_all(dir.path().join("weather")).unwrap();
    fs::write(dir.path().join("weather"), "").unwrap();
    fake.odd.replace(Some(Err(Fault::Offline)));
    let view = ok(&h, refresh(false));
    assert_eq!(fake.asked.borrow().len(), 1);
    assert_eq!(view["trouble"]["words"], Trouble::Offline.words());
}

#[test]
fn it_finds_cities_changes_units_and_opens_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (h, fake) = weather(dir.path());
    let found = ok(&h, json!({"call": "weather_find", "args": {"text": "osl"}}));
    assert_eq!(found["places"][0]["id"], OSLO, "{found}");
    let view = ok(
        &h,
        json!({"call": "weather_set_units", "args": {"units": "fahrenheit"}}),
    );
    assert_eq!(view["units"], "fahrenheit");
    let opened = ok(
        &h,
        json!({"call": "weather_open", "args": {"what": "licence"}}),
    );
    assert_eq!(opened, Value::Null);
    assert_eq!(*fake.opened.borrow(), [WeatherSite::Licence]);
}

#[test]
fn only_its_own_calls_in_their_exact_shape() {
    let dir = tempfile::tempdir().unwrap();
    let (h, fake) = weather(dir.path());
    let err = |body: Value| h.call(&json!({"id": 1, "body": body}).to_string())["err"].clone();
    for body in [
        json!({"call": "agent_ask", "args": {"text": "hi"}}),
        json!({"call": "notes_list"}),
        json!({"call": "clock_view"}),
    ] {
        assert_eq!(err(body.clone()), "This app can't do that.", "{body}");
    }
    let long = |n: usize| json!({"call": "weather_find", "args": {"text": "é".repeat(n)}});
    ok(&h, long(200));
    for body in [
        long(201),
        json!({"call": "weather_view", "args": {}}),
        json!({"call": "weather_refresh"}),
        json!({"call": "weather_add", "args": {"id": -1, "at": null}}),
        json!({"call": "weather_add", "args": {"id": OSLO, "at": 256}}),
        json!({"call": "weather_show", "args": {"id": OSLO, "lat": 59.91}}),
        json!({"call": "weather_set_units", "args": {"units": "knots"}}),
        json!({"call": "weather_open", "args": {"what": "https://example.org"}}),
        json!({"call": "weather_radar"}),
    ] {
        let said = "I didn't understand that request.";
        assert_eq!(err(body.clone()), said, "{body}");
    }
    assert!(fake.asked.borrow().is_empty() && fake.opened.borrow().is_empty());
}

#[test]
fn its_calls_keep_the_call_rules() {
    assert_eq!(call_rule_problems::<WeatherCall>(), Vec::<String>::new());
}
