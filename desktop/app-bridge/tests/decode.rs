//! The app bridge is a security boundary: these tests pin what app pages may send.

use std::any::TypeId;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use pikko_app_bridge::{
    Angle, AppAgentReply, AppCall, AppEnvelope, AppError, AppId, AppNs, CalcEvalReply, CalcState,
    CalcTab, EvalMode, FileResultView, MAX_COMPRESS_ITEMS, MAX_MESSAGE_BYTES,
    MAX_PAP_MESSAGE_BYTES, PasteMode, allowed, decode, decode_shared,
};
use ts_rs::{Config, TS, TypeVisitor};

const ALL_APPS: [AppId; 4] = [AppId::Calculator, AppId::Notes, AppId::Files, AppId::Viewer];
const ALL_NS: [AppNs; 6] = [
    AppNs::App,
    AppNs::Calc,
    AppNs::Notes,
    AppNs::Files,
    AppNs::Viewer,
    AppNs::Agent,
];

fn call(name: &str, args: &str) -> String {
    format!(r#"{{"id":7,"body":{{"call":"{name}","args":{args}}}}}"#)
}

#[test]
fn app_ids_are_the_bus_names() {
    assert_eq!(AppId::Calculator.app_id(), "org.pikkoos.Calculator");
    assert_eq!(AppId::Notes.app_id(), "org.pikkoos.Notes");
    assert_eq!(AppId::Files.app_id(), "org.pikkoos.Files");
    assert_eq!(AppId::Viewer.app_id(), "org.pikkoos.Viewer");
}

#[test]
fn a_good_message_decodes() {
    let env = decode(
        AppId::Notes,
        &call("app_set_title", r#"{"title":"Shopping"}"#),
    )
    .unwrap();
    assert_eq!(env.id, 7);
    assert_eq!(
        env.body,
        AppCall::AppSetTitle {
            title: "Shopping".into()
        }
    );
    assert_eq!(env.body.namespace(), AppNs::App);
    // Calls without arguments may leave `args` out or null... only if canonical.
    let ready = decode(AppId::Viewer, r#"{"id":1,"body":{"call":"app_ready"}}"#);
    let ready_null = decode(
        AppId::Viewer,
        r#"{"id":1,"body":{"call":"app_ready","args":null}}"#,
    );
    // Whatever the canonical form is, it must work for every app.
    assert!(ready.is_ok() || ready_null.is_ok());
}

#[test]
fn unknown_field_rejected() {
    let cases = [
        r#"{"id":1,"body":{"call":"app_ready"},"extra":1}"#.to_string(),
        r#"{"id":1,"body":{"call":"app_set_title","args":{"title":"x","path":"/etc"}}}"#
            .to_string(),
        r#"{"id":1,"body":{"call":"app_set_title","args":{"title":"x"},"more":1}}"#.to_string(),
        r#"{"id":1,"body":{"call":"no_such_call"}}"#.to_string(),
        r#"{"id":1,"body":{"call":"app_set_title","args":{}}}"#.to_string(),
        r#"[1,{"call":"app_ready"}]"#.to_string(),
        r#"{"id":1,"id":2,"body":{"call":"app_ready"}}"#.to_string(),
        "not json".to_string(),
    ];
    for raw in cases {
        let e = decode(AppId::Files, &raw).unwrap_err();
        assert!(matches!(e, AppError::Malformed(_)), "{raw}: {e:?}");
    }
}

#[test]
fn over_64k_rejected_before_parsing() {
    assert_eq!(MAX_MESSAGE_BYTES, 65_536);
    // Not even JSON: a size error proves nothing was parsed. A PAP frame may
    // be a little over 64 KiB (tests/pap.rs), so that is the parse cap.
    let raw = "x".repeat(MAX_PAP_MESSAGE_BYTES + 1);
    assert_eq!(decode(AppId::Files, &raw), Err(AppError::TooLarge));
    // Exactly at the cap is parsed (and here is malformed, not too large).
    let at = "x".repeat(MAX_PAP_MESSAGE_BYTES);
    assert!(matches!(
        decode(AppId::Files, &at),
        Err(AppError::Malformed(_))
    ));
    // A valid message padded over the cap is still too large.
    let text = "a".repeat(MAX_MESSAGE_BYTES);
    let big = call("agent_ask", &format!(r#"{{"text":"{text}"}}"#));
    assert_eq!(decode(AppId::Files, &big), Err(AppError::TooLarge));
}

#[test]
fn calculator_cannot_call_agent() {
    let raw = call("agent_ask", r#"{"text":"hi"}"#);
    assert_eq!(
        decode(AppId::Calculator, &raw),
        Err(AppError::NotAllowed(AppNs::Agent))
    );
    for app in [AppId::Notes, AppId::Viewer] {
        assert_eq!(decode(app, &raw), Err(AppError::NotAllowed(AppNs::Agent)));
    }
}

#[test]
fn files_may_ask_notes_may_not() {
    let id = "00000000-0000-0000-0000-000000000001";
    let raws = [
        call("agent_ask", r#"{"text":"find my tax papers"}"#),
        call("agent_approve", &format!(r#"{{"id":"{id}"}}"#)),
        call("agent_decline", &format!(r#"{{"id":"{id}"}}"#)),
        call("agent_undo", &format!(r#"{{"change_id":"{id}"}}"#)),
    ];
    for raw in &raws {
        assert!(decode(AppId::Files, raw).is_ok(), "{raw}");
        assert_eq!(
            decode(AppId::Notes, raw),
            Err(AppError::NotAllowed(AppNs::Agent)),
            "{raw}"
        );
    }
    // Every app may use the app namespace.
    for app in ALL_APPS {
        assert!(decode(app, &call("app_set_title", r#"{"title":"T"}"#)).is_ok());
    }
}

#[test]
fn zip_files_and_jobs_are_for_files_only() {
    let raws = [
        call("files_zip_look", r#"{"token":"t"}"#),
        r#"{"id":7,"body":{"call":"files_zip_look_stop"}}"#.to_owned(),
        call("files_zip_extract", r#"{"token":"t","anyway":false}"#),
        call("files_zip_extract_to", r#"{"token":"t","anyway":true}"#),
        call("files_compress", r#"{"tokens":["a","b"]}"#),
        r#"{"id":7,"body":{"call":"files_jobs"}}"#.to_owned(),
        call("files_job_cancel", r#"{"job":3}"#),
        call("files_job_undo", r#"{"job":4294967295}"#),
    ];
    for raw in &raws {
        let env = decode(AppId::Files, raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Files, "{raw}");
        for app in [AppId::Calculator, AppId::Notes, AppId::Viewer] {
            assert_eq!(decode(app, raw), Err(AppError::NotAllowed(AppNs::Files)));
        }
    }
    let token = |n: usize| "t".repeat(n);
    for (name, rest) in [
        ("files_zip_look", ""),
        ("files_zip_extract", r#","anyway":false"#),
        ("files_zip_extract_to", r#","anyway":false"#),
    ] {
        let raw = |n| call(name, &format!(r#"{{"token":"{}"{rest}}}"#, token(n)));
        assert!(decode(AppId::Files, &raw(255)).is_ok(), "{name}");
        assert!(matches!(
            decode(AppId::Files, &raw(256)),
            Err(AppError::Malformed(_))
        ));
    }
    let tokens = |n: usize, of: usize| {
        let all = vec![format!("\"{}\"", token(of)); n].join(",");
        call("files_compress", &format!(r#"{{"tokens":[{all}]}}"#))
    };
    // As many tokens as one message holds: a token is 32 characters.
    let most = MAX_COMPRESS_ITEMS;
    assert!(tokens(most, 32).len() <= MAX_MESSAGE_BYTES);
    assert!(decode(AppId::Files, &tokens(most, 32)).is_ok());
    assert!(decode(AppId::Files, &tokens(1, 255)).is_ok());
    for raw in [tokens(most + 1, 32), tokens(1, 256)] {
        assert!(matches!(
            decode(AppId::Files, &raw),
            Err(AppError::Malformed(_))
        ));
    }
    for (name, args) in [
        // So is what a new zip is called.
        ("files_compress", r#"{"tokens":["t"],"name":"a.zip"}"#),
        ("files_compress", r#"{"tokens":["t"],"dest":"t"}"#),
        ("files_compress", r#"{"token":"t"}"#),
        ("files_compress", r#"{"tokens":"t"}"#),
        // Where it goes is the host's to say, and the question is answered
        // in words or not at all.
        (
            "files_zip_extract",
            r#"{"token":"t","anyway":false,"dest":"t"}"#,
        ),
        ("files_zip_extract", r#"{"token":"t"}"#),
        ("files_zip_extract", r#"{"token":"t","anyway":"yes"}"#),
        ("files_job_cancel", r#"{"job":-1}"#),
        ("files_job_cancel", r#"{"job":4294967296}"#),
        ("files_job_undo", r#"{"job":"3"}"#),
    ] {
        assert!(
            matches!(
                decode(AppId::Files, &call(name, args)),
                Err(AppError::Malformed(_))
            ),
            "{name} {args}"
        );
    }
}

#[test]
fn permission_table_is_exact() {
    use AppNs::*;
    let table: [(AppId, &[AppNs]); 4] = [
        (AppId::Calculator, &[App, Calc]),
        (AppId::Notes, &[App, Notes]),
        (AppId::Files, &[App, Files, Agent]),
        (AppId::Viewer, &[App, Viewer]),
    ];
    for (app, ok) in table {
        for ns in ALL_NS {
            assert_eq!(allowed(app, ns), ok.contains(&ns), "{app:?} {ns:?}");
        }
    }
}

#[test]
fn title_is_at_most_120_chars() {
    let ok = "ந".repeat(120);
    assert!(
        decode(
            AppId::Notes,
            &call("app_set_title", &format!(r#"{{"title":"{ok}"}}"#))
        )
        .is_ok()
    );
    let long = "ந".repeat(121);
    assert!(matches!(
        decode(
            AppId::Notes,
            &call("app_set_title", &format!(r#"{{"title":"{long}"}}"#))
        ),
        Err(AppError::Malformed(_))
    ));
}

#[test]
fn saved_state_is_at_most_32_kb_and_every_app_may_keep_it() {
    let ok = "a".repeat(32 * 1024);
    let env = |s: &str| call("app_save_state", &format!(r#"{{"state":"{s}"}}"#));
    for app in ALL_APPS {
        assert!(decode(app, &env(&ok)).is_ok(), "{app:?}");
    }
    let long = "a".repeat(32 * 1024 + 1);
    assert!(matches!(
        decode(AppId::Calculator, &env(&long)),
        Err(AppError::Malformed(_))
    ));
    assert_eq!(
        AppCall::AppSaveState { state: "x".into() }.namespace(),
        AppNs::App
    );
    // Only the one field.
    assert!(
        decode(
            AppId::Calculator,
            &call("app_save_state", r#"{"state":"x","path":"/etc"}"#)
        )
        .is_err()
    );
}

const CALC_STATE: &str = r#"{"mode":"scientific","angle":"radians","history":[{"expr":"6×7","result":"42"}],"convert":{"category":"length","from":"km","to":"mi","value":"10"}}"#;

#[test]
fn calculator_calls_decode_and_are_the_calc_namespace() {
    let ok = [
        call(
            "calc_eval",
            r#"{"expr":"18500÷4","mode":"standard","angle":"degrees"}"#,
        ),
        call(
            "calc_convert",
            r#"{"category":"length","from":"km","to":"mi","value":"10"}"#,
        ),
        r#"{"id":7,"body":{"call":"calc_load_state"}}"#.to_string(),
        call("calc_save_state", &format!(r#"{{"state":{CALC_STATE}}}"#)),
        r#"{"id":7,"body":{"call":"calc_grouping"}}"#.to_string(),
    ];
    for raw in &ok {
        let env = decode(AppId::Calculator, raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Calc, "{raw}");
        for other in [AppId::Notes, AppId::Files, AppId::Viewer] {
            assert_eq!(
                decode(other, raw),
                Err(AppError::NotAllowed(AppNs::Calc)),
                "{other:?} {raw}"
            );
        }
    }
    match decode(AppId::Calculator, &ok[0]).unwrap().body {
        AppCall::CalcEval { expr, mode, angle } => {
            assert_eq!(expr, "18500÷4");
            assert_eq!(mode, EvalMode::Standard);
            assert_eq!(angle, Angle::Degrees);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn calculator_calls_refuse_extras_and_oversize_fields() {
    let bad = [
        // an unknown field, a float where text goes, an unknown unit category
        call(
            "calc_eval",
            r#"{"expr":"1","mode":"standard","angle":"degrees","path":"/etc"}"#,
        ),
        call(
            "calc_eval",
            r#"{"expr":1,"mode":"standard","angle":"degrees"}"#,
        ),
        call(
            "calc_convert",
            r#"{"category":"currency","from":"inr","to":"usd","value":"1"}"#,
        ),
        call(
            "calc_convert",
            &format!(
                r#"{{"category":"length","from":"km","to":"mi","value":"{}"}}"#,
                "9".repeat(65)
            ),
        ),
        call(
            "calc_save_state",
            r#"{"state":{"mode":"currency","angle":"degrees","history":[],"convert":null}}"#,
        ),
        // 31 history rows
        call(
            "calc_save_state",
            &format!(
                r#"{{"state":{{"mode":"standard","angle":"degrees","history":[{}],"convert":null}}}}"#,
                vec![r#"{"expr":"1","result":"1"}"#; 31].join(",")
            ),
        ),
        // a long row
        call(
            "calc_save_state",
            &format!(
                r#"{{"state":{{"mode":"standard","angle":"degrees","history":[{{"expr":"{}","result":"1"}}],"convert":null}}}}"#,
                "1".repeat(401)
            ),
        ),
    ];
    for raw in &bad {
        assert!(
            matches!(decode(AppId::Calculator, raw), Err(AppError::Malformed(_))),
            "{raw}"
        );
    }
    // A state with no `convert` key at all is the same as null.
    let no_convert = call(
        "calc_save_state",
        r#"{"state":{"mode":"standard","angle":"degrees","history":[]}}"#,
    );
    assert!(decode(AppId::Calculator, &no_convert).is_ok());
}

#[test]
fn calc_state_survives_a_round_trip() {
    let s: CalcState = serde_json::from_str(CALC_STATE).unwrap();
    assert_eq!(s.mode, CalcTab::Scientific);
    assert_eq!(s.history[0].result, "42");
    assert_eq!(
        serde_json::to_value(&s).unwrap()["convert"]["category"],
        "length"
    );
    let again: CalcState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(again, s);
}

const ANA: &str = r#"{"id":null,"first":"Ana","last":"Ruiz","shown":"","company":"","title":"","phones":[{"at":null,"kind":"mobile","label":"","value":"555-0101"}],"emails":[],"links":[],"addresses":[{"at":0,"kind":"own","label":"Beach","street":"","city":"Springfield","region":"","postcode":"","country":""}],"birthday":{"day":2,"month":4,"year":""},"note":null}"#;
const WHO: &str = "2b7f3d0e-6b1c-4f64-9d1e-7a3c5b8e9f01";

#[test]
fn the_contacts_calls_belong_to_contacts_alone() {
    assert_eq!(AppId::Contacts.app_id(), "org.pikkoos.Contacts");
    for raw in [
        call("contacts_list", r#"{"query":"ana"}"#),
        call("contacts_get", &format!(r#"{{"id":"{WHO}"}}"#)),
        call("contacts_save", &format!(r#"{{"person":{ANA}}}"#)),
        call("contacts_draft", &format!(r#"{{"person":{ANA}}}"#)),
        call("contacts_draft", r#"{"person":null}"#),
        call("contacts_delete", &format!(r#"{{"id":"{WHO}"}}"#)),
        call("contacts_import", "null"),
        call("contacts_opened", "null"),
        call("contacts_add", &format!(r#"{{"id":"{WHO}"}}"#)),
        call("contacts_export", r#"{"id":null}"#),
        call("contacts_export", &format!(r#"{{"id":"{WHO}"}}"#)),
        call("contacts_duplicates", "null"),
        call("contacts_merge", &format!(r#"{{"ids":["{WHO}"]}}"#)),
        call("contacts_undo", "null"),
    ] {
        let raw = raw.replace(r#","args":null"#, "");
        let env = decode(AppId::Contacts, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Contacts, "{raw}");
        for other in [
            AppId::Notes,
            AppId::Files,
            AppId::Calculator,
            AppId::Settings,
        ] {
            assert!(decode(other, &raw).is_err(), "{other:?} {raw}");
        }
    }
    for ns in ALL_NS {
        assert_eq!(allowed(AppId::Contacts, ns), ns == AppNs::App, "{ns:?}");
    }
}

#[test]
fn the_contacts_calls_refuse_paths_and_what_they_dont_know() {
    let save = |person: &str| call("contacts_save", &format!(r#"{{"person":{person}}}"#));
    assert!(decode(AppId::Contacts, &save(ANA)).is_ok());
    let list = |n: usize| {
        let query = "ழ".repeat(n);
        call("contacts_list", &format!(r#"{{"query":"{query}"}}"#))
    };
    assert!(decode(AppId::Contacts, &list(200)).is_ok());
    for raw in [
        list(201),
        save(&ANA.replace(r#""note":null"#, r#""note":null,"photo":"x""#)),
        save(&ANA.replace(r#""kind":"mobile""#, r#""kind":"satellite""#)),
        save(&ANA.replace(r#""day":2"#, r#""day":-2"#)),
        save(&ANA.replace(r#""first":"Ana","#, "")),
        call("contacts_get", r#"{"id":"../notes/1"}"#),
        call("contacts_import", r#"{"path":"/etc/passwd"}"#),
        call("contacts_add", "null"),
        call("contacts_export", r#"{"id":null,"path":"/tmp/x.vcf"}"#),
    ] {
        assert!(decode(AppId::Contacts, &raw).is_err(), "{raw}");
    }
}

#[test]
fn error_words_are_plain_english() {
    for e in [
        AppError::TooLarge,
        AppError::Malformed("bad".into()),
        AppError::NotAllowed(AppNs::Agent),
    ] {
        let w = e.words();
        assert!(w.ends_with('.') && w.len() > 10, "{w}");
        assert!(
            !w.contains("Agent") && !w.contains("bad") && !w.contains("::"),
            "{w}"
        );
    }
}

#[test]
fn agent_reply_shapes() {
    let files = AppAgentReply::Files {
        message: "Found 1".into(),
        place: Some(pikko_ipc::Where::Cloud),
        results: vec![FileResultView {
            token: "0".repeat(32),
            name: "a.pdf".into(),
            folder: "Documents".into(),
            size: Some(1024),
            modified: Some(1_700_000_000),
        }],
        hidden: 2,
    };
    let v = serde_json::to_value(&files).unwrap();
    assert_eq!(v["kind"], "files");
    assert_eq!(v["data"]["place"], "cloud");
    assert_eq!(v["data"]["results"][0]["size"], 1024);
    let card = AppAgentReply::Card(pikko_app_bridge::AgentCard::Refused {
        message: "No.".into(),
    });
    let v = serde_json::to_value(&card).unwrap();
    assert_eq!(v["kind"], "card");
    assert_eq!(v["data"]["kind"], "refused");
    let back: AppAgentReply = serde_json::from_value(v).unwrap();
    assert_eq!(back, card);
    assert_eq!(serde_json::to_value(PasteMode::Move).unwrap(), "move");
}

// -------------------------------------------------------- generated types

fn forbidden(name: &str) -> bool {
    const NAMES: [&str; 9] = [
        "path", "cmd", "command", "url", "argv", "uri", "exec", "program", "script",
    ];
    const SUFFIXES: [&str; 5] = ["_path", "_cmd", "_command", "_url", "_uri"];
    let n = name.to_ascii_lowercase();
    NAMES.contains(&n.as_str()) || SUFFIXES.iter().any(|s| n.ends_with(s))
}

fn secret_named(name: &str) -> bool {
    // `key` is never a secret in an app call: a made app's storage name
    // (`MadeDataGet`, `MadeDataSet`) or a shortcut's keys (`InputSetShortcut`).
    // A cloud key is typed in the shell's native field, never in a page.
    if name == "key" {
        return false;
    }
    const NAMES: [&str; 5] = ["password", "passphrase", "psk", "secret", "key"];
    const SUFFIXES: [&str; 3] = ["_key", "_secret", "_password"];
    let n = name.to_ascii_lowercase();
    NAMES.contains(&n.as_str()) || SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// The names written as `name:` or `name?:` or `"name":` in TypeScript text.
fn field_names(ts: &str) -> Vec<String> {
    let bytes = ts.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < bytes.len()
                && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
            {
                i += 1;
            }
            let word = &ts[start..i];
            let mut j = i;
            if j < bytes.len() && bytes[j] == b'"' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'?' {
                j += 1;
            }
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                out.push(word.to_owned());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Every exported type `T` reaches (itself first), each by `TS::inline()`.
fn inline_types_from<T: TS + 'static>() -> Vec<(String, String)> {
    struct Collect<'a> {
        cfg: &'a Config,
        seen: HashSet<TypeId>,
        out: Vec<(String, String)>,
    }
    impl TypeVisitor for Collect<'_> {
        fn visit<T: TS + 'static + ?Sized>(&mut self) {
            if T::output_path().is_none() || !self.seen.insert(TypeId::of::<T>()) {
                return;
            }
            self.out.push((T::name(self.cfg), T::inline(self.cfg)));
            T::visit_dependencies(self);
        }
    }
    let cfg = Config::new();
    let mut c = Collect {
        cfg: &cfg,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    c.visit::<T>();
    c.out
}

/// The one field name a call may have that looks like a destination: Task 11
/// adds `FilesConnect { address }` and whitelists it here, in this same test.
/// Nothing is whitelisted yet. (`pac_config` in Settings' `NetProxySet` is a
/// proxy-config address that is stored, never fetched, and its name does not
/// trip the check, so it needs no entry.)
const WHITELISTED: [&str; 0] = [];

#[test]
fn no_call_takes_a_path_or_command() {
    let types = inline_types_from::<AppCall>();
    let names: Vec<&str> = types.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names[0], "AppCall", "{names:?}");
    let call_inline = &types[0].1;
    assert_eq!(
        call_inline.matches("{ \"call\": ").count(),
        // main's 305, Plutos Browser's: 45b 8, 45c 5, 45d 6, 45i 2, 45m 3,
        // the new tab page 1. (The System monitor's 2 and Clock's 16 went with
        // them to their own folders.) The App store's front page, categories
        // and app pages: 4; its picks, updates, Open and Save: 5; charts and
        // ratings: 2; events: 1. Office's `office_preview`. Suggestions for
        // repeated jobs: 3.
        // Contacts: 12. The Video player's 10. Calendar's 11. The text
        // editor's 12 (one is Viewer's). Connectors' 5.
        // Slides' drafts: 5 (draft end and clear, recover find, take, drop).
        // Camera's answer to the close question: 1.
        389,
        "{call_inline}"
    );

    let mut seen = Vec::new();
    for (ty, inline) in &types {
        for f in field_names(inline) {
            assert!(
                !forbidden(&f) || WHITELISTED.contains(&f.as_str()),
                "{ty} has a field named `{f}`: {inline}"
            );
            assert!(!secret_named(&f), "{ty} has a secret-named field `{f}`");
            seen.push(f);
        }
    }
    for expected in [
        "call",
        "args",
        "title",
        "text",
        "id",
        "change_id",
        "state",
        "expr",
        "history",
    ] {
        assert!(seen.iter().any(|f| f == expected), "{expected}: {seen:?}");
    }
    // The scanner does catch a bad name.
    assert!(
        forbidden("path") && forbidden("open_url") && forbidden("Command") && !forbidden("text")
    );
}

#[test]
fn no_u64_or_float_reaches_typescript() {
    for (ty, inline) in inline_types_from::<AppEnvelope>()
        .into_iter()
        .chain(inline_types_from::<AppAgentReply>())
        .chain(inline_types_from::<CalcEvalReply>())
        .chain(inline_types_from::<pikko_app_bridge::CalcLoadReply>())
        .chain(inline_types_from::<pikko_app_bridge::CalendarView>())
        .chain(inline_types_from::<pikko_app_bridge::CalendarPreview>())
        .chain(inline_types_from::<pikko_app_bridge::VideoEvent>())
    {
        let words: Vec<&str> = inline
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .collect();
        assert!(!words.contains(&"bigint"), "{ty}: {inline}");
    }
}

fn committed_gen_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/gen/apps")
}

fn read_dir_files(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries {
        let p = e.unwrap().path();
        if p.is_file() {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            out.insert(name, std::fs::read_to_string(&p).unwrap());
        }
    }
    out
}

/// The committed TypeScript in `desktop/ui/src/gen/apps` is exactly what the
/// Rust types generate now.
#[test]
fn bindings_are_current() {
    // `export_to` is "../../ui/src/gen/apps/" relative to the export base
    // (pap-page's PAP types: "../../../desktop/ui/src/gen/apps/"), so a base
    // at `<tmp>/desktop/a/bindings` puts them all at
    // `<tmp>/desktop/ui/src/gen/apps`.
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bindings_are_current");
    let _ = std::fs::remove_dir_all(&tmp);
    let cfg = Config::new().with_out_dir(tmp.join("desktop/a/bindings"));
    AppEnvelope::export_all(&cfg).unwrap();
    AppAgentReply::export_all(&cfg).unwrap();
    AppNs::export_all(&cfg).unwrap();
    AppId::export_all(&cfg).unwrap();
    PasteMode::export_all(&cfg).unwrap();
    CalcEvalReply::export_all(&cfg).unwrap();
    pikko_app_bridge::CalcLoadReply::export_all(&cfg).unwrap();
    pikko_app_bridge::CalcGroupingReply::export_all(&cfg).unwrap();
    pikko_app_bridge::ContactView::export_all(&cfg).unwrap();
    pikko_app_bridge::ContactsDone::export_all(&cfg).unwrap();
    pikko_app_bridge::ContactsEvent::export_all(&cfg).unwrap();
    pikko_app_bridge::ContactsSame::export_all(&cfg).unwrap();
    pikko_app_bridge::ContactsView::export_all(&cfg).unwrap();
    pikko_app_bridge::NotesListReply::export_all(&cfg).unwrap();
    pikko_app_bridge::NoteView::export_all(&cfg).unwrap();
    pikko_app_bridge::NotesSummary::export_all(&cfg).unwrap();
    pikko_app_bridge::NotesEvent::export_all(&cfg).unwrap();
    pikko_app_bridge::ViewerInfoReply::export_all(&cfg).unwrap();
    pikko_app_bridge::ViewerChunk::export_all(&cfg).unwrap();
    pikko_app_bridge::PapHostEvent::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarView::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarDetails::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarSaved::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarImported::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarPreview::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarKept::export_all(&cfg).unwrap();
    pikko_app_bridge::CalendarNews::export_all(&cfg).unwrap();
    pikko_app_bridge::OpenReply::export_all(&cfg).unwrap();
    pikko_app_bridge::Preview::export_all(&cfg).unwrap();
    pikko_app_bridge::ZipView::export_all(&cfg).unwrap();
    pikko_app_bridge::ExtractReply::export_all(&cfg).unwrap();
    pikko_app_bridge::JobsView::export_all(&cfg).unwrap();
    pikko_app_bridge::BrowserState::export_all(&cfg).unwrap();

    let fresh = read_dir_files(&tmp.join("desktop/ui/src/gen/apps"));
    let committed = read_dir_files(&committed_gen_dir());
    assert!(!fresh.is_empty());
    // The roots above pull in the types they name, not every exported type,
    // so the committed folder holds more files than this list makes; each
    // file made here must be committed, word for word. ts-rs orders a file's
    // imports differently from run to run, so they are compared sorted.
    for (name, text) in &fresh {
        let Some(done) = committed.get(name) else {
            panic!(
                "desktop/ui/src/gen/apps/{name} is missing: run `cargo test -p pikko-app-bridge` and commit it"
            );
        };
        assert_eq!(
            imports_sorted(text),
            imports_sorted(done),
            "desktop/ui/src/gen/apps/{name} is out of date: run `cargo test -p pikko-app-bridge` and commit it"
        );
    }
}

/// `text` with its `import` lines in order, so two exports of one type
/// compare equal whatever order ts-rs wrote the imports in.
fn imports_sorted(text: &str) -> String {
    let (mut imports, rest): (Vec<&str>, Vec<&str>) =
        text.lines().partition(|l| l.starts_with("import "));
    imports.sort_unstable();
    imports.extend(rest);
    imports.join("\n")
}

const NOTE_ID: &str = "00000000-0000-0000-0000-0000000000a1";

#[test]
fn notes_calls_decode_and_are_the_notes_namespace() {
    let ok = [
        r#"{"id":7,"body":{"call":"notes_list"}}"#.to_string(),
        call("notes_get", &format!(r#"{{"id":"{NOTE_ID}"}}"#)),
        r#"{"id":7,"body":{"call":"notes_new"}}"#.to_string(),
        call(
            "notes_draft",
            &format!(r#"{{"id":"{NOTE_ID}","body":"milk\n- [ ] eggs"}}"#),
        ),
        call(
            "notes_save",
            &format!(r#"{{"id":"{NOTE_ID}","body":"milk","pinned":true}}"#),
        ),
        call("notes_delete", &format!(r#"{{"id":"{NOTE_ID}"}}"#)),
        call("notes_restore", &format!(r#"{{"id":"{NOTE_ID}"}}"#)),
        call("notes_summarise", &format!(r#"{{"id":"{NOTE_ID}"}}"#)),
        call(
            "notes_toggle_item",
            &format!(r#"{{"id":"{NOTE_ID}","line":2}}"#),
        ),
    ];
    for raw in &ok {
        let env = decode(AppId::Notes, raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Notes, "{raw}");
        for other in [AppId::Calculator, AppId::Files, AppId::Viewer] {
            assert_eq!(
                decode(other, raw),
                Err(AppError::NotAllowed(AppNs::Notes)),
                "{other:?} {raw}"
            );
        }
    }
}

#[test]
fn notes_calls_refuse_extras_paths_and_bad_ids() {
    let bad = [
        // a path where an id goes, an unknown field, a negative line, a float line
        call("notes_get", r#"{"id":"../../etc/passwd"}"#),
        call(
            "notes_get",
            &format!(r#"{{"id":"{NOTE_ID}","path":"/etc"}}"#),
        ),
        call(
            "notes_toggle_item",
            &format!(r#"{{"id":"{NOTE_ID}","line":-1}}"#),
        ),
        call(
            "notes_toggle_item",
            &format!(r#"{{"id":"{NOTE_ID}","line":1.5}}"#),
        ),
        call("notes_draft", &format!(r#"{{"id":"{NOTE_ID}","body":5}}"#)),
        call(
            "notes_save",
            &format!(r#"{{"id":"{NOTE_ID}","body":"x","pinned":"yes"}}"#),
        ),
    ];
    for raw in &bad {
        assert!(
            matches!(decode(AppId::Notes, raw), Err(AppError::Malformed(_))),
            "{raw}"
        );
    }
}

#[test]
fn notes_may_not_call_the_agent_or_files() {
    let raw = call("agent_ask", r#"{"text":"summarise"}"#);
    assert_eq!(
        decode(AppId::Notes, &raw),
        Err(AppError::NotAllowed(AppNs::Agent))
    );
}

// ---- Office: the union of Docs, Sheets and Slides, and nothing more ----------

#[test]
fn office_is_the_union_of_its_editors_and_never_the_agent() {
    use AppNs::*;
    assert_eq!(AppId::Office.app_id(), "org.pikkoos.Office");
    let want = [App, Office, Docs, Sheets, Slides];
    for ns in [
        App, Calc, Notes, Files, Viewer, Agent, Convert, HwCheck, Store, Docs, Sheets, Slides,
        Office, Photos, Music, MadeApp, Camera, Settings, Prefs, Net, Bt, Sound, Display, Power,
        Notify, Apps, Lang, Wallpaper, Ai, Print, Storage, Account, Sys,
    ] {
        assert_eq!(allowed(AppId::Office, ns), want.contains(&ns), "{ns:?}");
    }
    // Nobody else may make an Office call, and the editors' own apps are not widened.
    for app in [
        AppId::Docs,
        AppId::Sheets,
        AppId::Slides,
        AppId::Notes,
        AppId::Files,
    ] {
        assert!(!allowed(app, Office), "{app:?}");
    }
    assert!(!allowed(AppId::Docs, Sheets) && !allowed(AppId::Sheets, Slides));
}

#[test]
fn office_calls_decode_and_are_bounded() {
    let recent = decode(AppId::Office, r#"{"id":1,"body":{"call":"office_recent"}}"#)
        .or_else(|_| {
            decode(
                AppId::Office,
                r#"{"id":1,"body":{"call":"office_recent","args":null}}"#,
            )
        })
        .unwrap();
    assert_eq!(recent.body.namespace(), AppNs::Office);
    assert!(decode(AppId::Office, &call("office_dirty", r#"{"count":3}"#)).is_ok());
    assert!(decode(AppId::Office, &call("office_dirty", r#"{"count":200}"#)).is_err());
    assert!(decode(AppId::Docs, &call("office_dirty", r#"{"count":1}"#)).is_err());
    let preview = |token: &str| call("office_preview", &format!(r#"{{"token":"{token}"}}"#));
    assert!(decode(AppId::Office, &preview(&"a".repeat(32))).is_ok());
    assert!(decode(AppId::Office, &preview(&"a".repeat(65))).is_err());
    assert!(decode(AppId::Docs, &preview(&"a".repeat(32))).is_err());
    let closed = |tab: u32| {
        let args = format!(r#"{{"tab":{tab},"keep_draft":false}}"#);
        call("office_tab_closed", &args)
    };
    assert!(decode(AppId::Office, &closed(23)).is_ok());
    assert!(decode(AppId::Office, &closed(24)).is_err());
    assert!(decode(AppId::Docs, &closed(0)).is_err());
}

#[test]
fn only_office_may_name_a_tab_and_only_a_real_one() {
    let with_tab = |tab: u32| format!(r#"{{"id":7,"tab":{tab},"body":{{"call":"docs_new"}}}}"#);
    let with_tab_null =
        |tab: u32| format!(r#"{{"id":7,"tab":{tab},"body":{{"call":"docs_new","args":null}}}}"#);
    let ok = |t: u32| {
        decode(AppId::Office, &with_tab(t)).is_ok()
            || decode(AppId::Office, &with_tab_null(t)).is_ok()
    };
    assert!(ok(0) && ok(23));
    assert!(!ok(24) && !ok(255) && !ok(256));
    assert!(decode(AppId::Docs, &with_tab(0)).is_err());
    assert!(decode(AppId::Notes, &with_tab_null(0)).is_err());
    // No tab at all is the usual message.
    assert!(decode(AppId::Office, &call("app_set_title", r#"{"title":"x"}"#)).is_ok());
}

#[test]
fn a_template_is_named_never_a_path() {
    // Each editor starts a file from a template by its name from the closed list.
    for (editor, id, name) in [
        (AppId::Docs, "docs_new_from_template", "letter"),
        (AppId::Docs, "docs_new_from_template", "cv"),
        (AppId::Sheets, "sheets_new_from_template", "invoice"),
        (AppId::Sheets, "sheets_new_from_template", "budget"),
        (AppId::Slides, "slides_new_from_template", "presentation"),
        (AppId::Docs, "docs_new_from_template", "essay"),
    ] {
        let args = format!(r#"{{"template":"{name}"}}"#);
        assert!(decode(editor, &call(id, &args)).is_ok(), "{id} {name}");
    }
    // Office's own tabs may too (a tab is one of the editors).
    let tab =
        r#"{"id":7,"tab":2,"body":{"call":"docs_new_from_template","args":{"template":"essay"}}}"#;
    assert!(decode(AppId::Office, tab).is_ok());
    // A path, a made-up name, an extra field, or another app is refused.
    for bad in [
        r#"{"template":"/etc/passwd"}"#,
        r#"{"template":"../essay"}"#,
        r#"{"template":"poem"}"#,
        // One Home no longer offers.
        r#"{"template":"lab_report"}"#,
        r#"{"template":"essay","path":"/tmp/x"}"#,
        r#"{}"#,
    ] {
        assert!(
            decode(AppId::Docs, &call("docs_new_from_template", bad)).is_err(),
            "{bad}"
        );
    }
    assert!(
        decode(
            AppId::Notes,
            &call("docs_new_from_template", r#"{"template":"essay"}"#)
        )
        .is_err()
    );
}

// ---- Settings: the apps' rights (PAP Task 25) ---------------------------------

#[test]
fn the_rights_calls_belong_to_settings_alone_and_are_bounded() {
    let set = |id: &str| {
        call(
            "ai_pap_set",
            &format!(
                r#"{{"app_id":"{id}","rights":{{"see":true,"see_text":false,"act":true,"pixels":false,"teach":true}}}}"#
            ),
        )
    };
    for raw in [call("ai_pap_rights", "null"), set("org.example.Mail")] {
        let env = decode(AppId::Settings, &raw)
            .or_else(|_| decode(AppId::Settings, &raw.replace(r#","args":null"#, "")))
            .unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Ai, "{raw}");
        for other in [AppId::Notes, AppId::Files, AppId::Calculator, AppId::Office] {
            assert!(decode(other, &raw).is_err(), "{other:?} {raw}");
        }
    }
    assert!(decode(AppId::Settings, &set("")).is_err());
    assert!(decode(AppId::Settings, &set(&"a".repeat(256))).is_err());
    // All five switches, and nothing else.
    let missing = call("ai_pap_set", r#"{"app_id":"a","rights":{"see":true}}"#);
    assert!(decode(AppId::Settings, &missing).is_err());
    let extra = call(
        "ai_pap_set",
        r#"{"app_id":"a","rights":{"see":true,"see_text":true,"act":true,"pixels":true,"teach":true,"all":true}}"#,
    );
    assert!(decode(AppId::Settings, &extra).is_err());
}

// ---- Settings: Control from your phone ---------------------------------------

#[test]
fn the_phone_calls_belong_to_settings_alone() {
    for raw in [
        call("phone_info", "null"),
        call("phone_set_on", r#"{"on":true}"#),
        call("phone_pair_start", "null"),
        call("phone_pair_cancel", "null"),
        call("phone_allow", r#"{"code":"4821"}"#),
        call("phone_deny", "null"),
        call(
            "phone_remove",
            r#"{"id":"0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f"}"#,
        ),
        call("phone_remove_all", "null"),
    ] {
        let env = decode(AppId::Settings, &raw)
            .or_else(|_| decode(AppId::Settings, &raw.replace(r#","args":null"#, "")))
            .unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Ai, "{raw}");
        for other in [AppId::Notes, AppId::Files, AppId::Calculator, AppId::Office] {
            assert!(decode(other, &raw).is_err(), "{other:?} {raw}");
        }
    }
}

#[test]
fn the_phone_calls_are_bounded() {
    let bad = [
        call("phone_allow", r#"{"code":"48211"}"#),
        call("phone_allow", r#"{"code":"48a1"}"#),
        call("phone_allow", r#"{"code":""}"#),
        call("phone_remove", &format!(r#"{{"id":"{}"}}"#, "a".repeat(65))),
        call("phone_remove", r#"{"id":""}"#),
        call("phone_set_on", r#"{"on":"yes"}"#),
        call("phone_set_on", r#"{"on":true,"relay":"wss://x"}"#),
        call("phone_pair_start", r#"{"relay":"wss://elsewhere"}"#),
    ];
    for raw in &bad {
        assert!(decode(AppId::Settings, raw).is_err(), "{raw}");
    }
}

// ---- Plutos Browser: the chrome's own calls, and no one else's ---------------

#[test]
fn browser_chrome_calls_decode_for_the_browser_only() {
    use AppNs::*;
    assert_eq!(AppId::Browser.app_id(), "org.pikkoos.Browser");
    let bare = |c: &str| format!(r#"{{"id":7,"body":{{"call":"{c}"}}}}"#);
    let ok = [
        bare("browser_ready"),
        call("browser_navigate", r#"{"input":"https://example.com/"}"#),
        bare("browser_back"),
        bare("browser_forward"),
        bare("browser_reload"),
        bare("browser_stop"),
        call(
            "browser_page_area",
            r#"{"rect":{"x":0,"y":48,"width":1200,"height":672}}"#,
        ),
        bare("browser_open_firefox"),
    ];
    for raw in &ok {
        let env = decode(AppId::Browser, raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(env.body.namespace(), Browser, "{raw}");
        // No other app may drive the browser.
        for other in [AppId::Notes, AppId::Files, AppId::Camera, AppId::MadeApp] {
            assert_eq!(
                decode(other, raw),
                Err(AppError::NotAllowed(Browser)),
                "{other:?} {raw}"
            );
        }
    }
    match decode(AppId::Browser, &ok[1]).unwrap().body {
        AppCall::BrowserNavigate { input } => assert_eq!(input, "https://example.com/"),
        other => panic!("{other:?}"),
    }
    // The browser's chrome gets its own calls and the app's, never the
    // assistant's or another app's.
    for ns in [
        App, Calc, Notes, Files, Viewer, Agent, Convert, HwCheck, Store, Docs, Sheets, Slides,
        Office, Photos, Music, MadeApp, Camera, Settings, Prefs, Net, Bt, Sound, Display, Power,
        Notify, Apps, Lang, Wallpaper, Ai, Print, Storage, Account, Sys, Browser,
    ] {
        assert_eq!(
            allowed(AppId::Browser, ns),
            matches!(ns, App | Browser),
            "{ns:?}"
        );
    }
}

#[test]
fn browser_calls_are_bounded() {
    let long = "a".repeat(pikko_app_bridge::MAX_BROWSER_INPUT_BYTES + 1);
    let raw = call("browser_navigate", &format!(r#"{{"input":"{long}"}}"#));
    assert!(matches!(
        decode(AppId::Browser, &raw),
        Err(AppError::Malformed(_))
    ));
    let area = |x: i64, y: i64, w: i64, h: i64| {
        call(
            "browser_page_area",
            &format!(r#"{{"rect":{{"x":{x},"y":{y},"width":{w},"height":{h}}}}}"#),
        )
    };
    assert!(decode(AppId::Browser, &area(0, 0, 16_384, 16_384)).is_ok());
    for bad in [
        area(0, 0, 16_385, 10),
        area(0, 0, 10, 16_385),
        area(-16_385, 0, 10, 10),
        area(0, 16_385, 10, 10),
    ] {
        assert!(
            matches!(decode(AppId::Browser, &bad), Err(AppError::Malformed(_))),
            "{bad}"
        );
    }
    // Unknown fields are refused, as everywhere.
    let extra = call("browser_back_x", "{}");
    assert!(decode(AppId::Browser, &extra).is_err());
    let extra = call("browser_navigate", r#"{"input":"x","target":"_blank"}"#);
    assert!(decode(AppId::Browser, &extra).is_err());
}

#[test]
fn browser_state_is_the_event_the_chrome_reads() {
    use pikko_app_bridge::{BrowserState, Security, TabView};
    let state = BrowserState {
        tabs: vec![TabView {
            id: 1,
            title: "Example".into(),
            url: "https://example.com/".into(),
            loading: false,
            security: Security::Secure,
            can_back: true,
            can_forward: false,
            pinned: false,
            muted: false,
            group: None,
            note: None,
            needs_firefox: None,
            readable: false,
            blank: false,
        }],
        window: 1,
        private: false,
        front: 1,
        refused: false,
        web_app: None,
        tools: pikko_app_bridge::BrowserTools {
            zoom: 1.0,
            find: None,
            ask: None,
            popover: None,
            downloads: Vec::new(),
            bookmarks: Vec::new(),
            bookmarked: false,
            reader: false,
        },
    };
    let v = serde_json::to_value(&state).unwrap();
    assert_eq!(v["tabs"][0]["security"], "secure");
    // Task 45h: a tab says whether the assistant may be told what it shows.
    assert_eq!(v["tabs"][0]["readable"], false);
    assert_eq!(v["front"], 1);
    assert_eq!(
        serde_json::to_value(Security::NotSecure).unwrap(),
        "not_secure"
    );
    assert_eq!(serde_json::to_value(Security::Error).unwrap(), "error");
    let event = pikko_app_bridge::browser_state_event(&state);
    let e: serde_json::Value = serde_json::from_str(&event).unwrap();
    assert_eq!(e["event"], "browser_state");
    assert_eq!(e["data"], v);
}

#[test]
fn an_app_in_its_own_folder_gets_the_hosts_calls_only() {
    let bare = |name: &str| format!(r#"{{"id":7,"body":{{"call":"{name}"}}}}"#);
    for raw in [
        bare("app_ready"),
        call("app_set_title", r#"{"title":"Busy"}"#),
        call("pap_open", r#"{"token":"a1"}"#),
    ] {
        assert!(decode_shared(&raw, true).is_ok(), "{raw}");
    }
    // No PAP rights: no PAP call, and the rest as before.
    assert_eq!(
        decode_shared(&call("pap_open", r#"{"token":"a1"}"#), false),
        Err(AppError::NotAllowed(AppNs::Pap))
    );
    assert!(decode_shared(&bare("app_ready"), false).is_ok());
    // Nothing of any other namespace.
    for raw in [
        bare("notes_list"),
        call("agent_ask", r#"{"text":"hi"}"#),
        bare("calc_grouping"),
        call("office_dirty", r#"{"count":1}"#),
    ] {
        assert!(
            matches!(decode_shared(&raw, true), Err(AppError::NotAllowed(_))),
            "{raw}"
        );
    }
    // No tab, and the host's own limits still hold.
    let tabbed = r#"{"id":7,"body":{"call":"app_ready"},"tab":0}"#;
    assert!(matches!(
        decode_shared(tabbed, true),
        Err(AppError::Malformed(_))
    ));
    let long = call(
        "app_set_title",
        &format!(r#"{{"title":"{}"}}"#, "x".repeat(121)),
    );
    assert!(matches!(
        decode_shared(&long, true),
        Err(AppError::Malformed(_))
    ));
    let huge = call(
        "app_set_title",
        &format!(r#"{{"title":"{}"}}"#, "x".repeat(MAX_MESSAGE_BYTES)),
    );
    assert_eq!(decode_shared(&huge, true), Err(AppError::TooLarge));
}

/// A good new event, with `set` on it.
fn new_event(set: &[(&str, serde_json::Value)]) -> serde_json::Value {
    let mut draft = serde_json::json!({
        "title": "Dentist", "all_day": false, "first": "2026-12-23", "last": "2026-12-23",
        "start": 870, "end": 900, "place": "", "notes": "", "repeat": "weekly",
        "until": "2027-12-23", "reminders": [10], "zone": "Asia/Kolkata",
    });
    for (key, value) in set {
        draft[*key] = value.clone();
    }
    serde_json::json!({ "id": null, "once": false, "draft": draft })
}

fn event(set: &[(&str, serde_json::Value)]) -> String {
    call("calendar_save", &new_event(set).to_string())
}

fn typed(set: &[(&str, serde_json::Value)]) -> String {
    let args = serde_json::json!({ "form": new_event(set) });
    call("calendar_keep", &args.to_string())
}

#[test]
fn the_calendar_calls_belong_to_calendar_alone() {
    assert_eq!(AppId::Calendar.app_id(), "org.pikkoos.Calendar");
    for raw in [
        call("calendar_view", r#"{"from":"2026-11-30","days":42}"#),
        call("calendar_event", r#"{"id":"a/b/c"}"#),
        event(&[]),
        call("calendar_delete", r#"{"id":"a/b/c","once":true}"#),
        call("calendar_put_back", r#"{"id":"a/b/c","once":true}"#),
        call("calendar_import", "null"),
        call("calendar_opened", "null"),
        call("calendar_add", "null"),
        call("calendar_take_back", "null"),
        call("calendar_kept", "null"),
        call("calendar_keep", r#"{"form":null}"#),
        typed(&[]),
    ] {
        let raw = raw.replace(r#","args":null"#, "");
        let env = decode(AppId::Calendar, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Calendar, "{raw}");
        for other in [AppId::Notes, AppId::Files, AppId::Settings] {
            assert!(decode(other, &raw).is_err(), "{other:?} {raw}");
        }
    }
    for ns in ALL_NS {
        assert_eq!(allowed(AppId::Calendar, ns), ns == AppNs::App, "{ns:?}");
    }
}

#[test]
fn the_calendar_calls_are_bounded() {
    let view = |from: &str, days: u8| {
        let args = serde_json::json!({ "from": from, "days": days });
        call("calendar_view", &args.to_string())
    };
    let named = |n: usize| {
        let args = serde_json::json!({ "id": "x".repeat(n) });
        call("calendar_event", &args.to_string())
    };
    for raw in [
        view("2026-12-23", 1),
        named(2_000),
        event(&[("title", "ழ".repeat(500).into())]),
        event(&[("notes", "ழ".repeat(12_000).into())]),
        event(&[("start", 1439.into()), ("end", 1440.into())]),
        event(&[("until", serde_json::Value::Null)]),
        event(&[("reminders", vec![5; 50].into())]),
        typed(&[("notes", "x".repeat(40_000).into())]),
    ] {
        assert!(decode(AppId::Calendar, &raw).is_ok(), "{raw}");
    }
    for raw in [
        view("2026-12-23", 0),
        view("2026-12-23", 43),
        view("today", 7),
        named(2_001),
        event(&[("title", "ழ".repeat(501).into())]),
        event(&[("place", "ழ".repeat(1_001).into())]),
        event(&[("notes", "ழ".repeat(12_001).into())]),
        event(&[("start", 1440.into())]),
        event(&[("end", 1441.into())]),
        event(&[("start", (-1).into())]),
        event(&[("first", "".into())]),
        event(&[("until", "never".into())]),
        event(&[("reminders", vec![5; 51].into())]),
        event(&[("reminders", vec![-5].into())]),
        event(&[("repeat", "hourly".into())]),
        event(&[("uid", "x".into())]),
        event(&[("zone", "x".repeat(101).into())]),
        typed(&[("title", "x".repeat(501).into())]),
        typed(&[("first", "".into())]),
    ] {
        assert!(decode(AppId::Calendar, &raw).is_err(), "{raw}");
    }
}

#[test]
fn the_editors_calls_belong_to_the_editor_alone() {
    assert_eq!(AppId::Editor.app_id(), "org.pikkoos.Editor");
    let find = r#""needle":"tea","match_case":false,"whole_word":true"#;
    let every_answer = r#"["keep_encoding","utf8","lose_bytes","replace"]"#;
    for (name, args) in [
        ("editor_open", String::new()),
        ("editor_change", r#"{"at":3,"del":1,"text":"א\n"}"#.into()),
        (
            "editor_save",
            format!(r#"{{"copy":false,"answers":{every_answer}}}"#),
        ),
        ("editor_find", format!("{{{find}}}")),
        ("editor_replace_all", format!(r#"{{{find},"with":""}}"#)),
        ("editor_pick", String::new()),
        ("editor_new", String::new()),
        ("editor_check", String::new()),
        ("editor_settle", r#"{"mine":true}"#.into()),
        ("editor_take", String::new()),
        ("editor_discard", String::new()),
    ] {
        let raw = call(name, &args).replace(r#","args":}"#, "}");
        let env = decode(AppId::Editor, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Editor, "{raw}");
        for other in [AppId::Viewer, AppId::Notes, AppId::Files, AppId::Docs] {
            assert!(decode(other, &raw).is_err(), "{other:?} {raw}");
        }
    }
    let edit = r#"{"id":7,"body":{"call":"viewer_edit"}}"#;
    assert!(decode(AppId::Viewer, edit).is_ok());
    for other in [AppId::Editor, AppId::Notes, AppId::Files] {
        assert!(decode(other, edit).is_err(), "{other:?}");
    }
    for ns in ALL_NS {
        assert_eq!(allowed(AppId::Editor, ns), ns == AppNs::App, "{ns:?}");
    }
}

#[test]
fn the_editors_calls_are_bounded_and_name_no_file() {
    let change = |n: usize| {
        let text = "ழ".repeat(n);
        call(
            "editor_change",
            &format!(r#"{{"at":0,"del":0,"text":"{text}"}}"#),
        )
    };
    let find = |call_name: &str, n: usize, with: &str| {
        let needle = "ழ".repeat(n);
        call(
            call_name,
            &format!(r#"{{"needle":"{needle}","match_case":true,"whole_word":true{with}}}"#),
        )
    };
    let with = |n: usize| format!(r#","with":"{}""#, "ழ".repeat(n));
    for raw in [
        change(16 * 1024),
        find("editor_find", 1_000, ""),
        find("editor_replace_all", 1_000, &with(1_000)),
    ] {
        assert!(decode(AppId::Editor, &raw).is_ok(), "{raw}");
    }
    for raw in [
        change(16 * 1024 + 1),
        find("editor_find", 1_001, ""),
        find("editor_replace_all", 1_001, &with(1)),
        find("editor_replace_all", 1, &with(1_001)),
        call("editor_change", r#"{"at":-1,"del":0,"text":"x"}"#),
        call("editor_open", r#"{"path":"/etc/passwd"}"#),
        call(
            "editor_save",
            r#"{"copy":true,"answers":[],"path":"/etc/passwd"}"#,
        ),
        call("editor_save", r#"{"copy":true,"answers":["yes"]}"#),
        call(
            "editor_save",
            r#"{"copy":true,"answers":["utf8","utf8","utf8","utf8","utf8"]}"#,
        ),
    ] {
        assert!(
            matches!(decode(AppId::Editor, &raw), Err(AppError::Malformed(_))),
            "{raw}"
        );
    }
}

#[test]
fn the_video_calls_belong_to_the_video_player_alone() {
    assert_eq!(AppId::Video.app_id(), "org.pikkoos.Video");
    for raw in [
        call("video_state", "null"),
        call("video_open", "null"),
        call("video_play", r#"{"on":true}"#),
        call("video_seek", r#"{"at":5400000}"#),
        call("video_volume", r#"{"percent":100}"#),
        call("video_mute", r#"{"on":false}"#),
        call("video_speed", r#"{"percent":50}"#),
        call("video_speed", r#"{"percent":200}"#),
        call("video_full_screen", r#"{"on":true}"#),
        call("video_subtitles", r#"{"track":2}"#),
        call("video_subtitles", r#"{"track":null}"#),
        call("video_controls", r#"{"covers":0}"#),
    ] {
        let raw = raw.replace(r#","args":null"#, "");
        let env = decode(AppId::Video, &raw).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(env.body.namespace(), AppNs::Video, "{raw}");
        for other in [
            AppId::Files,
            AppId::Photos,
            AppId::Music,
            AppId::Settings,
            AppId::MadeApp,
        ] {
            assert!(decode(other, &raw).is_err(), "{other:?} {raw}");
        }
    }
    use AppNs::*;
    for ns in ALL_NS {
        assert_eq!(allowed(AppId::Video, ns), ns == App, "{ns:?}");
    }
    assert!(!allowed(AppId::Video, Music) && !allowed(AppId::Video, Store));
}

#[test]
fn the_video_calls_are_bounded() {
    for raw in [
        call("video_volume", r#"{"percent":101}"#),
        call("video_volume", r#"{"percent":-1}"#),
        call("video_speed", r#"{"percent":49}"#),
        call("video_speed", r#"{"percent":201}"#),
        call("video_seek", r#"{"at":-1}"#),
        call("video_seek", r#"{"at":1.5}"#),
        call("video_subtitles", r#"{"track":256}"#),
        call("video_controls", r#"{"covers":101}"#),
        call("video_open", r#"{"path":"/home/ann/film.webm"}"#),
    ] {
        assert!(
            matches!(decode(AppId::Video, &raw), Err(AppError::Malformed(_))),
            "{raw}"
        );
    }
}

#[test]
fn every_app_may_name_its_tab() {
    let raw = call("app_set_tab", r#"{"tab":1}"#);
    assert_eq!(
        decode(AppId::Calculator, &raw).unwrap().body.namespace(),
        AppNs::App
    );
    assert!(decode(AppId::Calculator, &call("app_set_tab", r#"{"tab":-1}"#)).is_err());
}

#[test]
fn camera_close_kept_belongs_to_camera_alone() {
    // The page answers "Keep scanning" to the close question (issue 484), so
    // the next close asks again.
    let raw = r#"{"id":7,"body":{"call":"camera_close_kept"}}"#;
    let env = decode(AppId::Camera, raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
    assert_eq!(env.body, AppCall::CameraCloseKept);
    assert_eq!(env.body.namespace(), AppNs::Camera);
    for other in [AppId::Notes, AppId::Files, AppId::Browser, AppId::MadeApp] {
        assert_eq!(
            decode(other, raw),
            Err(AppError::NotAllowed(AppNs::Camera)),
            "{other:?}"
        );
    }
}
