//! The desktop's own password prompt, as an app asks for it: the harness
//! answers as the person would, a host without a prompt answers Cancel, and
//! what was typed never comes back in the reply.

use std::rc::Rc;

use plutos_app::testing::Harness;
use plutos_app::{App, AppCtx, Call, Host, SecretAsk};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum LockCall {
    LockOpen,
}

impl Call for LockCall {
    fn namespace(&self) -> &'static str {
        "lock"
    }
}

/// Answers how long the secret was, never the secret.
struct Lock;

impl App for Lock {
    type Call = LockCall;

    async fn handle(&self, _call: LockCall, ctx: &AppCtx) -> Result<Value, String> {
        let ask = SecretAsk {
            title: "Open the lock".into(),
            field_label: "Code".into(),
            accept: "Open".into(),
        };
        match ctx.ask_secret(ask).await {
            Some(secret) => Ok(json!({ "length": secret.expose().len() })),
            None => Err("Cancelled.".into()),
        }
    }
}

const OPEN: &str = r#"{"id":3,"body":{"call":"lock_open"}}"#;

#[test]
fn the_harness_answers_the_prompt_as_the_person() {
    let h = Harness::new(Lock, &["lock"]);
    // Nobody answers: Cancel.
    assert_eq!(h.call(OPEN)["err"], "Cancelled.");
    h.answer_secrets(Some("12345"));
    let r = h.call(OPEN);
    assert_eq!(r["ok"], json!({ "length": 5 }));
    assert!(!r.to_string().contains("12345"));
    let asks = h.secret_asks();
    assert_eq!(asks.len(), 2);
    assert_eq!(
        asks[1],
        SecretAsk {
            title: "Open the lock".into(),
            field_label: "Code".into(),
            accept: "Open".into(),
        }
    );
}

#[test]
fn a_host_without_a_prompt_answers_cancel() {
    struct NoPrompt;
    impl Host for NoPrompt {
        fn emit(&self, _: &str, _: Value) {}
    }
    let ctx = AppCtx::new(1, Rc::new(NoPrompt));
    let ask = SecretAsk {
        title: "t".into(),
        field_label: "f".into(),
        accept: "a".into(),
    };
    let fut = ctx.ask_secret(ask);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let mut fut = fut;
    assert!(matches!(
        fut.as_mut().poll(&mut cx),
        std::task::Poll::Ready(None)
    ));
}
