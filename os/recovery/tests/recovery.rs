use pikko_recovery::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::Path;

// ---------------------------------------------------------------- helpers

/// Records every argv it is given and answers from a script, in order. When
/// the script runs out, every further program succeeds.
struct Recorder {
    calls: RefCell<Vec<Vec<String>>>,
    answers: RefCell<VecDeque<io::Result<bool>>>,
}

impl Recorder {
    fn answering(answers: Vec<io::Result<bool>>) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            answers: RefCell::new(answers.into()),
        }
    }
    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.borrow().clone()
    }
}

impl Runner for Recorder {
    fn run(&self, argv: &[String]) -> io::Result<bool> {
        self.calls.borrow_mut().push(argv.to_vec());
        self.answers.borrow_mut().pop_front().unwrap_or(Ok(true))
    }
}

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn numbers(facts: &MachineFacts) -> Vec<u8> {
    menu(facts).iter().map(|c| c.number).collect()
}

fn actions(facts: &MachineFacts) -> Vec<Action> {
    menu(facts).iter().map(|c| c.action).collect()
}

// ---------------------------------------------------------------- menu

#[test]
fn plain_machine_menu_has_repair_reset_and_terminal_in_order() {
    let facts = MachineFacts::default();
    assert_eq!(
        actions(&facts),
        [
            Action::RepairPackages,
            Action::ResetSettings,
            Action::OpenTerminal
        ]
    );
    assert_eq!(numbers(&facts), [2, 3, 5]);
}

#[test]
fn btrfs_machine_with_saved_versions_offers_going_back_first() {
    let facts = MachineFacts {
        root_is_btrfs: true,
        saved_versions: 3,
        converted: false,
    };
    assert_eq!(
        actions(&facts),
        [
            Action::GoBackToYesterday,
            Action::RepairPackages,
            Action::ResetSettings,
            Action::OpenTerminal
        ]
    );
    assert_eq!(numbers(&facts), [1, 2, 3, 5]);
}

#[test]
fn going_back_needs_both_btrfs_and_a_saved_version() {
    let btrfs_but_none_saved = MachineFacts {
        root_is_btrfs: true,
        saved_versions: 0,
        converted: false,
    };
    assert_eq!(numbers(&btrfs_but_none_saved), [2, 3, 5]);
    let saved_but_not_btrfs = MachineFacts {
        root_is_btrfs: false,
        saved_versions: 2,
        converted: false,
    };
    assert_eq!(numbers(&saved_but_not_btrfs), [2, 3, 5]);
}

#[test]
fn converted_machine_offers_the_ubuntu_desktop_as_choice_4() {
    let facts = MachineFacts {
        root_is_btrfs: false,
        saved_versions: 0,
        converted: true,
    };
    assert_eq!(
        actions(&facts),
        [
            Action::RepairPackages,
            Action::ResetSettings,
            Action::BackToUbuntu,
            Action::OpenTerminal
        ]
    );
    assert_eq!(numbers(&facts), [2, 3, 4, 5]);
}

#[test]
fn converted_btrfs_machine_with_saved_versions_shows_all_five() {
    let facts = MachineFacts {
        root_is_btrfs: true,
        saved_versions: 1,
        converted: true,
    };
    assert_eq!(numbers(&facts), [1, 2, 3, 4, 5]);
}

#[test]
fn every_choice_asks_a_question_before_doing_anything() {
    let all = MachineFacts {
        root_is_btrfs: true,
        saved_versions: 1,
        converted: true,
    };
    for c in menu(&all) {
        assert!(!c.title.is_empty(), "{c:?}");
        assert!(c.asks.contains('?'), "{c:?}");
    }
}

// ---------------------------------------------------------------- users

#[test]
fn users_from_passwd_lists_only_people_with_a_home_folder() {
    let dir = tempfile::tempdir().unwrap();
    let home = |n: &str| {
        let p = dir.path().join(n);
        fs::create_dir(&p).unwrap();
        p.display().to_string()
    };
    let ana = home("ana");
    let ben = home("ben");
    let sys = home("sys");
    let gone = dir.path().join("gone").display().to_string();
    let passwd = format!(
        "root:x:0:0:root:/root:/bin/bash\n\
         daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\n\
         under:x:999:999::{sys}:/bin/bash\n\
         ana:x:1000:1000:Ana,,,:{ana}:/bin/bash\n\
         svc:x:1001:1001::{sys}:/usr/sbin/nologin\n\
         locked:x:1002:1002::{sys}:/bin/false\n\
         nohome:x:1003:1003::{gone}:/bin/bash\n\
         ben:x:1004:1004::{ben}:/bin/zsh\n\
         nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n\
         high:x:65000:65000::{sys}:/bin/bash\n\
         short:x:1005\n\
         notanumber:x:abc:1000::{sys}:/bin/bash\n"
    );
    let users = users_from_passwd(&passwd);
    let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["ana", "ben"]);
    assert_eq!(users[0].home, Path::new(&ana));
}

