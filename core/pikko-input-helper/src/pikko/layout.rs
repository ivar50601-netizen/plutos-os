//! Screens and pictures, as plain numbers (every platform compiles this).
//! Layout positions and sizes are logical points; a frame's pixels are
//! `scale` times as many as the points it covers.

use pikko_agent::computer::{HelperError, Rect};

/// One screen as the compositor lays it out.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub logical_w: i32,
    pub logical_h: i32,
    /// Pixels per point.
    pub scale: f64,
}

impl OutputInfo {
    /// From the mode in pixels and the scale: 3840x2160 at 2 is 1920x1080 points.
    pub fn from_mode(name: &str, x: i32, y: i32, pixel_w: i32, pixel_h: i32, scale: f64) -> Self {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        Self {
            name: name.to_string(),
            x,
            y,
            logical_w: (f64::from(pixel_w) / s).round() as i32,
            logical_h: (f64::from(pixel_h) / s).round() as i32,
            scale: s,
        }
    }

    /// The layout entry from what `wl_output` and `zxdg_output_v1` said: the
    /// current mode (in the screen's own pixel order, so turned a quarter it
    /// is the other way round to the layout), the integer scale, the
    /// transform and the logical place and size. Pixels per point are the
    /// upright mode's width over the logical width. None until a size is
    /// known.
    pub fn from_wl(
        name: &str,
        pos: (i32, i32),
        mode: Option<(i32, i32)>,
        factor: i32,
        transform: Transform,
        logical_size: Option<(i32, i32)>,
    ) -> Option<Self> {
        let factor = factor.max(1);
        let mode = mode.map(|(w, h)| if transform.swaps() { (h, w) } else { (w, h) });
        let (lw, lh) = logical_size.or_else(|| mode.map(|(w, h)| (w / factor, h / factor)))?;
        if lw <= 0 || lh <= 0 {
            return None;
        }
        let scale = match mode {
            Some((w, _)) if w > 0 => f64::from(w) / f64::from(lw),
            _ => f64::from(factor),
        };
        Some(Self {
            name: name.to_string(),
            x: pos.0,
            y: pos.1,
            logical_w: lw,
            logical_h: lh,
            scale,
        })
    }

    pub fn rect(&self) -> Rect {
        Rect {
            x: f64::from(self.x),
            y: f64::from(self.y),
            width: f64::from(self.logical_w),
            height: f64::from(self.logical_h),
        }
    }
}

/// An uncompressed picture, four bytes a pixel in R, G, B, A order.
#[derive(Debug, Clone, PartialEq)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// How a screen's copy is turned and flipped against what the person sees:
/// `wl_output`'s transform, in its numbering (KB #75). A copy of a turned
/// screen comes in the screen's own pixel order, not the way up the person
/// sees it: the compositor draws layout pixels into it through the inverse
/// of this transform, so this one, applied to the copy, gives the picture
/// upright. Every picture the helper makes is upright, so layout points
/// meet its pixels by the offset and the scale alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transform {
    #[default]
    Normal,
    R90,
    R180,
    R270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const ALL: [Transform; 8] = [
        Transform::Normal,
        Transform::R90,
        Transform::R180,
        Transform::R270,
        Transform::Flipped,
        Transform::Flipped90,
        Transform::Flipped180,
        Transform::Flipped270,
    ];

    /// From `wl_output.transform`'s number; one it doesn't define is
    /// none (the copy is then not a picture the helper can place).
    pub fn from_wl(v: u32) -> Option<Self> {
        Self::ALL.get(v as usize).copied()
    }

    /// Whether width and height trade places (a quarter or three-quarter turn).
    pub fn swaps(self) -> bool {
        matches!(
            self,
            Transform::R90 | Transform::R270 | Transform::Flipped90 | Transform::Flipped270
        )
    }

    /// The upright size of a `w` by `h` copy.
    pub fn upright_size(self, w: u32, h: u32) -> (u32, u32) {
        if self.swaps() { (h, w) } else { (w, h) }
    }

    /// Where box `(x, y, bw, bh)` of a `w` by `h` copy is in the upright
    /// picture (wlroots' `wlr_box_transform` by this transform).
    pub fn box_upright(
        self,
        (x, y, bw, bh): (u32, u32, u32, u32),
        w: u32,
        h: u32,
    ) -> (u32, u32, u32, u32) {
        let (ow, oh) = if self.swaps() { (bh, bw) } else { (bw, bh) };
        // Saturating: a box that reaches past the copy is clipped, not wrapped.
        let right = |n: u32, at: u32, size: u32| n.saturating_sub(at).saturating_sub(size);
        let (nx, ny) = match self {
            Transform::Normal => (x, y),
            Transform::R90 => (right(h, y, bh), x),
            Transform::R180 => (right(w, x, bw), right(h, y, bh)),
            Transform::R270 => (y, right(w, x, bw)),
            Transform::Flipped => (right(w, x, bw), y),
            Transform::Flipped90 => (y, x),
            Transform::Flipped180 => (x, right(h, y, bh)),
            Transform::Flipped270 => (right(h, y, bh), right(w, x, bw)),
        };
        (nx, ny, ow, oh)
    }

    /// Where pixel `(x, y)` of a `w` by `h` copy is in the upright picture.
    pub fn px_upright(self, x: u32, y: u32, w: u32, h: u32) -> (u32, u32) {
        let (ux, uy, _, _) = self.box_upright((x, y, 1, 1), w, h);
        (ux, uy)
    }
}

