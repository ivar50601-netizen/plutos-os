//! What is on screen and what is protected (Task 19): the elements list, the
//! element under a point and the focused element on the Pikko desktop, and the
//! seam to the shell's guard (R5).
//!
//! Everything here is pure or takes its inputs as arguments, so it is tested
//! on any system: the window list is a `Vec<CompWindow>`, the AT-SPI side an
//! `AtspiTree` over any `AtspiRead` (a recorded tree in the tests), the shell a
//! `ShellGuard` (`FakeGuard` in the tests, `FileGuard` in the rig).
//!
//! Fail closed, throughout: no answer from the shell means refuse; a window
//! that can't be matched to an accessibility app, or isn't read completely, is
//! hidden whole; protected rectangles and the system prompt come out as
//! must-hide elements.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pikko_agent::computer::{
    BarState, Element, ElementId, HelperError, HelperEvent, NeverShow, Point, Rect,
};

use super::atspi::{AtspiRead, AtspiTree, NodeRef};
use super::read_plan::{MAX_DEPTH, NODE_BUDGET, READ_TIME, paired_roots, plan};
use super::windows::{CompWindow, to_listed};
use crate::logic::{OUTLINE_CAP, element_id, hit_target, order_for_redaction, window_id};
use crate::walk::{
    AppCtx, Budget, FRAME_SLACK, ListedWindow, UNANSWERED_NAME, hide_unread_windows, hide_whole,
    read_roots,
};

/// How long the shell has to answer `Guard()` (R5). No answer means refuse.
pub const GUARD_TIMEOUT: Duration = Duration::from_millis(200);

/// The shell's own surfaces (cards, banners, bar), as elements.
pub const SHELL_BUNDLE: &str = "org.pikkoos.shell";
/// The system authentication prompt, as the element rules know it.
pub const PROMPT_BUNDLE: &str = "org.pikkoos.shell.prompt";

const LOCKED: &str = "Your screen is locked, so I stopped.";
const SHARED: &str = "Your screen is being shared with someone else, so I stopped.";
const NO_ANSWER: &str = "I couldn't ask the Plutos desktop whether this is safe, so I stopped.";
const NO_SHELL: &str = "I can't reach the Plutos desktop's guard, so I stopped.";

pub(super) const FOCUS_CAP: usize = 5000;

// ---- The shell guard -------------------------------------------------------

/// A rectangle of one of Pikko's own surfaces, in layout points (R23).
#[derive(Debug, Clone, PartialEq)]
pub struct ProtectedRect {
    pub rect: Rect,
    pub what: String,
}

/// What the shell says about the screen right now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuardState {
    pub locked: bool,
    pub shared: bool,
    pub system_prompt: bool,
    pub protected_focus: bool,
    pub protected: Vec<ProtectedRect>,
}

fn flag(v: &serde_json::Value, key: &str) -> Result<bool, String> {
    match v.get(key) {
        None => Ok(false),
        Some(b) => b
            .as_bool()
            .ok_or_else(|| format!("\"{key}\" is not true or false")),
    }
}

fn rect_from(v: &serde_json::Value) -> Option<Rect> {
    let f = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_f64)
            .filter(|n| n.is_finite())
    };
    Some(Rect {
        x: f("x")?,
        y: f("y")?,
        width: f("width")?,
        height: f("height")?,
    })
}

impl GuardState {
    /// The JSON the test guard file holds:
    /// `{"locked":bool,"shared":bool,"system_prompt":bool,"protected_focus":bool,
    /// "protected":[{"rect":{"x","y","width","height"},"what":text}]}`. Missing
    /// flags are false; anything malformed is an error (and so a refusal).
    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        if !v.is_object() {
            return Err("not a JSON object".into());
        }
        let mut protected = Vec::new();
        if let Some(list) = v.get("protected") {
            for item in list.as_array().ok_or("\"protected\" is not a list")? {
                let rect = item
                    .get("rect")
                    .and_then(rect_from)
                    .ok_or("a protected rectangle has no usable \"rect\"")?;
                let what = item
                    .get("what")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string();
                protected.push(ProtectedRect { rect, what });
            }
        }
        Ok(Self {
            locked: flag(&v, "locked")?,
            shared: flag(&v, "shared")?,
            system_prompt: flag(&v, "system_prompt")?,
            protected_focus: flag(&v, "protected_focus")?,
            protected,
        })
    }
}

/// The shell's `ComputerControl1` as the helper uses it (the D-Bus client is
/// Task 22; the shell side that answers is Task 20).
#[async_trait]
pub trait ShellGuard: Send + Sync {
    async fn guard(&self) -> Result<GuardState, HelperError>;
    async fn bar(&self, s: BarState) -> Result<(), HelperError>;
    /// `bar` with the words the shell shows (the pause latch's "you used the
    /// keyboard or mouse"). A guard with nowhere to show them ignores them.
    async fn bar_with_text(&self, s: BarState, _text: &str) -> Result<(), HelperError> {
        self.bar(s).await
    }
    async fn events(&self) -> Result<Vec<HelperEvent>, HelperError>;
    async fn open_app(&self, name: &str) -> Result<(), HelperError>;
    /// `TeachHide` (PAP Task 31): the shell hides its teach layer for one
    /// picture and says until when, in Unix milliseconds; 0 when it draws
    /// nothing. A guard with no shell behind it has nothing drawn.
    async fn teach_hide(&self) -> Result<u64, HelperError> {
        Ok(0)
    }
    /// `TeachShow(until)`: the picture taken after the hide that answered
    /// `until` is done, so the shell may show its marks again (that hold
    /// only). Best effort: the shell's hold ends by itself anyway.
    async fn teach_show(&self, _until: u64) -> Result<(), HelperError> {
        Ok(())
    }
    /// `TeachMarks(json)` (PAP Task 32): the marks the shell draws from now
    /// on, in the JSON desktop/shell-core's `teach::parse` reads;
    /// `{"marks":[]}` takes them away. A guard with no shell behind it
    /// draws nothing.
    async fn teach_marks(&self, _json: &str) -> Result<(), HelperError> {
        Err(HelperError::Failed(CANT_DRAW.into()))
    }
}

