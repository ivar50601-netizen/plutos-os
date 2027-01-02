//! The Viewer backend: a read-only look at one file as text.
//!
//! The file arrives only as a launch argument (a path or `file://` address
//! from the default-handler launch of any app, or from Files' Open), so the
//! Viewer is not held to `Roots`: the person asked for exactly this file. The
//! page can never name a path and has no call that takes one: `ViewerInfo`
//! and `ViewerText { offset }` mean "this window's file". Each call resolves
//! the launch argument afresh: canonicalise (links followed), refuse anything
//! under `/proc`, `/sys` or `/dev`, open read-only without blocking, and only
//! then check, on the open file, that it is a regular file of at most 200 MB.
//! Reading runs on a worker thread; the page gets at most one 2 MB window of
//! text a call (`pikko_apps_core::viewer`).
//!
//! Files refuses a link that leads outside home and drives before it ever
//! launches the Viewer (Task 10); that rule is untouched.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use async_trait::async_trait;
use gtk4::gio::{self, prelude::*};
use pikko_app_bridge::{AppCall, ViewerChunk, ViewerInfoReply};
use pikko_apps_core::files::display_name;
use pikko_apps_core::viewer::{MAX_FILE, TOO_BIG, open_codec, read_chunk};
use serde_json::Value;

use crate::apps::viewer_pdf::{PDF_CSP, PDF_PAGE, PdfDocs, is_pdf, is_pdf_page_key};
use crate::backend::{AppBackend, AppCtx, DEFAULT_CSP, TokenTarget};
use crate::window::Launch;
use pikko_web_host::scheme::Ranged;

pub const NO_FILE: &str = "There is no file to show. Open a file from Files, or with Open with.";
pub const NOT_THERE: &str = "That file isn't there any more.";
pub const CANT_OPEN: &str = "I can't open that file.";
pub const NOT_A_FILE: &str = "That isn't a file I can show here.";
const NO_EDITOR: &str = "The text editor didn't start, so this file can't be edited now.";

/// Never shown, whatever links lead to them: they are not files a person
/// reads, and some never end.
pub(crate) const REFUSED: [&str; 3] = ["/proc", "/sys", "/dev"];

/// Linux's `O_NONBLOCK` (the same on x86-64 and arm64): opening a pipe that
/// something swapped in after the check must not hang the window. A regular
/// file ignores it.
const O_NONBLOCK: i32 = 0o4000;

fn open_err(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        NOT_THERE.to_owned()
    } else {
        CANT_OPEN.to_owned()
    }
}

/// `raw` canonicalised and opened read-only, with its size: or the plain
/// words for why it was not.
pub fn open_file(raw: &Path) -> Result<(File, PathBuf, u64), String> {
    open_limited(raw, MAX_FILE, TOO_BIG)
}

/// [`open_file`] with another size limit and the words for going over it
/// (the PDF page's is 100 MB).
pub fn open_limited(raw: &Path, max: u64, too_big: &str) -> Result<(File, PathBuf, u64), String> {
    let canon = std::fs::canonicalize(raw).map_err(open_err)?;
    if REFUSED.iter().any(|p| canon.starts_with(p)) {
        return Err(NOT_A_FILE.to_owned());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(&canon)
        .map_err(open_err)?;
    // Asked of the open file, so what is checked is what is read.
    let meta = file.metadata().map_err(open_err)?;
    if !meta.is_file() {
        return Err(NOT_A_FILE.to_owned());
    }
    if meta.len() > max {
        return Err(too_big.to_owned());
    }
    Ok((file, canon, meta.len()))
}

/// What a call does, on a worker thread.
fn work(raw: &Path, call: &AppCall) -> Result<Value, String> {
    let (mut file, canon, len) = open_file(raw)?;
    let codec = open_codec(&mut file, len).map_err(open_err)?;
    let value = match (call, codec) {
        (AppCall::ViewerInfo, codec) => {
            let name = canon
                .file_name()
                .map(display_name)
                .unwrap_or_else(|| "\u{FFFD}".to_owned());
            serde_json::to_value(ViewerInfoReply {
                name,
                encoding: codec.map(|c| c.name().to_owned()).unwrap_or_default(),
                binary: codec.is_none(),
                size: len,
            })
        }
        (AppCall::ViewerText { .. }, None) => serde_json::to_value(ViewerChunk {
            text: String::new(),
            next: None,
            lossy: false,
        }),
        (AppCall::ViewerText { offset }, Some(codec)) => {
            let c = read_chunk(&mut file, len, codec, *offset).map_err(open_err)?;
            serde_json::to_value(ViewerChunk {
                text: c.text,
                next: c.next,
                lossy: c.lossy,
            })
        }
        _ => return Err("That isn't something the Viewer does.".to_owned()),
    };
    value.map_err(|_| CANT_OPEN.to_owned())
}

/// Opens the file at `raw` in the text editor.
async fn edit(raw: &Path) -> Result<Value, String> {
    let editor = gio::AppInfo::all()
        .into_iter()
        .find(|a| a.id().is_some_and(|id| id == "org.pikkoos.Editor.desktop"))
        .ok_or(NO_EDITOR)?;
    let uri = gio::File::for_path(raw).uri();
    editor
        .launch_uris_future(&[uri.as_str()], None::<&gio::AppLaunchContext>)
        .await
        .map_err(|_| NO_EDITOR)?;
    Ok(Value::Null)
}

#[derive(Default)]
pub struct Viewer {
    /// The PDFs' tokens (see `viewer_pdf`).
    docs: Rc<PdfDocs>,
}

impl Viewer {
    pub fn new() -> Viewer {
        Viewer::default()
    }
}

/// The path a window was launched with (its first argument).
pub fn launched_path(launch: &[TokenTarget]) -> Result<PathBuf, String> {
    match launch.first() {
        Some(TokenTarget::Path(p)) => Ok(p.clone()),
        Some(TokenTarget::Uri(u)) => gio::File::for_uri(u)
            .path()
            .ok_or_else(|| CANT_OPEN.to_owned()),
        Some(TokenTarget::Place(_)) | None => Err(NO_FILE.to_owned()),
    }
}

#[async_trait(?Send)]
impl AppBackend for Viewer {
    /// Only the PDF page gets the PDF policy; the text page keeps the default.
    fn csp_for(&self, key: &str) -> &'static str {
        if is_pdf_page_key(key) {
            PDF_CSP
        } else {
            DEFAULT_CSP
        }
    }

    fn page_for(&self, launch: &Launch) -> Option<String> {
        let raw = launched_path(&launch.targets).ok()?;
        is_pdf(&raw).then(|| PDF_PAGE.to_owned())
    }

    fn ranged(&self) -> Option<Ranged> {
        Some(self.docs.ranged())
    }

    async fn handle(&self, call: AppCall, ctx: &AppCtx) -> Result<Value, String> {
        if !matches!(
            call,
            AppCall::ViewerInfo
                | AppCall::ViewerText { .. }
                | AppCall::ViewerPdfInfo
                | AppCall::ViewerEdit
        ) {
            return Err("That isn't something the Viewer does.".to_owned());
        }
        let raw = launched_path(&ctx.launch)?;
        if matches!(call, AppCall::ViewerPdfInfo) {
            return self.docs.info(raw).await;
        }
        if matches!(call, AppCall::ViewerEdit) {
            return edit(&raw).await;
        }
        gio::spawn_blocking(move || work(&raw, &call))
            .await
            .map_err(|_| CANT_OPEN.to_owned())?
    }
}
