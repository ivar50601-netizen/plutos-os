//! Turning an app page's raw message into a checked [`AppEnvelope`].

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::calendar::{
    CalendarDraft, MAX_CALENDAR_DAYS, MAX_CALENDAR_ID, MAX_CALENDAR_NOTES, MAX_CALENDAR_PLACE,
    MAX_CALENDAR_REMINDERS, MAX_CALENDAR_TITLE, MAX_CALENDAR_ZONE,
};
use crate::call::{AppCall, AppEnvelope, AppId, AppNs, allowed};
use crate::contacts::MAX_CONTACTS_QUERY;
use crate::video::{MAX_VIDEO_SPEED, MIN_VIDEO_SPEED};
use pap_page::{MAX_PAP_MESSAGE_BYTES, PageError, PapPageFrame, same_shape};
use pikko_bridge::MAX_MESSAGE_BYTES;

/// What a made app's `made_data_set` message may take: a 256 KB value (as
/// JSON) and room for the envelope and the key.
pub const MAX_MADE_MESSAGE_BYTES: usize = 256 * 1024 + 1024;

/// The longest window title, in characters.
pub const MAX_TITLE_CHARS: usize = 120;
/// The longest saved page state, in bytes.
pub const MAX_STATE_BYTES: usize = 32 * 1024;

/// The longest expression, history line or unit field the Calculator sends,
/// in characters (the engine itself stops at 200).
pub const MAX_CALC_EXPR_CHARS: usize = 400;
/// The history rows the Calculator keeps.
pub const MAX_CALC_HISTORY: usize = 30;
/// The longest unit id or typed value in a conversion.
const MAX_CALC_FIELD_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    /// Over [`MAX_MESSAGE_BYTES`]; refused before any parsing.
    TooLarge,
    /// Not exactly one known call with exactly its fields (the text is for logs).
    Malformed(String),
    /// A real call, but not one this app may make.
    NotAllowed(AppNs),
}

impl AppError {
    /// Plain English for the failed `Reply` the host sends back.
    pub fn words(&self) -> String {
        match self {
            AppError::TooLarge => "That was too much to send at once.".into(),
            AppError::Malformed(_) => "I didn't understand that request.".into(),
            AppError::NotAllowed(_) => "This app can't do that.".into(),
        }
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::TooLarge => f.write_str("message too large"),
            AppError::Malformed(why) => write!(f, "malformed message: {why}"),
            AppError::NotAllowed(ns) => write!(f, "not allowed: {ns:?}"),
        }
    }
}

impl std::error::Error for AppError {}

/// A page's PAP frame or result refused by the page contract.
impl From<PageError> for AppError {
    fn from(e: PageError) -> AppError {
        AppError::Malformed(e.0)
    }
}

/// Decodes one message from app `a`: size first, then the exact shape, then
/// the app's permission for the call's namespace.
///
/// "Exact shape" is as in the shell's bridge: after a strict decode the value
/// is written back out and must equal the message as parsed, except that a
/// key whose value is `null` may be left out (JSON.stringify drops
/// `undefined`).
pub fn decode(a: AppId, raw: &str) -> Result<AppEnvelope, AppError> {
    let cap = max_message_bytes(a);
    let tabs = |t: u8| a == AppId::Office && t < crate::call::MAX_OFFICE_TABS;
    decode_as(raw, cap, tabs, |ns| allowed(a, ns))
}

/// The most bytes a message from app `a` may take before anything reads it.
/// Two messages may go over the usual cap ([`MAX_MESSAGE_BYTES`], which
/// every other call is held to once decoded): a made app's one value of up
/// to 256 KB (`made_data_set`, a made app only), and a PAP frame, a full
/// 64 KiB part with room for its envelope (`pap_frame`).
pub fn max_message_bytes(a: AppId) -> usize {
    if a == AppId::MadeApp {
        MAX_MADE_MESSAGE_BYTES
    } else {
        MAX_PAP_MESSAGE_BYTES
    }
}