/// What a helper with no shell to draw them answers teaching marks with.
pub const CANT_DRAW: &str = "I can't show teaching marks on this screen.";

/// `do --even-while-sharing`: wraps the shell's guard so that, while the flag
/// is set (for one session), a shared screen is not a reason to refuse. A
/// lock, a system prompt and the protected rectangles still are.
pub struct SharedOk {
    inner: Arc<dyn ShellGuard>,
    allowed: Arc<AtomicBool>,
}

impl SharedOk {
    pub fn new(inner: Arc<dyn ShellGuard>, allowed: Arc<AtomicBool>) -> Self {
        Self { inner, allowed }
    }
}

#[async_trait]
impl ShellGuard for SharedOk {
    async fn guard(&self) -> Result<GuardState, HelperError> {
        let mut state = self.inner.guard().await?;
        if self.allowed.load(Ordering::SeqCst) {
            state.shared = false;
        }
        Ok(state)
    }
    async fn bar(&self, s: BarState) -> Result<(), HelperError> {
        self.inner.bar(s).await
    }
    async fn bar_with_text(&self, s: BarState, text: &str) -> Result<(), HelperError> {
        self.inner.bar_with_text(s, text).await
    }
    async fn events(&self) -> Result<Vec<HelperEvent>, HelperError> {
        self.inner.events().await
    }
    async fn open_app(&self, name: &str) -> Result<(), HelperError> {
        self.inner.open_app(name).await
    }
    async fn teach_hide(&self) -> Result<u64, HelperError> {
        self.inner.teach_hide().await
    }
    async fn teach_show(&self, until: u64) -> Result<(), HelperError> {
        self.inner.teach_show(until).await
    }
    async fn teach_marks(&self, json: &str) -> Result<(), HelperError> {
        self.inner.teach_marks(json).await
    }
}

/// The guard of a helper that has no way to reach the shell: it never
/// answers, so everything is refused.
pub struct NoShellGuard;

#[async_trait]
impl ShellGuard for NoShellGuard {
    async fn guard(&self) -> Result<GuardState, HelperError> {
        Err(HelperError::Failed(NO_SHELL.into()))
    }
    async fn bar(&self, _s: BarState) -> Result<(), HelperError> {
        Err(HelperError::Failed(NO_SHELL.into()))
    }
    async fn events(&self) -> Result<Vec<HelperEvent>, HelperError> {
        Err(HelperError::Failed(NO_SHELL.into()))
    }
    async fn open_app(&self, _name: &str) -> Result<(), HelperError> {
        Err(HelperError::Failed(NO_SHELL.into()))
    }
}

#[derive(Default)]
struct FakeInner {
    state: GuardState,
    silent: bool,
    bars: Vec<BarState>,
    opened: Vec<String>,
    events: std::collections::VecDeque<Vec<HelperEvent>>,
    /// What `teach_hide` answers (0 by default: nothing drawn), whether it
    /// fails instead, and how often it was asked.
    teach_until: u64,
    teach_fails: bool,
    teach_hides: u32,
    teach_shows: Vec<u64>,
    /// Each `TeachMarks` JSON, in order.
    teach_marks: Vec<String>,
}

/// A scripted guard, like `FakeHelper`: it answers what it was told and
/// records what it was asked.
#[derive(Default)]
pub struct FakeGuard {
    inner: std::sync::Mutex<FakeInner>,
}

impl FakeGuard {
    pub fn new(state: GuardState) -> Self {
        Self {
            inner: std::sync::Mutex::new(FakeInner {
                state,
                ..FakeInner::default()
            }),
        }
    }

    /// A guard that never answers `guard()`.
    pub fn silent() -> Self {
        Self {
            inner: std::sync::Mutex::new(FakeInner {
                silent: true,
                ..FakeInner::default()
            }),
        }
    }

    pub fn set(&self, state: GuardState) {
        self.lock().state = state;
    }

    /// Queues what the next `events()` call answers.
    pub fn push_events(&self, events: Vec<HelperEvent>) {
        self.lock().events.push_back(events);
    }

    pub fn bars(&self) -> Vec<BarState> {
        self.lock().bars.clone()
    }

    pub fn opened(&self) -> Vec<String> {
        self.lock().opened.clone()
    }

    /// What `teach_hide` answers from now: until when, or `None` for an error.
    pub fn set_teach(&self, until: Option<u64>) {
        let mut i = self.lock();
        i.teach_until = until.unwrap_or(0);
        i.teach_fails = until.is_none();
    }

    /// How many times `teach_hide` was asked.
    pub fn teach_hides(&self) -> u32 {
        self.lock().teach_hides
    }

    /// How many times `teach_show` was asked.
    pub fn teach_shows(&self) -> u32 {
        u32::try_from(self.lock().teach_shows.len()).unwrap_or(u32::MAX)
    }

    /// The `until` each `teach_show` named.
    pub fn teach_shown_untils(&self) -> Vec<u64> {
        self.lock().teach_shows.clone()
    }

