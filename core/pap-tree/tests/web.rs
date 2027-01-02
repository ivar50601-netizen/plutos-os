//! Judging a node of a page that isn't Plutos's (Task 44f): by its words,
//! in the languages Plutos ships too, by the marks Plutos put on it (Task
//! 44e: its shape, the words the screen shows, the page's own floor), and
//! a card number never kept in any value.

use pap_tree::{
    Mirror, Node, NodeValue, Risk, Role, States, hidden_card_spans, hide_card_numbers, node_risk,
    page_marks, plutos_risk,
};

const SITE: &str = "https://mail.example.com";

/// A window, its page on `SITE` (or no site: an app), and a node in it
/// called `name` with `description`.
fn on_page(site: Option<&str>, role: Role, name: &str, description: &str) -> Vec<Node> {
    vec![
        Node {
            key: Some("window.firefox".into()),
            name: "Inbox - Mozilla Firefox".into(),
            ..Node::new(2, Role::Window)
        },
        Node {
            site: site.map(str::to_string),
            name: "Inbox".into(),
            ..Node::new(3, Role::RootWebArea)
        },
        Node {
            name: name.into(),
            description: description.into(),
            states: States::ENABLED,
            actions: vec![1],
            ..Node::new(4, role)
        },
    ]
}

fn risk(verb: &str, nodes: &[Node]) -> Risk {
    let path: Vec<&Node> = nodes.iter().collect();
    node_risk(verb, "", &path)
}

#[test]
fn submit_button_is_send_whatever_it_says() {
    // It says "Read only"; it submits a form: send.
    let n = on_page(Some(SITE), Role::Button, "Read only", "⟦shape: submit⟧");
    assert_eq!(risk("press", &n), Risk::Send);
    // The page's own word raises it, never lowers it.
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Pay now",
        "⟦risk at least: change⟧⟦shape: submit⟧",
    );
    assert_eq!(risk("press", &n), Risk::Spend);
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Archive",
        "⟦risk at least: delete⟧",
    );
    assert_eq!(risk("press", &n), Risk::Delete);
    // One name for us, another on screen: the words shown count too.
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Close",
        "⟦the screen shows: Send money⟧",
    );
    assert_eq!(risk("press", &n), Risk::Send);
    // A risk word Plutos doesn't know is read as send.
    let n = on_page(Some(SITE), Role::Button, "Go", "⟦risk at least: nuke⟧");
    assert_eq!(risk("press", &n), Risk::Send);
    // Marks count wherever they are (only ever more questions), and
    // scrolling to it or focusing it changes nothing.
    let n = on_page(None, Role::Button, "Read only", "Help text ⟦shape: submit⟧");
    assert_eq!(risk("press", &n), Risk::Send);
    assert_eq!(risk("scroll_into_view", &n), Risk::Read);
    assert_eq!(risk("focus", &n), Risk::Read);
    let marks = page_marks("⟦the screen shows: Send⟧⟦not shown on screen⟧⟦shape: submit⟧");
    assert_eq!(marks.screen_shows.as_deref(), Some("Send"));
    assert!(marks.not_shown);
    assert_eq!(marks.shape.as_deref(), Some("submit"));
}

#[test]
fn plain_search_is_not_send() {
    let n = on_page(Some(SITE), Role::Button, "Search", "⟦shape: search⟧");
    assert_eq!(risk("press", &n), Risk::Read);
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Go",
        "⟦shape: search⟧⟦goes to: https://mail.example.com/search?q=x⟧",
    );
    assert_eq!(risk("press", &n), Risk::Read);
    // A link is pressed as before.
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Inbox",
        "⟦goes to: https://mail.example.com/inbox⟧",
    );
    assert_eq!(risk("press", &n), Risk::Read);
}