/// [`decode`] for an app in its own folder (a framework app), whose own calls
/// its backend decodes: only the host's calls, `App` and `Pap`, are allowed
/// here, and no `tab` (that is Office's). `pap`: whether the app's page may
/// publish its tree; without it every `Pap` call is refused.
pub fn decode_shared(raw: &str, pap: bool) -> Result<AppEnvelope, AppError> {
    decode_as(
        raw,
        MAX_PAP_MESSAGE_BYTES,
        |_| false,
        |ns| ns == AppNs::App || (pap && ns == AppNs::Pap),
    )
}

/// The checks of [`decode`]: at most `cap` bytes, a `tab` only where `tab_ok`
/// says, a namespace only where `allowed` says.
fn decode_as(
    raw: &str,
    cap: usize,
    tab_ok: impl Fn(u8) -> bool,
    allowed: impl Fn(AppNs) -> bool,
) -> Result<AppEnvelope, AppError> {
    if raw.len() > cap {
        return Err(AppError::TooLarge);
    }
    let env: AppEnvelope = parse_exact(raw)?;
    let over = match env.body {
        AppCall::MadeDataSet { .. } => false,
        AppCall::PapFrame { .. } => raw.len() > MAX_PAP_MESSAGE_BYTES,
        _ => raw.len() > MAX_MESSAGE_BYTES,
    };
    if over {
        return Err(AppError::TooLarge);
    }
    if let Some(t) = env.tab
        && !tab_ok(t)
    {
        return Err(AppError::Malformed("no such tab".into()));
    }
    if let AppCall::OfficeDirty { count } = &env.body
        && *count > crate::call::MAX_OFFICE_TABS
    {
        return Err(AppError::Malformed("too many tabs".into()));
    }
    if let AppCall::OfficePreview { token } = &env.body
        && token.len() > 64
    {
        return Err(AppError::Malformed("token too long".into()));
    }
    if let AppCall::OfficeTabClosed { tab, .. } = &env.body
        && *tab >= crate::call::MAX_OFFICE_TABS
    {
        return Err(AppError::Malformed("no such tab".into()));
    }
    let ns = env.body.namespace();
    if !allowed(ns) {
        return Err(AppError::NotAllowed(ns));
    }
    if let AppCall::AppSetTitle { title } = &env.body
        && title.chars().count() > MAX_TITLE_CHARS
    {
        return Err(AppError::Malformed("title too long".into()));
    }
    if let AppCall::AppSaveState { state } = &env.body
        && state.len() > MAX_STATE_BYTES
    {
        return Err(AppError::Malformed("state too large".into()));
    }
    match &env.body {
        AppCall::PapFrame { frame } => pap_page::check_frame(frame)?,
        AppCall::PapResult { result } => pap_page::check_result(result)?,
        _ => {}
    }
    check_calc(&env.body)?;
    check_contacts(&env.body)?;
    check_files(&env.body)?;
    check_store(&env.body)?;
    check_docs(&env.body)?;
    check_editor(&env.body)?;
    check_sheets(&env.body)?;
    check_photos(&env.body)?;
    check_music(&env.body)?;
    check_calendar(&env.body)?;
    check_prefs(&env.body)?;
    check_video(&env.body)?;
    check_ai(&env.body)?;
    check_phone(&env.body)?;
    check_notify(&env.body)?;
    check_input(&env.body)?;
    check_accounts(&env.body)?;
    check_apps(&env.body)?;
    check_lang(&env.body)?;
    check_time(&env.body)?;
    check_print(&env.body)?;
    crate::browser::check_browser(&env.body)?;
    Ok(env)
}

/// The longest search text the Store takes, in characters.
pub const MAX_STORE_QUERY_CHARS: usize = 100;
/// The longest app id a Store call carries (a Flatpak id may be 200).
const MAX_STORE_ID_CHARS: usize = 200;
/// The most bytes of a typed website address a call may carry.
const MAX_STORE_SITE_BYTES: usize = 2_048;

