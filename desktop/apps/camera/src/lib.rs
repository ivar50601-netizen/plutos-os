//! Pikko Camera: one native window. The live preview is a native
//! `gtk::Picture` above; a small web view below holds the controls, so no
//! video ever touches the web view. The camera is held only while the window is
//! visible and the page has asked for it: `hidden(true)` (the shell's
//! 2-minute rule) destroys the web view and lets the camera go.
//!
//! Photos go to ~/Pictures/Camera, videos (WebM) to ~/Videos, scans (PDF) to
//! ~/Documents. Nothing leaves the device. Linux only.
#![allow(
    clippy::collapsible_if,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

mod meter;

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use futures_util::FutureExt;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use image::RgbImage;
use pikko_app_bridge::{AppCall, AppEnvelope, AppId, CamMode, Reply, ScanEnhance, decode};
use pikko_camera_core::{
    CameraError, CameraSource, Capture, CaptureEvent, CloseAsk, MAX_PAGES, close_ask, find_page,
};
use pikko_web_host::scheme::{self, Dynamic};
use pikko_web_host::view::{self, ShellViews, bridge_attach_raw, refused_with};
use serde_json::{Value, json};
use webkit6::prelude::*;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

const GONE: &str = "This window is closing.";
/// Where the scan helper ships (pikko-apps); the rig may name another.
const SCAN_BIN: &str = "/usr/libexec/pikko/pikko-scan";
/// Height of the controls under the preview.
const CONTROLS_HEIGHT: i32 = 220;
/// Mean brightness (0 to 255) below which the call check says the picture is dark.
const DARK_BELOW: f32 = 55.0;

fn test_source() -> bool {
    cfg!(feature = "test-hooks")
        && std::env::var_os("PIKKO_CAMERA_TEST_SOURCE").is_some_and(|v| v == "1")
}

