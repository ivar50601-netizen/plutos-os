//! What an app page may ask its host to do.
//!
//! Rules for every call added here (and in later tasks), the same as SP1's:
//! no field names a command, program, path or URL (files are tokens); no field
//! carries a secret; the variant name starts with its namespace and
//! `namespace()` maps it; integers only (no f32/f64); a u64 (a file offset)
//! is a plain number on the wire, never `bigint` (ruling P10).

use pikko_appsrc::Source;
use pikko_bridge::{AgentCard, Rect, WhereTs};
use pikko_ipc::Where;
pub use pikko_syscore::prefs::PrefKey;
use pikko_syscore::prefs::PrefValue as SysValue;

use crate::ai::{AiEvent, AiPapSwitches, AiPrefChoice, AiTierChoice};
use crate::apps::{DefaultKind, PermTable};
use crate::bluetooth::BtPromptView;
use crate::browser::TabOp;
use crate::calendar::{CalendarDraft, CalendarForm};
use crate::contacts::ContactForm;
use crate::displays::DisplayHeadView;
use crate::files::SmartFolder;
use crate::language::LangSource;
use crate::net::{HiddenSecurity, ProxyMode};
use crate::notify::NotifyRule;
use crate::power::Profile;
use crate::sound::AlertSound;
use crate::updates::{UpdateChannel, UpdateMode};
use pikko_syscore::shortcuts::ShortcutId;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// A built-in app with a web page. The Terminal is native and has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AppId {
    Calculator,
    /// People, their numbers and addresses.
    Contacts,
    Notes,
    Files,
    Viewer,
    Editor,
    /// "Make Pikko your desktop" (`pikko-app convert`, started by
    /// `pikko-convert`). Its only permission is the `convert` namespace.
    Convert,
    /// The hardware check (`pikko-app hwcheck`, opened once on the first live
    /// login). Its only permission is the `hw_check` namespace.
    HwCheck,
    // Sub-project 7. None of these may call the `Agent` namespace.
    Store,
    Docs,
    Sheets,
    Slides,
    Photos,
    Music,
    /// The template window every made app runs in (`pikko-app made <id>`).
    MadeApp,
    /// Decoded only by the separate `pikko-camera` binary, never by `pikko-app`.
    Camera,
    /// Settings (the backend library is `pikko-settings`).
    Settings,
    /// Plays the person's video files.
    Video,
    /// Office: one window with a Home page and a tab per open document,
    /// spreadsheet or presentation (`pikko-app office`). `pikko-app docs`,
    /// `sheets` and `slides` are aliases that run this app.
    Office,
    /// Events, kept as `.ics` files.
    Calendar,
    /// Plutos Browser's chrome (its own buttons). Decoded only by the separate
    /// `pikko-browser` binary, never by `pikko-app`.
    Browser,
}

impl AppId {
    /// The app's id on the bus and in its `.desktop` file.
    pub fn app_id(&self) -> &'static str {
        match self {
            AppId::Calculator => "org.pikkoos.Calculator",
            AppId::Contacts => "org.pikkoos.Contacts",
            AppId::Notes => "org.pikkoos.Notes",
            AppId::Files => "org.pikkoos.Files",
            AppId::Viewer => "org.pikkoos.Viewer",
            AppId::Editor => "org.pikkoos.Editor",
            AppId::Convert => "org.pikkoos.Convert",
            AppId::HwCheck => "org.pikkoos.HwCheck",
            AppId::Store => "org.pikkoos.AppStore",
            AppId::Docs => "org.pikkoos.Docs",
            AppId::Sheets => "org.pikkoos.Sheets",
            AppId::Slides => "org.pikkoos.Slides",
            AppId::Photos => "org.pikkoos.Photos",
            AppId::Music => "org.pikkoos.Music",
            AppId::MadeApp => "org.pikkoos.MadeApp",
            AppId::Camera => "org.pikkoos.Camera",
            AppId::Settings => "org.pikkoos.Settings",
            AppId::Video => "org.pikkoos.Video",
            AppId::Office => "org.pikkoos.Office",
            AppId::Calendar => "org.pikkoos.Calendar",
            AppId::Browser => "org.pikkoos.Browser",
        }
    }
}

/// The pages of Settings, by id, in the order the sidebar shows them. The
/// command line (`pikko-app settings --page <id>`) and the `open-page` action
/// accept only these.
pub const SETTINGS_PAGES: [&str; 21] = [
    "wifi",
    "bluetooth",
    "displays",
    "sound",
    "power",
    "printers",
    "appearance",
    "notifications",
    "ai",
    "connectors",
    "accounts",
    "language",
    "accessibility",
    "input",
    "apps",
    "storage",
    "updates",
    "security",
    "time",
    "about",
    "developers",
];

/// The words `pikko-app` runs an old app by (`pikko-app files`), its
/// aliases (`docs`, `sheets`, `slides`) included. The host's command line
/// knows no other old words, and apps-gen refuses an app in its own folder
/// whose command or alias is one of these.
pub const LEGACY_COMMANDS: [&str; 19] = [
    "calculator",
    "contacts",
    "notes",
    "files",
    "viewer",
    "editor",
    "convert",
    "hwcheck",
    "store",
    "office",
    "docs",
    "sheets",
    "slides",
    "photos",
    "music",
    "made",
    "settings",
    "calendar",
    "video",
];

/// One request from an app page: `{"id": 1, "body": {"call": "...", "args": {...}}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct AppEnvelope {
    /// Chosen by the page; the reply carries it back.
    pub id: u32,
    pub body: AppCall,
    /// Office only: which tab's editor sent this (the Office page relays its
    /// editors' calls and says whose they are). No other app may send it. At most [`MAX_OFFICE_TABS`] tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tab: Option<u8>,
}