/// The Store's size limits. The module checks the values themselves
/// (`AppRef::parse`, the website rules); this keeps a page from handing it a
/// huge string to look at.
fn check_store(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::StoreSearch { query } if query.chars().count() > MAX_STORE_QUERY_CHARS => {
            bad("search too long")
        }
        AppCall::StoreDetail { id, .. }
        | AppCall::StoreInstall { id, .. }
        | AppCall::StoreRemove { id, .. }
        | AppCall::StoreWebAppRemove { id }
        | AppCall::StoreMadeRemove { id }
            if id.chars().count() > MAX_STORE_ID_CHARS =>
        {
            bad("id too long")
        }
        AppCall::StoreWebAppAdd { name, site }
            if name.len() > 400 || site.len() > MAX_STORE_SITE_BYTES =>
        {
            bad("field too long")
        }
        _ => Ok(()),
    }
}

/// The longest typed instruction Docs takes, in characters (the module's own
/// limit is 1000; this keeps a page from handing it a huge string).
const MAX_DOCS_INSTRUCTION_CHARS: usize = 4_000;
/// The longest description for a new document, in characters (the tool's is 4000).
const MAX_DOCS_PROMPT_CHARS: usize = 16_000;
/// The longest selection Docs sends to be rewritten, in bytes (the tool's is 20 KB).
const MAX_DOCS_SELECTION_BYTES: usize = 40_000;
/// The most files a new document may be described from.
const MAX_DOCS_SOURCES: usize = 5;
/// The most bytes of one chunk of an upload (the assembler checks it again).
pub const MAX_DOCS_CHUNK_BYTES: usize = 48 * 1024;

/// Docs' size limits.
fn check_docs(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::DocsOpen { token } if token.chars().count() > 255 => bad("token too long"),
        AppCall::DocsSaveChunk { text, .. } if text.len() > MAX_DOCS_CHUNK_BYTES => {
            bad("chunk too large")
        }
        AppCall::DocsAsk {
            instruction,
            selection,
        } => {
            if instruction.chars().count() > MAX_DOCS_INSTRUCTION_CHARS {
                return bad("instruction too long");
            }
            if selection.len() > MAX_DOCS_SELECTION_BYTES {
                return bad("selection too large");
            }
            Ok(())
        }
        AppCall::DocsMakeFromPrompt { prompt, sources } => {
            if prompt.chars().count() > MAX_DOCS_PROMPT_CHARS {
                return bad("description too long");
            }
            if sources.len() > MAX_DOCS_SOURCES || sources.iter().any(|t| t.chars().count() > 255) {
                return bad("too many files");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The most text one `editor_change` carries, in bytes.
const MAX_EDITOR_TEXT_BYTES: usize = 48 * 1024;
/// The longest text the editor looks for, or puts in its place, in characters.
const MAX_EDITOR_FIND_CHARS: usize = 1_000;
/// One of each.
const MAX_EDITOR_ANSWERS: usize = 4;

fn check_editor(call: &AppCall) -> Result<(), AppError> {
    let long = |s: &String| s.chars().count() > MAX_EDITOR_FIND_CHARS;
    let why = match call {
        AppCall::EditorChange { text, .. } if text.len() > MAX_EDITOR_TEXT_BYTES => {
            "text too large"
        }
        AppCall::EditorSave { answers, .. } if answers.len() > MAX_EDITOR_ANSWERS => {
            "too many answers"
        }
        AppCall::EditorFind { needle, .. } if long(needle) => "search too long",
        AppCall::EditorReplaceAll { needle, with, .. } if long(needle) || long(with) => {
            "search too long"
        }
        _ => return Ok(()),
    };
    Err(AppError::Malformed(why.into()))
}

/// A `PrefsSet` whose value is the wrong kind, or out of the key's range or
/// choices, is refused here, before any backend sees it.
fn check_prefs(call: &AppCall) -> Result<(), AppError> {
    if let AppCall::PrefsSet { pref, value } = call
        && pikko_syscore::prefs::validate(*pref, &value.to_sys()).is_err()
    {
        return Err(AppError::Malformed("setting value".into()));
    }
    Ok(())
}

/// The longest model name, assistant name or action name the AI page sends,
/// in characters, and the most apps one never-show list may name.
const MAX_AI_FIELD_CHARS: usize = 100;
const MAX_AI_NEVER_SHOW: usize = 200;

/// Size limits for the AI & privacy page's text fields.
fn check_ai(call: &AppCall) -> Result<(), AppError> {
    use crate::ai::AiPrefChoice;
    let too_long = |s: &str| s.chars().count() > MAX_AI_FIELD_CHARS;
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::AiSetTier { action, .. } if too_long(action) => bad("action too long"),
        AppCall::AiSetPref {
            pref: AiPrefChoice::CloudModel(s) | AiPrefChoice::AssistantName(s),
        } if too_long(s) => bad("field too long"),
        AppCall::AiNeverShowSet { apps } => {
            if apps.len() > MAX_AI_NEVER_SHOW {
                return bad("too many apps");
            }
            if apps.iter().any(|a| a.chars().count() > 255) {
                return bad("app id too long");
            }
            Ok(())
        }
        AppCall::AiPapSet { app_id, .. } if app_id.is_empty() || app_id.len() > 255 => {
            bad("app id")
        }
        AppCall::AiConnectorRemove { id }
        | AppCall::AiConnectorAllowChanges { id, .. }
        | AppCall::AiConnectorRefresh { id }
            if !connector_id_ok(id) =>
        {
            bad("connector id")
        }
        _ => Ok(()),
    }
}

/// The Phone calls: the code is the four digits on screen, an id is a short
/// token the link service made.
fn check_phone(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::PhoneAllow { code }
            if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_digit()) =>
        {
            bad("code")
        }
        AppCall::PhoneRemove { id }
            if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            bad("phone id")
        }
        _ => Ok(()),
    }
}

