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

/// A window with a list of 100 rows, each a row named "Row {i}" holding 12
/// labels, so the 400-line budget runs out inside the page.
fn wide_rows() -> Mirror {
    let rows: Vec<u64> = (0..100).map(|i| 1_000 + i).collect();
    let mut nodes = vec![
        Node {
            children: vec![2],
            ..node(1, Role::Window, "Files")
        },
        Node {
            children: rows,
            ..node(2, Role::List, "Files")
        },
    ];
    for i in 0..100u64 {
        let labels: Vec<u64> = (0..12).map(|j| 100_000 + i * 100 + j).collect();
        nodes.push(Node {
            children: labels.clone(),
            ..node(1_000 + i, Role::Row, &format!("Row {i}"))
        });
        for (j, id) in labels.into_iter().enumerate() {
            nodes.push(node(id, Role::Label, &format!("Cell {i}.{j}")));
        }
    }
    Mirror::from_tree(1, 1, nodes, None)
}

/// The numbers of the rows named on row lines of `out`, in order.
fn rows_in(out: &str) -> Vec<u64> {
    out.lines()
        .filter_map(|l| l.split_once("row \"Row ").map(|(_, r)| r))
        .filter_map(|r| r.split_once('"').and_then(|(n, _)| n.parse().ok()))
        .collect()
}

#[test]
fn rows_cut_off_by_the_line_budget_are_not_counted_as_read() {
    let m = wide_rows();
    let refs = Refs::new(&m);
    let page = outline_children(&m, &Shape::default(), &refs, 2, 0, 40).unwrap();
    let shown = rows_in(&page.text);
    assert!(shown.len() < 40, "the budget should run out: {}", page.text);
    // The last row shown is cut part-way: it is not read, and the next page
    // starts at it, so none of its cells is missed.
    assert_eq!(page.read, shown.len() - 1, "{}", page.text);
    assert!(page.text.ends_with(" more not shown"), "{}", page.text);
    let next = outline_children(&m, &Shape::default(), &refs, 2, page.read, 40).unwrap();
    assert_eq!(rows_in(&next.text).first().copied(), Some(page.read as u64));
    assert!(next.text.contains("Cell 30.11"), "{}", next.text);
}

#[test]
fn paging_wide_rows_reaches_every_cell() {
    let m = wide_rows();
    let refs = Refs::new(&m);
    let mut cells = std::collections::BTreeSet::new();
    let mut from = 0;
    loop {
        let page = outline_children(&m, &Shape::default(), &refs, 2, from, 40).unwrap();
        if page.read == 0 {
            break;
        }
        for l in page.text.lines() {
            if let Some((_, c)) = l.split_once("label \"Cell ") {
                cells.insert(c.trim_end_matches('"').to_string());
            }
        }
        from += page.read;
    }
    assert_eq!(from, 100);
    assert_eq!(cells.len(), 1200);
}

/// A skipped-role row with nothing to print (empty, or hidden whole) is read.
fn rows_with_a_quiet_first(hidden: bool) -> Mirror {
    let first = if hidden {
        Node {
            children: vec![20],
            states: States::HIDDEN,
            ..node(10, Role::GenericContainer, "")
        }
    } else {
        node(10, Role::GenericContainer, "")
    };
    let mut nodes = vec![
        Node {
            children: vec![2],
            ..node(1, Role::Window, "Files")
        },
        Node {
            children: vec![10, 11, 12],
            ..node(2, Role::List, "Files")
        },
        first,
        node(11, Role::Label, "Eleven"),
        node(12, Role::Label, "Twelve"),
    ];
    if hidden {
        nodes.push(node(20, Role::Label, "Inside"));
    }
    Mirror::from_tree(1, 1, nodes, None)
}

#[test]
fn a_quiet_skipped_row_is_read_and_the_page_moves_on() {
    for hidden in [false, true] {
        let m = rows_with_a_quiet_first(hidden);
        let refs = Refs::new(&m);
        let shape = Shape {
            skip_roles: vec![Role::GenericContainer],
            ..Shape::default()
        };
        let one = outline_children(&m, &shape, &refs, 2, 0, 1).unwrap();
        assert_eq!(
            (one.total, one.read),
            (3, 1),
            "hidden {hidden}: {}",
            one.text
        );
        let all = outline_children(&m, &shape, &refs, 2, 0, 3).unwrap();
        assert_eq!(all.read, 3, "hidden {hidden}: {}", all.text);
        assert!(all.text.contains("Twelve"), "{}", all.text);
        // Paging one at a time reaches each row once.
        let two = outline_children(&m, &shape, &refs, 2, one.read, 2).unwrap();
        assert_eq!(two.read, 2, "{}", two.text);
    }
}

/// Rows whose role is skipped print no line of their own, but what is under
/// them does, at the same depth: they must not be counted as read when the
/// line budget ends the text first.
#[test]
fn skipped_row_roles_do_not_inflate_read() {
    let rows: Vec<u64> = (0..100).map(|i| 1_000 + i).collect();
    let mut nodes = vec![
        Node {
            children: vec![2],
            ..node(1, Role::Window, "Files")
        },
        Node {
            children: rows,
            ..node(2, Role::List, "Files")
        },
    ];
    for i in 0..100u64 {
        let labels: Vec<u64> = (0..12).map(|j| 100_000 + i * 100 + j).collect();
        nodes.push(Node {
            children: labels.clone(),
            ..node(1_000 + i, Role::GenericContainer, "")
        });
        for (j, id) in labels.into_iter().enumerate() {
            nodes.push(node(id, Role::Label, &format!("Cell {i}.{j}")));
        }
    }
    let m = Mirror::from_tree(1, 1, nodes, None);
    let refs = Refs::new(&m);
    let shape = Shape {
        skip_roles: vec![Role::GenericContainer],
        max_lines: Some(50),
        ..Shape::default()
    };
    let page = outline_children(&m, &shape, &refs, 2, 0, 40).unwrap();
    // The text holds the labels of rows 0 to 3 and the start of row 4.
    let in_text: std::collections::BTreeSet<&str> = page
        .text
        .lines()
        .filter_map(|l| l.split_once("label \"Cell ")?.1.split_once('.'))
        .map(|(row, _)| row)
        .collect();
    // The last row in the text is cut part-way: not read, the next page
    // starts at it.
    assert_eq!(page.read, in_text.len() - 1, "{}", page.text);
    assert!(page.read < 10, "{}", page.read);
    // The next page starts at the first row the text did not reach.
    let next = outline_children(&m, &shape, &refs, 2, page.read, 1).unwrap();
    assert!(
        next.text.contains(&format!("Cell {}.0", page.read)),
        "{}",
        next.text
    );
}