/// `frame` (a copy in the screen's own pixel order) the way up the person
/// sees it. A copy that isn't turned is given back as it is, and so is one
/// whose buffer isn't width x height x 4 bytes (it is not read past its end).
pub fn upright(frame: RgbaFrame, t: Transform) -> RgbaFrame {
    let (w, h) = (frame.width, frame.height);
    let size = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4));
    if t == Transform::Normal || size != Some(frame.rgba.len()) {
        return frame;
    }
    let (uw, uh) = t.upright_size(w, h);
    let mut rgba = vec![0u8; frame.rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let (ux, uy) = t.px_upright(x, y, w, h);
            let from = (y as usize * w as usize + x as usize) * 4;
            let to = (uy as usize * uw as usize + ux as usize) * 4;
            rgba[to..to + 4].copy_from_slice(&frame.rgba[from..from + 4]);
        }
    }
    let mut old = frame.rgba;
    // The copy's pixels in their first order are wiped, as the copy's bytes are.
    zeroize::Zeroize::zeroize(&mut old);
    RgbaFrame {
        width: uw,
        height: uh,
        rgba,
    }
}

/// Every screen as a rectangle in logical points, in the order given.
pub fn screens_from(outputs: &[OutputInfo]) -> Vec<Rect> {
    outputs.iter().map(OutputInfo::rect).collect()
}

/// The pixel box `(left, top, width, height)` of `window` (layout points)
/// inside a frame of `out`, clipped to the frame. None if nothing of the
/// window is on this output.
pub fn window_pixels(
    frame_w: u32,
    frame_h: u32,
    out: &OutputInfo,
    window: Rect,
) -> Option<(u32, u32, u32, u32)> {
    let all = [window.x, window.y, window.width, window.height];
    if !all.iter().all(|v| v.is_finite()) || window.width <= 0.0 || window.height <= 0.0 {
        return None;
    }
    let left = ((window.x - f64::from(out.x)) * out.scale).floor().max(0.0);
    let top = ((window.y - f64::from(out.y)) * out.scale).floor().max(0.0);
    let right = ((window.x + window.width - f64::from(out.x)) * out.scale)
        .ceil()
        .min(f64::from(frame_w));
    let bottom = ((window.y + window.height - f64::from(out.y)) * out.scale)
        .ceil()
        .min(f64::from(frame_h));
    if right <= left || bottom <= top {
        return None;
    }
    Some((
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    ))
}

