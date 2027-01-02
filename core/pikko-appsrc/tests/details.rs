//! Descriptions, release notes and pictures from a catalogue component.
use pikko_appsrc::details::{blocks_from_markup, blocks_from_plain, parse_details};
use pikko_appsrc::picture::picture_info;
use pikko_appsrc::{Block, BlockKind, Source};
use std::path::Path;

fn b(kind: BlockKind, text: &str) -> Block {
    Block {
        kind,
        text: text.into(),
    }
}

const COMPONENT: &str = include_str!("fixtures/component.xml");

#[test]
fn a_component_gives_plain_blocks_releases_and_pictures() {
    let d = parse_details(COMPONENT, Path::new("/icons"), Source::Flatpak).unwrap();
    // The bundle names the app, though the component's own id ends differently.
    assert_eq!(d.entry.app.id, "org.example.desktop");
    assert_eq!(
        d.description,
        vec![
            b(
                BlockKind::Text,
                "Draw & paint with real brushes, in any size."
            ),
            b(BlockKind::Heading, "Tools"),
            b(BlockKind::Item, "Ink"),
            b(BlockKind::Item, "alert(1) Chalk"),
        ]
    );
    assert_eq!(d.license.as_deref(), Some("GPL-3.0-or-later"));
    let versions: Vec<&str> = d.releases.iter().map(|r| r.version.as_str()).collect();
    assert_eq!(versions, ["2.1", "2.0", "1.0"], "newest first");
    assert_eq!(
        d.releases[0].notes,
        vec![b(BlockKind::Text, "Faster start.")]
    );
    assert!(d.releases[1].notes.is_empty());
    assert_eq!(d.releases[0].date_unix, Some(1_766_016_000));

    // The default picture first; only https addresses are kept.
    assert_eq!(d.pictures.len(), 2);
    assert_eq!(d.pictures[0].caption, "The main window");
    assert_eq!(d.pictures[0].files.len(), 3);
    assert_eq!(d.pictures[1].caption, "Brushes");
    assert_eq!(d.pictures[0].best(700).unwrap().width, 752);
    assert_eq!(d.pictures[0].best(5000).unwrap().width, 1600);
}

#[test]
fn no_address_is_ever_serialized() {
    let mut d = parse_details(COMPONENT, Path::new("/icons"), Source::Flatpak).unwrap();
    d.icon_url = Some("https://example.invalid/i.png".into());
    let text = serde_json::to_string(&d).unwrap();
    assert!(!text.contains("https:"), "{text}");
}

#[test]
fn a_component_that_breaks_off_keeps_what_came_before() {
    let cut = &COMPONENT[..COMPONENT.find("<heading>").unwrap()];
    // Without its end it is not an app; the text reader still doesn't fail.
    assert!(parse_details(cut, Path::new("/i"), Source::Flatpak).is_none());
    assert_eq!(
        blocks_from_markup("<p>One</p><p>Two</ul>"),
        vec![b(BlockKind::Text, "One")]
    );
    assert!(blocks_from_markup("").is_empty());
}

#[test]
fn long_listings_are_cut() {
    let many = "<p>x</p>".repeat(500);
    assert_eq!(blocks_from_markup(&many).len(), 60);
    let long = format!("<p>{}</p>", "y".repeat(9000));
    assert_eq!(blocks_from_markup(&long)[0].text.chars().count(), 1000);
}

#[test]
fn marks_that_reorder_text_are_dropped() {
    assert_eq!(
        blocks_from_markup("<p>safe\u{202E}gnp.exe\u{0007}</p>")[0].text,
        "safegnp.exe"
    );
}

#[test]
fn plain_text_becomes_paragraphs_and_items() {
    assert_eq!(
        blocks_from_plain("First line\nstill first.\n\n- one\n* two\n  more\n\n<b>Last</b>"),
        vec![
            b(BlockKind::Text, "First line still first."),
            b(BlockKind::Item, "one"),
            b(BlockKind::Item, "two more"),
            b(BlockKind::Text, "<b>Last</b>"),
        ]
    );
}

fn png(w: u32, h: u32, extra: &[u8]) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(extra);
    v.extend([0, 0, 0, 0]);
    v.extend(b"IDAT");
    v
}

#[test]
fn a_picture_is_known_by_its_header() {
    let i = picture_info(&png(1248, 702, &[])).unwrap();
    assert_eq!((i.mime, i.width, i.height), ("image/png", 1248, 702));
    let jpg = [
        0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xC2, 0, 11, 8, 0x02, 0x58, 0x03, 0x20, 1, 1, 0,
        0,
    ];
    let i = picture_info(&jpg).unwrap();
    assert_eq!((i.mime, i.width, i.height), ("image/jpeg", 800, 600));
}

#[test]
fn odd_pictures_are_refused() {
    // would unpack into gigabytes
    assert!(picture_info(&png(60_000, 60_000, &[])).is_none());
    assert!(picture_info(&png(4999, 4999, &[])).is_none());
    assert!(picture_info(&png(0, 10, &[])).is_none());
    // animated
    let mut actl = vec![0, 0, 0, 0];
    actl.extend(b"acTL");
    actl.extend([0, 0, 0, 0]);
    assert!(picture_info(&png(10, 10, &actl)).is_none());
    for bad in [
        &b""[..],
        b"GIF89a",
        b"<svg xmlns='http://www.w3.org/2000/svg'/>",
        &[0xFF, 0xD8, 0xFF],
        &[0xFF, 0xD8, 0xFF, 0xE0, 0, 0],
    ] {
        assert!(picture_info(bad).is_none(), "{bad:?}");
    }
    let whole = png(10, 10, &[]);
    for n in 0..whole.len() {
        let _ = picture_info(&whole[..n]); // never panics
    }
}
