//! Linux: pictures of one screen, through `ext_image_copy_capture` (the
//! output source from `ext_output_image_capture_source_manager_v1`), or
//! `zwlr_screencopy` when the ext globals are missing or `force_screencopy`
//! is set. Pixels travel through shm buffers backed by an anonymous memfd and
//! are kept in memory only: a PNG is made in `PikkoHelper::capture`, never a
//! file.

use std::fs::File;
use std::os::fd::{AsFd, FromRawFd};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;

use pikko_agent::computer::{Capture, HelperError, Point, Rect};
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::{self, WlShmPool};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::{self, ExtImageCaptureSourceV1};
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::{
    self, ExtOutputImageCaptureSourceManagerV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1};
use pikko_wl_protocols::plutos_agent::client::plutos_agent_capture_v1::{self, PlutosAgentCaptureV1};

use super::helper::PikkoHelper;
use super::layout::{
    OutputInfo, Px, RgbaFrame, Shown, Transform, crop_window, frame_from_shm, frame_to_png,
    keep_only, origin_most, upright, window_pixels,
};
use super::teach::{now_ms, without_teach};
use super::tiles::{self, PxRect};
use super::toplevels;
use super::windows::CompWindow;
use super::wl::{State, WlHandle};

const NO_CAPTURE: &str = "This computer can't share its screen with me.";

/// The windows kept changing while the picture was taken (Task 24): it
/// can't be told what it shows, so it isn't sent.
fn cant_hide() -> HelperError {
    HelperError::Failed(pikko_agent::computer::session::CANT_HIDE.into())
}
/// The compositor failed the copy (for a masked one: it couldn't mask it).
pub(super) const COPY_FAILED: &str = "The screen copy failed.";
/// The screen offers no pixel format Pikko reads (a 10-bit screen's).
pub(super) const UNREADABLE: &str = "The screen is in a format I can't read.";

/// No screen-capture global at all: the helper is on the apps' restricted
/// socket, not the trusted one, so it never gets a frame.
const NOT_HERE: &str = "I can't see the screen from here.";

/// Why a capture did not give a picture.
pub enum Fail {
    /// The screen was unplugged.
    Gone,
    Other(String),
}

type Outcome = Result<RgbaFrame, Fail>;

/// The shared memory one copy is written into.
struct ShmBuf {
    file: File,
    pool: WlShmPool,
    buffer: WlBuffer,
}

/// The one capture in flight.
pub struct Job {
    id: u64,
    pub output_global: u32,
    pub result: Option<Outcome>,
    source: Option<ExtImageCaptureSourceV1>,
    session: Option<ExtImageCopyCaptureSessionV1>,
    ext_frame: Option<ExtImageCopyCaptureFrameV1>,
    sc_frame: Option<ZwlrScreencopyFrameV1>,
    buf: Option<ShmBuf>,
    // What the compositor asked for.
    size: Option<(u32, u32)>,
    formats: Vec<wl_shm::Format>,
    sc_buffer: Option<(wl_shm::Format, u32, u32, u32)>,
    // What was used for the copy.
    layout: Option<(u32, u32, u32, Px)>,
    y_invert: bool,
    /// How the copy is turned against the layout (KB #75): the screen's,
    /// or what the ext frame says.
    transform: Transform,
    copying: bool,
    /// What the compositor said changed since the session's last frame
    /// (ext-image-copy-capture's `damage`, Task 35).
    damage: Vec<PxRect>,
}

impl Job {
    fn new(id: u64, output_global: u32) -> Self {
        Self {
            id,
            output_global,
            result: None,
            source: None,
            session: None,
            ext_frame: None,
            sc_frame: None,
            buf: None,
            size: None,
            formats: Vec::new(),
            sc_buffer: None,
            layout: None,
            y_invert: false,
            transform: Transform::Normal,
            copying: false,
            damage: Vec::new(),
        }
    }

    /// A kept canvas session (Task 35): its next frame, into the same
    /// buffer, the whole of it to be written. The compositor answers once
    /// the screen changed since the last frame.
    pub fn rearm(&mut self, qh: &QueueHandle<State>) {
        self.drop_frame();
        self.result = None;
        self.damage.clear();
        let (Some(session), Some(buf), Some((w, h, _, _))) =
            (&self.session, &self.buf, self.layout)
        else {
            self.result = Some(Err(Fail::Other(COPY_FAILED.into())));
            return;
        };
        let frame = session.create_frame(qh, self.id);
        frame.attach_buffer(&buf.buffer);
        frame.damage_buffer(
            0,
            0,
            i32::try_from(w).unwrap_or(i32::MAX),
            i32::try_from(h).unwrap_or(i32::MAX),
        );
        frame.capture();
        self.ext_frame = Some(frame);
        self.copying = true;
    }

