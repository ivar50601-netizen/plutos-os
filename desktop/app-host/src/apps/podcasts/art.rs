use image::{ImageFormat, ImageReader, Limits, Rgb, RgbImage};
use std::io::Cursor;

/// The long edge of a small copy, in pixels.
const EDGE: u32 = 320;

/// A small JPEG of a picture from the network. `None` when it isn't one, or is far too big.
pub fn shrink(picture: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(picture))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(6000);
    limits.max_image_height = Some(6000);
    limits.max_alloc = Some(160 << 20);
    reader.limits(limits);
    let small = reader.decode().ok()?.thumbnail(EDGE, EDGE).to_rgba8();
    // What can be seen through is white.
    let flat = RgbImage::from_fn(small.width(), small.height(), |x, y| {
        let [r, g, b, a] = small.get_pixel(x, y).0;
        let on_white = |c: u8| 255 - ((255 - u32::from(c)) * u32::from(a) / 255) as u8;
        Rgb([r, g, b].map(on_white))
    });
    let mut out = Cursor::new(Vec::new());
    flat.write_to(&mut out, ImageFormat::Jpeg).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn png(w: u32, h: u32, of: Rgba<u8>) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbaImage::from_pixel(w, h, of)
            .write_to(&mut out, ImageFormat::Png)
            .expect("a picture");
        out.into_inner()
    }

    #[test]
    fn a_small_jpeg_on_white() {
        let small = shrink(&png(900, 600, Rgba([0, 0, 0, 0]))).expect("a small one");
        assert_eq!(image::guess_format(&small).ok(), Some(ImageFormat::Jpeg));
        let small = image::load_from_memory(&small)
            .expect("a picture")
            .to_rgb8();
        assert_eq!(small.dimensions(), (320, 213));
        assert!(small.get_pixel(100, 100).0.iter().all(|c| *c > 250));
    }

    #[test]
    fn what_is_no_picture_or_far_too_big_gives_none() {
        assert_eq!(shrink(b"<html>no picture</html>"), None);
        assert_eq!(shrink(b""), None);
        assert_eq!(shrink(&png(6001, 1, Rgba([9, 9, 9, 255]))), None);
        let whole = png(300, 300, Rgba([9, 9, 9, 255]));
        assert_eq!(shrink(&whole[..whole.len() / 2]), None);
    }
}
