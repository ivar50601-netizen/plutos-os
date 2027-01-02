//! The browser add-on's way to the helper (Task 44c): the messages between
//! the Firefox add-on (through `pikko-browser-host`, its native host) and
//! `pikko-input-helper`, and the expectation an invoke on an outside page
//! carries.
//!
//! Between the host and the helper each message is a 4-byte little-endian
//! length, then that many bytes of JSON. Between the browser and the host it
//! is the browser's own native messaging. A message longer than its limit
//! ([`MAX_FROM_BROWSER_BYTES`], [`MAX_TO_BROWSER_BYTES`]) closes the stream:
//! nothing after it can be trusted to be in step.
//!
//! A document's address (`FromBrowser::Doc.url`) stays in the helper, for
//! placing the document's tree only: agentd and the logs get its site.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    MAX_PAP_MESSAGE_BYTES, MAX_PAP_REQUEST_ID, PageError, PapPageFrame, PapPageInvoke,
    PapPageResult, check_result, decode_frame,
};

/// The helper's socket, under `$XDG_RUNTIME_DIR`. It exists only while the
/// helper reads.
pub const BROWSER_SOCKET: &str = "pikko/pap/browser.sock";

/// The longest document address taken. A longer one is refused whole.
pub const MAX_URL_BYTES: usize = 8 * 1024;

/// The most a message from the browser may be: a full page frame and room
/// for its envelope and the document's address.
pub const MAX_FROM_BROWSER_BYTES: usize = MAX_PAP_MESSAGE_BYTES + MAX_URL_BYTES + 1024;

/// The most a message to the browser may be (the browser takes up to 1 MB
/// from its host).
pub const MAX_TO_BROWSER_BYTES: usize = 512 * 1024;

/// The most sites one `Observe` names.
pub const MAX_OBSERVED_SITES: usize = 1024;

/// What a step answers when Plutos Browser's send net stopped the page
/// sending something (a form, a POST, a move to another site) during a step
/// approved below send (Task 45m). The input helper passes these words on
/// to agentd; an app's own refusal words never are.
pub const SEND_STOPPED: &str = "The page tried to send something; I stopped it.";

/// What the host judged of a node of an outside page, sent with an invoke
/// on it: the page does the action only if the element still shows exactly
/// this when the action starts (`desktop/ui/packages/app/src/pap/outside.ts`,
/// `InvokeExpect`). A press without one is refused there.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvokeExpect {
    /// The node's name.
    pub name: String,
    /// The words it showed ("" for none).
    pub shown: String,
    /// A link's or a submit's full address ([`UNCHECKABLE`] when it can't
    /// be compared), else "".
    pub address: String,
    /// A submit's form method, else "".
    pub method: String,
    /// Where a link or a submit opens, else "".
    pub target: String,
}

/// A link's full address never shows in a log line: only how long it is.
impl std::fmt::Debug for InvokeExpect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InvokeExpect")
            .field("name", &self.name)
            .field("shown", &self.shown)
            .field("address_bytes", &self.address.len())
            .field("method", &self.method)
            .field("target", &self.target)
            .finish()
    }
}

/// Helper -> browser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToBrowser {
    /// The sites the add-on may read now (each a site's canonical text,
    /// `pap_tree::Site`). A page of any other site is left alone.
    Observe { sites: Vec<String> },
    /// Nobody reads any more: the add-on stops every provider.
    Stop,
    /// The helper lost step with document `doc`: send a fresh snapshot.
    Snapshot { doc: u64 },
    /// Run an action in document `doc`, checked against `expect` first.
    Invoke {
        doc: u64,
        invoke: PapPageInvoke,
        expect: InvokeExpect,
    },
}

/// Browser -> helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FromBrowser {
    /// Document `doc` is at `url` in the browser's window `window` (the
    /// browser's own number, not the compositor's), the tab shown there
    /// when `front`, shown at `zoom` (the page's own zoom, 1.5 for 150%) on
    /// a screen of device scale `scale` (`devicePixelRatio` is their
    /// product). Its frames' coordinates are CSS pixels: a screen point is
    /// `zoom` of them. Sent when it opens and whenever one of these changes.
    Doc {
        doc: u64,
        window: u64,
        url: String,
        front: bool,
        zoom: f64,
        scale: f64,
    },
    /// One frame of document `doc`'s tree.
    Frame { doc: u64, frame: PapPageFrame },
    /// How an invoke in document `doc` went.
    Result { doc: u64, result: PapPageResult },
    /// Document `doc` has gone (closed, or navigated away and dropped).
    Gone { doc: u64 },
}