/// The longest typed instruction Sheets takes, in characters.
const MAX_SHEETS_INSTRUCTION_CHARS: usize = 4_000;
/// The longest cell input a page may send, in bytes (the module checks the format's own limit).
const MAX_SHEETS_INPUT_BYTES: usize = 40_000;
/// The most edits one apply may carry (the tool's own limit).
pub const MAX_SHEETS_EDITS: usize = 500;
/// The most cells a window call may ask for.
pub const MAX_SHEETS_WINDOW_ROWS: u32 = 60;
pub const MAX_SHEETS_WINDOW_COLS: u32 = 30;

/// Sheets' size limits.
fn check_sheets(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::SheetsOpen { token } if token.chars().count() > 255 => bad("token too long"),
        AppCall::SheetsSetCell { input, .. } if input.len() > MAX_SHEETS_INPUT_BYTES => {
            bad("cell too large")
        }
        AppCall::SheetsWindow { rows, cols, .. }
            if *rows > MAX_SHEETS_WINDOW_ROWS || *cols > MAX_SHEETS_WINDOW_COLS =>
        {
            bad("window too large")
        }
        AppCall::SheetsAsk { instruction, .. }
            if instruction.chars().count() > MAX_SHEETS_INSTRUCTION_CHARS =>
        {
            bad("instruction too long")
        }
        AppCall::SheetsApply { edits, .. }
            if edits.len() > MAX_SHEETS_EDITS
                || edits.iter().any(|e| e.input.len() > MAX_SHEETS_INPUT_BYTES) =>
        {
            bad("too many edits")
        }
        AppCall::SheetsChartAdd {
            title,
            values,
            labels,
            ..
        } if title.chars().count() > 200
            || values.len() > 100
            || labels.as_ref().is_some_and(|l| l.len() > 100) =>
        {
            bad("field too long")
        }
        _ => Ok(()),
    }
}

/// A shortcut's keys are a handful of characters ("Ctrl+Alt+Shift+Backspace").
fn check_input(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::InputSetShortcut { key, .. } if key.len() > 64 => {
            Err(AppError::Malformed("shortcut keys too long".into()))
        }
        _ => Ok(()),
    }
}

/// A full name is a line of text, not a document.
fn check_accounts(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::AccountsSetName { name } if name.len() > 512 => {
            Err(AppError::Malformed("name too long".into()))
        }
        _ => Ok(()),
    }
}

