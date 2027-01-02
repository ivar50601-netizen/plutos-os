//! Files app rules: kinds, sorting, safe display names, new-name checks, smart folders, undo.
//! Pure logic; no file I/O.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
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

fn kind_of_mime(ct: &str) -> Option<Kind> {
    let ct = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Some(match ct.as_str() {
        "inode/directory" => Kind::Folder,
        "application/pdf" => Kind::Pdf,
        "application/msword"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.oasis.opendocument.text"
        | "application/rtf" => Kind::Document,
        "application/vnd.ms-excel"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.oasis.opendocument.spreadsheet"
        | "text/csv" => Kind::Spreadsheet,
        "application/vnd.ms-powerpoint"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/vnd.oasis.opendocument.presentation" => Kind::Presentation,
        "application/zip"
        | "application/gzip"
        | "application/x-tar"
        | "application/x-7z-compressed"
        | "application/vnd.rar"
        | "application/x-xz"
        | "application/x-bzip2" => Kind::Archive,
        c if c.starts_with("image/") => Kind::Image,
        c if c.starts_with("audio/") => Kind::Audio,
        c if c.starts_with("video/") => Kind::Video,
        "text/plain" | "text/markdown" => Kind::Text,
        _ => return None,
    })
}

fn kind_of_ext(name: &str) -> Kind {
    let Some(i) = name.rfind('.') else {
        return Kind::Other;
    };
    if i == 0 {
        return Kind::Other;
    }
    match name[i + 1..].to_ascii_lowercase().as_str() {
        "pdf" => Kind::Pdf,
        "doc" | "docx" | "odt" | "rtf" | "pages" => Kind::Document,
        "xls" | "xlsx" | "ods" | "csv" | "numbers" => Kind::Spreadsheet,
        "ppt" | "pptx" | "odp" | "key" => Kind::Presentation,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff" | "heic"
        | "avif" => Kind::Image,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" => Kind::Archive,
        "mp3" | "wav" | "flac" | "ogg" | "opus" | "m4a" | "aac" => Kind::Audio,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => Kind::Video,
        "txt" | "md" | "log" | "json" | "xml" | "yaml" | "yml" | "toml" | "ini" | "rs" | "py"
        | "sh" | "js" | "ts" | "html" | "css" | "c" | "h" => Kind::Text,
        _ => Kind::Other,
    }
}

/// A recognised content type wins over the file name; otherwise the extension decides.
pub fn kind_of(name: &str, content_type: Option<&str>) -> Kind {
    content_type
        .and_then(kind_of_mime)
        .unwrap_or_else(|| kind_of_ext(name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMeta {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: i64,
    pub kind: Kind,
    pub hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Modified,
    Size,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    pub key: SortKey,
    pub descending: bool,
}

/// Case-insensitive natural order: runs of digits compare as numbers.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let mut dx = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    dx.push(c);
                    x.next();
                }
                let mut dy = String::new();
                while let Some(c) = y.peek().copied().filter(char::is_ascii_digit) {
                    dy.push(c);
                    y.next();
                }
                let (tx, ty) = (dx.trim_start_matches('0'), dy.trim_start_matches('0'));
                let o = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(p), Some(q)) => {
                let o = p.to_lowercase().cmp(q.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

pub(crate) fn name_cmp(a: &str, b: &str) -> Ordering {
    natural_cmp(a, b).then_with(|| a.cmp(b))
}

/// Folders always come first, whatever the key or direction.
pub fn sort_entries(v: &mut [EntryMeta], s: SortSpec) {
    sort_by_meta(v, s, |m| m);
}

/// [`sort_entries`] for items that carry an [`EntryMeta`] (a row with its
/// token), in the same order.
pub fn sort_by_meta<T>(v: &mut [T], s: SortSpec, meta: impl Fn(&T) -> &EntryMeta) {
    v.sort_by(|a, b| {
        let (a, b) = (meta(a), meta(b));
        if a.is_dir != b.is_dir {
            return if a.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let o = match s.key {
            SortKey::Name => name_cmp(&a.name, &b.name),
            SortKey::Modified => a
                .modified
                .cmp(&b.modified)
                .then_with(|| name_cmp(&a.name, &b.name)),
            SortKey::Size => a.size.cmp(&b.size).then_with(|| name_cmp(&a.name, &b.name)),
            SortKey::Kind => a.kind.cmp(&b.kind).then_with(|| name_cmp(&a.name, &b.name)),
        };
        if s.descending { o.reverse() } else { o }
    });
}

pub(crate) fn is_hostile(c: char) -> bool {
    matches!(
        c,
        // What turns text around, or marks one way to read it.
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
            | '\u{0}'..='\u{1F}'
            | '\u{7F}'..='\u{9F}'
    )
}

/// A name safe to show as text: bidi and control characters and invalid bytes become U+FFFD.
/// Markup is left alone; escaping is the UI's job.
pub fn display_name(raw: &OsStr) -> String {
    let mut out = String::new();
    let mut rest = raw.as_bytes();
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                push_clean(&mut out, s);
                break;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                push_clean(&mut out, std::str::from_utf8(good).unwrap_or(""));
                let n = e.error_len().unwrap_or(bad.len());
                for _ in 0..n {
                    out.push('\u{FFFD}');
                }
                rest = &bad[n..];
            }
        }
    }
    out
}

fn push_clean(out: &mut String, s: &str) {
    out.extend(
        s.chars()
            .map(|c| if is_hostile(c) { '\u{FFFD}' } else { c }),
    );
}

/// Text safe to show: the same rule as [`display_name`] (bidi overrides and
/// control characters become U+FFFD), except that a line break, a tab and a
/// carriage return are kept, because text has lines. Markup is left alone;
/// escaping is the UI's job. The Viewer shows file text through this.
pub fn sanitize_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    out.extend(s.chars().map(|c| {
        if matches!(c, '\n' | '\t' | '\r') || !is_hostile(c) {
            c
        } else {
            '\u{FFFD}'
        }
    }));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    Dot,
    HasSlash,
    TooLong,
    HasNul,
}

