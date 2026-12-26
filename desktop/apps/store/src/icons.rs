//! Icons: a store listing names a file in the helper's local cache; the page
//! gets `pikko://app/store/icon/<token>`, served from memory after the file
//! has been checked to be a PNG or JPEG. Anything else shows the generic icon.
//! An app's bigger pictures work the same way at `store/picture/<token>`;
//! one that can't be shown has no address at all.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use pikko_appsrc::picture::picture_info;

/// What an icon shows when the listing has none or its file is not a picture.
pub const GENERIC_URL: &str = "pikko://app/store/generic.svg";
pub const GENERIC_SVG: &str = concat!(
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\">",
    "<rect width=\"64\" height=\"64\" rx=\"14\" fill=\"#F2F4F8\"/>",
    "<rect x=\"16\" y=\"16\" width=\"14\" height=\"14\" rx=\"4\" fill=\"#8FB0FF\"/>",
    "<rect x=\"34\" y=\"16\" width=\"14\" height=\"14\" rx=\"4\" fill=\"#1F4FC4\"/>",
    "<rect x=\"16\" y=\"34\" width=\"14\" height=\"14\" rx=\"4\" fill=\"#7BDCC0\"/>",
    "<rect x=\"34\" y=\"34\" width=\"14\" height=\"14\" rx=\"4\" fill=\"#181C24\"/></svg>",
);

const MAX_ICON_BYTES: u64 = 1024 * 1024;
const MAX_TOKENS: usize = 400;
const PREFIX: &str = "store/icon/";
const MAX_PICTURE_BYTES: u64 = 3 * 1024 * 1024;
const MAX_PICTURE_TOKENS: usize = 200;
const PICTURE_PREFIX: &str = "store/picture/";

/// The picture type of a file's first bytes, or `None` when it is neither a
/// PNG nor a JPEG.
pub fn sniff(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// Reads an icon file: a regular file of at most 1 MB that is a PNG or JPEG.
pub fn read_icon(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let bytes = read_file(path, MAX_ICON_BYTES)?;
    let mime = sniff(&bytes)?;
    Some((bytes, mime))
}

/// Reads a bigger picture: at most 3 MB, and a still PNG or JPEG that doesn't
/// unpack into something huge.
pub fn read_picture(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let bytes = read_file(path, MAX_PICTURE_BYTES)?;
    let mime = picture_info(&bytes)?.mime;
    Some((bytes, mime))
}

fn read_file(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)
        .ok()?
        .take(max)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Files the page may ask for by token; the oldest token goes when there are
/// too many.
#[derive(Default)]
struct Tokens {
    by_token: HashMap<String, PathBuf>,
    order: VecDeque<String>,
}

impl Tokens {
    fn add(&mut self, path: &Path, max: usize) -> String {
        let token = uuid::Uuid::new_v4().simple().to_string();
        self.by_token.insert(token.clone(), path.to_owned());
        self.order.push_back(token.clone());
        while self.order.len() > max {
            if let Some(old) = self.order.pop_front() {
                self.by_token.remove(&old);
            }
        }
        token
    }

    fn get(&self, token: &str) -> Option<&PathBuf> {
        if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.by_token.get(token)
    }
}

#[derive(Default)]
pub struct Icons {
    icons: Tokens,
    pictures: Tokens,
}

impl Icons {
    /// The URL to show for `path`: a fresh token when the file is a real
    /// picture, the generic icon otherwise.
    pub fn url_for(&mut self, path: Option<&Path>) -> String {
        let Some(path) = path.filter(|p| p.is_absolute()) else {
            return GENERIC_URL.to_owned();
        };
        if read_icon(path).is_none() {
            return GENERIC_URL.to_owned();
        }
        let token = self.icons.add(path, MAX_TOKENS);
        format!("pikko://app/{PREFIX}{token}")
    }

    /// The URL of a bigger picture, or `None` when it can't be shown.
    pub fn picture_url(&mut self, path: &Path) -> Option<String> {
        if !path.is_absolute() {
            return None;
        }
        read_picture(path)?;
        let token = self.pictures.add(path, MAX_PICTURE_TOKENS);
        Some(format!("pikko://app/{PICTURE_PREFIX}{token}"))
    }

    /// The bytes for `store/icon/<token>` or `store/picture/<token>`; checked
    /// again on every read.
    pub fn bytes(&self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        if let Some(token) = key.strip_prefix(PICTURE_PREFIX) {
            return read_picture(self.pictures.get(token)?);
        }
        read_icon(self.icons.get(key.strip_prefix(PREFIX)?)?)
    }
}