#[test]
fn terminal_is_only_for_a_listed_person() {
    let users = [User {
        name: "ana".into(),
        home: "/home/ana".into(),
    }];
    assert_eq!(terminal_argv(&users, "ana"), Some(argv(&["login", "ana"])));
    for refused in ["root", "ben", "", "ana; sh", "-f", "ana "] {
        assert_eq!(terminal_argv(&users, refused), None, "{refused:?}");
    }
    assert_eq!(terminal_argv(&[], "ana"), None);
}

// ---------------------------------------------------------------- repair packages

#[test]
fn repair_runs_dpkg_configure_then_apt_get_fix() {
    let r = Recorder::answering(vec![]);
    assert!(repair_packages(&r).unwrap());
    assert_eq!(
        r.calls(),
        [
            argv(&["dpkg", "--configure", "-a"]),
            argv(&["apt-get", "-f", "install"])
        ]
    );
}

#[test]
fn repair_runs_the_second_step_when_the_first_fails() {
    let r = Recorder::answering(vec![Ok(false), Ok(true)]);
    assert!(!repair_packages(&r).unwrap());
    assert_eq!(r.calls().len(), 2);
    assert_eq!(r.calls()[1], argv(&["apt-get", "-f", "install"]));
}

#[test]
fn repair_runs_the_second_step_when_the_first_cannot_start() {
    let r = Recorder::answering(vec![Err(io::Error::other("no dpkg")), Ok(true)]);
    assert!(!repair_packages(&r).unwrap_or(false));
    assert_eq!(r.calls().len(), 2);
    assert_eq!(r.calls()[1], argv(&["apt-get", "-f", "install"]));
}

#[test]
fn repair_reports_failure_when_the_second_step_fails() {
    let r = Recorder::answering(vec![Ok(true), Ok(false)]);
    assert!(!repair_packages(&r).unwrap());
}

// ---------------------------------------------------------------- reset settings

fn home_with_settings() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let pikko = home.path().join(".config/pikko");
    fs::create_dir_all(&pikko).unwrap();
    fs::write(pikko.join("settings.json"), "{\"theme\":\"dark\"}").unwrap();
    fs::create_dir_all(home.path().join(".config/other")).unwrap();
    fs::write(home.path().join(".config/other/keep"), "x").unwrap();
    fs::write(home.path().join("notes.txt"), "mine").unwrap();
    home
}

#[test]
fn settings_are_moved_aside_and_nothing_else_is_touched() {
    let home = home_with_settings();
    let to = move_settings_aside(home.path(), "2026-12-04")
        .unwrap()
        .unwrap();
    assert_eq!(to, home.path().join(".config/pikko.reset-2026-12-04"));
    assert!(!home.path().join(".config/pikko").exists());
    assert_eq!(
        fs::read_to_string(to.join("settings.json")).unwrap(),
        "{\"theme\":\"dark\"}"
    );
    assert_eq!(
        fs::read_to_string(home.path().join(".config/other/keep")).unwrap(),
        "x"
    );
    assert_eq!(
        fs::read_to_string(home.path().join("notes.txt")).unwrap(),
        "mine"
    );
}

#[test]
fn settings_moved_twice_on_one_day_get_a_new_name() {
    let home = home_with_settings();
    move_settings_aside(home.path(), "2026-12-04").unwrap();
    fs::create_dir_all(home.path().join(".config/pikko")).unwrap();
    let second = move_settings_aside(home.path(), "2026-12-04")
        .unwrap()
        .unwrap();
    assert_eq!(second, home.path().join(".config/pikko.reset-2026-12-04-2"));
    fs::create_dir_all(home.path().join(".config/pikko")).unwrap();
    let third = move_settings_aside(home.path(), "2026-12-04")
        .unwrap()
        .unwrap();
    assert_eq!(third, home.path().join(".config/pikko.reset-2026-12-04-3"));
    // The first set is still there.
    assert!(
        home.path()
            .join(".config/pikko.reset-2026-12-04/settings.json")
            .exists()
    );
}

#[test]
fn no_settings_means_nothing_to_move() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        move_settings_aside(home.path(), "2026-12-04").unwrap(),
        None
    );
    fs::create_dir_all(home.path().join(".config")).unwrap();
    assert_eq!(
        move_settings_aside(home.path(), "2026-12-04").unwrap(),
        None
    );
}

