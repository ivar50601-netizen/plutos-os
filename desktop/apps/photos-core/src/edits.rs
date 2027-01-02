//! Non-destructive photo edits. An `EditStack` is a few numbers kept outside the photo folder;
//! the original file is never written. "Save a copy" makes `<name> (edited).jpg` beside it,
//! through a temp file and an atomic no-overwrite link.
use crate::thumb::{decode, is_heif};
use image::{DynamicImage, RgbImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("photo: {0}")]
    Photo(#[from] crate::Error),
    #[error("image: {0}")]
    Image(#[from] image::ImageError),
    #[error("invalid edit: {0}")]
    Invalid(String),
    #[error("edit file: {0}")]
    Json(#[from] serde_json::Error),
}

/// A crop as percentages of the (rotated) image: left, top, width, height, each 0..=100.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CropPct {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl CropPct {
    /// Refuses negatives, anything past 100 %, non-finite numbers and zero area.
    pub fn validate(&self) -> Result<(), EditError> {
        let all = [self.x, self.y, self.w, self.h];
        if all.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(EditError::Invalid(
                "crop has a negative or non-finite value".into(),
            ));
        }
        if self.w <= 0.0 || self.h <= 0.0 {
            return Err(EditError::Invalid("crop has no area".into()));
        }
        if self.x + self.w > 100.0 || self.y + self.h > 100.0 {
            return Err(EditError::Invalid("crop goes past the image edge".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EditStack {
    pub rotate_quarters: u8,
    pub crop: Option<CropPct>,
    pub brightness: i8,
    pub contrast: i8,
    pub saturation: i8,
    pub auto: bool,
}

impl EditStack {
    pub fn validate(&self) -> Result<(), EditError> {
        for (n, v) in [
            ("brightness", self.brightness),
            ("contrast", self.contrast),
            ("saturation", self.saturation),
        ] {
            if !(-100..=100).contains(&v) {
                return Err(EditError::Invalid(format!("{n} must be -100 to 100")));
            }
        }
        if let Some(c) = &self.crop {
            c.validate()?;
        }
        Ok(())
    }

    pub fn is_identity(&self) -> bool {
        self.rotate_quarters.is_multiple_of(4)
            && self.crop.is_none()
            && self.brightness == 0
            && self.contrast == 0
            && self.saturation == 0
            && !self.auto
    }

    /// Parse an edit file. Unknown fields and out-of-range values are refused.
    pub fn from_json(s: &str) -> Result<Self, EditError> {
        let e: EditStack = serde_json::from_str(s)?;
        e.validate()?;
        Ok(e)
    }
}

fn luma(p: &[u8]) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

/// Brightness at the given percentile of the image's luma (0.0..=1.0).
fn percentile(rgb: &RgbImage, q: f64) -> u8 {
    let mut hist = [0u64; 256];
    for p in rgb.pixels() {
        hist[luma(&p.0).round().clamp(0.0, 255.0) as usize] += 1;
    }
    let total: u64 = hist.iter().sum();
    let want = (total as f64 * q).ceil().max(1.0) as u64;
    let mut acc = 0;
    for (v, n) in hist.iter().enumerate() {
        acc += n;
        if acc >= want {
            return v as u8;
        }
    }
    255
}

/// Pure and deterministic. A stack that changes nothing returns the pixels unchanged.
/// Order: rotate, crop, auto levels, brightness, contrast, saturation.
pub fn apply(img: &DynamicImage, e: &EditStack) -> DynamicImage {
    if e.is_identity() {
        return img.clone();
    }
    let mut img = match e.rotate_quarters % 4 {
        1 => img.rotate90(),
        2 => img.rotate180(),
        3 => img.rotate270(),
        _ => img.clone(),
    };
    // an invalid crop is skipped here; callers validate before they store or save
    if let Some(c) = e.crop.filter(|c| c.validate().is_ok()) {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let x = ((c.x / 100.0 * w).round() as u32).min(img.width() - 1);
        let y = ((c.y / 100.0 * h).round() as u32).min(img.height() - 1);
        let cw = ((c.w / 100.0 * w).round() as u32).clamp(1, img.width() - x);
        let ch = ((c.h / 100.0 * h).round() as u32).clamp(1, img.height() - y);
        img = img.crop_imm(x, y, cw, ch);
    }
    let mut rgb = img.to_rgb8();

    // levels: one linear stretch for all channels so hues do not shift
    let (mut scale, mut offset) = (1.0f32, 0.0f32);
    if e.auto {
        let (lo, hi) = (percentile(&rgb, 0.01) as f32, percentile(&rgb, 0.99) as f32);
        if hi > lo {
            scale = 255.0 / (hi - lo);
            offset = -lo * scale;
        }
    }
    let bright = e.brightness as f32 * 2.55;
    let c = e.contrast as f32 * 2.55;
    let cfac = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
    let sat = 1.0 + e.saturation as f32 / 100.0;

    for p in rgb.pixels_mut() {
        let mut v = [0f32; 3];
        for i in 0..3 {
            let x = (p.0[i] as f32 * scale + offset).clamp(0.0, 255.0);
            let x = x + bright;
            v[i] = (cfac * (x - 128.0) + 128.0).clamp(0.0, 255.0);
        }
        if e.saturation != 0 {
            let g = luma(&[v[0] as u8, v[1] as u8, v[2] as u8]);
            for x in v.iter_mut() {
                *x = (g + (*x - g) * sat).clamp(0.0, 255.0);
            }
        }
        p.0 = [v[0].round() as u8, v[1].round() as u8, v[2].round() as u8];
    }
    DynamicImage::ImageRgb8(rgb)
}

/// Decode with the EXIF orientation baked in (the saved copy resets the tag to 1).
fn load_upright(src: &Path) -> Result<DynamicImage, EditError> {
    let mut img = decode(src)?;
    if !is_heif(src) {
        let o = image::metadata::Orientation::from_exif(crate::exif::read_exif(src).orientation)
            .unwrap_or(image::metadata::Orientation::NoTransforms);
        img.apply_orientation(o);
    }
    Ok(img)
}

// ---- EXIF for the saved copy -------------------------------------------------------------

/// The TIFF part of the first Exif APP1 segment of a JPEG, if any.
fn jpeg_exif_tiff(data: &[u8]) -> Option<&[u8]> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= data.len() && data[i] == 0xFF {
        let m = data[i + 1];
        if m == 0xDA || m == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if len < 2 || i + 2 + len > data.len() {
            break;
        }
        let body = &data[i + 4..i + 2 + len];
        if m == 0xE1 && body.starts_with(b"Exif\0\0") {
            return Some(&body[6..]);
        }
        i += 2 + len;
    }
    None
}

/// The tags an edited copy leaves behind, beside the thumbnail's own: where one
/// program keeps its own notes or pictures. MakerNote, SubIFDs, Photoshop's and
/// XMP's blocks, and Microsoft's padding.
const LEFT_BEHIND: [u16; 5] = [0x927C, 0x014A, 0x8649, 0x02BC, 0xEA1C];

/// The details of the original that are true of an edited copy too (when, where
/// and with what it was taken), written anew. What described the original's own
/// picture is left out, and the copy is upright.
fn details_for_copy(tiff: &[u8]) -> Option<Vec<u8>> {
    use exif::{Field, In, Tag, Value};
    let mut reader = exif::Reader::new();
    let exif = reader
        .continue_on_error(true)
        .read_raw(tiff.to_vec())
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()?;
    let upright = Field {
        tag: Tag::Orientation,
        ifd_num: In::PRIMARY,
        value: Value::Short(vec![1]),
    };
    let mut seen = std::collections::HashSet::from([Tag::Orientation]);
    let mut writer = exif::experimental::Writer::new();
    writer.push_field(&upright);
    for f in exif.fields() {
        if f.ifd_num == In::PRIMARY
            && !LEFT_BEHIND.contains(&f.tag.number())
            && !matches!(f.value, Value::Unknown(..))
            && !holds_a_picture(&f.value)
            && seen.insert(f.tag)
        {
            writer.push_field(f);
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    writer.write(&mut out, exif.little_endian()).ok()?;
    Some(out.into_inner())
}

/// Whether a JPEG starts anywhere in the bytes of `v`.
fn holds_a_picture(v: &exif::Value) -> bool {
    let bytes = match v {
        exif::Value::Undefined(b, _) | exif::Value::Byte(b) => b,
        _ => return false,
    };
    bytes.windows(3).any(|w| w == [0xFF, 0xD8, 0xFF])
}

fn rationals(deg: f64) -> [u8; 24] {
    let d = deg.abs();
    let whole = d.floor();
    let m = (d - whole) * 60.0;
    let mi = m.floor();
    let s = ((m - mi) * 60.0 * 10_000.0).round() as u32;
    let mut out = [0u8; 24];
    for (k, (n, den)) in [(whole as u32, 1u32), (mi as u32, 1), (s, 10_000)]
        .iter()
        .enumerate()
    {
        out[k * 8..k * 8 + 4].copy_from_slice(&n.to_be_bytes());
        out[k * 8 + 4..k * 8 + 8].copy_from_slice(&den.to_be_bytes());
    }
    out
}

/// A small big-endian EXIF block: Orientation = 1 and, when known, the GPS position.
fn minimal_tiff(lat_lon: Option<(f32, f32)>) -> Vec<u8> {
    let mut t = b"MM\0*\0\0\0\x08".to_vec();
    let n0: u16 = if lat_lon.is_some() { 2 } else { 1 };
    t.extend(n0.to_be_bytes());
    t.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 1, 0, 0]); // Orientation SHORT 1
    let gps_off = 8 + 2 + n0 as u32 * 12 + 4;
    if lat_lon.is_some() {
        t.extend([0x88, 0x25, 0, 4, 0, 0, 0, 1]);
        t.extend(gps_off.to_be_bytes());
    }
    t.extend([0, 0, 0, 0]); // no next IFD
    if let Some((lat, lon)) = lat_lon {
        let data_off = gps_off + 2 + 4 * 12 + 4;
        t.extend(4u16.to_be_bytes());
        let lat_ref = if lat < 0.0 { b'S' } else { b'N' };
        let lon_ref = if lon < 0.0 { b'W' } else { b'E' };
        t.extend([0, 1, 0, 2, 0, 0, 0, 2]);
        t.extend([lat_ref, 0, 0, 0]);
        t.extend([0, 2, 0, 5, 0, 0, 0, 3]);
        t.extend(data_off.to_be_bytes());
        t.extend([0, 3, 0, 2, 0, 0, 0, 2]);
        t.extend([lon_ref, 0, 0, 0]);
        t.extend([0, 4, 0, 5, 0, 0, 0, 3]);
        t.extend((data_off + 24).to_be_bytes());
        t.extend([0, 0, 0, 0]);
        t.extend(rationals(lat as f64));
        t.extend(rationals(lon as f64));
    }
    t
}

/// The EXIF to carry into the copy: the original's details (`details_for_copy`), or a minimal
/// block built from what could be read.
fn exif_for_copy(src: &Path) -> Vec<u8> {
    if let Ok(data) = std::fs::read(src)
        && let Some(tiff) = jpeg_exif_tiff(&data)
        && let Some(t) = details_for_copy(tiff)
        && t.len() + 8 <= 65_535
    {
        return t;
    }
    minimal_tiff(crate::exif::read_exif(src).lat_lon)
}

fn splice_exif(jpeg: Vec<u8>, tiff: &[u8]) -> Vec<u8> {
    if jpeg.len() < 2 || tiff.len() + 8 > 65_535 {
        return jpeg;
    }
    let mut out = Vec::with_capacity(jpeg.len() + tiff.len() + 10);
    out.extend_from_slice(&jpeg[..2]);
    out.extend([0xFF, 0xE1]);
    out.extend(((tiff.len() + 8) as u16).to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(tiff);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>, EditError> {
    let rgb = img.to_rgb8();
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality).encode_image(&rgb)?;
    Ok(buf)
}

/// Write `<name> (edited).jpg`, or `(edited 2)` and so on, into `dir` (normally the original's
/// folder). The bytes go to a temp file first and are linked into place, which fails rather than
/// replace anything, so no existing file is ever overwritten. The original is only read.
pub fn save_copy(src: &Path, e: &EditStack, dir: &Path) -> Result<PathBuf, EditError> {
    e.validate()?;
    let out = apply(&load_upright(src)?, e);
    let jpeg = splice_exif(encode_jpeg(&out, 90)?, &exif_for_copy(src));

    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("photo")
        .to_string();
    let tmp = dir.join(format!(".{stem}.{}.edit.tmp", std::process::id()));
    let res = (|| -> Result<PathBuf, EditError> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(&jpeg)?;
        f.sync_all()?;
        for n in 1u32..10_000 {
            let name = if n == 1 {
                format!("{stem} (edited).jpg")
            } else {
                format!("{stem} (edited {n}).jpg")
            };
            let target = dir.join(name);
            if target.symlink_metadata().is_ok() {
                continue;
            }
            match std::fs::hard_link(&tmp, &target) {
                Ok(()) => return Ok(target),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => {
                    // a filesystem without hard links: rename, after the check above
                    std::fs::rename(&tmp, &target)?;
                    return Ok(target);
                }
            }
        }
        Err(EditError::Invalid("too many edited copies".into()))
    })();
    let _ = std::fs::remove_file(&tmp);
    res
}

/// A JPEG of the edited photo for the editor view, long edge at most `edge` (and never above
/// 1,600 px, never enlarged).
pub fn preview(src: &Path, e: &EditStack, edge: u32) -> Result<Vec<u8>, EditError> {
    e.validate()?;
    let edge = edge.clamp(1, 1600);
    let mut img = load_upright(src)?;
    if img.width().max(img.height()) > edge {
        img = img.resize(edge, edge, image::imageops::FilterType::Triangle);
    }
    encode_jpeg(&apply(&img, e), 85)
}

/// The photo as an upright JPEG for the viewer, long edge at most `edge` (never above 2,400 px,
/// never enlarged). Reads only.
pub fn view_jpeg(src: &Path, edge: u32) -> Result<Vec<u8>, EditError> {
    let edge = edge.clamp(1, 2400);
    let mut img = load_upright(src)?;
    if img.width().max(img.height()) > edge {
        img = img.resize(edge, edge, image::imageops::FilterType::Triangle);
    }
    encode_jpeg(&img, 88)
}

// ---- where edits live ------------------------------------------------------------------

/// `~/.local/share/pikko/photos` (honours XDG_DATA_HOME).
pub fn default_data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(base.join("pikko").join("photos"))
}

/// `<data_dir>/edits/<sha256 of the photo's path>.json`: never beside the photo.
pub fn edits_file(data_dir: &Path, photo: &Path) -> PathBuf {
    let h = Sha256::digest(photo.as_os_str().as_encoded_bytes());
    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
    data_dir.join("edits").join(format!("{hex}.json"))
}

/// The saved stack for a photo; none saved gives the identity stack.
pub fn load_stack(data_dir: &Path, photo: &Path) -> Result<EditStack, EditError> {
    match std::fs::read_to_string(edits_file(data_dir, photo)) {
        Ok(s) => EditStack::from_json(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(EditStack::default()),
        Err(e) => Err(e.into()),
    }
}

/// Save atomically (temp file, then rename).
pub fn store_stack(data_dir: &Path, photo: &Path, e: &EditStack) -> Result<(), EditError> {
    e.validate()?;
    let file = edits_file(data_dir, photo);
    let dir = file.parent().unwrap_or(data_dir);
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".edit.{}.tmp", std::process::id()));
    let res = (|| -> Result<(), EditError> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string(e)?.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &file)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod copy_details {
    use super::*;
    use exif::experimental::Writer;
    use exif::{Field, In, Rational, Tag, Value};

    /// The details the copy keeps, and only the edited picture.
    #[test]
    fn an_edited_copy_keeps_the_details_and_only_its_own_picture() {
        let field = |tag, value| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        };
        let text = |t: &str| Value::Ascii(vec![t.as_bytes().to_vec()]);
        let dms = |d| Value::Rational([(d, 1), (30, 1), (0, 1)].map(Rational::from).to_vec());
        let small = [
            &[0xFF, 0xD8, 0xFF, 0xDB][..],
            b"the whole picture",
            &[0xFF, 0xD9],
        ]
        .concat();
        let noted = [b"Maker\0".as_slice(), &small].concat();
        let fields = [
            field(Tag::Make, text("Maker")),
            field(Tag::Orientation, Value::Short(vec![1])),
            field(Tag::DateTimeOriginal, text("2024:05:06 07:08:09")),
            field(Tag::MakerNote, Value::Undefined(noted.clone(), 0)),
            // A maker's own tag, under a number nobody has heard of.
            field(Tag(exif::Context::Tiff, 0xC7A1), Value::Byte(noted)),
            field(Tag::GPSLatitudeRef, text("N")),
            field(Tag::GPSLatitude, dms(25)),
            field(Tag::GPSLongitudeRef, text("E")),
            field(Tag::GPSLongitude, dms(55)),
        ];
        for little_endian in [false, true] {
            let mut w = Writer::new();
            fields.iter().for_each(|f| w.push_field(f));
            w.set_jpeg(&small, In::THUMBNAIL);
            let mut tiff = std::io::Cursor::new(Vec::new());
            w.write(&mut tiff, little_endian).unwrap();

            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("photo.jpg");
            let img = DynamicImage::new_rgb8(40, 30);
            let jpeg = splice_exif(encode_jpeg(&img, 90).unwrap(), &tiff.into_inner());
            std::fs::write(&src, jpeg).unwrap();
            let whole = |p: &Path| {
                let data = std::fs::read(p).unwrap();
                data.windows(17).any(|w| w == b"the whole picture")
            };
            assert!(whole(&src));

            let copy = save_copy(&src, &EditStack::default(), dir.path()).unwrap();
            assert!(!whole(&copy));
            let info = crate::exif::read_exif(&copy);
            assert_eq!(info, crate::exif::read_exif(&src));
            assert_eq!(info.lat_lon, Some((25.5, 55.5)));
            assert!(info.taken_unix.is_some());
            let data = std::fs::read(&copy).unwrap();
            let kept = exif::Reader::new()
                .read_raw(jpeg_exif_tiff(&data).unwrap().to_vec())
                .unwrap();
            assert!(kept.get_field(Tag::Make, In::PRIMARY).is_some());
            assert!(kept.fields().all(|f| f.ifd_num == In::PRIMARY));
        }
    }
}