/// Size limits for the Apps page's ids (a desktop id or a portal app id).
fn check_apps(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::AppsDefaultSet { desktop_id, .. } | AppCall::AppsStartupSet { desktop_id, .. }
            if desktop_id.len() > 255 =>
        {
            Err(AppError::Malformed("app id too long".into()))
        }
        AppCall::AppsRevoke { app_id, .. } if app_id.len() > 255 => {
            Err(AppError::Malformed("app id too long".into()))
        }
        _ => Ok(()),
    }
}

/// The most layouts or input methods one call may name, and the longest id.
const MAX_LANG_LIST: usize = 16;
const MAX_LANG_ID: usize = 128;

/// Size limits for the Language & region page's ids.
fn check_lang(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::LangSetLanguage { locale } | AppCall::LangSetRegion { locale }
            if locale.len() > MAX_LANG_ID =>
        {
            bad("locale too long")
        }
        AppCall::LangSetLayouts { sources } => {
            if sources.len() > MAX_LANG_LIST {
                return bad("too many layouts");
            }
            if sources.iter().any(|s| s.id.len() > MAX_LANG_ID) {
                return bad("layout too long");
            }
            Ok(())
        }
        AppCall::LangSetIms { ids } => {
            if ids.len() > MAX_LANG_LIST {
                return bad("too many input methods");
            }
            if ids.iter().any(|i| i.len() > MAX_LANG_ID) {
                return bad("input method too long");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The longest zone name one call may carry (the longest in `zone1970.tab`
/// is under 40).
const MAX_ZONE: usize = 64;

/// Size limit for the Date & time page's zone.
fn check_time(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::TimeSetZone { zone } if zone.len() > MAX_ZONE => {
            Err(AppError::Malformed("zone too long".into()))
        }
        _ => Ok(()),
    }
}

/// Calendar's size limits; its host reads the days.
fn check_calendar(call: &AppCall) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    let long = |id: &str| id.chars().count() > MAX_CALENDAR_ID;
    match call {
        AppCall::CalendarView { from, days }
            if from.len() != 10 || !(1..=MAX_CALENDAR_DAYS).contains(days) =>
        {
            bad("no such days")
        }
        AppCall::CalendarEvent { id }
        | AppCall::CalendarDelete { id, .. }
        | AppCall::CalendarPutBack { id, .. }
        | AppCall::CalendarSave { id: Some(id), .. }
            if long(id) =>
        {
            bad("id too long")
        }
        AppCall::CalendarSave { draft, .. } => check_event(draft, MAX_CALENDAR_NOTES),
        AppCall::CalendarKeep { form: Some(form) } => {
            if form.id.as_deref().is_some_and(long) {
                return bad("id too long");
            }
            // Notes that are too long to save are still kept.
            check_event(&form.draft, usize::MAX)
        }
        _ => Ok(()),
    }
}

fn check_event(draft: &CalendarDraft, most_notes: usize) -> Result<(), AppError> {
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    let long = |text: &str, most: usize| text.chars().count() > most;
    let no_day = |day: &str| day.len() != 10;
    if long(&draft.title, MAX_CALENDAR_TITLE)
        || long(&draft.place, MAX_CALENDAR_PLACE)
        || long(&draft.notes, most_notes)
        || long(&draft.zone, MAX_CALENDAR_ZONE)
        || draft.reminders.len() > MAX_CALENDAR_REMINDERS
    {
        return bad("event too long");
    }
    if no_day(&draft.first) || no_day(&draft.last) || draft.until.as_deref().is_some_and(no_day) {
        return bad("no such day");
    }
    if draft.start >= 1440 || draft.end > 1440 {
        return bad("no such time");
    }
    Ok(())
}

/// The longest queue name CUPS allows, and the longest token (32 characters).
const MAX_PRINT_FIELD: usize = 127;

/// Size limit for the Printers page's names and tokens.
fn check_print(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::PrintSetDefault { name }
        | AppCall::PrintSetA4 { name }
        | AppCall::PrintRemove { name }
            if name.len() > MAX_PRINT_FIELD =>
        {
            Err(AppError::Malformed("printer name too long".into()))
        }
        AppCall::PrintAdd { token } | AppCall::ScanToPdf { token } if token.len() > 64 => {
            Err(AppError::Malformed("token too long".into()))
        }
        _ => Ok(()),
    }
}

/// Size limit for the Notifications page's app id (a desktop id).
fn check_notify(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::NotifyRuleSet { desktop_id, .. } if desktop_id.len() > 255 => {
            Err(AppError::Malformed("app id too long".into()))
        }
        _ => Ok(()),
    }
}