    /// The frame goes (answered or not); the session and its buffer stay.
    pub fn drop_frame(&mut self) {
        if let Some(f) = self.ext_frame.take() {
            f.destroy();
        }
        self.copying = false;
    }

    /// What changed since the session's last frame, as its frame said, in
    /// the upright picture's pixels.
    pub fn take_damage(&mut self) -> Vec<PxRect> {
        let damage = std::mem::take(&mut self.damage);
        let Some((w, h, _, _)) = self.layout else {
            return damage;
        };
        damage
            .into_iter()
            .map(|r| {
                let (x, y, rw, rh) = self.transform.box_upright((r.x, r.y, r.w, r.h), w, h);
                PxRect::new(x, y, rw, rh)
            })
            .collect()
    }

    /// Gives every object of this capture back to the compositor.
    pub fn destroy(self) {
        if let Some(f) = &self.ext_frame {
            f.destroy();
        }
        if let Some(f) = &self.sc_frame {
            f.destroy();
        }
        if let Some(s) = &self.session {
            s.destroy();
        }
        if let Some(s) = &self.source {
            s.destroy();
        }
        if let Some(b) = &self.buf {
            b.buffer.destroy();
            b.pool.destroy();
        }
    }
}

/// Starts a capture of one screen; the answer lands in `state.job.result`.
pub fn start_capture(
    state: &mut State,
    qh: &QueueHandle<State>,
    output_global: u32,
    output: &WlOutput,
    force_screencopy: bool,
) -> Result<(), &'static str> {
    state.next_job += 1;
    let id = state.next_job;
    let mut job = Job::new(id, output_global);
    // wlr-screencopy says nothing of the turn: the copy is in the screen's
    // own pixel order, turned as the screen is. An ext frame says it.
    job.transform = state
        .outputs
        .iter()
        .find(|o| o.global == output_global)
        .map_or(Transform::Normal, |o| o.transform());
    if !force_screencopy
        && let (Some(source_mgr), Some(copy_mgr)) =
            (&state.ext_source_manager, &state.ext_copy_manager)
    {
        #[cfg(feature = "test-hooks")]
        eprintln!("capture: ext-image-copy-capture");
        let source = source_mgr.create_source(output, qh, ());
        let session = copy_mgr.create_session(
            &source,
            ext_image_copy_capture_manager_v1::Options::empty(),
            qh,
            id,
        );
        job.source = Some(source);
        job.session = Some(session);
    } else if let Some(mgr) = &state.screencopy {
        #[cfg(feature = "test-hooks")]
        eprintln!("capture: wlr-screencopy");
        job.sc_frame = Some(mgr.capture_output(0, output, qh, id));
    } else {
        return Err(NOT_HERE);
    }
    if state.shm.is_none() {
        job.destroy();
        return Err(NO_CAPTURE);
    }
    state.job = Some(job);
    Ok(())
}