/// The most editor tabs one Office window may have. A tab is an editor with
/// its own session in the host, so this bounds memory on small machines too.
pub const MAX_OFFICE_TABS: u8 = 24;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AppCall {
    /// The page has drawn its first frame and may be shown. The reply is
    /// `{"state": <text or null>}`: what `app_save_state` last kept for this
    /// window.
    AppReady,
    /// The window title (at most 120 characters).
    AppSetTitle {
        title: String,
    },
    /// The page asks to close its window.
    AppRequestClose,
    /// The page's state as text (at most 32 KB), kept by the host with the
    /// window. When the window's web process is released (the app is hidden)
    /// the page is gone, and the next `app_ready` reply hands this text back.
    AppSaveState {
        state: String,
    },
    /// For an app that draws the top of its window itself: which of its tabs
    /// the page shows now, 0 for the first. A click on one comes to the page
    /// as `{"event": "tab", "data": {"tab": 1}}`, and the page decides.
    AppSetTab {
        tab: u8,
    },
    /// PAP: the page's tree is starting (or starting again after the host
    /// refused a frame). The host forgets what it had from this page, and the
    /// reply is `{"on": bool}`: whether anyone observes the tree now. Every
    /// app may use the `Pap` calls but the hardware check and Convert.
    /// `token` is the page's own, made when it loaded and the same in each of
    /// its `pap_open`s: 1 to 64 letters, digits, `-` and `_`. Every
    /// `pap_invoke` comes with the token of the page it was sent to, so a page
    /// that has just reloaded refuses one meant for the page before.
    PapOpen {
        token: String,
    },
    /// PAP: this page's tree is gone (Office sends it, with the tab, when it
    /// closes a tab).
    PapClose,
    /// PAP: one frame of the page's tree (`desktop/ui/packages/app/src/pap`). The
    /// host checks it, encodes it and passes it on.
    PapFrame {
        frame: pap_page::PapPageFrame,
    },
    /// PAP: how an invoke the host sent (`pap_invoke`) went.
    PapResult {
        result: pap_page::PapPageResult,
    },
    /// Ask the assistant (Files only).
    AgentAsk {
        text: String,
    },
    /// Approve the card agentd showed, once.
    AgentApprove {
        id: Uuid,
    },
    AgentDecline {
        id: Uuid,
    },
    AgentUndo {
        change_id: Uuid,
    },
    /// Calculator: work out `expr` in Rust. The page never evaluates. The
    /// reply is a [`CalcEvalReply`]; a good answer is also added to the
    /// history the backend keeps.
    CalcEval {
        expr: String,
        mode: EvalMode,
        angle: Angle,
    },
    /// Calculator: convert a typed number. The reply is `{ text, error }`
    /// ([`CalcEvalReply`] with no history change).
    CalcConvert {
        category: ConvCategory,
        from: String,
        to: String,
        value: String,
    },
    /// Calculator: what was saved last (a [`CalcLoadReply`]). Asked at start
    /// and again after the app was hidden.
    CalcLoadState,
    /// Calculator: keep this (written to the app's state file). The history
    /// the page sends replaces the backend's, so Clear is one save.
    CalcSaveState {
        state: CalcState,
    },
    /// Calculator: how numbers are grouped here (a [`CalcGroupingReply`]).
    CalcGrouping,
    /// Contacts: who matches `query`, or everyone (a [`ContactsView`]).
    ContactsList {
        query: String,
    },
    /// Contacts: one person (a [`ContactView`]).
    ContactsGet {
        id: Uuid,
    },
    /// Contacts: adds or changes a person. This and the calls below that change something
    /// reply with a [`ContactsDone`].
    ContactsSave {
        person: Box<ContactForm>,
    },
    /// Contacts: what is typed so far, kept until it is saved, or nothing to forget it.
    ContactsDraft {
        person: Option<Box<ContactForm>>,
    },
    ContactsDelete {
        id: Uuid,
    },
    /// Contacts: asks for a `.vcf` file and shows who is in it (a
    /// [`crate::ContactsPreview`]). Nobody is added before `ContactsAdd`. Null when nothing
    /// was chosen.
    ContactsImport,
    /// Contacts: the same for the files it was opened with, once. Null when there are none.
    ContactsOpened,
    /// Contacts: adds who the preview `id` showed. Null when it was added already, or
    /// another one was shown since.
    ContactsAdd {
        id: Uuid,
    },
    /// Contacts: asks where to save everyone, or one person, as a `.vcf` file. Null when
    /// nothing was chosen.
    ContactsExport {
        id: Option<Uuid>,
    },
    /// Contacts: people who may be the same (a list of [`ContactsSame`]).
    ContactsDuplicates,
    ContactsMerge {
        ids: Vec<Uuid>,
    },
    /// Contacts: takes back the last change that isn't taken back yet.
    ContactsUndo,
    /// "Make Pikko your desktop" (the Convert app only): one of the fixed
    /// [`ConvertCall`]s. None carries a path, a command or a package name.
    Convert {
        call: ConvertCall,
    },
    /// The hardware check (the HwCheck app only): one of the fixed
    /// [`HwCall`]s. None carries a path, a command or any text.
    HwCheck {
        call: HwCall,
    },
    /// Notes: every note's title, pinned first (a [`NotesListReply`]). The
    /// first one after the app starts also says what start-up recovery kept.
    NotesList,
    /// Notes: one note's text (a [`NoteView`]).
    NotesGet {
        id: Uuid,
    },
    /// Notes: a new, empty note, written to disk at once so a draft always
    /// names a file that exists (a [`NoteView`]).
    NotesNew,
    /// Notes: the text as typed so far, kept in a draft (the page sends at
    /// most one every 300 ms). The host commits it to the note after 2 s
    /// without another, and says so with a [`NotesEvent::Saved`].
    NotesDraft {
        id: Uuid,
        body: String,
    },
    /// Notes: commit now (blur, pinning). The reply is a [`NoteView`].
    NotesSave {
        id: Uuid,
        body: String,
        pinned: bool,
    },
    /// Notes: move the note to the bin.
    NotesDelete {
        id: Uuid,
    },
    /// Notes: take a note back out of the bin (the 10 seconds Undo).
    NotesRestore {
        id: Uuid,
    },
    /// Notes: ask the assistant for a short summary of this note, once, when
    /// the person presses Summarise (a [`NotesSummary`]).
    NotesSummarise {
        id: Uuid,
    },
    /// Notes: the person's answer to "may this note go to the cloud?",
    /// asked the first time they press Summarise. Saved in the assistant's
    /// settings, where Settings > AI shows it and can change it.
    NotesCloudChoice {
        choice: NotesCloudChoice,
    },
    /// Notes: flip the check box on this line of the note (a [`NoteView`]).
    NotesToggleItem {
        id: Uuid,
        line: u32,
    },
    /// Files: the sidebar (a `Vec<Place>`).
    FilesPlaces,
    /// Files: one page of 500 entries of a folder (a [`Listing`]).
    FilesList {
        token: String,
        offset: u32,
    },
    /// Files: open a file with its default program; a folder is for the page
    /// to show (an [`OpenReply`]).
    FilesOpen {
        token: String,
    },
    /// Files: the programs that can open this file (a `Vec<OpenWithApp>`).
    FilesOpenWithList {
        token: String,
    },
    /// Files: open it with one of the programs `FilesOpenWithList` gave.
    FilesOpenWith {
        token: String,
        desktop_id: String,
    },
    /// Files: a new folder in `parent` (the new [`Entry`]).
    FilesNewFolder {
        parent: String,
        name: String,
    },
    /// Files: rename in place (the renamed [`Entry`]).
    FilesRename {
        token: String,
        name: String,
    },
    /// Files: Ctrl+C / Ctrl+X. Replaces what was held.
    FilesClipboardSet {
        items: Vec<String>,
        mode: PasteMode,
    },
    /// Files: paste what was held into `dest` (a [`FilesDone`]).
    FilesPaste {
        dest: String,
    },
    /// Files: a drag starts (the same payload as the clipboard's, held by the
    /// host so a drag between two Files windows works).
    FilesDragStart {
        items: Vec<String>,
        mode: PasteMode,
    },
    /// Files: dropped on `dest`. With no drag in progress it does nothing.
    FilesDrop {
        dest: String,
        copy: bool,
    },
    FilesDragEnd,
    /// Files: move to the Bin (a [`TrashDone`]).
    FilesTrash {
        tokens: Vec<String>,
    },
    /// Files: delete for good. Only in the Bin, or on a drive with no Bin.
    FilesDeleteForever {
        tokens: Vec<String>,
    },
    /// Files: take back the last thing done (a [`FilesDone`]).
    FilesUndo,
    /// Files: the Bin and "Moved by Pikko" (a [`BinListReply`]).
    FilesBinList,
    /// Files: put a Bin item back where it came from.
    FilesBinRestore {
        token: String,
    },
    /// Files: how many items Empty Bin would delete (a [`BinEmptyAsk`]).
    FilesBinEmptyRequest,
    /// Files: delete the items the last request counted.
    FilesBinEmptyConfirm,
    /// Files: the start of a file, or a small picture of it (a [`Preview`]).
    FilesPreview {
        token: String,
    },
    /// Files: names under this folder that contain `text` (a [`Listing`]).
    FilesSearch {
        token: String,
        text: String,
    },
    /// Files: a smart folder (a [`Listing`]).
    FilesSmart {
        which: SmartFolder,
    },
    /// Files: the drives and network folders (a `Vec<DriveView>`).
    FilesDrives,
    /// Files: mount a drive that is plugged in but not open yet (a
    /// [`DriveView`]). `token` is the one `FilesDrives` gave.
    FilesMount {
        token: String,
    },
    /// Files: eject a drive, or disconnect a network folder (a [`FilesDone`]).
    FilesEject {
        token: String,
    },
    /// Files: connect to a network folder (a [`DriveView`]). The one call
    /// that takes text the person typed: an `smb://`, `sftp://` or `davs://`
    /// address, without a password (the host asks for that in its own
    /// window, never in the page).
    FilesConnect {
        address: String,
    },
    /// Files: what is inside a zip (a [`ZipView`]). Nothing is taken out. A
    /// new look ends the one before.
    FilesZipLook {
        token: String,
    },
    /// Files: the zip is no longer the one that is chosen.
    FilesZipLookStop,
    /// Files: take everything out of a zip, into a new folder beside it, or
    /// in Downloads for one in a place Files can't show (an
    /// [`ExtractReply`]). `anyway`: the person read the question and said yes.
    FilesZipExtract {
        token: String,
        anyway: bool,
    },
    /// Files: the same, in the folder the person chooses in the system's own
    /// dialog.
    FilesZipExtractTo {
        token: String,
        anyway: bool,
    },
    /// Files: make a zip of these, beside the first one (an [`ExtractReply`],
    /// and never a question).
    FilesCompress {
        tokens: Vec<String>,
    },
    /// Files: this window's jobs, and those that ended since it last asked (a
    /// [`JobsView`]). The `files_jobs` event says when to ask.
    FilesJobs,
    FilesJobCancel {
        job: u32,
    },
    /// Files: take back what one job made, whatever was done since (a
    /// [`FilesDone`]).
    FilesJobUndo {
        job: u32,
    },
    /// Store: get the app list ready (`refresh all` in the module). The reply
    /// says which sources could not be reached (`{offline, snap_down}`).
    StoreRefresh,
    /// Store: one search over Ubuntu, the Snap Store, Flathub, made apps and
    /// pinned websites. `query` is at most 100 characters; at most 30 rows
    /// come back, each `{ default, others }`.
    StoreSearch {
        query: String,
    },
    /// Store: sizes, permission lines and whether the Snap service is
    /// installed first. `id` is checked with `AppRef::parse` before anything else.
    StoreDetail {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: what to show first: the app of the day, the picks of the week and
    /// the Snap Store's featured apps. Sources that can't be reached are said.
    StoreToday,
    /// Store: the most installed apps of one of Flathub's main categories
    /// (`game`, `office`, …), or `popular` for every category. Any other word
    /// is refused.
    StoreCategory {
        category: String,
    },
    /// Store: one app's own page: its description, release notes, version,
    /// publisher and licence, as plain text, and how many pictures it has.
    StorePage {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: that page's pictures, once they are on this computer
    /// (`pikko://app/store/picture/…`).
    StorePictures {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: popular apps of the kinds already installed, chosen on this
    /// computer (what is installed is never sent anywhere).
    StorePicked,
    /// Store: the most installed apps over the last month and the highest
    /// rated among them, of games or of every other kind. Any other word is
    /// refused.
    StoreCharts {
        #[ts(type = "\"games\" | \"apps\"")]
        kind: String,
    },
    /// Store: one app's star average and how many rated it, or null. The
    /// service is asked for every app's at once, never for this one's.
    StoreRating {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: new versions of popular apps, with their makers' own notes, and
    /// our own collections.
    StoreEvents,
    /// Store: ask to install. The question is shown on the shell's dock, never
    /// in this window; the outcome comes back as a store event.
    StoreInstall {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: ask to update an installed app (a dock question, which says what
    /// the new version may do that this one may not).
    StoreUpdate {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: the installed apps with a newer version.
    StoreUpdates,
    /// Store: open an installed app. The shell starts it, as the dock does.
    StoreOpen {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: keep an app in "Saved for later" (`on`), or take it out. The
    /// list is a file on this computer; the reply is the list.
    StoreSave {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
        on: bool,
    },
    /// Store: ask to remove an installed app (the same dock question).
    StoreRemove {
        #[ts(type = "\"apt\" | \"snap\" | \"flatpak\"")]
        source: Source,
        id: String,
    },
    /// Store: what is installed, and the pinned websites.
    StoreInstalled,
    /// Store: pin a website as an app. `site` is the one address the person
    /// types (the field is not called `url`); the module validates it. The
    /// name and address of a ready-made app that was removed put it back.
    StoreWebAppAdd {
        name: String,
        site: String,
    },
    /// Store: remove a pinned website (only a launcher Pikko made), or take
    /// a ready-made web app out of the launcher.
    StoreWebAppRemove {
        id: String,
    },
    /// Store: the apps Pikko made for the person.
    StoreMadeApps,
    /// Store: ask to remove a made app (a dock question).
    StoreMadeRemove {
        id: String,
    },
    /// Docs: open the document a host token names (a token from the launch
    /// arguments, the open dialog or the Files hand-off, never a path). The
    /// body comes back at `pikko://app/docs/body/<token>` (at most 5 MiB), with
    /// the document's pictures as `pikko://app/docs/asset/<sha256>`. The reply's
    /// `doc` names the document now open in the window: each call that saves,
    /// keeps or exports it carries that number, and is refused, with nothing
    /// written, once the window holds another one. A Word or other Office file
    /// is not imported: the reply says so and names the OnlyOffice hand-off
    /// instead.
    DocsOpen {
        token: String,
    },
    /// Docs: a new, blank, unsaved document (the same reply as `DocsOpen`).
    DocsNew,
    /// Docs: a new, unsaved document that starts from one of the templates
    /// shipped with Plutos (the same reply as `DocsOpen`; Save asks where to
    /// keep it). A template that is not a document is refused.
    DocsNewFromTemplate {
        template: OfficeTemplate,
    },
    /// Docs: start sending the editor's `Document` JSON up in chunks (the
    /// bridge cap is 64 KB; a chunk is at most 48 KB). `total` is the exact
    /// byte length of the whole text. The reply is `{ upload }`. Over 5 MiB is
    /// refused in plain words.
    DocsSaveBegin {
        doc: u32,
        total: u32,
    },
    /// Docs: chunk number `seq` (the first is 0) of an upload.
    DocsSaveChunk {
        doc: u32,
        upload: u32,
        seq: u32,
        text: String,
    },
    /// Docs: the upload is whole. The module assembles, parses, validates and
    /// writes the file the window's document lives in (chosen with
    /// `DocsSaveAs` the first time).
    DocsSaveEnd {
        doc: u32,
        upload: u32,
    },
    /// Docs: the upload is the autosave text; it goes to the window's draft
    /// slot, never to the document's file.
    DocsDraftEnd {
        doc: u32,
        upload: u32,
    },
    /// Docs: this window's draft is not needed any more (saved, or the person
    /// chose not to keep the changes).
    DocsDraftClear {
        doc: u32,
    },
    /// Docs: is there unsaved text kept from an earlier run whose owner is
    /// gone? (`{ found, message }`).
    DocsRecoverFind,
    /// Docs: open that kept text as a new, unsaved document.
    DocsRecoverTake,
    /// Docs: throw the kept text away (the person said so).
    DocsRecoverDrop,
    /// Docs: the page's turn to check its file against the disk (on focus and every two
    /// seconds while visible). `unsaved` is whether the page holds edits the file does not.
    /// The reply's `state` is `off`, `same`, `reloaded` (with the document, as `DocsOpen`),
    /// `ask` or `gone` (agent mode design 3.3).
    DocsLook {
        unsaved: bool,
    },
    /// Docs: the person chose to keep their edits over the file's change.
    DocsKeepMine {
        doc: u32,
    },
    /// Docs: the person chose the file as it now is over their unsaved edits (the reply is
    /// as `DocsOpen`).
    DocsTakeTheirs,
    /// Docs: the native Save As dialog. The place chosen is kept by the host
    /// for the next `DocsSaveEnd`; the reply is `{ name }` or `{ cancelled }`.
    DocsSaveAs {
        doc: u32,
    },
    /// Docs: the native open dialog for a picture. The module sniffs PNG or
    /// JPEG, keeps it and answers `{ asset, url }`.
    DocsAddImage {
        doc: u32,
    },
    /// Docs: the native open dialog for a document to open (Pikko's own, or an
    /// Office file, which `DocsOpen` then answers with the hand-off). The reply
    /// is `{ token, name }` for `DocsOpen`, or `{ cancelled }`.
    DocsPickOpen,
    /// Docs: the native open dialog for a file to describe a new document
    /// from; the reply is `{ token, name }` for `DocsMakeFromPrompt`.
    DocsPickSource,
    /// Docs: write a Word or PDF copy beside the saved document (never over
    /// another file). No assistant is involved.
    DocsExport {
        doc: u32,
        format: ExportFormat,
    },
    /// Docs: heavy editing in OnlyOffice, on a copy (see [`HandoffStep`]).
    DocsEditInOnlyOffice {
        step: HandoffStep,
    },
    /// Docs: ask the assistant to rewrite `selection` as `instruction` says.
    /// The reply is the suggestion as text with where it was worked out, or
    /// the assistant's plain refusal.
    DocsAsk {
        instruction: String,
        selection: String,
    },
    /// Docs: ask the assistant to make a new document from a description and
    /// at most five files, given as host tokens. Sending files to the cloud
    /// asks first, on the shell's dock.
    DocsMakeFromPrompt {
        prompt: String,
        sources: Vec<String>,
    },
    /// Sheets: open the workbook a host token names (launch argument, the open
    /// dialog or the Files hand-off, never a path). The workbook lives in the
    /// module; the reply is `{ name, saved, sheets: [{ name, rows, cols }] }`.
    SheetsOpen {
        token: String,
    },
    /// Sheets: a new, blank, unsaved workbook (the same reply as `SheetsOpen`).
    SheetsNew,
    /// Sheets: a new, unsaved workbook that starts from one of the templates
    /// shipped with Plutos (the same reply as `SheetsNew`). A template that
    /// is not a workbook is refused.
    SheetsNewFromTemplate {
        template: OfficeTemplate,
    },
    /// Sheets: the workbook this window already holds, when the page started
    /// again after being hidden (`{ open: false }` when there is none).
    SheetsCurrent,
    /// Sheets: set one cell to what the person typed. The module checks it
    /// again and works the formulas out in Rust. The reply is the list of
    /// cells whose shown value changed (the cell itself first), or
    /// `{ unsupported }` / an error in plain words, with nothing changed.
    /// `book` names the workbook it was typed in, as in `SheetsApply`.
    SheetsSetCell {
        book: u32,
        sheet: u32,
        row: u32,
        col: u32,
        input: String,
    },
    /// Sheets: how a cell's number is shown (`book` as in `SheetsSetCell`).
    SheetsSetFormat {
        book: u32,
        sheet: u32,
        row: u32,
        col: u32,
        #[ts(
            type = "\"general\" | \"number2\" | \"percent\" | \"rupee\" | \"rupee_lakh\" | \"date\""
        )]
        fmt: SheetFormat,
    },
    /// Sheets: the shown values of one window of cells, at most 60 rows by 30
    /// columns per call (the grid only ever draws what is visible).
    SheetsWindow {
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    },
    /// Sheets: write the workbook to its file (`SheetsSaveAs` chooses it the
    /// first time). `book`, here and in the calls below, as in `SheetsSetCell`.
    SheetsSave {
        book: u32,
    },
    /// Sheets: the native Save As dialog; `{ name }` or `{ cancelled }`.
    SheetsSaveAs {
        book: u32,
    },
    /// Sheets: the native open dialog; `{ token, name }` or `{ cancelled }`.
    SheetsPickOpen,
    /// Sheets: keep the unsaved workbook in this window's draft slot.
    SheetsAutosave {
        book: u32,
    },
    /// Sheets: the page's turn to check its file against the disk (on focus and every two
    /// seconds while visible). The reply's `state` is `off`, `same`, `reloaded` (with the
    /// workbook, as `SheetsOpen`), `ask` or `gone` (agent mode design 3.3).
    SheetsLook,
    /// Sheets: the person chose to keep their edits over the file's change.
    SheetsKeepMine {
        book: u32,
    },
    /// Sheets: the person chose the file as it now is over their unsaved edits (the reply is
    /// as `SheetsOpen`).
    SheetsTakeTheirs,
    /// Sheets: was a workbook kept from an earlier run (`{ found }`)?
    SheetsRecoverFind,
    /// Sheets: open the kept workbook as a new, unsaved one.
    SheetsRecoverTake,
    /// Sheets: throw the kept workbook away (the person said so).
    SheetsRecoverDrop,
    /// Sheets: write an Excel or PDF copy beside the saved workbook (never
    /// over another file). No assistant is involved.
    SheetsExport {
        book: u32,
        #[ts(type = "\"xlsx\" | \"pdf\"")]
        format: SheetExportFormat,
    },
    /// Sheets: heavy editing in OnlyOffice, on a copy (see [`HandoffStep`]).
    SheetsEditInOnlyOffice {
        step: HandoffStep,
    },
    /// Sheets: ask the assistant to change cells. The module sends the range
    /// (at most 20 KB as `row,col: input` lines) and checks every edit that
    /// comes back before the page sees it. The reply is `{ edits: [{ row,
    /// col, input, before }], where }` or `{ refused }`.
    SheetsAsk {
        instruction: String,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    },
    /// Sheets: apply a checked list of edits as one step (all or none, at most
    /// 500) to the workbook `book` names (its `book` when it was opened or
    /// made): refused when the window holds another one by then. The reply is
    /// the cells that changed.
    SheetsApply {
        book: u32,
        sheet: u32,
        edits: Vec<SheetEdit>,
    },
    /// Sheets: the charts of a sheet with their numbers worked out.
    SheetsCharts {
        sheet: u32,
    },
    /// Sheets: add a chart from A1 ranges typed by the person (`book` as in
    /// `SheetsApply`).
    SheetsChartAdd {
        book: u32,
        sheet: u32,
        #[ts(type = "\"bar\" | \"line\" | \"pie\"")]
        kind: SheetChartKind,
        title: String,
        values: String,
        labels: Option<String>,
    },
    /// Sheets: move or resize a chart: the cells it covers now (`chart` is its
    /// `id` in the reply of `SheetsCharts`, `book` as in `SheetsApply`).
    SheetsChartPlace {
        book: u32,
        sheet: u32,
        chart: u32,
        row: u32,
        col: u32,
        rows: u32,
        cols: u32,
    },
    /// Sheets: take a chart off its sheet.
    SheetsChartRemove {
        book: u32,
        sheet: u32,
        chart: u32,
    },
    /// Sheets: put back a chart that was taken off since the workbook was
    /// opened, for undo and redo.
    SheetsChartRestore {
        book: u32,
        sheet: u32,
        chart: u32,
    },
    /// Slides: open the deck a host token names (launch argument, the open
    /// dialog or the Files hand-off, never a path). The body comes back at
    /// `pikko://app/slides/body/<token>` (at most 5 MiB), with the deck's
    /// pictures as `pikko://app/slides/asset/<sha256>`. The reply's `doc` names
    /// the deck now open in the window, as `DocsOpen`'s does. A PowerPoint or
    /// other Office file is not imported: the reply names the OnlyOffice
    /// hand-off.
    SlidesOpen {
        token: String,
    },
    /// Slides: a new, blank, unsaved deck (the same reply as `SlidesOpen`).
    SlidesNew,
    /// Slides: a new, unsaved deck that starts from one of the templates
    /// shipped with Plutos (the same reply as `SlidesOpen`). A template that
    /// is not a deck is refused.
    SlidesNewFromTemplate {
        template: OfficeTemplate,
    },
    /// Slides: start sending the editor's `Deck` JSON up in chunks (a chunk is
    /// at most 48 KB). `total` is the exact byte length of the whole text. The
    /// reply is `{ upload }`; over 5 MiB is refused in plain words.
    SlidesSaveBegin {
        doc: u32,
        total: u32,
    },
    /// Slides: chunk number `seq` (the first is 0) of an upload.
    SlidesSaveChunk {
        doc: u32,
        upload: u32,
        seq: u32,
        text: String,
    },
    /// Slides: the upload is whole. The module assembles, parses, validates
    /// and writes the file the window's deck lives in (chosen with
    /// `SlidesSaveAs` the first time). The saved deck is also what a
    /// slideshow shows.
    SlidesSaveEnd {
        doc: u32,
        upload: u32,
    },
    /// Slides: the upload is the autosave text; it goes to the window's draft
    /// slot, never to the deck's file.
    SlidesDraftEnd {
        doc: u32,
        upload: u32,
    },
    /// Slides: this window's draft is not needed any more (the person chose not
    /// to keep the changes).
    SlidesDraftClear {
        doc: u32,
    },
    /// Slides: is there an unsaved deck kept from an earlier run whose owner is
    /// gone? (`{ found, message }`).
    SlidesRecoverFind,
    /// Slides: open that kept deck as a new, unsaved one (the same reply as
    /// `SlidesNew`, with `pictures_lost`).
    SlidesRecoverTake,
    /// Slides: throw the kept deck away (the person said so).
    SlidesRecoverDrop,
    /// Slides: the native Save As dialog; `{ name }` or `{ cancelled }`.
    SlidesSaveAs {
        doc: u32,
    },
    /// Slides: the native open dialog for a deck; `{ token, name }` or
    /// `{ cancelled }`.
    SlidesPickOpen,
    /// Slides: the native open dialog for a picture (PNG or JPEG); the module
    /// keeps it and answers `{ asset, url }`.
    SlidesAddImage {
        doc: u32,
    },
    /// Slides: the native open dialog for the document a deck is made from;
    /// the reply is `{ token, name }` for `SlidesFromDocument`.
    SlidesPickDocument,
    /// Slides: write a PowerPoint or PDF copy beside the saved deck (never
    /// over another file). No assistant is involved.
    SlidesExport {
        doc: u32,
        format: SlideExportFormat,
    },
    /// Slides: heavy editing in OnlyOffice, on a copy (see [`HandoffStep`]).
    SlidesEditInOnlyOffice {
        step: HandoffStep,
    },
    /// Slides: make a new deck from a document, named by a host token. The
    /// module resolves the token to a path only inside the one request to the
    /// assistant (`docs.create { kind: "deck" }`). Sending the document to the
    /// cloud asks first, on the shell's dock; with no model the template deck
    /// with placeholders is made on this device. The reply is `{ state }`:
    /// `done` with `{ token, name }`, or `waiting`, and a `made` event later.
    SlidesFromDocument {
        token: String,
    },
    /// Slides: start the slideshow at slide `from` (0-based) of the saved
    /// deck. The module tells the shell (`Shell1.SetPresenting(true)`) so
    /// notifications are held; the reply says how many slides there are.
    SlidesPresent {
        from: u32,
    },
    /// Slides: the slideshow is over (the shell is told `SetPresenting(false)`).
    SlidesEndPresent,
    /// Office Home: the recent Pikko documents, spreadsheets and
    /// presentations (newest first, at most 24), each with a token for the file
    /// and its kind. The reply is `{ files: [{ token, name, kind, modified }] }`
    /// (`kind` is `doc`, `sheet` or `slides`; `modified` is Unix seconds).
    OfficeRecent,
    /// Office Home: the open dialog for any file Office opens. The reply is
    /// `{ token, name, kind }` (`kind` is `doc`, `sheet`, `slides` or null for
    /// a file Office doesn't open), or `{ cancelled: true }`.
    OfficePickOpen,
    /// Office Home: the small picture of a recent file (a token `OfficeRecent`
    /// gave), as shapes and never as text. The reply is
    /// `{ state: "shown", picture }`, or `{ state: "none", why }` with `why`
    /// `big`, `gone`, `locked` or `broken` (see `pikko_office::preview`).
    OfficePreview {
        token: String,
    },
    /// Office: how many tabs have unsaved changes. While it is above 0 the
    /// host asks the page before it closes the window (the `close_requested`
    /// event) instead of closing it.
    OfficeDirty {
        count: u8,
    },
    /// Office: tab `tab` is closed for good (its number may be another file's
    /// next), so the host forgets what its editor had open and the text kept
    /// for it. `keep_draft`: the page never heard whether there was any unsaved
    /// text, so nobody was asked about it: it is kept for a later run. Office's
    /// own page sends it, never a tab, and never for a page that starts again.
    OfficeTabClosed {
        tab: u8,
        keep_draft: bool,
    },
    /// Photos: the library's groups, newest or biggest first (`{ groups: [{
    /// key, title, count, cover }], scan }`). `by` is place or month; a place
    /// group holds only photos with GPS near a known city, named from the
    /// offline places file.
    PhotosGroups {
        by: PhotoGroupBy,
    },
    /// Photos: one page of a group (`group` is `all` or a key `PhotosGroups`
    /// gave), at most 200 items: `{ items: [{ id, w, h, taken, name, thumb:
    /// "pikko://app/photos/thumb/<id>" }], total, scan }`.
    PhotosList {
        group: String,
        offset: u32,
        limit: u32,
    },
    /// Photos: open one photo in the viewer. The reply names the image the
    /// host serves at `pikko://app/photos/view/<id>` (long edge at most 2,400
    /// px) with its date and place text.
    PhotosOpen {
        #[ts(type = "number")]
        id: i64,
    },
    /// Photos: the edited photo as a small preview, served at
    /// `pikko://app/photos/preview/<id>` (nothing is written).
    PhotosEditPreview {
        #[ts(type = "number")]
        id: i64,
        edits: PhotoEdits,
    },
    /// Photos: write the edits as a new copy beside the photo; the original
    /// is never changed. The reply names the new copy.
    PhotosEditSave {
        #[ts(type = "number")]
        id: i64,
        edits: PhotoEdits,
    },
    /// Photos: move the photo to the Bin (never removes it). The Bin in Files
    /// restores it.
    PhotosDelete {
        #[ts(type = "number")]
        id: i64,
    },
    /// Photos: look through the Pictures folder again.
    PhotosRescan,
    /// Photos: stop the look-through; what was found stays.
    PhotosScanCancel,
    /// Music: the seven mixes, each with how many songs it holds now.
    /// Mixes are made on this device by rules over the library's tags.
    MusicMixes,
    /// Music: start one of the seven mixes. The engine is called directly;
    /// the page never goes through agentd.
    MusicPlayMix {
        mix: MixName,
    },
    /// Music: search the library (title, artist, album). `query` is at most
    /// 100 characters; the answer holds at most 100 songs.
    MusicSearch {
        query: String,
    },
    /// Music: play this song (a library number, never a path) and queue the
    /// results that were last listed after it.
    MusicPlay {
        #[ts(type = "number")]
        track: i64,
    },
    /// Music: pause.
    MusicPause,
    /// Music: carry on after a pause.
    MusicResume,
    /// Music: the next song in the queue.
    MusicNext,
    /// Music: the song before, or the start of this one a few seconds in.
    MusicPrevious,
    /// Music: jump to this many seconds into the song.
    MusicSeek {
        seconds: u32,
    },
    /// Music: volume, 0 to 100 percent.
    MusicVolume {
        percent: u8,
    },
    /// Music: what is playing now and the queue after it.
    MusicQueue,
    /// Music: shuffle the queue (the current song stays first) or put it back.
    MusicShuffle {
        on: bool,
    },
    /// Music: repeat mode for the queue.
    MusicRepeat {
        mode: Repeat,
    },
    /// Music: look through the Music folder again.
    MusicRescan,
    /// Calendar: what is on in `days` days from `from` (a [`crate::CalendarView`]).
    CalendarView {
        from: String,
        days: u8,
    },
    /// Calendar: one event (a [`crate::CalendarDetails`]).
    CalendarEvent {
        id: String,
    },
    /// Calendar: a new event, or with `id` a changed one (a [`crate::CalendarSaved`]). `once`:
    /// only this one of its repeats.
    CalendarSave {
        id: Option<String>,
        once: bool,
        draft: Box<CalendarDraft>,
    },
    CalendarDelete {
        id: String,
        once: bool,
    },
    /// Calendar: Undo, for what `CalendarDelete` took away.
    CalendarPutBack {
        id: String,
        once: bool,
    },
    /// Calendar: asks for a file and shows what adding it would do (a
    /// [`crate::CalendarPreview`], or null). Nothing is added before `CalendarAdd`.
    CalendarImport,
    /// Calendar: the same for the files it was opened with, once.
    CalendarOpened,
    /// Calendar: adds what the last preview showed (a [`crate::CalendarImported`], or null when
    /// none waits).
    CalendarAdd,
    /// Calendar: Undo, for the last import. What was changed since stays: words that say so, or
    /// null.
    CalendarTakeBack,
    /// Calendar: keeps what is typed so far until it is saved, or forgets it.
    CalendarKeep {
        form: Option<Box<CalendarForm>>,
    },
    /// Calendar: what was typed when it was closed (a [`crate::CalendarKept`], or null).
    CalendarKept,
    /// Camera: open the camera and show the preview. The camera is held only
    /// while the window is visible and the mode needs it.
    CameraStart,
    /// Camera: let the camera go (a video being recorded is finished first).
    CameraStop,
    /// Camera: switch between photo, video, scan and the call check.
    CameraMode {
        mode: CamMode,
    },
    /// Camera: take a photo, or start (and stop) a video.
    CameraShutter,
    /// Camera: grab a frame as the next page of a scan (`{ found: bool }`).
    CameraScanAdd,
    /// Camera: straighten and enhance the pages and save one PDF in Documents.
    CameraScanFinish {
        mode: ScanEnhance,
    },
    /// Camera: throw the pages grabbed so far away.
    CameraScanDiscard,
    /// Camera: the person answered "Keep scanning" to the close question
    /// (the `close_requested` event), so the window stays and the next close
    /// asks again.
    CameraCloseKept,
    /// Browser: the chrome has drawn; the reply is the `BrowserState`, and a
    /// `browser_state` event follows every change.
    BrowserReady,
    /// Browser: open what the person typed in the address bar: an address,
    /// or a search with the chosen engine (`? words` always searches). The
    /// one call that carries an address, because the person typed it: the
    /// browser opens only `http` and `https`, and searches for anything else.
    /// At most `MAX_BROWSER_INPUT_BYTES`.
    BrowserNavigate {
        input: String,
    },
    /// Browser: the front tab goes back a page.
    BrowserBack,
    /// Browser: the front tab goes forward a page.
    BrowserForward,
    /// Browser: load the front tab's page again.
    BrowserReload,
    /// Browser: stop loading the front tab's page.
    BrowserStop,
    /// Browser: where the page goes, in the window's logical pixels (the
    /// chrome's page area). The browser keeps the page view there.
    BrowserPageArea {
        rect: Rect,
    },
    /// Browser: start Firefox (the refusal screen's button). Nothing of the
    /// browser's goes with it.
    BrowserOpenFirefox,
    /// Browser: a change to the tab strip.
    BrowserTab {
        op: TabOp,
    },
    /// Browser: what to suggest under the address bar for `text`
    /// (`Vec<Suggestion>`, from this computer's history and bookmarks only).
    BrowserSuggest {
        text: String,
    },
    /// Browser: what the new tab page shows (`BrowserStart`, from this
    /// computer's history and bookmarks only).
    BrowserStart,
    /// Browser: the search engine chosen at first run (an id of the list the
    /// `browser_first_run` event gave).
    BrowserFirstRun {
        engine: String,
    },
    /// Browser: restart now to finish an update; the tabs come back.
    BrowserRestart,
    /// Browser: the answer to `browser_resend` ("Send the form again?") for
    /// the tab that asked.
    BrowserResend {
        send: bool,
    },
    /// Browser: a menu item (Task 45d). The menu itself opens in a small
    /// chrome view over the page, never in the page.
    BrowserMenu {
        item: crate::browser::MenuItem,
    },
    /// Browser: the star, and the bookmarks list.
    BrowserBookmark {
        op: crate::browser::BookmarkOp,
    },
    /// Browser: the downloads list.
    BrowserDownloads {
        op: crate::browser::DownloadOp,
    },
    /// Browser: find `text` in the front tab (the next match, or the one
    /// before with `backwards`); empty text closes the find bar.
    BrowserFind {
        text: String,
        backwards: bool,
    },
    /// Browser: the front tab's zoom, kept for its site (0.3 to 3.0).
    BrowserZoom {
        level: f64,
    },
    /// Browser: the person's answer to the site's question in the
    /// permission bar; `remember` keeps it for that exact site.
    BrowserPermission {
        allow: bool,
        remember: bool,
    },
    /// Browser (Task 45i): the answer to the save bar ("Save sign-in for
    /// <site>?"): "Save" or "Not now". It names nothing: the browser knows
    /// which page offered.
    BrowserSaveSignIn {
        save: bool,
    },
    /// Browser (Task 45i): the key icon in the address bar was clicked; the
    /// fill window opens for the front tab's site.
    BrowserKey,
    /// Browser (Task 45m): the assistant's `browser.open` verb. Opens `address`
    /// (a website's address: https, or http on this computer) in the front
    /// tab, or in a new tab after it. Answers `{"token": TOKEN}` for
    /// `browser.undo`. Never in a private window.
    BrowserOpen {
        address: String,
        new_tab: bool,
    },
    /// Browser (Task 45m): the assistant's `browser.download`: downloads
    /// `address` (a website's) into Downloads, as a click on a download
    /// link would. Never in a private window.
    BrowserDownload {
        address: String,
    },
    /// Browser (Task 45m): `browser.undo`, which takes back what a
    /// `browser.open` did, given the token it answered.
    BrowserUndo {
        token: String,
    },
    /// Made app: the value kept under `key` (`{"value": <json or null>}`).
    /// `key` is `^[a-z0-9_-]{1,40}$`; the host checks it.
    MadeDataGet {
        key: String,
    },
    /// Made app: keep `value` (at most 256 KB of JSON) under `key`.
    MadeDataSet {
        key: String,
        #[ts(type = "unknown")]
        value: serde_json::Value,
    },
    /// Made app: every key kept (`{"keys": [...]}`).
    MadeDataList,
    /// Made app: show a banner under the app's own name, only when its
    /// manifest has the notify capability. Plain text, at most 200 characters.
    MadeNotify {
        text: String,
    },
    /// Settings: one setting's value (a [`PrefValue`]). `pref` (not `key`: the
    /// bridge test bans secret-sounding field names) is one of the
    /// closed list; the page never names a schema or a key string.
    PrefsGet {
        pref: PrefKey,
    },
    /// Settings: change one setting. The host checks the value against the
    /// key's type and range before writing.
    PrefsSet {
        pref: PrefKey,
        value: PrefValue,
    },
    /// Settings, Wi-Fi: Wi-Fi on or off, the networks in range (a
    /// [`WifiListReply`]).
    NetWifiList,
    NetWifiSetEnabled {
        on: bool,
    },
    /// Join a network from the latest list. A password, if one is needed,
    /// is asked by the desktop's own prompt, never by the page.
    NetWifiConnect {
        token: String,
    },
    NetWifiForget {
        token: String,
    },
    /// Join a network that does not announce its name.
    NetWifiHidden {
        ssid: String,
        security: HiddenSecurity,
    },
    /// Wired links (a `Vec<LinkView>`).
    NetWiredList,
    /// Share this computer's connection. Turning it on asks for the
    /// password in the host's own window (8 characters or more).
    NetHotspotSet {
        on: bool,
        ssid: String,
    },
    /// VPN connections (a `Vec<LinkView>`).
    NetVpnList,
    NetVpnSet {
        token: String,
        on: bool,
    },
    /// The proxy setting now (a [`ProxyMode`]).
    NetProxyGet,
    NetProxySet {
        mode: ProxyMode,
    },
    /// Mark a saved network or a wired link as metered (or not).
    NetMeteredSet {
        token: String,
        on: bool,
    },
    /// Settings, Bluetooth: the adapter and the devices (a [`BtListReply`]).
    BtList,
    BtSetPowered {
        on: bool,
    },
    /// Look for devices (on, for 30 seconds at most) or stop.
    BtScan {
        on: bool,
    },
    /// Pair with a device of the latest list. The prompts that follow come
    /// as `bt_prompt` events.
    BtPair {
        token: String,
    },
    BtTrust {
        token: String,
        on: bool,
    },
    BtConnect {
        token: String,
    },
    BtDisconnect {
        token: String,
    },
    /// Forget a paired device.
    BtRemove {
        token: String,
    },
    /// The answer to a pairing prompt: `accept`, and `code` for the prompts
    /// that ask for a PIN or code typed here.
    BtAnswer {
        id: u32,
        accept: bool,
        code: Option<String>,
    },
    /// Settings, Displays: the screens plugged in and how they are laid out
    /// (a [`DisplaysReply`]).
    DisplaysList,
    /// A screen's top left corner after it was dragged. The host snaps it so
    /// the screens touch and never overlap.
    DisplaysSetLayout {
        head: String,
        x: i32,
        y: i32,
    },
    DisplaysMakeMain {
        head: String,
    },
    /// `mode_id` is one of the ids `DisplaysList` gave for that screen.
    DisplaysSetMode {
        head: String,
        mode_id: String,
    },
    /// The scale in thousandths (1500 is 1.5): 500 to 3000 in steps of 250.
    DisplaysSetScale {
        head: String,
        scale_milli: u32,
    },
    /// How a screen is used, at any time (not only on the first-plug card):
    /// its own part of the desktop, a copy of the main display, or the only
    /// screen on. Remembered for this set of screens like the card's answer.
    DisplaysSetUse {
        head: String,
        choice: pikko_bridge::PlugChoice,
    },
    /// Settings, Sound: the outputs, inputs and apps playing sound (a
    /// [`SoundReply`]).
    SoundList,
    /// The volume of the output in use, 0 to 100.
    SoundSetVolume {
        percent: u8,
    },
    /// `node` is an output the last `SoundList` gave.
    SoundSetOutput {
        node: u32,
    },
    /// `node` is an input the last `SoundList` gave.
    SoundSetInput {
        node: u32,
    },
    /// `node` is an app the last `SoundList` gave.
    SoundSetAppVolume {
        node: u32,
        percent: u8,
    },
    /// Starts or stops the microphone level meter. The host sends `mic_level`
    /// events while it is on, keeps no audio, and stops it after 10 seconds.
    SoundMicTest {
        on: bool,
    },
    /// Plays one alert sound once.
    SoundPlayAlert {
        which: AlertSound,
    },
    /// Settings, Power: the battery, the power profiles and whether
    /// "Restart into Windows" is offered (a [`PowerReply`]).
    PowerInfo,
    /// Switches to one of the profiles the last `PowerInfo` listed.
    PowerSetProfile {
        profile: Profile,
    },
    /// Restarts the computer into Windows. The page asks first; the host
    /// refuses when the boot loader has no Windows entry.
    PowerRestartIntoWindows,
    /// Settings, Accessibility: what this computer offers (an
    /// [`AccessReply`](crate::access::AccessReply)): whether the running
    /// compositor has sticky keys. Everything else on the page is a `PrefsSet`.
    AccessInfo,
    /// Settings, Appearance: the host opens its own picture chooser; the
    /// picture is checked, shrunk and copied into Pikko's wallpapers folder.
    /// Replies with the kept photo's host-issued name, or null when the
    /// person cancelled.
    WallpaperPickPhoto,
    /// The kept photos' host-issued names, in name order.
    WallpaperList,
    /// Deletes one kept photo (a name from `WallpaperList`).
    WallpaperRemovePhoto {
        name: String,
    },
    /// Saves the current look as a theme pack through the host's own save
    /// dialog. Replies with the saved file's name, or null on cancel.
    ThemeExport,
    /// Applies a theme pack the person picks in the host's own open dialog.
    /// Replies with the pack's name, or null on cancel.
    ThemeImport,
    /// Settings, AI & privacy: the assistant's state, saved choices, spend and
    /// tiers in one answer (an [`AiOverviewReply`](crate::ai::AiOverviewReply)).
    AiOverview,
    /// Moves one kind of action to a tier the page offers. agentd refuses a
    /// move of a user-only action and the page shows its words.
    AiSetTier {
        action: String,
        tier: AiTierChoice,
    },
    /// The "This device only" switch.
    AiSetDeviceOnly {
        on: bool,
    },
    /// Opens the host's own key window and sends what is typed straight to
    /// agentd. Replies with an [`AiKeyReply`](crate::ai::AiKeyReply) only.
    AiSetKey,
    /// Changes one saved choice.
    AiSetPref {
        pref: AiPrefChoice,
    },
    /// Opens the host's folder chooser; the folder picked is added to the
    /// folders the assistant may send to the cloud.
    AiAddCloudFolder,
    /// Takes the folder at this place in the last list away.
    AiRemoveCloudFolder {
        index: u32,
    },
    /// The never-show list (an [`AiNeverShowReply`](crate::ai::AiNeverShowReply)).
    AiNeverShowList,
    /// Saves the apps to add to the never-show list: ids of installed apps
    /// only. The built-in apps always stay.
    AiNeverShowSet {
        apps: Vec<String>,
    },
    /// "Suggest small apps for jobs I repeat": the switch, what was noticed
    /// and which jobs fill an app (an
    /// [`AiRepeatsReply`](crate::ai::AiRepeatsReply)).
    AiRepeats,
    /// The switch (off until the person turns it on). Replies like `AiRepeats`.
    AiRepeatsSet {
        on: bool,
    },
    /// Forgets what was noticed, every "don't suggest" and every job that
    /// fills an app. Replies like `AiRepeats`.
    AiRepeatsClear,
    /// The cloud log and what is using the camera and microphone now (an
    /// [`AiPrivacyReply`](crate::ai::AiPrivacyReply)).
    AiPrivacyDashboard,
    /// "Apps Plutos can see and use": each app's five switches (an
    /// [`AiPapReply`](crate::ai::AiPapReply)), read from `pap-rights.toml`.
    AiPapRights,
    /// Sets one app's five switches. Settings never writes the file: the
    /// shell does (`Shell1.SetRights`, its only writer). A never-shown app
    /// is refused. Replies like `AiPapRights`.
    AiPapSet {
        app_id: String,
        rights: AiPapSwitches,
    },
    /// Settings, Connectors: the services the assistant may use (an
    /// [`AiConnectorsReply`](crate::ai::AiConnectorsReply)).
    AiConnectorList,
    /// For developers, "Add a server by address": the host opens its own
    /// window for the address and a token (the page names neither), and
    /// agentd lists the server's tools. Replies like `AiConnectorList`, or
    /// null when the person cancelled.
    AiConnectorAdd,
    /// Removes a connector (an id from the list), its tools and its token.
    /// Replies like `AiConnectorList`.
    AiConnectorRemove {
        id: String,
    },
    /// Lets a connector's tools change things (each still asks), or takes
    /// that back. Replies like `AiConnectorList`.
    AiConnectorAllowChanges {
        id: String,
        on: bool,
    },
    /// Accepts what a connector's tools say they do now. Replies like
    /// `AiConnectorList`.
    AiConnectorRefresh {
        id: String,
    },
    /// "Control from your phone": the switch, the paired phones and where a
    /// pairing is (a [`PhoneInfoReply`](crate::phone::PhoneInfoReply)).
    PhoneInfo,
    /// The switch. Turning it on needs a relay and a phone page to be set up.
    PhoneSetOn {
        on: bool,
    },
    /// Starts a pairing: a new QR, good for five minutes (a
    /// [`PhoneQrReply`](crate::phone::PhoneQrReply)). Any earlier QR is dead.
    PhonePairStart,
    PhonePairCancel,
    /// The person taps Allow on the computer, for the code on screen.
    PhoneAllow {
        code: String,
    },
    /// Deny the phone that is asking (or let the two minutes run out).
    PhoneDeny,
    PhoneRemove {
        id: String,
    },
    /// Removes every phone and replaces the computer's key.
    PhoneRemoveAll,
    /// Settings, Notifications & Focus: the apps that can have a rule and
    /// each one's rule (a [`NotifyRulesReply`](crate::notify::NotifyRulesReply)):
    /// installed apps that have posted this session, pinned apps, and apps
    /// that already have a rule.
    NotifyRulesList,
    /// Gives one installed app a rule (the id comes from the last
    /// `NotifyRulesList`). Replies like `NotifyRulesList`.
    NotifyRuleSet {
        desktop_id: String,
        rule: NotifyRule,
    },
    /// Plays the alert sound that is chosen now, once.
    NotifyAlertPreview,
    /// Settings, Keyboard: the shortcuts that can be changed and their keys
    /// (an [`InputShortcutsReply`](crate::input::InputShortcutsReply)).
    InputShortcuts,
    /// Gives one shortcut new keys, in display form ("Super+Shift+L").
    /// Refused in plain words when another shortcut already uses them.
    /// Replies like `InputShortcuts`.
    InputSetShortcut {
        #[ts(type = "string")]
        id: ShortcutId,
        key: String,
    },
    /// Puts one shortcut back to its shipped keys. Replies like `InputShortcuts`.
    InputResetShortcut {
        #[ts(type = "string")]
        id: ShortcutId,
    },
    /// Puts every shortcut back to its shipped keys. Replies like `InputShortcuts`.
    InputResetAll,
    /// Settings, Apps: the default app for each kind and the apps that can
    /// be it (an [`AppsDefaultsReply`](crate::apps::AppsDefaultsReply)).
    AppsDefaultsList,
    /// Makes one of the listed apps the default for a kind. Replies like
    /// `AppsDefaultsList`.
    AppsDefaultSet {
        kind: DefaultKind,
        desktop_id: String,
    },
    /// The apps that start at sign-in (an
    /// [`AppsStartupReply`](crate::apps::AppsStartupReply)).
    AppsStartupList,
    /// Turns one installed app's start at sign-in on or off. Replies like
    /// `AppsStartupList`.
    AppsStartupSet {
        desktop_id: String,
        on: bool,
    },
    /// What each app may use: camera, microphone, location, notifications,
    /// screenshots (an [`AppsPermissionsReply`](crate::apps::AppsPermissionsReply)).
    AppsPermissions,
    /// Takes one app's permission away (never grants one). Replies like
    /// `AppsPermissions`.
    AppsRevoke {
        app_id: String,
        table: PermTable,
    },
    /// Settings, Language & region: the page as it stands (a
    /// [`LangInfoReply`](crate::language::LangInfoReply)).
    LangInfo,
    /// Sets the language of the person's own account (a locale from the
    /// installed list). Takes effect at the next sign-in. Replies like `LangInfo`.
    LangSetLanguage {
        locale: String,
    },
    /// Sets the region for dates, numbers and money (a locale from the
    /// installed list). Replies like `LangInfo`.
    LangSetRegion {
        locale: String,
    },
    /// Sets the keyboard layouts in order (layouts from the offered list;
    /// at least one). Replies like `LangInfo`.
    LangSetLayouts {
        sources: Vec<LangSource>,
    },
    /// Turns on exactly these installed input methods (none turns typing by
    /// sound off). Replies like `LangInfo`.
    LangSetIms {
        ids: Vec<String>,
    },
    /// Settings, Date & time: the page as it stands (a `TimeInfoReply`).
    TimeInfo,
    /// Sets the clock from the network or not (polkit asks through the
    /// session's agent). Replies like `TimeInfo`.
    TimeSetAuto {
        on: bool,
    },
    /// Sets the time zone (only a zone `zone1970.tab` lists). Replies like
    /// `TimeInfo`.
    TimeSetZone {
        zone: String,
    },
    /// Settings, About: an `AboutInfoReply`.
    AboutInfo,
    /// Settings, For developers: a `DevInfoReply`.
    DevInfo,
    /// Turns remote login (`ssh.service`) on or off; the page asks first.
    /// Replies like `DevInfo`.
    DevSetSsh {
        on: bool,
    },
    /// Sends the assistant the fixed ask "set up developer tools" through the
    /// ask bar. Carries no text.
    DevAskTools,
    /// Settings, Printers & scanners: the printers with their state and ink
    /// (a `PrintListReply`).
    PrintList,
    /// Makes a printer from the latest list the default. Replies like
    /// `PrintList`.
    PrintSetDefault {
        name: String,
    },
    /// Sets a printer from the latest list to A4 paper. Replies like
    /// `PrintList`.
    PrintSetA4 {
        name: String,
    },
    /// Looks for printers on the network (a `PrintDiscoverReply`).
    PrintDiscover,
    /// Adds a printer from the latest discovery (the page asks first).
    /// Replies like `PrintList`.
    PrintAdd {
        token: String,
    },
    /// Removes a printer from the latest list (the page asks first). Replies
    /// like `PrintList`.
    PrintRemove {
        name: String,
    },
    /// The scanners the computer can reach (a `ScanListReply`).
    ScanList,
    /// Scans one page from a scanner of the latest list and saves it as a PDF
    /// in Documents (a `ScanDoneReply`).
    ScanToPdf {
        token: String,
    },
    /// Settings, Storage & Bin: the disk, the drives and the old desktop row
    /// (a `StorageInfoReply`).
    StorageInfo,
    /// Asks the assistant to free up space, as the fixed ask "free up space"
    /// through the dock. Carries no text; the assistant asks first.
    StorageFreeUp,
    /// The Bin's item count and size (a `BinInfoReply`).
    StorageBinInfo,
    /// How many items Empty Bin would delete, with the exact question (a
    /// `BinEmptyAsk`). Remembers which, so nothing binned later is lost.
    StorageBinEmptyRequest,
    /// Deletes the items the last request counted (a `BinEmptyDone`).
    StorageBinEmptyConfirm,
    /// Settings, Security: firewall, disk encryption and Secure Boot, read
    /// only (a `SecurityInfoReply`).
    SecurityInfo,
    /// Settings, Updates & recovery: the page as it stands (an
    /// `UpdatesReply`).
    UpdatesInfo,
    /// Chooses how updates are installed. Replies like `UpdatesInfo`.
    UpdatesSetMode {
        mode: UpdateMode,
    },
    /// Sets the overnight window, whole hours; the start must be at least an
    /// hour before the end. Replies like `UpdatesInfo`.
    UpdatesSetWindow {
        from_hour: u8,
        to_hour: u8,
    },
    /// Goes back to before an installed update from the latest history (the
    /// page asks first; the computer restarts once). Replies like
    /// `UpdatesInfo`.
    UpdatesRollback {
        id: String,
    },
    /// Settings, Updates & recovery: which channel this computer follows and
    /// the installed version (an `UpdateChannelReply`).
    UpdatesChannelInfo,
    /// Follows the stable or the testing channel, as `pikko updates channel`
    /// does (the system asks for the person's password). Replies with an
    /// `UpdateChannelReply`.
    UpdatesSetChannel {
        channel: UpdateChannel,
    },
    /// Looks for updates and installs what is waiting, as `pikko updates
    /// now` does (the system asks for the person's password). Replies with
    /// an `UpdateChannelReply` whose `words` say what happened.
    UpdatesNow,
    /// Settings, Accounts: the people on this computer (an
    /// `AccountsListReply`).
    AccountsList,
    /// Changes the signed-in person's own full name (an `AccountsListReply`).
    AccountsSetName {
        name: String,
    },
    /// Opens the host's file chooser for a picture and sets it as the
    /// signed-in person's picture (an `AccountsListReply`; `null` if the
    /// person cancelled). The page never names a path.
    AccountsPickPicture,
    /// Opens the host's own three-field password window (current, new,
    /// repeat). The page carries no password and learns only a
    /// `PasswordChangeReply`; `null` if the person cancelled.
    AccountsChangePassword,
    /// Video player: how it stands (a [`crate::VideoView`]). Asked once the page can hear events.
    VideoState,
    /// The host's own file chooser; nothing changes if the person cancels.
    VideoOpen,
    VideoPlay {
        on: bool,
    },
    /// To `at` milliseconds.
    VideoSeek {
        #[ts(type = "number")]
        at: u64,
    },
    VideoVolume {
        percent: u8,
    },
    VideoMute {
        on: bool,
    },
    VideoSpeed {
        percent: u16,
    },
    VideoFullScreen {
        on: bool,
    },
    /// Which of the view's subtitles to show; `null` for none.
    VideoSubtitles {
        track: Option<u8>,
    },
    /// How much of the window's height the controls cover at its foot, in percent; 0 when hidden.
    VideoControls {
        covers: u8,
    },
    /// Viewer: the file this window was opened on (a [`ViewerInfoReply`]).
    /// There is no argument: the file came only as a launch argument, and the
    /// host holds it. The page can never name a path, and no call takes one.
    ViewerInfo,
    /// Viewer: one window of the file's text, starting at `offset` bytes (a
    /// [`ViewerChunk`]); 0 for the first, then the `next` the last one gave.
    ViewerText {
        // u64 in Rust (a file may be 200 MB); a plain number on the wire (ruling P10).
        #[ts(type = "number")]
        offset: u64,
    },
    /// Viewer: the PDF this window was opened on (a [`ViewerPdfInfoReply`]).
    /// Like `ViewerInfo` it has no argument; the reply carries the token the
    /// page reads the bytes from, at `pikko://app/viewer/doc/<token>`.
    ViewerPdfInfo,
    /// Viewer: opens this window's file in the text editor.
    ViewerEdit,
    /// Text editor: this window's text (an [`EditorView`]). No call names a file.
    EditorOpen,
    /// Text editor: puts `text` in place of `del` UTF-16 units at `at`.
    EditorChange {
        at: u32,
        del: u32,
        text: String,
    },
    /// Text editor: saves. `copy`: where the person chooses; `answers`: to what earlier tries asked.
    EditorSave {
        copy: bool,
        answers: Vec<EditorAnswer>,
    },
    /// Text editor: where `needle` is.
    EditorFind {
        needle: String,
        match_case: bool,
        whole_word: bool,
    },
    /// Text editor: replaces every match.
    EditorReplaceAll {
        needle: String,
        with: String,
        match_case: bool,
        whole_word: bool,
    },
    /// Text editor: opens a file the person chooses: here if the window is empty, else in another.
    EditorPick,
    /// Text editor: a new window with an empty text.
    EditorNew,
    /// Text editor: whether the file is still as it was read.
    EditorCheck,
    /// Text editor: the file changed. Goes on with the text here (`mine`), or gets the file's.
    EditorSettle {
        mine: bool,
    },
    /// Text editor: the page shows the file's text that `EditorSettle` gave, so goes on with it.
    EditorTake,
    /// Text editor: closes the window and lets its unsaved text go.
    EditorDiscard,
}

/// The Office-style copies an app can write beside a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ExportFormat {
    Docx,
    Pdf,
}

/// The copies Slides can write beside a deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SlideExportFormat {
    Pptx,
    Pdf,
}

/// The templates Office's Home offers under "From a template". The page names
/// one and nothing else: the files are Plutos's own, in the package, so no
/// path ever comes from a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum OfficeTemplate {
    /// A document: addresses, what it is about, what happens next.
    Letter,
    /// A document: about you, experience, skills.
    Cv,
    /// A spreadsheet: lines, subtotal, tax, total.
    Invoice,
    /// A spreadsheet: money in, money out, what is left.
    Budget,
    /// A slide deck: a short talk.
    Presentation,
    /// A document: introduction, arguments, conclusion.
    Essay,
}

impl OfficeTemplate {
    /// Every template, in the order Home shows them.
    pub const ALL: [OfficeTemplate; 6] = [
        OfficeTemplate::Letter,
        OfficeTemplate::Cv,
        OfficeTemplate::Invoice,
        OfficeTemplate::Budget,
        OfficeTemplate::Presentation,
        OfficeTemplate::Essay,
    ];

    /// The template's file name in the package's templates folder.
    pub fn file_name(self) -> &'static str {
        match self {
            OfficeTemplate::Letter => "letter.pikkodoc",
            OfficeTemplate::Cv => "cv.pikkodoc",
            OfficeTemplate::Invoice => "invoice.pikkosheet",
            OfficeTemplate::Budget => "budget.pikkosheet",
            OfficeTemplate::Presentation => "presentation.pikkoslides",
            OfficeTemplate::Essay => "essay.pikkodoc",
        }
    }

    /// What the new file is called until it is saved.
    pub fn title(self) -> &'static str {
        match self {
            OfficeTemplate::Letter => "Letter",
            OfficeTemplate::Cv => "CV",
            OfficeTemplate::Invoice => "Invoice",
            OfficeTemplate::Budget => "Budget",
            OfficeTemplate::Presentation => "Presentation",
            OfficeTemplate::Essay => "Essay",
        }
    }
}

/// The steps of the OnlyOffice hand-off. The page names a step and nothing
/// else; the module picks the file, the programs and their arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum HandoffStep {
    /// Is OnlyOffice offered here (x86_64) and is it installed?
    Check,
    /// Open a copy of the saved document in OnlyOffice (or say it is not installed).
    Open,
    /// Open the App store on OnlyOffice's page, where the normal install runs.
    Install,
}

