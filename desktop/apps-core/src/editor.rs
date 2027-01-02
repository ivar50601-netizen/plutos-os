//! Text editor: a file's bytes opened as text kept exactly (unlike Viewer,
//! nothing is cleaned), saved back in the file's own encoding and line
//! endings, a save refused when the file changed on disk since it was
//! opened, and find and replace. No UI.

use std::ffi::{CStr, CString};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Seek, Write};
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::Path;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use rustix::fs::XattrFlags;
use rustix::io::Errno;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use uuid::Uuid;

use crate::drafts::sync_dir;
use crate::viewer::{Codec, sniff};

/// A file over this many bytes is not opened for editing.
pub const MAX_EDIT: u64 = 20 * 1024 * 1024;

/// The attribute that holds a file's access list.
const ACCESS_LIST: &CStr = c"system.posix_acl_access";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    Lf,
    CrLf,
    /// Only when the file has no other kind: a lone `\r` elsewhere is kept as text.
    Cr,
}

/// How a file was written, to write it back the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Format {
    #[serde(serialize_with = "codec_out", deserialize_with = "codec_in")]
    codec: Codec,
    pub line_ending: LineEnding,
    /// The line endings aren't all alike; a save uses the most common one for all.
    pub mixed_endings: bool,
}

fn codec_out<S: Serializer>(codec: &Codec, to: S) -> Result<S::Ok, S::Error> {
    (codec.enc.name(), codec.bom).serialize(to)
}

fn codec_in<'de, D: Deserializer<'de>>(from: D) -> Result<Codec, D::Error> {
    let (name, bom) = <(String, usize)>::deserialize(from)?;
    let enc = Encoding::for_label(name.as_bytes()).ok_or_else(|| D::Error::custom("encoding"))?;
    Ok(Codec { enc, bom })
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
    let line_ending = if crlf > lf {
        LineEnding::CrLf
    } else if lf == 0 && text.contains('\r') {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    };
    let text = if line_ending == LineEnding::Cr {
        text.replace('\r', "\n")
    } else if crlf > 0 {
        text.replace("\r\n", "\n")
    } else {
        text.into_owned()
    };
    Ok(Opened {
        format: Format {
            codec,
            line_ending,
            // "\r\r\n" leaves a "\r\n" behind, which `encode` would shorten.
            mixed_endings: crlf > 0 && lf > 0 || text.contains("\r\n"),
        },
        text,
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
        LineEnding::Cr => text.replace('\n', "\r"),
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    len: u64,
    crc: u32,
}

impl Stamp {
    /// Whether `bytes` are what was stamped.
    pub fn is_of(&self, bytes: &[u8]) -> bool {
        self.len == bytes.len() as u64 && *self == stamp(bytes)
    }

    /// Whether the file at `path` still holds what was stamped. Read in
    /// pieces, and only when its size is still the same.
    pub fn is_still(&self, path: &Path) -> io::Result<bool> {
        let meta = fs::metadata(path)?;
        if !meta.is_file() || meta.len() != self.len {
            return Ok(false);
        }
        Ok(stamp_reader(File::open(path)?)? == *self)
    }
}

pub fn stamp(bytes: &[u8]) -> Stamp {
    Stamp {
        len: bytes.len() as u64,
        crc: crc32fast::hash(bytes),
    }
}

/// The stamp of what the file at `path` holds, read in pieces: a file of
/// any size costs a small buffer, never its size in memory.
pub fn stamp_file(path: &Path) -> io::Result<Stamp> {
    stamp_reader(File::open(path)?)
}

fn stamp_reader(mut from: impl Read) -> io::Result<Stamp> {
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = vec![0; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        len += n as u64;
    }
    Ok(Stamp {
        len,
        crc: hasher.finalize(),
    })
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
/// its owner, permissions and attributes kept. Where that can't be done, or
/// the file has other names (hard links) that must see the new text too, it is
/// written over in place, once `keep` has the text safe somewhere else; the
/// old bytes are held to put back if that write fails, so a file over
/// [`MAX_EDIT`] is never written over in place. The file on disk is compared
/// by size first and read in pieces: it is never read whole into memory.
pub fn save(
    path: &Path,
    bytes: &[u8],
    expected: Option<Stamp>,
    keep: impl FnOnce() -> io::Result<()>,
) -> Result<Stamp, SaveError> {
    let Some(expected) = expected else {
        if fs::symlink_metadata(path).is_ok() {
            return Err(SaveError::ChangedOnDisk);
        }
        write_beside(path, bytes, None)?;
        return Ok(stamp(bytes));
    };
    let real = fs::canonicalize(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => SaveError::ChangedOnDisk,
        _ => SaveError::Io(e),
    })?;
    if !expected.is_still(&real)? {
        return Err(SaveError::ChangedOnDisk);
    }
    let like = File::open(&real)?;
    let small = expected.len <= MAX_EDIT;
    // The file's other names (hard links) would keep the old text if a new
    // file took this name, so a file with more than one is written over.
    let linked = like.metadata()?.nlink() > 1;
    match (!(linked && small)).then(|| write_beside(&real, bytes, Some(&like))) {
        Some(Ok(())) => {}
        Some(Err(e)) if hopeless(&e) || !small => return Err(e.into()),
        None | Some(Err(_)) => {
            let old = fs::read(&real)?;
            if !expected.is_of(&old) {
                return Err(SaveError::ChangedOnDisk);
            }
            keep()?;
            write_over(&real, bytes, &old)?;
        }
    }
    Ok(stamp(bytes))
}

/// Writing over the file would fail just the same.
fn hopeless(e: &io::Error) -> bool {
    use io::ErrorKind::{QuotaExceeded, ReadOnlyFilesystem, StorageFull};
    matches!(e.kind(), StorageFull | QuotaExceeded | ReadOnlyFilesystem)
}

/// `like`: the file this one takes the place of.
fn write_beside(path: &Path, bytes: &[u8], like: Option<&File>) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".{}.tmp", Uuid::new_v4().simple()));
    let mode = if like.is_some() { 0o600 } else { 0o666 };
    let mut new = OpenOptions::new();
    let mut f = new.write(true).create_new(true).mode(mode).open(&tmp)?;
    let res = (|| {
        f.write_all(bytes)?;
        if let Some(like) = like {
            make_alike(&f, like)?;
        }
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
        return res;
    }
    // The file is saved, whether or not the folder can be synced.
    let _ = sync_dir(dir);
    Ok(())
}

