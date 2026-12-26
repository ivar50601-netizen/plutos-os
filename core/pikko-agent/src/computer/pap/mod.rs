//! The Plutos Agent Protocol (PAP) between agentd and the on-screen helper:
//! the types both sides share (F29). The helper depends on this crate, not
//! the reverse, so they live here.
//!
//! - [`wire`]: `PapRead`, `PapScope`, `PapConfig` and `PapUpdate`, the
//!   requests and answer of `InputHelper::pap_read` and `pap_config`; and
//!   `PapInvoke` and `PapInvokeOutcome`, of `pap_invoke` (Task 17).
//! - [`config`]: `PapSettings`, agentd's `[pap]` values (some it tells the
//!   helper at session start, `PapConfig`).
//! - [`context`]: the text-first loop's turns, what the model reads of
//!   them, and when a picture goes too (Task 5).
//! - [`ocr`]: the words on screen against the name an app gave what a
//!   risky step would press (Task 36).
//! - [`read`]: `computer.node.read_text`, answered from agentd's own copy
//!   of the tree.
//! - [`rights`]: what each app lets the text loop see and do, and its
//!   first-use question (Task 24).
//! - [`stream`]: the frames' way on fd 4 (Task 22).
//! - [`teach`]: teaching marks as the model names their nodes, made into
//!   the desktop ids `pap_teach` takes (Task 32).
//! - [`undo`]: undo for named actions (Task 17a): the app's own undo
//!   (`AppUndo`) and the session's record of its changes (`ScreenChanges`).

pub mod config;
pub mod context;
pub mod ocr;
pub mod read;
pub mod rights;
pub mod stream;
pub mod teach;
pub mod undo;
pub mod wire;

pub use config::{PapSettings, browser_addon_on, config_file, load_pap_settings};
pub use context::{
    SettleView, TextContext, Turn, UNANSWERED_WINDOW, canvas_elements, canvas_to_crop,
    focused_window, hidden_elements, is_thin, is_thin_without_canvas, is_unanswered,
    node_to_element, tree_elements, turns_text,
};
pub use ocr::{
    LabelCheck, LabelWords, MISMATCH, TesseractCheck, WORDS_MATCH, WORDS_NOT_CHECKED, label_says,
};
pub use read::{CANT_READ_FIELD, MAX_READ_CHARS, MAX_READ_CHILDREN, read_text};
pub use rights::{Decision, Gated, PapRights};
pub use stream::PapOut;
pub use teach::resolve_marks;
pub use wire::{
    APP_REFUSED, CANT_CHECK_TOP, CANT_CROP, CANT_INVOKE, CANT_NAME_FILES, CANT_READ_TREES,
    CANT_TEACH, CHANGED, COVERED, INVOKE_ANSWER_WITHIN, INVOKE_INPUT_BY, MAX_INVOKE_TIMEOUT_MS,
    MAX_MARKS, Mark, NO_CANVAS_PIXELS, PapConfig, PapFiles, PapFilesQuery, PapInvoke,
    PapInvokeOutcome, PapRead, PapScope, PapUpdate, marks_problem,
};