#[cfg(unix)]
#[test]
fn a_settings_link_is_moved_not_followed() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = home.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("f"), "x").unwrap();
    fs::create_dir_all(home.path().join(".config")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.path().join(".config/pikko")).unwrap();
    let to = move_settings_aside(home.path(), "2026-12-04")
        .unwrap()
        .unwrap();
    assert!(fs::symlink_metadata(&to).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_to_string(elsewhere.join("f")).unwrap(), "x");
}

#[test]
fn reset_user_moves_files_then_resets_desktop_options_as_that_person() {
    let home = home_with_settings();
    let ana = User {
        name: "ana".into(),
        home: home.path().into(),
    };
    let r = Recorder::answering(vec![Ok(true)]);
    let said = reset_user(&ana, "2026-12-04", &r);
    let kept = home.path().join(".config/pikko.reset-2026-12-04");
    assert_eq!(
        said,
        format!(
            "ana: kept the old settings as {}; reset the desktop options.",
            kept.display()
        )
    );
    assert!(kept.join("settings.json").exists());
    assert_eq!(r.calls(), [dconf_reset_argv(&ana)]);
    let call = &r.calls()[0];
    assert_eq!(call[..3], argv(&["runuser", "-u", "ana"]));
    assert_eq!(call.last().unwrap(), "/org/pikkoos/");
}

#[test]
fn reset_user_keeps_the_moved_files_when_desktop_options_fail() {
    let home = home_with_settings();
    let ana = User {
        name: "ana".into(),
        home: home.path().into(),
    };
    for answer in [Ok(false), Err(io::Error::other("no runuser"))] {
        let r = Recorder::answering(vec![answer]);
        let said = reset_user(&ana, "2026-12-04", &r);
        assert!(
            said.ends_with("could not reset the desktop options (the files are safe)."),
            "{said}"
        );
    }
    assert!(
        home.path()
            .join(".config/pikko.reset-2026-12-04/settings.json")
            .exists()
    );
}

#[test]
fn reset_user_with_no_settings_still_resets_desktop_options() {
    let home = tempfile::tempdir().unwrap();
    let ana = User {
        name: "ana".into(),
        home: home.path().into(),
    };
    let r = Recorder::answering(vec![]);
    assert_eq!(
        reset_user(&ana, "2026-12-04", &r),
        "ana: had no saved settings to move; reset the desktop options."
    );
}

// ---------------------------------------------------------------- facts

#[test]
fn root_is_btrfs_reads_the_root_mount_only() {
    let btrfs_root = "29 1 0:26 /@ / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd\n\
                      30 29 0:26 /@home /home rw,relatime shared:2 - btrfs /dev/nvme0n1p2 rw\n";
    assert!(root_is_btrfs(btrfs_root));
    let ext4_root_btrfs_home = "29 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n\
                                30 29 0:26 / /home rw,relatime shared:2 - btrfs /dev/sda1 rw\n";
    assert!(!root_is_btrfs(ext4_root_btrfs_home));
    // No optional fields before the separator.
    assert!(root_is_btrfs(
        "29 1 0:26 /@ / rw,relatime - btrfs /dev/sda2 rw\n"
    ));
    assert!(!root_is_btrfs(""));
}

#[test]
fn saved_versions_come_from_the_list_and_bad_input_gives_none() {
    let json = r#"[
        {"id":"u-2","kind":"Update","created_unix":1796353920,"kernel":"6.17.0-9","summary":"2 updates"},
        {"id":"u-1","kind":"Major","created_unix":1796267520,"kernel":"6.17.0-8","summary":"26.04"}
    ]"#;
    let rows = saved_versions(Some(json));
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["u-2", "u-1"]);
    assert!(saved_versions(None).is_empty());
    assert!(saved_versions(Some("")).is_empty());
    assert!(saved_versions(Some("not json")).is_empty());
}

#[test]
fn dates_are_plain() {
    assert_eq!(plain_date(1_796_353_920), "2026-12-04");
    assert_eq!(friendly_date(1_796_353_920), "4 December 2026, 03:12 (UTC)");
}

#[test]
fn rollback_and_undo_use_fixed_programs() {
    assert_eq!(
        rollback_argv("u-2"),
        argv(&["pikko-snapup", "rollback", "u-2"])
    );
    assert_eq!(undo_argv(), argv(&["pikko-convert", "--undo"]));
    assert_eq!(reboot_argv(), argv(&["systemctl", "reboot"]));
}