impl NameError {
    pub fn words(&self) -> &'static str {
        match self {
            NameError::Empty => "Give it a name.",
            NameError::Dot => "That name can't be just dots.",
            NameError::HasSlash => "A name can't have a slash in it.",
            NameError::TooLong => "That name is too long.",
            NameError::HasNul => "That name has a character that isn't allowed.",
        }
    }
}

pub fn valid_new_name(s: &str) -> Result<(), NameError> {
    if s.is_empty() {
        return Err(NameError::Empty);
    }
    if s.contains('\0') {
        return Err(NameError::HasNul);
    }
    if s.contains('/') {
        return Err(NameError::HasSlash);
    }
    if s == "." || s == ".." {
        return Err(NameError::Dot);
    }
    if s.len() > 255 {
        return Err(NameError::TooLong);
    }
    Ok(())
}

/// Splits `a.tar.gz` into (`a`, `.tar.gz`), `a.txt` into (`a`, `.txt`), `.bashrc` into (`.bashrc`, ``).
pub(crate) fn split_ext(name: &str) -> (&str, &str) {
    let Some(i) = name.rfind('.') else {
        return (name, "");
    };
    if i == 0 || i + 1 == name.len() {
        return (name, "");
    }
    if let Some(stem) = name[..i].strip_suffix(".tar")
        && !stem.is_empty()
    {
        return (stem, &name[stem.len()..]);
    }
    (&name[..i], &name[i..])
}

/// `(N)` at the end of a stem, with a space before it: returns (base, N).
pub(crate) fn split_counter(stem: &str) -> (&str, u64) {
    if let Some(body) = stem.strip_suffix(')')
        && let Some(i) = body.rfind(" (")
    {
        let digits = &body[i + 2..];
        if !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = digits.parse::<u64>()
            && i > 0
        {
            return (&body[..i], n);
        }
    }
    (stem, 1)
}

