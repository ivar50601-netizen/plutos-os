mod common;
use common::*;
use pikko_doc::*;

const BODY: &[u8] = br#"{"format_version":1,"title":"T","page":"A4","blocks":[]}"#;

#[test]
fn zip_bomb_refused() {
    // Four 17 MB parts of zeros: each under the per-picture cap, together past the 64 MB cap.
    // Deflated, the whole file is a tiny fraction of its unpacked size.
    let zeros = vec![0u8; 17 * 1024 * 1024];
    let names: Vec<String> = (0..4)
        .map(|i| format!("assets/{}", format!("{i:x}").repeat(64)))
        .collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("body.json", BODY)];
    for n in &names {
        entries.push((n.as_str(), &zeros));
    }
    let bytes = zip_of(&entries);
    assert!(
        bytes.len() < 200 * 1024,
        "the bomb should be small, was {}",
        bytes.len()
    );
    assert!(matches!(load(&bytes), Err(DocError::TooBig(_))));
}

#[test]
fn single_part_over_its_cap_refused() {
    let big = vec![b' '; MAX_BODY_BYTES + 1];
    assert!(matches!(
        load(&zip_of(&[("body.json", &big)])),
        Err(DocError::TooBig(_))
    ));
}

#[test]
fn path_traversal_entry_refused() {
    for bad in ["../x", "assets/../body.json", "/abs", "a\\b", "extra.txt"] {
        let bytes = zip_of(&[("body.json", BODY), (bad, b"x")]);
        assert!(matches!(load(&bytes), Err(DocError::Refused(_))), "{bad}");
    }
}

#[test]
fn not_a_zip_and_missing_body() {
    assert!(matches!(load(b"hello"), Err(DocError::Malformed(_))));
    assert!(matches!(load(&zip_of(&[])), Err(DocError::Malformed(_))));
}

#[test]
fn extensions_are_the_documented_ones() {
    assert_eq!(Kind::Doc.extension(), "pikkodoc");
    assert_eq!(Kind::Sheet.extension(), "pikkosheet");
    assert_eq!(Kind::Deck.extension(), "pikkoslides");
}

#[test]
fn the_body_alone_is_read_without_the_pictures() {
    use std::io::Cursor;
    // The picture is not one at all, and isn't looked at.
    let asset = format!("assets/{}", "a".repeat(64));
    let bytes = zip_of(&[("body.json", BODY), (asset.as_str(), b"not a picture")]);
    let (kind, body) = load_body(Cursor::new(&bytes), MAX_BODY_BYTES).unwrap();
    assert_eq!(kind, Kind::Doc);
    assert!(matches!(body, Body::Doc(d) if d.title == "T"));
    // Its own cap, on what comes out.
    assert!(matches!(
        load_body(Cursor::new(&bytes), BODY.len() - 1),
        Err(DocError::TooBig(_))
    ));
    assert!(load_body(Cursor::new(&bytes), BODY.len()).is_ok());
}

#[test]
fn a_body_that_is_not_there_is_an_error_and_never_a_panic() {
    use std::io::Cursor;
    let good = zip_of(&[("body.json", BODY)]);
    let many: Vec<String> = (0..2100).map(|i| format!("p{i}")).collect();
    let many: Vec<(&str, &[u8])> = many.iter().map(|n| (n.as_str(), &b""[..])).collect();
    assert!(matches!(
        load_body(Cursor::new(zip_of(&many)), MAX_BODY_BYTES),
        Err(DocError::TooBig(_))
    ));
    for bad in [
        Vec::new(),
        b"hello".to_vec(),
        vec![0; 4096],
        zip_of(&[]),
        zip_of(&[("body.json", b"{}")]),
        good[..good.len() / 2].to_vec(),
    ] {
        assert!(matches!(
            load_body(Cursor::new(bad), MAX_BODY_BYTES),
            Err(DocError::Malformed(_))
        ));
    }
}