fn scan_bin() -> PathBuf {
    #[cfg(feature = "test-hooks")]
    if let Some(p) = std::env::var_os("PIKKO_SCAN_BIN").filter(|p| !p.is_empty()) {
        return p.into();
    }
    PathBuf::from(SCAN_BIN)
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// A folder in the home folder (the person's own localised one when there is
/// one), made if it is missing.
fn folder(kind: glib::UserDirectory, fallback: &str, sub: Option<&str>) -> Result<PathBuf, String> {
    let mut p = glib::user_special_dir(kind).unwrap_or_else(|| glib::home_dir().join(fallback));
    if let Some(s) = sub {
        p.push(s);
    }
    std::fs::create_dir_all(&p).map_err(|_| format!("Could not open the {fallback} folder."))?;
    Ok(p)
}

struct Cam {
    window: gtk4::ApplicationWindow,
    picture: gtk4::Picture,
    views: RefCell<ShellViews>,
    view: RefCell<Option<webkit6::WebView>>,
    /// What the page last kept (`app_save_state`).
    state: RefCell<Option<String>>,
    shown: Cell<bool>,
    hidden: Cell<bool>,
    capture: RefCell<Option<Capture>>,
    /// Whether the open capture was made with the microphone.
    capture_mic: Cell<bool>,
    opening: Cell<bool>,
    mode: Cell<CamMode>,
    /// The clip being recorded.
    recording: RefCell<Option<PathBuf>>,
    /// Scan pages grabbed so far: pictures in memory only.
    pages: RefCell<Vec<RgbImage>>,
    meter: RefCell<Option<meter::Meter>>,
    /// Changes each time the camera is opened or let go; older callbacks stop.
    generation: Cell<u32>,
    /// Said again to the page when the camera next opens (a clip that was
    /// finished because the window was hidden).
    note: RefCell<Option<String>>,
    runtime: OnceCell<tokio::runtime::Runtime>,
    /// When the page was last asked about closing with scanned pages and has
    /// not answered "Keep scanning" since (as Office's `close_asked`).
    close_asked: Cell<Option<std::time::Instant>>,
}

pub fn build() -> gtk4::Application {
    let app = gtk4::Application::builder()
        .application_id(AppId::Camera.app_id())
        .build();
    let cam: Rc<OnceCell<Rc<Cam>>> = Rc::new(OnceCell::new());

    let cell = cam.clone();
    app.connect_startup(move |app| {
        let views = match ShellViews::new() {
            Ok(v) => v,
            // pikko-web-host has logged why (an inspector variable is set).
            Err(_) => std::process::exit(1),
        };
        let dynamic: Dynamic = Rc::new(|_| None);
        scheme::register_with_csp(views.context(), assets::ASSETS, dynamic, scheme::CSP);
        let cam = Cam::new(app, views);

        let hidden = gio::SimpleAction::new("hidden", Some(glib::VariantTy::BOOLEAN));
        let c = cam.clone();
        hidden.connect_activate(move |_, param| {
            if let Some(h) = param.and_then(|p| p.get::<bool>()) {
                c.set_hidden(h);
            }
        });
        app.add_action(&hidden);
        let _ = cell.set(cam);
    });

    app.connect_activate(move |_| {
        if let Some(cam) = cam.get() {
            // A person who asks for the camera again wants to see it.
            cam.set_hidden(false);
            if cam.shown.get() {
                cam.window.present();
            }
        }
    });
    app
}

impl Cam {
    fn new(app: &gtk4::Application, views: ShellViews) -> Rc<Cam> {
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("Camera")
            .decorated(false)
            .default_width(960)
            .default_height(640)
            .build();
        let picture = gtk4::Picture::new();
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        picture.set_content_fit(gtk4::ContentFit::Contain);
        picture.set_alternative_text(Some("What the camera sees"));
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        column.append(&picture);
        window.set_child(Some(&column));

        let cam = Rc::new(Cam {
            window,
            picture,
            views: RefCell::new(views),
            view: RefCell::new(None),
            state: RefCell::new(None),
            shown: Cell::new(false),
            hidden: Cell::new(false),
            capture: RefCell::new(None),
            capture_mic: Cell::new(false),
            opening: Cell::new(false),
            mode: Cell::new(CamMode::Photo),
            recording: RefCell::new(None),
            pages: RefCell::new(Vec::new()),
            meter: RefCell::new(None),
            generation: Cell::new(0),
            note: RefCell::new(None),
            runtime: OnceCell::new(),
            close_asked: Cell::new(None),
        });
        let weak = Rc::downgrade(&cam);
        cam.window.connect_close_request(move |_| {
            if let Some(cam) = weak.upgrade() {
                if cam.ask_before_closing() {
                    return glib::Propagation::Stop;
                }
                // A clip being recorded is finished and kept, then the camera goes.
                cam.release();
                cam.destroy_view(false);
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&cam);
        cam.window.connect_is_active_notify(move |w| {
            if w.is_active()
                && let Some(cam) = weak.upgrade()
                && let Some(v) = cam.view.borrow().as_ref()
            {
                v.grab_focus();
            }
        });
        cam.attach_view();
        cam
    }

    // ----- the web view -----

    fn attach_view(self: &Rc<Self>) {
        if self.view.borrow().is_some() {
            return;
        }
        let prefix = scheme::app_prefix("camera");
        let web = self.views.borrow_mut().create_in(prefix.clone());
        web.set_size_request(-1, CONTROLS_HEIGHT);
        web.set_vexpand(false);
        let weak = Rc::downgrade(self);
        bridge_attach_raw(
            &web,
            Rc::new(move |raw| {
                let weak = weak.clone();
                async move {
                    match (raw, weak.upgrade()) {
                        (Some(raw), Some(cam)) => cam.message(&raw).await,
                        (None, _) => refused_with(0, "I didn't understand that request.".into()),
                        _ => Reply::err(0, GONE.to_owned()),
                    }
                }
                .boxed_local()
            }),
        );
        let weak = Rc::downgrade(self);
        web.connect_load_changed(move |v, event| {
            if event == webkit6::LoadEvent::Finished
                && let Some(cam) = weak.upgrade()
            {
                // First time only: a page that comes back after the window was
                // hidden does not raise a window the person put away.
                if !cam.shown.replace(true) {
                    cam.window.present();
                }
                v.grab_focus();
            }
        });
        web.load_uri(&format!("{prefix}index.html"));
        if let Some(column) = self.window.child().and_downcast::<gtk4::Box>() {
            column.append(&web);
        }
        *self.view.borrow_mut() = Some(web);
    }

    fn destroy_view(&self, terminate: bool) {
        if let Some(v) = self.view.borrow_mut().take() {
            if let Some(column) = self.window.child().and_downcast::<gtk4::Box>() {
                column.remove(&v);
            }
            if terminate {
                v.terminate_web_process();
            }
        }
    }

    /// Hidden (`true`): the web view is destroyed and the camera let go; shown
    /// again (`false`): the view comes back and its page opens the camera.
    fn set_hidden(self: &Rc<Self>, hidden: bool) {
        if self.hidden.replace(hidden) == hidden {
            return;
        }
        if hidden {
            self.release();
            self.destroy_view(true);
            self.views.borrow_mut().process_died();
        } else {
            self.attach_view();
        }
    }

    /// Scanned pages not yet saved: asks the page (the `close_requested`
    /// event, with how many) and says the window should stay open. The page
    /// answers "Throw away and close" with `camera_scan_discard` and then
    /// `app_request_close`, which finds no pages and closes; "Keep scanning"
    /// with `camera_close_kept`, so the next close asks again. A page that
    /// cannot answer (none, still loading, or its web process stuck) is not
    /// asked, and one that has not answered within
    /// [`pikko_camera_core::CLOSE_ASK_PATIENCE`] lets a second close go
    /// through, so the window always closes in the end.
    fn ask_before_closing(&self) -> bool {
        let pages = self.pages.borrow().len();
        let held = self.view.borrow();
        let can_answer = held
            .as_ref()
            .is_some_and(|v| !v.is_loading() && v.is_web_process_responsive());
        let now = std::time::Instant::now();
        if close_ask(pages, can_answer, self.close_asked.get(), now) == CloseAsk::Close {
            return false;
        }
        let Some(v) = held.as_ref() else {
            return false;
        };
        self.close_asked.set(Some(now));
        view::emit_json(
            v,
            &json!({ "event": "close_requested", "data": { "pages": pages } }).to_string(),
        );
        true
    }

    fn emit(&self, value: Value) {
        if let Some(v) = self.view.borrow().as_ref() {
            view::emit_json(v, &value.to_string());
        }
    }

    fn emit_state(&self, kind: &str, text: &str) {
        self.emit(json!({ "event": "camera_state", "data": { "kind": kind, "text": text } }));
    }

    // ----- one message from the page -----

    async fn message(self: &Rc<Self>, raw: &str) -> Reply {
        let AppEnvelope { id, body, .. } = match decode(AppId::Camera, raw) {
            Ok(e) => e,
            Err(e) => {
                glib::g_debug!("pikko-camera", "refused: {e}");
                return refused_with(view::id_of(raw), e.words());
            }
        };
        let answer = match body {
            AppCall::AppReady => Ok(json!({ "state": self.state.borrow().clone() })),
            AppCall::AppSetTitle { title } => {
                self.window.set_title(Some(&title));
                Ok(Value::Null)
            }
            AppCall::AppRequestClose => {
                let window = self.window.clone();
                glib::idle_add_local_once(move || window.close());
                Ok(Value::Null)
            }
            AppCall::AppSaveState { state } => {
                *self.state.borrow_mut() = Some(state);
                Ok(Value::Null)
            }
            other => self.call(other).await,
        };
        match answer {
            Ok(v) => Reply::ok(id, v),
            Err(message) => Reply::err(id, message),
        }
    }

    async fn call(self: &Rc<Self>, call: AppCall) -> Result<Value, String> {
        match call {
            AppCall::CameraStart => self.start().await,
            AppCall::CameraStop => Ok(json!({ "saved": self.release() })),
            AppCall::CameraMode { mode } => self.set_mode(mode).await,
            AppCall::CameraShutter => self.shutter(),
            AppCall::CameraScanAdd => self.scan_add().await,
            AppCall::CameraScanFinish { mode } => self.scan_finish(mode).await,
            AppCall::CameraScanDiscard => {
                self.pages.borrow_mut().clear();
                Ok(Value::Null)
            }
            AppCall::CameraCloseKept => {
                self.close_asked.set(None);
                Ok(Value::Null)
            }
            _ => Err("I didn't understand that request.".to_owned()),
        }
    }

    // ----- the camera -----

    /// The microphone is opened for video only.
    fn wants_mic(mode: CamMode) -> bool {
        mode == CamMode::Video
    }

    async fn source(self: &Rc<Self>) -> Result<CameraSource, CameraError> {
        if test_source() {
            return Ok(CameraSource::Test);
        }
        let rt = self.runtime.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("a small async runtime")
        });
        let portal = rt
            .spawn(pikko_camera_core::request_camera())
            .await
            .map_err(|e| CameraError::Other(e.to_string()))??;
        Ok(CameraSource::Portal {
            fd: portal.fd,
            node: portal.node,
        })
    }

    async fn start(self: &Rc<Self>) -> Result<Value, String> {
        let mic = Self::wants_mic(self.mode.get());
        if self.hidden.get() {
            return Err("The camera is off while this window is put away.".into());
        }
        if self.capture.borrow().is_some() && self.capture_mic.get() == mic {
            return Ok(Value::Null);
        }
        if self.opening.replace(true) {
            return Ok(Value::Null);
        }
        let opened = self.open(mic).await;
        self.opening.set(false);
        opened.map_err(|e| e.to_string())?;
        Ok(Value::Null)
    }

    async fn open(self: &Rc<Self>, mic: bool) -> Result<(), CameraError> {
        // Let the old one go first: only one camera at a time.
        self.release();
        let source = self.source().await?;
        let capture = Capture::open(source, mic)?;
        // The window may have been put away while the portal was asking.
        if self.hidden.get() {
            return Ok(());
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.picture
            .set_paintable(Some(&capture.preview_paintable()));
        let rx = capture.events();
        let problem = if mic { capture.mic_problem() } else { None };
        *self.capture.borrow_mut() = Some(capture);
        self.capture_mic.set(mic);
        self.watch(rx, generation);
        let text = match (problem, self.note.borrow_mut().take()) {
            (Some(p), Some(n)) => format!("{n} {p}"),
            (Some(p), None) => p.to_string(),
            (None, Some(n)) => n,
            (None, None) => String::new(),
        };
        self.emit_state("ready", &text);
        if self.mode.get() == CamMode::Call {
            self.start_call_check();
        }
        Ok(())
    }

    /// Lets the camera, the microphone and a recording go. Returns the name of
    /// a clip that was being recorded: it is finished and kept.
    fn release(&self) -> Option<String> {
        self.generation.set(self.generation.get().wrapping_add(1));
        let mut saved = None;
        if let Some(path) = self.recording.borrow_mut().take() {
            let done = self
                .capture
                .borrow()
                .as_ref()
                .and_then(|c| c.stop_video().ok());
            saved = Some(name_of(&done.unwrap_or(path)));
        }
        self.capture.borrow_mut().take();
        self.capture_mic.set(false);
        self.meter.borrow_mut().take();
        self.picture.set_paintable(None::<&gdk::Paintable>);
        if self.hidden.get()
            && let Some(name) = &saved
        {
            *self.note.borrow_mut() = Some(format!("Your video was saved as {name}."));
        }
        saved
    }

    fn watch(self: &Rc<Self>, rx: async_channel::Receiver<CaptureEvent>, generation: u32) {
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(ev) = rx.recv().await {
                let Some(cam) = weak.upgrade() else { break };
                if cam.generation.get() != generation {
                    break;
                }
                cam.on_event(ev);
            }
        });
    }

    fn on_event(&self, ev: CaptureEvent) {
        match ev {
            CaptureEvent::Recording(secs) => self.emit_state("recording", &clock(secs)),
            CaptureEvent::MicLevel(v) => {
                self.emit(json!({ "event": "mic_level", "data": { "v": v } }))
            }
            CaptureEvent::Lost => {
                // The clip so far was finished by the pipeline and is kept.
                let clip = self.recording.borrow_mut().take();
                self.capture.borrow_mut().take();
                self.capture_mic.set(false);
                self.meter.borrow_mut().take();
                self.picture.set_paintable(None::<&gdk::Paintable>);
                let text = match clip {
                    Some(p) => format!(
                        "The camera was lost. Your video so far is saved as {}.",
                        name_of(&p)
                    ),
                    None => "The camera was lost.".to_owned(),
                };
                self.emit_state("lost", &text);
            }
        }
    }

    async fn set_mode(self: &Rc<Self>, mode: CamMode) -> Result<Value, String> {
        let mut saved = None;
        if self.mode.get() != mode
            && let Some(path) = self.recording.borrow_mut().take()
        {
            let done = self
                .capture
                .borrow()
                .as_ref()
                .and_then(|c| c.stop_video().ok());
            saved = Some(name_of(&done.unwrap_or(path)));
        }
        self.mode.set(mode);
        self.meter.borrow_mut().take();
        let open = self.capture.borrow().is_some();
        if open {
            if self.capture_mic.get() != Self::wants_mic(mode) {
                self.start().await?;
            } else if mode == CamMode::Call {
                self.start_call_check();
            }
        }
        Ok(json!({ "saved": saved }))
    }

    fn shutter(self: &Rc<Self>) -> Result<Value, String> {
        let capture = self.capture.borrow();
        let Some(capture) = capture.as_ref() else {
            return Err("The camera is not on yet.".into());
        };
        match self.mode.get() {
            CamMode::Photo => {
                let dir = folder(glib::UserDirectory::Pictures, "Pictures", Some("Camera"))?;
                let path = capture.photo(&dir).map_err(|e| e.to_string())?;
                Ok(json!({ "file": name_of(&path) }))
            }
            CamMode::Video => {
                let started = self.recording.borrow_mut().take();
                if let Some(started) = started {
                    // The clip is finished and kept; if the muxer did not say
                    // where it is, the path it was started with still names it.
                    let path = capture.stop_video().unwrap_or(started);
                    self.emit_state("ready", "");
                    Ok(json!({ "recording": false, "file": name_of(&path) }))
                } else {
                    let dir = folder(glib::UserDirectory::Videos, "Videos", None)?;
                    let path = capture.start_video(&dir).map_err(|e| e.to_string())?;
                    *self.recording.borrow_mut() = Some(path);
                    Ok(json!({ "recording": true }))
                }
            }
            CamMode::Scan | CamMode::Call => Err("Use the scan buttons here.".into()),
        }
    }

    // ----- scanning -----

    async fn scan_add(self: &Rc<Self>) -> Result<Value, String> {
        if self.mode.get() != CamMode::Scan {
            return Err("Switch to Scan first.".into());
        }
        if self.pages.borrow().len() >= MAX_PAGES {
            return Err(format!("A scan can have at most {MAX_PAGES} pages."));
        }
        let frame = {
            let capture = self.capture.borrow();
            let Some(capture) = capture.as_ref() else {
                return Err("The camera is not on yet.".into());
            };
            capture.snapshot().map_err(|e| e.to_string())?
        };
        // Finding the page is heavy: off the main thread.
        let (frame, found) = gio::spawn_blocking(move || {
            let found = find_page(&frame).is_some();
            (frame, found)
        })
        .await
        .map_err(|_| "The page could not be checked.".to_owned())?;
        if found {
            self.pages.borrow_mut().push(frame);
        }
        Ok(json!({ "found": found, "pages": self.pages.borrow().len() }))
    }

    async fn scan_finish(self: &Rc<Self>, mode: ScanEnhance) -> Result<Value, String> {
        let pages: Vec<RgbImage> = self.pages.borrow().clone();
        if pages.is_empty() {
            return Err("Take at least one page first.".into());
        }
        let docs = folder(glib::UserDirectory::Documents, "Documents", None)?;
        let count = pages.len();
        let path = gio::spawn_blocking(move || save_scan(&pages, mode, &docs))
            .await
            .map_err(|_| "The scan could not be saved.".to_owned())??;
        // Only now are the pages let go: a scan that failed keeps them.
        self.pages.borrow_mut().clear();
        Ok(json!({ "file": name_of(&path), "pages": count }))
    }

    // ----- the call check -----

    /// Level meter and a "your picture is dark" hint. Nothing is recorded.
    fn start_call_check(self: &Rc<Self>) {
        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        let level = {
            let weak = weak.clone();
            move |v: f32| {
                if let Some(cam) = weak.upgrade() {
                    cam.emit(json!({ "event": "mic_level", "data": { "v": v } }));
                }
            }
        };
        let missing = {
            let weak = weak.clone();
            move || {
                if let Some(cam) = weak.upgrade() {
                    cam.emit_state("ready", &CameraError::NoMic.to_string());
                }
            }
        };
        match meter::Meter::start(test_source(), level, missing.clone()) {
            Some(m) => *self.meter.borrow_mut() = Some(m),
            None => missing(),
        }
        glib::timeout_add_seconds_local(2, move || {
            let Some(cam) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if cam.generation.get() != generation || cam.mode.get() != CamMode::Call {
                return glib::ControlFlow::Break;
            }
            let dark = cam
                .capture
                .borrow()
                .as_ref()
                .and_then(|c| c.snapshot().ok())
                .map(|f| brightness(&f) < DARK_BELOW);
            if let Some(dark) = dark {
                cam.emit(json!({ "event": "picture", "data": { "dark": dark } }));
            }
            glib::ControlFlow::Continue
        });
    }
}

