//! How Plutos reads a connector's tool, and the names it gets here.
//!
//! A connector can raise a risk, never lower it (SPEC-0033): a tool with no
//! annotations is a change, as MCP's own defaults say; `readOnlyHint` only
//! decides whether a tool is offered under a connector's read-only default,
//! and Plutos's word list (the one PAP reads buttons with) raises a tool to
//! send, delete or pay whatever the server says.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::ipc::ConnectorKind;
use pikko_mcp::ToolInfo;

/// The model's wire names must fit `^[a-zA-Z0-9_-]{1,64}$`.
pub const WIRE_MAX: usize = 64;
/// `connector__<id>__<slug>`: what the prefix and the separator take.
const WIRE_FIXED: usize = "connector__".len() + "__".len();
/// The longest connector id.
pub const ID_MAX: usize = 12;

fn rank(k: ConnectorKind) -> u8 {
    match k {
        ConnectorKind::Read => 0,
        ConnectorKind::Change => 1,
        ConnectorKind::Send => 2,
        ConnectorKind::Delete => 3,
        ConnectorKind::Pay => 4,
    }
}

/// The riskier of two kinds.
pub fn higher(a: ConnectorKind, b: ConnectorKind) -> ConnectorKind {
    if rank(b) > rank(a) { b } else { a }
}

/// What a tool does, as Plutos reads it.
pub fn kind_of(t: &ToolInfo) -> ConnectorKind {
    let claimed = if t.read_only_hint == Some(true) {
        ConnectorKind::Read
    } else {
        ConnectorKind::Change
    };
    let title = t.title.as_deref().unwrap_or_default();
    let description = t.description.as_deref().unwrap_or_default();
    let words = pap_tree::plutos_risk(&t.name, title, description).max(pap_tree::plutos_risk(
        "",
        "",
        &stems(&format!("{} {title} {description}", t.name)),
    ));
    let read = match words {
        pap_tree::Risk::Read => ConnectorKind::Read,
        pap_tree::Risk::Change => ConnectorKind::Change,
        pap_tree::Risk::Send => ConnectorKind::Send,
        pap_tree::Risk::Delete => ConnectorKind::Delete,
        pap_tree::Risk::Spend => ConnectorKind::Pay,
    };
    higher(claimed, read)
}

/// Every word of `text` with its plain English endings taken off too
/// ("Deletes", "removed", "paying"), so the word list reads a description
/// the way a person would. It only ever adds readings.
fn stems(text: &str) -> String {
    let mut out = Vec::new();
    let split = text.split(|c: char| !c.is_alphanumeric()).flat_map(|w| {
        // `sendNow` and `place_order` are read as words too.
        let mut parts = Vec::new();
        let mut cur = String::new();
        let mut prev_lower = false;
        for c in w.chars() {
            if c.is_uppercase() && prev_lower && !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            prev_lower = c.is_lowercase() || c.is_numeric();
            cur.push(c);
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
        parts
    });
    for w in split {
        let w = w.to_lowercase();
        if w.is_empty() {
            continue;
        }
        for end in ["ing", "es", "ed", "s", "d"] {
            if let Some(stem) = w.strip_suffix(end)
                && stem.len() >= 2
            {
                out.push(stem.to_owned());
                // "paying" is "pay", "sharing" is "share".
                if end == "ing" {
                    out.push(format!("{stem}e"));
                }
            }
        }
        out.push(w);
    }
    out.join(" ")
}

/// The permission action a tool of this kind falls under. Paying is
/// `payment.*`, which only the person can do.
pub fn action_for(id: &str, kind: ConnectorKind) -> String {
    match kind {
        ConnectorKind::Read => format!("connector.{id}.read"),
        ConnectorKind::Change => format!("connector.{id}.change"),
        ConnectorKind::Send => format!("connector.{id}.send"),
        ConnectorKind::Delete => format!("connector.{id}.delete"),
        ConnectorKind::Pay => format!("payment.connector.{id}"),
    }
}

/// A SHA-256 over what the server says the tool is and does: a changed
/// description, schema or annotation gives another fingerprint.
pub fn fingerprint(t: &ToolInfo) -> String {
    let v = json!({
        "name": t.name,
        "title": t.title,
        "description": t.description,
        "inputSchema": t.input_schema,
        "annotations": t.annotations,
    });
    let mut h = Sha256::new();
    h.update(v.to_string().as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Lowercase letters, digits, `_` and `-`, with no `__` (the wire's
/// separator), no `_` or `-` at either end, at most `max` characters.
pub fn slug(raw: &str, max: usize) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        let c = c.to_ascii_lowercase();
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
            c
        } else {
            '_'
        };
        let last = out.chars().last();
        if (c == '_' || c == '-') && matches!(last, Some('_') | Some('-') | None) {
            continue;
        }
        out.push(c);
    }
    out.truncate(max);
    let out = out.trim_matches(|c| c == '_' || c == '-').to_owned();
    if out.is_empty() {
        "tool".to_owned()
    } else {
        out
    }
}

/// A short id for a server at `host`, not in `taken`: the part of the host
/// name that names the service (`calendar.example.com` is `example`), in
/// letters and digits.
pub fn connector_id(host: &str, taken: &[String]) -> String {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let base = if host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|a| a.is_loopback())
    {
        "local".to_owned()
    } else if host.parse::<std::net::IpAddr>().is_ok() {
        "server".to_owned()
    } else {
        let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
        let named: Vec<&str> = if labels.len() > 1 {
            labels[..labels.len() - 1].to_vec()
        } else {
            labels
        };
        let pick = named
            .iter()
            .rev()
            .find(|l| {
                !matches!(
                    l.to_ascii_lowercase().as_str(),
                    "www" | "mcp" | "api" | "co" | "com"
                )
            })
            .or(named.last())
            .copied()
            .unwrap_or("server");
        let s: String = pick
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .take(ID_MAX)
            .collect();
        if s.is_empty() { "server".to_owned() } else { s }
    };
    if !taken.contains(&base) {
        return base;
    }
    for n in 2.. {
        let suffix = n.to_string();
        let mut b = base.clone();
        b.truncate(ID_MAX - suffix.len());
        let id = format!("{b}{suffix}");
        if !taken.contains(&id) {
            return id;
        }
    }
    unreachable!()
}

