mod common;
use common::{Fake, part};
use pikko_hwcheck::{Fix, Part, Verdict, check, check_with_sleep, tools};

#[test]
fn sleep_runs_only_on_request() {
    let s = Fake::laptop().cmd(tools::RTCWAKE, "");
    let r = check(&s);
    assert!(
        part(&r, Part::SleepWake)
            .words
            .contains("only when you ask")
    );
    let r = check_with_sleep(&s);
    assert_eq!(part(&r, Part::SleepWake).verdict, Verdict::Works);
    // No answer from rtcwake: not a pass.
    let r = check_with_sleep(&Fake::laptop());
    assert_eq!(part(&r, Part::SleepWake).verdict, Verdict::WontWorkYet);
}

#[test]
fn fingerprint_reader_matched_against_libfprint_list() {
    let supported = Fake::laptop()
        .file("/sys/bus/usb/devices/1-1/idVendor", "08ff\n")
        .file("/sys/bus/usb/devices/1-1/idProduct", "1600\n");
    assert_eq!(
        part(&check(&supported), Part::Fingerprint).verdict,
        Verdict::Works
    );
    let unsupported = Fake::laptop()
        .file("/sys/bus/usb/devices/1-1/idVendor", "08ff\n")
        .file("/sys/bus/usb/devices/1-1/idProduct", "ffff\n");
    assert_eq!(
        part(&check(&unsupported), Part::Fingerprint).verdict,
        Verdict::WontWorkYet
    );
}

#[test]
fn live_usb_stick_is_not_the_storage() {
    let only_stick = Fake::laptop().cmd(
        tools::LSBLK,
        r#"{"blockdevices":[{"name":"sda","type":"disk","size":15997075456,"rm":true,"rota":false}]}"#,
    );
    assert_eq!(
        part(&check(&only_stick), Part::Storage).verdict,
        Verdict::WontWorkYet
    );
}

/// The laptop with one inside disk of `size` (as lsblk -b writes it, a
/// number or, on older lsblk, a string of digits).
fn disk_of(size: &str) -> Fake {
    Fake::laptop().cmd(
        tools::LSBLK,
        &format!(
            r#"{{"blockdevices":[{{"name":"nvme0n1","type":"disk","size":{size},"rm":false,"rota":false}}]}}"#
        ),
    )
}

#[test]
fn lsblk_is_asked_for_bytes() {
    assert_eq!(
        tools::LSBLK,
        &["lsblk", "-J", "-b", "-o", "NAME,TYPE,SIZE,RM,ROTA"]
    );
}

#[test]
fn disk_size_reads_as_the_maker_sells_it() {
    let st = check(&Fake::laptop());
    assert_eq!(
        part(&st, Part::Storage).words,
        "512 GB disk, and it reports being healthy."
    );
    for (bytes, sold) in [
        ("256060514304", "256 GB"),
        ("480103981056", "480 GB"),
        ("500107862016", "500 GB"),
        ("1000204886016", "1 TB"),
        ("1920383410176", "1.92 TB"),
        ("2000398934016", "2 TB"),
        ("4000787030016", "4 TB"),
    ] {
        let st = check(&disk_of(bytes));
        let st = part(&st, Part::Storage);
        assert_eq!(
            st.words,
            format!("{sold} disk, and it reports being healthy."),
            "{bytes}"
        );
    }
}

