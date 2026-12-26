//! A program whose installed desktop entry says it is a terminal runs what
//! is typed into it, whatever its app id. One test: it sets the process's
//! data folders.

use pikko_agent::computer::*;

fn el(app: &str) -> Element {
    Element {
        id: ElementId("e1".into()),
        role: "AXTextArea".into(),
        name: String::new(),
        frame: Rect {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 20.0,
        },
        secure: false,
        enabled: true,
        app_bundle: app.into(),
        window_title: "~".into(),
        default_button: false,
        default_button_unknown: false,
    }
}

#[test]
fn a_terminal_by_its_desktop_entry_asks_first() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let apps = data.join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(
        apps.join("org.example.Shell.desktop"),
        "[Desktop Entry]\nType=Application\nName=Shell\nCategories=System;TerminalEmulator;\n",
    )
    .unwrap();
    std::fs::write(
        apps.join("org.example.Notes.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes\nCategories=Office;\n",
    )
    .unwrap();
    let empty = home.path().join("none");
    std::fs::create_dir_all(&empty).unwrap();
    // SAFETY: the only test in this binary; nothing else reads them.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("XDG_DATA_DIRS", &empty);
    }
    let typing = ComputerAction::Type { text: "ls".into() };
    let screens = [Rect {
        x: 0.0,
        y: 0.0,
        width: 1440.0,
        height: 900.0,
    }];
    let judged = |app: &str| {
        judge(
            &typing,
            None,
            Some(&el(app)),
            &screens,
            &NeverShow::default(),
        )
    };
    for app in ["org.example.Shell", "org.example.Shell.desktop"] {
        assert!(matches!(judged(app), Verdict::AskFirst { .. }), "{app}");
    }
    assert_eq!(judged("org.example.Notes"), Verdict::Allow);
}
