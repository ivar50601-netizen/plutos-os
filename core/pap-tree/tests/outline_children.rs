//! A list longer than the outline's cap of 40 children is read on, a page at
//! a time, from the `… <n> more rows in [#id]` line: every
//! row of a 2,000-row table can be reached.

use std::collections::HashSet;

use pap_tree::*;

const ROWS: u64 = 2000;

fn node(id: u64, role: Role, name: &str) -> Node {
    Node {
        name: name.into(),
        ..Node::new(id, role)
    }
}

/// A window with a 2,000-row orders table: row `10_000 + i` holds a check
/// box "Order {i + 1}" (id `20_000 + i`) and a cell with the customer.
fn orders() -> Mirror {
    orders_with(|_| {})
}

fn orders_with(edit: impl FnOnce(&mut Vec<Node>)) -> Mirror {
    let rows: Vec<u64> = (0..ROWS).map(|i| 10_000 + i).collect();
    let mut nodes = vec![
        Node {
            children: vec![2],
            ..node(1, Role::Window, "Orders")
        },
        Node {
            children: rows.clone(),
            ..node(2, Role::Table, "Orders")
        },
    ];
    for i in 0..ROWS {
        nodes.push(Node {
            children: vec![20_000 + i, 30_000 + i],
            ..node(10_000 + i, Role::Row, "")
        });
        nodes.push(node(
            20_000 + i,
            Role::CheckBox,
            &format!("Order {}", i + 1),
        ));
        nodes.push(node(30_000 + i, Role::Cell, "Asha R."));
    }
    edit(&mut nodes);
    Mirror::from_tree(1, 1, nodes, None)
}

/// The orders named on check box lines, in order.
fn orders_in(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.split_once("check box \"").map(|(_, r)| r))
        .filter_map(|r| r.split_once('"').map(|(n, _)| n.to_string()))
        .collect()
}

#[test]
fn the_outline_shows_40_rows_and_counts_the_rest() {
    let m = orders();
    let out = compact_outline(&m, &Shape::default(), &Refs::new(&m));
    assert_eq!(orders_in(&out).len(), 40, "{out}");
    assert_eq!(out.lines().last(), Some("    … 1960 more rows in [#2]"));
}

#[test]
fn a_row_past_the_cap_is_read_from_the_elision_line() {
    let m = orders();
    let refs = Refs::new(&m);
    let read = outline_children(&m, &Shape::default(), &refs, 2, 1872, 1).unwrap();
    assert_eq!((read.total, read.read, read.word), (2000, 1, "rows"));
    let lines: Vec<&str> = read.text.lines().collect();
    assert_eq!(lines[0], "… 1872 more rows in [#2]", "{}", read.text);
    assert!(lines[1].contains("row"), "{}", read.text);
    assert_eq!(orders_in(&read.text), vec!["Order 1873"]);
    assert!(
        lines[2].contains("check box \"Order 1873\""),
        "{}",
        read.text
    );
    assert!(lines[3].contains("\"Asha R.\""), "{}", read.text);
    assert_eq!(lines[4], "… 127 more rows in [#2]");
    assert_eq!(lines.len(), 5);
    // Each child's line is indented as the outline's top level, what is
    // under it one level more.
    assert!(lines[1].starts_with('['), "{}", read.text);
    assert!(lines[2].starts_with("  ["), "{}", read.text);
}

#[test]
fn paging_through_reaches_every_row_once() {
    let m = orders();
    let refs = Refs::new(&m);
    let mut seen = Vec::new();
    let mut from = 0;
    loop {
        let read = outline_children(&m, &Shape::default(), &refs, 2, from, 40).unwrap();
        if read.read == 0 {
            break;
        }
        seen.extend(orders_in(&read.text));
        from += read.read;
    }
    assert_eq!(seen.len(), ROWS as usize);
    let distinct: HashSet<&String> = seen.iter().collect();
    assert_eq!(distinct.len(), ROWS as usize);
    assert_eq!(seen[0], "Order 1");
    assert_eq!(seen[1999], "Order 2000");
}

#[test]
fn past_the_end_reads_nothing_and_says_so() {
    let m = orders();
    let refs = Refs::new(&m);
    let read = outline_children(&m, &Shape::default(), &refs, 2, 5000, 40).unwrap();
    assert_eq!((read.total, read.read), (2000, 0));
    assert_eq!(read.text, "… 2000 more rows in [#2]");
    let read = outline_children(&m, &Shape::default(), &refs, 2, 1990, 40).unwrap();
    assert_eq!(read.read, 10);
    assert_eq!(
        orders_in(&read.text).last().map(String::as_str),
        Some("Order 2000")
    );
    assert!(
        !read.text.lines().last().unwrap().starts_with('…'),
        "{}",
        read.text
    );
}

#[test]
fn the_line_budget_still_holds() {
    let m = orders();
    let refs = Refs::new(&m);
    let read = outline_children(&m, &Shape::default(), &refs, 2, 0, 2000).unwrap();
    let lines: Vec<&str> = read.text.lines().collect();
    assert_eq!(lines.len(), DEFAULT_MAX_LINES as usize + 1);
    let last = lines[lines.len() - 1];
    assert!(
        last.starts_with("… ") && last.ends_with(" more not shown"),
        "{last}"
    );
}

#[test]
fn nothing_hidden_is_read() {
    // A hidden table: neither it nor anything under it.
    let m = orders_with(|nodes| {
        nodes[1].states |= States::HIDDEN;
    });
    let refs = Refs::new(&m);
    assert_eq!(
        outline_children(&m, &Shape::default(), &refs, 2, 0, 40),
        None
    );
    // Under a hidden window, the same.
    let m = orders_with(|nodes| {
        nodes[0].states |= States::HIDDEN;
    });
    let refs = Refs::new(&m);
    assert_eq!(
        outline_children(&m, &Shape::default(), &refs, 2, 0, 40),
        None
    );
    // A hidden row shows its own line, as in the outline, but nothing under it.
    let m = orders_with(|nodes| {
        let row = nodes.iter_mut().find(|n| n.id == 10_000 + 1872).unwrap();
        row.states |= States::HIDDEN;
    });
    let read = outline_children(&m, &Shape::default(), &Refs::new(&m), 2, 1872, 1).unwrap();
    assert!(orders_in(&read.text).is_empty(), "{}", read.text);
    // Not in the tree.
    assert_eq!(
        outline_children(&m, &Shape::default(), &refs, 99, 0, 40),
        None
    );
}

#[test]
fn viewport_only_counts_and_reads_only_rows_on_screen() {
    let m = orders_with(|nodes| {
        for n in nodes
            .iter_mut()
            .filter(|n| n.role == Role::Row && n.id >= 10_100)
        {
            n.states |= States::OFFSCREEN;
        }
    });
    let shape = Shape {
        viewport_only: true,
        ..Shape::default()
    };
    let refs = Refs::new(&m);
    let read = outline_children(&m, &shape, &refs, 2, 90, 40).unwrap();
    assert_eq!((read.total, read.read), (100, 10));
    assert_eq!(
        orders_in(&read.text).last().map(String::as_str),
        Some("Order 100")
    );
}