/// A shm buffer of `stride * height` bytes in a fresh anonymous memfd.
fn make_buffer(
    shm: &WlShm,
    qh: &QueueHandle<State>,
    w: u32,
    h: u32,
    stride: u32,
    format: wl_shm::Format,
) -> Result<ShmBuf, String> {
    let size = u64::from(stride) * u64::from(h);
    let (Ok(size_i), Ok(w_i), Ok(h_i), Ok(stride_i)) = (
        i32::try_from(size),
        i32::try_from(w),
        i32::try_from(h),
        i32::try_from(stride),
    ) else {
        return Err("The screen is too big for me to copy.".into());
    };
    // SAFETY: memfd_create returns a new descriptor or -1; a valid one is owned by the File.
    let fd = unsafe { libc::memfd_create(c"pikko-capture".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err("I couldn't set aside memory for the screen.".into());
    }
    // SAFETY: `fd` is a valid descriptor nobody else owns.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size)
        .map_err(|_| "I couldn't set aside memory for the screen.".to_string())?;
    let pool = shm.create_pool(file.as_fd(), size_i, qh, ());
    let buffer = pool.create_buffer(0, w_i, h_i, stride_i, format, qh, ());
    Ok(ShmBuf { file, pool, buffer })
}

/// How a shm format lays its bytes out, if Pikko can read it.
fn px_of(f: wl_shm::Format) -> Option<Px> {
    match f {
        wl_shm::Format::Argb8888 => Some(Px::Bgra),
        wl_shm::Format::Xrgb8888 => Some(Px::Bgrx),
        wl_shm::Format::Abgr8888 => Some(Px::Rgba),
        wl_shm::Format::Xbgr8888 => Some(Px::Rgbx),
        _ => None,
    }
}

/// The first format of the list Pikko can read, preferring ones without alpha.
fn pick_format(formats: &[wl_shm::Format]) -> Option<wl_shm::Format> {
    [
        wl_shm::Format::Xrgb8888,
        wl_shm::Format::Argb8888,
        wl_shm::Format::Xbgr8888,
        wl_shm::Format::Abgr8888,
    ]
    .into_iter()
    .find(|f| formats.contains(f))
}

/// Reads the finished copy out of its memfd.
fn read_frame(job: &Job) -> Outcome {
    let (Some(buf), Some((w, h, stride, px))) = (&job.buf, job.layout) else {
        return Err(Fail::Other("The screen copy never started.".into()));
    };
    let mut data = vec![0u8; stride as usize * h as usize];
    buf.file
        .read_exact_at(&mut data, 0)
        .map_err(|_| Fail::Other("I couldn't read the screen copy.".into()))?;
    // Upright (KB #75): every picture meets the layout by offset and scale.
    let frame = frame_from_shm(&data, w, h, stride, px, job.y_invert)
        .map(|f| upright(f, job.transform))
        .ok_or_else(|| Fail::Other("The screen copy was not what I expected.".into()));
    // The copy's bytes as they came are wiped: only the picture made of
    // them is kept, by whoever asked.
    zeroize::Zeroize::zeroize(&mut data);
    frame
}

fn gone_or(state: &State, job: &Job, words: &str) -> Fail {
    if state.output_exists(job.output_global) {
        Fail::Other(words.to_string())
    } else {
        Fail::Gone
    }
}

/// Runs `f` on the job with this id, if it is still the current one.
fn with_job(state: &mut State, id: u64, f: impl FnOnce(&State, &mut Job)) {
    let Some(mut job) = state.job.take() else {
        return;
    };
    if job.id == id && job.result.is_none() {
        f(state, &mut job);
    }
    state.job = Some(job);
}

impl Dispatch<WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtOutputImageCaptureSourceManagerV1,
        _: ext_output_image_capture_source_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCaptureSourceV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtImageCaptureSourceV1,
        _: ext_image_capture_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtImageCopyCaptureManagerV1,
        _: ext_image_copy_capture_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, u64> for State {
    fn event(
        state: &mut Self,
        session: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        id: &u64,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event as E;
        let shm = state.shm.clone();
        with_job(state, *id, |st, job| match event {
            E::BufferSize { width, height } => job.size = Some((width, height)),
            E::ShmFormat {
                format: WEnum::Value(f),
            } => job.formats.push(f),
            E::Done => {
                if job.copying {
                    return;
                }
                let (Some((w, h)), Some(shm)) = (job.size, shm.as_ref()) else {
                    job.result = Some(Err(Fail::Other(NO_CAPTURE.into())));
                    return;
                };
                let Some(format) = pick_format(&job.formats) else {
                    job.result = Some(Err(Fail::Other(UNREADABLE.into())));
                    return;
                };
                let stride = w.saturating_mul(4);
                match make_buffer(shm, qh, w, h, stride, format) {
                    Ok(buf) => {
                        let frame = session.create_frame(qh, job.id);
                        frame.attach_buffer(&buf.buffer);
                        frame.damage_buffer(
                            0,
                            0,
                            i32::try_from(w).unwrap_or(i32::MAX),
                            i32::try_from(h).unwrap_or(i32::MAX),
                        );
                        frame.capture();
                        job.layout = Some((w, h, stride, px_of(format).unwrap_or(Px::Bgrx)));
                        job.buf = Some(buf);
                        job.ext_frame = Some(frame);
                        job.copying = true;
                    }
                    Err(words) => job.result = Some(Err(Fail::Other(words))),
                }
            }
            E::Stopped => job.result = Some(Err(gone_or(st, job, "The screen stopped sharing."))),
            _ => {}
        });
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, u64> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event as E;
        with_job(state, *id, |st, job| match event {
            E::Damage {
                x,
                y,
                width,
                height,
            } => {
                let u = |v: i32| u32::try_from(v).unwrap_or(0);
                job.damage
                    .push(PxRect::new(u(x), u(y), u(width), u(height)));
            }
            E::Transform { transform } => {
                // One it doesn't define: the picture can't be placed.
                match transform {
                    WEnum::Value(t) => match Transform::from_wl(u32::from(t)) {
                        Some(t) => job.transform = t,
                        None => job.result = Some(Err(Fail::Other(COPY_FAILED.into()))),
                    },
                    WEnum::Unknown(_) => job.result = Some(Err(Fail::Other(COPY_FAILED.into()))),
                }
            }
            E::Ready => job.result = Some(read_frame(job)),
            E::Failed { .. } => job.result = Some(Err(gone_or(st, job, COPY_FAILED))),
            _ => {}
        });
    }
}

impl Dispatch<PlutosAgentCaptureV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &PlutosAgentCaptureV1,
        _: plutos_agent_capture_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, u64> for State {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        id: &u64,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use zwlr_screencopy_frame_v1::Event as E;
        let shm = state.shm.clone();
        // Version 3 says when every buffer type was announced; before that the
        // one `buffer` event is all there is.
        let copy_now = |job: &mut Job| {
            if job.copying {
                return;
            }
            let (Some((format, w, h, stride)), Some(shm)) = (job.sc_buffer, shm.as_ref()) else {
                job.result = Some(Err(Fail::Other(
                    "The screen didn't say how to copy it.".into(),
                )));
                return;
            };
            let Some(px) = px_of(format) else {
                job.result = Some(Err(Fail::Other(UNREADABLE.into())));
                return;
            };
            match make_buffer(shm, qh, w, h, stride, format) {
                Ok(buf) => {
                    frame.copy(&buf.buffer);
                    job.layout = Some((w, h, stride, px));
                    job.buf = Some(buf);
                    job.copying = true;
                }
                Err(words) => job.result = Some(Err(Fail::Other(words))),
            }
        };
        with_job(state, *id, |st, job| match event {
            E::Buffer {
                format: WEnum::Value(f),
                width,
                height,
                stride,
            } => {
                if job.sc_buffer.is_none() {
                    job.sc_buffer = Some((f, width, height, stride));
                }
                if frame.version() < 3 {
                    copy_now(job);
                }
            }
            E::BufferDone => copy_now(job),
            E::Flags { flags } => {
                job.y_invert = matches!(flags, WEnum::Value(f) if f.contains(zwlr_screencopy_frame_v1::Flags::YInvert));
            }
            E::Ready { .. } => job.result = Some(read_frame(job)),
            E::Failed => job.result = Some(Err(gone_or(st, job, COPY_FAILED))),
            _ => {}
        });
    }
}

