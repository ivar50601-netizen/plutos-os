//! Text editor: a file's bytes opened as text kept exactly (unlike Viewer,
//! nothing is cleaned), saved back in the file's own encoding and line
//! endings, a save refused when the file changed on disk since it was
//! opened, and find and replace. No UI.

use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use encoding_rs::{UTF_8, UTF_16BE, UTF_16LE};

use crate::drafts::sync_dir;
use crate::viewer::{Codec, sniff};

/// A file over this many bytes is not opened for editing.
pub const MAX_EDIT: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

/// How a file was written, to write it back the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    codec: Codec,
    pub line_ending: LineEnding,
    /// Both kinds of line ending were found; a save uses the more common one.
    pub mixed_endings: bool,
}

impl Format {
    /// UTF-8, no byte-order mark, Unix line endings: what a new file gets.
    pub fn new_file() -> Format {
        Format {
            codec: Codec { enc: UTF_8, bom: 0 },
            line_ending: LineEnding::Lf,
            mixed_endings: false,
        }
    }

    /// The WHATWG name of the encoding ("UTF-8", "windows-1252", ...).
    pub fn encoding(&self) -> &'static str {
        self.codec.enc.name()
    }

    /// Not UTF-8: the app says so before saving and offers [`Format::as_utf8`].
    pub fn unusual(&self) -> bool {
        self.codec.enc != UTF_8
    }

    /// The same line endings, in UTF-8 without a byte-order mark.
    pub fn as_utf8(&self) -> Format {
        Format {
            codec: Codec { enc: UTF_8, bom: 0 },
            ..*self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// The text with `\n` line endings, otherwise exactly as decoded.
    pub text: String,
    pub format: Format,
    /// Some bytes were not valid in the encoding and became U+FFFD, so a
    /// save would change them.
    pub lossy: bool,
    pub stamp: Stamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    TooBig,
    Binary,
}

impl OpenError {
    pub fn words(&self) -> &'static str {
        match self {
            OpenError::TooBig => "That file is too big to edit here.",
            OpenError::Binary => "That file isn't text, so it can't be edited here.",
        }
    }
}

/// Opens a file's bytes for editing.
pub fn open(bytes: &[u8]) -> Result<Opened, OpenError> {
    if bytes.len() as u64 > MAX_EDIT {
        return Err(OpenError::TooBig);
    }
    let codec = sniff(bytes).ok_or(OpenError::Binary)?;
    let (text, lossy) = codec.enc.decode_without_bom_handling(&bytes[codec.bom..]);
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let text = if crlf > 0 {
        text.replace("\r\n", "\n")
    } else {
        text.into_owned()
    };
    Ok(Opened {
        text,
        format: Format {
            codec,
            line_ending: if crlf > lf {
                LineEnding::CrLf
            } else {
                LineEnding::Lf
            },
            mixed_endings: crlf > 0 && lf > 0,
        },
        lossy,
        stamp: stamp(bytes),
    })
}

/// A character the file's encoding can't hold, and its line (from 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unmappable {
    pub ch: char,
    pub line: usize,
}

/// `text` as bytes in `format`: its encoding, byte-order mark and line
/// endings.
pub fn encode(text: &str, format: &Format) -> Result<Vec<u8>, Unmappable> {
    let text = text.replace("\r\n", "\n");
    let text = match format.line_ending {
        LineEnding::Lf => text,
        LineEnding::CrLf => text.replace('\n', "\r\n"),
    };
    let enc = format.codec.enc;
    let mut out = Vec::with_capacity(text.len() + 3);
    let bom = format.codec.bom > 0;
    if enc == UTF_8 {
        if bom {
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        out.extend_from_slice(text.as_bytes());
    } else if enc == UTF_16LE || enc == UTF_16BE {
        let le = enc == UTF_16LE;
        let units = (bom.then_some(0xFEFF))
            .into_iter()
            .chain(text.encode_utf16());
        for u in units {
            out.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
        }
    } else {
        let (bytes, _, had_errors) = enc.encode(&text);
        if had_errors {
            let mut line = 1;
            for ch in text.chars() {
                if ch == '\n' {
                    line += 1;
                } else if enc.encode(ch.encode_utf8(&mut [0; 4])).2 {
                    return Err(Unmappable { ch, line });
                }
            }
        }
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

/// What a file held when it was read, to notice a change before saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    len: u64,
    crc: u32,
}

pub fn stamp(bytes: &[u8]) -> Stamp {
    Stamp {
        len: bytes.len() as u64,
        crc: crc32fast::hash(bytes),
    }
}

#[derive(Debug)]
pub enum SaveError {
    /// The file is not what it was when opened: someone else changed,
    /// moved or deleted it.
    ChangedOnDisk,
    Io(io::Error),
}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        SaveError::Io(e)
    }
}

