//! `apps.update`: always asks, says everything the new version may do that the
//! old one may not, and installs exactly the version the yes was for or nothing.

use std::sync::{Arc, Mutex};

use pikko_agent::appsrc_runner::AppSourceRunner;
use pikko_agent::tools::apps_install::register;
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Outcome, Policy, Registry, Submit, Tier, ToolCall};
use pikko_appsrc::{
    AppRef, InstallPlan, Level, PermissionLine, Pin, Progress, SourceError, UpdatePlan,
};
use serde_json::json;
use uuid::Uuid;

const CHANGED: &str = "This update has changed since you were asked, so nothing was changed. Choose Update to be asked again.";

/// One published version: its commit's hex digit, and what it gains.
#[derive(Clone)]
struct Version(char, Vec<PermissionLine>);

/// A source that keeps every version it published until one is taken away.
struct Fake {
    versions: Mutex<Vec<Version>>,
    here: Mutex<char>,
    fails: Option<SourceError>,
}

fn grants(v: &Version) -> String {
    let c = if v.1.is_empty() { "0" } else { "1" };
    c.repeat(64)
}

impl AppSourceRunner for Fake {
    fn plan(&self, _: &AppRef) -> Result<InstallPlan, SourceError> {
        unreachable!()
    }
    fn install(&self, _: &AppRef, _: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        unreachable!()
    }
    fn uninstall(&self, _: &AppRef) -> Result<(), SourceError> {
        unreachable!()
    }
    fn plan_update(&self, a: &AppRef) -> Result<UpdatePlan, SourceError> {
        let here = *self.here.lock().unwrap();
        let newest = self.versions.lock().unwrap().last().cloned().unwrap();
        if newest.0 == here {
            return Err(SourceError::UpToDate);
        }
        Ok(UpdatePlan {
            pin: Pin {
                from: here.to_string().repeat(64),
                to: newest.0.to_string().repeat(64),
                grants: grants(&newest),
            },
            plan: InstallPlan {
                app: a.clone(),
                name: "Paint box".into(),
                download_size: 12_000_000,
                installed_size: 40_000_000,
                permissions: newest.1,
                answers: vec![],
                needs_snapd: false,
                steps: vec![],
            },
        })
    }
    fn update(
        &self,
        _: &AppRef,
        pin: &Pin,
        _: &mut dyn FnMut(Progress),
    ) -> Result<(), SourceError> {
        if let Some(e) = &self.fails {
            return Err(e.clone());
        }
        let mut here = self.here.lock().unwrap();
        let versions = self.versions.lock().unwrap();
        let asked = versions
            .iter()
            .find(|v| v.0.to_string().repeat(64) == pin.to)
            .filter(|v| grants(v) == pin.grants && here.to_string().repeat(64) == pin.from)
            .ok_or(SourceError::Changed)?;
        *here = asked.0;
        Ok(())
    }
}

struct Rig {
    fake: Arc<Fake>,
    ex: Executor,
    _tmp: tempfile::TempDir,
}

impl Rig {
    /// Version `a` is here and `b` is published.
    fn new(gains: Vec<PermissionLine>, fails: Option<SourceError>, policy: Policy) -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let fake = Arc::new(Fake {
            versions: Mutex::new(vec![Version('a', vec![]), Version('b', gains)]),
            here: Mutex::new('a'),
            fails,
        });
        let mut reg = Registry::new();
        register(&mut reg, fake.clone());
        let undo = FallbackUndo::new(tmp.path().join("staging"));
        let ex = Executor::new(policy, reg, Box::new(undo));
        Rig {
            fake,
            ex,
            _tmp: tmp,
        }
    }

    fn publish(&self, v: char, gains: Vec<PermissionLine>) {
        self.fake.versions.lock().unwrap().push(Version(v, gains));
    }

    fn here(&self) -> char {
        *self.fake.here.lock().unwrap()
    }

    async fn submit(&self, args: serde_json::Value) -> Submit {
        let call = ToolCall {
            tool: "apps.update".into(),
            args,
        };
        self.ex.submit(call, false).await
    }

    /// Asks, and gives the question and the lines on its card.
    async fn ask(&self) -> (Uuid, Vec<String>) {
        let args = json!({"source": "flatpak", "id": "org.example.One"});
        match self.submit(args).await {
            Submit::NeedsApproval { id, plan } => {
                assert_eq!(plan.summary, "Update Paint box. This can't be undone.");
                (id, plan.details)
            }
            other => panic!("it must ask: {other:?}"),
        }
    }

    async fn yes(&self, id: Uuid) -> String {
        match self.ex.approve(id).await.unwrap().0 {
            Outcome::Done { message, .. } | Outcome::Refused { message } => message,
        }
    }
}

fn line(words: &str, level: Level) -> PermissionLine {
    PermissionLine {
        words: words.into(),
        level,
    }
}