#[test]
fn unreadable_label_asks() {
    // A button with no words Plutos can read asks first, on a page.
    for name in ["", "➤", "✉️", "→ →", "42"] {
        let n = on_page(Some(SITE), Role::Button, name, "");
        assert_eq!(risk("press", &n), Risk::Send, "{name:?}");
    }
    // Words in any script are words (a button the add-on says is plain).
    for name in ["Inbox", "இன்பாக்ஸ்", "Χ"] {
        let n = on_page(Some(SITE), Role::Button, name, "⟦shape: other⟧");
        assert!(risk("press", &n) < Risk::Send, "{name:?}");
    }
    // A name nobody sees on screen (a label for screen readers) asks too.
    let n = on_page(Some(SITE), Role::Button, "Inbox", "⟦not shown on screen⟧");
    assert_eq!(risk("press", &n), Risk::Send);
    // What the screen shows is what is read.
    let n = on_page(Some(SITE), Role::Button, "Inbox", "⟦the screen shows: ✉⟧");
    assert_eq!(risk("press", &n), Risk::Send);
    // In an app, an icon button is as before.
    let n = on_page(None, Role::Button, "➤", "");
    assert_eq!(risk("press", &n), Risk::Read);
    // Typing has its own rule; scrolling asks nothing.
    let n = on_page(Some(SITE), Role::TextInput, "", "");
    assert_eq!(risk("set_value", &n), Risk::Read);
    assert_eq!(risk("scroll_by", &n), Risk::Read);
}

#[test]
fn tamil_and_hindi_send_words_are_send() {
    for (label, want) in [
        // Tamil, as a verb and its polite form.
        ("அனுப்பு", Risk::Send),
        ("அனுப்பவும்", Risk::Send),
        ("மின்னஞ்சலை அனுப்பு", Risk::Send),
        ("சமர்ப்பி", Risk::Send),
        ("சமர்ப்பிக்கவும்", Risk::Send),
        ("பகிர்", Risk::Send),
        ("வெளியிடு", Risk::Send),
        ("நீக்கு", Risk::Delete),
        ("நீக்கவும்", Risk::Delete),
        ("வாங்கு", Risk::Spend),
        ("பணம் செலுத்து", Risk::Spend),
        // Hindi.
        ("भेजें", Risk::Send),
        ("भेजो", Risk::Send),
        ("ईमेल भेजें", Risk::Send),
        ("जमा करें", Risk::Send),
        ("हटाएं", Risk::Delete),
        ("खरीदें", Risk::Spend),
    ] {
        assert_eq!(plutos_risk("press", label, ""), want, "{label}");
        // On a page too, by the node's name.
        let n = on_page(Some(SITE), Role::Button, label, "");
        assert_eq!(risk("press", &n), want, "{label} on a page");
    }
    // "Post" in Tamil, and the stem of buy alone isn't "come" ("வாங்க").
    assert_eq!(plutos_risk("press", "பதிவிடு", ""), Risk::Send);
    assert_eq!(plutos_risk("press", "பதிவிடவும்", ""), Risk::Send);
    assert_eq!(plutos_risk("press", "உள்ளே வாங்க", ""), Risk::Read);
    // Their ordinary words don't ask.
    for label in ["இன்பாக்ஸ்", "தேடு", "அமைப்புகள்", "खोजें", "सेटिंग्स", "इनबॉक्स"]
    {
        assert_eq!(plutos_risk("press", label, ""), Risk::Read, "{label}");
    }
}

#[test]
fn card_number_in_any_value_is_dropped() {
    for (text, want) in [
        ("4111111111111111", "****************"),
        ("4111 1111 1111 1111", "**** **** **** ****"),
        ("4111-1111-1111-1111", "****-****-****-****"),
        (
            "Card: 3782 822463 10005, thanks",
            "Card: **** ****** *****, thanks",
        ),
        // A card and its code in one run: the card is hidden, the code left.
        ("4111 1111 1111 1111 123", "**** **** **** **** 123"),
        // Not a card: the check fails, it is too short, or one long number.
        ("4111 1111 1111 1112", "4111 1111 1111 1112"),
        ("Call +44 20 7946 0958", "Call +44 20 7946 0958"),
        (
            "Tracking 9400111899223397645123",
            "Tracking 9400111899223397645123",
        ),
    ] {
        assert_eq!(hide_card_numbers(text), want, "{text}");
    }
    // In any app's value, or a page's, as a mirror takes it in: the same
    // number of characters, so the caret still means what it meant.
    let nodes = vec![
        Node {
            children: vec![2],
            ..Node::new(1, Role::Desktop)
        },
        Node {
            value: Some(NodeValue::Text("Pay with 4111 1111 1111 1111".into())),
            ..Node::new(2, Role::TextInput)
        },
    ];
    let m = Mirror::from_tree(0, 1, nodes, None);
    assert_eq!(
        m.node(2).unwrap().value_text(),
        Some("Pay with **** **** **** ****")
    );
}

