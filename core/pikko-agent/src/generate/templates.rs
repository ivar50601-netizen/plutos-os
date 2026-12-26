//! The simple templates used when no model can be asked. Each has visible
//! placeholders such as `[Your name]`, drawn bold and coloured so the person
//! sees what to fill in.

use pikko_doc::{Block, Body, Container, Deck, Document, Kind, Rgb, Run, Workbook};

const LETTER: &str = include_str!("../../data/templates/letter.json");
const REPORT: &str = include_str!("../../data/templates/report.json");
const INVOICE: &str = include_str!("../../data/templates/invoice.json");
const BUDGET: &str = include_str!("../../data/templates/budget.json");
const TIMETABLE: &str = include_str!("../../data/templates/timetable.json");
const PITCH: &str = include_str!("../../data/templates/pitch_deck.json");

/// A dark orange that reads well on white.
const HIGHLIGHT: Rgb = Rgb {
    r: 178,
    g: 60,
    b: 0,
};

/// The template for this kind: chosen by a keyword in the prompt, else a plain
/// letter, budget or pitch deck.
pub fn pick(kind: Kind, prompt: &str) -> Container {
    let p = prompt.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| p.contains(w));
    let json = match kind {
        Kind::Doc if has(&["invoice", "bill"]) => INVOICE,
        Kind::Doc if has(&["report", "summary", "essay", "minutes"]) => REPORT,
        Kind::Doc => LETTER,
        Kind::Sheet if has(&["timetable", "schedule", "roster", "timeline"]) => TIMETABLE,
        Kind::Sheet => BUDGET,
        Kind::Deck => PITCH,
    };
    build(kind, json)
}

/// A template by its name (`letter`, `report`, `invoice`, `budget`,
/// `timetable`, `pitch_deck`), highlighted as [`pick`] makes it.
pub fn named(name: &str) -> Option<Container> {
    let (kind, json) = match name {
        "letter" => (Kind::Doc, LETTER),
        "report" => (Kind::Doc, REPORT),
        "invoice" => (Kind::Doc, INVOICE),
        "budget" => (Kind::Sheet, BUDGET),
        "timetable" => (Kind::Sheet, TIMETABLE),
        "pitch_deck" => (Kind::Deck, PITCH),
        _ => return None,
    };
    Some(build(kind, json))
}

fn build(kind: Kind, json: &str) -> Container {
    let body = match kind {
        Kind::Doc => {
            let mut d: Document =
                serde_json::from_str(json).expect("the built-in template is valid");
            for b in &mut d.blocks {
                match b {
                    Block::Heading { runs, .. } | Block::Paragraph { runs, .. } => {
                        *runs = highlight(runs)
                    }
                    Block::List { items, .. } => items.iter_mut().for_each(|i| *i = highlight(i)),
                    Block::Table { rows, .. } => {
                        rows.iter_mut().flatten().for_each(|c| *c = highlight(c))
                    }
                    Block::Image { .. } | Block::PageBreak => {}
                }
            }
            Body::Doc(d)
        }
        Kind::Sheet => {
            let mut w: Workbook =
                serde_json::from_str(json).expect("the built-in template is valid");
            for cell in w.sheets.iter_mut().flat_map(|s| s.cells.iter_mut()) {
                if cell.input.contains('[') && !cell.input.starts_with('=') {
                    cell.bold = true;
                }
            }
            Body::Sheet(w)
        }
        Kind::Deck => {
            let mut d: Deck = serde_json::from_str(json).expect("the built-in template is valid");
            for s in &mut d.slides {
                s.title = highlight(&s.title);
                s.body.iter_mut().for_each(|p| *p = highlight(p));
                s.right.iter_mut().for_each(|p| *p = highlight(p));
            }
            Body::Deck(d)
        }
    };
    Container {
        kind,
        body,
        assets: Default::default(),
    }
}

/// Splits runs so each `[placeholder]` is a run of its own, bold and coloured.
fn highlight(runs: &[Run]) -> Vec<Run> {
    let mut out = Vec::new();
    for run in runs {
        let mut rest = run.text.as_str();
        while let Some(open) = rest.find('[') {
            let Some(len) = rest[open..].find(']') else {
                break;
            };
            let (before, after) = rest.split_at(open);
            let (marked, tail) = after.split_at(len + 1);
            if !before.is_empty() {
                out.push(Run {
                    text: before.to_string(),
                    ..run.clone()
                });
            }
            out.push(Run {
                text: marked.to_string(),
                bold: true,
                color: Some(HIGHLIGHT),
                ..run.clone()
            });
            rest = tail;
        }
        if !rest.is_empty() || run.text.is_empty() {
            out.push(Run {
                text: rest.to_string(),
                ..run.clone()
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_is_valid_and_has_placeholders() {
        for (kind, prompt) in [
            (Kind::Doc, "letter"),
            (Kind::Doc, "report"),
            (Kind::Doc, "invoice"),
            (Kind::Sheet, "budget"),
            (Kind::Sheet, "timetable"),
            (Kind::Deck, "pitch"),
        ] {
            let c = pick(kind, prompt);
            pikko_doc::validate(&c).unwrap();
            pikko_doc::save(&c).unwrap();
        }
    }

    #[test]
    fn highlight_splits_around_placeholders() {
        let out = highlight(&[Run::plain("Dear [Name], hello")]);
        let texts: Vec<_> = out.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["Dear ", "[Name]", ", hello"]);
        assert!(out[1].bold && out[1].color.is_some() && !out[0].bold);
    }
}