/// The compositor's window list, as `capture` needs it. Task 19 replaces the
/// one-shot snapshot with its live list.
pub trait WindowSource: Send + Sync {
    fn windows(&self) -> Result<Vec<CompWindow>, String>;
    /// The accessibility object each window is, where its app told the
    /// compositor (GTK's `gtk_surface1.set_a11y_properties`, Task 41).
    fn a11y_refs(&self) -> std::collections::HashMap<u32, super::atspi::NodeRef> {
        std::collections::HashMap::new()
    }
}

/// A fresh `pikko_toplevel_info_v1` snapshot on every call.
pub struct SnapshotSource(pub PathBuf);

impl WindowSource for SnapshotSource {
    fn windows(&self) -> Result<Vec<CompWindow>, String> {
        toplevels::snapshot(&self.0)
    }
}

/// The window a request means: the topmost visible one whose title contains
/// `title` (any capitals).
fn window_named<'a>(windows: &'a [CompWindow], title: &str) -> Option<&'a CompWindow> {
    let want = title.to_lowercase();
    windows
        .iter()
        .filter(|w| !w.minimised() && w.title.to_lowercase().contains(&want))
        .min_by_key(|w| w.stacking)
}

/// The screen holding the focused window, else the origin-most one.
fn focused_output<'a>(windows: &[CompWindow], outputs: &'a [OutputInfo]) -> Option<&'a OutputInfo> {
    let focused = windows
        .iter()
        .filter(|w| w.focused() && !w.minimised())
        .min_by_key(|w| w.stacking);
    focused
        .and_then(|w| outputs.iter().find(|o| o.name == w.output))
        .or_else(|| origin_most(outputs))
}

fn words(w: &str) -> HelperError {
    HelperError::Failed(w.to_string())
}

/// Task 24's black-out of a picture of `out` in a session with decided
/// rights, by the window list as it was when the copy was taken: only the
/// windows of apps decided with see and see text (and proven) show, and
/// nothing does while the focused window isn't one of them. Every picture
/// of a session goes through it: the screen's, a window's and a canvas's.
fn keep_seen(
    frame: &mut RgbaFrame,
    out: &OutputInfo,
    decided: &crate::pap::invoke::Decided,
    list: &[CompWindow],
) {
    let (shown, all_black) = seen_by(decided, list);
    keep_only(frame, out, &shown, all_black);
}