/// The seven mixes Music makes, by the names the `org.pikkoos.Music1` door
/// also accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum MixName {
    RecentlyAdded,
    OnRepeat,
    Focus,
    Evening,
    Workout,
    Tamil,
    Hindi,
}

/// What the queue does at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum Repeat {
    Off,
    All,
    One,
}

/// What the Camera is for just now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum CamMode {
    Photo,
    Video,
    Scan,
    Call,
}

/// How a scanned page is cleaned up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ScanEnhance {
    Colour,
    Grey,
    Bw,
}

/// How Photos groups the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PhotoGroupBy {
    Place,
    Month,
}

/// A crop as hundredths of a percent of the rotated photo (0 to 10,000), so
/// no number on the wire is a fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PhotoCrop {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// The edits Photos can make, each of brightness, contrast and saturation
/// from -100 to 100. The module checks the ranges again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct PhotoEdits {
    pub rotate_quarters: u8,
    pub crop: Option<PhotoCrop>,
    pub brightness: i8,
    pub contrast: i8,
    pub saturation: i8,
    pub auto: bool,
}

/// How a Sheets cell's number is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SheetFormat {
    General,
    Number2,
    Percent,
    Rupee,
    RupeeLakh,
    Date,
}

/// The copies Sheets can write beside a workbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SheetExportFormat {
    Xlsx,
    Pdf,
}

