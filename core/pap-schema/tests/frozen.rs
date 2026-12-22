//! Field numbers of `proto/pap-v1.proto` never change.
//!
//! `frozen-fields.txt` lists everything the schema has ever frozen:
//!
//! - `Message.field = number <shape>`, where the shape is the field's label
//!   and type as written (`optional uint32`, `repeated Node`, `uint64`), with
//!   `oneof <name>` in front for a field inside a oneof;
//! - `Enum.VALUE = number`;
//! - `Message reserved <number>` and `Message reserved "<name>"`.
//!
//! Adding to the schema is allowed (add the lines when the field ships;
//! `PAP_FREEZE=1 cargo test -p pap-schema --test frozen` appends them).
//! Renumbering, renaming, retyping, relabelling or removing a frozen entry
//! fails, and so does a field that uses a reserved number or name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default, Debug)]
struct Schema {
    /// (scope, name) -> (number, shape). The shape is empty for enum values.
    fields: BTreeMap<(String, String), (i64, String)>,
    /// (scope, token): a number ("6") or a quoted name ("\"wait_for\"").
    reserved: BTreeSet<(String, String)>,
    /// Problems found while parsing (duplicate numbers in one scope).
    errors: Vec<String>,
}

fn strip_comment(line: &str) -> &str {
    match line.find("//") {
        Some(i) => &line[..i],
        None => line,
    }
    .trim()
}

/// A small parser for the subset of proto3 the schema uses: `message` and
/// `enum` blocks, `oneof` blocks (whose fields belong to the enclosing
/// message), field and enum value lines, and `reserved` lines with numbers
/// or quoted names.
fn parse(proto: &str) -> Schema {
    let mut s = Schema::default();
    // (kind, name): kind is "message", "enum" or "oneof".
    let mut stack: Vec<(&str, String)> = Vec::new();
    let mut seen: BTreeMap<(String, i64), String> = BTreeMap::new();
    for raw in proto.lines() {
        let line = strip_comment(raw);
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_suffix('{') {
            let mut words = rest.split_whitespace();
            let kind = match words.next().unwrap_or_default() {
                "message" => "message",
                "enum" => "enum",
                "oneof" => "oneof",
                other => panic!("unexpected block `{other}` in: {raw}"),
            };
            stack.push((kind, words.next().unwrap_or_default().to_string()));
            continue;
        }
        if line == "}" {
            stack.pop().expect("unbalanced braces");
            continue;
        }
        let Some((scope_kind, scope)) = stack
            .iter()
            .rev()
            .find(|(k, _)| *k != "oneof")
            .map(|(k, n)| (*k, n.clone()))
        else {
            continue; // syntax, package
        };
        let oneof = match stack.last() {
            Some(("oneof", name)) => Some(name.clone()),
            _ => None,
        };
        let line = line.strip_suffix(';').expect("statement without ;");
        if let Some(items) = line.strip_prefix("reserved ") {
            for t in items.split(',') {
                let t = t.trim();
                assert!(
                    t.starts_with('"') || t.parse::<i64>().is_ok(),
                    "reserved takes single numbers or quoted names: {raw}"
                );
                s.reserved.insert((scope.clone(), t.to_string()));
            }
            continue;
        }
        let (lhs, num) = line.split_once('=').expect("field without =");
        let num: i64 = num.trim().parse().expect("field number");
        let mut words: Vec<&str> = lhs.split_whitespace().collect();
        let name = words.pop().expect("field name").to_string();
        let mut shape = words.join(" ");
        if scope_kind == "message" {
            assert!(!shape.is_empty(), "field without a type: {raw}");
            if let Some(o) = oneof {
                shape = format!("oneof {o} {shape}");
            }
        }
        if let Some(other) = seen.insert((scope.clone(), num), name.clone()) {
            s.errors
                .push(format!("{scope}: {other} and {name} both use {num}"));
        }
        s.fields.insert((scope, name), (num, shape));
    }
    assert!(stack.is_empty(), "unbalanced braces");
    s
}

/// The frozen-list line of a field or enum value.
fn field_line(scope: &str, name: &str, num: i64, shape: &str) -> String {
    if shape.is_empty() {
        format!("{scope}.{name} = {num}")
    } else {
        format!("{scope}.{name} = {num} {shape}")
    }
}

/// Every line the schema would freeze, in schema order of scope then name.
fn lines(s: &Schema) -> Vec<String> {
    s.fields
        .iter()
        .map(|((scope, name), (n, shape))| field_line(scope, name, *n, shape))
        .chain(
            s.reserved
                .iter()
                .map(|(scope, t)| format!("{scope} reserved {t}")),
        )
        .collect()
}

