//! The consumer side of the Plutos Agent Protocol (PAP): a mirror of each
//! surface's tree, field-level diffs between mirrors, and the short outline
//! lines the model reads.
//!
//! - [`Mirror`] applies frames (snapshots in parts, diffs, text deltas,
//!   settle and activated frames). Frames are untrusted: a bad one is
//!   refused whole and asks for a resync, and memory stays bounded by
//!   [`MAX_NODES`], [`MAX_TREE_BYTES`] and [`MAX_VALUE_BYTES`].
//! - [`diff`] turns two mirrors into one `Diff` body (the producer side);
//!   [`Mirror::to_snapshot`] turns one into snapshot parts.
//! - [`outline_line`], [`outline_diff`] and [`compact_outline`] write what
//!   the model reads, such as `~ [save] button "Save" enabled`; [`Refs`]
//!   names nodes `[key]` or `[#id]` and resolves the model's refs.
//! - [`Site`] is a web page's exact origin as its browser reports it
//!   (Task 44a): what a page's rights go by.
//! - [`waitfor`] reads wait-for conditions (`node save enabled`, `settled
//!   150`) and checks them with a [`Waiter`] on every applied frame.

mod card;
mod diff;
mod mirror;
mod node;
mod outline;
mod risk;
mod risk_words;
mod roles;
mod secret_words;
mod site;
pub mod waitfor;

pub use card::{hidden_card_spans, hide_card_numbers};
pub use diff::{diff, fits_in_one_frame};
pub use mirror::{Applied, MAX_HELD_BYTES, MAX_HELD_FRAMES, Mirror, MirrorError};
pub use node::{
    Action, Node, NodeValue, ParamSpec, RectI, Relation, RelationKind, Risk, Role, States,
    TextInfo, UndoKind,
};
pub use outline::{
    Change, ChildrenRead, DEFAULT_MAX_CHILDREN, DEFAULT_MAX_LINES, Refs, Shape, compact_outline,
    compact_outline_finding, is_element_id, outline_children, outline_diff, outline_line,
};
pub use risk::{
    MARK_CLOSE, MARK_OPEN, PageMarks, amount_words, has_words, in_word, leaves_site,
    link_destination, node_risk, page_marks, plutos_risk, readings, risk_in_other_languages,
    risk_in_spaced_languages, risk_name, risky_list_words, site_of, wire_text,
};
pub use roles::{is_control, role_name};
pub use secret_words::{
    CARD_AUTOCOMPLETE, CARD_WORDS, SECRET_WORDS, card_autocomplete, card_words_source,
    names_card_field, names_secret, secret_words_source,
};
pub use site::{
    BROWSERS, MAX_SITE_BYTES, NEVER_SHOW_SITES, SITE_READERS, Scripts, Site, WEB_APP_PREFIX,
    closed_frame_name, is_browser, never_shown_builtin, reads_sites,
};
pub use waitfor::{
    CANT_WAIT, Cond, Found, IdleMark, StateWord, WaitOutcome, WaitView, Waiter, parse, ref_id,
};

/// A mirror (or a pending snapshot) holds at most this many nodes. A frame
/// that would pass it is refused.
pub const MAX_NODES: usize = 100_000;
/// A mirror (or a pending snapshot) costs at most this many bytes: about
/// 320 a node plus its strings, value and lists, plus the action
/// descriptors and document paths.
pub const MAX_TREE_BYTES: usize = 64 * 1024 * 1024;
/// One node's text value is at most this many bytes (a 40-page essay is
/// about 300 kB).
pub const MAX_VALUE_BYTES: usize = 4 * 1024 * 1024;
/// A mirror holds at most this many action descriptors.
pub const MAX_ACTIONS: usize = 4_096;
/// A mirror keeps at most this many document paths.
pub const MAX_DOCUMENTS: usize = 256;