/// What [`keep_seen`] goes by: each shown window and whether it is
/// allowed (decided with see and see text, and proven), and whether the
/// whole picture is black (the focused window isn't allowed).
fn seen_by(decided: &crate::pap::invoke::Decided, list: &[CompWindow]) -> (Vec<Shown>, bool) {
    let allowed = |w: &CompWindow| {
        let (app, unproven) = crate::pap::desktop::identity(w, &super::windows::proc_scope_app_id);
        !unproven && decided.get(&app).is_some_and(|r| r & 3 == 3)
    };
    let shown: Vec<Shown> = list
        .iter()
        .filter(|w| !w.minimised())
        .map(|w| Shown {
            rect: w.rect,
            stacking: w.stacking,
            allowed: allowed(w),
        })
        .collect();
    let all_black = list.iter().any(|w| w.focused() && !allowed(w));
    (shown, all_black)
}

/// How long a canvas copy waits for something on the screen to change
/// before the kept picture stands (Task 35).
const CANVAS_IDLE_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// `r` (screen points) as pixels of a picture of `out` of `w` by `h`.
fn px_rect(w: u32, h: u32, out: &OutputInfo, r: Rect) -> Option<PxRect> {
    let (x, y, pw, ph) = window_pixels(w, h, out, r)?;
    Some(PxRect::new(x, y, pw, ph))
}

fn rect_of(b: pap_tree::RectI) -> Rect {
    Rect {
        x: f64::from(b.x),
        y: f64::from(b.y),
        width: f64::from(b.w),
        height: f64::from(b.h),
    }
}

/// The part of both rectangles (screen points); None when they don't meet.
fn meet(a: Rect, b: Rect) -> Option<Rect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = (
        (a.x + a.width).min(b.x + b.width),
        (a.y + a.height).min(b.y + b.height),
    );
    if x1 > x0 && y1 > y0 {
        Some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    } else {
        None
    }
}

impl PikkoHelper {
    /// The connection thread, started on first use and again if it ended.
    pub(super) async fn wl(&self) -> Result<Arc<WlHandle>, HelperError> {
        let mut slot = self.wl.lock().await;
        if let Some(h) = slot.as_ref().filter(|h| h.alive()) {
            return Ok(h.clone());
        }
        let display = self.config.display.clone();
        let handle = tokio::task::spawn_blocking(move || WlHandle::connect(&display))
            .await
            .map_err(|_| HelperError::Unreachable)??;
        let handle = Arc::new(handle);
        *slot = Some(handle.clone());
        Ok(handle)
    }

    /// Every screen, in logical points.
    pub(super) async fn screens_now(&self) -> Result<Vec<Rect>, HelperError> {
        let outputs = self.wl().await?.outputs().await?;
        if outputs.is_empty() {
            return Err(words("I can't see any screen."));
        }
        Ok(super::layout::screens_from(&outputs))
    }

    /// One picture of the named screen, masked by the compositor to the
    /// apps named in `mask`, if any. Nothing is written anywhere.
    pub(super) async fn capture_output(
        &self,
        output: &str,
        mask: Option<Vec<String>>,
    ) -> Result<RgbaFrame, HelperError> {
        self.wl()
            .await?
            .capture(output, self.config.force_screencopy, mask)
            .await
    }

    /// One picture of the named screen as every picture the helper takes
    /// is taken: with the shell's teaching marks hidden for it (Task 31; a
    /// layer over the whole screen, which a mask would paint black), and
    /// masked by the compositor to the apps in `mask`, if any.
    pub(super) async fn copy_screen(
        &self,
        name: &str,
        mask: Option<Vec<String>>,
    ) -> Result<RgbaFrame, HelperError> {
        let me = self;
        without_teach(&*self.guard, now_ms, move || {
            me.capture_output(name, mask.clone())
        })
        .await
    }

    async fn window_list(&self) -> Result<Vec<CompWindow>, String> {
        let source = self.windows.clone();
        tokio::task::spawn_blocking(move || source.windows())
            .await
            .map_err(|e| e.to_string())?
    }