#[test]
fn a_number_list_is_not_a_card_number() {
    // A run longer than a card and its code (23 digits) is never checked:
    // a list of numbers whose groups happen to pass the Luhn check a few at
    // a time is left alone, and so is a long tracking number (Task 44g).
    let list: String = (0..6000).map(|i| format!("{i:05} ")).collect();
    assert_eq!(hide_card_numbers(&list), list.as_str());
    // "00015 00016 00017" passes the check alone; in a list of five numbers
    // (25 digits) it is part of the list.
    for text in [
        "Rows: 00014 00015 00016 00017 00018",
        "00015 00016 00017 00018 00019 00020",
        "Tracking 9400111899223397645123456",
        "Tracking 9400 1118 9922 3397 6451 23456",
    ] {
        assert_eq!(hide_card_numbers(text), text, "{text}");
    }
    // A card with its 3-digit code in one run is still hidden.
    assert_eq!(
        hide_card_numbers("Card 4111 1111 1111 1111 737 thanks"),
        "Card **** **** **** **** 737 thanks"
    );
    // A real card number in the same kind of text is still hidden, alone
    // in its run.
    assert_eq!(
        hide_card_numbers("Rows: 00014 00015, card 4111 1111 1111 1111, rows 00016 00017"),
        "Rows: 00014 00015, card **** **** **** ****, rows 00016 00017"
    );
    assert_eq!(
        hide_card_numbers("Amex 3782 822463 10005"),
        "Amex **** ****** *****"
    );
}

#[test]
fn forged_screen_words_never_lower_the_unreadable_rule() {
    // An icon-only send whose page says the screen shows "Next".
    let n = on_page(
        Some(SITE),
        Role::Button,
        "➤",
        "⟦the screen shows: Next⟧⟦shape: other⟧",
    );
    assert_eq!(risk("press", &n), Risk::Send);
    // A name in words, a picture on screen: either without words asks.
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Next",
        "⟦the screen shows: ➤⟧⟦shape: other⟧",
    );
    assert_eq!(risk("press", &n), Risk::Send);
}

/// `on_page`, with a form (`form_states`) between the page and the node.
fn in_form(role: Role, name: &str, description: &str, form_states: States) -> Vec<Node> {
    let mut n = on_page(Some(SITE), role, name, description);
    n.insert(
        2,
        Node {
            states: form_states,
            ..Node::new(9, Role::Form)
        },
    );
    n
}

#[test]
fn a_submit_in_a_form_asks_whatever_it_says() {
    // ADR-0044: on the bridge a button inside a form may submit it, so its
    // press is a send, whatever harmless words it shows.
    for name in ["Continue", "Next", "Save draft", "OK"] {
        for role in [Role::Button, Role::DefaultButton] {
            let n = in_form(role, name, "", States::empty());
            assert_eq!(risk("press", &n), Risk::Send, "{name} {role:?}");
        }
    }
    // Focusing or scrolling to it changes nothing.
    let n = in_form(Role::Button, "Continue", "", States::empty());
    assert_eq!(risk("focus", &n), Risk::Read);
    assert_eq!(risk("scroll_into_view", &n), Risk::Read);
    // Other roles in a form keep their reading.
    for role in [Role::Link, Role::CheckBox, Role::RadioButton, Role::Tab] {
        let n = in_form(role, "Continue", "", States::empty());
        assert_eq!(risk("press", &n), Risk::Read, "{role:?}");
    }
    // The add-on's route said its shape: a plain search in a form is one.
    let n = in_form(Role::Button, "Go", "⟦shape: search⟧", States::empty());
    assert_eq!(risk("press", &n), Risk::Read);
}

