//! What kind of picture some bytes are and how big it is, read from the header
//! alone. Nothing is decoded here: that happens in the page's sandboxed web
//! process, and only for pictures this has let through.

/// Longest side and most pixels a picture may have, so a small file can't
/// unpack into gigabytes.
pub const SIDE_MAX: u32 = 5000;
pub const PIXELS_MAX: u64 = 16_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureInfo {
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

/// Width and height of a still PNG. An animated one is refused: a store page
/// that moves by itself would ignore the person's "reduce motion".
fn png(b: &[u8]) -> Option<(u32, u32)> {
    if be32(b, 8)? != 13 || b.get(12..16)? != b"IHDR" {
        return None;
    }
    let size = (be32(b, 16)?, be32(b, 20)?);
    let mut at = 8usize;
    loop {
        let len = be32(b, at)? as usize;
        match b.get(at + 4..at + 8)? {
            b"IDAT" => return Some(size),
            b"acTL" => return None,
            _ => at = at.checked_add(len)?.checked_add(12)?,
        }
    }
}

fn jpeg(b: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2usize;
    loop {
        if *b.get(at)? != 0xFF {
            return None;
        }
        let marker = *b.get(at + 1)?;
        match marker {
            0xFF => at += 1, // padding
            // the frame header, in any coding, holds the size
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Some((be16(b, at + 7)?, be16(b, at + 5)?));
            }
            // the picture's data, or its end, came first
            0xD8..=0xDA | 0x00 => return None,
            _ => {
                let len = be16(b, at + 2)? as usize;
                if len < 2 {
                    return None;
                }
                at += 2 + len;
            }
        }
    }
}

/// `None` unless this is a PNG or JPEG of a sensible size.
pub fn picture_info(b: &[u8]) -> Option<PictureInfo> {
    let (mime, (width, height)) = if b.starts_with(PNG) {
        ("image/png", png(b)?)
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("image/jpeg", jpeg(b)?)
    } else {
        return None;
    };
    let ok = width > 0
        && height > 0
        && width <= SIDE_MAX
        && height <= SIDE_MAX
        && u64::from(width) * u64::from(height) <= PIXELS_MAX;
    ok.then_some(PictureInfo {
        mime,
        width,
        height,
    })
}
