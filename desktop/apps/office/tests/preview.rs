//! The small pictures of recent files: what each kind shows, that no text is
//! in them, and what is said of a file that has none.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use pikko_app_bridge::OfficeTemplate;
use pikko_doc::*;
use pikko_office::preview::{MAX_BODY, reply};
use serde_json::{Value, json};

struct Files(tempfile::TempDir);

impl Files {
    fn new() -> Files {
        Files(tempfile::tempdir().unwrap())
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// The picture of this body, saved and looked at.
    fn of(&self, kind: Kind, body: Body) -> Value {
        let c = Container {
            kind,
            body,
            assets: BTreeMap::new(),
        };
        let r = reply(&self.write("a", &save(&c).unwrap()), kind);
        assert_eq!(r["state"], "shown", "{r}");
        r["picture"].clone()
    }
}

fn runs(chars: usize) -> Vec<Run> {
    vec![Run::plain(&"x".repeat(chars))]
}

fn cell(row: u32, col: u32, input: &str, bold: bool) -> CellEntry {
    CellEntry {
        row,
        col,
        input: input.into(),
        fmt: NumFmt::General,
        bold,
    }
}

fn book(cells: Vec<CellEntry>, charts: Vec<Chart>) -> Body {
    Body::Sheet(Workbook {
        format_version: FORMAT_VERSION,
        title: "T".into(),
        sheets: vec![Sheet {
            name: "Sheet1".into(),
            col_widths: vec![],
            cells,
            charts,
        }],
    })
}

fn bars(values: &str) -> Chart {
    Chart {
        kind: ChartKind::Bar,
        title: "Loaves".into(),
        series: vec![Series {
            name: "Loaves".into(),
            values: values.into(),
            labels: None,
        }],
        anchor: (0, 5),
        size: None,
    }
}

fn none(why: &str) -> Value {
    json!({ "state": "none", "why": why })
}

#[test]
fn a_document_is_the_lines_of_its_first_page() {
    let doc = Document {
        format_version: FORMAT_VERSION,
        title: "T".into(),
        page: Page::A4,
        blocks: vec![
            Block::Heading {
                level: 1,
                runs: runs(17),
            },
            Block::Paragraph {
                align: Align::Right,
                runs: runs(40),
            },
            Block::Paragraph {
                align: Align::Left,
                runs: vec![],
            },
            Block::Paragraph {
                align: Align::Left,
                runs: runs(120),
            },
            Block::List {
                ordered: false,
                items: vec![runs(20)],
            },
            Block::Table {
                header_rows: 1,
                rows: vec![vec![runs(3)], vec![runs(3)]],
            },
            Block::PageBreak,
            Block::Paragraph {
                align: Align::Left,
                runs: runs(40),
            },
        ],
    };
    assert_eq!(
        Files::new().of(Kind::Doc, Body::Doc(doc)),
        json!({ "shape": "doc", "rows": [
            ["title", 50], ["right", 50], ["gap", 0], ["text", 100], ["text", 50], ["item", 25], ["table", 2],
        ] })
    );
}

#[test]
fn a_long_document_stops_after_what_shows() {
    let blocks = vec![
        Block::Paragraph {
            align: Align::Left,
            runs: runs(5000),
        };
        50
    ];
    let doc = Document {
        format_version: FORMAT_VERSION,
        title: "T".into(),
        page: Page::A4,
        blocks,
    };
    let p = Files::new().of(Kind::Doc, Body::Doc(doc));
    assert_eq!(p["rows"].as_array().unwrap().len(), 14);
}

#[test]
fn a_workbook_is_the_corner_with_something_in_it() {
    let body = book(
        vec![
            cell(3, 2, "Bread", true),
            cell(4, 2, "Sourdough", false),
            cell(4, 3, "640", false),
            cell(4, 5, "=SUM(D5:D5)", false),
            cell(90, 90, "far away", false),
        ],
        vec![],
    );
    assert_eq!(
        Files::new().of(Kind::Sheet, body),
        json!({ "shape": "grid", "rows": ["b...", "tn.n"] })
    );
    assert_eq!(
        Files::new().of(Kind::Sheet, book(vec![], vec![])),
        json!({ "shape": "grid", "rows": [] })
    );
}

#[test]
fn a_workbook_with_a_chart_is_its_chart() {
    let mut cells = vec![
        cell(0, 0, "50", false),
        cell(1, 0, "=A1*2", false),
        cell(2, 0, "words", false),
        cell(3, 0, "-5", false),
    ];
    let shown = Files::new().of(Kind::Sheet, book(cells.clone(), vec![bars("A1:A4")]));
    assert_eq!(
        shown,
        json!({ "shape": "chart", "kind": "bar", "values": [50, 100, 0, 0] })
    );
    // Nothing to draw, or too much to calculate for a small picture: its cells.
    let nothing = Files::new().of(Kind::Sheet, book(cells.clone(), vec![bars("C1:C4")]));
    assert_eq!(nothing["shape"], "grid");
    cells.extend((0..2000).map(|n| cell(n, 1, "1", false)));
    let big = Files::new().of(Kind::Sheet, book(cells, vec![bars("A1:A4")]));
    assert_eq!(big["shape"], "grid");
}

#[test]
fn a_deck_is_its_first_slide() {
    let slide = |layout, chars| Slide {
        layout,
        title: runs(chars),
        body: vec![runs(25), runs(50)],
        right: vec![],
        image: None,
        notes: "say hello".into(),
    };
    let deck = Deck {
        format_version: FORMAT_VERSION,
        title: "T".into(),
        theme: Theme::Dark,
        slides: vec![slide(Layout::TitleBody, 15), slide(Layout::Section, 3)],
    };
    assert_eq!(
        Files::new().of(Kind::Deck, Body::Deck(deck)),
        json!({
            "shape": "slide", "theme": "Dark", "layout": "TitleBody", "title": 50,
            "body": [50, 100], "right": [], "picture": false,
        })
    );
}

#[test]
fn no_words_of_a_file_are_in_its_picture() {
    // Every template, whose words are known, and only these words come out.
    const OURS: &str = "shown state picture shape doc grid chart slide rows kind values pie bar line \
        theme layout title body right heading text center item table gap Pikko Plain Dark Title true false";
    for t in OfficeTemplate::ALL {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("data/templates")
            .join(t.file_name());
        let kind = match path.extension().unwrap().to_str().unwrap() {
            "pikkodoc" => Kind::Doc,
            "pikkosheet" => Kind::Sheet,
            _ => Kind::Deck,
        };
        let r = reply(&path, kind);
        assert_eq!(r["state"], "shown", "{t:?}");
        for word in r.to_string().split(|c: char| !c.is_alphabetic()) {
            // A grid's rows are the letters b, n and t.
            let cells = !word.is_empty() && word.chars().all(|c| "bnt".contains(c));
            assert!(
                word.is_empty() || cells || OURS.split_whitespace().any(|w| w == word),
                "{t:?}: {word}"
            );
        }
    }
}

#[test]
fn a_file_with_no_picture_says_why() {
    let files = Files::new();
    let missing = files.0.path().join("nothing here.pikkodoc");
    assert_eq!(reply(&missing, Kind::Doc), none("gone"));
    for (name, bytes) in [
        ("empty", &b""[..]),
        ("text", b"hello"),
        ("cut", b"PK\x03\x04"),
    ] {
        assert_eq!(
            reply(&files.write(name, bytes), Kind::Doc),
            none("broken"),
            "{name}"
        );
    }
    let good = save(&Container {
        kind: Kind::Sheet,
        body: book(vec![cell(0, 0, "1", false)], vec![]),
        assets: BTreeMap::new(),
    })
    .unwrap();
    // A workbook called a document.
    assert_eq!(reply(&files.write("a", &good), Kind::Doc), none("broken"));
    // Encrypted: the mark on a zip's part.
    let mut locked = good.clone();
    locked[6] |= 1;
    assert_eq!(
        reply(&files.write("b", &locked), Kind::Sheet),
        none("locked")
    );
    assert_eq!(
        reply(&files.write("c", &good), Kind::Sheet)["state"],
        "shown"
    );
}

#[test]
fn a_big_file_is_not_read() {
    let files = Files::new();
    let blocks = vec![
        Block::Paragraph {
            align: Align::Left,
            runs: runs(1000),
        };
        MAX_BODY / 1000 + 1
    ];
    let long = save(&Container {
        kind: Kind::Doc,
        body: Body::Doc(Document {
            format_version: FORMAT_VERSION,
            title: "T".into(),
            page: Page::A4,
            blocks,
        }),
        assets: BTreeMap::new(),
    })
    .unwrap();
    assert_eq!(reply(&files.write("long", &long), Kind::Doc), none("big"));
    let huge = files.write("huge", b"");
    std::fs::File::options()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(200 * 1024 * 1024)
        .unwrap();
    let start = Instant::now();
    assert_eq!(reply(&huge, Kind::Doc), none("big"));
    assert!(start.elapsed() < Duration::from_secs(1));
}
