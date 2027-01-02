//! Task 28: the bootloader stage against a scripted runner and a pretend
//! firmware. The real programs (grub-install, efibootmgr on OVMF) run in
//! `os/docker/install-tests/t_boot.sh`.

use pikko_install::boot::efi::{self, BootState};
use pikko_install::boot::grub::{self, MenuParams};
use pikko_install::boot::{split_partition, verify_boot};
use pikko_install::*;
use pikko_os_core::Runner;
use std::cell::RefCell;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::rc::Rc;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pikko-boot-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A pretend firmware that keeps entries the way efibootmgr shows them.
#[derive(Default)]
struct Fw {
    entries: Vec<(u16, String, String)>,
    order: Vec<u16>,
    next: Option<u16>,
    /// Make `--create` append to the order instead of prepending.
    append_on_create: bool,
    /// A broken firmware that forgets entry 0000 when we create ours.
    drops_old_on_create: bool,
    /// The partition GUID `sfdisk -J` reports for every partition of the target disk
    /// (#623; `None` is "BBBB", which our entries' "bbbb" matches without regard to case).
    esp_partuuid: Option<&'static str>,
    /// `sfdisk -J` fails, so the ESP's partition GUID cannot be read.
    partuuid_unreadable: bool,
}

impl Fw {
    /// Partition 1's GUID; partition 2 always has another one ("CCCC"), so a test sees which
    /// partition's GUID was read.
    fn partuuid(&self) -> &'static str {
        self.esp_partuuid.unwrap_or("BBBB")
    }

    fn partuuid_of(&self, part: u32) -> &'static str {
        if part == 2 { "CCCC" } else { self.partuuid() }
    }

    fn with_windows() -> Fw {
        Fw {
            entries: vec![
                (0, "UiApp".into(), "FvVol(7cb8bdc9)/FvFile(462caa21)".into()),
                (
                    1,
                    "Windows Boot Manager".into(),
                    "HD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)WINDOWS".into(),
                ),
                (2, "UEFI Misc Device".into(), "PciRoot(0x0)/Pci(0x3,0x0)".into()),
            ],
            order: vec![1, 0, 2],
            ..Fw::default()
        }
    }

    fn render(&self) -> String {
        let mut s = String::from("BootCurrent: 0001\nTimeout: 0 seconds\n");
        if let Some(n) = self.next {
            s.push_str(&format!("BootNext: {n:04X}\n"));
        }
        s.push_str(&format!(
            "BootOrder: {}\n",
            self.order
                .iter()
                .map(|n| format!("{n:04X}"))
                .collect::<Vec<_>>()
                .join(",")
        ));
        for (n, l, d) in &self.entries {
            s.push_str(&format!("Boot{n:04X}* {l}\t{d}\n"));
        }
        s
    }
}

type Handler = Box<dyn Fn(&[&str]) -> Option<(i32, String)>>;

struct World {
    calls: RefCell<Vec<Vec<String>>>,
    fw: RefCell<Fw>,
    /// Answers for programs other than efibootmgr, tried first.
    extra: Handler,
}

#[derive(Clone)]
struct H(Rc<World>);

fn world(fw: Fw, extra: impl Fn(&[&str]) -> Option<(i32, String)> + 'static) -> H {
    H(Rc::new(World {
        calls: RefCell::default(),
        fw: RefCell::new(fw),
        extra: Box::new(extra),
    }))
}

impl H {
    fn calls(&self) -> Vec<Vec<String>> {
        self.0.calls.borrow().clone()
    }
    fn called(&self, prog: &str) -> Vec<Vec<String>> {
        self.calls().into_iter().filter(|c| c[0] == prog).collect()
    }
    fn efi(&self, argv: &[&str]) -> (i32, String) {
        let mut fw = self.0.fw.borrow_mut();
        match argv {
            ["efibootmgr", "-v"] | ["efibootmgr"] => (0, fw.render()),
            [
                "efibootmgr",
                "--create",
                "--disk",
                _,
                "--part",
                part,
                "--label",
                label,
                "--loader",
                loader,
            ] => {
                let n = (0..=0xFFFFu16)
                    .find(|n| !fw.entries.iter().any(|e| e.0 == *n))
                    .unwrap();
                let guid = fw.partuuid_of(part.parse().unwrap()).to_ascii_lowercase();
                fw.entries.push((
                    n,
                    label.to_string(),
                    format!("HD({part},GPT,{guid},0x800,0x32000)/File({loader})"),
                ));
                if fw.append_on_create {
                    fw.order.push(n);
                } else {
                    fw.order.insert(0, n);
                }
                if fw.drops_old_on_create {
                    fw.entries.retain(|e| e.0 != 0);
                    fw.order.retain(|o| *o != 0);
                }
                (0, fw.render())
            }
            ["efibootmgr", "--bootorder", list] => {
                fw.order = list
                    .split(',')
                    .map(|h| u16::from_str_radix(h, 16).unwrap())
                    .collect();
                (0, fw.render())
            }
            other => (2, format!("unexpected efibootmgr call {other:?}")),
        }
    }
    /// `sfdisk -J <disk>`: a GPT with partitions 1 and 2, each with its own GUID; nodes are
    /// `<disk>p<n>` when the disk name ends in a digit (nvme, mmcblk), as the kernel names them.
    fn sfdisk(&self, disk: &str) -> (i32, String) {
        let fw = self.0.fw.borrow();
        if fw.partuuid_unreadable {
            return (1, format!("sfdisk: cannot open {disk}: No such device"));
        }
        let (g1, g2) = (fw.partuuid_of(1), fw.partuuid_of(2));
        let p = if disk.ends_with(|c: char| c.is_ascii_digit()) {
            "p"
        } else {
            ""
        };
        (
            0,
            format!(
                r#"{{"partitiontable":{{"label":"gpt","device":"{disk}","partitions":[{{"node":"{disk}{p}1","start":2048,"size":204800,"type":"C12A7328-F81F-11D2-BA4B-00A0C93EC93B","uuid":"{g1}"}},{{"node":"{disk}{p}2","start":206848,"size":204800,"type":"0FC63DAF-8483-4772-8E79-3D69D8477DE4","uuid":"{g2}"}}]}}}}"#
            ),
        )
    }