    /// `capture(None)`: the screen holding the focused window. `capture(Some(t))`:
    /// the window whose title contains `t`, cropped out of its screen.
    pub(super) async fn capture_now(&self, window: Option<&str>) -> Result<Capture, HelperError> {
        let outputs = self.wl().await?.outputs().await?;
        let windows = self.window_list().await;
        let (out, crop): (OutputInfo, Option<Rect>) = match window {
            None => {
                // No window list means no focus to follow: the first screen.
                let found = match &windows {
                    Ok(w) => focused_output(w, &outputs),
                    Err(_) => origin_most(&outputs),
                };
                (
                    found
                        .cloned()
                        .ok_or_else(|| words("I can't see any screen."))?,
                    None,
                )
            }
            Some(title) => {
                let windows = windows.map_err(|_| words("I can't list the windows right now."))?;
                let w = window_named(&windows, title).ok_or_else(|| {
                    HelperError::Failed(format!("I can't find a window called \"{title}\"."))
                })?;
                let out = outputs
                    .iter()
                    .find(|o| o.name == w.output)
                    .ok_or_else(|| words("I can't tell which screen that window is on."))?;
                (out.clone(), Some(w.rect))
            }
        };
        let decided = self
            .pap_rights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // A text-loop session (Task 24): the picture shows only what its
        // decided rights let it see, by the windows as they are when it is
        // taken. Two reads of the list around the copy must agree, or it is
        // taken again; a list that keeps changing stops the step. The
        // compositor masks the copy itself to the apps the session may see
        // (KB #71): popups and tooltips, which the list doesn't have, and a
        // window that changes and changes back during the copy.
        let mut tries = 0;
        let (mut frame, after) = loop {
            let before = match &decided {
                Some(_) => Some(self.window_list().await.map_err(|_| cant_hide())?),
                None => None,
            };
            let mask = match (&decided, &before) {
                (Some(d), Some(b)) => Some(crate::pap::invoke::picture_apps(
                    b,
                    d,
                    &super::windows::proc_scope_app_id,
                )),
                _ => None,
            };
            #[cfg(feature = "test-hooks")]
            if let Some(d) = self.delay_before_copy {
                eprintln!("capture: waiting before the copy");
                tokio::time::sleep(d).await;
            }
            // The shell's teaching marks are never in the picture (Task 31),
            // and the compositor masks every app the session may not show.
            let frame = self.copy_screen(&out.name, mask).await?;
            let Some(before) = before else {
                break (frame, None);
            };
            #[cfg(feature = "test-hooks")]
            if let Some(d) = self.delay_after_copy {
                eprintln!("capture: copied; waiting before the second window list");
                tokio::time::sleep(d).await;
            }
            let after = self.window_list().await.map_err(|_| cant_hide())?;
            if super::windows::same_windows(&before, &after) {
                break (frame, Some(after));
            }
            tries += 1;
            if tries >= 3 {
                return Err(cant_hide());
            }
        };
        // Pixels per point, from the picture itself.
        let scale = f64::from(frame.width) / f64::from(out.logical_w.max(1));
        let out = OutputInfo { scale, ..out };
        if let (Some(decided), Some(list)) = (&decided, &after) {
            keep_seen(&mut frame, &out, decided, list);
        }
        let (picture, origin) = match crop {
            None => (
                frame,
                Point {
                    x: f64::from(out.x),
                    y: f64::from(out.y),
                },
            ),
            Some(rect) => {
                let (left, top, _, _) = window_pixels(frame.width, frame.height, &out, rect)
                    .ok_or_else(|| words("That window is off the screen."))?;
                let cut = crop_window(&frame, &out, rect)
                    .ok_or_else(|| words("That window is off the screen."))?;
                (
                    cut,
                    Point {
                        x: f64::from(out.x) + f64::from(left) / scale,
                        y: f64::from(out.y) + f64::from(top) / scale,
                    },
                )
            }
        };
        // The live tests see whether a picture holds anything (test builds).
        #[cfg(feature = "test-hooks")]
        eprintln!(
            "capture: a {}x{} picture{} holds {} colours",
            picture.width,
            picture.height,
            if decided.is_some() { ", masked," } else { "" },
            colour_count(&picture)
        );
        let png = frame_to_png(&picture)?;
        // The latest picture stays in memory, overwritten each time.
        *self.latest.lock().await = Some(picture);
        Ok(Capture { png, origin, scale })
    }

