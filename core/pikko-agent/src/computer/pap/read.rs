//! `computer.node.read_text` (Task 17, F40): a window of a long value, read
//! from agentd's own copy of the tree. It is `screen.read`, never reaches
//! the helper, and what it returns is screen text: fenced as untrusted.

use pap_tree::{Mirror, NodeValue, States};

use crate::guard::wrap_untrusted;

/// The most characters one read returns.
pub const MAX_READ_CHARS: u32 = 2000;
/// The most children one `computer.node.read_children` returns.
pub const MAX_READ_CHILDREN: u32 = 100;
/// What a read of a password box (or anything hidden) says.
pub const CANT_READ_FIELD: &str = "I can't read that field.";
/// What a read of a node that isn't in the tree says.
pub const NOT_THERE: &str = "I can't find that on screen.";
/// What a read of a node with no text says.
pub const NO_TEXT: &str = "There's no text there to read.";

/// Up to `len` characters (at most [`MAX_READ_CHARS`]) of node `id`'s value
/// from character `from`, fenced with `wrap_untrusted`. Past the end it is
/// empty. A secure node, a password field, and anything in a window the
/// helper hid are refused with [`CANT_READ_FIELD`].
pub fn read_text(m: &Mirror, id: u64, from: u32, len: u32) -> Result<String, &'static str> {
    read_window(m, id, from, len).map(|w| fence(&w))
}

/// Screen text fenced as untrusted, for the model.
pub fn fence(window: &str) -> String {
    wrap_untrusted("text on screen", window)
}

/// As [`fence`], for text of a web page on `site` (Task 44f): the fence
/// names it.
pub fn fence_from(window: &str, site: Option<&str>) -> String {
    match site {
        Some(site) => wrap_untrusted(
            &format!(
                "text on screen, from a web page on {}",
                crate::computer::rules::shown_site(site)
            ),
            window,
        ),
        None => fence(window),
    }
}

/// As [`read_text`], not yet fenced.
pub fn read_window(m: &Mirror, id: u64, from: u32, len: u32) -> Result<String, &'static str> {
    let n = m.node(id).ok_or(NOT_THERE)?;
    if n.is_secure() || hidden_above(m, id) {
        return Err(CANT_READ_FIELD);
    }
    let number;
    let text = match &n.value {
        Some(NodeValue::Text(t)) => t.as_str(),
        Some(NodeValue::Number(v)) => {
            number = v.to_string();
            number.as_str()
        }
        None => return Err(NO_TEXT),
    };
    Ok(text
        .chars()
        .skip(from as usize)
        .take(len.min(MAX_READ_CHARS) as usize)
        .collect())
}

/// True when `id` or a node above it is hidden.
fn hidden_above(m: &Mirror, id: u64) -> bool {
    super::super::rules::path_to(m, id)
        .iter()
        .any(|n| n.states.contains(States::HIDDEN))
}
