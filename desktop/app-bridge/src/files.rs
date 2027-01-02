//! What Files' calls answer with. Every location is a token the host issued;
//! nothing here carries a path (a name or a home-relative folder is text for
//! people, never something a call accepts back).

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PlaceKind {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Recent,
    Bin,
}

/// One place in Files' sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct Place {
    pub id: String,
    pub label: String,
    pub kind: PlaceKind,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct Crumb {
    pub label: String,
    pub token: String,
}

/// What a file is, for its icon and for sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum FileKind {
    Folder,
    Pdf,
    Document,
    Spreadsheet,
    Presentation,
    Image,
    Archive,
    Audio,
    Video,
    Text,
    Other,
}

/// One row of a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct Entry {
    pub token: String,
    /// Safe to show: bidi and control characters are already replaced.
    pub name: String,
    pub kind: FileKind,
    #[ts(type = "number")]
    pub size: u64,
    /// Unix seconds.
    #[ts(type = "number")]
    pub modified: i64,
    pub is_dir: bool,
    pub hidden: bool,
    /// A link whose target is outside home and drives.
    pub link_outside: bool,
    /// How many things a folder holds (hidden ones not counted); none for a
    /// file, and when it wasn't counted.
    pub items: Option<u32>,
}

/// One page of a folder (500 entries), or the matches of a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct Listing {
    pub crumbs: Vec<Crumb>,
    pub entries: Vec<Entry>,
    /// The `offset` to ask for the next page with, when there is one.
    pub next_offset: Option<u32>,
    /// A search or smart folder that stopped before it looked everywhere:
    /// which limit it reached. Then something not on the list may still be
    /// there. Always none for a folder's page.
    pub stopped: Option<SearchStop>,
}

/// Why a search or smart folder stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SearchStop {
    /// It took as long as a search may.
    Time,
    /// It looked at as many items as a search may.
    Items,
    /// There were folders deeper than a search goes.
    Depth,
    /// It found more than a list shows.
    Results,
}

/// The reply to `FilesOpen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum OpenReply {
    /// The file was handed to the program that opens it.
    Opened,
    /// A folder: the page shows it.
    Folder,
    /// A zip: nothing was opened. The page says what to do with it.
    Zip,
}

/// A program that can open a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct OpenWithApp {
    pub desktop_id: String,
    pub name: String,
}

/// The reply to an operation that changed things: plain words for the
/// person, and whether `FilesUndo` can take it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct FilesDone {
    pub message: String,
    /// How many items it changed.
    pub count: u32,
    /// How many could not be done (their reasons are in `message`).
    pub failed: u32,
    pub undoable: bool,
}

/// The reply to `FilesTrash`: a [`FilesDone`], and the items that stayed
/// where they are because their drive has no Bin. The page may offer to
/// delete exactly those for good (`FilesDeleteForever`), after asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct TrashDone {
    /// What went to the Bin, and why others couldn't; not a word about those
    /// in `no_bin`, which the page asks about itself.
    pub message: String,
    /// How many items went to the Bin.
    pub count: u32,
    /// How many did not (those in `no_bin` among them).
    pub failed: u32,
    pub undoable: bool,
    /// The tokens, as they were sent, of the items whose drive has no Bin.
    pub no_bin: Vec<String>,
    /// How many drives those are on ("This drive has no Bin" is for one).
    pub no_bin_drives: u32,
}

/// One item in the Bin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BinItem {
    pub token: String,
    pub name: String,
    /// The folder it came from, from `~` inside home.
    pub original_dir: String,
    /// Unix seconds; none when the Bin doesn't know.
    #[ts(type = "number | null")]
    pub deleted_at: Option<i64>,
    /// Days until it goes by itself; none while Plutos isn't sure of the date.
    pub goes_in_days: Option<u32>,
}

/// One change Plutos made to files that can still be undone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct MovedItem {
    pub change_id: Uuid,
    pub summary: String,
    /// "Today", "Yesterday", "3 days ago".
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BinListReply {
    pub items: Vec<BinItem>,
    pub moved: Vec<MovedItem>,
}

/// The reply to `FilesBinEmptyRequest`: the question to ask, in the host's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct BinEmptyAsk {
    pub count: u32,
    pub message: String,
    pub confirm: String,
    pub cancel: String,
}

/// The reply to `FilesPreview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum Preview {
    /// The start of the file (first 4 KB).
    Text {
        head: String,
    },
    /// A PNG of at most 512 px, at `pikko://app/files/thumb/<token>`.
    Image {
        thumb: String,
    },
    None {
        reason: String,
    },
    /// A zip: `FilesZipLook` says what is inside.
    Zip,
}

/// Files' deterministic smart folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SmartFolder {
    Recent,
    Pictures,
    Documents,
    LargeFiles,
}

/// One drive or network folder in Files' sidebar. Never a path or an address:
/// `token` is the host's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct DriveView {
    pub label: String,
    /// To browse it when `mounted`; to hand to `FilesMount` when not.
    pub token: String,
    pub mounted: bool,
    /// A stick or card that can be pulled out (the page shows Eject).
    pub removable: bool,
    /// A network folder (the page shows Disconnect, not Eject).
    pub network: bool,
}

/// The reply to `FilesZipLook`: what is inside a zip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ZipView {
    pub files: u32,
    /// Without the one that becomes the new folder.
    pub folders: u32,
    /// All files together, once they are out.
    #[ts(type = "number")]
    pub size: u64,
    /// The first few, in order, as they will lie in the new folder.
    pub names: Vec<String>,
}

/// The reply to `FilesZipExtract`, `FilesZipExtractTo` and `FilesCompress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ExtractReply {
    /// It runs, or waits its turn.
    Started,
    /// Nothing has started: this is asked first. The same call with `anyway`
    /// goes on.
    Ask { message: String },
    /// No folder was chosen.
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum JobState {
    Waiting,
    Running,
    Stopping,
}

/// A long job: how far it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct JobView {
    pub job: u32,
    pub state: JobState,
    /// "Extracting Goa trip.zip", "Compressing 3 items".
    pub title: String,
    /// Files that are done, of how many. Of none, while what goes into a zip
    /// is still being counted.
    pub files: u32,
    pub of: u32,
    /// By size, 0 to 100.
    pub percent: u32,
}

/// A long job that ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct JobEnd {
    pub job: u32,
    pub message: String,
    /// `FilesJobUndo` can take it back.
    pub undoable: bool,
    /// What it made, and the place that is in (a token `FilesList` takes).
    pub made: Option<Entry>,
    pub place: Option<String>,
    /// It is a new zip, and its name is ready to be changed.
    pub rename: bool,
}

/// The reply to `FilesJobs`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct JobsView {
    /// Running and waiting, in their order.
    pub jobs: Vec<JobView>,
    /// Each is given once.
    pub ended: Vec<JobEnd>,
}
