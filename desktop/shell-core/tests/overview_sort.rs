//! What the overview may send agentd to sort its windows: never-show apps
//! are kept back (they go to "Other" without being sent), and a title is
//! sent with its end, where browsers say a window is private.

use pikko_bridge::WindowView;
use pikko_ipc::WindowGroup;
use pikko_shell_core::nevershow::{NeverShow, kept_back_in_other, sort_briefs};
use pikko_shell_core::toplevel::Toplevel;

fn top(id: u32, app_id: &str, title: &str) -> Toplevel {
    Toplevel {
        id,
        app_id: app_id.into(),
        title: title.into(),
        activated: false,
        minimised: false,
        maximised: false,
        fullscreen: false,
        outputs: Vec::new(),
    }
}

fn view(t: &Toplevel, app: &str) -> WindowView {
    WindowView {
        id: t.id,
        // As the overview's list has it: cut to 80.
        title: t.title.chars().take(80).collect(),
        app: app.into(),
        active: false,
        minimised: false,
        maximised: false,
    }
}

#[test]
fn never_show_apps_are_kept_back_and_titles_keep_their_end() {
    let long_page = "Relevé de compte ".repeat(20);
    let private = format!("{long_page} — Navigation privée de Mozilla Firefox");
    let windows = [
        top(1, "org.gnome.Nautilus", "Downloads"),
        top(2, "org.keepassxc.KeePassXC", "Passwords.kdbx - KeePassXC"),
        top(3, "org.signal.Signal", "Signal"),
        top(4, "firefox", &private),
    ];
    let views = [
        view(&windows[0], "Files"),
        view(&windows[1], "KeePassXC"),
        view(&windows[2], "Signal"),
        view(&windows[3], "Firefox"),
    ];
    let list = NeverShow::from_read(Ok("bundle_ids = [\"org.signal.Signal\"]".into()));
    let (sent, kept) = sort_briefs(&windows, &views, &list);
    assert_eq!(kept, vec![2, 3]);
    let ids: Vec<u64> = sent.iter().map(|b| b.id).collect();
    assert_eq!(ids, vec![1, 4]);
    assert_eq!(sent[0].title, "Downloads");
    assert_eq!(sent[0].app, "Files");
    // agentd judges the title whole: its end is sent, however long it is.
    assert!(
        sent[1]
            .title
            .ends_with("— Navigation privée de Mozilla Firefox"),
        "{}",
        sent[1].title
    );
    assert!(sent[1].title.starts_with("Relevé de compte"));
    assert!(sent[1].title.chars().count() <= 200, "{}", sent[1].title);
}

#[test]
fn a_list_that_cant_be_read_keeps_every_window_back() {
    let windows = [top(1, "org.gnome.Nautilus", "Downloads")];
    let views = [view(&windows[0], "Files")];
    let (sent, kept) = sort_briefs(&windows, &views, &NeverShow::everything());
    assert!(sent.is_empty());
    assert_eq!(kept, vec![1]);
}

#[test]
fn kept_back_windows_go_to_other() {
    let g = |name: &str, ids: &[u64]| WindowGroup {
        name: name.into(),
        ids: ids.to_vec(),
    };
    assert_eq!(
        kept_back_in_other(vec![g("Work", &[1]), g("Other", &[4])], &[2, 3]),
        vec![g("Work", &[1]), g("Other", &[4, 2, 3])]
    );
    assert_eq!(
        kept_back_in_other(vec![g("Work", &[1])], &[2]),
        vec![g("Work", &[1]), g("Other", &[2])]
    );
    assert_eq!(kept_back_in_other(vec![], &[2]), vec![g("Other", &[2])]);
    assert_eq!(
        kept_back_in_other(vec![g("Work", &[1])], &[]),
        vec![g("Work", &[1])]
    );
}

#[test]
fn the_end_of_a_long_title_reaches_agentd_in_every_script() {
    use pikko_shell_core::nevershow::{SORT_TITLE_MAX, sort_title};
    use pikko_syscore::text::clean_label;
    // Firefox's private-window words, after long page titles whose
    // characters each take several code points.
    for (page, tail) in [
        ("हिन्दी समाचार ".repeat(30), "Mozilla Firefox निजी ब्राउज़िंग"),
        (
            "বাংলা খবর আজকের ".repeat(30),
            "Mozilla Firefox ব্যক্তিগত ব্রাউজিং",
        ),
        ("ข่าววันนี้ ".repeat(40), "การเรียกดูแบบส่วนตัวใน Mozilla Firefox"),
        // Accents written apart (NFD).
        (
            "Re\u{301}sume\u{301} de\u{301}taille\u{301} ".repeat(20),
            "Navigation prive\u{301}e de Mozilla Firefox",
        ),
        // Emoji made of several code points.
        ("👨‍👩‍👧‍👦🏳️‍🌈👍🏽 ".repeat(40), "Navigation privée de Mozilla Firefox"),
    ] {
        let title = format!("{page} — {tail}");
        // What the shell sends: sort_title, then the overview's own cut.
        let sent = clean_label(&sort_title(&title), SORT_TITLE_MAX);
        assert!(sent.ends_with(tail), "{tail}: {sent}");
        assert!(sent.chars().count() <= SORT_TITLE_MAX);
    }
}

#[test]
fn a_window_without_its_record_sends_nothing() {
    let windows = [top(1, "org.gnome.Nautilus", "Downloads")];
    let gone = Toplevel {
        id: 9,
        ..top(9, "firefox", "")
    };
    let views = [view(&windows[0], "Files"), view(&gone, "Firefox")];
    let (sent, kept) = sort_briefs(&windows, &views, &NeverShow::from_read(Ok(String::new())));
    assert_eq!(sent.iter().map(|b| b.id).collect::<Vec<_>>(), vec![1]);
    assert_eq!(kept, vec![9]);
}
