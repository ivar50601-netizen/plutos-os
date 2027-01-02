//! Snapshot-update core: pure state, retention and status. No disk, no btrfs, no GRUB here.
pub mod backend;
pub mod bootreport;
pub mod chroot;
pub mod entries;
pub mod kept;
pub mod modes;
pub mod pikko_only;
pub mod retention;
pub mod schedule;
pub mod state;
pub mod status;

pub use bootreport::{BootReport, Note, collect, mark_clean_shutdown, note_for};
pub use pikko_only::WORDS_PIKKO_ONLY;
pub use retention::{HistoryRow, Retention, history, is_stale, retain, retain_with};
pub use state::{BootStep, Slot, Snap, SnapKind, confirm, on_boot};
pub use status::{
    ENABLED_MARKER, Outcome, STATUS_PATH, Safety, UpdateStatus, WORDS_DID_NOT_FINISH,
    WORDS_FELL_BACK, warn_security_pause, words_for,
};
