//! What `dpkg -l pikko` and `apt show pikko` print comes from Cargo.toml.

#[test]
fn the_package_has_a_one_line_description() {
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .expect("read Cargo.toml");
    let package = manifest
        .split("\n[package.metadata")
        .next()
        .unwrap()
        .split("\n[dependencies]")
        .next()
        .unwrap();
    let description = package
        .lines()
        .find_map(|l| l.strip_prefix("description = "))
        .expect("[package] needs a description, or cargo-deb prints a placeholder");
    let description = description.trim().trim_matches('"');
    assert!(
        (10..=80).contains(&description.len()),
        "keep it to one short line: {description}"
    );
    assert!(!description.contains("generated"), "{description}");
}