#[test]
fn disk_size_from_older_lsblk_as_text_is_read_too() {
    let st = check(&disk_of(r#""512110190592""#));
    assert_eq!(
        part(&st, Part::Storage).words,
        "512 GB disk, and it reports being healthy."
    );
}

#[test]
fn disk_size_that_cannot_be_read_is_not_made_up() {
    for size in [r#""476.9G""#, "null", r#""""#] {
        let st = check(&disk_of(size));
        let st = part(&st, Part::Storage);
        assert_eq!(st.verdict, Verdict::Works, "{size}");
        assert_eq!(st.words, "A disk, and it reports being healthy.", "{size}");
    }
}

#[test]
fn failing_disk_health_is_reported() {
    let s = Fake::laptop().cmd(
        &["smartctl", "-H", "-j", "/dev/nvme0n1"],
        r#"{"smart_status":{"passed":false}}"#,
    );
    let st = check(&s);
    let st = part(&st, Part::Storage);
    assert_eq!(st.verdict, Verdict::WontWorkYet);
    assert!(st.words.to_lowercase().contains("back up"), "{}", st.words);
}

#[test]
fn disk_names_are_checked_before_use() {
    assert!(tools::smartctl("nvme0n1").is_some());
    assert!(tools::smartctl("sda; rm -rf /").is_none());
    assert!(tools::smartctl("../sda").is_none());
    assert!(tools::smartctl("").is_none());
}

#[test]
fn camera_bluetooth_sound_touchpad_missing_say_so() {
    let s = Fake::laptop()
        .file("/sys/class/video4linux", "")
        .file("/sys/class/bluetooth", "")
        .file("/proc/asound/cards", "--- no soundcards ---\n")
        .cmd(
            tools::LIBINPUT,
            "Device:  AT keyboard\nCapabilities: keyboard\n",
        );
    let r = check(&s);
    for p in [Part::Camera, Part::Bluetooth, Part::Sound, Part::Touchpad] {
        assert_eq!(part(&r, p).verdict, Verdict::WontWorkYet, "{p:?}");
        assert!(part(&r, p).words.to_lowercase().contains("no "), "{p:?}");
    }
}

#[test]
fn no_screen_connected_is_not_a_pass() {
    let s = Fake::laptop().file("/sys/class/drm/card0-eDP-1/status", "disconnected\n");
    assert_eq!(
        part(&check(&s), Part::Displays).verdict,
        Verdict::WontWorkYet
    );
}

#[test]
fn old_32_bit_processor_wont_work() {
    let s = Fake::laptop().file(
        "/proc/cpuinfo",
        "processor : 0\nmodel name : Old\nflags : fpu sse\n",
    );
    assert_eq!(part(&check(&s), Part::Cpu).verdict, Verdict::WontWorkYet);
}

#[test]
fn no_printers_found_says_so() {
    let s = Fake::laptop().cmd(tools::PRINTERS, "");
    let r = check(&s);
    let p = part(&r, Part::NetworkPrinters);
    assert!(
        p.words.to_lowercase().contains("no printers"),
        "{}",
        p.words
    );
}

#[cfg(unix)]
fn fake_tool(name: &str, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pikko-hwcheck-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

#[cfg(unix)]
#[test]
fn real_run_sleep_test_failure_is_no_answer() {
    use pikko_hwcheck::Sys;
    use pikko_hwcheck::tools::RealSys;
    // rtcwake that starts but exits nonzero (no RTC) must not look like a pass.
    let bad = fake_tool("rtcwake", "echo woke; exit 1");
    assert_eq!(RealSys.run(&[&bad]), None);
    let good = fake_tool("rtcwake", "echo woke");
    assert_eq!(RealSys.run(&[&good]).as_deref(), Some("woke\n"));
}

#[cfg(unix)]
#[test]
fn real_run_keeps_output_of_nonzero_exit_for_other_tools() {
    use pikko_hwcheck::Sys;
    use pikko_hwcheck::tools::RealSys;
    // smartctl exits nonzero (bit 3) for a failing disk but still prints JSON.
    let t = fake_tool(
        "smartctl",
        r#"echo '{"smart_status":{"passed":false}}'; exit 8"#,
    );
    assert_eq!(
        RealSys.run(&[&t]).as_deref(),
        Some("{\"smart_status\":{\"passed\":false}}\n")
    );
}

#[test]
fn bluetooth_with_no_driver_loaded_is_none_not_unknown() {
    // A computer without Bluetooth has no /sys/class/bluetooth at all.
    let s = Fake::laptop()
        .file("/sys/class/bluetooth", "")
        .file("/sys/bus/usb/devices", "usb1");
    let no_dir = Fake::none().file("/sys/bus/usb/devices", "usb1");
    for f in [s, no_dir] {
        let r = check(&f);
        assert_eq!(part(&r, Part::Bluetooth).verdict, Verdict::WontWorkYet);
        assert_eq!(part(&r, Part::Bluetooth).words, "No Bluetooth found.");
    }
}

#[test]
fn bluetooth_switched_off_is_found_and_says_how_to_turn_it_on() {
    let base = Fake::laptop()
        .file("/sys/class/rfkill", "rfkill0\nrfkill1")
        .file("/sys/class/rfkill/rfkill0/type", "wlan\n")
        .file("/sys/class/rfkill/rfkill0/soft", "0\n")
        .file("/sys/class/rfkill/rfkill0/hard", "0\n")
        .file("/sys/class/rfkill/rfkill1/type", "bluetooth\n");
    let soft = base
        .clone()
        .file("/sys/class/rfkill/rfkill1/soft", "1\n")
        .file("/sys/class/rfkill/rfkill1/hard", "0\n");
    let rs = check(&soft);
    let r = part(&rs, Part::Bluetooth);
    assert_eq!(r.verdict, Verdict::Works);
    assert!(r.words.contains("Settings"), "{}", r.words);
    let hard = base
        .clone()
        .file("/sys/class/rfkill/rfkill1/soft", "0\n")
        .file("/sys/class/rfkill/rfkill1/hard", "1\n");
    let rh = check(&hard);
    let r = part(&rh, Part::Bluetooth);
    assert_eq!(r.verdict, Verdict::Works);
    assert!(r.words.contains("airplane"), "{}", r.words);
    let on = base
        .file("/sys/class/rfkill/rfkill1/soft", "0\n")
        .file("/sys/class/rfkill/rfkill1/hard", "0\n");
    assert_eq!(part(&check(&on), Part::Bluetooth).words, "Bluetooth found.");
}

#[test]
fn a_bluetooth_chip_that_does_not_start_needs_a_fix_not_a_pass() {
    // An Intel AX201's Bluetooth half (8087:0026) with no hci0: firmware or driver missing.
    let s = Fake::laptop()
        .file("/sys/class/bluetooth", "")
        .file("/sys/bus/usb/devices", "1-14\n1-14:1.0\nusb1")
        .file("/sys/bus/usb/devices/1-14:1.0/bInterfaceClass", "e0\n")
        .file("/sys/bus/usb/devices/1-14:1.0/bInterfaceSubClass", "01\n")
        .file("/sys/bus/usb/devices/1-14:1.0/bInterfaceProtocol", "01\n");
    let rc = check(&s);
    assert_eq!(
        part(&rc, Part::Bluetooth).verdict,
        Verdict::WorksAfterFix(Fix::NewerKernel)
    );
}