    fn out(&self, argv: &[&str]) -> Output {
        self.0
            .calls
            .borrow_mut()
            .push(argv.iter().map(|s| s.to_string()).collect());
        let (code, text) = match (self.0.extra)(argv) {
            Some(a) => a,
            None if argv[0] == "efibootmgr" => self.efi(argv),
            None if argv[..2] == ["sfdisk", "-J"] => self.sfdisk(argv[2]),
            None => (0, String::new()),
        };
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: text.clone().into_bytes(),
            stderr: if code == 0 { vec![] } else { text.into_bytes() },
        }
    }
}

impl Runner for H {
    fn run(&self, argv: &[&str]) -> io::Result<Output> {
        Ok(self.out(argv))
    }
}

const SAMPLE: &str = "BootCurrent: 0001\nTimeout: 0 seconds\nBootNext: 0001\nBootOrder: 0001,0000,0002\n\
Boot0000* UiApp\tFvVol(7cb8bdc9)/FvFile(462caa21)\n\
Boot0001* Windows Boot Manager\tHD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)WINDOWS\n\
Boot0002  Inactive thing\tPciRoot(0x0)\n";

// ---- efibootmgr output

#[test]
fn efibootmgr_output_is_parsed() {
    let s = efi::parse(SAMPLE);
    assert_eq!(s.current, Some(1));
    assert_eq!(s.next, Some(1));
    assert_eq!(s.order, vec![1, 0, 2]);
    assert_eq!(s.entries.len(), 3);
    assert_eq!(s.windows().map(|e| e.num), Some(1));
    assert!(s.entries[0].active && !s.entries[2].active);
    assert_eq!(s.entries[2].label, "Inactive thing");
    // A Windows entry is recognised by its loader path even when relabelled.
    let relabelled = efi::parse(
        "BootOrder: 0003\nBoot0003* My PC\tHD(2,GPT,x)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)\n",
    );
    assert_eq!(relabelled.windows().map(|e| e.num), Some(3));
}

#[test]
fn partition_nodes_split_into_drive_and_number() {
    assert_eq!(split_partition("/dev/sda1"), Some(("/dev/sda".into(), 1)));
    assert_eq!(
        split_partition("/dev/nvme0n1p12"),
        Some(("/dev/nvme0n1".into(), 12))
    );
    assert_eq!(
        split_partition("/dev/loop5p1"),
        Some(("/dev/loop5".into(), 1))
    );
    assert_eq!(split_partition("/dev/vda2"), Some(("/dev/vda".into(), 2)));
    assert_eq!(split_partition("/dev/sda"), None);
}

// ---- the firmware entry: only additions

