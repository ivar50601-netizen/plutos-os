//! Turn "the document is now this" into the typed operations that make it so, touching only the
//! blocks and cells that differ. Used when the Office app saves what the person edited.

use crate::OoxmlError;
use crate::ops::{
    DocOp, Part, Range, RunFormat, apply_doc_ops, format_in_runs, replace_in_runs, runs_text,
};
use pikko_doc::{Align, Block, Document, FORMAT_VERSION, Page, Run};

/// Pairs of equal blocks, in order, as (old index, new index).
fn lcs(old: &[Block], new: &[Block]) -> Vec<(usize, usize)> {
    let (n, m) = (old.len(), new.len());
    if n == 0 || m == 0 || n.saturating_mul(m) > 4_000_000 {
        return Vec::new();
    }
    let mut t = vec![0u16; (n + 1) * (m + 1)];
    let w = m + 1;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i * w + j] = if old[i] == new[j] {
                t[(i + 1) * w + j + 1].saturating_add(1)
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if old[i] == new[j] {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

pub fn doc_ops(old: &[Block], new: &[Block]) -> Result<Vec<DocOp>, OoxmlError> {
    let new = crate::ops::normalize_blocks(new);
    let old = crate::ops::normalize_blocks(old);
    let mut p = 0;
    while p < old.len() && p < new.len() && old[p] == new[p] {
        p += 1;
    }
    let mut s = 0;
    while s < old.len() - p && s < new.len() - p && old[old.len() - 1 - s] == new[new.len() - 1 - s]
    {
        s += 1;
    }
    let om = &old[p..old.len() - s];
    let nm = &new[p..new.len() - s];
    let anchors = lcs(om, nm);
    // Gaps between anchors: (old start, old end, new start, new end), relative to the middle.
    let mut gaps = Vec::new();
    let (mut oi, mut ni) = (0, 0);
    for (a, b) in anchors.iter().copied().chain([(om.len(), nm.len())]) {
        if a > oi || b > ni {
            gaps.push((oi, a, ni, b));
        }
        oi = a + 1;
        ni = b + 1;
    }
    let mut ops = Vec::new();
    for (o0, o1, n0, n1) in gaps.into_iter().rev() {
        ops.extend(gap_ops(p + o0, &om[o0..o1], &nm[n0..n1])?);
    }
    Ok(ops)
}

fn gap_ops(base: usize, olds: &[Block], news: &[Block]) -> Result<Vec<DocOp>, OoxmlError> {
    let m = olds.len().min(news.len());
    let mut ops = Vec::new();
    for k in 0..m {
        match modify(base + k, &olds[k], &news[k])? {
            Some(o) => ops.extend(o),
            None => {
                ops.push(DocOp::DeleteBlock { block: base + k });
                ops.push(DocOp::InsertBlock {
                    at: base + k,
                    block: news[k].clone(),
                });
            }
        }
    }
    for k in (m..olds.len()).rev() {
        ops.push(DocOp::DeleteBlock { block: base + k });
    }
    for (k, b) in news.iter().enumerate().skip(m) {
        ops.push(DocOp::InsertBlock {
            at: base + k,
            block: b.clone(),
        });
    }
    Ok(ops)
}

fn full_format(r: &Run) -> RunFormat {
    RunFormat {
        bold: Some(r.bold),
        italic: Some(r.italic),
        underline: Some(r.underline),
        font: Some(r.font),
        size_pt: Some(r.size_pt),
        color: Some(r.color),
    }
}

/// The operations that turn one paragraph's runs into another's.
pub(crate) fn runs_ops(
    block: usize,
    part: Part,
    old: &[Run],
    new: &[Run],
) -> Result<Vec<DocOp>, OoxmlError> {
    if old == new {
        return Ok(Vec::new());
    }
    let ot: Vec<char> = runs_text(old).chars().collect();
    let nt: Vec<char> = runs_text(new).chars().collect();
    let mut p = 0;
    while p < ot.len() && p < nt.len() && ot[p] == nt[p] {
        p += 1;
    }
    let mut s = 0;
    while s < ot.len() - p && s < nt.len() - p && ot[ot.len() - 1 - s] == nt[nt.len() - 1 - s] {
        s += 1;
    }
    let mut ops = Vec::new();
    let mut cur = old.to_vec();
    let mid_new: String = nt[p..nt.len() - s].iter().collect();
    if ot.len() - s > p || !mid_new.is_empty() {
        ops.push(DocOp::ReplaceRange {
            range: Range {
                block,
                part,
                start: p,
                end: ot.len() - s,
            },
            text: mid_new.clone(),
        });
        cur = replace_in_runs(&cur, p, ot.len() - s, &mid_new)?;
    }
    let mut pos = 0;
    for r in new {
        let n = r.text.chars().count();
        if n == 0 {
            continue;
        }
        let f = full_format(r);
        let next = format_in_runs(&cur, pos, pos + n, &f)?;
        if next != cur {
            ops.push(DocOp::FormatRange {
                range: Range {
                    block,
                    part,
                    start: pos,
                    end: pos + n,
                },
                format: f,
            });
            cur = next;
        }
        pos += n;
    }
    Ok(ops)
}

fn modify(i: usize, old: &Block, new: &Block) -> Result<Option<Vec<DocOp>>, OoxmlError> {
    Ok(match (old, new) {
        (
            Block::Paragraph {
                align: a1,
                runs: r1,
            },
            Block::Paragraph {
                align: a2,
                runs: r2,
            },
        ) => {
            let mut ops = runs_ops(i, Part::Whole, r1, r2)?;
            if a1 != a2 {
                ops.push(DocOp::SetAlign {
                    block: i,
                    align: *a2,
                });
            }
            Some(ops)
        }
        (
            Block::Heading {
                level: l1,
                runs: r1,
            },
            Block::Heading {
                level: l2,
                runs: r2,
            },
        ) => {
            let mut ops = Vec::new();
            if l1 != l2 {
                ops.push(DocOp::SetHeading {
                    block: i,
                    level: *l2,
                });
            }
            ops.extend(runs_ops(i, Part::Whole, r1, r2)?);
            Some(ops)
        }
        (Block::Paragraph { runs: r1, .. }, Block::Heading { level, runs: r2 }) => {
            let mut ops = vec![DocOp::SetHeading {
                block: i,
                level: *level,
            }];
            ops.extend(runs_ops(i, Part::Whole, r1, r2)?);
            Some(ops)
        }
        (Block::Heading { runs: r1, .. }, Block::Paragraph { align, runs: r2 }) => {
            let mut ops = vec![DocOp::SetHeading { block: i, level: 0 }];
            ops.extend(runs_ops(i, Part::Whole, r1, r2)?);
            ops.push(DocOp::SetAlign {
                block: i,
                align: *align,
            });
            Some(ops)
        }
        (
            Block::List {
                ordered: o1,
                items: i1,
            },
            Block::List {
                ordered: o2,
                items: i2,
            },
        ) if o1 == o2 && i1.len() == i2.len() => {
            let mut ops = Vec::new();
            for (k, (a, b)) in i1.iter().zip(i2).enumerate() {
                ops.extend(runs_ops(i, Part::Item(k), a, b)?);
            }
            Some(ops)
        }
        (
            Block::Table {
                header_rows: h1,
                rows: r1,
            },
            Block::Table {
                header_rows: h2,
                rows: r2,
            },
        ) if h1 == h2 => table_ops(i, *h1, r1, r2)?,
        _ => None,
    })
}

type Rows = Vec<Vec<Vec<Run>>>;

fn table_ops(
    i: usize,
    header_rows: u8,
    old: &Rows,
    new: &Rows,
) -> Result<Option<Vec<DocOp>>, OoxmlError> {
    let mut ops = Vec::new();
    let mut cur: Rows = old.clone();
    if old.len() != new.len() {
        // Only added rows can be written: every old row must still be there, in order.
        let mut keep = Vec::new();
        let mut j = 0;
        for r in old {
            while j < new.len() && new[j] != *r {
                j += 1;
            }
            if j == new.len() {
                return Ok(None);
            }
            keep.push(j);
            j += 1;
        }
        if old.is_empty() {
            return Ok(None);
        }
        let mut scratch = Document {
            format_version: FORMAT_VERSION,
            title: String::new(),
            page: Page::A4,
            blocks: vec![Block::Table {
                header_rows,
                rows: old.clone(),
            }],
        };
        for (at, row) in new.iter().enumerate() {
            if keep.contains(&at) {
                continue;
            }
            let cells: Vec<String> = row.iter().map(|c| runs_text(c)).collect();
            let op = DocOp::InsertTableRow {
                block: 0,
                at,
                cells: cells.clone(),
            };
            if apply_doc_ops(&mut scratch, std::slice::from_ref(&op)).is_err() {
                return Ok(None);
            }
            ops.push(DocOp::InsertTableRow {
                block: i,
                at,
                cells,
            });
        }
        if let Some(Block::Table { rows, .. }) = scratch.blocks.first() {
            cur = rows.clone();
        }
    }
    if cur.len() != new.len() {
        return Ok(None);
    }
    for (r, (a, b)) in cur.iter().zip(new).enumerate() {
        if a.len() != b.len() {
            return Ok(None);
        }
        for (c, (x, y)) in a.iter().zip(b).enumerate() {
            ops.extend(runs_ops(i, Part::Cell { row: r, col: c }, x, y)?);
        }
    }
    Ok(Some(ops))
}

#[allow(dead_code)]
fn _unused(_: Align) {}

// ------------------------------------------------------------------- sheets

use crate::a1;
use crate::ops::SheetOp;
use pikko_doc::{CellEntry, Workbook};
use std::collections::BTreeMap;

fn cells_of(s: &pikko_doc::Sheet) -> BTreeMap<(u32, u32), &CellEntry> {
    s.cells
        .iter()
        .filter(|c| !(c.input.is_empty() && c.fmt == pikko_doc::NumFmt::General && !c.bold))
        .map(|c| ((c.row, c.col), c))
        .collect()
}

/// The operations that turn one workbook into another with the same sheets in the same order.
pub fn sheet_ops(old: &Workbook, new: &Workbook) -> Result<Vec<SheetOp>, OoxmlError> {
    if old.sheets.len() != new.sheets.len() {
        return Err(OoxmlError::Unsupported(
            "Adding or removing a sheet can't be saved into an Excel file yet. Use Save as Plutos format to keep it."
                .into(),
        ));
    }
    let mut ops = Vec::new();
    let mut names: Vec<String> = old.sheets.iter().map(|s| s.name.clone()).collect();
    for (i, n) in new.sheets.iter().enumerate() {
        if names[i] != n.name {
            ops.push(SheetOp::RenameSheet {
                from: names[i].clone(),
                to: n.name.clone(),
            });
            names[i] = n.name.clone();
        }
    }
    for (i, (o, n)) in old.sheets.iter().zip(&new.sheets).enumerate() {
        let name = names[i].clone();
        let (oc, nc) = (cells_of(o), cells_of(n));
        let mut keys: Vec<(u32, u32)> = oc.keys().chain(nc.keys()).copied().collect();
        keys.sort();
        keys.dedup();
        let mut sets = Vec::new();
        for k in keys {
            let (a, b) = (oc.get(&k), nc.get(&k));
            let ain = a.map_or("", |c| c.input.as_str());
            let bin = b.map_or("", |c| c.input.as_str());
            if ain != bin {
                sets.push((a1::cell_name(k.0, k.1), bin.to_string()));
            }
            let (af, ab) = a.map_or((pikko_doc::NumFmt::General, false), |c| (c.fmt, c.bold));
            let (bf, bb) = b.map_or((pikko_doc::NumFmt::General, false), |c| (c.fmt, c.bold));
            if af != bf || ab != bb {
                ops.push(SheetOp::SetFormat {
                    sheet: name.clone(),
                    cell: a1::cell_name(k.0, k.1),
                    fmt: (af != bf).then_some(bf),
                    bold: (ab != bb).then_some(bb),
                });
            }
        }
        if !sets.is_empty() {
            ops.insert(
                ops.iter()
                    .rposition(|o| matches!(o, SheetOp::RenameSheet { .. }))
                    .map_or(0, |p| p + 1),
                SheetOp::SetCells {
                    sheet: name.clone(),
                    cells: sets,
                },
            );
        }
        let width = |s: &pikko_doc::Sheet, c: usize| s.col_widths.get(c).copied().unwrap_or(0);
        for c in 0..o.col_widths.len().max(n.col_widths.len()) {
            if width(o, c) != width(n, c) {
                ops.push(SheetOp::SetColumnWidth {
                    sheet: name.clone(),
                    col: c as u32,
                    width: width(n, c),
                });
            }
        }
        if o.charts != n.charts {
            return Err(OoxmlError::Unsupported(
                "Charts can't be saved into an Excel file yet. Use Save as Plutos format to keep them."
                    .into(),
            ));
        }
    }
    Ok(ops)
}

/// Do two workbooks hold the same sheets, cells, formats and widths (ignoring the order cells
/// are listed in, and the title)?
pub fn same_workbook(a: &Workbook, b: &Workbook) -> bool {
    if a.sheets.len() != b.sheets.len() {
        return false;
    }
    a.sheets.iter().zip(&b.sheets).all(|(x, y)| {
        let norm = |s: &pikko_doc::Sheet| {
            let mut w = s.col_widths.clone();
            while w.last() == Some(&0) {
                w.pop();
            }
            (
                s.name.clone(),
                w,
                cells_of(s)
                    .into_iter()
                    .map(|(k, c)| (k, c.clone()))
                    .collect::<BTreeMap<_, _>>(),
            )
        };
        norm(x) == norm(y)
    })
}

/// Is the file as saved (`got`, read back) the workbook `new` that was meant? Like
/// [`same_workbook`], except that a typed number may come back as the number it is worth (5% as
/// 0.05) and a typed apostrophe may be gone (the file holds the text without it).
pub(crate) fn same_after_save(got: &Workbook, new: &Workbook) -> bool {
    if got.sheets.len() != new.sheets.len() {
        return false;
    }
    got.sheets.iter().zip(&new.sheets).all(|(g, n)| {
        let trim = |w: &[u16]| {
            let mut w = w.to_vec();
            while w.last() == Some(&0) {
                w.pop();
            }
            w
        };
        if g.name != n.name || trim(&g.col_widths) != trim(&n.col_widths) {
            return false;
        }
        let (gc, nc) = (cells_of(g), cells_of(n));
        gc.len() == nc.len()
            && gc.iter().all(|(k, a)| {
                nc.get(k).is_some_and(|b| {
                    a.fmt == b.fmt
                        && a.bold == b.bold
                        && (a.input == b.input
                            || b.input.strip_prefix('\'') == Some(a.input.as_str())
                            || crate::xlsx::typed_number(&b.input)
                                .is_some_and(|x| a.input.parse::<f64>().is_ok_and(|y| x == y)))
                })
            })
    })
}
