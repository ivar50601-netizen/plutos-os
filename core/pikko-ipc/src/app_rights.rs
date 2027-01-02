//! Which namespaces each built-in app may own: the calls its page may send
//! to its own backend. Written by hand and reviewed by a person (see
//! `.github/CODEOWNERS`); never generated.
//!
//! An app's manifest (`desktop/apps/<name>/app.toml`) asks for namespaces
//! with `owns`, and the build refuses any it isn't given here. So adding a
//! built-in app is its folder plus two reviewed lines: [`APP_NAMESPACES`]
//! (the namespaces it may own) and
//! [`BUILTIN_APPS`](crate::pap_rights::BUILTIN_APPS) (built-in PAP rights and
//! the Apps grid's Built in list). The build refuses an app without both.
//!
//! Apps that haven't moved to their own folder yet aren't listed: the
//! bridge's own table still decides what they may call. Each move adds its
//! line.

use std::collections::BTreeSet;

/// Each built-in id and the namespaces it may own, sorted by id. A namespace
/// is given to one app only, and never `app`, `pap`, or one starting `app_`
/// or `pap_` (the host's).
pub const APP_NAMESPACES: &[(&str, &[&str])] = &[
    ("org.pikkoos.Browser", &["browser"]),
    ("org.pikkoos.Camera", &["camera"]),
    ("org.pikkoos.Clock", &["clock"]),
    ("org.pikkoos.Docs", &["docs"]),
    ("org.pikkoos.Mail", &["mail"]),
    ("org.pikkoos.Messages", &["messages"]),
    ("org.pikkoos.Monitor", &["monitor"]),
    ("org.pikkoos.Podcasts", &["podcasts"]),
    ("org.pikkoos.Recorder", &["recorder"]),
    ("org.pikkoos.Sheets", &["sheets"]),
    ("org.pikkoos.Slides", &["slides"]),
    ("org.pikkoos.Terminal", &[]),
    ("org.pikkoos.Weather", &["weather"]),
];

/// Ids in [`APP_NAMESPACES`] that have no manifest on purpose, and why.
pub const NOT_FRAMEWORK_APPS: &[(&str, &str)] = &[
    (
        "org.pikkoos.Browser",
        "Plutos Browser's chrome: the pikko-browser program decodes its calls",
    ),
    (
        "org.pikkoos.Camera",
        "the pikko-camera program decodes its calls",
    ),
    ("org.pikkoos.Docs", "runs inside Office's tabs"),
    ("org.pikkoos.Sheets", "runs inside Office's tabs"),
    ("org.pikkoos.Slides", "runs inside Office's tabs"),
    ("org.pikkoos.Terminal", "a native window, with no page"),
];

/// What is wrong with the tables, one message each; none when they agree.
/// `namespaces`, `exempt` and `builtin` are [`APP_NAMESPACES`],
/// [`NOT_FRAMEWORK_APPS`] and [`BUILTIN_APPS`](crate::pap_rights::BUILTIN_APPS):
/// a test passes the real ones, and apps-gen's tests pass them with a new
/// app added.
pub fn table_problems(
    namespaces: &[(&str, &[&str])],
    exempt: &[(&str, &str)],
    builtin: &[&str],
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut ids = BTreeSet::new();
    let mut granted = BTreeSet::new();
    for (id, owned) in namespaces {
        if !builtin.contains(id) {
            problems.push(format!(
                "{id} has a line in APP_NAMESPACES but not in BUILTIN_APPS"
            ));
        }
        if !ids.insert(*id) {
            problems.push(format!("{id} has more than one line"));
        }
        for ns in *owned {
            if !granted.insert(*ns) {
                problems.push(format!("{ns} is given to more than one app"));
            }
            let first_word = ns.split('_').next();
            if first_word == Some("app") || first_word == Some("pap") {
                problems.push(format!("{ns} is the host's"));
            }
        }
    }
    let mut seen = BTreeSet::new();
    for (id, why) in exempt {
        if !ids.contains(id) {
            problems.push(format!(
                "{id} is in NOT_FRAMEWORK_APPS but has no line in APP_NAMESPACES"
            ));
        }
        if !seen.insert(*id) {
            problems.push(format!("{id} is in NOT_FRAMEWORK_APPS more than once"));
        }
        if why.is_empty() {
            problems.push(format!("{id} doesn't say why it has no manifest"));
        }
    }
    problems
}