/// Checks `proto` against the frozen list; returns every problem.
fn check(proto: &str, frozen: &str) -> Vec<String> {
    let s = parse(proto);
    let mut errors = s.errors.clone();
    let mut reserved = s.reserved.clone();
    for raw in frozen.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((scope, t)) = line.split_once(" reserved ") {
            let key = (scope.to_string(), t.trim().to_string());
            if !s.reserved.contains(&key) {
                errors.push(format!("{line}: no longer reserved"));
            }
            reserved.insert(key);
            continue;
        }
        let (path, rest) = line.split_once(" = ").expect("frozen line");
        let (num, shape) = rest.split_once(' ').unwrap_or((rest, ""));
        let num: i64 = num.trim().parse().expect("frozen number");
        let (scope, name) = path.split_once('.').expect("Scope.name");
        match s.fields.get(&(scope.to_string(), name.to_string())) {
            Some((n, sh)) if *n == num && sh == shape => {}
            Some((n, sh)) => errors.push(format!(
                "{line}: changed to {}",
                field_line(scope, name, *n, sh)
            )),
            None => errors.push(format!("{line}: removed or renamed")),
        }
    }
    for ((scope, name), (n, _)) in &s.fields {
        if reserved.contains(&(scope.clone(), n.to_string())) {
            errors.push(format!("{scope}.{name} uses reserved number {n}"));
        }
        if reserved.contains(&(scope.clone(), format!("\"{name}\""))) {
            errors.push(format!("{scope}.{name} uses a reserved name"));
        }
    }
    errors
}

fn repo_path(rel: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn repo_file(rel: &str) -> String {
    let p = repo_path(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn field_numbers_never_change() {
    let proto = repo_file("proto/pap-v1.proto");
    let frozen = repo_file("tests/frozen-fields.txt");
    let errors = check(&proto, &frozen);
    assert!(
        errors.is_empty(),
        "frozen field numbers broken:\n{}",
        errors.join("\n")
    );
}

#[test]
fn every_schema_number_is_frozen() {
    // Not a compatibility rule, a reminder: a field that ships is listed.
    let proto = repo_file("proto/pap-v1.proto");
    let frozen = repo_file("tests/frozen-fields.txt");
    let listed: BTreeSet<&str> = frozen.lines().map(str::trim).collect();
    let missing: Vec<String> = lines(&parse(&proto))
        .into_iter()
        .filter(|l| !listed.contains(l.as_str()))
        .collect();
    if std::env::var_os("PAP_FREEZE").is_some() && !missing.is_empty() {
        let mut text = frozen.clone();
        for l in &missing {
            text.push_str(l);
            text.push('\n');
        }
        std::fs::write(repo_path("tests/frozen-fields.txt"), text).unwrap();
        return;
    }
    assert!(
        missing.is_empty(),
        "add to frozen-fields.txt (PAP_FREEZE=1 appends them):\n{}",
        missing.join("\n")
    );
}

#[test]
fn the_check_catches_changes() {
    let frozen = "M.a = 1 uint64\nM.b = 2 optional string\nM.t = 3 oneof v string\n\
                  M reserved 6\nM reserved \"w\"\nE.E_X = 0\n";
    let ok = "message M {\n  uint64 a = 1;\n  optional string b = 2; // note\n  \
              reserved 6;\n  reserved \"w\";\n  oneof v {\n    string t = 3;\n  }\n  \
              uint32 c = 7;\n}\nenum E {\n  E_X = 0;\n  E_Y = 1;\n}\n";
    assert!(check(ok, frozen).is_empty(), "{:?}", check(ok, frozen));

    let renumbered = ok.replace("b = 2", "b = 4");
    assert!(check(&renumbered, frozen)[0].contains("changed to M.b = 4"));

    let retyped = ok.replace("uint64 a = 1", "uint32 a = 1");
    assert!(check(&retyped, frozen)[0].contains("changed to M.a = 1 uint32"));

    let relabelled = ok.replace("optional string b", "string b");
    assert!(check(&relabelled, frozen)[0].contains("changed to M.b = 2 string"));

    let out_of_oneof = ok.replace("  oneof v {\n    string t = 3;\n  }\n", "  string t = 3;\n");
    assert!(check(&out_of_oneof, frozen)[0].contains("changed to M.t = 3 string"));

    let renamed = ok.replace("uint64 a = 1", "uint64 aa = 1");
    assert!(check(&renamed, frozen)[0].contains("removed or renamed"));

    let reuses = ok.replace("uint32 c = 7", "uint32 c = 6");
    assert!(
        check(&reuses, frozen)
            .iter()
            .any(|e| e.contains("reserved number 6"))
    );

    let reuses_name = ok.replace("uint32 c = 7", "uint32 w = 7");
    assert!(
        check(&reuses_name, frozen)
            .iter()
            .any(|e| e.contains("M.w uses a reserved name"))
    );

    let unreserved = ok
        .replace("  reserved 6;\n", "")
        .replace("uint32 c = 7", "uint32 c = 6");
    let errs = check(&unreserved, frozen);
    assert!(
        errs.iter().any(|e| e.contains("no longer reserved")),
        "{errs:?}"
    );
    assert!(
        errs.iter().any(|e| e.contains("reserved number 6")),
        "{errs:?}"
    );

    let dup = ok.replace("uint32 c = 7", "uint32 c = 1");
    assert!(check(&dup, frozen).iter().any(|e| e.contains("both use 1")));

    let renamed_enum = ok.replace("E_X = 0", "E_Z = 0");
    assert!(check(&renamed_enum, frozen)[0].contains("E.E_X = 0: removed or renamed"));
}