/// The kinds of chart Sheets draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SheetChartKind {
    Bar,
    Line,
    Pie,
}

/// One cell edit (0-based row and column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct SheetEdit {
    pub row: u32,
    pub col: u32,
    pub input: String,
    /// The number format the cell gets with it, as Undo puts a cell back. Left out, the cell
    /// keeps its own (and one with none that is given a date shows it as a date).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fmt: Option<SheetFormat>,
}

/// A setting's value on the wire. Numbers with a fraction travel as whole
/// thousandths (`Milli(1250)` is 1.25), because a call carries integers only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PrefValue {
    Bool(bool),
    #[ts(type = "number")]
    Int(i64),
    /// Thousandths of the real value.
    #[ts(type = "number")]
    Milli(i64),
    Str(String),
}

impl PrefValue {
    /// The typed value the prefs library works with.
    pub fn to_sys(&self) -> SysValue {
        match self {
            PrefValue::Bool(b) => SysValue::Bool(*b),
            PrefValue::Int(n) => SysValue::Int(*n),
            PrefValue::Milli(m) => SysValue::Double(*m as f64 / 1000.0),
            PrefValue::Str(s) => SysValue::Str(s.clone()),
        }
    }

    pub fn from_sys(v: &SysValue) -> PrefValue {
        match v {
            SysValue::Bool(b) => PrefValue::Bool(*b),
            SysValue::Int(n) => PrefValue::Int(*n),
            SysValue::Double(x) => PrefValue::Milli((x * 1000.0).round() as i64),
            SysValue::Str(s) => PrefValue::Str(s.clone()),
        }
    }
}

