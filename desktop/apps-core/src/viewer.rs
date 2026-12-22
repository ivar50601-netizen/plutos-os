//! The Viewer's text decoding and chunked reading (Task 22). No UI and no
//! paths: the host opens the file; this turns its bytes into text.
//!
//! The order is fixed: a byte-order mark first (UTF-8, UTF-16 LE or BE), then
//! a NUL byte in the first 8 KB (binary: nothing is shown), then UTF-8 if the
//! sample is valid, else `chardetng`'s guess. The file is read one
//! [`TEXT_CHUNK`] window at a time, each window cut back to a character
//! boundary, so a Tamil letter or an emoji is never split between two windows.
//! What is returned has gone through [`sanitize_text`] (control characters and
//! bidi overrides become U+FFFD); markup is left as the text it is.

use std::io::{self, Read, Seek, SeekFrom};

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

use crate::files::sanitize_text;

/// The most text one call returns: a window of the file this many bytes long.
pub const TEXT_CHUNK: usize = 2 * 1024 * 1024;
/// A file over this is refused, not shown.
pub const MAX_FILE: u64 = 200 * 1024 * 1024;
/// "That file is too big to view here."
pub const TOO_BIG: &str = "That file is too big to view here.";
/// A NUL byte in this many bytes at the start means the file is not text.
const NUL_SNIFF: usize = 8 * 1024;
/// How much of the start the encoding is decided from.
const GUESS_SAMPLE: usize = 256 * 1024;
/// The longest character any supported encoding makes from bytes: a window
/// is cut back by at most this many bytes to end on a boundary.
const MAX_CHAR_BYTES: usize = 4;

/// A whole buffer, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    /// The WHATWG name of the encoding used ("UTF-8", "UTF-16LE",
    /// "windows-1252", ...); "binary" when the bytes are not text.
    pub encoding: &'static str,
    /// Some bytes were not valid in that encoding and became U+FFFD.
    pub lossy: bool,
    /// A NUL byte in the first 8 KB: not text, and `text` is empty.
    pub binary: bool,
}

/// The encoding a file was decided to be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Codec {
    pub(crate) enc: &'static Encoding,
    pub(crate) bom: usize,
}

impl Codec {
    pub fn name(&self) -> &'static str {
        self.enc.name()
    }

    /// The length of the byte-order mark at the start (0 for none); the text
    /// begins after it.
    pub fn bom_len(&self) -> usize {
        self.bom
    }
}

/// Decides how `head` (the start of a file, at most a sample of it) is
/// encoded; `None` means the file is binary.
pub fn sniff(head: &[u8]) -> Option<Codec> {
    let (enc, bom) = if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (UTF_8, 3)
    } else if head.starts_with(&[0xFF, 0xFE]) {
        (UTF_16LE, 2)
    } else if head.starts_with(&[0xFE, 0xFF]) {
        (UTF_16BE, 2)
    } else {
        if head[..head.len().min(NUL_SNIFF)].contains(&0) {
            return None;
        }
        let sample = &head[..head.len().min(GUESS_SAMPLE)];
        let utf8 = match std::str::from_utf8(sample) {
            Ok(_) => true,
            // Cut in the middle of a character by the sample's end only.
            Err(e) => e.error_len().is_none(),
        };
        if utf8 {
            (UTF_8, 0)
        } else {
            let mut d = EncodingDetector::new(Iso2022JpDetection::Deny);
            d.feed(sample, sample.len() == head.len());
            (d.guess(None, Utf8Detection::Deny), 0)
        }
    };
    Some(Codec { enc, bom })
}

/// One decoded window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    /// How many bytes of the input the text came from (the window was cut
    /// back to a character boundary unless it reached the end of the file).
    pub consumed: usize,
    pub lossy: bool,
}

/// Decodes `bytes` (after any byte-order mark). Unless `at_eof`, the end is
/// cut back (at most four bytes) to where a whole character ends, so the
/// next window can start there.
pub fn decode_piece(codec: Codec, bytes: &[u8], at_eof: bool) -> Piece {
    let enc = codec.enc;
    let lossy = |part: &[u8]| {
        let (s, had_errors) = enc.decode_without_bom_handling(part);
        Piece {
            text: sanitize_text(&s),
            consumed: part.len(),
            lossy: had_errors,
        }
    };
    if !at_eof {
        for cut in 0..=MAX_CHAR_BYTES.min(bytes.len().saturating_sub(1)) {
            let part = &bytes[..bytes.len() - cut];
            if let Some(s) = enc.decode_without_bom_handling_and_without_replacement(part) {
                return Piece {
                    text: sanitize_text(&s),
                    consumed: part.len(),
                    lossy: false,
                };
            }
        }
    }
    lossy(bytes)
}

/// All of `bytes` as text.
pub fn decode(bytes: &[u8]) -> Decoded {
    match sniff(bytes) {
        None => Decoded {
            text: String::new(),
            encoding: "binary",
            lossy: false,
            binary: true,
        },
        Some(codec) => {
            let p = decode_piece(codec, &bytes[codec.bom..], true);
            Decoded {
                text: p.text,
                encoding: codec.name(),
                lossy: p.lossy,
                binary: false,
            }
        }
    }
}

/// How `reader` (a file of `len` bytes) is encoded; `None` means binary.
pub fn open_codec<R: Read + Seek>(reader: &mut R, len: u64) -> io::Result<Option<Codec>> {
    reader.seek(SeekFrom::Start(0))?;
    let mut head = Vec::new();
    reader
        .take(len.min(GUESS_SAMPLE as u64))
        .read_to_end(&mut head)?;
    Ok(if head.is_empty() {
        // An empty file is empty text.
        Some(Codec { enc: UTF_8, bom: 0 })
    } else {
        sniff(&head)
    })
}

/// One window of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    /// Where the next window starts, or `None` when this reached the end.
    pub next: Option<u64>,
    pub lossy: bool,
}

/// The window at byte `offset` of `reader` (a file of `len` bytes), at most
/// [`TEXT_CHUNK`] bytes, ending on a character boundary. The first call has
/// `offset` 0 and skips a byte-order mark; later calls pass the `next` the
/// last one gave. An offset past the end gives an empty, final chunk.
pub fn read_chunk<R: Read + Seek>(
    reader: &mut R,
    len: u64,
    codec: Codec,
    offset: u64,
) -> io::Result<Chunk> {
    let start = offset.max(codec.bom as u64);
    if start >= len {
        return Ok(Chunk {
            text: String::new(),
            next: None,
            lossy: false,
        });
    }
    reader.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    reader.take(TEXT_CHUNK as u64).read_to_end(&mut bytes)?;
    // A short read is the end of the file, whatever `len` said.
    let at_eof = bytes.len() < TEXT_CHUNK || start + bytes.len() as u64 >= len;
    let piece = decode_piece(codec, &bytes, at_eof);
    let end = start + piece.consumed as u64;
    Ok(Chunk {
        text: piece.text,
        next: (end < len && piece.consumed > 0).then_some(end),
        lossy: piece.lossy,
    })
}
