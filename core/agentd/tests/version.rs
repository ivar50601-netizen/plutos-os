//! `agentd --version` is the first thing we ask for in a bug report.

#[test]
fn version_flag_prints_the_crate_version_without_starting_the_daemon() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("agentd {}\n", env!("CARGO_PKG_VERSION"))
    );
}