/// What the host tells a Settings page on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum SettingsEvent {
    /// A setting changed somewhere other than this page.
    Pref {
        key: PrefKey,
        value: PrefValue,
    },
    /// agentd told the AI & privacy page something: list again.
    Ai(AiEvent),
    /// Networks appeared, went, or Wi-Fi changed: list again.
    Wifi,
    Wired,
    Vpn,
    Proxy,
    /// Bluetooth devices or the adapter changed: list again.
    Bt,
    /// A device wants to pair: show the prompt.
    BtPrompt(BtPromptView),
    /// That prompt is over (answered elsewhere, or timed out): close it.
    BtPromptEnd {
        id: u32,
    },
    /// The screens or their layout changed: the new list.
    Displays {
        heads: Vec<DisplayHeadView>,
        main: Option<String>,
    },
    /// How loud the microphone is now, 0 to 100 (while the mic test is on).
    MicLevel {
        percent: u8,
    },
}

/// One line of Notes' list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct NoteRow {
    pub id: Uuid,
    /// The first line of the note, at most 80 characters (empty for a blank note).
    pub title: String,
    /// Unix seconds; plain number on the wire.
    #[ts(type = "number")]
    pub updated: i64,
    pub pinned: bool,
}

/// What start-up recovery did for one note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct Recovered {
    pub id: Uuid,
    /// The title of the text that was replaced; empty when there was none
    /// (the note's file was gone and was made again from the draft).
    pub earlier_title: String,
    /// Whether `NotesGet` on this id carries the earlier text as `backup`.
    pub has_backup: bool,
}

