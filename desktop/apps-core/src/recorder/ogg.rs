//! How long an Ogg Opus file is, and where its last whole page ends.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

const HEAD: usize = 27;
/// A page is never longer than 65,307 bytes, so the second look always has a whole one.
const LOOKS: [u64; 2] = [16 * 1024, 128 * 1024];
const NO_TIME: u64 = u64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sound {
    pub ms: u64,
    /// Where the last whole page ends. What comes after it was cut short.
    pub end: u64,
}

struct Page<'a> {
    serial: u32,
    /// How many samples, at 48 kHz, there are up to the end of the page.
    samples: u64,
    len: usize,
    body: &'a [u8],
}

/// `None` when it isn't Ogg Opus.
pub fn sound(file: &mut File) -> io::Result<Option<Sound>> {
    let len = file.seek(SeekFrom::End(0))?;
    let start = read_at(file, 0, 1024)?;
    let Some(first) = page(&start) else {
        return Ok(None);
    };
    if !first.body.starts_with(b"OpusHead") || first.body.len() < 12 {
        return Ok(None);
    }
    let lead_in = u64::from(u16::from_le_bytes([first.body[10], first.body[11]]));
    for look in LOOKS {
        let from = len.saturating_sub(look);
        let tail = read_at(file, from, look)?;
        if let Some((at, last)) = last_page(&tail, first.serial) {
            return Ok(Some(Sound {
                ms: last.samples.saturating_sub(lead_in) / 48,
                end: from + (at + last.len) as u64,
            }));
        }
    }
    Ok(None)
}

fn read_at(file: &mut File, from: u64, len: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(len).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn last_page(bytes: &[u8], serial: u32) -> Option<(usize, Page<'_>)> {
    let starts = (0..bytes.len().saturating_sub(HEAD - 1)).rev();
    starts
        .filter(|&at| bytes[at..].starts_with(b"OggS"))
        .filter_map(|at| page(&bytes[at..]).map(|p| (at, p)))
        .find(|(_, p)| p.serial == serial && p.samples != NO_TIME)
}

/// The page `bytes` start with, when all of it is there and undamaged.
fn page(bytes: &[u8]) -> Option<Page<'_>> {
    let head = bytes.get(..HEAD)?;
    if !head.starts_with(b"OggS\0") {
        return None;
    }
    let segments = bytes.get(HEAD..HEAD + usize::from(head[26]))?;
    let body = HEAD + segments.len();
    let len = body + segments.iter().map(|&s| usize::from(s)).sum::<usize>();
    let whole = bytes.get(..len)?;
    let number =
        |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    (checksum(whole) == number(22)).then(|| Page {
        serial: number(14),
        samples: u64::from(number(6)) | (u64::from(number(10)) << 32),
        len,
        body: &whole[body..],
    })
}

/// Ogg's own CRC: 0x04c11db7, not reflected, with the checksum's place taken as zero.
fn checksum(page: &[u8]) -> u32 {
    page.iter().enumerate().fold(0, |crc, (at, &byte)| {
        let byte = if (22..26).contains(&at) { 0 } else { byte };
        (0..8).fold(crc ^ (u32::from(byte) << 24), |crc, _| {
            let next = crc << 1;
            if crc >> 31 == 1 {
                next ^ 0x04c1_1db7
            } else {
                next
            }
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_checksum_is_the_one_ogg_uses() {
        // CRC-32/CKSUM's published check value, without its last inversion.
        assert_eq!(super::checksum(b"123456789"), !0x765e_7680);
    }
}