/// Mean brightness, 0 to 255, from a sample of the picture.
fn brightness(img: &RgbImage) -> f32 {
    let (mut sum, mut n) = (0u64, 0u64);
    for px in img.pixels().step_by(13) {
        sum += (u64::from(px[0]) * 299 + u64::from(px[1]) * 587 + u64::from(px[2]) * 114) / 1000;
        n += 1;
    }
    if n == 0 { 0.0 } else { sum as f32 / n as f32 }
}

/// `Scan YYYY-MM-DD HH.MM.pdf` in `docs` (a number is added when that name
/// is taken).
fn scan_path(docs: &Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H.%M");
    let mut path = docs.join(format!("Scan {stamp}.pdf"));
    let mut n = 2;
    while path.exists() {
        path = docs.join(format!("Scan {stamp} ({n}).pdf"));
        n += 1;
    }
    path
}

/// Runs the `pikko-scan` helper over the pages and puts the PDF in `docs`.
/// The pages' pictures live in a private folder that is removed afterwards.
fn save_scan(pages: &[RgbImage], mode: ScanEnhance, docs: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let words = "The scan could not be saved.";
    let tmp = glib::user_runtime_dir().join(format!("pikko-camera-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&tmp)
        .map_err(|_| words.to_owned())?;
    let result = (|| {
        let mut inputs = Vec::new();
        for (i, page) in pages.iter().enumerate() {
            let file = tmp.join(format!("page-{:03}.jpg", i + 1));
            let out = std::fs::File::create(&file).map_err(|_| words.to_owned())?;
            let mut out = std::io::BufWriter::new(out);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)
                .encode_image(page)
                .map_err(|_| words.to_owned())?;
            inputs.push(file);
        }
        let final_path = scan_path(docs);
        let part = final_path.with_extension("pdf.part");
        let flag = match mode {
            ScanEnhance::Colour => "colour",
            ScanEnhance::Grey => "grey",
            ScanEnhance::Bw => "bw",
        };
        let status = std::process::Command::new(scan_bin())
            .args(&inputs)
            .arg("--out")
            .arg(&part)
            .args(["--mode", flag])
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|_| words.to_owned())?;
        if !status.success() {
            let _ = std::fs::remove_file(&part);
            return Err(
                "That page could not be read. Hold it flat in the light and try again.".to_owned(),
            );
        }
        std::fs::rename(&part, &final_path).map_err(|_| words.to_owned())?;
        Ok(final_path)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}
