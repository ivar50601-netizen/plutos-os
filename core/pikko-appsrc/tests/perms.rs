use pikko_appsrc::{Level, Metadata, permissions_in_words};

fn words(m: &Metadata) -> Vec<(String, Level)> {
    permissions_in_words(m)
        .into_iter()
        .map(|l| (l.words, l.level))
        .collect()
}

#[test]
fn host_filesystem_is_strong() {
    for block in [
        "[Context]\nfilesystems=host;\n",
        "[Context]\nfilesystem=home\n",
        "[Context]\nfilesystems=home:rw;\n",
    ] {
        let w = words(&Metadata::Flatpak(block));
        assert_eq!(
            w,
            vec![(
                "Can see and change all your files".to_string(),
                Level::Strong
            )],
            "{block}"
        );
    }
}

#[test]
fn flatpak_permission_words_exact() {
    let block = "[Context]\nshared=network;ipc;\nsockets=x11;wayland;\ndevices=all;\nfilesystems=xdg-download;\n\n[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n";
    let w = words(&Metadata::Flatpak(block));
    let has = |t: &str, l: Level| assert!(w.contains(&(t.to_string(), l)), "{t} in {w:?}");
    has("Can use the internet", Level::Info);
    has(
        "Can use your camera, microphone and other devices",
        Level::Notice,
    );
    has("Can see and change your Downloads folder", Level::Notice);
    has(
        "Uses an older display system that lets it see other windows",
        Level::Strong,
    );
    has("Can run programs outside its sandbox", Level::Strong);
    assert_eq!(w.len(), 5);
    // fallback-x11 is fine
    let w2 = words(&Metadata::Flatpak(
        "[Context]\nsockets=fallback-x11;wayland;\n",
    ));
    assert!(w2.is_empty(), "{w2:?}");
    // the finish-args spelling
    let w3 = words(&Metadata::Flatpak(
        "[Context]\ntalk-name=org.freedesktop.Flatpak\n",
    ));
    assert_eq!(
        w3,
        vec![(
            "Can run programs outside its sandbox".to_string(),
            Level::Strong
        )]
    );
}

