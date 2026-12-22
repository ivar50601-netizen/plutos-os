//! `src/gen/` is generated from `proto/pap-v1.proto` and committed,
//! so no build needs `protoc`. This test regenerates it with the vendored
//! `protoc` and fails when the committed copy is stale.
//!
//! To regenerate: `PAP_REGEN=1 cargo test -p pap-schema --test regen`.

use std::fs;
use std::path::Path;

#[test]
fn generated_code_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let proto_dir = root.join("proto");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pap-regen");
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out).unwrap();

    let mut cfg = prost_build::Config::new();
    cfg.protoc_executable(protoc_bin_vendored::protoc_bin_path().unwrap());
    cfg.out_dir(&out);
    // For the JSON debug mirror and the TypeScript contract tests.
    cfg.type_attribute(".", "#[derive(serde::Serialize)]");
    cfg.compile_protos(&[proto_dir.join("pap-v1.proto")], &[proto_dir])
        .unwrap();

    let fresh = fs::read_to_string(out.join("plutos.pap.v1.rs")).unwrap();
    let committed_path = root.join("src/gen/plutos.pap.v1.rs");
    if std::env::var_os("PAP_REGEN").is_some() {
        fs::write(&committed_path, &fresh).unwrap();
        return;
    }
    let committed = fs::read_to_string(&committed_path).unwrap_or_default();
    assert!(
        committed == fresh,
        "src/gen/plutos.pap.v1.rs is stale: run `PAP_REGEN=1 cargo test -p pap-schema --test regen`"
    );
}