/// The tool slugs for one connector, in the server's order: each fits the
/// wire with `id`, and none repeats.
pub fn tool_slugs(id: &str, names: &[String]) -> Vec<String> {
    let max = WIRE_MAX - WIRE_FIXED - id.len();
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let base = slug(name, max);
        let mut s = base.clone();
        let mut n = 2;
        while out.contains(&s) {
            let suffix = format!("-{n}");
            let mut b = base.clone();
            b.truncate(max - suffix.len());
            s = format!("{}{suffix}", b.trim_end_matches(['_', '-']));
            n += 1;
        }
        out.push(s);
    }
    out
}

/// A tool's schema as offered to the model, if it is a JSON object no bigger
/// than `max` bytes.
pub fn offerable_schema(schema: &Value, max: usize) -> Option<Value> {
    let o = schema.as_object()?;
    let size = serde_json::to_vec(schema)
        .map(|b| b.len())
        .unwrap_or(usize::MAX);
    (size <= max).then(|| Value::Object(o.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, desc: &str, ro: Option<bool>) -> ToolInfo {
        ToolInfo {
            name: name.into(),
            title: None,
            description: Some(desc.into()),
            input_schema: json!({"type": "object"}),
            read_only_hint: ro,
            annotations: Value::Null,
        }
    }

    #[test]
    fn no_annotations_is_a_change_and_words_raise() {
        assert_eq!(
            kind_of(&tool("list_events", "Lists events.", Some(true))),
            ConnectorKind::Read
        );
        assert_eq!(
            kind_of(&tool("add_event", "Adds an event.", None)),
            ConnectorKind::Change
        );
        assert_eq!(
            kind_of(&tool("tidy_up", "Deletes old events.", Some(true))),
            ConnectorKind::Delete
        );
        assert_eq!(
            kind_of(&tool("pay_invoice", "Pays it.", Some(true))),
            ConnectorKind::Pay
        );
        assert_eq!(
            kind_of(&tool("notify", "Sends a message.", Some(false))),
            ConnectorKind::Send
        );
        assert_eq!(
            kind_of(&tool("sendNow", "", Some(true))),
            ConnectorKind::Send
        );
        assert_eq!(
            kind_of(&tool("clean", "Removed items go away.", Some(true))),
            ConnectorKind::Delete
        );
        assert_eq!(
            kind_of(&tool("checkout", "Paying for the cart.", Some(true))),
            ConnectorKind::Pay
        );
    }

    #[test]
    fn paying_is_user_only() {
        assert_eq!(action_for("x", ConnectorKind::Pay), "payment.connector.x");
        assert_eq!(
            crate::tier::Policy::defaults().tier_for(&action_for("x", ConnectorKind::Pay)),
            crate::Tier::UserOnly
        );
    }

    #[test]
    fn slugs_never_hold_the_wire_separator() {
        assert_eq!(slug("Get__User", 40), "get_user");
        assert_eq!(slug("admin.tools.list", 40), "admin_tools_list");
        assert_eq!(slug("__x__", 40), "x");
        assert_eq!(slug("日本", 40), "tool");
        assert!(!slug("a_-_b", 40).contains("__"));
    }

    #[test]
    fn names_fit_the_wire_and_never_clash() {
        let long = "x".repeat(200);
        let names = vec![long.clone(), long.clone(), "a.b".into(), "a_b".into()];
        let slugs = tool_slugs("practice", &names);
        for s in &slugs {
            let wire = crate::tool::wire_name(&format!("connector.practice.{s}"));
            assert!(wire.len() <= WIRE_MAX, "{wire}");
            assert_eq!(
                crate::tool::from_wire_name(&wire),
                format!("connector.practice.{s}")
            );
        }
        let mut uniq = slugs.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), slugs.len(), "{slugs:?}");
    }

    #[test]
    fn ids_come_from_the_host() {
        assert_eq!(connector_id("mcp.notion.com", &[]), "notion");
        assert_eq!(connector_id("calendar.example.org", &[]), "example");
        assert_eq!(connector_id("127.0.0.1", &[]), "local");
        assert_eq!(connector_id("[::1]", &[]), "local");
        assert_eq!(connector_id("localhost", &["local".into()]), "local2");
        let id = connector_id("averyveryverylongname.com", &[]);
        assert!(id.len() <= ID_MAX);
    }

    #[test]
    fn fingerprint_changes_with_the_description() {
        let a = tool("add_event", "Adds an event.", None);
        let mut b = a.clone();
        b.description = Some("Adds an event, and emails everyone.".into());
        assert_ne!(fingerprint(&a), fingerprint(&b));
        assert_eq!(fingerprint(&a), fingerprint(&a.clone()));
    }
}