/// The reply to `NotesList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct NotesListReply {
    pub notes: Vec<NoteRow>,
    pub recovered: Vec<Recovered>,
}

/// One note, as the editor shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct NoteView {
    pub id: Uuid,
    pub body: String,
    pub pinned: bool,
    #[ts(type = "number")]
    pub updated: i64,
    /// The text a start-up recovery replaced, for a read-only look.
    pub backup: Option<String>,
}

/// What the person chose about sending notes to the cloud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum NotesCloudChoice {
    /// Allow notes to be sent when Summarise is pressed.
    Allow,
    /// Never send a note; Summarise stays on this device.
    Never,
}

/// The reply to `NotesSummarise`. The words are the host's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum NotesSummary {
    /// The assistant's text and where it was worked out.
    Done {
        message: String,
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
    },
    /// The person has not yet said whether notes may go to the cloud.
    /// Nothing was sent. The page asks them, then presses Summarise again.
    NeedsConsent,
    /// The assistant wanted to do something instead; nothing was changed.
    Stopped { message: String },
    /// The assistant isn't running.
    Down { message: String },
}

/// What the host tells a Notes page on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum NotesEvent {
    /// The draft of this note was committed to its file (at Unix seconds).
    Saved {
        id: Uuid,
        #[ts(type = "number")]
        at: i64,
    },
}

/// The reply to `ViewerInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ViewerInfoReply {
    /// The file's name, cleaned for showing.
    pub name: String,
    /// The encoding the text is read as (empty for a binary file).
    pub encoding: String,
    /// The file is not text: nothing is shown and `ViewerText` has no text.
    pub binary: bool,
    /// The file's size in bytes.
    #[ts(type = "number")]
    pub size: u64,
}

/// The reply to `ViewerPdfInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ViewerPdfInfoReply {
    /// The file's name, cleaned for showing.
    pub name: String,
    /// What the page reads the bytes with: `pikko://app/viewer/doc/<token>`.
    pub token: String,
    /// The file's size in bytes.
    #[ts(type = "number")]
    pub size: u64,
}

/// The reply to `ViewerText`: one window of the file's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ViewerChunk {
    /// At most 2 MB of the file, cut on a character boundary; never markup.
    pub text: String,
    /// Where the next window starts, or null at the end of the file.
    #[ts(type = "number | null")]
    pub next: Option<u64>,
    /// Some bytes were not valid in the encoding and show as U+FFFD.
    pub lossy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum EditorLines {
    Unix,
    Windows,
    OldMac,
}

/// What a window's file is, or will be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct EditorFile {
    /// Cleaned for showing.
    pub name: String,
    /// It has a file: false until a new text is saved.
    pub saved: bool,
    pub encoding: String,
    pub lines: EditorLines,
    /// More than one kind of line ending: a save makes them all alike.
    pub mixed: bool,
    /// Some bytes couldn't be read and show as U+FFFD.
    pub lossy: bool,
}

/// The reply to `EditorOpen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct EditorView {
    pub file: EditorFile,
    /// The whole text, exactly as it is; never markup.
    pub text: String,
    pub unsaved: bool,
    /// The text was kept when the editor last stopped without saving it.
    pub kept: bool,
    /// Why the file this window was opened for isn't shown.
    pub problem: Option<String>,
}

/// The reply to `EditorChange`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct EditorChanged {
    /// How long the host's text is, in UTF-16 units.
    pub len: u32,
    pub unsaved: bool,
}

/// The reply to `EditorSave`. Those after `Cancelled` are questions: nothing was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum EditorSaved {
    Saved {
        file: EditorFile,
        unsaved: bool,
    },
    Cancelled,
    /// The file isn't UTF-8: keep its encoding?
    Encoding {
        encoding: String,
    },
    /// `ch`, on `line` (from 1), can't be stored in the file's encoding.
    Character {
        ch: String,
        line: u32,
        encoding: String,
    },
    /// Bytes that couldn't be read would be lost.
    Lossy,
    /// Another program changed the file.
    Changed,
    /// The file was moved or deleted.
    Gone,
    /// The person may not write to the file.
    ReadOnly,
}

/// What the person answered to an [`EditorSaved`] question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum EditorAnswer {
    KeepEncoding,
    Utf8,
    LoseBytes,
    Replace,
}

/// The reply to `EditorFind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct EditorFound {
    pub count: u32,
    /// Where each of the first 100,000 starts and ends, by turns, in UTF-16 units.
    pub at: Vec<u32>,
}

/// The reply to `EditorReplaceAll`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct EditorReplaced {
    pub count: u32,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum EditorDisk {
    Same,
    Changed,
    Gone,
}

/// What the host tells a text editor page on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum EditorEvent {
    /// Whether the copy of the unsaved text could be written; said when it changes.
    EditorDraft { ok: bool },
}

/// The Calculator's tabs. There is no currency tab (ruling 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum CalcTab {
    Standard,
    Scientific,
    Convert,
}