pub fn unique_name(wanted: &str, exists: &dyn Fn(&str) -> bool) -> String {
    if !exists(wanted) {
        return wanted.to_string();
    }
    let (stem, ext) = split_ext(wanted);
    let (base, n) = split_counter(stem);
    let mut k = n.saturating_add(1).max(2);
    loop {
        let cand = format!("{base} ({k}){ext}");
        if !exists(&cand) {
            return cand;
        }
        k += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartFolder {
    Recent,
    Pictures,
    Documents,
    LargeFiles,
}

const WEEK_SECS: i64 = 7 * 24 * 3600;
/// "100 MB" is taken as 100 MiB, the unit most file managers show for sizes.
const LARGE_BYTES: u64 = 100 * 1024 * 1024;

/// Deterministic local rules. Folders and hidden entries never match.
pub fn smart_matches(f: SmartFolder, e: &EntryMeta, now: i64) -> bool {
    if e.is_dir || e.hidden {
        return false;
    }
    match f {
        SmartFolder::Recent => now.saturating_sub(e.modified) <= WEEK_SECS,
        SmartFolder::Pictures => e.kind == Kind::Image,
        SmartFolder::Documents => matches!(
            e.kind,
            Kind::Pdf | Kind::Document | Kind::Spreadsheet | Kind::Presentation | Kind::Text
        ),
        SmartFolder::LargeFiles => e.size > LARGE_BYTES,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanBudget {
    pub max_depth: u32,
    pub max_entries: u32,
    pub max_time: Duration,
}

pub const SMART_BUDGET: ScanBudget = ScanBudget {
    max_depth: 6,
    max_entries: 20_000,
    max_time: Duration::from_millis(800),
};

/// Which file or folder something is on its disk, whatever it is called now:
/// the disk's number for it, and when it was made where the disk keeps that
/// (a number can be given to another file once this one is deleted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
    pub born: Option<SystemTime>,
}

impl FileId {
    pub fn of(m: &std::fs::Metadata) -> FileId {
        FileId {
            dev: m.dev(),
            ino: m.ino(),
            born: m.created().ok(),
        }
    }
}

/// A copy a paste made: where it is, and which file or folder it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    pub path: PathBuf,
    pub id: FileId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoStep {
    MoveBack {
        from: PathBuf,
        to: PathBuf,
    },
    Restore {
        bin_uri: String,
    },
    /// The copies a paste made go to the Bin: only those, never something
    /// else that has one's name by then.
    TrashCopies {
        copies: Vec<Copied>,
    },
    /// What a job made, a zip or the folder that came out of one, goes to the
    /// Bin: only that one, never something else that has its name now.
    TrashMade {
        path: PathBuf,
        id: FileId,
        folder: bool,
    },
    RemoveEmptyFolder {
        path: PathBuf,
    },
    /// One action that touched several items (a paste, a trash of a
    /// selection): undone together, in reverse order.
    Batch(Vec<UndoStep>),
    /// It was on a drive that went away. Another drive can come to the same
    /// place with the same names on it, so it isn't tried there.
    DriveGone,
}

impl UndoStep {
    /// The drive at `drive` went away, and what would be taken back there.
    pub fn drive_gone(&mut self, drive: &Path) {
        let on_it = |p: &PathBuf| p.starts_with(drive);
        let gone = match self {
            UndoStep::MoveBack { from, to } => on_it(from) || on_it(to),
            UndoStep::TrashCopies { copies } => copies.iter().any(|c| on_it(&c.path)),
            UndoStep::TrashMade { path, .. } | UndoStep::RemoveEmptyFolder { path } => on_it(path),
            UndoStep::Batch(steps) => {
                steps.iter_mut().for_each(|step| step.drive_gone(drive));
                false
            }
            UndoStep::Restore { .. } | UndoStep::DriveGone => false,
        };
        if gone {
            *self = UndoStep::DriveGone;
        }
    }

    /// Whether the step still has something to take back when the thing at
    /// `at` is gone. `at` is then where that was before the step, and none
    /// before the step that made it.
    fn outlives(&mut self, at: &mut Option<PathBuf>) -> bool {
        let Some(now) = at else {
            return true;
        };
        match self {
            UndoStep::MoveBack { from, to } => {
                let Some(before) = follow(now, from, to) else {
                    return true;
                };
                // Or the folder around it was moved.
                let itself = now == from;
                *at = Some(before);
                !itself
            }
            UndoStep::TrashCopies { copies } => {
                let all = copies.len();
                copies.retain(|c| c.path != *now);
                if copies.len() < all {
                    *at = None;
                }
                !copies.is_empty()
            }
            UndoStep::TrashMade { path, .. } => {
                let itself = path == now;
                if itself {
                    *at = None;
                }
                !itself
            }
            UndoStep::Batch(steps) => {
                // The last of them was done last.
                for i in (0..steps.len()).rev() {
                    if !steps[i].outlives(at) {
                        steps.remove(i);
                    }
                }
                !steps.is_empty()
            }
            UndoStep::Restore { .. } | UndoStep::RemoveEmptyFolder { .. } | UndoStep::DriveGone => {
                true
            }
        }
    }
}

/// Where the thing at `at` is, now that what was at `from` is at `to`: that
/// was the thing itself, or a folder around it. None if it was neither.
pub fn follow(at: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = at.strip_prefix(from).ok()?;
    // Joining nothing would leave a slash at the end of a file's name.
    Some(match rest.as_os_str().is_empty() {
        true => to.to_path_buf(),
        false => to.join(rest),
    })
}

pub const UNDO_CAPACITY: usize = 20;

/// Newest first; the oldest step is dropped past 20.
#[derive(Debug, Default, Clone)]
pub struct UndoStack {
    steps: std::collections::VecDeque<UndoStep>,
}

impl UndoStack {
    pub fn push(&mut self, s: UndoStep) {
        self.steps.push_front(s);
        self.steps.truncate(UNDO_CAPACITY);
    }
    pub fn pop(&mut self) -> Option<UndoStep> {
        self.steps.pop_front()
    }
    /// Takes off what is only about one thing that was made, and is at `now`:
    /// the making of it, and every new name and place it got since.
    pub fn forget(&mut self, now: &Path) {
        let mut at = Some(now.to_path_buf());
        // From the newest on, until it wasn't there yet.
        self.steps.retain_mut(|step| step.outlives(&mut at));
    }
    /// [`UndoStep::drive_gone`] for all of them.
    pub fn drive_gone(&mut self, drive: &Path) {
        self.steps.iter_mut().for_each(|s| s.drive_gone(drive));
    }
    pub fn len(&self) -> usize {
        self.steps.len()
    }
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Truncates to at most `max` bytes on a character boundary and appends `…`.
pub fn free_text(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}
