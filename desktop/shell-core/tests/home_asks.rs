//! The home's asks (#413): a conversation, so every ask's answer is shown,
//! a later ask's never replacing an earlier one's, as the dock's one card
//! does. Only the newest ask's end stops the "Thinking…" line.

use pikko_bridge::AgentCard;
use pikko_ipc::{Response, Where};
use pikko_shell_core::agent::AgentDown;
use pikko_shell_core::dock::DockAgent;
use uuid::Uuid;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn done(message: &str, change: Option<u128>) -> Result<Response, AgentDown> {
    Ok(Response::Done {
        message: message.into(),
        place: None,
        change_id: change.map(id),
        result: None,
    })
}

fn approval(n: u128) -> Response {
    Response::NeedsApproval {
        id: id(n),
        summary: "Delete 14 old installers?".into(),
        details: vec!["setup-1.exe".into()],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Device),
    }
}

#[test]
fn an_earlier_asks_answer_is_kept_when_a_later_one_started() {
    let mut agent = DockAgent::new();
    let first = agent.begin();
    let second = agent.begin();
    // The first answer comes after the second ask went out: still shown.
    let a = agent.finish_kept(first, done("First answer", None));
    assert!(
        matches!(&a, AgentCard::Done { message, .. } if message == "First answer"),
        "{a:?}"
    );
    // The newest ask is still working until its own answer comes.
    assert!(agent.show_working(second));
    let b = agent.finish_kept(second, done("Second answer", None));
    assert!(
        matches!(&b, AgentCard::Done { message, .. } if message == "Second answer"),
        "{b:?}"
    );
    assert!(!agent.show_working(second));
}

#[test]
fn an_earlier_asks_approval_and_undo_can_be_answered() {
    let mut agent = DockAgent::new();
    let first = agent.begin();
    let _second = agent.begin();
    let card = agent.finish_kept(first, Ok(approval(8)));
    assert!(matches!(card, AgentCard::NeedsApproval { .. }), "{card:?}");
    // Its question is offered, so the person can answer it.
    assert_eq!(agent.approve(id(8)), Ok(()));
    // And a change it made can be put back.
    let third = agent.begin();
    let _ = agent.finish_kept(first, done("Moved 3 files to the Bin.", Some(5)));
    let _ = agent.finish_kept(third, done("Later", None));
    assert_eq!(agent.undo(id(5)), Ok(true));
}

#[test]
fn the_newest_asks_answer_settles_even_when_it_comes_first() {
    let mut agent = DockAgent::new();
    let first = agent.begin();
    let second = agent.begin();
    let _ = agent.finish_kept(second, done("Second", None));
    assert!(!agent.show_working(second));
    // The earlier one, coming last, is shown and changes nothing for the newest.
    let a = agent.finish_kept(first, done("First", None));
    assert!(
        matches!(&a, AgentCard::Done { message, .. } if message == "First"),
        "{a:?}"
    );
    assert!(!agent.show_working(second));
}