    /// Each `teach_marks` JSON, in order.
    pub fn teach_marks_sent(&self) -> Vec<String> {
        self.lock().teach_marks.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[async_trait]
impl ShellGuard for FakeGuard {
    async fn guard(&self) -> Result<GuardState, HelperError> {
        let (silent, state) = {
            let i = self.lock();
            (i.silent, i.state.clone())
        };
        if silent {
            std::future::pending::<()>().await;
        }
        Ok(state)
    }
    async fn bar(&self, s: BarState) -> Result<(), HelperError> {
        self.lock().bars.push(s);
        Ok(())
    }
    async fn events(&self) -> Result<Vec<HelperEvent>, HelperError> {
        Ok(self.lock().events.pop_front().unwrap_or_default())
    }
    async fn open_app(&self, name: &str) -> Result<(), HelperError> {
        self.lock().opened.push(name.to_string());
        Ok(())
    }
    async fn teach_hide(&self) -> Result<u64, HelperError> {
        let mut i = self.lock();
        i.teach_hides += 1;
        if i.teach_fails {
            return Err(HelperError::Failed("the shell said no".into()));
        }
        Ok(i.teach_until)
    }
    async fn teach_show(&self, until: u64) -> Result<(), HelperError> {
        self.lock().teach_shows.push(until);
        Ok(())
    }
    async fn teach_marks(&self, json: &str) -> Result<(), HelperError> {
        self.lock().teach_marks.push(json.to_string());
        Ok(())
    }
}

/// Test hook (`--fake-guard FILE`, Task 13): the guard's answer is the JSON in
/// a file, read again on every call, so a test changes it between steps. Never
/// in a shipped build.
#[cfg(feature = "test-hooks")]
pub struct FileGuard(pub std::path::PathBuf);

#[cfg(feature = "test-hooks")]
#[async_trait]
impl ShellGuard for FileGuard {
    async fn guard(&self) -> Result<GuardState, HelperError> {
        let text = std::fs::read_to_string(&self.0).map_err(|e| {
            HelperError::Failed(format!("fake guard file {}: {e}", self.0.display()))
        })?;
        GuardState::from_json(&text)
            .map_err(|e| HelperError::Failed(format!("fake guard file: {e}")))
    }
    async fn bar(&self, s: BarState) -> Result<(), HelperError> {
        self.bar_with_text(s, "").await
    }
    /// Every `Bar` the helper sends is appended to `FILE.bars` as
    /// `STATE TEXT`, so a rig test can see what the shell would have been told.
    async fn bar_with_text(&self, s: BarState, text: &str) -> Result<(), HelperError> {
        use std::io::Write;
        let (state, own) = super::shellbus::bar_args(&s, text);
        let mut path = self.0.clone().into_os_string();
        path.push(".bars");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{state} {own}");
        }
        Ok(())
    }
    /// The bar's buttons: each line of `FILE.events` (`stop`, `pause` or
    /// `resume`) is one press, taken once (the file is emptied).
    async fn events(&self) -> Result<Vec<HelperEvent>, HelperError> {
        let mut path = self.0.clone().into_os_string();
        path.push(".events");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let _ = std::fs::write(&path, "");
        Ok(text
            .lines()
            .filter_map(|l| match l.trim() {
                "stop" => Some(HelperEvent::Stop),
                "pause" => Some(HelperEvent::Pause),
                "resume" => Some(HelperEvent::Resume),
                _ => None,
            })
            .collect())
    }
    async fn open_app(&self, _name: &str) -> Result<(), HelperError> {
        Ok(())
    }
}

/// Asks the shell, and refuses in plain words if it says the screen is
/// locked or shared, can't be asked, or doesn't answer in 200 ms.
pub async fn check(guard: &dyn ShellGuard) -> Result<GuardState, HelperError> {
    let state = match tokio::time::timeout(GUARD_TIMEOUT, guard.guard()).await {
        Ok(answer) => answer?,
        Err(_) => return Err(HelperError::Failed(NO_ANSWER.into())),
    };
    if state.locked {
        return Err(HelperError::Failed(LOCKED.into()));
    }
    if state.shared {
        return Err(HelperError::Failed(SHARED.into()));
    }
    Ok(state)
}

// ---- Synthetic elements ----------------------------------------------------

fn bare(id: String, role: &str, name: &str, frame: Rect, bundle: &str, title: &str) -> Element {
    Element {
        id: ElementId(id),
        role: role.into(),
        name: name.into(),
        frame,
        secure: true,
        enabled: true,
        app_bundle: bundle.into(),
        window_title: title.into(),
        default_button: false,
        default_button_unknown: false,
    }
}

fn union(screens: &[Rect]) -> Rect {
    let Some(first) = screens.first() else {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    };
    let (mut left, mut top) = (first.x, first.y);
    let (mut right, mut bottom) = (first.x + first.width, first.y + first.height);
    for s in screens {
        left = left.min(s.x);
        top = top.min(s.y);
        right = right.max(s.x + s.width);
        bottom = bottom.max(s.y + s.height);
    }
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// The system authentication prompt: the whole screen, and nothing else.
pub fn prompt_element(screens: &[Rect]) -> Element {
    bare(
        "shell:prompt".into(),
        "AXWindow",
        "Authentication",
        union(screens),
        PROMPT_BUNDLE,
        "Authentication",
    )
}

/// One must-hide element for each of Pikko's own protected rectangles.
pub fn protected_elements(state: &GuardState) -> Vec<Element> {
    state
        .protected
        .iter()
        .enumerate()
        .map(|(i, p)| {
            bare(
                format!("shell:{i}"),
                "AXGroup",
                &p.what,
                p.rect,
                SHELL_BUNDLE,
                "",
            )
        })
        .collect()
}

// ---- Reading the windows ---------------------------------------------------

/// What one read of the desktop found.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// The compositor's windows, topmost first.
    pub windows: Vec<CompWindow>,
    /// Every element, uncapped and unordered.
    pub elements: Vec<Element>,
    /// The element AT-SPI says has keyboard focus (when asked for).
    pub focused: Option<ElementId>,
}

fn hidden_elements(windows: &[CompWindow], ids: &[u32], name: &str) -> Vec<Element> {
    let listed: Vec<ListedWindow> = windows
        .iter()
        .filter(|w| ids.contains(&w.id))
        .map(|w| to_listed(w, ""))
        .collect();
    let refs: Vec<&ListedWindow> = listed.iter().collect();
    hide_whole(&refs, name)
}

/// Reads every window once: the elements of the ones an accessibility app
/// answers for completely, and a whole-window must-hide element for every
/// other (never-show apps and titles, windows no app matches, apps that
/// don't answer, windows read only in part). Of an app's accessibility
/// windows, only those paired with one of its readable windows are walked
/// (`read_plan::paired_roots`). `tree` is None when the
/// accessibility bus can't be reached: then nothing is read. Minimised
/// windows are not on screen and are left out.
pub fn collect<R: AtspiRead>(
    mut tree: Option<&mut AtspiTree<R>>,
    windows: &[CompWindow],
    never_show: &NeverShow,
    screens: &[Rect],
    scope: &dyn Fn(i32) -> Option<String>,
    want_focus: bool,
) -> Seen {
    let plan = plan(tree.as_deref_mut(), windows, never_show, scope, false);
    let mut unread_ids: Vec<u32> = plan.unmatched.clone();
    let mut elements: Vec<Element> = Vec::new();
    let mut partly: Vec<Element> = Vec::new();
    let mut focused = None;

    if let Some(tree) = tree {
        let mut budget = Budget {
            nodes_left: NODE_BUDGET,
            deadline: Some(Instant::now() + READ_TIME),
        };
        // The front window's app first, then the rest front to back.
        for ai in plan.app_order() {
            let theirs = plan.windows_of(ai);
            let Some(first) = theirs.first() else {
                continue;
            };
            let app = &plan.apps[ai];
            let Some(roots) = &plan.roots[ai] else {
                unread_ids.extend(theirs.iter().map(|w| w.id));
                continue;
            };
            let pid = app.pid.unwrap_or(first.pid);
            let ctx = AppCtx {
                pid,
                bundle: &first.app_id,
                never_show,
                screens,
                max_depth: MAX_DEPTH,
                list: true,
            };
            // Only the accessibility windows drawn as one of these windows
            // are walked: one the process draws as a never-show window
            // (Plutos Browser's private one, say) is never read, whatever
            // its title.
            let paired = paired_roots(tree, roots, &theirs, &plan.private_of(pid));
            let walked: Vec<(usize, &NodeRef)> = paired.iter().map(|(i, r)| (*i, r)).collect();
            let read = read_roots(tree, &walked, &ctx, &mut budget);
            elements.extend(read.elements);
            let listed: Vec<ListedWindow> = theirs.iter().map(|w| to_listed(w, "")).collect();
            let refs: Vec<&ListedWindow> = listed.iter().collect();
            partly.extend(hide_unread_windows(&refs, &read.surfaces, &[]));
            if want_focus && theirs.iter().any(|w| w.focused()) {
                let nodes: Vec<NodeRef> = paired.iter().map(|(_, r)| r.clone()).collect();
                focused = tree.focused_path(&nodes, FOCUS_CAP).and_then(|mut p| {
                    // Numbered as `read_roots` numbers it: the root's index
                    // among all the app's.
                    let root = p.first_mut()?;
                    *root = paired.get(*root)?.0;
                    Some(element_id(pid, &p))
                });
            }
        }
    }

    elements.extend(hidden_elements(&plan.on_screen, &plan.private, ""));
    elements.extend(hidden_elements(
        &plan.on_screen,
        &unread_ids,
        UNANSWERED_NAME,
    ));
    elements.extend(partly);
    Seen {
        windows: windows.to_vec(),
        elements,
        focused,
    }
}

// ---- The three questions ---------------------------------------------------

/// `elements`, after the shell has been asked. `read` is only polled when the
/// answer needs the windows read.
pub async fn elements_after_guard(
    state: &GuardState,
    screens: &[Rect],
    never_show: &NeverShow,
    read: impl Future<Output = Result<Seen, HelperError>>,
) -> Result<Vec<Element>, HelperError> {
    if state.system_prompt {
        return Ok(vec![prompt_element(screens)]);
    }
    let mut all = read.await?.elements;
    all.extend(protected_elements(state));
    Ok(order_for_redaction(all, never_show, OUTLINE_CAP))
}

fn area(r: &Rect) -> f64 {
    r.width * r.height
}

fn inside(outer: &Rect, inner: &Rect) -> bool {
    inner.x >= outer.x - FRAME_SLACK
        && inner.y >= outer.y - FRAME_SLACK
        && inner.x + inner.width <= outer.x + outer.width + FRAME_SLACK
        && inner.y + inner.height <= outer.y + outer.height + FRAME_SLACK
}

/// The element a click at `p` would land on, among what was read.
fn hit(seen: &Seen, p: Point) -> Option<Element> {
    let top = seen
        .windows
        .iter()
        .filter(|w| !w.minimised() && w.rect.contains(p))
        .min_by_key(|w| w.stacking)?;
    let whole = window_id(top.pid, top.id);
    if let Some(e) = seen.elements.iter().find(|e| e.id == whole) {
        return Some(e.clone());
    }
    let mut here: Vec<&Element> = seen
        .elements
        .iter()
        .filter(|e| {
            e.app_bundle == top.app_id && e.frame.contains(p) && inside(&top.rect, &e.frame)
        })
        .collect();
    here.sort_by(|a, b| area(&a.frame).total_cmp(&area(&b.frame)));
    // Anything secure under the point is the answer: it is never clicked.
    if let Some(e) = here
        .iter()
        .find(|e| e.secure || e.role == "AXSecureTextField")
    {
        return Some((*e).clone());
    }
    let roles: Vec<&str> = here.iter().map(|e| e.role.as_str()).collect();
    if roles.is_empty() {
        return None;
    }
    here.get(hit_target(&roles)).map(|e| (*e).clone())
}

/// `element_at`, after the shell has been asked. A point inside a protected
/// rectangle, or any point while the system prompt is up, answers that
/// element without reading anything.
pub async fn element_at_after_guard(
    state: &GuardState,
    screens: &[Rect],
    p: Point,
    read: impl Future<Output = Result<Seen, HelperError>>,
) -> Result<Option<Element>, HelperError> {
    if state.system_prompt {
        return Ok(Some(prompt_element(screens)));
    }
    if let Some(e) = protected_elements(state)
        .into_iter()
        .find(|e| e.frame.contains(p))
    {
        return Ok(Some(e));
    }
    Ok(hit(&read.await?, p))
}

/// `focused`, after the shell has been asked.
pub async fn focused_after_guard(
    state: &GuardState,
    screens: &[Rect],
    read: impl Future<Output = Result<Seen, HelperError>>,
) -> Result<Option<Element>, HelperError> {
    if state.system_prompt {
        return Ok(Some(prompt_element(screens)));
    }
    if state.protected_focus {
        let mut shell = protected_elements(state);
        let first = if shell.is_empty() {
            bare(
                "shell:focus".into(),
                "AXGroup",
                "Plutos",
                union(screens),
                SHELL_BUNDLE,
                "",
            )
        } else {
            shell.remove(0)
        };
        return Ok(Some(first));
    }
    let seen = read.await?;
    if let Some(id) = &seen.focused
        && let Some(e) = seen.elements.iter().find(|e| &e.id == id)
    {
        return Ok(Some(e.clone()));
    }
    // Focus is in a window that was hidden whole: say so, never nothing.
    let window = seen
        .windows
        .iter()
        .filter(|w| w.focused() && !w.minimised())
        .min_by_key(|w| w.stacking);
    Ok(window.and_then(|w| {
        seen.elements
            .iter()
            .find(|e| e.id == window_id(w.pid, w.id))
            .cloned()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pikko::atspi::FixtureAtspi;
    use pikko_agent::computer::must_hide;

    const LOGIN: &str = include_str!("../../tests/fixtures/atspi/practice-login.json");
    const APP: &str = "org.pikkoos.CcPractice";
    const KEEPASS: &str = "org.keepassxc.KeePassXC";

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    fn screens() -> Vec<Rect> {
        vec![r(0.0, 0.0, 1440.0, 900.0)]
    }

    fn win(
        id: u32,
        pid: i32,
        app: &str,
        title: &str,
        rect: Rect,
        stacking: u32,
        state: u32,
    ) -> CompWindow {
        CompWindow {
            id,
            pid,
            app_id: app.into(),
            title: title.into(),
            rect,
            output: "HEADLESS-1".into(),
            stacking,
            state,
        }
    }

    /// The practice sign-in window as the compositor shows it (pid 76 is the
    /// recorded app's), focused, client area at 100,50.
    fn practice() -> CompWindow {
        win(
            1,
            76,
            APP,
            "Practice Sign in",
            r(100.0, 50.0, 480.0, 360.0),
            1,
            1,
        )
    }

    fn keepass() -> CompWindow {
        win(
            2,
            500,
            KEEPASS,
            "KeePassXC",
            r(700.0, 100.0, 400.0, 300.0),
            0,
            0,
        )
    }

    fn no_scope(_: i32) -> Option<String> {
        None
    }

    fn seen(windows: &[CompWindow], want_focus: bool) -> (Seen, Vec<crate::pikko::atspi::NodeRef>) {
        let mut tree = AtspiTree::new(
            FixtureAtspi::from_json(LOGIN).expect("fixture"),
            windows.to_vec(),
        );
        let s = collect(
            Some(&mut tree),
            windows,
            &NeverShow::default(),
            &screens(),
            &no_scope,
            want_focus,
        );
        let calls = tree.reader_mut().raw_calls.clone();
        (s, calls)
    }

    fn state() -> GuardState {
        GuardState::default()
    }

    async fn run_elements(
        guard: &dyn ShellGuard,
        windows: &[CompWindow],
    ) -> Result<Vec<Element>, HelperError> {
        let st = check(guard).await?;
        let s = seen(windows, false).0;
        elements_after_guard(&st, &screens(), &NeverShow::default(), async { Ok(s) }).await
    }

    fn plain(e: HelperError) -> String {
        match e {
            HelperError::Failed(w) => w,
            other => panic!("not plain words: {other:?}"),
        }
    }

    #[tokio::test]
    async fn locked_refuses_with_plain_words() {
        let g = FakeGuard::new(GuardState {
            locked: true,
            ..state()
        });
        let err = run_elements(&g, &[practice()]).await.unwrap_err();
        assert_eq!(plain(err), "Your screen is locked, so I stopped.");
    }

    #[tokio::test]
    async fn shared_refuses_with_plain_words() {
        let g = FakeGuard::new(GuardState {
            shared: true,
            ..state()
        });
        let err = run_elements(&g, &[practice()]).await.unwrap_err();
        assert_eq!(
            plain(err),
            "Your screen is being shared with someone else, so I stopped."
        );
    }

    #[tokio::test]
    async fn a_share_the_person_allowed_is_not_a_refusal_but_a_lock_still_is() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let inner = Arc::new(FakeGuard::new(GuardState {
            shared: true,
            ..state()
        }));
        let allowed = Arc::new(AtomicBool::new(false));
        let g = SharedOk::new(inner.clone(), allowed.clone());
        assert!(
            check(&g).await.is_err(),
            "refused until the person allows it"
        );
        allowed.store(true, Ordering::SeqCst);
        let st = check(&g).await.expect("allowed while shared");
        assert!(!st.shared);
        inner.set(GuardState {
            shared: true,
            locked: true,
            ..state()
        });
        assert_eq!(
            plain(check(&g).await.unwrap_err()),
            "Your screen is locked, so I stopped."
        );
        allowed.store(false, Ordering::SeqCst);
        inner.set(GuardState {
            shared: true,
            ..state()
        });
        assert!(
            check(&g).await.is_err(),
            "and refused again when the session is over"
        );
    }

    #[tokio::test]
    async fn system_prompt_returns_only_a_full_screen_prompt_element() {
        let g = FakeGuard::new(GuardState {
            system_prompt: true,
            protected: vec![ProtectedRect {
                rect: r(1.0, 1.0, 5.0, 5.0),
                what: "card".into(),
            }],
            ..state()
        });
        let st = check(&g).await.unwrap();
        // The windows are not even read.
        let out = elements_after_guard(&st, &screens(), &NeverShow::default(), async {
            panic!("read the windows under a system prompt")
        })
        .await
        .unwrap();
        assert_eq!(out.len(), 1);
        let e = &out[0];
        assert_eq!(
            (e.app_bundle.as_str(), e.window_title.as_str()),
            ("org.pikkoos.shell.prompt", "Authentication")
        );
        assert!(e.secure && must_hide(e, &NeverShow::default()));
        assert_eq!(e.frame, screens()[0]);
    }

    #[tokio::test]
    async fn protected_rect_becomes_must_hide_element() {
        let card = r(900.0, 40.0, 320.0, 120.0);
        let g = FakeGuard::new(GuardState {
            protected: vec![ProtectedRect {
                rect: card,
                what: "approval card".into(),
            }],
            ..state()
        });
        let out = run_elements(&g, &[practice()]).await.unwrap();
        let e = out
            .iter()
            .find(|e| e.app_bundle == "org.pikkoos.shell")
            .expect("the card is listed");
        assert_eq!(e.frame, card);
        assert!(e.secure && must_hide(e, &NeverShow::default()));
        // Must-hide elements come first, and the practice page is still listed.
        let first_plain = out
            .iter()
            .position(|e| !must_hide(e, &NeverShow::default()))
            .unwrap();
        assert!(
            out[..first_plain]
                .iter()
                .any(|e| e.app_bundle == "org.pikkoos.shell")
        );
        assert!(
            out.iter()
                .any(|e| e.role == "AXButton" && e.name == "Sign in")
        );
    }

    #[tokio::test]
    async fn point_in_protected_rect_answers_the_protected_element() {
        let card = r(120.0, 100.0, 200.0, 60.0); // over the practice page's fields
        let st = GuardState {
            protected: vec![ProtectedRect {
                rect: card,
                what: "approval card".into(),
            }],
            ..state()
        };
        let s = seen(&[practice()], false).0;
        let e = element_at_after_guard(&st, &screens(), Point { x: 130.0, y: 110.0 }, async {
            Ok(s.clone())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(e.app_bundle, "org.pikkoos.shell");
        assert_eq!(e.frame, card);
        // Just outside it, the page answers again.
        let e = element_at_after_guard(&st, &screens(), Point { x: 130.0, y: 300.0 }, async {
            Ok(s)
        })
        .await
        .unwrap()
        .unwrap();
        assert_ne!(e.app_bundle, "org.pikkoos.shell");
        // And the prompt answers every point.
        let prompt = GuardState {
            system_prompt: true,
            ..state()
        };
        let e = element_at_after_guard(&prompt, &screens(), Point { x: 1.0, y: 1.0 }, async {
            panic!("read")
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(e.app_bundle, "org.pikkoos.shell.prompt");
    }

    #[test]
    fn never_show_app_window_is_hidden_whole_by_app_id() {
        // The recorded app has a pid of its own; the KeePassXC window is not it.
        let k = keepass();
        let (s, raw_calls) = seen(&[k.clone(), practice()], false);
        let hidden = s
            .elements
            .iter()
            .find(|e| e.app_bundle == KEEPASS)
            .expect("KeePassXC is hidden whole");
        assert_eq!(hidden.frame, k.rect);
        assert!(hidden.secure && must_hide(hidden, &NeverShow::default()));
        assert_eq!(hidden.id, window_id(500, 2));
        // The practice window is read as usual.
        assert!(s.elements.iter().any(|e| e.role == "AXSecureTextField"));
        // Nothing of KeePassXC's was asked for: only the practice app's nodes were.
        assert!(raw_calls.iter().all(|n| n.bus == ":fixture.0"));
    }

    #[test]
    fn never_show_window_with_the_recorded_pid_is_not_read_at_all() {
        // Even when AT-SPI has an app for the very pid, a never-show window is not read.
        let k = win(
            3,
            76,
            KEEPASS,
            "KeePassXC",
            r(100.0, 50.0, 480.0, 360.0),
            0,
            1,
        );
        let (s, raw_calls) = seen(&[k], false);
        assert_eq!(s.elements.len(), 1);
        assert_eq!(s.elements[0].app_bundle, KEEPASS);
        assert!(
            raw_calls.is_empty(),
            "nothing may be read for a never-show window: {raw_calls:?}"
        );
    }

    #[test]
    fn unmatched_window_is_hidden_whole() {
        let stray = win(
            9,
            4242,
            "org.example.Mystery",
            "Mystery",
            r(600.0, 500.0, 300.0, 200.0),
            0,
            0,
        );
        let (s, _) = seen(&[stray.clone(), practice()], false);
        let e = s
            .elements
            .iter()
            .find(|e| e.id == window_id(4242, 9))
            .expect("the stray window is hidden whole");
        assert_eq!(e.frame, stray.rect);
        assert!(e.secure);
        assert_eq!(e.name, UNANSWERED_NAME);
        assert!(
            s.elements.iter().any(|e| e.role == "AXSecureTextField"),
            "the page that matches is still read"
        );
    }

    #[test]
    fn no_accessibility_bus_hides_every_window_whole() {
        let windows = [practice(), keepass()];
        let s = collect::<FixtureAtspi>(
            None,
            &windows,
            &NeverShow::default(),
            &screens(),
            &no_scope,
            false,
        );
        assert_eq!(s.elements.len(), 2);
        assert!(s.elements.iter().all(|e| e.secure && e.role == "AXWindow"));
    }

    #[test]
    fn a_window_drawn_larger_than_its_accessibility_size_is_hidden_whole() {
        let big = win(
            1,
            76,
            APP,
            "Practice Sign in",
            r(100.0, 50.0, 520.0, 400.0),
            1,
            1,
        );
        let (s, _) = seen(&[big], false);
        assert!(
            s.elements.iter().any(|e| e.id == window_id(76, 1)),
            "{:?}",
            s.elements
        );
        assert!(s.elements.iter().all(|e| e.role == "AXWindow" || e.secure));
    }

    #[test]
    fn minimised_windows_are_left_out() {
        let gone = win(
            5,
            4242,
            "org.example.Mystery",
            "Mystery",
            r(0.0, 0.0, 10.0, 10.0),
            0,
            2,
        );
        let (s, _) = seen(&[gone], false);
        assert!(s.elements.is_empty());
    }

    #[tokio::test]
    async fn guard_timeout_refuses() {
        let started = Instant::now();
        let err = check(&FakeGuard::silent()).await.unwrap_err();
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(190) && took < Duration::from_millis(900),
            "{took:?}"
        );
        assert!(plain(err).contains("so I stopped"));
    }

    #[tokio::test]
    async fn a_helper_with_no_shell_refuses() {
        let err = check(&NoShellGuard).await.unwrap_err();
        assert!(plain(err).contains("so I stopped"));
    }

    #[tokio::test]
    async fn the_fake_guard_records_what_it_was_asked() {
        let g = FakeGuard::new(state());
        g.bar(BarState::Working).await.unwrap();
        g.open_app("Practice").await.unwrap();
        g.push_events(vec![HelperEvent::Pause]);
        assert_eq!(g.events().await.unwrap(), vec![HelperEvent::Pause]);
        assert!(g.events().await.unwrap().is_empty());
        assert_eq!(
            (g.bars(), g.opened()),
            (vec![BarState::Working], vec!["Practice".to_string()])
        );
    }

    #[test]
    fn the_test_guard_file_parses_and_refuses_what_it_cannot_read() {
        let st = GuardState::from_json(r#"{"locked":false,"system_prompt":true,"protected":[{"rect":{"x":1,"y":2,"width":3,"height":4},"what":"bar"}]}"#).unwrap();
        assert!(st.system_prompt && !st.locked && !st.shared && !st.protected_focus);
        assert_eq!(
            st.protected,
            vec![ProtectedRect {
                rect: r(1.0, 2.0, 3.0, 4.0),
                what: "bar".into()
            }]
        );
        assert_eq!(GuardState::from_json("{}").unwrap(), GuardState::default());
        for bad in [
            "",
            "[]",
            r#"{"locked":"yes"}"#,
            r#"{"protected":3}"#,
            r#"{"protected":[{"what":"x"}]}"#,
        ] {
            assert!(GuardState::from_json(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_element_under_the_point_is_the_password_box_and_the_label_means_its_button() {
        let s = seen(&[practice()], false).0;
        // Password entry: window-relative (16,58,448,34) at origin (100,50).
        let e = element_at_after_guard(&state(), &screens(), Point { x: 300.0, y: 125.0 }, async {
            Ok(s.clone())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(e.role, "AXSecureTextField");
        assert_eq!(e.frame, r(116.0, 108.0, 448.0, 34.0));
        // Outside every window: nothing.
        assert!(
            element_at_after_guard(&state(), &screens(), Point { x: 5.0, y: 5.0 }, async {
                Ok(s)
            })
            .await
            .unwrap()
            .is_none()
        );
    }

    #[tokio::test]
    async fn focused_is_the_prompt_then_the_protected_surface_then_the_focused_field() {
        let windows = [practice()];
        let s = seen(&windows, true).0;
        // AT-SPI focus: the recorded page has "Username" focused.
        let e = focused_after_guard(&state(), &screens(), async { Ok(s.clone()) })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (e.role.as_str(), e.name.as_str()),
            ("AXTextField", "Username")
        );
        // A protected surface with focus wins over the page.
        let st = GuardState {
            protected_focus: true,
            protected: vec![ProtectedRect {
                rect: r(1.0, 2.0, 3.0, 4.0),
                what: "card".into(),
            }],
            ..state()
        };
        let e = focused_after_guard(&st, &screens(), async { panic!("read") })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (e.app_bundle.as_str(), e.frame),
            ("org.pikkoos.shell", r(1.0, 2.0, 3.0, 4.0))
        );
        // And the prompt wins over everything.
        let st = GuardState {
            system_prompt: true,
            protected_focus: true,
            ..state()
        };
        let e = focused_after_guard(&st, &screens(), async { panic!("read") })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(e.app_bundle, "org.pikkoos.shell.prompt");
    }

    #[tokio::test]
    async fn focus_in_a_hidden_window_answers_that_window() {
        let k = win(
            3,
            500,
            KEEPASS,
            "KeePassXC",
            r(100.0, 50.0, 480.0, 360.0),
            0,
            1,
        );
        let s = seen(&[k], true).0;
        let e = focused_after_guard(&state(), &screens(), async { Ok(s) })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(e.id, window_id(500, 3));
        assert!(e.secure);
    }

    // ---- One process, two windows: the accessibility bus shows one app ----

    const BROWSER: &str = "org.pikkoos.Browser";
    const BROWSER_PRIVATE: &str = "org.pikkoos.Browser.Private";

    /// One app (pid 300) with an accessibility window per title, in this
    /// order, each `size` big with one button named `<title> button`.
    fn one_process(windows: &[(&str, (f64, f64))]) -> FixtureAtspi {
        let frame = |(title, (w, h)): &(&str, (f64, f64))| {
            serde_json::json!({
                "role": "frame", "name": title,
                "states": ["showing", "visible", "sensitive"],
                "extents": {"x": 0, "y": 0, "width": w, "height": h},
                "children": [{
                    "role": "push button", "name": format!("{title} button"),
                    "states": ["showing", "visible", "sensitive", "enabled"],
                    "extents": {"x": 16, "y": 16, "width": 120, "height": 32},
                    "children": []
                }]
            })
        };
        let json = serde_json::json!({"apps": [{
            "name": "pikko-browser", "pid": 300,
            "root": {
                "role": "application", "name": "pikko-browser", "states": [],
                "extents": null,
                "children": windows.iter().map(frame).collect::<Vec<_>>()
            }
        }]});
        FixtureAtspi::from_json(&json.to_string()).expect("fixture")
    }

    fn read_one_process(fixture: FixtureAtspi, windows: &[CompWindow]) -> Seen {
        let mut tree = AtspiTree::new(fixture, windows.to_vec());
        collect(
            Some(&mut tree),
            windows,
            &NeverShow::default(),
            &screens(),
            &no_scope,
            true,
        )
    }

    fn names(s: &Seen) -> Vec<&str> {
        s.elements.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn a_never_show_window_of_a_read_app_is_never_walked_whatever_its_title() {
        // A private window whose title holds no never-show word, drawn by
        // the same process as an ordinary window: never-show by its app id
        // alone. Its accessibility window must not be walked, under the
        // ordinary window's app or any other.
        let ordinary = win(
            1,
            300,
            BROWSER,
            "Recipes – Plutos Browser",
            r(100.0, 50.0, 480.0, 360.0),
            1,
            1,
        );
        let private = win(
            2,
            300,
            BROWSER_PRIVATE,
            "Recipes",
            r(700.0, 100.0, 400.0, 300.0),
            0,
            0,
        );
        let fixture = one_process(&[
            ("Recipes – Plutos Browser", (480.0, 360.0)),
            ("Recipes", (400.0, 300.0)),
        ]);
        let s = read_one_process(fixture, &[private.clone(), ordinary]);
        assert!(
            names(&s).contains(&"Recipes – Plutos Browser button"),
            "the ordinary window is read: {:?}",
            names(&s)
        );
        assert!(
            !names(&s).contains(&"Recipes button"),
            "the private window's button was read: {:?}",
            s.elements
        );
        assert!(
            s.elements.iter().all(|e| e.window_title != "Recipes"),
            "{:?}",
            s.elements
        );
        let hidden: Vec<&Element> = s
            .elements
            .iter()
            .filter(|e| e.app_bundle == BROWSER_PRIVATE)
            .collect();
        assert_eq!(hidden.len(), 1, "{:?}", s.elements);
        assert_eq!(hidden[0].id, window_id(300, 2));
        assert_eq!(hidden[0].frame, private.rect);
        // Nothing inside the private window's rectangle but that one.
        let inside: Vec<&Element> = s
            .elements
            .iter()
            .filter(|e| inside(&private.rect, &e.frame))
            .collect();
        assert_eq!(inside.len(), 1, "{inside:?}");
    }

    #[test]
    fn an_accessibility_window_no_readable_window_is_drawn_as_is_not_walked() {
        // The app's second accessibility window fits no compositor window
        // of its own: it isn't read.
        let ordinary = win(
            1,
            300,
            BROWSER,
            "Recipes – Plutos Browser",
            r(100.0, 50.0, 480.0, 360.0),
            0,
            1,
        );
        let fixture = one_process(&[
            ("Recipes – Plutos Browser", (480.0, 360.0)),
            ("Elsewhere", (200.0, 100.0)),
        ]);
        let s = read_one_process(fixture, &[ordinary]);
        assert!(names(&s).contains(&"Recipes – Plutos Browser button"));
        assert!(!names(&s).contains(&"Elsewhere button"), "{:?}", s.elements);
    }

    #[test]
    fn element_ids_count_every_accessibility_window_of_the_app() {
        // The ordinary window is the app's second accessibility window: its
        // elements keep their place among all of them, read or not, so an
        // id doesn't change when another window opens or closes.
        let private = win(
            2,
            300,
            BROWSER_PRIVATE,
            "Recipes",
            r(700.0, 100.0, 400.0, 300.0),
            0,
            0,
        );
        let ordinary = win(
            1,
            300,
            BROWSER,
            "Recipes – Plutos Browser",
            r(100.0, 50.0, 480.0, 360.0),
            1,
            1,
        );
        let fixture = one_process(&[
            ("Recipes", (400.0, 300.0)),
            ("Recipes – Plutos Browser", (480.0, 360.0)),
        ]);
        let s = read_one_process(fixture, &[private, ordinary]);
        let button = s
            .elements
            .iter()
            .find(|e| e.name == "Recipes – Plutos Browser button")
            .expect("the ordinary window's button");
        assert_eq!(button.id, element_id(300, &[1, 0]));
    }

    #[test]
    fn two_windows_drawn_as_one_accessibility_window_are_both_hidden_whole() {
        // Two windows of the app at the same place, one accessibility
        // window that fits both: it can't be told which it is, so neither
        // is read.
        let a = win(
            1,
            300,
            BROWSER,
            "Recipes – Plutos Browser",
            r(100.0, 50.0, 480.0, 360.0),
            0,
            1,
        );
        let b = win(
            2,
            300,
            BROWSER,
            "Recipes – Plutos Browser",
            r(100.0, 50.0, 480.0, 360.0),
            1,
            0,
        );
        let fixture = one_process(&[("Recipes – Plutos Browser", (480.0, 360.0))]);
        let s = read_one_process(fixture, &[a, b]);
        assert!(
            !names(&s).contains(&"Recipes – Plutos Browser button"),
            "{:?}",
            s.elements
        );
        for id in [window_id(300, 1), window_id(300, 2)] {
            assert!(s.elements.iter().any(|e| e.id == id && e.secure), "{id:?}");
        }
    }
}
