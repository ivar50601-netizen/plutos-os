//! The wire format of the Plutos Agent Protocol (PAP).
//!
//! - [`pb`]: the Protocol Buffers messages of `core/pap-schema/proto/pap-v1.proto`
//!   (generated into `src/gen/`, committed; `tests/regen.rs` keeps it current).
//! - [`Header`], [`Frame`], [`encode_frame`], [`decode_frame`]: the fixed
//!   28-byte header and the frame codec. Decoding is safe on hostile input:
//!   it never panics, refuses a body over the reader's limit before reading
//!   it, and refuses more than [`MAX_PART_NODES`] nodes a frame before
//!   decoding, so memory stays within a small multiple of the body limit
//!   (see [`decode_frame`]).
//! - [`split_snapshot`], [`encode_parts`]: snapshots in parts (at most 64 KiB
//!   and 2,000 nodes a frame), long values as text deltas inside the parts.
//! - [`StringTable`]: the per-stream table behind every `*_ref` field.
//! - [`frame_to_json`]: the JSON debug mirror (`pikko pap dump`).
//! - `ring` (Linux only): the sealed memfd ring that carries frames from a
//!   provider to the helper.

mod frame;
mod header;
mod json;
mod parts;
#[cfg(target_os = "linux")]
pub mod ring;
mod strings;

/// The generated Protocol Buffers types (package `plutos.pap.v1`).
#[rustfmt::skip]
#[allow(clippy::all, clippy::pedantic, missing_docs)]
#[path = "gen/plutos.pap.v1.rs"]
pub mod pb;

pub use frame::{Body, Frame, FrameKind, decode_frame, encode_body, encode_frame, encode_parts};
pub use header::{FrameError, HEADER_LEN, Header, MAGIC, SCHEMA_VERSION};
pub use json::frame_to_json;
pub use parts::split_snapshot;
pub use strings::{MAX_STRING_BYTES, MAX_STRING_TABLE_BYTES, MAX_STRINGS, StringTable};

/// No snapshot part's body is larger than this (bytes, header excluded).
pub const MAX_PART_BYTES: usize = 64 * 1024;
/// No snapshot part holds more nodes than this.
pub const MAX_PART_NODES: usize = 2_000;
/// A text value longer than this (bytes) is sent empty on its node and
/// follows as text deltas inside the snapshot's part sequence.
pub const LONG_VALUE_BYTES: usize = 32 * 1024;
/// The default ring size per surface. A config default, overridable by
/// `PLUTOS_PAP_RING_BYTES` for providers; never a constant in logic.
pub const DEFAULT_RING_BYTES: usize = 256 * 1024;

/// The bits of `Node.states`.
pub mod states {
    pub const ENABLED: u32 = 1 << 0;
    pub const FOCUSED: u32 = 1 << 1;
    pub const SELECTED: u32 = 1 << 2;
    pub const CHECKED: u32 = 1 << 3;
    pub const EXPANDED: u32 = 1 << 4;
    pub const BUSY: u32 = 1 << 5;
    pub const OFFSCREEN: u32 = 1 << 6;
    pub const SECURE: u32 = 1 << 7;
    pub const REQUIRED: u32 = 1 << 8;
    pub const INVALID: u32 = 1 << 9;
    /// Set by the helper only, on a window it hides whole or a web document
    /// it closes. The helper clears it in anything a provider sends.
    pub const HIDDEN: u32 = 1 << 10;
    /// Set by the provider on a node the agent may read but never act on;
    /// it covers everything under the node. No verb but scrolling is
    /// invoked there, and no input fallback, click or typing lands inside.
    pub const SEE_ONLY: u32 = 1 << 11;
    /// Set by the helper only, on a window whose app is not who it says:
    /// the app id the window gives itself differs from the one its unit
    /// (cgroup) names. Its window counts as unanswered (Task 24).
    pub const UNPROVEN: u32 = 1 << 12;
    /// Set by a web page's provider on a node whose name for the assistant
    /// is not the words the screen shows for it: acting on it asks first.
    pub const NAME_DIFFERS: u32 = 1 << 13;
}