#[test]
fn a_button_outside_a_form_is_judged_by_its_words() {
    // Refresh, Continue, an expander: as in apps.
    for name in ["Refresh", "Continue", "More"] {
        let n = on_page(Some(SITE), Role::Button, name, "");
        assert_eq!(risk("press", &n), Risk::Read, "{name}");
    }
    // "Delete", in English and Tamil, asks by its words.
    for name in ["Delete", "நீக்கு", "நீக்கவும்"] {
        let n = on_page(Some(SITE), Role::Button, name, "");
        assert_eq!(risk("press", &n), Risk::Delete, "{name}");
    }
    // An unreadable label still asks.
    let n = on_page(Some(SITE), Role::Button, "➤", "");
    assert_eq!(risk("press", &n), Risk::Send);
}

#[test]
fn a_button_under_a_hidden_or_closed_form_still_sends() {
    for states in [
        States::HIDDEN,
        States::OFFSCREEN,
        States::HIDDEN | States::OFFSCREEN,
    ] {
        let n = in_form(Role::Button, "Continue", "", states);
        assert_eq!(risk("press", &n), Risk::Send, "{states:?}");
    }
}

#[test]
fn card_numbers_in_other_digits_and_with_invisible_gaps_are_dropped() {
    for (text, want) in [
        // Devanagari, Tamil and full-width digits.
        ("४१११ ११११ ११११ ११११", "**** **** **** ****"),
        ("௪௧௧௧௧௧௧௧௧௧௧௧௧௧௧௧", "****************"),
        ("４１１１１１１１１１１１１１１１", "****************"),
        // Slashes and invisible characters between the groups.
        ("4111/1111/1111/1111", "****/****/****/****"),
        (
            "4111\u{200b}1111\u{200b}1111\u{200b}1111",
            "****\u{200b}****\u{200b}****\u{200b}****",
        ),
    ] {
        assert_eq!(hide_card_numbers(text), want, "{text}");
    }
    // What a mirror hid is known again, so it is never written back.
    assert_eq!(
        hidden_card_spans("Pay with **** **** **** ****"),
        vec!["**** **** **** ****".to_string()]
    );
    assert_eq!(hidden_card_spans("****************").len(), 1);
    assert!(hidden_card_spans("Rated ***** by 4 people").is_empty());
    assert!(hidden_card_spans("**** 1234").is_empty());
    // A value in another script's digits keeps its length for the caret.
    let before = "कार्ड ४१११ ११११ ११११ ११११";
    let nodes = vec![
        Node {
            children: vec![2],
            ..Node::new(1, Role::Desktop)
        },
        Node {
            value: Some(NodeValue::Text(before.into())),
            ..Node::new(2, Role::TextInput)
        },
    ];
    let m = Mirror::from_tree(0, 1, nodes, None);
    let v = m.node(2).unwrap().value_text().unwrap();
    assert_eq!(v, "कार्ड **** **** **** ****");
    assert_eq!(v.chars().count(), before.chars().count());
}

#[test]
fn the_browser_ways_link_and_form_marks_are_read() {
    // Task 44c's form: the site only, and whether it leaves the page's site.
    let m = page_marks("⟦goes to: https://mail.example.com⟧⟦link to this site⟧");
    assert_eq!(m.goes_to.as_deref(), Some("https://mail.example.com"));
    assert_eq!(m.leads, Some(("link".to_string(), false)));
    assert_eq!(m.floor, Risk::Read);
    let m = page_marks("⟦goes to: https://pay.example.net⟧⟦link to another site⟧");
    assert_eq!(m.leads, Some(("link".to_string(), true)));
    assert_eq!(m.floor, Risk::Read);
    // A form that sends to another site sends there: at least a send.
    let m = page_marks("⟦goes to: https://collect.example.net⟧⟦form to another site⟧");
    assert_eq!(m.goes_to.as_deref(), Some("https://collect.example.net"));
    assert_eq!(m.leads, Some(("form".to_string(), true)));
    assert_eq!(m.floor, Risk::Send);
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Read more",
        "⟦goes to: https://collect.example.net⟧⟦form to another site⟧",
    );
    assert_eq!(risk("press", &n), Risk::Send);
    // To this site: as its other marks say.
    let m = page_marks("⟦goes to: https://mail.example.com⟧⟦form to this site⟧⟦shape: search⟧");
    assert_eq!(m.leads, Some(("form".to_string(), false)));
    assert_eq!(m.floor, Risk::Read);
    // 44e's older form is read too.
    let m = page_marks("⟦form sends to: https://mail.example.com/send⟧");
    assert_eq!(m.goes_to.as_deref(), Some("https://mail.example.com/send"));
    // Words that aren't the hint are nothing.
    assert_eq!(page_marks("⟦link to nowhere⟧").leads, None);
}

