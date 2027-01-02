//! Plutos Browser's send net (Task 45m): while the assistant's step on a page
//! runs, approved below send, the page can't send anything: a form, a POST,
//! or a move to another site is stopped, and the step says so. Outside a
//! step (the person's own clicks and typing) it never stops anything. Pure:
//! no display needed.

use pikko_browser::sendnet::{Decision, LINGER_MS, Navigation, Risk, SendNet, Stopped};

const PAGE: &str = "https://shop.example/basket";
const T0: u64 = 1_000_000;

fn get(to: &str) -> Navigation<'_> {
    Navigation {
        method: "GET",
        form: false,
        from: PAGE,
        to,
    }
}

fn post(to: &str) -> Navigation<'_> {
    Navigation {
        method: "POST",
        form: false,
        from: PAGE,
        to,
    }
}

fn form(method: &'static str, to: &'static str) -> Navigation<'static> {
    Navigation {
        method,
        form: true,
        from: PAGE,
        to,
    }
}

/// A net with one step on tab 1, request 7, approved at `risk`, pressing
/// a node judged to go to `judged`.
fn armed(risk: Option<Risk>, judged: Option<&str>) -> SendNet<u32> {
    let mut net = SendNet::new();
    net.arm(1, 7, risk, judged, T0 + 5_000);
    net
}

#[test]
fn a_change_step_stops_a_form_a_post_and_another_site() {
    for risk in [None, Some(Risk::Read), Some(Risk::Change)] {
        let mut net = armed(risk, None);
        assert_eq!(net.on_submit(&1, T0), Decision::Stop, "{risk:?}: a form");
        assert_eq!(
            net.on_navigation(&1, &form("GET", "https://shop.example/search?q=a"), T0),
            Decision::Stop,
            "{risk:?}: even a GET form sends what it holds"
        );
        assert_eq!(
            net.on_navigation(&1, &post("https://shop.example/basket/clear"), T0),
            Decision::Stop,
            "{risk:?}: a POST to the same site"
        );
        for to in [
            "https://attacker.example/?q=secret",
            "http://shop.example/basket",
            "https://shop.example:8443/basket",
            "https://www.shop.example/",
            "mailto:someone@example.com",
        ] {
            assert_eq!(
                net.on_navigation(&1, &get(to), T0),
                Decision::Stop,
                "{risk:?}: {to}"
            );
        }
    }
}

#[test]
fn a_change_step_lets_the_page_move_on_its_own_site() {
    let mut net = armed(Some(Risk::Change), None);
    for to in [
        "https://shop.example/basket?page=2",
        "https://shop.example/",
        "about:blank",
        "about:srcdoc",
    ] {
        assert_eq!(net.on_navigation(&1, &get(to), T0), Decision::Go, "{to}");
    }
    assert_eq!(
        net.on_navigation(
            &1,
            &Navigation {
                method: "head",
                form: false,
                from: PAGE,
                to: "https://shop.example/x"
            },
            T0
        ),
        Decision::Go
    );
    assert_eq!(net.result(&1, 7, T0), None, "nothing was stopped");
}

#[test]
fn the_link_that_was_judged_may_take_the_tab_to_its_site() {
    // agentd judged a press of a link to another site: that site is the
    // step's own; any other is not.
    let mut net = armed(Some(Risk::Change), Some("https://news.example/story/5"));
    assert_eq!(
        net.on_navigation(&1, &get("https://news.example/story/5"), T0),
        Decision::Go
    );
    assert_eq!(
        net.on_navigation(&1, &get("https://news.example/story/5?from=redirect"), T0),
        Decision::Go,
        "its site's own redirect"
    );
    assert_eq!(
        net.on_navigation(&1, &get("https://attacker.example/?q=1"), T0),
        Decision::Stop
    );
    // Never a POST, even there.
    assert_eq!(
        net.on_navigation(&1, &post("https://news.example/story/5"), T0),
        Decision::Stop
    );
}

#[test]
fn an_approved_send_goes_through() {
    for risk in [Risk::Send, Risk::Delete, Risk::Spend] {
        let mut net = armed(Some(risk), None);
        assert_eq!(net.on_submit(&1, T0), Decision::Go, "{risk:?}");
        assert_eq!(
            net.on_navigation(&1, &form("POST", "https://shop.example/pay"), T0),
            Decision::Go
        );
        assert_eq!(
            net.on_navigation(&1, &get("https://pay.example/3ds"), T0),
            Decision::Go
        );
        assert_eq!(net.result(&1, 7, T0), None);
    }
}

#[test]
fn outside_a_step_nothing_is_ever_stopped() {
    // The person's own typing and clicks: no step, no net.
    let mut net: SendNet<u32> = SendNet::new();
    assert_eq!(net.on_submit(&1, T0), Decision::Go);
    assert_eq!(
        net.on_navigation(&1, &post("https://attacker.example/"), T0),
        Decision::Go
    );
    // A step on another tab doesn't hold this one.
    let mut net = armed(Some(Risk::Change), None);
    assert_eq!(net.on_submit(&2, T0), Decision::Go);
    // After the step's time is up, nor this one.
    assert_eq!(net.on_submit(&1, T0 + 5_001), Decision::Go);
}

#[test]
fn the_step_says_what_was_stopped() {
    let mut net = armed(Some(Risk::Change), None);
    assert_eq!(net.on_submit(&1, T0), Decision::Stop);
    assert_eq!(net.result(&1, 7, T0 + 10), Some(Stopped));
    // Another request's result says nothing of it.
    let mut net = armed(Some(Risk::Change), None);
    assert_eq!(net.on_submit(&1, T0), Decision::Stop);
    assert_eq!(net.result(&1, 8, T0 + 10), None);
}

#[test]
fn the_net_stays_a_moment_after_the_result() {
    // A page that waits for the step's answer before it sends is still
    // stopped for a moment; then the person has the page back.
    let mut net = armed(Some(Risk::Change), None);
    assert_eq!(net.result(&1, 7, T0), None);
    assert_eq!(net.on_submit(&1, T0 + LINGER_MS), Decision::Stop);
    assert_eq!(net.on_submit(&1, T0 + LINGER_MS + 1), Decision::Go);
    // A new step replaces the last one on that tab.
    let mut net = armed(Some(Risk::Change), None);
    net.arm(1, 8, Some(Risk::Send), None, T0 + 5_000);
    assert_eq!(net.on_submit(&1, T0), Decision::Go);
    // A tab that goes takes its step with it.
    let mut net = armed(Some(Risk::Change), None);
    net.disarm(&1);
    assert_eq!(net.on_submit(&1, T0), Decision::Go);
}

#[test]
fn the_step_s_words() {
    assert_eq!(
        pikko_browser::sendnet::STOPPED_WORDS,
        "The page tried to send something; I stopped it."
    );
}
