//! The menu bar's mark for a question the home asks while windows cover it
//! (#410).

use pikko_ipc::{Response, Where};
use pikko_shell_core::agent::AgentSignal;
use pikko_shell_core::dock::DockAgent;
use pikko_shell_core::home::{HomeScene, QuestionMark, covered_questions};
use pikko_shell_core::toplevel::Toplevel;
use uuid::Uuid;

fn window(id: u32, minimised: bool) -> Toplevel {
    Toplevel {
        id,
        app_id: "org.example.App".into(),
        title: "A window".into(),
        activated: true,
        minimised,
        maximised: true,
        fullscreen: false,
        outputs: vec![],
    }
}

fn approval(n: u128) -> Response {
    Response::NeedsApproval {
        id: Uuid::from_u128(n),
        summary: "Let Sample App work with Plutos?".into(),
        details: vec![],
        not_run: vec![],
        approve_label: None,
        place: Some(Where::Device),
    }
}

/// The home is open under the windows, with no dock, panel or hold.
const UNDER: HomeScene = HomeScene {
    home: true,
    dock: false,
    panel: false,
    held: false,
};

#[test]
fn the_mark_counts_questions_only_while_windows_cover_the_home() {
    let covering = [window(1, false)];
    assert_eq!(covered_questions(2, &covering, UNDER), 2);
    // Nothing waits: no mark.
    assert_eq!(covered_questions(0, &covering, UNDER), 0);
    // No window, or only minimised ones: the home is in sight.
    assert_eq!(covered_questions(2, &[], UNDER), 0);
    assert_eq!(covered_questions(2, &[window(1, true)], UNDER), 0);
    // The side panel is over the windows: the question is in sight.
    let panel = HomeScene {
        panel: true,
        ..UNDER
    };
    assert_eq!(covered_questions(2, &covering, panel), 0);
}

#[test]
fn the_mark_goes_while_the_home_is_held_over_the_windows() {
    // A Super tap holds the home over the windows: its questions are in sight.
    let held = HomeScene {
        held: true,
        ..UNDER
    };
    assert_eq!(covered_questions(2, &[window(1, false)], held), 0);
}

#[test]
fn no_home_or_a_dock_has_no_mark() {
    let covering = [window(1, false)];
    let no_home = HomeScene {
        home: false,
        ..UNDER
    };
    assert_eq!(covered_questions(2, &covering, no_home), 0);
    // A dock draws its questions over the windows itself.
    let dock = HomeScene {
        dock: true,
        ..UNDER
    };
    assert_eq!(covered_questions(2, &covering, dock), 0);
}

#[test]
fn the_mark_follows_the_home_and_the_dock_opening_and_closing() {
    // The layout switching between home and dock, or the main display
    // changing, closes one surface and opens the other: each is a refresh.
    let covering = [window(1, false)];
    let mut mark = QuestionMark::default();
    assert_eq!(mark.update(1, &covering, UNDER), Some(1));
    assert_eq!(
        mark.update(1, &covering, UNDER),
        None,
        "no change, nothing sent"
    );
    let dock = HomeScene {
        home: false,
        dock: true,
        ..UNDER
    };
    assert_eq!(mark.update(1, &covering, dock), Some(0));
    assert_eq!(mark.update(1, &covering, UNDER), Some(1));
    let gone = HomeScene {
        home: false,
        ..UNDER
    };
    assert_eq!(mark.update(1, &covering, gone), Some(0));
    assert_eq!(mark.shown(), 0);
}

#[test]
fn a_mark_with_nothing_left_waiting_is_cleared() {
    // Pressing a mark whose questions were all answered meanwhile clears it.
    let covering = [window(1, false)];
    let mut mark = QuestionMark::default();
    assert_eq!(mark.update(2, &covering, UNDER), Some(2));
    assert_eq!(mark.update(0, &covering, UNDER), Some(0));
    assert_eq!(mark.shown(), 0);
}

#[test]
fn agentd_going_down_clears_the_questions_waiting() {
    // Its questions went with it: none can be answered any more.
    let mut agent = DockAgent::new();
    agent.on_signal(&AgentSignal::Event(approval(1)));
    agent.on_signal(&AgentSignal::Event(approval(2)));
    assert_eq!(agent.waiting(), 2);
    agent.on_signal(&AgentSignal::Down);
    assert_eq!(agent.waiting(), 0);
    assert!(
        agent.replay().is_empty(),
        "a dock made again gets none of them"
    );
}

#[test]
fn an_undo_that_asks_counts_as_a_question_waiting() {
    // dock_undo's answer can be a question: the mark must hear of it.
    let mut agent = DockAgent::new();
    let change = Uuid::from_u128(9);
    agent.undo(change).unwrap();
    agent.settle(Ok(approval(3)));
    assert_eq!(agent.waiting(), 1);
}

#[test]
fn the_waiting_count_follows_questions_put_and_answered() {
    let mut agent = DockAgent::new();
    assert_eq!(agent.waiting(), 0);
    agent.on_signal(&AgentSignal::Event(approval(1)));
    agent.on_signal(&AgentSignal::Event(approval(2)));
    assert_eq!(agent.waiting(), 2);
    agent.approve(Uuid::from_u128(1)).unwrap();
    assert_eq!(agent.waiting(), 1);
    agent.decline(Uuid::from_u128(2)).unwrap();
    assert_eq!(agent.waiting(), 0);
}

#[test]
fn a_new_ask_on_the_home_keeps_an_older_question_waiting() {
    // On the home an answered ask's question stays in the thread and can
    // still be answered: a new ask must not take it off the mark.
    let mut agent = DockAgent::new();
    agent.begin_home();
    agent.settle(Ok(approval(1)));
    assert_eq!(agent.waiting(), 1);
    agent.begin_home();
    assert_eq!(agent.waiting(), 1, "still waiting after a new ask");
    assert!(agent.approve(Uuid::from_u128(1)).is_ok());
    assert_eq!(agent.waiting(), 0);
}

#[test]
fn a_new_ask_on_the_dock_still_takes_the_place_of_its_card() {
    // The dock shows one card in front: a new ask replaces it, as before.
    let mut agent = DockAgent::new();
    agent.begin();
    agent.settle(Ok(approval(1)));
    agent.begin();
    assert_eq!(agent.waiting(), 0);
}