#[test]
fn words_on_screen_other_than_its_name_ask() {
    // ADR-0044: a button that can't be judged by one set of words asks.
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Continue",
        "⟦the screen shows: Next page⟧⟦shape: other⟧",
    );
    assert_eq!(risk("press", &n), Risk::Send);
    // The higher of the two counts.
    let n = on_page(
        Some(SITE),
        Role::Button,
        "Show my inbox",
        "⟦the screen shows: Delete everything⟧⟦shape: other⟧",
    );
    assert_eq!(risk("press", &n), Risk::Delete);
    // In an app, as before: only by the words.
    let n = on_page(
        None,
        Role::Button,
        "Continue",
        "⟦the screen shows: Next page⟧",
    );
    assert_eq!(risk("press", &n), Risk::Read);
}

#[test]
fn a_link_is_judged_by_where_it_goes() {
    // A link to the page's own site just goes, as a press of anything
    // harmless does: a shop's product link is never a send, and needs no
    // picture of it (the web bench's product link, plutos-os#176).
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Blue Heron Kettle",
        "⟦goes to: https://mail.example.com⟧⟦link to this site⟧⟦shape: link⟧⟦risk at least: read⟧",
    );
    assert_eq!(risk("press", &n), Risk::Read);
    // As the helper hands it on with no hint: the address's site is the page's.
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Inbox",
        "⟦goes to: https://mail.example.com⟧⟦shape: link⟧",
    );
    assert_eq!(risk("press", &n), Risk::Read);
    // A link to another site takes the tab there: a change, never a read,
    // whatever it says.
    for d in [
        "⟦goes to: https://pay.example.net⟧⟦link to another site⟧",
        "⟦goes to: https://pay.example.net⟧⟦shape: link⟧",
        "⟦goes to: https://mail.example.com.evil.example⟧⟦shape: link⟧",
    ] {
        let n = on_page(Some(SITE), Role::Link, "Read more", d);
        assert_eq!(risk("press", &n), Risk::Change, "{d}");
    }
    // To something that isn't a website (mail, a phone number): it leaves
    // the page too.
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Write to us",
        "⟦goes to: not a website⟧⟦link to something that isn't a website⟧",
    );
    assert_eq!(risk("press", &n), Risk::Change);
    assert_eq!(
        page_marks("⟦link to something that isn't a website⟧").leads,
        Some(("link".to_string(), true))
    );
    // Its words and the page's floor still raise it.
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Buy now",
        "⟦goes to: https://pay.example.net⟧⟦link to another site⟧",
    );
    assert_eq!(risk("press", &n), Risk::Spend);
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Read more",
        "⟦goes to: https://pay.example.net⟧⟦link to another site⟧⟦risk at least: send⟧",
    );
    assert_eq!(risk("press", &n), Risk::Send);
    // Scrolling to it or focusing it goes nowhere.
    let n = on_page(
        Some(SITE),
        Role::Link,
        "Read more",
        "⟦goes to: https://pay.example.net⟧⟦link to another site⟧",
    );
    assert_eq!(risk("scroll_into_view", &n), Risk::Read);
    assert_eq!(risk("focus", &n), Risk::Read);
    // In an app, a link is judged by its words, as before.
    let n = on_page(None, Role::Link, "Read more", "");
    assert_eq!(risk("press", &n), Risk::Read);
}
