//! Writes Ogg Opus files page by page, for tests only.
#![allow(dead_code)] // each test file uses its own part of this

pub const LEAD_IN: u64 = 312;
pub const HALF_SECOND: u64 = 24_000;
pub const NO_TIME: u64 = u64::MAX;

/// A page that ends `samples` into the sound.
pub fn page(samples: u64, body: &[u8]) -> Vec<u8> {
    let mut page = b"OggS\0\0".to_vec();
    page.extend(samples.to_le_bytes());
    page.extend(b"ours\0\0\0\0\0\0\0\0");
    let full = body.len() / 255;
    page.push(u8::try_from(full + 1).expect("it fits a page"));
    page.extend(vec![255; full]);
    page.push((body.len() % 255) as u8);
    page.extend(body);
    let sum = page.iter().fold(0u32, |sum, byte| {
        (0..8).rev().fold(sum, |sum, bit| {
            let one = (sum >> 31) ^ u32::from((byte >> bit) & 1);
            (sum << 1) ^ (one * 0x04c1_1db7)
        })
    });
    page[22..26].copy_from_slice(&sum.to_le_bytes());
    page
}

/// A recording of so many half seconds.
pub fn opus(halves: u64) -> Vec<u8> {
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend((LEAD_IN as u16).to_le_bytes());
    head.extend([0; 7]);
    let mut file = page(0, &head);
    file.extend(page(0, b"OpusTags"));
    for n in 1..=halves {
        file.extend(page(LEAD_IN + n * HALF_SECOND, &[n as u8; 700]));
    }
    file
}