impl FromBrowser {
    /// The document the message is about.
    pub fn doc(&self) -> u64 {
        match self {
            FromBrowser::Doc { doc, .. }
            | FromBrowser::Frame { doc, .. }
            | FromBrowser::Result { doc, .. }
            | FromBrowser::Gone { doc } => *doc,
        }
    }
}

fn bad(why: impl Into<String>) -> PageError {
    PageError(why.into())
}

fn doc_ok(doc: u64) -> Result<(), PageError> {
    if (1..=MAX_PAP_REQUEST_ID).contains(&doc) {
        Ok(())
    } else {
        Err(bad("document number"))
    }
}

/// One message from the browser, held to its shape: its size, no unknown
/// field, a page frame in its canonical form and within PAP's limits
/// ([`decode_frame`]), an invoke result a host can have asked for, and an
/// address no longer than [`MAX_URL_BYTES`].
pub fn decode_from_browser(raw: &[u8]) -> Result<FromBrowser, PageError> {
    if raw.len() > MAX_FROM_BROWSER_BYTES {
        return Err(bad("message too long"));
    }
    let sent: Value = serde_json::from_slice(raw).map_err(|e| bad(e.to_string()))?;
    let msg: FromBrowser = serde_json::from_value(sent.clone()).map_err(|e| bad(e.to_string()))?;
    doc_ok(msg.doc())?;
    match &msg {
        FromBrowser::Doc { url, .. } if url.len() > MAX_URL_BYTES => Err(bad("address too long")),
        FromBrowser::Frame { frame, .. } => {
            let checked = decode_frame(sent.get("frame").unwrap_or(&Value::Null))?;
            if checked != *frame {
                return Err(bad("not the canonical form"));
            }
            Ok(msg)
        }
        FromBrowser::Result { result, .. } => {
            check_result(result)?;
            Ok(msg)
        }
        _ => Ok(msg),
    }
}

/// One message to the browser, held to its shape and size.
pub fn decode_to_browser(raw: &[u8]) -> Result<ToBrowser, PageError> {
    if raw.len() > MAX_TO_BROWSER_BYTES {
        return Err(bad("message too long"));
    }
    let msg: ToBrowser = serde_json::from_slice(raw).map_err(|e| bad(e.to_string()))?;
    match &msg {
        ToBrowser::Observe { sites } if sites.len() > MAX_OBSERVED_SITES => {
            Err(bad("too many sites"))
        }
        ToBrowser::Snapshot { doc } | ToBrowser::Invoke { doc, .. } => doc_ok(*doc).map(|()| msg),
        _ => Ok(msg),
    }
}

/// A message as it goes on the wire between the host and the helper: its
/// length (4 bytes, little-endian), then its JSON.
pub fn wire<T: Serialize>(msg: &T) -> Result<Vec<u8>, PageError> {
    let body = serde_json::to_vec(msg).map_err(|e| bad(e.to_string()))?;
    let len = u32::try_from(body.len()).map_err(|_| bad("message too long"))?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

const OPEN: char = '\u{27e6}';
const CLOSE: char = '\u{27e7}';

/// The address an outside page's node has when it can't be compared whole
/// (`outside.ts`'s `UNCHECKABLE`): an action on it is refused.
pub const UNCHECKABLE: &str = "\u{27e6}uncheckable\u{27e7}";

/// What a node of an outside page was judged as, read off its name and the
/// marks in its description, exactly as `outside.ts`'s `expectFromNode`
/// reads it: the page checks the element now with the same function.
pub fn expect_from_node(name: &str, description: &str) -> InvokeExpect {
    let get = |prefix: &str| -> Option<String> {
        let open = format!("{OPEN}{prefix}");
        let at = description.find(&open)?;
        let end = at + description[at..].find(CLOSE)?;
        description.get(at + open.len()..end).map(str::to_string)
    };
    let has = |mark: &str| description.contains(&format!("{OPEN}{mark}{CLOSE}"));
    let screen = get("the screen shows: ");
    let address = if has("address can't be checked") {
        UNCHECKABLE.to_string()
    } else {
        get("goes to: ")
            .or_else(|| get("form sends to: "))
            .unwrap_or_default()
    };
    let shown = match screen {
        Some(s) => s,
        None if has("not shown on screen") => String::new(),
        None => name.to_string(),
    };
    InvokeExpect {
        name: name.to_string(),
        shown,
        address,
        method: get("method: ").unwrap_or_default(),
        target: get("opens in: ").unwrap_or_default(),
    }
}