/// Saves `bytes` to `path`. `expected` is the file's stamp when it was
/// opened (`None` for a new file, which must not exist yet). The file is
/// written beside the real one (through a symlink) and renamed over it, with
/// its permissions kept.
pub fn save(path: &Path, bytes: &[u8], expected: Option<Stamp>) -> Result<Stamp, SaveError> {
    let real = match expected {
        None => {
            if fs::symlink_metadata(path).is_ok() {
                return Err(SaveError::ChangedOnDisk);
            }
            path.to_path_buf()
        }
        Some(expected) => {
            let real = fs::canonicalize(path).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => SaveError::ChangedOnDisk,
                _ => SaveError::Io(e),
            })?;
            if stamp(&fs::read(&real)?) != expected {
                return Err(SaveError::ChangedOnDisk);
            }
            real
        }
    };
    let perms = fs::metadata(&real).ok().map(|m| m.permissions());
    write_beside(&real, bytes, perms)?;
    Ok(stamp(bytes))
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_beside(path: &Path, bytes: &[u8], perms: Option<fs::Permissions>) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("f");
    let tmp: PathBuf = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let res = (|| {
        let mut f = fs::File::create_new(&tmp)?;
        f.write_all(bytes)?;
        if let Some(p) = perms {
            f.set_permissions(p)?;
        }
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
        return res;
    }
    sync_dir(dir)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_word: bool,
}

/// Where `needle` is in `text`, as byte ranges, not overlapping. Without
/// `match_case`, letters are compared in lower case, "İ" and "ß" included.
pub fn find_all(text: &str, needle: &str, opts: FindOptions) -> Vec<Range<usize>> {
    let fold = |c: char| Folded::new(c, opts.match_case);
    let want: Vec<char> = needle.chars().flat_map(|c| fold(c).chars()).collect();
    let mut found = Vec::new();
    if want.is_empty() {
        return found;
    }
    let mut from = 0;
    for (start, _) in text.char_indices() {
        if start < from {
            continue;
        }
        let Some(end) = match_at(text, start, &want, fold) else {
            continue;
        };
        if opts.whole_word
            && !(word_edge(text[..start].chars().next_back())
                && word_edge(text[end..].chars().next()))
        {
            continue;
        }
        found.push(start..end);
        from = end;
    }
    found
}

/// A character as compared: itself, or its lower case (at most three).
struct Folded([char; 3], usize);

impl Folded {
    fn new(c: char, match_case: bool) -> Folded {
        let mut f = Folded([c; 3], 1);
        if !match_case {
            f.1 = 0;
            for l in c.to_lowercase() {
                f.0[f.1] = l;
                f.1 += 1;
            }
        }
        f
    }

    fn chars(self) -> impl Iterator<Item = char> {
        self.0.into_iter().take(self.1)
    }
}

fn match_at(
    text: &str,
    start: usize,
    want: &[char],
    fold: impl Fn(char) -> Folded,
) -> Option<usize> {
    let mut k = 0;
    for (i, c) in text[start..].char_indices() {
        for f in fold(c).chars() {
            if want.get(k) != Some(&f) {
                return None;
            }
            k += 1;
        }
        if k == want.len() {
            return Some(start + i + c.len_utf8());
        }
    }
    None
}

fn word_edge(c: Option<char>) -> bool {
    !c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// `text` with every match of `needle` replaced by `with`, and how many.
pub fn replace_all(text: &str, needle: &str, with: &str, opts: FindOptions) -> (String, usize) {
    let found = find_all(text, needle, opts);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in &found {
        out.push_str(&text[at..r.start]);
        out.push_str(with);
        at = r.end;
    }
    out.push_str(&text[at..]);
    (out, found.len())
}