fn write_over(path: &Path, bytes: &[u8], old: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new().write(true).open(path)?;
    let mut put = |bytes: &[u8]| {
        f.rewind()?;
        f.write_all(bytes)?;
        f.set_len(bytes.len() as u64)?;
        f.sync_all()
    };
    put(bytes).inspect_err(|_| {
        let _ = put(old);
    })
}

/// Gives `new`, about to take the place of `old`, its owner, permissions and
/// attributes, or the nearest it can ([`no_wider`]: `old` may be another person's).
pub fn take_after(new: &File, old: &File) -> io::Result<()> {
    make_alike(new, old).or_else(|_| no_wider(new, old))
}

/// Gives `new` the permissions of `old` as far as they let nobody in who
/// couldn't open `old`: where the group is another one, or `old` has an access
/// list, the group gets only what everyone had.
fn no_wider(new: &File, old: &File) -> io::Result<()> {
    // Closed first: a folder's own access list may have come with the new file.
    new.set_permissions(Permissions::from_mode(0o600))?;
    match rustix::fs::fremovexattr(new, ACCESS_LIST) {
        Ok(()) | Err(Errno::NODATA | Errno::NOTSUP) => {}
        Err(e) => return Err(e.into()),
    }
    let was = old.metadata()?;
    let _ = fchown(new, None, Some(was.gid()));
    let everyone = was.mode() & 0o007;
    let mut group = everyone << 3;
    let listed = attributes(old)?.iter().any(|n| n.as_c_str() == ACCESS_LIST);
    if !listed && new.metadata()?.gid() == was.gid() {
        group = 0o070;
    }
    let mode = was.mode() & (0o700 | group | everyone);
    new.set_permissions(Permissions::from_mode(mode | 0o600))
}

/// Gives `new` the owner, permissions, access list and other attributes of `old`.
fn make_alike(new: &File, old: &File) -> io::Result<()> {
    let (is, was) = (new.metadata()?, old.metadata()?);
    let owner = (is.uid() != was.uid()).then_some(was.uid());
    let group = (is.gid() != was.gid()).then_some(was.gid());
    if owner.is_some() || group.is_some() {
        fchown(new, owner, group)?;
    }
    let names = attributes(old)?;
    for name in attributes(new)? {
        if !names.contains(&name) {
            rustix::fs::fremovexattr(new, &*name)?;
        }
    }
    new.set_permissions(was.permissions())?;
    for name in names {
        let value = attribute(old, &name)?;
        if attribute(new, &name).ok().as_ref() != Some(&value) {
            rustix::fs::fsetxattr(new, &*name, &value, XattrFlags::empty())?;
        }
    }
    Ok(())
}

