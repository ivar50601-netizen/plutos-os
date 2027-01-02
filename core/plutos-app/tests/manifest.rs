//! The manifest (`app.toml`): what it reads, and what it refuses.

use plutos_app::manifest::{Manifest, Window};

/// The System monitor's manifest, as its folder will hold it.
const MONITOR: &str = r#"id = "org.pikkoos.Monitor"
name = "System monitor"
command = "monitor"
comment = "See what each app is using, and quit one that slows the computer down"
window = { width = 720, height = 600 }
targets = false
categories = ["System", "Monitor"]
keywords = ["task manager", "activity", "processes", "memory", "cpu", "slow"]
owns = ["monitor"]
"#;

/// The smallest good manifest. Each case below changes one line of it.
const BASE: &[(&str, &str)] = &[
    ("id", r#""org.example.Hello""#),
    ("name", r#""Hello""#),
    ("command", r#""hello""#),
    ("window", "{ width = 400, height = 300 }"),
    ("categories", r#"["Utility"]"#),
];

/// `BASE` with `key` set to `value` (added when `BASE` has no such key).
fn with(key: &str, value: &str) -> String {
    let mut lines: Vec<String> = BASE
        .iter()
        .filter(|(k, _)| *k != key)
        .map(|(k, v)| format!("{k} = {v}"))
        .collect();
    lines.push(format!("{key} = {value}"));
    lines.join("\n")
}

#[test]
fn the_monitor_manifest_parses() {
    let m = Manifest::parse(MONITOR).expect("the monitor's manifest is good");
    assert_eq!(m.id, "org.pikkoos.Monitor");
    assert_eq!(m.name, "System monitor");
    assert_eq!(m.command, "monitor");
    assert_eq!(
        m.comment.as_deref(),
        Some("See what each app is using, and quit one that slows the computer down")
    );
    assert_eq!(
        m.window,
        Window {
            width: 720,
            height: 600
        }
    );
    assert!(!m.targets);
    assert_eq!(m.categories, ["System", "Monitor"]);
    assert_eq!(
        m.keywords,
        [
            "task manager",
            "activity",
            "processes",
            "memory",
            "cpu",
            "slow"
        ]
    );
    assert_eq!(m.owns, Some(vec!["monitor".to_string()]));
    // What it leaves out takes the defaults.
    assert!(m.pap);
    assert_eq!(m.csp, "default");
    assert!(m.aliases.is_empty());
    assert!(!m.framed_pages);
    assert!(!m.top_tabs);
    assert!(m.flags.is_empty());
    assert_eq!(m.owns_resolved(true), ["monitor"]);
}

#[test]
fn the_base_manifest_is_good() {
    let text = BASE
        .iter()
        .map(|(k, v)| format!("{k} = {v}"))
        .collect::<Vec<_>>()
        .join("\n");
    Manifest::parse(&text).expect("the base manifest is good");
}

#[test]
fn each_rule_names_its_field() {
    let long_id = format!(r#""org.example.{}""#, "a".repeat(90));
    let long_name = format!(r#""{}""#, "n".repeat(61));
    let long_command = format!(r#""{}""#, "c".repeat(32));
    let long_ns = format!(r#"["{}"]"#, "x".repeat(33));
    let long_comment = format!(r#""{}""#, "w".repeat(121));
    let long_keyword = format!(r#"["{}"]"#, "k".repeat(41));
    let cases: &[(&str, &str)] = &[
        ("id", r#""hello""#),
        ("id", r#""org.example""#),
        ("id", r#""org.example.1x""#),
        ("id", r#""org..example.Hello""#),
        ("id", r#""org.example.Hel-lo""#),
        ("id", &long_id),
        ("name", r#""""#),
        ("name", &long_name),
        ("name", r#""Hi\u0007""#),
        ("command", r#""Hello""#),
        ("command", r#""h""#),
        ("command", r#""1hello""#),
        ("command", r#""hel_lo""#),
        ("command", &long_command),
        ("command", r#""made""#),
        ("command", r#""dev""#),
        ("command", r#""install""#),
        ("aliases", r#"["Bad"]"#),
        ("aliases", r#"["install"]"#),
        ("aliases", r#"["hello"]"#),
        ("aliases", r#"["hi", "hi"]"#),
        ("window", "{ width = 199, height = 300 }"),
        ("window", "{ width = 400, height = 4097 }"),
        ("window", "{ width = 5000, height = 300 }"),
        ("owns", r#"["Hello"]"#),
        ("owns", r#"["hello_"]"#),
        ("owns", r#"["_hello"]"#),
        ("owns", r#"["hel__lo"]"#),
        ("owns", r#"["hel-lo"]"#),
        ("owns", &long_ns),
        ("owns", r#"["app"]"#),
        ("owns", r#"["pap"]"#),
        ("owns", r#"["app_store"]"#),
        ("owns", r#"["pap_x"]"#),
        ("owns", r#"["hello", "hello"]"#),
        ("categories", "[]"),
        ("categories", r#"["9Lives"]"#),
        ("categories", r#"["Two words"]"#),
        ("comment", &long_comment),
        ("keywords", r#"[""]"#),
        ("keywords", r#"["a;b"]"#),
        ("keywords", &long_keyword),
        ("flags", r#"["alarm <id>"]"#),
        ("flags", r#"["--alarm"]"#),
        ("flags", r#"["--alarm <>"]"#),
        ("flags", r#"["--Alarm <id>"]"#),
        ("flags", r#"["--alarm <id> <more>"]"#),
        ("flags", r#"["--alarm=<id>"]"#),
        ("flags", r#"["--alarm <id>", "--alarm <n>"]"#),
        ("flags", r#"["--place <where>"]"#),
        ("flags", r#"["--page <id>"]"#),
        ("flags", r#"["--detail <id>"]"#),
    ];
    for (field, value) in cases {
        let text = with(field, value);
        let Err(errors) = Manifest::parse(&text) else {
            panic!("{field} = {value} is refused");
        };
        assert_eq!(
            errors.len(),
            1,
            "{field} = {value}: one message, got {errors:?}"
        );
        assert!(
            errors[0].contains(field),
            "{field} = {value}: the message names the field: {:?}",
            errors[0]
        );
    }
}

#[test]
fn the_edges_of_each_rule_pass() {
    let id_100 = format!(r#""org.example.{}""#, "a".repeat(88));
    let name_60 = format!(r#""{}""#, "n".repeat(60));
    let command_31 = format!(r#""{}""#, "c".repeat(31));
    let ns_32 = format!(r#"["{}"]"#, "x".repeat(32));
    let comment_120 = format!(r#""{}""#, "w".repeat(120));
    let keyword_40 = format!(r#"["{}"]"#, "k".repeat(40));
    let cases: &[(&str, &str)] = &[
        ("id", &id_100),
        ("id", r#""Org.Example2.Hello3.Deep""#),
        ("name", r#""A""#),
        ("name", &name_60),
        ("command", r#""hi""#),
        ("command", r#""h1""#),
        ("command", &command_31),
        ("aliases", r#"["hi", "hey"]"#),
        ("window", "{ width = 200, height = 4096 }"),
        ("owns", r#"["hello", "hello_job", "h2_x9"]"#),
        ("owns", &ns_32),
        ("owns", "[]"),
        ("categories", r#"["Utility", "X-Plutos2"]"#),
        ("comment", &comment_120),
        ("keywords", &keyword_40),
        ("flags", r#"["--alarm <id>"]"#),
        ("flags", r#"["--a1 <x>", "--go-to <some-id>"]"#),
        ("top_tabs", "true"),
    ];
    for (field, value) in cases {
        let text = with(field, value);
        if let Err(errors) = Manifest::parse(&text) {
            panic!("{field} = {value} is good, got {errors:?}");
        }
    }
}

#[test]
fn every_failure_is_reported() {
    let text = r#"
id = "hello"
name = ""
command = "made"
window = { width = 1, height = 300 }
categories = []
"#;
    let errors = Manifest::parse(text).expect_err("all bad");
    assert_eq!(errors.len(), 5, "{errors:?}");
    for field in ["id", "name", "command", "window", "categories"] {
        assert!(
            errors.iter().any(|e| e.contains(field)),
            "{field} is named: {errors:?}"
        );
    }
}

#[test]
fn unknown_keys_are_refused() {
    let errors = Manifest::parse(&with("colour", r#""blue""#)).expect_err("an unknown key");
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("colour"), "{errors:?}");

    let errors = Manifest::parse(&with("window", "{ width = 400, height = 300, depth = 2 }"))
        .expect_err("an unknown key in the window");
    assert!(errors[0].contains("depth"), "{errors:?}");

    // A missing key and a wrong type are refused the same way.
    let missing: String = BASE
        .iter()
        .filter(|(k, _)| *k != "command")
        .map(|(k, v)| format!("{k} = {v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let errors = Manifest::parse(&missing).expect_err("no command");
    assert!(errors[0].contains("command"), "{errors:?}");
    Manifest::parse(&with("targets", r#""yes""#)).expect_err("targets is true or false");
}

#[test]
fn owns_defaults_to_the_command() {
    let m = Manifest::parse(&with("comment", r#""Says hello""#)).expect("good");
    assert_eq!(m.owns, None);
    // With a backend the app answers its command's namespace; without one, none.
    assert_eq!(m.owns_resolved(true), ["hello"]);
    assert!(m.owns_resolved(false).is_empty());

    // Written out, owns is what it says.
    let m = Manifest::parse(&with("owns", r#"["hello", "hello_job"]"#)).expect("good");
    assert_eq!(m.owns_resolved(true), ["hello", "hello_job"]);
    let m = Manifest::parse(&with("owns", "[]")).expect("good");
    assert!(m.owns_resolved(true).is_empty());

    // A command that can't be a namespace needs owns written out.
    let errors = Manifest::parse(&with("command", r#""text-editor""#)).expect_err("no owns");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("owns"), "{errors:?}");
    let text = with("command", r#""text-editor""#) + "\nowns = [\"text\"]";
    let m = Manifest::parse(&text).expect("owns written out");
    assert_eq!(m.owns_resolved(true), ["text"]);
}