#[test]
fn snap_classic_is_strong_and_strict_plugs_in_words() {
    let none: Vec<String> = vec![];
    assert_eq!(
        words(&Metadata::Snap {
            classic: true,
            plugs: &none
        }),
        vec![(
            "Not sandboxed: can see and change anything you can".to_string(),
            Level::Strong
        )]
    );
    let plugs: Vec<String> = [
        "network",
        "home",
        "camera",
        "audio-record",
        "removable-media",
        "desktop",
        "x11",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let w = words(&Metadata::Snap {
        classic: false,
        plugs: &plugs,
    });
    let has = |t: &str, l: Level| assert!(w.contains(&(t.to_string(), l)), "{t} in {w:?}");
    has(
        "Can see and change the files in your Home folder",
        Level::Notice,
    );
    has(
        "Can see and change files on USB drives and other disks",
        Level::Notice,
    );
    has("Can use the internet", Level::Info);
    has("Can use your camera", Level::Notice);
    has("Can use your microphone", Level::Notice);
    assert_eq!(w.len(), 5);
}

#[test]
fn apt_is_not_sandboxed_line() {
    assert_eq!(
        words(&Metadata::Apt),
        vec![(
            "Not sandboxed: can see and change anything you can".to_string(),
            Level::Strong
        )]
    );
}

#[test]
fn empty_metadata_has_no_lines() {
    assert!(words(&Metadata::Flatpak("")).is_empty());
    assert!(words(&Metadata::Flatpak("[Context]\nunknown=thing;\n")).is_empty());
    let none: Vec<String> = vec![];
    assert!(
        words(&Metadata::Snap {
            classic: false,
            plugs: &none
        })
        .is_empty()
    );
}

// ---- the answers (board: PvAppStore, "What it can do") ----------------------

use pikko_appsrc::answers_in_words;

fn answers(m: &Metadata) -> Vec<(String, String)> {
    answers_in_words(m)
        .into_iter()
        .map(|a| (a.what, a.answer))
        .collect()
}

fn pair(what: &str, answer: &str) -> (String, String) {
    (what.to_string(), answer.to_string())
}

#[test]
fn an_unsandboxed_app_is_answered_in_one_row() {
    for m in [
        Metadata::Apt,
        Metadata::Snap {
            classic: true,
            plugs: &[],
        },
    ] {
        assert_eq!(
            answers(&m),
            vec![pair(
                "See and change anything you can",
                "Yes, it isn't sandboxed"
            )]
        );
        assert_eq!(answers_in_words(&m)[0].level, Level::Strong);
    }
}

#[test]
fn a_snap_from_the_catalogue_is_not_answered() {
    // Its plugs are only known once installed: no "No" is said for it.
    assert!(
        answers_in_words(&Metadata::Snap {
            classic: false,
            plugs: &[]
        })
        .is_empty()
    );
}

#[test]
fn a_flatpak_with_nothing_asks_for_what_it_opens() {
    assert_eq!(
        answers(&Metadata::Flatpak("[Context]\nsockets=wayland;\n")),
        vec![
            pair("See your files", "Only the ones you open with it"),
            pair("Use the internet", "No"),
            pair("Use your camera", "Asks each time"),
            pair("Use your microphone", "No"),
            pair("See your other windows", "No"),
            pair("Run programs outside its sandbox", "No"),
        ]
    );
}

#[test]
fn a_flatpak_with_everything_says_yes_strongest_first() {
    let block = "[Context]\nshared=network;\nsockets=x11;pulseaudio;\ndevices=all;\nfilesystems=home;\n\n[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n";
    let a = answers_in_words(&Metadata::Flatpak(block));
    let got: Vec<(String, String)> = a
        .iter()
        .map(|a| (a.what.clone(), a.answer.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            pair("See your files", "All of them"),
            pair("See your other windows", "Yes"),
            pair("Run programs outside its sandbox", "Yes"),
            pair("Use your camera", "Yes"),
            pair("Use your microphone", "Yes"),
            pair("Use the internet", "Yes"),
        ]
    );
    let levels: Vec<Level> = a.iter().map(|a| a.level).collect();
    let mut sorted = levels.clone();
    sorted.sort_by(|x, y| y.cmp(x));
    assert_eq!(levels, sorted, "strongest first");
}

#[test]
fn a_flatpak_folder_other_than_downloads_is_some_of_your_folders() {
    for (block, files) in [
        (
            "[Context]\nfilesystems=xdg-download;\n",
            "Your Downloads folder",
        ),
        (
            "[Context]\nfilesystems=xdg-pictures;\n",
            "Some of your folders",
        ),
        (
            "[Context]\nfilesystems=xdg-download;~/Music:ro;\n",
            "Some of your folders",
        ),
        // The desktop's own sockets are not the person's files.
        (
            "[Context]\nfilesystems=xdg-run/pipewire-0;\n",
            "Only the ones you open with it",
        ),
        // A denial gives nothing.
        (
            "[Context]\nfilesystems=!home;\n",
            "Only the ones you open with it",
        ),
    ] {
        assert_eq!(
            answers(&Metadata::Flatpak(block))[0],
            pair("See your files", files),
            "{block}"
        );
    }
}

fn gained(old: &str, new: &str) -> Vec<String> {
    let v = pikko_appsrc::gained_in_words(old, new);
    v.into_iter().map(|l| l.words).collect()
}

#[test]
fn an_update_names_every_new_grant() {
    let old = "[Application]\nname=a.b.C\n[Context]\nshared=network;\nsockets=wayland;\n";
    assert_eq!(gained(old, old), [""; 0]);
    let new = "[Application]\nname=a.b.C\nruntime=other\n[Context]\nshared=network;ipc;\n\
               sockets=wayland;pulseaudio;\nfilesystems=xdg-pictures;~/Work:ro;\nfeatures=devel;\n\
               [Session Bus Policy]\norg.example.Mail=talk\n[System Bus Policy]\norg.bluez=own\n\
               [USB Devices]\nenumerable-devices=all\n[Environment]\nA=b\n\
               [Extension org.example.Locale]\ndirectory=share\n";
    let mut got = gained(old, new);
    got.sort();
    assert_eq!(
        got,
        [
            "Can act as the service org.bluez",
            "Can play sound and use your microphone",
            "Can see and change the folder xdg-pictures",
            "Can see the folder ~/Work",
            "Can use more of this computer: enumerable-devices all",
            "Can use more of this computer: features devel",
            "Can use more of this computer: shared ipc",
            "Can use the service org.example.Mail",
        ]
    );
}

#[test]
fn seeing_files_and_then_changing_them_is_new_but_not_the_other_way() {
    let see = "[Context]\nfilesystems=home:ro;\n";
    let change = "[Context]\nfilesystems=home;\n";
    assert_eq!(gained(see, change), ["Can see and change all your files"]);
    assert_eq!(gained(change, see), [""; 0]);
    let own = "[Session Bus Policy]\na.b=own\n";
    let talk = "[Session Bus Policy]\na.b=talk\n";
    assert_eq!(gained(own, talk), [""; 0]);
    assert_eq!(gained(talk, own), ["Can act as the service a.b"]);
}

#[test]
fn something_no_longer_kept_from_it_is_new() {
    let old = "[Context]\nfilesystems=home;!~/Private;\n";
    let new = "[Context]\nfilesystems=home;\n";
    assert_eq!(
        gained(old, new),
        ["Can see and change the folder ~/Private"]
    );
}

#[test]
fn many_new_grants_are_counted_and_the_strongest_stay() {
    let names: String = (0..40).map(|i| format!("a.b.C{i}=talk\n")).collect();
    let new = format!("[Context]\nfilesystems=host;\n[Session Bus Policy]\n{names}");
    let got = gained("", &new);
    assert_eq!(got.len(), 21);
    assert_eq!(got[0], "Can see and change all your files");
    assert_eq!(got[20], "And 21 more things it couldn't do before");
}

#[test]
fn the_same_grants_give_the_same_text() {
    use pikko_appsrc::grants_text;
    let a = "[Context]\nshared=network;ipc;\n[Application]\nname=x\n";
    let b = "[Application]\nname=y\n\n[Context]\n# note\nshared=ipc;network\n";
    assert_eq!(grants_text(a), grants_text(b));
    assert_ne!(grants_text(a), grants_text("[Context]\nshared=ipc;\n"));
}

#[test]
fn long_names_that_start_alike_are_not_taken_for_one() {
    let long = "a.".repeat(60);
    let old = format!("[Session Bus Policy]\n{long}One=talk\n");
    let new = format!("{old}{long}Two=talk\n");
    assert_eq!(gained(&old, &new).len(), 1);
}

#[test]
fn a_device_no_longer_hidden_is_new_and_a_new_download_is_not() {
    let old = "[USB Devices]\nenumerable-devices=all\nhidden-devices=vnd:1234\n\
               [Extra Data]\nchecksum=aa\n";
    let new = "[USB Devices]\nenumerable-devices=all\n[Extra Data]\nchecksum=bb\n";
    assert_eq!(
        gained(old, new),
        ["Can use more of this computer: enumerable-devices vnd:1234"]
    );
    assert_eq!(gained(new, old), [""; 0]);
}