    /// A picture of canvas node `node` alone (Task 35); see
    /// `InputHelper::pap_canvas`. Only in a session with decided rights,
    /// for a canvas the helper sent, in a window whose app is decided with
    /// see, see text and pixels and is proven; else refused, and nothing
    /// is copied. Each copy goes through what a whole picture does: the
    /// compositor's mask, the teaching layer hidden, the window lists
    /// before and after it agreeing, and Task 24's black-out; then the
    /// tree's secure parts are black, before anything is kept. The canvas's
    /// session copies only when something changed, at most `canvas_fps` a
    /// second; otherwise its kept picture is sent again.
    pub(super) async fn canvas_now(&self, node: u64) -> Result<Capture, HelperError> {
        use crate::pap::canvas::{CanvasConfig, canvas_in, secure_bounds};
        use crate::pap::sources::{PIXELS, SEE, SEE_TEXT};
        use pikko_agent::computer::pap::NO_CANVAS_PIXELS;
        let refuse = || {
            #[cfg(feature = "test-hooks")]
            eprintln!("canvas: refused");
            HelperError::Failed(NO_CANVAS_PIXELS.into())
        };
        // Read before the rights: a change of rights (or the session's end)
        // after it bumps the epoch, and no copy made under these rights is
        // then kept or sent, on any try.
        let epoch = self.canvases.lock().await.epoch();
        let Some(decided) = self
            .pap_rights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        else {
            return Err(refuse());
        };
        let cfg = CanvasConfig::of(&self.pap_config.lock().unwrap_or_else(|e| e.into_inner()));
        // The canvas as the helper last sent it, and its window.
        let (bounds, window, secure) = {
            let d = self.desktop.lock().unwrap_or_else(|e| e.into_inner());
            let Some(m) = d.sent_tree(node) else {
                return Err(refuse());
            };
            let Some((bounds, window_node)) = canvas_in(m, node) else {
                return Err(refuse());
            };
            let Some(window) = d.window_of_node(window_node) else {
                return Err(refuse());
            };
            (rect_of(bounds), window, secure_bounds(m))
        };
        // Its window now: decided with see, see text and pixels, proven.
        let list = self.window_list().await.map_err(|_| cant_hide())?;
        let Some(w) = list.iter().find(|w| w.id == window && !w.minimised()) else {
            return Err(refuse());
        };
        let (app, unproven) = crate::pap::desktop::identity(w, &super::windows::proc_scope_app_id);
        let want = SEE | SEE_TEXT | PIXELS;
        let r = decided.get(&app).map_or(0, |r| u32::from(*r));
        if unproven || r & want != want {
            return Err(refuse());
        }
        let Some(rect) = meet(bounds, w.rect) else {
            return Err(refuse());
        };
        let outputs = self.wl().await?.outputs().await?;
        let out = outputs
            .iter()
            .find(|o| o.name == w.output)
            .cloned()
            .ok_or_else(|| words("I can't tell which screen that window is on."))?;
        // The canvases' lock is never held across a wait or a copy: each
        // look at a session is short, and `epoch` tells whether the rights
        // changed (or the session ended) while the copy was under way.
        let mut tries = 0;
        let mut forced = false;
        loop {
            let before = self.window_list().await.map_err(|_| cant_hide())?;
            let mask = crate::pap::invoke::picture_apps(
                &before,
                &decided,
                &super::windows::proc_scope_app_id,
            );
            // Where the canvas is in the screen's picture, by the scale the
            // compositor gives; checked again against the copy.
            let (fw, fh) = (
                (f64::from(out.logical_w) * out.scale).round() as u32,
                (f64::from(out.logical_h) * out.scale).round() as u32,
            );
            let area = px_rect(fw, fh, &out, rect)
                .ok_or_else(|| words("That window is off the screen."))?;
            let (wait, restart) = {
                let mut canvases = self.canvases.lock().await;
                if canvases.epoch() != epoch {
                    return Err(refuse());
                }
                let session = canvases.session(node, area, cfg, &mask);
                let restart = forced || session.kept().is_none();
                (session.next_copy_in(std::time::Instant::now()), restart)
            };
            // At most `canvas_fps` copies a second: the compositor copies
            // as soon as the screen changes, so the copy waits its turn.
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let wl = self.wl().await?;
            let force = self.config.force_screencopy;
            let (wl, name, apps): (&super::wl::WlHandle, &str, &[String]) = (&wl, &out.name, &mask);
            let copy = without_teach(&*self.guard, now_ms, move || {
                wl.canvas_copy(
                    name,
                    force,
                    Some(apps.to_vec()),
                    node,
                    restart,
                    CANVAS_IDLE_WAIT,
                )
            })
            .await?;
            let after = self.window_list().await.map_err(|_| cant_hide())?;
            let mut canvases = self.canvases.lock().await;
            if canvases.epoch() != epoch {
                // The rights changed or the session ended meanwhile: the
                // copy was taken under the old ones. Nothing is kept or sent.
                return Err(refuse());
            }
            if !super::windows::same_windows(&before, &after) {
                tries += 1;
                // What changed may have been on the canvas: copy afresh.
                canvases.forget(node);
                if tries >= 3 {
                    return Err(cant_hide());
                }
                continue;
            }
            // Today's black-out over the canvas (Task 24's rules, by the
            // list as it is now), which a kept picture must have been
            // taken under to be sent again.
            let (shown, all_black) = seen_by(&decided, &after);
            let seen = crate::pikko::layout::black_out_over(&shown, all_black, rect);
            let (mut frame, damage) = match copy {
                super::wl::CanvasCopy::Unchanged => {
                    let black: Vec<PxRect> = secure
                        .iter()
                        .filter_map(|b| px_rect(fw, fh, &out, rect_of(*b)))
                        .collect();
                    let session = canvases.session(node, area, cfg, &mask);
                    if session.kept_for(&seen).is_some() {
                        #[cfg(feature = "test-hooks")]
                        eprintln!("canvas: unchanged");
                        return canvas_capture(session, &out, &black);
                    }
                    // Nothing on the screen changed, but what the picture
                    // may show did (focus, or a window over the canvas):
                    // a fresh copy, through today's black-out.
                    #[cfg(feature = "test-hooks")]
                    eprintln!("canvas: unchanged, but its black-out changed");
                    canvases.forget(node);
                    if forced {
                        // A fresh session's first copy always comes.
                        return Err(words("The screen didn't answer in time."));
                    }
                    forced = true;
                    continue;
                }
                super::wl::CanvasCopy::Frame(f, d) => (f, d),
            };
            // Pixels per point, from the picture itself, as for `capture`.
            let scale = f64::from(frame.width) / f64::from(out.logical_w.max(1));
            let out = OutputInfo {
                scale,
                ..out.clone()
            };
            keep_seen(&mut frame, &out, &decided, &after);
            let area = px_rect(frame.width, frame.height, &out, rect)
                .ok_or_else(|| words("That window is off the screen."))?;
            let black: Vec<PxRect> = secure
                .iter()
                .filter_map(|b| px_rect(frame.width, frame.height, &out, rect_of(*b)))
                .collect();
            let session = canvases.session(node, area, cfg, &mask);
            let now = std::time::Instant::now();
            session.damage(&damage);
            let reuse = session.kept_for(&seen).is_some()
                && session.due(now) == crate::pap::canvas::Due::Idle;
            if reuse {
                #[cfg(feature = "test-hooks")]
                eprintln!("canvas: copied; nothing on the canvas changed");
            } else {
                let changed = session
                    .take(&frame, &black, now, seen)
                    .ok_or_else(|| words("That window is off the screen."))?;
                #[cfg(feature = "test-hooks")]
                eprintln!("canvas: copied; {} tile(s) changed", changed.len());
                let _ = changed;
            }
            drop(frame);
            return canvas_capture(session, &out, &black);
        }
    }
}

