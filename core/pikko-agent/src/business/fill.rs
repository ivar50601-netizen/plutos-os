//! A kit's template, with the business's details filled in.

use pikko_doc::{Block, Body, Container, Run};

use super::details::Details;
use super::kit::KitTemplate;
use crate::generate::templates;

const NAME: &str = "[Your name]";
const ADDRESS: &str = "[Your address]";

/// The template named by `t`, titled, and filled when `t.fill` is set. A
/// field that wasn't found keeps its highlighted blank.
pub fn make(t: &KitTemplate, d: &Details) -> Option<Container> {
    let mut c = templates::named(&t.template)?;
    match &mut c.body {
        Body::Doc(doc) => {
            doc.title = t.title.clone();
            if t.fill {
                fill_doc(&mut doc.blocks, d);
            }
        }
        Body::Sheet(w) => w.title = t.title.clone(),
        Body::Deck(deck) => deck.title = t.title.clone(),
    }
    Some(c)
}

/// The run's text, plain, in place of a placeholder run.
fn put(run: &mut Run, value: &str) {
    run.text = value.to_string();
    run.bold = false;
    run.color = None;
}

fn fill_doc(blocks: &mut Vec<Block>, d: &Details) {
    let value = |f: &Option<super::details::Found>| f.as_ref().map(|f| f.value.clone());
    let (name, address) = (value(&d.name), value(&d.address));
    let contact: Vec<String> = [
        value(&d.phone).map(|p| format!("Phone: {p}")),
        value(&d.email).map(|e| format!("Email: {e}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut contact_after = None;
    for (i, b) in blocks.iter_mut().enumerate() {
        let Block::Paragraph { runs, .. } = b else {
            continue;
        };
        let mut had_address = false;
        for run in runs.iter_mut() {
            match run.text.as_str() {
                NAME => {
                    if let Some(n) = &name {
                        put(run, n);
                    }
                }
                ADDRESS => {
                    had_address = true;
                    if let Some(a) = &address {
                        put(run, a);
                    }
                }
                _ => {}
            }
        }
        if had_address && contact_after.is_none() {
            contact_after = Some(i);
        }
    }
    if let (Some(i), false) = (contact_after, contact.is_empty()) {
        let align = match &blocks[i] {
            Block::Paragraph { align, .. } => *align,
            _ => unreachable!("only paragraphs are marked"),
        };
        blocks.insert(
            i + 1,
            Block::Paragraph {
                align,
                runs: vec![Run::plain(&contact.join(" · "))],
            },
        );
    }
}