#[test]
fn windows_boot_manager_never_removed_by_register() {
    let h = world(Fw::with_windows(), |_| None);
    let (before, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    for e in &before.entries {
        assert_eq!(after.entry(e.num), Some(e), "entry {:04X} changed", e.num);
    }
    assert_eq!(after.entries.len(), before.entries.len() + 1);
    assert_eq!(after.windows(), before.windows());
    assert_eq!(after.order.first(), after.pikko().map(|e| e.num).as_ref());
    // Old entries keep their order behind ours.
    assert_eq!(&after.order[1..], &before.order[..]);
    // No argv anywhere can delete, rename or edit an entry.
    for c in h.called("efibootmgr") {
        let joined = c.join(" ");
        for bad in [
            "-B",
            "--delete-bootnum",
            "-b ",
            "--bootnum",
            "--delete",
            "--active",
            "--inactive",
            "--bootnext",
        ] {
            assert!(!joined.contains(bad), "{joined}");
        }
        let only_create_names =
            c.iter().any(|a| a == "--label") == c.iter().any(|a| a == "--create");
        assert!(
            only_create_names,
            "a label is only given to --create: {joined}"
        );
    }
}

#[test]
fn our_entry_is_put_first_even_if_the_firmware_appends() {
    let fw = Fw {
        append_on_create: true,
        ..Fw::with_windows()
    };
    let h = world(fw, |_| None);
    let (before, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    assert_eq!(after.order.first(), after.pikko().map(|e| e.num).as_ref());
    assert_eq!(&after.order[1..], &before.order[..], "old order kept");
    let orders = h
        .called("efibootmgr")
        .into_iter()
        .filter(|c| c.iter().any(|a| a == "--bootorder"))
        .count();
    assert_eq!(orders, 1);
}

#[test]
fn register_twice_adds_no_second_entry() {
    let h = world(Fw::with_windows(), |_| None);
    efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    let creates = |h: &H| {
        h.called("efibootmgr")
            .iter()
            .filter(|c| c.iter().any(|a| a == "--create"))
            .count()
    };
    assert_eq!(creates(&h), 1);
    let (_, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    assert_eq!(creates(&h), 1, "the resumed run found our entry");
    assert_eq!(
        after
            .entries
            .iter()
            .filter(|e| e.label == efi::PIKKO_LABEL)
            .count(),
        1
    );
}

#[test]
fn the_firmware_entry_is_called_plutos_os() {
    assert_eq!(efi::PIKKO_LABEL, "Plutos OS");
    let h = world(Fw::with_windows(), |_| None);
    let (before, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    let added: Vec<&str> = after
        .entries
        .iter()
        .filter(|e| !before.entries.contains(e))
        .map(|e| e.label.as_str())
        .collect();
    assert_eq!(added, ["Plutos OS"]);
    assert_eq!(after.pikko().map(|e| e.label.as_str()), Some("Plutos OS"));
}

#[test]
fn an_entry_from_before_the_rename_is_still_ours() {
    // A machine installed when the entry was called "Pikko OS": a second run (or a resumed
    // install) must find it, not add a second entry.
    let mut fw = Fw::with_windows();
    fw.entries.push((
        4,
        "Pikko OS".into(),
        "HD(1,GPT,bbbb,0x800,0x32000)/File(\\EFI\\pikko\\shimx64.efi)".into(),
    ));
    fw.order.insert(0, 4);
    let h = world(fw, |_| None);
    let (before, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    assert_eq!(before.pikko().map(|e| e.num), Some(4));
    let creates = h
        .called("efibootmgr")
        .iter()
        .filter(|c| c.iter().any(|a| a == "--create"))
        .count();
    assert_eq!(creates, 0, "no second entry");
    assert_eq!(after.entries.len(), before.entries.len());
    assert_eq!(after.order.first(), Some(&4), "the old entry stays first");
    // It is never renamed: the installer does not edit entries.
    assert_eq!(after.entry(4).unwrap().label, "Pikko OS");
}

#[test]
fn another_label_on_our_loader_is_not_ours() {
    let st = efi::parse(
        "BootOrder: 0004\nBoot0004* ubuntu\tHD(1,GPT,b,0x800,0x32000)/File(\\EFI\\pikko\\shimx64.efi)\n",
    );
    assert_eq!(st.pikko(), None);
    let old = efi::parse(
        "BootOrder: 0004\nBoot0004* Pikko OS\tHD(1,GPT,b,0x800,0x32000)/File(\\EFI\\ubuntu\\shimx64.efi)\n",
    );
    assert_eq!(old.pikko(), None, "the old name on another loader");
}

#[test]
fn a_firmware_that_loses_an_old_entry_stops_the_install() {
    let fw = Fw {
        drops_old_on_create: true,
        ..Fw::with_windows()
    };
    let h = world(fw, |_| None);
    let e = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap_err();
    assert!(e.contains("gone"), "{e}");
}

#[test]
fn only_additions_check_catches_edits_and_reordering() {
    let before = efi::parse(SAMPLE);
    let mut renamed = before.clone();
    renamed.entries[1].label = "Something".into();
    assert!(efi::check_only_additions(&before, &renamed, 1, "BBBB").is_err());
    let mut swapped = before.clone();
    swapped.order = vec![0, 1, 2];
    assert!(efi::check_only_additions(&before, &swapped, 1, "BBBB").is_err());
    let mut added = before.clone();
    added.entries.push(efi::BootEntry {
        num: 9,
        active: true,
        label: "x".into(),
        detail: String::new(),
    });
    added.order.insert(0, 9);
    assert!(efi::check_only_additions(&before, &added, 1, "BBBB").is_ok());
}

// ---- #623: installing again when our entry is no longer first

/// The Windows machine with our entry from an earlier install (Boot0003) that is no longer first
/// in the boot order: Windows put itself back in front.
fn installed_before_then_windows_first() -> Fw {
    let mut fw = Fw::with_windows();
    fw.entries.push((
        3,
        efi::PIKKO_LABEL.into(),
        format!("HD(1,GPT,bbbb,0x800,0x32000)/File({})", efi::PIKKO_LOADER),
    ));
    fw.order = vec![1, 0, 3, 2];
    fw
}

fn bootorder_calls(h: &H) -> usize {
    h.called("efibootmgr")
        .iter()
        .filter(|c| c.iter().any(|a| a == "--bootorder"))
        .count()
}

#[test]
fn installing_again_moves_our_entry_back_to_first_and_goes_on() {
    let h = world(installed_before_then_windows_first(), |_| None);
    let (_, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    assert_eq!(
        after.order,
        [3, 1, 0, 2],
        "ours first, the others as they were"
    );
    assert!(
        !h.called("efibootmgr")
            .iter()
            .any(|c| c.iter().any(|a| a == "--create")),
        "no second entry"
    );
    assert_eq!(bootorder_calls(&h), 1);
}

#[test]
fn installing_again_with_our_entry_already_first_changes_nothing() {
    let mut fw = installed_before_then_windows_first();
    fw.order = vec![3, 1, 0, 2];
    let h = world(fw, |_| None);
    let (before, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    assert_eq!(after, before);
    assert_eq!(bootorder_calls(&h), 0, "the boot order is not written");
}

#[test]
fn only_our_own_entry_may_move_and_only_to_the_front() {
    let before = efi::parse(&installed_before_then_windows_first().render());
    let ours = before.pikko().map(|e| e.num);
    assert_eq!(ours, Some(3));
    let with_order = |order: &[u16]| {
        let mut s = before.clone();
        s.order = order.to_vec();
        s
    };
    // ours to the front, the others in their old order
    assert!(efi::check_only_additions(&before, &with_order(&[3, 1, 0, 2]), 1, "BBBB").is_ok());
    // ours to the front, but two others swapped
    assert!(efi::check_only_additions(&before, &with_order(&[3, 0, 1, 2]), 1, "BBBB").is_err());
    // ours to the front, and another entry left the boot order
    assert!(efi::check_only_additions(&before, &with_order(&[3, 1, 2]), 1, "BBBB").is_err());
    // ours moved, but not to the front
    assert!(efi::check_only_additions(&before, &with_order(&[1, 3, 0, 2]), 1, "BBBB").is_err());
    // another entry moved to the front instead of ours
    assert!(efi::check_only_additions(&before, &with_order(&[2, 1, 0, 3]), 1, "BBBB").is_err());
    // ours to the front, and another entry is gone from the firmware
    let mut lost = with_order(&[3, 1, 2]);
    lost.entries.retain(|e| e.num != 0);
    assert!(efi::check_only_additions(&before, &lost, 1, "BBBB").is_err());
}

#[test]
fn a_look_alike_entry_is_not_ours_and_may_not_move() {
    // Our label, but not our shim: someone else's entry. It is never treated as ours, so moving
    // it is still a change to another entry.
    let mut fw = Fw::with_windows();
    fw.entries.push((
        5,
        efi::PIKKO_LABEL.into(),
        "HD(1,GPT,cccc,0x800,0x32000)/File(\\EFI\\other\\grubx64.efi)".into(),
    ));
    fw.order = vec![1, 0, 5, 2];
    let before = efi::parse(&fw.render());
    assert!(before.pikko().is_none());
    let mut moved = before.clone();
    moved.order = vec![5, 1, 0, 2];
    assert!(efi::check_only_additions(&before, &moved, 1, "BBBB").is_err());
    // registering adds our own entry first and leaves the look-alike where it was
    let h = world(fw, |_| None);
    let (_, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    let ours = after.pikko().unwrap().num;
    assert_ne!(ours, 5);
    assert_eq!(after.order, [ours, 1, 0, 5, 2]);
}

/// Our entry from an install whose ESP is gone: a Replace install writes a new partition table,
/// so the new ESP has a new partition GUID and the old entry points at nothing.
fn dead_entry() -> (u16, String, String) {
    (
        3,
        efi::PIKKO_LABEL.into(),
        format!(
            "HD(1,GPT,dead-old-partition,0x800,0x32000)/File({})",
            efi::PIKKO_LOADER
        ),
    )
}

#[test]
fn an_entry_of_ours_for_a_partition_that_is_gone_is_left_alone_and_a_new_one_made() {
    let mut fw = Fw::with_windows();
    fw.entries.push(dead_entry());
    fw.order = vec![1, 0, 3, 2];
    let h = world(fw, |_| None);
    let (before, after) = efi::register(&h, "/dev/sdb", 1, efi::PIKKO_LOADER).unwrap();
    let creates = h
        .called("efibootmgr")
        .iter()
        .filter(|c| c.iter().any(|a| a == "--create"))
        .count();
    assert_eq!(creates, 1, "an entry for the new ESP is made");
    let new = after.pikko_on(1, "BBBB").unwrap().num;
    assert_ne!(new, 3);
    assert_eq!(
        after.order,
        [new, 1, 0, 3, 2],
        "the dead entry stays where it was"
    );
    assert_eq!(
        after.entry(3),
        before.entry(3),
        "and is never edited or deleted"
    );
}

#[test]
fn with_two_entries_of_ours_the_one_on_this_esp_is_used() {
    let mut fw = Fw::with_windows();
    fw.entries.push(dead_entry());
    fw.entries.push((
        7,
        efi::PIKKO_LABEL.into(),
        format!("HD(1,GPT,bbbb,0x800,0x32000)/File({})", efi::PIKKO_LOADER),
    ));
    fw.order = vec![1, 7, 0, 3, 2];
    let h = world(fw, |_| None);
    let (_, after) = efi::register(&h, "/dev/sda", 1, efi::PIKKO_LOADER).unwrap();
    assert!(
        !h.called("efibootmgr")
            .iter()
            .any(|c| c.iter().any(|a| a == "--create"))
    );
    assert_eq!(
        after.order,
        [7, 1, 0, 3, 2],
        "the live entry, numbered higher, goes first"
    );
}

#[test]
fn an_esp_whose_partition_id_cannot_be_read_stops_before_the_firmware_is_touched() {
    for fw in [
        Fw {
            partuuid_unreadable: true,
            ..installed_before_then_windows_first()
        },
        // the disk is read, but it has no partition with that number
        Fw::with_windows(),
    ] {
        let h = world(fw, |_| None);
        let part = if h.0.fw.borrow().partuuid_unreadable {
            1
        } else {
            9
        };
        let e = efi::register(&h, "/dev/sda", part, efi::PIKKO_LOADER).unwrap_err();
        assert!(e.contains("could not be read"), "{e}");
        let writes = h
            .called("efibootmgr")
            .iter()
            .filter(|c| c.len() > 2 || c.get(1).is_some_and(|a| a != "-v"))
            .count();
        assert_eq!(
            writes,
            0,
            "no entry made and no order written: {:?}",
            h.calls()
        );
    }
}

#[test]
fn an_entry_added_ahead_of_ours_is_fine_when_ours_did_not_move() {
    let before = efi::parse(&installed_before_then_windows_first().render());
    let mut after = before.clone();
    after.entries.push(efi::BootEntry {
        num: 9,
        active: true,
        label: "x".into(),
        detail: String::new(),
    });
    after.order = vec![1, 9, 0, 3, 2];
    assert!(efi::check_only_additions(&before, &after, 1, "BBBB").is_ok());
}

#[test]
fn a_dead_entry_of_ours_may_not_be_moved() {
    let mut fw = Fw::with_windows();
    fw.entries.push(dead_entry());
    fw.order = vec![1, 0, 3, 2];
    let before = efi::parse(&fw.render());
    let mut moved = before.clone();
    moved.order = vec![3, 1, 0, 2];
    assert!(efi::check_only_additions(&before, &moved, 1, "BBBB").is_err());
}

// ---- the menu

fn params() -> MenuParams {
    MenuParams {
        boot_uuid: "1111-boot".into(),
        root_uuid: "2222-root".into(),
        boot_separate: true,
        btrfs_root: true,
        extra_cmdline: String::new(),
        windows_esp_uuid: Some("AAAA-BBBB".into()),
    }
}

#[test]
fn menu_lists_pikko_windows_recovery() {
    let c = grub::grub_cfg(&params());
    assert!(c.contains("menuentry \"Plutos OS\" --id pikko"));
    assert!(c.contains("menuentry \"Windows\" --id windows"));
    assert!(c.contains("chainloader /EFI/Microsoft/Boot/bootmgfw.efi"));
    assert!(
        c.contains("--fs-uuid --set=root AAAA-BBBB"),
        "Windows is found by the ESP's UUID"
    );
    assert!(c.contains("menuentry \"Plutos recovery\" --id recovery"));
    assert!(c.contains("systemd.unit=pikko-recovery.target"));
    assert!(
        c.contains("--id fallback"),
        "the previous-version entry exists (shown only when an update left one)"
    );
    assert!(c.contains("if [ -n \"$prev_good_root\" ]"));
    assert!(!c.contains("os-prober") && !c.contains("update-grub"));
    // Spike C's try-once logic and next_entry handling are in.
    assert!(c.contains("set fell_back=$next_root"));
    assert!(c.contains("save_env -f $envfile next_entry"));
    assert!(
        c.contains("set pk_flags=\"rootflags=subvol=@\""),
        "root @ flags: {c}"
    );
    assert!(c.contains("set pk_kernel=/roots/$1/vmlinuz"));
    assert!(c.contains("set pk_initrd=/roots/$1/initrd.img"));
}

#[test]
fn no_windows_entry_when_the_esp_has_no_windows() {
    let mut p = params();
    p.windows_esp_uuid = None;
    let c = grub::grub_cfg(&p);
    assert!(!c.contains("menuentry \"Windows\""));
    assert!(!c.contains("bootmgfw"));
    assert!(c.contains("menuentry \"Plutos OS\""));
}

#[test]
fn menu_without_a_separate_boot_or_btrfs_uses_the_boot_folder_and_no_subvol() {
    let mut p = params();
    p.boot_separate = false;
    p.btrfs_root = false;
    let c = grub::grub_cfg(&p);
    assert!(c.contains("set pk_kernel=/boot/roots/$1/vmlinuz"));
    assert!(!c.contains("rootflags="));
}

#[test]
fn menu_keeps_odd_characters_out_of_the_boot_line() {
    let mut p = params();
    p.extra_cmdline = "console=ttyS0,115200 x\"; chainloader /evil".into();
    let c = grub::grub_cfg(&p);
    for l in c.lines().filter(|l| l.trim_start().starts_with("linux ")) {
        assert!(!l.contains('"') && !l.contains(';'), "{l}");
        assert!(l.contains("console=ttyS0,115200"));
    }
}

#[test]
fn esp_stub_finds_the_boot_menu() {
    let s = grub::esp_stub("1111-boot");
    assert!(s.contains("--fs-uuid --set=boot 1111-boot"));
    assert!(s.contains("configfile ($boot)/grub/grub.cfg"));
}

#[test]
fn newest_kernel_with_an_initramfs_is_chosen() {
    let d = tmp("kernels");
    for f in [
        "vmlinuz-7.0.0-9-generic",
        "initrd.img-7.0.0-9-generic",
        "vmlinuz-7.0.0-44-generic",
        "initrd.img-7.0.0-44-generic",
        "vmlinuz-7.0.0-50-generic", // no initramfs: not usable
    ] {
        std::fs::write(d.join(f), "x").unwrap();
    }
    assert_eq!(
        grub::find_kernel(&d),
        Some((
            "vmlinuz-7.0.0-44-generic".into(),
            "initrd.img-7.0.0-44-generic".into()
        ))
    );
    assert_eq!(grub::find_kernel(&tmp("empty")), None);
}

// ---- the stage

fn journal(mode: Mode) -> InstallJournal {
    InstallJournal::new(
        mode,
        OriginalFacts {
            disk_id: "d".into(),
            disk_size_mb: 1,
            ptable_dump: String::new(),
        },
        Answers {
            locale: "en_US.UTF-8".into(),
            keyboard: "us".into(),
            timezone: "UTC".into(),
            hostname: "pikko".into(),
            login: "asha".into(),
            full_name: "Asha".into(),
            picture: None,
            encrypt: false,
            drivers: false,
            testing: false,
        },
        0,
    )
}

fn beside() -> Mode {
    Mode::Beside {
        windows_node: "sda2".into(),
        linux_mb: 40960,
    }
}

/// A target folder shaped like the mounted one, with Windows' loader on the ESP.
fn target(name: &str, windows: bool) -> PathBuf {
    let t = tmp(name);
    std::fs::create_dir_all(t.join("boot/efi/EFI")).unwrap();
    if windows {
        std::fs::create_dir_all(t.join("boot/efi/EFI/Microsoft/Boot")).unwrap();
        std::fs::write(
            t.join("boot/efi/EFI/Microsoft/Boot/bootmgfw.efi"),
            "windows loader",
        )
        .unwrap();
    }
    std::fs::write(t.join("boot/vmlinuz-7.0.0-44-generic"), "k").unwrap();
    std::fs::write(t.join("boot/initrd.img-7.0.0-44-generic"), "i").unwrap();
    t
}

fn tree(dir: &Path) -> Vec<(String, String)> {
    fn walk(d: &Path, base: &Path, out: &mut Vec<(String, String)>) {
        let mut es: Vec<_> = std::fs::read_dir(d).unwrap().flatten().collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().display().to_string();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push((rel, std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    let mut v = vec![];
    walk(dir, dir, &mut v);
    v
}

/// Scripted programs for a target: findmnt, blkid, grub-install (which puts the
/// signed files on the ESP), grub-editenv (which makes the file).
fn tools(t: &Path) -> impl Fn(&[&str]) -> Option<(i32, String)> + 'static {
    let t = t.to_path_buf();
    move |argv: &[&str]| {
        let ts = t.display().to_string();
        match argv[0] {
            "findmnt" => Some((
                0,
                format!(
                    "{ts} /dev/sda5[/@] btrfs rw,subvol=/@\n{ts}/boot /dev/sda4 ext4 rw\n{ts}/boot/efi /dev/sda1 vfat rw\n"
                ),
            )),
            "blkid" => {
                let dev = argv[argv.len() - 1];
                Some((0, format!("uuid-of-{}\n", dev.trim_start_matches("/dev/"))))
            }
            "grub-install" => {
                let d = t.join("boot/efi/EFI/pikko");
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("shimx64.efi"), "shim").unwrap();
                std::fs::write(d.join("grubx64.efi"), "grub").unwrap();
                std::fs::write(d.join("grub.cfg"), "stub from grub-install").unwrap();
                None
            }
            "grub-editenv" => {
                if argv.contains(&"create") {
                    std::fs::create_dir_all(t.join("boot/grub")).unwrap();
                    std::fs::write(argv[1], "# GRUB Environment Block\n").unwrap();
                }
                None
            }
            _ => None,
        }
    }
}

fn engine(h: &H, dir: &Path, stage: Bootloader) -> Engine {
    Engine::new(
        vec![Box::new(stage)],
        Box::new(h.clone()),
        dir.join("EFI/pikko-install/journal.json"),
    )
}

#[test]
fn stage_installs_menu_and_entry_and_leaves_windows_alone() {
    let t = target("stage", true);
    let ms_before = tree(&t.join("boot/efi/EFI/Microsoft"));
    let h = world(Fw::with_windows(), tools(&t));
    let mut j = journal(beside());
    let mut e = engine(&h, &t, Bootloader::new(t.clone()));
    e.run(&mut j, &|_| {}).unwrap();
    assert!(j.done.contains(&StageId::Bootloader));

    // The files: the real grub-install form, never removable, never touching NVRAM itself.
    let gi = &h.called("grub-install")[0];
    assert!(gi.iter().any(|a| a == "--target=x86_64-efi"));
    assert!(gi.iter().any(|a| a == "--no-nvram"));
    assert!(gi.iter().any(|a| a == "--uefi-secure-boot"));
    assert!(!gi.iter().any(|a| a.contains("removable")));
    // No os-prober, no update-grub, no chroot.
    for prog in ["os-prober", "update-grub", "grub-mkconfig", "chroot"] {
        assert!(h.called(prog).is_empty(), "{prog} must not run");
    }
    // The menu and the stub.
    let cfg = std::fs::read_to_string(t.join("boot/grub/grub.cfg")).unwrap();
    assert!(
        cfg.contains("Plutos OS") && cfg.contains("Windows") && cfg.contains("Plutos recovery")
    );
    assert!(cfg.contains("root=UUID=uuid-of-sda5"));
    assert!(cfg.contains("--fs-uuid --set=root uuid-of-sda1"));
    let stub = std::fs::read_to_string(t.join("boot/efi/EFI/pikko/grub.cfg")).unwrap();
    assert!(
        stub.contains("uuid-of-sda4"),
        "the ESP stub points at /boot: {stub}"
    );
    // Windows' own folder is byte-identical.
    assert_eq!(tree(&t.join("boot/efi/EFI/Microsoft")), ms_before);
    // The firmware: ours first, everything else kept.
    let st = efi::parse(&h.0.fw.borrow().render());
    assert_eq!(st.order.first(), st.pikko().map(|e| e.num).as_ref());
    assert!(st.windows().is_some());
    // The ESP was asked about by drive and number.
    let create = h
        .called("efibootmgr")
        .into_iter()
        .find(|c| c.iter().any(|a| a == "--create"))
        .unwrap();
    let at = |k: &str| {
        create
            .iter()
            .position(|a| a == k)
            .map(|i| create[i + 1].clone())
    };
    assert_eq!(at("--disk").as_deref(), Some("/dev/sda"));
    assert_eq!(at("--part").as_deref(), Some("1"));
}

#[test]
fn resume_after_the_files_unit_does_not_run_grub_install_again() {
    let t = target("resume", true);
    let h = world(Fw::with_windows(), tools(&t));
    let mut j = journal(beside());
    j.current = Some((StageId::Bootloader, 1));
    let mut e = engine(&h, &t, Bootloader::new(t.clone()));
    // Unit 1 happened on the earlier run.
    tools(&t)(&["grub-install"]);
    e.run(&mut j, &|_| {}).unwrap();
    assert!(h.called("grub-install").is_empty());
    assert!(t.join("boot/grub/grub.cfg").exists());
}

#[test]
fn stage_without_windows_on_the_esp_writes_no_windows_entry() {
    let t = target("nowin", false);
    let fw = Fw {
        order: vec![0],
        entries: vec![(0, "UiApp".into(), "x".into())],
        ..Fw::default()
    };
    let h = world(fw, tools(&t));
    let mut j = journal(Mode::Advanced);
    engine(&h, &t, Bootloader::new(t.clone()))
        .run(&mut j, &|_| {})
        .unwrap();
    let cfg = std::fs::read_to_string(t.join("boot/grub/grub.cfg")).unwrap();
    assert!(!cfg.contains("menuentry \"Windows\""));
}

#[test]
fn beside_stops_if_windows_loader_vanished_from_the_esp() {
    let t = target("vanish", true);
    let h = world(Fw::with_windows(), {
        let inner = tools(&t);
        let t2 = t.clone();
        move |a: &[&str]| {
            // A broken grub-install that wipes Windows' folder.
            if a[0] == "grub-install" {
                std::fs::remove_dir_all(t2.join("boot/efi/EFI/Microsoft")).unwrap();
            }
            inner(a)
        }
    });
    let mut j = journal(beside());
    let r = engine(&h, &t, Bootloader::new(t.clone())).run(&mut j, &|_| {});
    assert!(matches!(r, Err(StageError::Failed(_))), "{r:?}");
}

#[test]
fn a_failed_grub_install_stops_before_the_firmware_is_touched() {
    let t = target("gifail", true);
    let h = world(Fw::with_windows(), |a: &[&str]| {
        (a[0] == "grub-install").then(|| (1, "no".to_string()))
    });
    let mut j = journal(beside());
    let r = engine(&h, &t, Bootloader::new(t.clone())).run(&mut j, &|_| {});
    assert!(matches!(r, Err(StageError::Failed(_))));
    assert!(h.called("efibootmgr").is_empty());
}

// ---- verify-boot

#[test]
fn verify_boot_needs_the_loader_and_the_firmware_entry() {
    let t = target("verify", true);
    let esp = t.join("boot/efi");
    let h = world(Fw::with_windows(), |_| None);
    verify_boot(&esp, &h).unwrap();
    // Loader gone.
    std::fs::remove_file(esp.join("EFI/Microsoft/Boot/bootmgfw.efi")).unwrap();
    assert!(verify_boot(&esp, &h).unwrap_err().contains("boot file"));
    // Loader back (any case), firmware entry gone.
    std::fs::create_dir_all(esp.join("EFI/MICROSOFT/BOOT")).unwrap_or(());
    std::fs::write(esp.join("EFI/Microsoft/Boot/BOOTMGFW.EFI"), "x").unwrap();
    let gone = world(
        Fw {
            order: vec![0],
            entries: vec![(0, "UiApp".into(), "x".into())],
            ..Fw::default()
        },
        |_| None,
    );
    assert!(
        verify_boot(&esp, &gone)
            .unwrap_err()
            .contains("Windows Boot Manager")
    );
}

#[test]
fn state_type_is_plain_data() {
    let s: BootState = efi::parse("");
    assert!(s.entries.is_empty() && s.order.is_empty());
}

// ---- what was on the ESP stays

#[test]
fn files_unit_puts_back_a_changed_fallback_file_and_stops_on_a_changed_windows_file() {
    // grub-install overwrites a fallback loader that was already there: put back.
    let t = target("guard", true);
    let fb = t.join("boot/efi/EFI/BOOT");
    std::fs::create_dir_all(&fb).unwrap();
    std::fs::write(fb.join("BOOTX64.EFI"), "someone else's loader").unwrap();
    let inner = tools(&t);
    let t2 = t.clone();
    let h = world(Fw::with_windows(), move |a: &[&str]| {
        if a[0] == "grub-install" {
            let d = t2.join("boot/efi/EFI/BOOT");
            std::fs::write(d.join("BOOTX64.EFI"), "pikko shim").unwrap();
            std::fs::write(d.join("fbx64.efi"), "new file is fine").unwrap();
        }
        inner(a)
    });
    Bootloader::new(t.clone()).install_files(&h).unwrap();
    assert_eq!(
        std::fs::read_to_string(fb.join("BOOTX64.EFI")).unwrap(),
        "someone else's loader"
    );
    assert!(fb.join("fbx64.efi").exists(), "additions are allowed");

    // A change to Windows' own file is not repairable by us: stop.
    let t = target("guard2", true);
    let inner = tools(&t);
    let t2 = t.clone();
    let h = world(Fw::with_windows(), move |a: &[&str]| {
        if a[0] == "grub-install" {
            std::fs::write(
                t2.join("boot/efi/EFI/Microsoft/Boot/bootmgfw.efi"),
                "changed",
            )
            .unwrap();
        }
        inner(a)
    });
    let e = Bootloader::new(t).install_files(&h).unwrap_err();
    assert!(matches!(e, StageError::Failed(m) if m.contains("bootmgfw.efi")));
}

#[test]
fn good_root_is_set_only_when_the_environment_has_none() {
    let t = target("env", true);
    let inner = tools(&t);
    let t2 = t.clone();
    let h = world(Fw::with_windows(), move |a: &[&str]| {
        if a[0] == "grub-install" {
            std::fs::create_dir_all(t2.join("boot/grub")).unwrap();
            std::fs::write(t2.join("boot/grub/grubenv"), "# GRUB Environment Block\n").unwrap();
        }
        if a[0] == "grub-editenv" && a.contains(&"list") {
            return Some((0, "good_root=A\n".into()));
        }
        inner(a)
    });
    let b = Bootloader::new(t.clone());
    b.install_files(&h).unwrap();
    b.write_menu(&h).unwrap();
    assert!(
        !h.called("grub-editenv")
            .iter()
            .any(|c| c.contains(&"set".to_string())),
        "an existing good_root is kept"
    );
}

#[test]
fn root_kernel_folder_has_the_files_and_links_snapup_expects() {
    let d = tmp("rootkernel");
    for f in [
        "vmlinuz-7.0.0-44-generic",
        "initrd.img-7.0.0-44-generic",
        "config-7.0.0-44-generic",
    ] {
        std::fs::write(d.join(f), "x").unwrap();
    }
    let (k, i) = ("vmlinuz-7.0.0-44-generic", "initrd.img-7.0.0-44-generic");
    grub::install_root_kernel(&d, k, i).unwrap();
    grub::install_root_kernel(&d, k, i).unwrap(); // a resumed run is fine
    let r = d.join("roots/@");
    assert!(r.join(k).is_file() && r.join(i).is_file());
    assert!(r.join("config-7.0.0-44-generic").is_file());
    assert_eq!(
        std::fs::read_link(r.join("vmlinuz")).unwrap().to_str(),
        Some(k)
    );
    assert_eq!(
        std::fs::read_link(r.join("initrd.img")).unwrap().to_str(),
        Some(i)
    );
}

fn creates(h: &H) -> Vec<Vec<String>> {
    h.called("efibootmgr")
        .into_iter()
        .filter(|c| c.iter().any(|a| a == "--create"))
        .collect()
}

#[test]
fn an_esp_on_partition_two_is_matched_by_partition_two_s_id() {
    // Ours on partition 1 (GUID bbbb) is not the ESP when the ESP is partition 2 (GUID cccc).
    let fw = installed_before_then_windows_first();
    let h = world(fw, |_| None);
    let (_, after) = efi::register(&h, "/dev/sda", 2, efi::PIKKO_LOADER).unwrap();
    assert_eq!(creates(&h).len(), 1, "a new entry for partition 2");
    let new = after.pikko_on(2, "CCCC").unwrap();
    assert!(new.detail.starts_with("HD(2,GPT,cccc,"), "{}", new.detail);
    assert_eq!(after.order, [new.num, 1, 0, 3, 2]);
}

#[test]
fn an_nvme_esp_is_matched_by_its_p1_node() {
    let fw = installed_before_then_windows_first();
    let h = world(fw, |_| None);
    let (_, after) = efi::register(&h, "/dev/nvme0n1", 1, efi::PIKKO_LOADER).unwrap();
    assert!(creates(&h).is_empty(), "our entry on nvme0n1p1 is found");
    assert_eq!(after.order, [3, 1, 0, 2]);
}

#[test]
fn the_partition_id_counts_only_inside_the_hd_node_for_the_esp_s_partition() {
    let st = |detail: &str| {
        efi::parse(&format!(
            "BootOrder: 0003\nBoot0003* {}\t{detail}\n",
            efi::PIKKO_LABEL
        ))
    };
    // The ESP's GUID inside the file path is not the partition the entry is on.
    let in_path =
        st("HD(1,GPT,dead,0x800,0x32000)/File(\\EFI\\gpt,bbbb,x\\..\\EFI\\pikko\\shimx64.efi)");
    assert_eq!(in_path.pikko_on(1, "BBBB"), None);
    let hd_in_path =
        st("HD(1,GPT,dead,0x800,0x32000)/File(/HD(1,GPT,bbbb,0x1)/../EFI/pikko/shimx64.efi)");
    assert_eq!(
        hd_in_path.pikko_on(1, "BBBB"),
        None,
        "an HD( inside the file path"
    );
    // The right GUID on another partition number is not this ESP either.
    let other_part = st("HD(2,GPT,bbbb,0x800,0x32000)/File(\\EFI\\pikko\\shimx64.efi)");
    assert_eq!(other_part.pikko_on(1, "BBBB"), None);
    let ours = st("hd(1,gpt,BBBB,0x800,0x32000)/File(\\EFI\\pikko\\shimx64.efi)");
    assert_eq!(ours.pikko_on(1, "bbbb").map(|e| e.num), Some(3));
}
