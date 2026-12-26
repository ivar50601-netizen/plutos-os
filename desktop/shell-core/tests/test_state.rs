use pikko_shell_core::test_state::{
    GammaInfo, NightLightInfo, PrivacyInfo, ProtectedInfo, ShellTestState, SurfaceInfo,
};
use pikko_shell_core::toplevel::Toplevel;
use serde_json::{Value, json};

fn keys(v: &Value) -> Vec<&str> {
    let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    k.sort_unstable();
    k
}

/// Rig tests read `ShellTest1.State()` as JSON by these exact names.
#[test]
fn state_json_has_the_documented_fields() {
    let state = ShellTestState {
        surfaces: vec![SurfaceInfo {
            kind: "test_page".into(),
            output: "HEADLESS-1".into(),
            visible: true,
            has_view: true,
        }],
        indicator: String::new(),
        ask_placeholder: "Ask to change TestApp".into(),
        web_process_pids: vec![42],
        refused_loads: vec!["file:///etc/passwd".into()],
        bridge_errors: 1,
        banners: 0,
        held: 0,
        notifications: 3,
        canned_asks: vec!["free-up-space".into()],
        toplevels: vec![Toplevel {
            id: 1,
            app_id: "org.pikkoos.TestApp".into(),
            title: "Tax \u{202e}gpj.exe".into(),
            activated: true,
            ..Toplevel::default()
        }],
        gamma: vec![GammaInfo {
            output: "HEADLESS-1".into(),
            bound: true,
            size: 256,
            applied: true,
            failed: false,
        }],
        protected: vec![ProtectedInfo {
            surface: "dock".into(),
            what: "card".into(),
            rect: [10.0, 20.0, 300.0, 120.0],
        }],
        cc_bar: "looking".into(),
        cc_calls: 2,
        looking: true,
        night_light: NightLightInfo {
            on: true,
            kelvin: 4500,
        },
        privacy: PrivacyInfo::default(),
        phones: vec![],
        reading: vec!["org.example.Mail".into()],
        reading_seen: vec![vec!["Mail".into()], vec![]],
        dot: true,
        idle: "active".into(),
        first_run: None,
        teach_marks: vec![pikko_bridge::TeachMark {
            kind: pikko_bridge::TeachKind::Arrow,
            rect: pikko_bridge::TeachRect {
                x: 110.0,
                y: 70.0,
                w: 80.0,
                h: 24.0,
            },
            text: String::new(),
            n: 0,
        }],
    };
    let v = serde_json::to_value(&state).unwrap();
    assert_eq!(
        keys(&v),
        [
            "ask_placeholder",
            "banners",
            "bridge_errors",
            "canned_asks",
            "cc_bar",
            "cc_calls",
            "dot",
            "first_run",
            "gamma",
            "held",
            "idle",
            "indicator",
            "looking",
            "night_light",
            "notifications",
            "phones",
            "privacy",
            "protected",
            "reading",
            "reading_seen",
            "refused_loads",
            "surfaces",
            "teach_marks",
            "toplevels",
            "web_process_pids"
        ]
    );
    assert_eq!(
        v["surfaces"][0],
        json!({"kind": "test_page", "output": "HEADLESS-1", "visible": true, "has_view": true})
    );
    assert_eq!(v["toplevels"][0]["title"], "Tax \u{202e}gpj.exe");
    assert_eq!(
        v["gamma"][0],
        json!({"output": "HEADLESS-1", "bound": true, "size": 256, "applied": true, "failed": false})
    );
    assert_eq!(
        v["protected"][0],
        json!({"surface": "dock", "what": "card", "rect": [10.0, 20.0, 300.0, 120.0]})
    );
    assert_eq!(
        (
            v["cc_bar"].clone(),
            v["cc_calls"].clone(),
            v["looking"].clone()
        ),
        (json!("looking"), json!(2), json!(true))
    );
    assert_eq!(
        v["teach_marks"][0],
        json!({"kind": "arrow", "rect": {"x": 110.0, "y": 70.0, "w": 80.0, "h": 24.0}, "text": "", "n": 0})
    );
    let back: ShellTestState = serde_json::from_value(v).unwrap();
    assert_eq!(back, state);
}

#[test]
fn default_state_is_empty() {
    // Every field, whatever fields there are: empty, zero, false or null (an object's fields
    // too), so a field added later is held to the same rule without listing it here.
    fn empty(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Null => true,
            serde_json::Value::Bool(b) => !b,
            serde_json::Value::Number(n) => n.as_f64() == Some(0.0),
            serde_json::Value::String(s) => s.is_empty(),
            serde_json::Value::Array(a) => a.is_empty(),
            serde_json::Value::Object(o) => o.values().all(empty),
        }
    }
    let v = serde_json::to_value(ShellTestState::default()).unwrap();
    let fields = v.as_object().expect("an object");
    for key in [
        "surfaces",
        "indicator",
        "web_process_pids",
        "cc_calls",
        "looking",
    ] {
        assert!(fields.contains_key(key), "{key} is missing");
    }
    for (k, x) in fields {
        assert!(empty(x), "{k} is not empty by default: {x}");
    }
}