/// The kept picture of a canvas session as a `Capture`: `secure` (the
/// tree's secure parts now, in the screen picture's pixels) black too, at
/// most `SNAPSHOT_WIDTH` pixels wide, placed on the screen of `out`.
fn canvas_capture(
    session: &crate::pap::canvas::CanvasSession,
    out: &OutputInfo,
    secure: &[PxRect],
) -> Result<Capture, HelperError> {
    let mut kept = session
        .kept()
        .ok_or_else(|| words("I have no picture of that drawing area."))?
        .clone();
    let area = session.area();
    let black: Vec<PxRect> = secure.iter().filter_map(|r| r.within(&area)).collect();
    tiles::black_out(&mut kept, &black);
    let pic = tiles::downscale(&kept, pikko_agent::computer::redact::SNAPSHOT_WIDTH);
    let shrink = f64::from(pic.width) / f64::from(area.w.max(1));
    let png = frame_to_png(&pic)?;
    Ok(Capture {
        png,
        origin: Point {
            x: f64::from(out.x) + f64::from(area.x) / out.scale,
            y: f64::from(out.y) + f64::from(area.y) / out.scale,
        },
        scale: out.scale * shrink,
    })
}

/// How many colours a sample of `f` holds (test builds' log).
#[cfg(feature = "test-hooks")]
pub(super) fn colour_count(f: &RgbaFrame) -> usize {
    let mut seen = std::collections::HashSet::new();
    for i in (0..f.rgba.len() / 4).step_by(37) {
        seen.insert([f.rgba[i * 4], f.rgba[i * 4 + 1], f.rgba[i * 4 + 2]]);
    }
    seen.len()
}
