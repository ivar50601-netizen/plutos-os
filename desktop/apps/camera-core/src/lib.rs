//! Pikko Camera core: straighten a photo of a page and save it as PDF.
//! GTK-free; heavy work runs in the `pikko-scan` helper, never in the UI.
#![allow(
    clippy::collapsible_if,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

mod close;
mod pdf;
#[cfg(feature = "capture")]
mod pipeline;
#[cfg(feature = "capture")]
mod portal;
mod scan;

#[cfg(feature = "capture")]
pub use pipeline::{CameraSource, Capture, CaptureEvent};
#[cfg(feature = "capture")]
pub use portal::{
    CameraError, CameraPortal, Portal, map_portal_error, request_camera, request_camera_via,
};

pub use close::{CLOSE_ASK_PATIENCE, CloseAsk, close_ask};
pub use pdf::{MAX_PAGES, pages_to_pdf};
pub use scan::{Enhance, Point, enhance, find_page, flatten};

use image::RgbImage;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no page found in the photo")]
    NoPage,
    #[error("too many pages: {0} (at most {MAX_PAGES})")]
    TooManyPages(usize),
    #[error("nothing to scan")]
    Empty,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("image: {0}")]
    Image(#[from] image::ImageError),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Find, flatten and enhance every photo. Fails on the first photo with no page.
pub fn scan_images(photos: &[RgbImage], mode: Enhance) -> Result<Vec<RgbImage>> {
    if photos.is_empty() {
        return Err(Error::Empty);
    }
    if photos.len() > MAX_PAGES {
        return Err(Error::TooManyPages(photos.len()));
    }
    photos
        .iter()
        .map(|p| {
            let quad = find_page(p).ok_or(Error::NoPage)?;
            Ok(enhance(&flatten(p, quad), mode))
        })
        .collect()
}