fn attributes(f: &File) -> io::Result<Vec<CString>> {
    let mut names = vec![0; 64 * 1024];
    let len = match rustix::fs::flistxattr(f, &mut names[..]) {
        Err(Errno::NOTSUP) => 0,
        len => len?,
    };
    let names = names[..len].split_inclusive(|b| *b == 0);
    Ok(names
        .filter_map(|n| CStr::from_bytes_with_nul(n).ok().map(CStr::to_owned))
        .collect())
}

fn attribute(f: &File, name: &CStr) -> io::Result<Vec<u8>> {
    let mut value = vec![0; 64 * 1024];
    let len = rustix::fs::fgetxattr(f, name, &mut value[..])?;
    value.truncate(len);
    Ok(value)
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
    (replace(text, &found, with), found.len())
}

/// `text` with each of `found` (as [`find_all`] gives it) replaced by `with`.
pub fn replace(text: &str, found: &[Range<usize>], with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in found {
        out.push_str(&text[at..r.start]);
        out.push_str(with);
        at = r.end;
    }
    out.push_str(&text[at..]);
    out
}

/// How many UTF-16 units `text` is: the page counts in them.
pub fn utf16_len(text: &str) -> usize {
    units(text.as_bytes())
}

/// Units that start in `bytes`, a piece of UTF-8 that may begin or end inside a character.
fn units(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .map(|b| usize::from(b & 0xC0 != 0x80) + usize::from(*b >= 0xF0))
        .sum()
}

/// The byte where UTF-16 unit `at` starts; `None` past the end or inside a character.
fn byte_at(text: &str, at: usize) -> Option<usize> {
    let mut left = at;
    let mut byte = 0;
    for piece in text.as_bytes().chunks(4096) {
        let n = units(piece);
        if n > left {
            break;
        }
        left -= n;
        byte += piece.len();
    }
    while !text.is_char_boundary(byte) {
        byte += 1;
    }
    for c in text[byte..].chars() {
        if left == 0 {
            break;
        }
        left = left.checked_sub(c.len_utf16())?;
        byte += c.len_utf8();
    }
    (left == 0).then_some(byte)
}

/// Takes `del` UTF-16 units out of `text` at unit `at` and puts `with` there.
/// `false`, and nothing done, when that isn't a place in the text.
pub fn splice(text: &mut String, at: usize, del: usize, with: &str) -> bool {
    let Some(from) = byte_at(text, at) else {
        return false;
    };
    let Some(len) = byte_at(&text[from..], del) else {
        return false;
    };
    text.replace_range(from..from + len, with);
    true
}

/// `found` (as [`find_all`] gives it) in UTF-16 units: a start, its end, the next start, ...
pub fn in_utf16(text: &str, found: &[Range<usize>]) -> Vec<usize> {
    let (mut byte, mut unit) = (0, 0);
    found
        .iter()
        .flat_map(|r| [r.start, r.end])
        .map(|to| {
            unit += utf16_len(&text[byte..to]);
            byte = to;
            unit
        })
        .collect()
}

/// What a draft keeps beside the text, to save it back to the file it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The file's path, as bytes; `None` for a text that has no file yet.
    pub path: Option<Vec<u8>>,
    pub stamp: Option<Stamp>,
    pub format: Format,
    pub lossy: bool,
}

/// A draft: one line of JSON for where the text belongs, then the text.
pub fn pack(origin: &Origin, text: &str) -> io::Result<String> {
    let mut out = serde_json::to_string(origin)?;
    out.reserve(text.len() + 1);
    out.push('\n');
    out.push_str(text);
    Ok(out)
}

pub fn unpack(draft: &str) -> Option<(Origin, &str)> {
    let (origin, text) = draft.split_once('\n')?;
    Some((serde_json::from_str(origin).ok()?, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cant_be_made_alike_is_open_to_nobody_new() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        let old = File::create(old).unwrap();
        let new = File::create(new).unwrap();
        let mode = || new.metadata().unwrap().mode() & 0o777;
        // The same group: its permissions stay.
        for set in [0o600, 0o640, 0o664, 0o604] {
            old.set_permissions(Permissions::from_mode(set)).unwrap();
            no_wider(&new, &old).unwrap();
            assert_eq!(mode(), set, "{set:o}");
        }
    }
}