#[tokio::test]
async fn an_update_asks_and_names_what_is_new() {
    let gains = vec![
        line("Can use the internet", Level::Info),
        line("Can see and change all your files", Level::Strong),
    ];
    let r = Rig::new(gains, None, Policy::defaults());
    let (id, details) = r.ask().await;
    assert_eq!(
        details,
        [
            "From: Flathub",
            "Download: 12 MB",
            "New: Can see and change all your files",
            "New: Can use the internet",
        ]
    );
    assert_eq!(r.here(), 'a', "nothing before a yes");
    assert_eq!(r.yes(id).await, "Updated Paint box.");
    assert_eq!(r.here(), 'b');
}

#[tokio::test]
async fn it_asks_even_when_told_to_just_do_it() {
    let mut p = Policy::defaults();
    p.set("apps.update", Tier::JustDoesIt).unwrap();
    let r = Rig::new(vec![], None, p);
    let (_, details) = r.ask().await;
    assert_eq!(
        details.last().unwrap(),
        "It can do the same things as before"
    );
}

#[tokio::test]
async fn a_version_published_after_the_question_is_not_the_one_installed() {
    // Once with the same rights, once asking for more.
    for gains in [vec![], vec![line("Can use the internet", Level::Info)]] {
        let r = Rig::new(vec![], None, Policy::defaults());
        let (id, _) = r.ask().await;
        r.publish('c', gains.clone());
        assert_eq!(r.yes(id).await, "Updated Paint box.");
        assert_eq!(r.here(), 'b', "the one the yes was for");
        // The next one is its own question, with its own new rights.
        let (id, details) = r.ask().await;
        assert_eq!(
            details.contains(&"New: Can use the internet".to_string()),
            !gains.is_empty()
        );
        r.yes(id).await;
        assert_eq!(r.here(), 'c');
    }
}

#[tokio::test]
async fn two_questions_keep_to_their_own_versions() {
    let r = Rig::new(vec![], None, Policy::defaults());
    let (first, _) = r.ask().await;
    r.publish('c', vec![]);
    let (second, _) = r.ask().await;
    r.yes(first).await;
    assert_eq!(r.here(), 'b');
    // The second was asked against a version that is no longer here.
    assert_eq!(r.yes(second).await, CHANGED);
    assert_eq!(r.here(), 'b');
}

#[tokio::test]
async fn a_version_that_is_gone_or_asks_for_more_installs_nothing_and_asks_again() {
    let more = || vec![line("Can use the internet", Level::Info)];
    let gone: fn(&mut Vec<Version>) = |v| v.retain(|v| v.0 != 'b');
    let other: fn(&mut Vec<Version>) = |v| {
        v.last_mut().unwrap().1 = vec![line("Can use the internet", Level::Info)];
    };
    for change in [gone, other] {
        let r = Rig::new(vec![], None, Policy::defaults());
        let (id, _) = r.ask().await;
        change(&mut r.fake.versions.lock().unwrap());
        assert_eq!(r.yes(id).await, CHANGED);
        assert_eq!(r.here(), 'a');
        assert!(r.ex.history().is_empty(), "no change is listed");
        // A yes is used up: the same one can't be tried again.
        assert!(r.ex.approve(id).await.is_err());
        r.publish('c', more());
        let (id, details) = r.ask().await;
        assert_eq!(details.last().unwrap(), "New: Can use the internet");
        r.yes(id).await;
        assert_eq!(r.here(), 'c');
    }
}

#[tokio::test]
async fn a_caller_cannot_name_the_version() {
    let r = Rig::new(vec![], None, Policy::defaults());
    let pin = ["a", "c", "0"].map(|c| c.repeat(64)).join("-");
    let args = json!({"source": "flatpak", "id": "org.example.One", "pin": pin});
    if let Submit::NeedsApproval { id, .. } = r.submit(args).await {
        r.yes(id).await;
    }
    assert_ne!(r.here(), 'c');
}

#[tokio::test]
async fn failures_say_nothing_was_changed() {
    let args = |id: &str| json!({"source": "flatpak", "id": id});
    let r = Rig::new(vec![], None, Policy::defaults());
    *r.fake.here.lock().unwrap() = 'b';
    match r.submit(args("org.example.One")).await {
        Submit::Refused(m) => assert_eq!(m, "That app is already up to date."),
        other => panic!("{other:?}"),
    }
    match r.submit(args("../../etc")).await {
        Submit::Refused(m) => assert_eq!(m, "I can't find that app."),
        other => panic!("{other:?}"),
    }
    let r = Rig::new(vec![], Some(SourceError::Interrupted), Policy::defaults());
    let (id, _) = r.ask().await;
    assert_eq!(
        r.yes(id).await,
        "The download stopped, so nothing was changed. Please try again."
    );
}