/// The most items one Files call may name.
pub const MAX_FILES_ITEMS: usize = 5_000;
/// The most things one zip is made of: as many tokens of 32 characters as one
/// message can hold. The page says so before it asks for more.
pub const MAX_COMPRESS_ITEMS: usize = 1_800;
/// The longest token, name or program id Files is sent, in characters
/// (a name may be 255 bytes; the host checks that itself).
const MAX_FILES_FIELD_CHARS: usize = 255;
/// The longest search text, in characters.
pub const MAX_FILES_SEARCH_CHARS: usize = 200;
/// The most bytes of a network address a call may carry.
const MAX_FILES_ADDRESS_BYTES: usize = 1_024;

/// Files' size limits: a page can't make the host resolve or hold more than
/// a fixed amount.
fn check_files(call: &AppCall) -> Result<(), AppError> {
    let too_long = |s: &str| s.chars().count() > MAX_FILES_FIELD_CHARS;
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::FilesClipboardSet { items, .. } | AppCall::FilesDragStart { items, .. } => {
            if items.len() > MAX_FILES_ITEMS {
                return bad("too many items");
            }
            if items.iter().any(|t| too_long(t)) {
                return bad("token too long");
            }
            Ok(())
        }
        AppCall::FilesTrash { tokens }
        | AppCall::FilesDeleteForever { tokens }
        | AppCall::FilesCompress { tokens } => {
            let most = match call {
                AppCall::FilesCompress { .. } => MAX_COMPRESS_ITEMS,
                _ => MAX_FILES_ITEMS,
            };
            if tokens.len() > most {
                return bad("too many items");
            }
            if tokens.iter().any(|t| too_long(t)) {
                return bad("token too long");
            }
            Ok(())
        }
        AppCall::FilesList { token, .. }
        | AppCall::FilesOpen { token }
        | AppCall::FilesOpenWithList { token }
        | AppCall::FilesBinRestore { token }
        | AppCall::FilesPreview { token }
        | AppCall::FilesMount { token }
        | AppCall::FilesEject { token } => {
            if too_long(token) {
                return bad("token too long");
            }
            Ok(())
        }
        // The host's parser holds the real limit (300 characters); this only
        // keeps a page from making it look at a huge string.
        AppCall::FilesConnect { address } if address.len() > MAX_FILES_ADDRESS_BYTES => {
            bad("address too long")
        }
        AppCall::FilesPaste { dest } | AppCall::FilesDrop { dest, .. } if too_long(dest) => {
            bad("token too long")
        }
        AppCall::FilesOpenWith { token, desktop_id } if too_long(token) || too_long(desktop_id) => {
            bad("field too long")
        }
        AppCall::FilesNewFolder { parent, name } if too_long(parent) || name.len() > 1024 => {
            bad("field too long")
        }
        AppCall::FilesRename { token, name } if too_long(token) || name.len() > 1024 => {
            bad("field too long")
        }
        AppCall::FilesSearch { token, text }
            if too_long(token) || text.chars().count() > MAX_FILES_SEARCH_CHARS =>
        {
            bad("search too long")
        }
        AppCall::FilesZipLook { token }
        | AppCall::FilesZipExtract { token, .. }
        | AppCall::FilesZipExtractTo { token, .. }
            if too_long(token) =>
        {
            bad("token too long")
        }
        _ => Ok(()),
    }
}

fn check_contacts(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::ContactsList { query } if query.chars().count() > MAX_CONTACTS_QUERY => {
            Err(AppError::Malformed("search too long".into()))
        }
        _ => Ok(()),
    }
}