/// The part of `frame` (the whole of `out`) that `window` covers.
pub fn crop_window(frame: &RgbaFrame, out: &OutputInfo, window: Rect) -> Option<RgbaFrame> {
    let (left, top, w, h) = window_pixels(frame.width, frame.height, out, window)?;
    if frame.rgba.len() < frame.width as usize * frame.height as usize * 4 {
        return None;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for row in top..top + h {
        let start = (row as usize * frame.width as usize + left as usize) * 4;
        rgba.extend_from_slice(&frame.rgba[start..start + w as usize * 4]);
    }
    Some(RgbaFrame {
        width: w,
        height: h,
        rgba,
    })
}

/// A PNG of the frame.
pub fn frame_to_png(f: &RgbaFrame) -> Result<Vec<u8>, HelperError> {
    let bad = || HelperError::Failed("I couldn't make a picture of the screen.".into());
    if f.width == 0 || f.height == 0 || f.rgba.len() != f.width as usize * f.height as usize * 4 {
        return Err(bad());
    }
    let mut out = Vec::new();
    let img = image::RgbaImage::from_raw(f.width, f.height, f.rgba.clone()).ok_or_else(bad)?;
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|_| bad())?;
    Ok(out)
}

/// How a shared-memory pixel is laid out in memory (byte order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Px {
    /// B, G, R, A: wl_shm Argb8888 on little-endian machines.
    Bgra,
    /// B, G, R, X: Xrgb8888.
    Bgrx,
    /// R, G, B, A: Abgr8888.
    Rgba,
    /// R, G, B, X: Xbgr8888.
    Rgbx,
}

