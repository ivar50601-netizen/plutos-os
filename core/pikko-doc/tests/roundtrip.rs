mod common;
use common::*;
use pikko_doc::*;

#[test]
fn document_roundtrips_through_container() {
    let img = png(40, 30);
    let id = AssetId::of(&img);
    let mut c = doc(vec![
        Block::Heading {
            level: 1,
            runs: vec![run("Plan")],
        },
        Block::Paragraph {
            align: Align::Justify,
            runs: vec![Run {
                text: "Hello".into(),
                bold: true,
                italic: true,
                underline: true,
                font: Some(Font::Cambria),
                size_pt: Some(12),
                color: Some(Rgb { r: 1, g: 2, b: 3 }),
                link: Some("https://example.org".into()),
            }],
        },
        Block::List {
            ordered: true,
            items: vec![vec![run("a")], vec![run("b")]],
        },
        Block::Table {
            header_rows: 1,
            rows: vec![
                vec![vec![run("h")], vec![run("i")]],
                vec![vec![run("1")], vec![run("2")]],
            ],
        },
        Block::Image {
            asset: id.clone(),
            alt: "pic".into(),
            width_pct: 50,
        },
        Block::PageBreak,
    ]);
    c.assets.insert(id, img);
    let bytes = save(&c).unwrap();
    assert_eq!(load(&bytes).unwrap(), c);
}

#[test]
fn sheet_roundtrips() {
    let mut c = book(&["12", "text", "=SUM(A1:A3)"]);
    if let Body::Sheet(w) = &mut c.body {
        w.sheets[0].charts.push(Chart {
            kind: ChartKind::Bar,
            title: "Sales".into(),
            series: vec![Series {
                name: "S".into(),
                values: "Sheet1!A1:A3".into(),
                labels: Some("B1:B3".into()),
            }],
            anchor: (2, 4),
            size: None,
        });
        w.sheets[0].cells[0].fmt = NumFmt::RupeeLakh;
        w.sheets[0].cells[0].bold = true;
    }
    let bytes = save(&c).unwrap();
    assert_eq!(load(&bytes).unwrap(), c);
}

#[test]
fn deck_roundtrips() {
    let img = jpeg(64, 48);
    let id = AssetId::of(&img);
    let mut c = deck(vec![
        Slide {
            layout: Layout::Title,
            title: vec![run("Hi")],
            body: vec![],
            right: vec![],
            image: None,
            notes: String::new(),
        },
        Slide {
            layout: Layout::Picture,
            title: vec![run("Pic")],
            body: vec![vec![run("x")]],
            right: vec![vec![run("y")]],
            image: Some(id.clone()),
            notes: "say this".into(),
        },
    ]);
    c.assets.insert(id, img);
    let bytes = save(&c).unwrap();
    assert_eq!(load(&bytes).unwrap(), c);
}