/// The Calculator's size limits: a page can't make the host hold or write
/// more than a small, fixed amount.
fn check_calc(call: &AppCall) -> Result<(), AppError> {
    let too_long = |s: &str, max: usize| s.chars().count() > max;
    let bad = |why: &str| Err(AppError::Malformed(why.into()));
    match call {
        AppCall::CalcEval { expr, .. } if too_long(expr, MAX_CALC_EXPR_CHARS) => {
            bad("expression too long")
        }
        AppCall::CalcConvert {
            from, to, value, ..
        } if [from, to, value]
            .iter()
            .any(|s| too_long(s, MAX_CALC_FIELD_CHARS)) =>
        {
            bad("conversion field too long")
        }
        AppCall::CalcSaveState { state } => {
            if state.history.len() > MAX_CALC_HISTORY {
                return bad("too many history rows");
            }
            if state.history.iter().any(|r| {
                too_long(&r.expr, MAX_CALC_EXPR_CHARS) || too_long(&r.result, MAX_CALC_EXPR_CHARS)
            }) {
                return bad("history row too long");
            }
            match &state.convert {
                Some(c)
                    if [&c.from, &c.to, &c.value]
                        .iter()
                        .any(|s| too_long(s, MAX_CALC_FIELD_CHARS)) =>
                {
                    bad("conversion field too long")
                }
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

fn parse_exact<T: DeserializeOwned + Serialize>(raw: &str) -> Result<T, AppError> {
    let bad = |e: serde_json::Error| AppError::Malformed(e.to_string());
    let value: T = serde_json::from_str(raw).map_err(bad)?;
    let as_sent: Value = serde_json::from_str(raw).map_err(bad)?;
    let canonical = serde_json::to_value(&value).map_err(bad)?;
    if !same_shape(&canonical, &as_sent) {
        return Err(AppError::Malformed("not the canonical form".into()));
    }
    Ok(value)
}

/// A PAP frame a shell surface sent (`pikko_bridge::Call::PapFrame` carries
/// it as JSON), held to exactly the rules an app's `pap_frame` is: its
/// canonical shape (unknown fields refused, a whole number allowed in a
/// float field) and PAP's limits. The shell's bridge capped the message's
/// size before parsing.
pub fn decode_pap_frame(sent: &Value) -> Result<PapPageFrame, AppError> {
    pap_page::decode_frame(sent).map_err(AppError::from)
}

/// The most items one `PhotosList` may ask for.
pub const MAX_PHOTOS_LIMIT: u32 = 200;
/// The longest group key Photos is sent, in characters.
const MAX_PHOTOS_GROUP_CHARS: usize = 200;

/// Photos' size limits.
fn check_photos(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::PhotosList { group, limit, .. }
            if *limit > MAX_PHOTOS_LIMIT || group.chars().count() > MAX_PHOTOS_GROUP_CHARS =>
        {
            Err(AppError::Malformed("list too large".into()))
        }
        _ => Ok(()),
    }
}

/// The longest Music search, in characters.
pub const MAX_MUSIC_QUERY_CHARS: usize = 100;

fn check_video(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::VideoVolume { percent } if *percent > 100 => {
            Err(AppError::Malformed("volume out of range".into()))
        }
        AppCall::VideoControls { covers } if *covers > 100 => {
            Err(AppError::Malformed("controls out of range".into()))
        }
        AppCall::VideoSpeed { percent }
            if !(MIN_VIDEO_SPEED..=MAX_VIDEO_SPEED).contains(percent) =>
        {
            Err(AppError::Malformed("speed out of range".into()))
        }
        _ => Ok(()),
    }
}

/// Music's size limits.
fn check_music(call: &AppCall) -> Result<(), AppError> {
    match call {
        AppCall::MusicSearch { query } if query.chars().count() > MAX_MUSIC_QUERY_CHARS => {
            Err(AppError::Malformed("search too long".into()))
        }
        AppCall::MusicVolume { percent } if *percent > 100 => {
            Err(AppError::Malformed("volume out of range".into()))
        }
        _ => Ok(()),
    }
}

/// A connector's id as agentd makes them: 1 to 12 lowercase letters and digits.
fn connector_id_ok(id: &str) -> bool {
    (1..=12).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}