/// Rows of `stride` bytes read from shared memory, as an RGBA frame. `x`
/// formats get a full alpha. `y_invert` says the rows came bottom first.
pub fn frame_from_shm(
    data: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    px: Px,
    y_invert: bool,
) -> Option<RgbaFrame> {
    let (w, h, stride) = (width as usize, height as usize, stride as usize);
    if w == 0 || h == 0 || stride < w.checked_mul(4)? || data.len() < stride.checked_mul(h)? {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for r in 0..h {
        let row = if y_invert { h - 1 - r } else { r };
        for p in data[row * stride..row * stride + w * 4].chunks_exact(4) {
            let (r, g, b, a) = match px {
                Px::Bgra => (p[2], p[1], p[0], p[3]),
                Px::Bgrx => (p[2], p[1], p[0], 255),
                Px::Rgba => (p[0], p[1], p[2], p[3]),
                Px::Rgbx => (p[0], p[1], p[2], 255),
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some(RgbaFrame {
        width,
        height,
        rgba,
    })
}

/// One window as [`keep_only`] sees it: where it is, its place in the stack
/// (0 is the front), and whether the session may see and read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub rect: Rect,
    pub stacking: u32,
    pub allowed: bool,
}

/// Blacks out every pixel of `frame` (a picture of `out`) but the parts of
/// allowed windows that no other window covers (Task 24). Fail closed:
/// what isn't an allowed window is black, so a window that appeared since
/// the list was read, a popup or menu outside its window, and the desktop
/// behind are too. With `all_black` (the focused window, whose popups may
/// lie anywhere, isn't allowed) the whole picture is black.
pub fn keep_only(frame: &mut RgbaFrame, out: &OutputInfo, windows: &[Shown], all_black: bool) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut keep = vec![false; w * h];
    if !all_black {
        // Back to front: what is in front decides.
        let mut order: Vec<&Shown> = windows.iter().collect();
        order.sort_by_key(|s| std::cmp::Reverse(s.stacking));
        for s in order {
            let Some((left, top, bw, bh)) = window_pixels(frame.width, frame.height, out, s.rect)
            else {
                continue;
            };
            for row in top as usize..(top + bh) as usize {
                keep[row * w + left as usize..row * w + (left + bw) as usize].fill(s.allowed);
            }
        }
    }
    for (i, px) in frame.rgba.chunks_exact_mut(4).enumerate() {
        if !keep.get(i).copied().unwrap_or(false) {
            px.copy_from_slice(&[0, 0, 0, 255]);
        }
    }
}

/// What decides a picture's black-out over one area (Task 35): whether
/// the whole picture is black (the focused window isn't allowed), and
/// every window that reaches into `area` (layout points), with its place
/// in the stack and whether it is allowed. A canvas's kept picture is
/// sent again only while this is the same as when it was taken: a change
/// of focus or of an overlapping window draws nothing on the canvas, yet
/// changes what [`keep_only`] leaves of it.
#[derive(Debug, Clone, PartialEq)]
pub struct BlackOut {
    pub all_black: bool,
    pub over: Vec<Shown>,
}

/// [`BlackOut`] of `windows` (and `all_black`) over `area`, in stacking
/// order.
pub fn black_out_over(windows: &[Shown], all_black: bool, area: Rect) -> BlackOut {
    let meets = |r: &Rect| {
        r.x < area.x + area.width
            && area.x < r.x + r.width
            && r.y < area.y + area.height
            && area.y < r.y + r.height
    };
    let mut over: Vec<Shown> = windows.iter().filter(|s| meets(&s.rect)).cloned().collect();
    over.sort_by_key(|s| s.stacking);
    BlackOut { all_black, over }
}

/// The output at the layout's origin-most position: leftmost, then topmost.
pub fn origin_most(outputs: &[OutputInfo]) -> Option<&OutputInfo> {
    outputs
        .iter()
        .min_by(|a, b| (a.x, a.y, &a.name).cmp(&(b.x, b.y, &b.name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_black_out_over_a_canvas_follows_focus_and_overlaps() {
        let r = |x: f64, y: f64, w: f64, h: f64| Rect {
            x,
            y,
            width: w,
            height: h,
        };
        let canvas = r(200.0, 150.0, 600.0, 400.0);
        let shown = |rect, stacking, allowed| Shown {
            rect,
            stacking,
            allowed,
        };
        let windows = vec![
            shown(r(200.0, 150.0, 600.0, 400.0), 0, true),
            shown(r(100.0, 100.0, 300.0, 200.0), 1, false),
            shown(r(1000.0, 600.0, 200.0, 150.0), 2, false),
        ];
        let now = black_out_over(&windows, false, canvas);
        assert_eq!(now.over.len(), 2, "the far window isn't over it");
        // Focus moved to a window that isn't allowed, far from the canvas:
        // the picture is black whole, so the key differs.
        assert_ne!(black_out_over(&windows, true, canvas), now);
        // The far window moving changes nothing over the canvas.
        let mut moved = windows.clone();
        moved[2].rect.x = 1100.0;
        assert_eq!(black_out_over(&moved, false, canvas), now);
        // One over it going in front does.
        let mut raised = windows;
        raised[1].stacking = 0;
        raised[0].stacking = 1;
        assert_ne!(black_out_over(&raised, false, canvas), now);
    }

    fn out(name: &str, x: i32, w: i32, h: i32, scale: f64) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            x,
            y: 0,
            logical_w: w,
            logical_h: h,
            scale,
        }
    }

    fn solid(w: u32, h: u32, rgba: [u8; 4]) -> RgbaFrame {
        RgbaFrame {
            width: w,
            height: h,
            rgba: rgba.repeat((w * h) as usize),
        }
    }

    fn put(f: &mut RgbaFrame, x: u32, y: u32, rgba: [u8; 4]) {
        let i = ((y * f.width + x) * 4) as usize;
        f.rgba[i..i + 4].copy_from_slice(&rgba);
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    #[test]
    fn screens_are_logical_points_with_scale() {
        let o = OutputInfo::from_mode("HDMI-1", 0, 0, 3840, 2160, 2.0);
        assert_eq!((o.logical_w, o.logical_h), (1920, 1080));
        assert_eq!(screens_from(&[o]), vec![rect(0.0, 0.0, 1920.0, 1080.0)]);
    }

    #[test]
    fn two_outputs_lay_out_side_by_side() {
        let a = out("HEADLESS-1", 0, 1440, 900, 1.0);
        let b = out("HEADLESS-2", 1440, 1440, 900, 1.0);
        assert_eq!(
            screens_from(&[a, b]),
            vec![
                rect(0.0, 0.0, 1440.0, 900.0),
                rect(1440.0, 0.0, 1440.0, 900.0)
            ]
        );
    }

    #[test]
    fn a_screen_need_not_start_at_zero() {
        // What the rig leaves after `rig_output_remove HEADLESS-1` (R26).
        let only = out("HEADLESS-2", 1440, 1440, 900, 1.0);
        assert_eq!(
            screens_from(std::slice::from_ref(&only)),
            vec![rect(1440.0, 0.0, 1440.0, 900.0)]
        );
        assert_eq!(origin_most(std::slice::from_ref(&only)), Some(&only));
    }

    #[test]
    fn the_origin_most_output_is_leftmost_then_topmost() {
        let a = out("B", 1440, 1440, 900, 1.0);
        let b = out("A", 0, 1440, 900, 1.0);
        assert_eq!(origin_most(&[a, b.clone()]), Some(&b));
        assert_eq!(origin_most(&[]), None);
    }

    #[test]
    fn crop_window_cuts_the_right_pixels_at_scale_2() {
        // A 400x200 point screen at 1000,0 is 800x400 pixels.
        let o = out("X", 1000, 400, 200, 2.0);
        let mut f = solid(800, 400, [0, 0, 0, 255]);
        // The window covers points (1010,20)-(1030,40): pixels (20,40)-(60,80).
        for y in 40..80 {
            for x in 20..60 {
                put(&mut f, x, y, [9, 8, 7, 255]);
            }
        }
        let c = crop_window(&f, &o, rect(1010.0, 20.0, 20.0, 20.0)).unwrap();
        assert_eq!((c.width, c.height), (40, 40));
        assert!(c.rgba.chunks_exact(4).all(|p| p == [9, 8, 7, 255]));
    }

    #[test]
    fn crop_window_clips_to_the_output() {
        let o = out("X", 0, 100, 100, 1.0);
        let f = solid(100, 100, [1, 2, 3, 255]);
        let c = crop_window(&f, &o, rect(90.0, 90.0, 50.0, 50.0)).unwrap();
        assert_eq!((c.width, c.height), (10, 10));
    }

    #[test]
    fn crop_outside_the_output_is_none() {
        let o = out("X", 0, 100, 100, 1.0);
        let f = solid(100, 100, [1, 2, 3, 255]);
        assert!(crop_window(&f, &o, rect(100.0, 0.0, 10.0, 10.0)).is_none());
        assert!(crop_window(&f, &o, rect(-50.0, 0.0, 10.0, 10.0)).is_none());
        assert!(crop_window(&f, &o, rect(f64::NAN, 0.0, 10.0, 10.0)).is_none());
        assert!(crop_window(&f, &o, rect(0.0, 0.0, 0.0, 10.0)).is_none());
    }

    #[test]
    fn png_round_trips() {
        let mut f = solid(3, 2, [10, 20, 30, 255]);
        put(&mut f, 2, 1, [200, 100, 50, 255]);
        let png = frame_to_png(&f).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!((back.width(), back.height()), (3, 2));
        assert_eq!(back.into_raw(), f.rgba);
    }

    #[test]
    fn a_frame_that_does_not_add_up_is_not_a_picture() {
        let bad = RgbaFrame {
            width: 2,
            height: 2,
            rgba: vec![0; 3],
        };
        assert!(frame_to_png(&bad).is_err());
    }

    #[test]
    fn shm_pixels_become_rgba() {
        // Two pixels a row, stride 12 (4 bytes of padding), two rows.
        let data = [
            1, 2, 3, 0, 4, 5, 6, 0, 99, 99, 99, 99, 7, 8, 9, 0, 10, 11, 12, 0, 99, 99, 99, 99,
        ];
        let f = frame_from_shm(&data, 2, 2, 12, Px::Bgrx, false).unwrap();
        assert_eq!(
            f.rgba,
            vec![3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
        let flipped = frame_from_shm(&data, 2, 2, 12, Px::Rgbx, true).unwrap();
        assert_eq!(
            flipped.rgba,
            vec![7, 8, 9, 255, 10, 11, 12, 255, 1, 2, 3, 255, 4, 5, 6, 255]
        );
        assert!(frame_from_shm(&data[..10], 2, 2, 12, Px::Bgra, false).is_none());
    }

    fn black_at(f: &RgbaFrame, x: u32, y: u32) -> bool {
        let i = ((y * f.width + x) * 4) as usize;
        f.rgba[i..i + 3] == [0, 0, 0]
    }

    /// Task 24: only an allowed window's own uncovered pixels stay; a window
    /// that appeared since the list was read, a popup or menu outside its
    /// window, and the desktop are black.
    #[test]
    fn keep_only_shows_allowed_windows_alone() {
        let o = out("A", 0, 200, 150, 1.0);
        let mut f = solid(200, 150, [200, 100, 50, 255]);
        let windows = [
            // An allowed window behind...
            Shown {
                rect: rect(0.0, 0.0, 100.0, 75.0),
                stacking: 1,
                allowed: true,
            },
            // ...partly under a refused one in front.
            Shown {
                rect: rect(80.0, 0.0, 60.0, 40.0),
                stacking: 0,
                allowed: false,
            },
        ];
        keep_only(&mut f, &o, &windows, false);
        assert!(!black_at(&f, 10, 10), "the allowed window");
        assert!(black_at(&f, 90, 10), "where the refused one covers it");
        assert!(black_at(&f, 120, 20), "the refused window");
        assert!(black_at(&f, 150, 100), "the desktop, a popup, a new window");
        assert!(black_at(&f, 50, 100), "below the allowed window");
    }

    #[test]
    fn a_new_window_of_an_unanswered_app_has_no_pixels() {
        // It mapped after the list the session decided by: not in the list,
        // so nothing of it is shown, even over an allowed window.
        let o = out("A", 0, 200, 150, 1.0);
        let mut f = solid(200, 150, [9, 200, 9, 255]);
        let listed = [Shown {
            rect: rect(0.0, 0.0, 100.0, 75.0),
            stacking: 0,
            allowed: true,
        }];
        keep_only(&mut f, &o, &listed, false);
        for (x, y) in [(150, 20), (120, 100), (199, 149)] {
            assert!(black_at(&f, x, y), "{x},{y}");
        }
    }

    #[test]
    fn a_popup_of_a_blacked_out_app_has_no_pixels() {
        // Its popup menu isn't a window: outside an allowed window it is
        // black; and while the app has the keyboard (where its popups come
        // from) the whole picture is.
        let o = out("A", 0, 200, 150, 1.0);
        let windows = [
            Shown {
                rect: rect(0.0, 0.0, 100.0, 75.0),
                stacking: 1,
                allowed: true,
            },
            Shown {
                rect: rect(100.0, 0.0, 100.0, 75.0),
                stacking: 0,
                allowed: false,
            },
        ];
        let mut f = solid(200, 150, [1, 2, 250, 255]);
        keep_only(&mut f, &o, &windows, false);
        assert!(black_at(&f, 130, 110), "a menu below its window");
        let mut f = solid(200, 150, [1, 2, 250, 255]);
        keep_only(&mut f, &o, &windows, true);
        assert!(
            f.rgba.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]),
            "a popup over the allowed window too"
        );
    }

    /// wlroots' `wlr_box_transform`, as the compositor draws layout pixels
    /// into a screen's copy (through the inverse of the screen's
    /// transform, `wlr_output_transform_invert`). Written out again here,
    /// apart from [`Transform::box_upright`], to check that one against it.
    fn wlr_box_transform(
        t: Transform,
        (x, y, bw, bh): (i32, i32, i32, i32),
        w: i32,
        h: i32,
    ) -> (i32, i32) {
        match t {
            Transform::Normal => (x, y),
            Transform::R90 => (h - y - bh, x),
            Transform::R180 => (w - x - bw, h - y - bh),
            Transform::R270 => (y, w - x - bw),
            Transform::Flipped => (w - x - bw, y),
            Transform::Flipped90 => (y, x),
            Transform::Flipped180 => (x, h - y - bh),
            Transform::Flipped270 => (h - y - bh, w - x - bw),
        }
    }

    fn wlr_invert(t: Transform) -> Transform {
        match t {
            Transform::R90 => Transform::R270,
            Transform::R270 => Transform::R90,
            other => other,
        }
    }

    /// A copy of `logical` (an upright picture) as the compositor makes it
    /// on a screen turned by `t`.
    fn as_copied(logical: &RgbaFrame, t: Transform) -> RgbaFrame {
        let (lw, lh) = (logical.width, logical.height);
        let (bw, bh) = t.upright_size(lw, lh);
        let mut buf = solid(bw, bh, [0, 0, 0, 0]);
        for y in 0..lh {
            for x in 0..lw {
                let (bx, by) = wlr_box_transform(
                    wlr_invert(t),
                    (x as i32, y as i32, 1, 1),
                    lw as i32,
                    lh as i32,
                );
                let i = ((y * lw + x) * 4) as usize;
                let px = [
                    logical.rgba[i],
                    logical.rgba[i + 1],
                    logical.rgba[i + 2],
                    logical.rgba[i + 3],
                ];
                put(&mut buf, bx as u32, by as u32, px);
            }
        }
        buf
    }

    /// A picture whose every pixel is different.
    fn numbered(w: u32, h: u32) -> RgbaFrame {
        let mut f = solid(w, h, [0, 0, 0, 255]);
        for y in 0..h {
            for x in 0..w {
                put(&mut f, x, y, [x as u8, y as u8, 7, 255]);
            }
        }
        f
    }

    #[test]
    fn transforms_have_the_wl_output_numbers() {
        for (n, t) in Transform::ALL.iter().enumerate() {
            assert_eq!(Transform::from_wl(n as u32), Some(*t));
        }
        assert_eq!(Transform::from_wl(8), None);
        let swapping: Vec<bool> = Transform::ALL.iter().map(|t| t.swaps()).collect();
        assert_eq!(
            swapping,
            [false, true, false, true, false, true, false, true]
        );
    }

    /// A buffer that is not width x height x 4 bytes is given back as it is,
    /// not read past its end: `frame_to_png` then refuses it.
    #[test]
    fn a_wrong_sized_buffer_is_not_turned_and_does_not_panic() {
        for t in Transform::ALL {
            for len in [0, 3, 15, 17] {
                let copy = RgbaFrame {
                    width: 2,
                    height: 2,
                    rgba: vec![7; len],
                };
                assert_eq!(upright(copy.clone(), t), copy, "{t:?} with {len} bytes");
            }
        }
        let huge = RgbaFrame {
            width: u32::MAX,
            height: u32::MAX,
            rgba: vec![0; 4],
        };
        assert_eq!(upright(huge.clone(), Transform::R90), huge);
    }

    /// KB #75: for each of the eight transforms, a copy of a turned screen
    /// comes back the way up the person sees it.
    #[test]
    fn every_transform_turns_the_copy_upright() {
        let logical = numbered(5, 3);
        for t in Transform::ALL {
            let copy = as_copied(&logical, t);
            assert_eq!((copy.width, copy.height), t.upright_size(5, 3), "{t:?}");
            assert_eq!(upright(copy, t), logical, "{t:?}");
        }
    }

    #[test]
    fn a_box_of_the_copy_lands_where_its_pixels_do() {
        let (w, h) = (7, 4);
        let b = (1, 2, 3, 2);
        for t in Transform::ALL {
            let (ux, uy, uw, uh) = t.box_upright(b, w, h);
            assert_eq!(uw * uh, 6, "{t:?}");
            let (pw, ph) = t.upright_size(w, h);
            assert!(ux + uw <= pw && uy + uh <= ph, "{t:?} inside the picture");
            for y in b.1..b.1 + b.3 {
                for x in b.0..b.0 + b.2 {
                    let (px, py) = t.px_upright(x, y, w, h);
                    assert!(
                        (ux..ux + uw).contains(&px) && (uy..uy + uh).contains(&py),
                        "{t:?}: pixel {x},{y} went to {px},{py}, not into {ux},{uy} {uw}x{uh}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_turned_screens_scale_is_its_upright_width_over_its_points() {
        // 2000x1400 pixels turned a quarter at scale 2: 700x1000 points.
        for t in Transform::ALL {
            let o =
                OutputInfo::from_wl("HEADLESS-1", (0, 0), Some((2000, 1400)), 2, t, None).unwrap();
            let want = if t.swaps() { (700, 1000) } else { (1000, 700) };
            assert_eq!((o.logical_w, o.logical_h), want, "{t:?}, from the mode");
            assert_eq!(o.scale, 2.0, "{t:?}");
            let o = OutputInfo::from_wl("HEADLESS-1", (0, 0), Some((2000, 1400)), 1, t, Some(want))
                .unwrap();
            assert_eq!(o.scale, 2.0, "{t:?}, from xdg-output's size");
        }
        let flat = OutputInfo::from_wl(
            "X",
            (1440, 0),
            Some((2160, 1350)),
            1,
            Transform::Normal,
            Some((1440, 900)),
        );
        assert_eq!(flat.map(|o| (o.x, o.scale)), Some((1440, 1.5)));
        assert!(OutputInfo::from_wl("X", (0, 0), None, 1, Transform::R90, None).is_none());
    }

    /// KB #75: on a turned screen at scale 2, the black-out keeps an
    /// allowed window's pixels and nothing else, a point of a window is
    /// that window's pixel, and a crop is that window, for each transform.
    #[test]
    fn a_turned_screen_at_scale_2_lines_up_with_the_layout() {
        let (lw, lh) = (70u32, 100u32);
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let grey = [90, 90, 90, 255];
        let allowed = rect(10.0, 10.0, 30.0, 20.0);
        let refused = rect(20.0, 50.0, 40.0, 30.0);
        // What the person sees, in pixels at scale 2.
        let mut seen = solid(lw * 2, lh * 2, grey);
        for (r, c) in [(allowed, red), (refused, green)] {
            for y in (r.y as u32 * 2)..((r.y + r.height) as u32 * 2) {
                for x in (r.x as u32 * 2)..((r.x + r.width) as u32 * 2) {
                    put(&mut seen, x, y, c);
                }
            }
        }
        for t in Transform::ALL {
            let copy = as_copied(&seen, t);
            let o = OutputInfo::from_wl(
                "HEADLESS-1",
                (0, 0),
                Some((copy.width as i32, copy.height as i32)),
                2,
                t,
                Some((lw as i32, lh as i32)),
            )
            .unwrap();
            assert_eq!(o.scale, 2.0, "{t:?}");
            let mut f = upright(copy, t);
            assert_eq!(f, seen, "{t:?}");
            let at = |f: &RgbaFrame, x: f64, y: f64| {
                let (px, py) = ((x * o.scale) as u32, (y * o.scale) as u32);
                let i = ((py * f.width + px) * 4) as usize;
                [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
            };
            assert_eq!(
                at(&f, 25.0, 20.0),
                red,
                "{t:?}: a point of the allowed window"
            );
            assert_eq!(
                at(&f, 40.0, 65.0),
                green,
                "{t:?}: a point of the refused one"
            );
            let crop = crop_window(&f, &o, allowed).unwrap();
            assert_eq!((crop.width, crop.height), (60, 40), "{t:?}");
            assert!(
                crop.rgba.chunks_exact(4).all(|p| p == red),
                "{t:?}: the crop is the window"
            );
            let windows = [
                Shown {
                    rect: allowed,
                    stacking: 1,
                    allowed: true,
                },
                Shown {
                    rect: refused,
                    stacking: 0,
                    allowed: false,
                },
            ];
            keep_only(&mut f, &o, &windows, false);
            let count = |c: [u8; 4]| f.rgba.chunks_exact(4).filter(|p| *p == c).count();
            assert_eq!(
                count(red),
                60 * 40,
                "{t:?}: all of the allowed window stays"
            );
            assert_eq!(count(green) + count(grey), 0, "{t:?}: nothing else does");
        }
    }

    #[test]
    fn keep_only_follows_the_scale() {
        let o = out("A", 100, 100, 75, 2.0);
        let mut f = solid(200, 150, [200, 100, 50, 255]);
        let windows = [Shown {
            rect: rect(100.0, 0.0, 50.0, 75.0),
            stacking: 0,
            allowed: true,
        }];
        keep_only(&mut f, &o, &windows, false);
        assert!(!black_at(&f, 99, 140), "the window's 100 pixels at scale 2");
        assert!(black_at(&f, 100, 0));
    }
}