/// How `CalcEval` reads `%` and which functions it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum EvalMode {
    Standard,
    Scientific,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum Angle {
    Degrees,
    Radians,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ConvCategory {
    Length,
    Mass,
    Temperature,
    Volume,
    Area,
    Speed,
    Data,
}

/// One line of the Calculator's history, as shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct HistoryRow {
    pub expr: String,
    pub result: String,
}

/// What the Convert tab shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct ConvertState {
    pub category: ConvCategory,
    pub from: String,
    pub to: String,
    /// What was typed in the `from` field.
    pub value: String,
}

/// Everything the Calculator keeps between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalcState {
    pub mode: CalcTab,
    pub angle: Angle,
    /// Newest first, at most 30.
    pub history: Vec<HistoryRow>,
    pub convert: Option<ConvertState>,
}

/// The reply to `CalcEval` and `CalcConvert`: the answer as the person reads
/// it, or the plain words for what went wrong (then `text` is empty).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalcEvalReply {
    pub text: String,
    pub error: Option<String>,
    /// The backend's history after this call, newest first.
    pub history: Vec<HistoryRow>,
}

/// One unit the Convert tab offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct UnitView {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct UnitGroup {
    pub category: ConvCategory,
    pub units: Vec<UnitView>,
}

/// The reply to `CalcLoadState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalcLoadReply {
    /// `None` the first time (or when the file can't be read).
    pub state: Option<CalcState>,
    /// What each category offers; the units come from the engine, not the page.
    pub units: Vec<UnitGroup>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum GroupingView {
    Western,
    Indian,
}

/// The reply to `CalcGrouping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct CalcGroupingReply {
    pub grouping: GroupingView,
}

/// The group a call belongs to; permissions are granted per app and namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AppNs {
    App,
    Calc,
    /// Only Contacts'.
    Contacts,
    Notes,
    Files,
    Viewer,
    Editor,
    Agent,
    /// Only the Convert app's.
    Convert,
    /// Only the hardware check's.
    HwCheck,
    Store,
    Docs,
    Sheets,
    Slides,
    /// Office's own calls: the Home page's recent files and the window's
    /// unsaved count. Its editors' calls stay in `Docs`, `Sheets`, `Slides`.
    Office,
    Photos,
    Music,
    Calendar,
    MadeApp,
    Camera,
    /// Settings' own calls, and the namespaces each of its pages uses (every
    /// later Settings task adds its calls inside one of these).
    Settings,
    Prefs,
    Net,
    Bt,
    Sound,
    Display,
    Power,
    Notify,
    Apps,
    Lang,
    Wallpaper,
    Ai,
    Print,
    Storage,
    Account,
    Sys,
    Video,
    /// PAP's calls: the page's tree and its invoke results.
    Pap,
    /// Plutos Browser's chrome: its buttons and address bar. Only the browser's.
    Browser,
}

/// What the Convert app's page may ask for: a fixed list, mirroring
/// `pikko_convert::ui_backend::ConvertCall` one for one (the host maps each
/// to it). Nothing here names a path, a command, a package or a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum ConvertCall {
    Preflight,
    Start,
    Status,
    Undo,
    RemoveOldDesktop,
    Restart,
}

/// What the hardware check page may ask for: a fixed list, mirroring
/// `pikko_hwcheck::ui_backend::HwCall` one for one (the host maps each to
/// it). `SaveResults` carries nothing: the host saves what the last check
/// found, where the person chooses in its own window, so no path, URL or text
/// crosses from the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum HwCall {
    Run,
    RunSleepTest,
    SaveResults,
}

impl AppCall {
    pub fn namespace(&self) -> AppNs {
        match self {
            AppCall::AppReady
            | AppCall::AppSetTitle { .. }
            | AppCall::AppRequestClose
            | AppCall::AppSaveState { .. }
            | AppCall::AppSetTab { .. } => AppNs::App,
            AppCall::PapOpen { .. }
            | AppCall::PapClose
            | AppCall::PapFrame { .. }
            | AppCall::PapResult { .. } => AppNs::Pap,
            AppCall::AgentAsk { .. }
            | AppCall::AgentApprove { .. }
            | AppCall::AgentDecline { .. }
            | AppCall::AgentUndo { .. } => AppNs::Agent,
            AppCall::CalcEval { .. }
            | AppCall::CalcConvert { .. }
            | AppCall::CalcLoadState
            | AppCall::CalcSaveState { .. }
            | AppCall::CalcGrouping => AppNs::Calc,
            AppCall::ContactsList { .. }
            | AppCall::ContactsGet { .. }
            | AppCall::ContactsSave { .. }
            | AppCall::ContactsDraft { .. }
            | AppCall::ContactsDelete { .. }
            | AppCall::ContactsImport
            | AppCall::ContactsOpened
            | AppCall::ContactsAdd { .. }
            | AppCall::ContactsExport { .. }
            | AppCall::ContactsDuplicates
            | AppCall::ContactsMerge { .. }
            | AppCall::ContactsUndo => AppNs::Contacts,
            AppCall::Convert { .. } => AppNs::Convert,
            AppCall::HwCheck { .. } => AppNs::HwCheck,
            AppCall::NotesList
            | AppCall::NotesGet { .. }
            | AppCall::NotesNew
            | AppCall::NotesDraft { .. }
            | AppCall::NotesSave { .. }
            | AppCall::NotesDelete { .. }
            | AppCall::NotesRestore { .. }
            | AppCall::NotesSummarise { .. }
            | AppCall::NotesCloudChoice { .. }
            | AppCall::NotesToggleItem { .. } => AppNs::Notes,
            AppCall::FilesPlaces
            | AppCall::FilesList { .. }
            | AppCall::FilesOpen { .. }
            | AppCall::FilesOpenWithList { .. }
            | AppCall::FilesOpenWith { .. }
            | AppCall::FilesNewFolder { .. }
            | AppCall::FilesRename { .. }
            | AppCall::FilesClipboardSet { .. }
            | AppCall::FilesPaste { .. }
            | AppCall::FilesDragStart { .. }
            | AppCall::FilesDrop { .. }
            | AppCall::FilesDragEnd
            | AppCall::FilesTrash { .. }
            | AppCall::FilesDeleteForever { .. }
            | AppCall::FilesUndo
            | AppCall::FilesBinList
            | AppCall::FilesBinRestore { .. }
            | AppCall::FilesBinEmptyRequest
            | AppCall::FilesBinEmptyConfirm
            | AppCall::FilesPreview { .. }
            | AppCall::FilesSearch { .. }
            | AppCall::FilesSmart { .. }
            | AppCall::FilesDrives
            | AppCall::FilesMount { .. }
            | AppCall::FilesEject { .. }
            | AppCall::FilesConnect { .. }
            | AppCall::FilesZipLook { .. }
            | AppCall::FilesZipLookStop
            | AppCall::FilesZipExtract { .. }
            | AppCall::FilesZipExtractTo { .. }
            | AppCall::FilesCompress { .. }
            | AppCall::FilesJobs
            | AppCall::FilesJobCancel { .. }
            | AppCall::FilesJobUndo { .. } => AppNs::Files,
            AppCall::StoreRefresh
            | AppCall::StoreSearch { .. }
            | AppCall::StoreDetail { .. }
            | AppCall::StoreToday
            | AppCall::StoreCategory { .. }
            | AppCall::StorePage { .. }
            | AppCall::StorePictures { .. }
            | AppCall::StorePicked
            | AppCall::StoreCharts { .. }
            | AppCall::StoreRating { .. }
            | AppCall::StoreEvents
            | AppCall::StoreInstall { .. }
            | AppCall::StoreUpdate { .. }
            | AppCall::StoreUpdates
            | AppCall::StoreOpen { .. }
            | AppCall::StoreSave { .. }
            | AppCall::StoreRemove { .. }
            | AppCall::StoreInstalled
            | AppCall::StoreWebAppAdd { .. }
            | AppCall::StoreWebAppRemove { .. }
            | AppCall::StoreMadeApps
            | AppCall::StoreMadeRemove { .. } => AppNs::Store,
            AppCall::DocsOpen { .. }
            | AppCall::DocsNew
            | AppCall::DocsNewFromTemplate { .. }
            | AppCall::DocsSaveBegin { .. }
            | AppCall::DocsSaveChunk { .. }
            | AppCall::DocsSaveEnd { .. }
            | AppCall::DocsDraftEnd { .. }
            | AppCall::DocsDraftClear { .. }
            | AppCall::DocsLook { .. }
            | AppCall::DocsKeepMine { .. }
            | AppCall::DocsTakeTheirs
            | AppCall::DocsRecoverFind
            | AppCall::DocsRecoverTake
            | AppCall::DocsRecoverDrop
            | AppCall::DocsSaveAs { .. }
            | AppCall::DocsAddImage { .. }
            | AppCall::DocsPickOpen
            | AppCall::DocsPickSource
            | AppCall::DocsExport { .. }
            | AppCall::DocsEditInOnlyOffice { .. }
            | AppCall::DocsAsk { .. }
            | AppCall::DocsMakeFromPrompt { .. } => AppNs::Docs,
            AppCall::SheetsOpen { .. }
            | AppCall::SheetsNew
            | AppCall::SheetsNewFromTemplate { .. }
            | AppCall::SheetsCurrent
            | AppCall::SheetsSetCell { .. }
            | AppCall::SheetsSetFormat { .. }
            | AppCall::SheetsWindow { .. }
            | AppCall::SheetsSave { .. }
            | AppCall::SheetsSaveAs { .. }
            | AppCall::SheetsPickOpen
            | AppCall::SheetsAutosave { .. }
            | AppCall::SheetsLook
            | AppCall::SheetsKeepMine { .. }
            | AppCall::SheetsTakeTheirs
            | AppCall::SheetsRecoverFind
            | AppCall::SheetsRecoverTake
            | AppCall::SheetsRecoverDrop
            | AppCall::SheetsExport { .. }
            | AppCall::SheetsEditInOnlyOffice { .. }
            | AppCall::SheetsAsk { .. }
            | AppCall::SheetsApply { .. }
            | AppCall::SheetsCharts { .. }
            | AppCall::SheetsChartAdd { .. }
            | AppCall::SheetsChartPlace { .. }
            | AppCall::SheetsChartRemove { .. }
            | AppCall::SheetsChartRestore { .. } => AppNs::Sheets,
            AppCall::SlidesOpen { .. }
            | AppCall::SlidesNew
            | AppCall::SlidesNewFromTemplate { .. }
            | AppCall::SlidesSaveBegin { .. }
            | AppCall::SlidesSaveChunk { .. }
            | AppCall::SlidesSaveEnd { .. }
            | AppCall::SlidesDraftEnd { .. }
            | AppCall::SlidesDraftClear { .. }
            | AppCall::SlidesRecoverFind
            | AppCall::SlidesRecoverTake
            | AppCall::SlidesRecoverDrop
            | AppCall::SlidesSaveAs { .. }
            | AppCall::SlidesPickOpen
            | AppCall::SlidesAddImage { .. }
            | AppCall::SlidesPickDocument
            | AppCall::SlidesExport { .. }
            | AppCall::SlidesEditInOnlyOffice { .. }
            | AppCall::SlidesFromDocument { .. }
            | AppCall::SlidesPresent { .. }
            | AppCall::SlidesEndPresent => AppNs::Slides,
            AppCall::OfficeRecent
            | AppCall::OfficePickOpen
            | AppCall::OfficePreview { .. }
            | AppCall::OfficeDirty { .. }
            | AppCall::OfficeTabClosed { .. } => AppNs::Office,
            AppCall::PhotosGroups { .. }
            | AppCall::PhotosList { .. }
            | AppCall::PhotosOpen { .. }
            | AppCall::PhotosEditPreview { .. }
            | AppCall::PhotosEditSave { .. }
            | AppCall::PhotosDelete { .. }
            | AppCall::PhotosRescan
            | AppCall::PhotosScanCancel => AppNs::Photos,
            AppCall::MusicMixes
            | AppCall::MusicPlayMix { .. }
            | AppCall::MusicSearch { .. }
            | AppCall::MusicPlay { .. }
            | AppCall::MusicPause
            | AppCall::MusicResume
            | AppCall::MusicNext
            | AppCall::MusicPrevious
            | AppCall::MusicSeek { .. }
            | AppCall::MusicVolume { .. }
            | AppCall::MusicQueue
            | AppCall::MusicShuffle { .. }
            | AppCall::MusicRepeat { .. }
            | AppCall::MusicRescan => AppNs::Music,
            AppCall::CalendarView { .. }
            | AppCall::CalendarEvent { .. }
            | AppCall::CalendarSave { .. }
            | AppCall::CalendarDelete { .. }
            | AppCall::CalendarPutBack { .. }
            | AppCall::CalendarImport
            | AppCall::CalendarOpened
            | AppCall::CalendarAdd
            | AppCall::CalendarTakeBack
            | AppCall::CalendarKeep { .. }
            | AppCall::CalendarKept => AppNs::Calendar,
            AppCall::CameraStart
            | AppCall::CameraStop
            | AppCall::CameraMode { .. }
            | AppCall::CameraShutter
            | AppCall::CameraScanAdd
            | AppCall::CameraScanFinish { .. }
            | AppCall::CameraScanDiscard
            | AppCall::CameraCloseKept => AppNs::Camera,
            AppCall::BrowserReady
            | AppCall::BrowserNavigate { .. }
            | AppCall::BrowserBack
            | AppCall::BrowserForward
            | AppCall::BrowserReload
            | AppCall::BrowserStop
            | AppCall::BrowserPageArea { .. }
            | AppCall::BrowserOpenFirefox
            | AppCall::BrowserTab { .. }
            | AppCall::BrowserSuggest { .. }
            | AppCall::BrowserStart
            | AppCall::BrowserFirstRun { .. }
            | AppCall::BrowserRestart
            | AppCall::BrowserResend { .. }
            | AppCall::BrowserMenu { .. }
            | AppCall::BrowserBookmark { .. }
            | AppCall::BrowserDownloads { .. }
            | AppCall::BrowserFind { .. }
            | AppCall::BrowserZoom { .. }
            | AppCall::BrowserPermission { .. }
            | AppCall::BrowserSaveSignIn { .. }
            | AppCall::BrowserKey
            | AppCall::BrowserOpen { .. }
            | AppCall::BrowserDownload { .. }
            | AppCall::BrowserUndo { .. } => AppNs::Browser,
            AppCall::MadeDataGet { .. }
            | AppCall::MadeDataSet { .. }
            | AppCall::MadeDataList
            | AppCall::MadeNotify { .. } => AppNs::MadeApp,
            AppCall::PrefsGet { .. }
            | AppCall::PrefsSet { .. }
            | AppCall::AccessInfo
            | AppCall::InputShortcuts
            | AppCall::InputSetShortcut { .. }
            | AppCall::InputResetShortcut { .. }
            | AppCall::InputResetAll => AppNs::Prefs,
            AppCall::NetWifiList
            | AppCall::NetWifiSetEnabled { .. }
            | AppCall::NetWifiConnect { .. }
            | AppCall::NetWifiForget { .. }
            | AppCall::NetWifiHidden { .. }
            | AppCall::NetWiredList
            | AppCall::NetHotspotSet { .. }
            | AppCall::NetVpnList
            | AppCall::NetVpnSet { .. }
            | AppCall::NetProxyGet
            | AppCall::NetProxySet { .. }
            | AppCall::NetMeteredSet { .. } => AppNs::Net,
            AppCall::BtList
            | AppCall::BtSetPowered { .. }
            | AppCall::BtScan { .. }
            | AppCall::BtPair { .. }
            | AppCall::BtTrust { .. }
            | AppCall::BtConnect { .. }
            | AppCall::BtDisconnect { .. }
            | AppCall::BtRemove { .. }
            | AppCall::BtAnswer { .. } => AppNs::Bt,
            AppCall::DisplaysList
            | AppCall::DisplaysSetLayout { .. }
            | AppCall::DisplaysMakeMain { .. }
            | AppCall::DisplaysSetMode { .. }
            | AppCall::DisplaysSetScale { .. }
            | AppCall::DisplaysSetUse { .. } => AppNs::Display,
            AppCall::SoundList
            | AppCall::SoundSetVolume { .. }
            | AppCall::SoundSetOutput { .. }
            | AppCall::SoundSetInput { .. }
            | AppCall::SoundSetAppVolume { .. }
            | AppCall::SoundMicTest { .. }
            | AppCall::SoundPlayAlert { .. } => AppNs::Sound,
            AppCall::PowerInfo
            | AppCall::PowerSetProfile { .. }
            | AppCall::PowerRestartIntoWindows => AppNs::Power,
            AppCall::WallpaperPickPhoto
            | AppCall::WallpaperList
            | AppCall::WallpaperRemovePhoto { .. }
            | AppCall::ThemeExport
            | AppCall::ThemeImport => AppNs::Wallpaper,
            AppCall::AiOverview
            | AppCall::AiSetTier { .. }
            | AppCall::AiSetDeviceOnly { .. }
            | AppCall::AiSetKey
            | AppCall::AiSetPref { .. }
            | AppCall::AiAddCloudFolder
            | AppCall::AiRemoveCloudFolder { .. }
            | AppCall::AiNeverShowList
            | AppCall::AiNeverShowSet { .. }
            | AppCall::AiPrivacyDashboard
            | AppCall::AiRepeats
            | AppCall::AiRepeatsSet { .. }
            | AppCall::AiRepeatsClear
            | AppCall::AiPapRights
            | AppCall::AiPapSet { .. }
            | AppCall::AiConnectorList
            | AppCall::AiConnectorAdd
            | AppCall::AiConnectorRemove { .. }
            | AppCall::AiConnectorAllowChanges { .. }
            | AppCall::AiConnectorRefresh { .. }
            | AppCall::PhoneInfo
            | AppCall::PhoneSetOn { .. }
            | AppCall::PhonePairStart
            | AppCall::PhonePairCancel
            | AppCall::PhoneAllow { .. }
            | AppCall::PhoneDeny
            | AppCall::PhoneRemove { .. }
            | AppCall::PhoneRemoveAll => AppNs::Ai,
            AppCall::AppsDefaultsList
            | AppCall::AppsDefaultSet { .. }
            | AppCall::AppsStartupList
            | AppCall::AppsStartupSet { .. }
            | AppCall::AppsPermissions
            | AppCall::AppsRevoke { .. } => AppNs::Apps,
            AppCall::LangInfo
            | AppCall::LangSetLanguage { .. }
            | AppCall::LangSetRegion { .. }
            | AppCall::LangSetLayouts { .. }
            | AppCall::LangSetIms { .. } => AppNs::Lang,
            AppCall::NotifyRulesList
            | AppCall::NotifyRuleSet { .. }
            | AppCall::NotifyAlertPreview => AppNs::Notify,
            AppCall::TimeInfo
            | AppCall::TimeSetAuto { .. }
            | AppCall::TimeSetZone { .. }
            | AppCall::AboutInfo
            | AppCall::DevInfo
            | AppCall::DevSetSsh { .. }
            | AppCall::DevAskTools
            | AppCall::SecurityInfo
            | AppCall::UpdatesInfo
            | AppCall::UpdatesSetMode { .. }
            | AppCall::UpdatesSetWindow { .. }
            | AppCall::UpdatesRollback { .. }
            | AppCall::UpdatesChannelInfo
            | AppCall::UpdatesSetChannel { .. }
            | AppCall::UpdatesNow => AppNs::Sys,
            AppCall::AccountsList
            | AppCall::AccountsSetName { .. }
            | AppCall::AccountsPickPicture
            | AppCall::AccountsChangePassword => AppNs::Account,
            AppCall::StorageInfo
            | AppCall::StorageFreeUp
            | AppCall::StorageBinInfo
            | AppCall::StorageBinEmptyRequest
            | AppCall::StorageBinEmptyConfirm => AppNs::Storage,
            AppCall::PrintList
            | AppCall::PrintSetDefault { .. }
            | AppCall::PrintSetA4 { .. }
            | AppCall::PrintDiscover
            | AppCall::PrintAdd { .. }
            | AppCall::PrintRemove { .. }
            | AppCall::ScanList
            | AppCall::ScanToPdf { .. } => AppNs::Print,
            AppCall::VideoState
            | AppCall::VideoOpen
            | AppCall::VideoPlay { .. }
            | AppCall::VideoSeek { .. }
            | AppCall::VideoVolume { .. }
            | AppCall::VideoMute { .. }
            | AppCall::VideoSpeed { .. }
            | AppCall::VideoFullScreen { .. }
            | AppCall::VideoSubtitles { .. }
            | AppCall::VideoControls { .. } => AppNs::Video,
            AppCall::ViewerInfo
            | AppCall::ViewerText { .. }
            | AppCall::ViewerPdfInfo
            | AppCall::ViewerEdit => AppNs::Viewer,
            AppCall::EditorOpen
            | AppCall::EditorChange { .. }
            | AppCall::EditorSave { .. }
            | AppCall::EditorFind { .. }
            | AppCall::EditorReplaceAll { .. }
            | AppCall::EditorPick
            | AppCall::EditorNew
            | AppCall::EditorCheck
            | AppCall::EditorSettle { .. }
            | AppCall::EditorTake
            | AppCall::EditorDiscard => AppNs::Editor,
        }
    }
}

