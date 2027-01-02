use serde::{Deserialize, Serialize};

/// Where a root snapshot is in its life. Matches Spike C's grubenv flow: `next_root` is
/// written last (Prepared; since plutos-os#743 by the orderly shutdown, not by `prepare`),
/// each start without a confirm adds a try, two tries use it up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Slot {
    Running,
    Prepared { id: String },
    Pending { id: String, tries: u8 },
    LastGood { id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapKind {
    Update,
    Major,
    PreConvert,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snap {
    pub id: String,
    pub kind: SnapKind,
    pub created_unix: u64,
    pub kernel: String,
    pub dpkg_status_sha: String,
    pub summary: String,
    /// sha256 of what was under `/etc` when the update was prepared: every name, its kind and,
    /// for a link, where it points (`backend::etc_names_sha`). Empty in records made before it
    /// existed; such an update counts as out of date.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub etc_names_sha: String,
}

/// Most starts a pending root gets before GRUB falls back (Spike C: max 2 tries).
pub const MAX_TRIES: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootStep {
    /// Start this slot state (the root to boot is the pending one, or the running one).
    Try(Slot),
    /// The pending root used up its tries: boot the last good root and record `FellBack`.
    FallBack { failed: String },
}

/// What one start does to the slot, before the root has confirmed itself.
pub fn on_boot(slot: &Slot) -> BootStep {
    match slot {
        Slot::Prepared { id } => BootStep::Try(Slot::Pending {
            id: id.clone(),
            tries: 1,
        }),
        Slot::Pending { id, tries } if *tries < MAX_TRIES => BootStep::Try(Slot::Pending {
            id: id.clone(),
            tries: tries + 1,
        }),
        Slot::Pending { id, .. } => BootStep::FallBack { failed: id.clone() },
        other => BootStep::Try(other.clone()),
    }
}

/// The booted root confirmed itself: it becomes the last good one.
pub fn confirm(slot: &Slot) -> Slot {
    match slot {
        Slot::Prepared { id } | Slot::Pending { id, .. } | Slot::LastGood { id } => {
            Slot::LastGood { id: id.clone() }
        }
        Slot::Running => Slot::Running,
    }
}
