//! `pikko-snapup run`, the hourly timer's step, on a computer that wasn't installed as Plutos
//! OS (#703): it says so and finishes without failing, before it needs administrator rights or
//! takes the lock. The decision itself is tested in tests/backend.rs.
use std::process::Command;

#[test]
fn the_nightly_run_on_a_computer_not_installed_as_plutos_is_no_failure() {
    let d = tempfile::tempdir().unwrap();
    let (root, var) = (d.path().join("root"), d.path().join("var"));
    std::fs::create_dir_all(root.join("boot/grub")).unwrap();
    std::fs::create_dir_all(&var).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pikko-snapup"))
        .arg("run")
        .env("PIKKO_ROOT", &root)
        .env("PIKKO_VAR", &var)
        .env("PIKKO_CMDLINE", d.path().join("cmdline"))
        .env("PIKKO_RUN", d.path().join("run"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{:?}: {said} {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(said.trim(), pikko_snapup::backend::WORDS_NOT_HERE);
    assert!(!var.join("snapup").exists(), "no lock was made");
}