/// Whether app `a` may call namespace `ns`.
pub fn allowed(a: AppId, ns: AppNs) -> bool {
    // Every built-in app's page may publish its tree but the hardware
    // check's and Convert's, which get none. A made app is untrusted code: it
    // gets PAP rights with stage 3's.
    if ns == AppNs::Pap {
        return !matches!(a, AppId::HwCheck | AppId::Convert | AppId::MadeApp);
    }
    match a {
        AppId::Calculator => matches!(ns, AppNs::App | AppNs::Calc),
        AppId::Contacts => matches!(ns, AppNs::App | AppNs::Contacts),
        AppId::Notes => matches!(ns, AppNs::App | AppNs::Notes),
        AppId::Files => matches!(ns, AppNs::App | AppNs::Files | AppNs::Agent),
        AppId::Viewer => matches!(ns, AppNs::App | AppNs::Viewer),
        AppId::Editor => matches!(ns, AppNs::App | AppNs::Editor),
        // The convert bundle may make a ConvertCall and the host's own calls,
        // nothing else: no Files, Agent, Notes, Calc or Viewer call.
        AppId::Convert => matches!(ns, AppNs::App | AppNs::Convert),
        // The hardware check may make an HwCall and the host's own calls,
        // nothing else: no Files, Agent, Notes, Calc, Viewer or Convert call.
        AppId::HwCheck => matches!(ns, AppNs::App | AppNs::HwCheck),
        // Sub-project 7: `App` plus the app's own namespace and nothing else.
        // None of them allows `Agent`: a page can neither ask, approve,
        // decline nor undo through agentd, and there is no `AgentInvoke`
        // call at all. Tools are requested by the app's Rust module only.
        AppId::Store => matches!(ns, AppNs::App | AppNs::Store),
        AppId::Docs => matches!(ns, AppNs::App | AppNs::Docs),
        AppId::Sheets => matches!(ns, AppNs::App | AppNs::Sheets),
        AppId::Slides => matches!(ns, AppNs::App | AppNs::Slides),
        // Office is the union of Docs, Sheets and Slides and its own calls:
        // nothing else, and still no `Agent`. (The host further holds each
        // tab to the one editor namespace it first used.)
        AppId::Office => matches!(
            ns,
            AppNs::App | AppNs::Office | AppNs::Docs | AppNs::Sheets | AppNs::Slides
        ),
        AppId::Photos => matches!(ns, AppNs::App | AppNs::Photos),
        AppId::Music => matches!(ns, AppNs::App | AppNs::Music),
        AppId::Calendar => matches!(ns, AppNs::App | AppNs::Calendar),
        AppId::MadeApp => matches!(ns, AppNs::App | AppNs::MadeApp),
        AppId::Camera => matches!(ns, AppNs::App | AppNs::Camera),
        // The browser's chrome: its own calls and the app's. No `Agent`: the
        // assistant reaches pages through PAP and the helper, never here.
        AppId::Browser => matches!(ns, AppNs::App | AppNs::Browser),
        AppId::Settings => matches!(
            ns,
            AppNs::App
                | AppNs::Agent
                | AppNs::Settings
                | AppNs::Prefs
                | AppNs::Net
                | AppNs::Bt
                | AppNs::Sound
                | AppNs::Display
                | AppNs::Power
                | AppNs::Notify
                | AppNs::Apps
                | AppNs::Lang
                | AppNs::Wallpaper
                | AppNs::Ai
                | AppNs::Print
                | AppNs::Storage
                | AppNs::Account
                | AppNs::Sys
        ),
        AppId::Video => matches!(ns, AppNs::App | AppNs::Video),
    }
}

/// How Files pastes what was copied or cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum PasteMode {
    Copy,
    Move,
}

/// The reply to `AgentAsk`. Every app shows `Card` as the dock does; only
/// Files ever receives `Files`. (Adjacent tagging: `AgentCard` has its own
/// `kind` tag, which an internal tag here would collide with.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub enum AppAgentReply {
    Card(AgentCard),
    Files {
        message: String,
        #[ts(as = "Option<WhereTs>")]
        place: Option<Where>,
        results: Vec<FileResultView>,
        /// Results dropped because they were outside home and drives.
        hidden: u32,
    },
}

/// One file agentd found, as Files shows it: a host-issued token, never a path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/src/gen/apps/")]
pub struct FileResultView {
    pub token: String,
    pub name: String,
    pub folder: String,
    // u64/i64 in Rust; plain numbers on the wire (sizes and times fit in 2^53),
    // and `bigint` would break JSON.stringify in the page (ruling P10).
    #[ts(type = "number | null")]
    pub size: Option<u64>,
    #[ts(type = "number | null")]
    pub modified: Option<i64>,
}
