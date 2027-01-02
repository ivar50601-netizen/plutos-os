//! Everything the helper decides without touching the screen. It is kept
//! apart from the macOS calls so it is tested on every system.

use pikko_agent::computer::rules::ALLOWED_KEYS;
use pikko_agent::computer::{
    Dir, Element, ElementId, HelperError, HelperEvent, NeverShow, Permission, Point, Rect,
    must_hide,
};

/// Elements beyond the must-hide ones (R8: those are never capped).
pub const OUTLINE_CAP: usize = 400;
/// The longest element name passed on.
pub const NAME_CAP: usize = 200;

// ---- Permissions -----------------------------------------------------------

/// Which privacy permissions this process holds right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub input_monitoring: bool,
}

/// The helper's operations, grouped by what they need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Screens,
    Capture,
    ReadElements,
    Input,
    OpenApp,
    UserActivity,
    Bar,
    Events,
    OpenSettings,
}

/// The permissions `op` needs, in the order they are checked.
pub fn needs(op: Op) -> &'static [Permission] {
    match op {
        Op::Capture => &[Permission::ScreenRecording],
        Op::ReadElements | Op::Input => &[Permission::Accessibility],
        Op::Screens | Op::OpenApp | Op::UserActivity | Op::Bar | Op::Events | Op::OpenSettings => {
            &[]
        }
    }
}

impl PermissionStatus {
    pub fn has(&self, p: Permission) -> bool {
        match p {
            Permission::Accessibility => self.accessibility,
            Permission::ScreenRecording => self.screen_recording,
            Permission::InputMonitoring => self.input_monitoring,
            // Pikko's own switch is not an OS permission; the agent checks it.
            Permission::PikkoScreenAccess => true,
        }
    }

    /// `PermissionMissing` for the first permission `op` needs that is off.
    pub fn check(&self, op: Op) -> Result<(), HelperError> {
        match needs(op).iter().find(|p| !self.has(**p)) {
            Some(which) => Err(HelperError::PermissionMissing { which: *which }),
            None => Ok(()),
        }
    }
}

fn pane(p: Permission) -> &'static str {
    match p {
        Permission::Accessibility => "Accessibility",
        Permission::ScreenRecording => {
            "Screen & System Audio Recording (called Screen Recording on older Macs)"
        }
        Permission::InputMonitoring => "Input Monitoring",
        Permission::PikkoScreenAccess => "Pikko screen access",
    }
}

fn label(p: Permission) -> &'static str {
    match p {
        Permission::Accessibility => "Accessibility",
        Permission::ScreenRecording => "Screen Recording",
        Permission::InputMonitoring => "Input Monitoring",
        Permission::PikkoScreenAccess => "Pikko screen access",
    }
}

/// The self-test's permission section: each permission granted or missing,
/// with the exact steps to switch on a missing one.
pub fn permission_report(status: &PermissionStatus) -> String {
    let mut out = String::from("Permissions:\n");
    for p in [Permission::ScreenRecording, Permission::Accessibility] {
        if status.has(p) {
            out.push_str(&format!("  {}: granted\n", label(p)));
        } else {
            out.push_str(&format!(
                "  {}: missing\n    To switch it on: open System Settings, choose Privacy & Security, \
                 then {}, and turn on agentd (the Plutos service).\n",
                label(p),
                pane(p),
            ));
        }
    }
    let im = Permission::InputMonitoring;
    let im_state = if status.has(im) {
        "granted"
    } else {
        "missing (not needed yet)"
    };
    out.push_str(&format!("  {}: {im_state}\n", label(im)));
    out.push_str(
        "  You ran this check by hand, so macOS answered for the terminal app you ran it from. \
         When Plutos runs normally, agentd (the Plutos service) starts the screen helper and needs \
         Screen Recording and Accessibility switched on for itself.\n",
    );
    out
}

// ---- Keys ------------------------------------------------------------------

/// One key press: a macOS virtual key code plus held modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyStroke {
    pub keycode: u16,
    pub command: bool,
    pub shift: bool,
}

/// `kCGEventFlagMaskCommand` and `kCGEventFlagMaskShift`.
pub const FLAG_COMMAND: u64 = 0x0010_0000;
pub const FLAG_SHIFT: u64 = 0x0002_0000;

impl KeyStroke {
    /// The CGEvent flags to set on both the down and the up event.
    pub fn flags(&self) -> u64 {
        let mut f = 0;
        if self.command {
            f |= FLAG_COMMAND;
        }
        if self.shift {
            f |= FLAG_SHIFT;
        }
        f
    }
}

/// The key press for an allowed combo. Anything off the allow-list is None.
pub fn key_stroke(combo: &str) -> Option<KeyStroke> {
    if !ALLOWED_KEYS.contains(&combo) {
        return None;
    }
    let (command, shift, key) = match combo.split_once('+') {
        Some(("cmd", k)) => (true, false, k),
        Some(("shift", k)) => (false, true, k),
        Some(_) => return None,
        None => (false, false, combo),
    };
    // US-layout virtual key codes (Events.h, kVK_*).
    let keycode = match key {
        "enter" => 0x24,     // kVK_Return
        "tab" => 0x30,       // kVK_Tab
        "escape" => 0x35,    // kVK_Escape
        "up" => 0x7E,        // kVK_UpArrow
        "down" => 0x7D,      // kVK_DownArrow
        "left" => 0x7B,      // kVK_LeftArrow
        "right" => 0x7C,     // kVK_RightArrow
        "space" => 0x31,     // kVK_Space
        "backspace" => 0x33, // kVK_Delete (the key above Return)
        "delete" => 0x75,    // kVK_ForwardDelete
        "home" => 0x73,      // kVK_Home
        "end" => 0x77,       // kVK_End
        "pageup" => 0x74,    // kVK_PageUp
        "pagedown" => 0x79,  // kVK_PageDown
        "a" => 0x00,         // kVK_ANSI_A
        "c" => 0x08,         // kVK_ANSI_C
        "f" => 0x03,         // kVK_ANSI_F
        "t" => 0x11,         // kVK_ANSI_T
        "v" => 0x09,         // kVK_ANSI_V
        "w" => 0x0D,         // kVK_ANSI_W
        "z" => 0x06,         // kVK_ANSI_Z
        _ => return None,
    };
    Some(KeyStroke {
        keycode,
        command,
        shift,
    })
}

// ---- Geometry --------------------------------------------------------------

/// How one display maps onto a captured image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureFrame {
    /// The display's top-left corner in global points.
    pub origin: Point,
    /// Pixels per point.
    pub scale: f64,
    pub width_px: usize,
    pub height_px: usize,
}

impl CaptureFrame {
    /// The frame for a display `bounds` (points) that is `pixel_width` pixels
    /// wide. None if the numbers can't describe a real display.
    pub fn for_display(bounds: Rect, pixel_width: usize) -> Option<Self> {
        let finite = [bounds.x, bounds.y, bounds.width, bounds.height]
            .iter()
            .all(|v| v.is_finite());
        if !finite || bounds.width <= 0.0 || bounds.height <= 0.0 || pixel_width == 0 {
            return None;
        }
        let scale = pixel_width as f64 / bounds.width;
        let height_px = (bounds.height * scale).round();
        if height_px < 1.0 {
            return None;
        }
        Some(Self {
            origin: Point {
                x: bounds.x,
                y: bounds.y,
            },
            scale,
            width_px: pixel_width,
            height_px: height_px as usize,
        })
    }

    /// Where point `p` lands in the image: `(p - origin) * scale`, the
    /// mapping redaction uses. Tests check the frame against it.
    #[cfg(test)]
    pub fn to_pixel(self, p: Point) -> (f64, f64) {
        (
            (p.x - self.origin.x) * self.scale,
            (p.y - self.origin.y) * self.scale,
        )
    }

    /// The point a pixel shows.
    #[cfg(test)]
    pub fn to_point(self, x: f64, y: f64) -> Point {
        Point {
            x: x / self.scale + self.origin.x,
            y: y / self.scale + self.origin.y,
        }
    }
}

pub fn centre(r: &Rect) -> Point {
    Point {
        x: r.x + r.width / 2.0,
        y: r.y + r.height / 2.0,
    }
}

/// True if `p` is on one of `screens`. Points elsewhere are refused, never
/// moved onto a screen.
pub fn on_a_screen(p: Point, screens: &[Rect]) -> bool {
    screens.iter().any(|s| s.contains(p))
}

// ---- Elements --------------------------------------------------------------

/// An id that names the element by its owner's process and its position in
/// the accessibility tree (child indexes from the app down), so the same
/// element gets the same id from `elements`, `element_at` and `focused`
/// while the screen stays the same.
pub fn element_id(pid: i32, path: &[usize]) -> ElementId {
    let path: Vec<String> = path.iter().map(usize::to_string).collect();
    ElementId(format!("{pid}:{}", path.join(".")))
}

/// True for an element id the helper makes today: `<pid>:<path>` and
/// `<pid>:w<number>` (`element_id`, `window_id`), and the shell's own
/// (`shell:…`). Anything else may be a PAP ref (`#45`, a key); no `[key]`
/// ref ever has this shape (`pap_tree::is_element_id`).
pub fn is_element_id(id: &str) -> bool {
    pap_tree::is_element_id(id)
}

/// The process and tree path back out of an id made by `element_id`. Tests
/// use it to show no two elements share an id.
#[cfg(test)]
pub fn parse_element_id(id: &ElementId) -> Option<(i32, Vec<usize>)> {
    let (pid, path) = id.0.split_once(':')?;
    let pid = pid.parse().ok()?;
    if path.is_empty() {
        return Some((pid, Vec::new()));
    }
    let path = path
        .split('.')
        .map(|i| i.parse().ok())
        .collect::<Option<Vec<usize>>>()?;
    Some((pid, path))
}

/// The id for a whole window known only from the window list.
pub fn window_id(pid: i32, window_number: u32) -> ElementId {
    ElementId(format!("{pid}:w{window_number}"))
}

pub fn is_secure(role: &str, subrole: &str) -> bool {
    role == "AXSecureTextField" || subrole == "AXSecureTextField"
}

/// The accessibility text an element offers.
#[derive(Debug, Clone, Default)]
pub struct NameParts<'a> {
    pub role: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub value: &'a str,
    pub placeholder: &'a str,
    pub secure: bool,
}

/// The element's name: its title, else its description, else (for plain
/// text only) its text, else its placeholder. One line, at most 200 chars.
/// A password box's contents are never used.
pub fn element_name(p: &NameParts) -> String {
    let text = if p.role == "AXStaticText" && !p.secure {
        p.value
    } else {
        ""
    };
    let chosen = [p.title, p.description, text, p.placeholder]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .unwrap_or("");
    // Control characters are spaces, and a run of whitespace is one space.
    let one_line = chosen
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // The cut can land just after a space.
    one_line
        .chars()
        .take(NAME_CAP)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Roles a person clicks or types into.
const INTERACTIVE: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXComboBox",
    "AXDisclosureTriangle",
    "AXIncrementor",
    "AXLink",
    "AXMenuBarItem",
    "AXMenuButton",
    "AXMenuItem",
    "AXPopUpButton",
    "AXRadioButton",
    "AXSearchField",
    "AXSecureTextField",
    "AXSlider",
    "AXTextArea",
    "AXTextField",
];

/// Which element a hit-test means. `chain` holds roles from the element under
/// the point (index 0) up through its parents. The nearest clickable one
/// wins, so a label inside a button means the button; with none, the element
/// under the point itself. The search stops at the window.
pub fn hit_target(chain: &[&str]) -> usize {
    for (i, role) in chain.iter().enumerate() {
        if INTERACTIVE.contains(role) {
            return i;
        }
        if *role == "AXWindow" {
            break;
        }
    }
    0
}

/// Whether an element goes in the list: things a person clicks or types
/// into, windows, and named text or pictures. Layout boxes don't.
pub fn worth_listing(role: &str, name: &str) -> bool {
    INTERACTIVE.contains(&role)
        || role == "AXWindow"
        || (NAMED_ONLY.contains(&role) && !name.trim().is_empty())
}

/// Roles listed only when they have a name.
const NAMED_ONLY: &[&str] = &["AXCell", "AXHeading", "AXImage", "AXStaticText", "AXTab"];

/// True if `frame` overlaps any screen. A frame with no size is treated as
/// overlapping, because some apps give containers no size.
pub fn intersects_a_screen(frame: &Rect, screens: &[Rect]) -> bool {
    let known = [frame.x, frame.y, frame.width, frame.height]
        .iter()
        .all(|v| v.is_finite());
    if !known || frame.width <= 0.0 || frame.height <= 0.0 {
        return true;
    }
    screens.iter().any(|s| {
        frame.x < s.x + s.width
            && s.x < frame.x + frame.width
            && frame.y < s.y + s.height
            && s.y < frame.y + frame.height
    })
}

/// True if `frame` has a real size and overlaps a screen: something a
/// person could see and click. Items of closed menus fail this.
pub fn visible(frame: &Rect, screens: &[Rect]) -> bool {
    let sized = [frame.x, frame.y, frame.width, frame.height]
        .iter()
        .all(|v| v.is_finite())
        && frame.width > 0.0
        && frame.height > 0.0;
    sized && intersects_a_screen(frame, screens)
}

/// R8: every element that must be hidden comes first and is never cut;
/// then the rest, at most `cap` of them, in their original order.
///
/// N1: the window default buttons, known or unreadable, come right after
/// the must-hide ones and are never cut either: Enter presses them, so the
/// session has to see every one before it judges Enter or Space. They are
/// found here, before the cap, not among the first `cap` of the rest.
pub fn order_for_redaction(all: Vec<Element>, never_show: &NeverShow, cap: usize) -> Vec<Element> {
    let (mut out, rest): (Vec<Element>, Vec<Element>) =
        all.into_iter().partition(|e| must_hide(e, never_show));
    let (defaults, rest): (Vec<Element>, Vec<Element>) = rest
        .into_iter()
        .partition(|e| e.default_button || e.default_button_unknown);
    out.extend(defaults);
    out.extend(rest.into_iter().take(cap));
    out
}

// ---- Hidden targets (M3) ---------------------------------------------------

const NOT_ALLOWED: &str = "I'm not allowed to use that app or window.";

/// What stands for "the window with this title" when only a title is known.
pub fn window_named(title: &str) -> Element {
    Element {
        id: ElementId(String::new()),
        role: "AXWindow".into(),
        name: String::new(),
        frame: Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        },
        secure: false,
        enabled: true,
        app_bundle: String::new(),
        window_title: title.to_string(),
        default_button: false,
        default_button_unknown: false,
    }
}

/// M3, defence in depth: the helper itself refuses a picture of a never-show
/// window or a click by id on anything that must be hidden, whatever the
/// daemon's rules said. Every backend calls this before it captures a window
/// or acts on an element by id.
pub fn refuse_hidden_target(e: &Element, never_show: &NeverShow) -> Option<HelperError> {
    must_hide(e, never_show).then(|| HelperError::Failed(NOT_ALLOWED.into()))
}

/// Keys never go to a window that is never shown: one whose own app id is
/// on the list (Plutos Browser's private windows and its saved-password
/// fill window among them), or whose title has one of the list's words. Judged with
/// the window that has the keyboard as the keys are sent, so a window that
/// took the keyboard after the action was judged takes none (ADR-0037).
pub fn refuse_keys_to(app_id: &str, title: &str, never_show: &NeverShow) -> Option<HelperError> {
    let title_lower = title.to_lowercase();
    let hidden = never_show
        .bundle_ids
        .iter()
        .any(|b| b.eq_ignore_ascii_case(app_id))
        || never_show
            .title_words
            .iter()
            .any(|w| !w.is_empty() && title_lower.contains(&w.to_lowercase()));
    hidden.then(|| HelperError::Failed(NOT_ALLOWED.into()))
}

// ---- Input -----------------------------------------------------------------

/// Lines to scroll: (vertical, horizontal). Positive is up / left.
pub fn scroll_lines(dir: Dir, amount: u8) -> (i32, i32) {
    let n = i32::from(amount.clamp(1, 10)) * 3;
    match dir {
        Dir::Up => (n, 0),
        Dir::Down => (-n, 0),
        Dir::Left => (0, n),
        Dir::Right => (0, -n),
    }
}

/// The text as UTF-16 chunks small enough for one key event each, never
/// splitting a character. Control characters (Enter, Tab and the like) are
/// refused: those are separate key presses, judged on their own.
pub fn type_chunks(text: &str) -> Result<Vec<Vec<u16>>, HelperError> {
    if text.chars().nth(MAX_TYPED_CHARS).is_some() {
        return Err(HelperError::Failed(TOO_MUCH_TO_TYPE.into()));
    }
    if text.chars().any(char::is_control) {
        return Err(HelperError::Failed(
            "I can only type plain text. Enter, Tab and other keys are pressed as their own step."
                .into(),
        ));
    }
    let mut chunks = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    for c in text.chars() {
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        if current.len() + units.len() > MAX_CHUNK {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(units);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    Ok(chunks)
}

/// The most characters one `Type` action may carry.
pub use pikko_agent::computer::helper_protocol::{MAX_TYPED_CHARS, TOO_MUCH_TO_TYPE};

/// UTF-16 units per key event; macOS ignores more than 20.
const MAX_CHUNK: usize = 20;

/// The points a drag passes through after pressing at `from`, ending at `to`.
pub fn drag_path(from: Point, to: Point, steps: usize) -> Vec<Point> {
    let steps = steps.max(1);
    (1..=steps)
        .map(|i| {
            let t = i as f64 / steps as f64;
            Point {
                x: from.x + (to.x - from.x) * t,
                y: from.y + (to.y - from.y) * t,
            }
        })
        .collect()
}

/// True if hardware input happened within the last `window_secs`, given the
/// seconds since the last hardware event. An unreadable answer counts as
/// active, which pauses rather than acts.
pub fn was_active(idle_secs: f64, window_secs: f64) -> bool {
    if !idle_secs.is_finite() || idle_secs < 0.0 {
        return true;
    }
    idle_secs < window_secs
}

/// An app name `open -a` may be given: a plain name, not a path or option.
pub fn app_name_ok(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n.chars().count() <= 100
        && !n.starts_with(['-', '.'])
        && !n.chars().any(|c| c == '/' || c.is_control())
}

/// The answer to an action that Stop prevented or cut short (M1).
pub const STOPPED: &str = pikko_agent::computer::helper::INPUT_CUT_SHORT;

/// Posts `groups` in order through `post`, checking `stop` before each one.
/// Each group leaves no key or button down, so stopping between groups is
/// safe. Anything short of all groups is `Failed("Stopped.")`, so the step
/// log never records an action that didn't fully happen.
pub fn post_until_stopped<G>(
    groups: &[G],
    stop: &dyn Fn() -> bool,
    post: &mut dyn FnMut(&G),
) -> Result<(), HelperError> {
    for g in groups {
        if stop() {
            return Err(HelperError::Failed(STOPPED.into()));
        }
        post(g);
    }
    Ok(())
}

// ---- Accessibility answers --------------------------------------------------

/// What one attribute read gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Got {
    Value,
    /// The element doesn't have it.
    Absent,
    /// The read itself failed: timeout, invalid element, app busy.
    Failed,
}

/// N3: only "unsupported" (-25205) and "no value" (-25212) mean the element
/// lacks the attribute; every other AX error is a failed read.
pub fn got_from_error(code: i32) -> Got {
    const UNSUPPORTED: i32 = -25205;
    const NO_VALUE: i32 = -25212;
    if code == UNSUPPORTED || code == NO_VALUE {
        Got::Absent
    } else {
        Got::Failed
    }
}

/// The frame's state from AXFrame, or AXPosition plus AXSize when AXFrame
/// is absent.
pub fn frame_state(frame: Got, position: Got, size: Got) -> Got {
    match frame {
        Got::Value | Got::Failed => frame,
        Got::Absent => match (position, size) {
            (Got::Failed, _) | (_, Got::Failed) => Got::Failed,
            (Got::Value, Got::Value) => Got::Value,
            _ => Got::Absent,
        },
    }
}

/// A node counts as read only if it has a role and none of the attributes
/// the safety rules rely on (subrole for web password boxes, children,
/// frame, and a window's title for the never-show title rule) failed.
pub fn node_answered(
    role_name: &str,
    role: Got,
    subrole: Got,
    children: Got,
    frame: Got,
    title: Got,
) -> bool {
    let title_ok = role_name != "AXWindow" || window_title_known(title);
    role == Got::Value && title_ok && [subrole, children, frame].iter().all(|g| *g != Got::Failed)
}

/// Whether a window's title read can be trusted for the never-show rule (I2).
pub fn window_title_known(title: Got) -> bool {
    title != Got::Failed
}

// ---- Settings --------------------------------------------------------------

/// The never-show list from the result of reading never-show.toml: missing
/// file means the built-in list; anything unreadable or malformed is an error,
/// because guessing could show a hidden app.
pub fn never_show_from(read: std::io::Result<String>) -> Result<NeverShow, String> {
    match read {
        Ok(text) => NeverShow::from_toml(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(NeverShow::default()),
        Err(_) => Err("I couldn't read the never-show list.".into()),
    }
}

// ---- Events ----------------------------------------------------------------

/// Stop, pause and resume presses waiting for the daemon.
///
/// A Stop also raises a flag that a running action checks between key and
/// mouse pairs, so nothing more is sent after Stop. The flag clears only when
/// the daemon has collected the events, so it can't be lost in between.
#[derive(Debug, Default)]
pub struct EventQueue {
    events: Vec<HelperEvent>,
    stop: bool,
}

impl EventQueue {
    // The session bar and Esc-Esc monitor (Task 6) push here.
    #[allow(dead_code)]
    pub fn push(&mut self, e: HelperEvent) {
        if e == HelperEvent::Stop {
            self.stop = true;
        }
        self.events.push(e);
    }

    pub fn drain(&mut self) -> Vec<HelperEvent> {
        self.stop = false;
        std::mem::take(&mut self.events)
    }

    pub fn stop_pending(&self) -> bool {
        self.stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_on() -> PermissionStatus {
        PermissionStatus {
            accessibility: true,
            screen_recording: true,
            input_monitoring: true,
        }
    }

    #[test]
    fn each_operation_asks_only_for_what_it_uses() {
        assert_eq!(needs(Op::Capture), &[Permission::ScreenRecording]);
        assert_eq!(needs(Op::ReadElements), &[Permission::Accessibility]);
        assert_eq!(needs(Op::Input), &[Permission::Accessibility]);
        for op in [
            Op::Screens,
            Op::OpenApp,
            Op::UserActivity,
            Op::Bar,
            Op::Events,
            Op::OpenSettings,
        ] {
            assert!(needs(op).is_empty(), "{op:?} needs no permission");
        }
    }

    #[test]
    fn a_missing_permission_maps_to_permission_missing() {
        let s = all_on();
        for op in [Op::Capture, Op::ReadElements, Op::Input, Op::Screens] {
            assert_eq!(s.check(op), Ok(()));
        }
        let no_screen = PermissionStatus {
            screen_recording: false,
            ..all_on()
        };
        assert_eq!(
            no_screen.check(Op::Capture),
            Err(HelperError::PermissionMissing {
                which: Permission::ScreenRecording
            })
        );
        assert_eq!(no_screen.check(Op::ReadElements), Ok(()));
        let no_ax = PermissionStatus {
            accessibility: false,
            ..all_on()
        };
        assert_eq!(
            no_ax.check(Op::Input),
            Err(HelperError::PermissionMissing {
                which: Permission::Accessibility
            })
        );
        assert_eq!(
            no_ax.check(Op::ReadElements),
            Err(HelperError::PermissionMissing {
                which: Permission::Accessibility
            })
        );
        assert_eq!(no_ax.check(Op::Capture), Ok(()));
        // Input Monitoring is not used by anything yet, so its absence blocks nothing.
        let no_im = PermissionStatus {
            input_monitoring: false,
            ..all_on()
        };
        for op in [Op::Capture, Op::ReadElements, Op::Input, Op::UserActivity] {
            assert_eq!(no_im.check(op), Ok(()));
        }
        assert!(!no_im.has(Permission::InputMonitoring));
        assert!(no_im.has(Permission::Accessibility));
    }

    #[test]
    fn the_report_says_granted_or_missing_with_exact_steps() {
        let none = PermissionStatus {
            accessibility: false,
            screen_recording: false,
            input_monitoring: false,
        };
        let r = permission_report(&none);
        assert!(r.contains("Screen Recording: missing"), "{r}");
        assert!(r.contains("Accessibility: missing"), "{r}");
        assert!(
            r.contains("Input Monitoring: missing (not needed yet)"),
            "{r}"
        );
        assert!(
            r.contains(
                "open System Settings, choose Privacy & Security, then Accessibility, and turn on \
                 agentd (the Plutos service)"
            ),
            "{r}"
        );
        assert!(r.contains("then Screen & System Audio Recording"), "{r}");

        let r = permission_report(&all_on());
        assert!(r.contains("Screen Recording: granted"), "{r}");
        assert!(r.contains("Accessibility: granted"), "{r}");
        assert!(r.contains("Input Monitoring: granted"), "{r}");
        assert!(
            !r.contains("To switch it on"),
            "no steps when nothing is missing: {r}"
        );
        // Run by hand, the answer is the terminal's: always say so, and who needs the switches.
        for r in [permission_report(&none), permission_report(&all_on())] {
            assert!(r.contains("terminal app you ran it from"), "{r}");
            assert!(r.contains("agentd (the Plutos service)"), "{r}");
        }
    }

    #[test]
    fn every_allowed_combo_has_a_key_and_nothing_else_does() {
        let mut seen = std::collections::HashSet::new();
        for combo in ALLOWED_KEYS {
            let k = key_stroke(combo).unwrap_or_else(|| panic!("{combo} has no key"));
            assert!(seen.insert(k), "{combo} shares a key with another combo");
        }
        let want: &[(&str, u16, bool, bool)] = &[
            ("enter", 0x24, false, false),
            ("tab", 0x30, false, false),
            ("shift+tab", 0x30, false, true),
            ("escape", 0x35, false, false),
            ("up", 0x7E, false, false),
            ("down", 0x7D, false, false),
            ("left", 0x7B, false, false),
            ("right", 0x7C, false, false),
            ("space", 0x31, false, false),
            ("backspace", 0x33, false, false),
            ("delete", 0x75, false, false),
            ("cmd+c", 0x08, true, false),
            ("cmd+v", 0x09, true, false),
            ("cmd+a", 0x00, true, false),
            ("cmd+f", 0x03, true, false),
            ("cmd+t", 0x11, true, false),
            ("cmd+w", 0x0D, true, false),
            ("cmd+z", 0x06, true, false),
            ("home", 0x73, false, false),
            ("end", 0x77, false, false),
            ("pageup", 0x74, false, false),
            ("pagedown", 0x79, false, false),
        ];
        assert_eq!(want.len(), ALLOWED_KEYS.len());
        for (combo, keycode, command, shift) in want {
            assert_eq!(
                key_stroke(combo),
                Some(KeyStroke {
                    keycode: *keycode,
                    command: *command,
                    shift: *shift
                }),
                "{combo}"
            );
        }
        for off_list in [
            "cmd+q",
            "cmd+shift+z",
            "ctrl+c",
            "f1",
            "",
            "Enter ",
            "cmd+",
            "return",
            "a",
        ] {
            assert_eq!(key_stroke(off_list), None, "{off_list:?}");
        }
    }

    #[test]
    fn key_flags_hold_only_the_named_modifiers() {
        assert_eq!(key_stroke("enter").unwrap().flags(), 0);
        assert_eq!(key_stroke("cmd+c").unwrap().flags(), FLAG_COMMAND);
        assert_eq!(key_stroke("shift+tab").unwrap().flags(), FLAG_SHIFT);
    }

    #[test]
    fn points_and_pixels_convert_both_ways() {
        // A 2x display to the left of the main one.
        let f = CaptureFrame::for_display(
            Rect {
                x: -1440.0,
                y: 0.0,
                width: 1440.0,
                height: 900.0,
            },
            2880,
        )
        .unwrap();
        assert_eq!(f.origin, Point { x: -1440.0, y: 0.0 });
        assert_eq!(f.scale, 2.0);
        assert_eq!((f.width_px, f.height_px), (2880, 1800));
        assert_eq!(f.to_pixel(Point { x: -1440.0, y: 0.0 }), (0.0, 0.0));
        assert_eq!(f.to_pixel(Point { x: 0.0, y: 900.0 }), (2880.0, 1800.0));
        assert_eq!(
            f.to_pixel(Point {
                x: -1000.5,
                y: 10.25
            }),
            (879.0, 20.5)
        );
        assert_eq!(
            f.to_point(879.0, 20.5),
            Point {
                x: -1000.5,
                y: 10.25
            }
        );
        // A 1x display.
        let one = CaptureFrame::for_display(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
            },
            1920,
        )
        .unwrap();
        assert_eq!((one.scale, one.width_px, one.height_px), (1.0, 1920, 1080));
        // A scaled mode where pixels don't divide evenly.
        let odd = CaptureFrame::for_display(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1512.0,
                height: 982.0,
            },
            3024,
        )
        .unwrap();
        assert_eq!((odd.width_px, odd.height_px), (3024, 1964));
        // Nonsense never becomes a capture size.
        assert!(
            CaptureFrame::for_display(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 900.0
                },
                2880
            )
            .is_none()
        );
        assert!(
            CaptureFrame::for_display(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1440.0,
                    height: 900.0
                },
                0
            )
            .is_none()
        );
        assert!(
            CaptureFrame::for_display(
                Rect {
                    x: f64::NAN,
                    y: 0.0,
                    width: 1440.0,
                    height: 900.0
                },
                2880
            )
            .is_none()
        );
    }

    #[test]
    fn centres_and_screens() {
        assert_eq!(
            centre(&Rect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 41.0
            }),
            Point { x: 25.0, y: 40.5 }
        );
        let screens = [
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1512.0,
                height: 982.0,
            },
            Rect {
                x: -1440.0,
                y: 0.0,
                width: 1440.0,
                height: 900.0,
            },
        ];
        assert!(on_a_screen(Point { x: 0.0, y: 0.0 }, &screens));
        assert!(on_a_screen(Point { x: -1.0, y: 899.0 }, &screens));
        assert!(
            !on_a_screen(Point { x: -1.0, y: 950.0 }, &screens),
            "below the smaller screen"
        );
        assert!(
            !on_a_screen(Point { x: 1512.0, y: 10.0 }, &screens),
            "just off the right edge"
        );
        assert!(!on_a_screen(
            Point {
                x: f64::NAN,
                y: 10.0
            },
            &screens
        ));
        assert!(!on_a_screen(Point { x: 1.0, y: 1.0 }, &[]));
    }

    #[test]
    fn element_ids_are_stable_and_reversible() {
        let id = element_id(812, &[0, 3, 2]);
        assert_eq!(id, ElementId("812:0.3.2".into()));
        assert_eq!(element_id(812, &[0, 3, 2]), id, "same element, same id");
        assert_ne!(element_id(812, &[0, 3, 12]), id);
        assert_ne!(element_id(812, &[0, 32]), id);
        assert_ne!(element_id(813, &[0, 3, 2]), id);
        assert_eq!(element_id(5, &[]), ElementId("5:".into()));
        for (pid, path) in [(812, vec![0, 3, 2]), (1, vec![]), (99999, vec![10, 0, 400])] {
            assert_eq!(parse_element_id(&element_id(pid, &path)), Some((pid, path)));
        }
        for bad in [
            "", "812", "x:0", "812:0..1", "812:a", "812:-1", ":0", "812:w7",
        ] {
            assert_eq!(parse_element_id(&ElementId(bad.into())), None, "{bad:?}");
        }
        // Window-list ids never look like tree paths.
        assert_eq!(window_id(812, 7), ElementId("812:w7".into()));
        assert_eq!(parse_element_id(&window_id(812, 7)), None);
    }

    #[test]
    fn secure_fields_by_role_or_subrole() {
        assert!(is_secure("AXSecureTextField", ""));
        assert!(
            is_secure("AXTextField", "AXSecureTextField"),
            "web password inputs"
        );
        assert!(!is_secure("AXTextField", ""));
        assert!(!is_secure("AXStaticText", "AXSearchField"));
    }

    #[test]
    fn names_prefer_title_then_description_then_text() {
        let base = NameParts {
            role: "AXButton",
            ..Default::default()
        };
        assert_eq!(
            element_name(&NameParts {
                title: "OK",
                description: "confirm",
                ..base.clone()
            }),
            "OK"
        );
        assert_eq!(
            element_name(&NameParts {
                title: "  ",
                description: "Close",
                ..base.clone()
            }),
            "Close"
        );
        // A button's value is not its name; static text's value is.
        assert_eq!(
            element_name(&NameParts {
                value: "1",
                ..base.clone()
            }),
            ""
        );
        let text = NameParts {
            role: "AXStaticText",
            value: "Downloads",
            ..Default::default()
        };
        assert_eq!(element_name(&text), "Downloads");
        let field = NameParts {
            role: "AXTextField",
            placeholder: "Search",
            value: "typed",
            ..Default::default()
        };
        assert_eq!(element_name(&field), "Search");
        // Never a password box's contents, even if one leaks a value.
        let pw = NameParts {
            role: "AXStaticText",
            value: "hunter2",
            placeholder: "Password",
            secure: true,
            ..Default::default()
        };
        assert_eq!(element_name(&pw), "Password");
        // One line, capped.
        let multi = NameParts {
            title: "Send\nnow\tplease",
            ..base.clone()
        };
        assert_eq!(element_name(&multi), "Send now please");
        let long = "é".repeat(500);
        let capped = element_name(&NameParts {
            title: &long,
            ..base
        });
        assert_eq!(capped.chars().count(), NAME_CAP);
    }

    #[test]
    fn a_name_has_single_spaces_and_no_space_at_either_end() {
        let name = |title: &str| {
            element_name(&NameParts {
                role: "AXButton",
                title,
                ..Default::default()
            })
        };
        // A line break inside a name is one space, not two.
        assert_eq!(name("Save\r\nAll"), "Save All");
        assert_eq!(name("a  b   c"), "a b c");
        assert_eq!(name("a \t\n b"), "a b");
        assert_eq!(name("  padded \r\n"), "padded");
        // A cut that lands on a space leaves no space behind.
        let word = "x".repeat(NAME_CAP - 1);
        assert_eq!(name(&format!("{word} tail")), word);
        let cut = name(&format!("{word}  \r\n tail"));
        assert_eq!(cut, word);
        assert!(!cut.ends_with(' '));
        // A cut that doesn't land on a space keeps the word's start.
        let long = format!("{} {}", "y".repeat(NAME_CAP - 3), "z".repeat(10));
        assert_eq!(name(&long), format!("{} zz", "y".repeat(NAME_CAP - 3)));
        assert_eq!(name(&long).chars().count(), NAME_CAP);
    }

    #[test]
    fn a_hit_on_a_label_means_its_button() {
        assert_eq!(
            hit_target(&["AXStaticText", "AXButton", "AXGroup", "AXWindow"]),
            1
        );
        assert_eq!(hit_target(&["AXButton", "AXGroup", "AXWindow"]), 0);
        assert_eq!(
            hit_target(&["AXStaticText", "AXGroup", "AXWindow", "AXApplication"]),
            0
        );
        assert_eq!(
            hit_target(&["AXImage", "AXLink", "AXButton"]),
            1,
            "nearest wins"
        );
        // A field typed into through an inner part is still the field.
        assert_eq!(hit_target(&["AXGroup", "AXTextField", "AXWebArea"]), 1);
        assert_eq!(hit_target(&["AXGroup", "AXTextField"]), 1);
        // The search never leaves the window.
        assert_eq!(hit_target(&["AXStaticText", "AXWindow", "AXButton"]), 0);
        assert_eq!(hit_target(&[]), 0);
    }

    #[test]
    fn only_useful_elements_are_listed() {
        for role in [
            "AXButton",
            "AXTextField",
            "AXSecureTextField",
            "AXLink",
            "AXWindow",
            "AXMenuItem",
        ] {
            assert!(worth_listing(role, ""), "{role}");
        }
        for role in ["AXStaticText", "AXImage", "AXHeading", "AXCell"] {
            assert!(worth_listing(role, "Downloads"), "{role} with a name");
            assert!(!worth_listing(role, " "), "{role} without a name");
        }
        for role in [
            "AXGroup",
            "AXScrollArea",
            "AXSplitGroup",
            "AXLayoutArea",
            "AXUnknown",
        ] {
            assert!(!worth_listing(role, "anything"), "{role}");
        }
    }

    #[test]
    fn off_screen_frames_are_spotted() {
        let screens = [Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        }];
        let r = |x, y, w, h| Rect {
            x,
            y,
            width: w,
            height: h,
        };
        assert!(intersects_a_screen(&r(10.0, 10.0, 5.0, 5.0), &screens));
        assert!(
            intersects_a_screen(&r(-10.0, -10.0, 15.0, 15.0), &screens),
            "partly on screen"
        );
        assert!(
            !intersects_a_screen(&r(100.0, 0.0, 50.0, 50.0), &screens),
            "touching the edge only"
        );
        assert!(!intersects_a_screen(&r(0.0, 500.0, 50.0, 50.0), &screens));
        assert!(
            intersects_a_screen(&r(900.0, 900.0, 0.0, 0.0), &screens),
            "no size: can't tell"
        );
        assert!(
            intersects_a_screen(&r(f64::NAN, 0.0, 5.0, 5.0), &screens),
            "unknown: can't tell"
        );
    }

    #[test]
    fn only_sized_on_screen_frames_are_visible() {
        let screens = [Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        }];
        let r = |x, y, w, h| Rect {
            x,
            y,
            width: w,
            height: h,
        };
        assert!(visible(&r(10.0, 10.0, 5.0, 5.0), &screens));
        assert!(
            visible(&r(-2.0, -2.0, 5.0, 5.0), &screens),
            "partly on screen"
        );
        assert!(
            !visible(&r(10.0, 10.0, 0.0, 20.0), &screens),
            "no width: a closed menu's item"
        );
        assert!(!visible(&r(10.0, 10.0, 20.0, 0.0), &screens));
        assert!(!visible(&r(200.0, 10.0, 5.0, 5.0), &screens));
        assert!(!visible(&r(f64::NAN, 10.0, 5.0, 5.0), &screens));
    }

    fn el(id: &str, role: &str, bundle: &str, title: &str) -> Element {
        Element {
            id: ElementId(id.into()),
            role: role.into(),
            name: id.into(),
            frame: Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            secure: role == "AXSecureTextField",
            enabled: true,
            app_bundle: bundle.into(),
            window_title: title.into(),
            default_button: false,
            default_button_unknown: false,
        }
    }

    #[test]
    fn must_hide_elements_come_first_and_are_never_cut() {
        let ns = NeverShow::default();
        let mut all: Vec<Element> = (0..500)
            .map(|i| el(&format!("1:{i}"), "AXButton", "com.apple.Safari", "Home"))
            .collect();
        // Must-hide ones scattered late in the tree, past the cap.
        all.insert(
            450,
            el("pw", "AXSecureTextField", "com.apple.Safari", "Home"),
        );
        all.push(el("vault", "AXWindow", "com.1password.1password", "Vault"));
        all.push(el(
            "banner",
            "AXWindow",
            "com.apple.notificationcenterui",
            "",
        ));
        all.push(el(
            "private",
            "AXWindow",
            "com.apple.Safari",
            "Private Browsing",
        ));
        let mut web_pw = el("webpw", "AXTextField", "com.apple.Safari", "Home");
        web_pw.secure = true;
        all.push(web_pw);

        let out = order_for_redaction(all, &ns, OUTLINE_CAP);
        let ids: Vec<&str> = out.iter().map(|e| e.id.0.as_str()).collect();
        assert_eq!(&ids[..5], ["pw", "vault", "banner", "private", "webpw"]);
        assert_eq!(out.len(), 5 + OUTLINE_CAP);
        assert_eq!(ids[5], "1:0", "the rest keep their order");
        assert_eq!(ids[5 + OUTLINE_CAP - 1], "1:399");
        assert!(out[5..].iter().all(|e| !must_hide(e, &ns)));

        // A user's own never-show entry counts too.
        let custom = NeverShow::from_toml("bundle_ids = [\"com.example.vault\"]").unwrap();
        let mut list: Vec<Element> = (0..3)
            .map(|i| el(&format!("1:{i}"), "AXButton", "com.apple.finder", ""))
            .collect();
        list.push(el("mine", "AXWindow", "com.example.vault", ""));
        let out = order_for_redaction(list, &custom, 0);
        assert_eq!(
            out.iter().map(|e| e.id.0.as_str()).collect::<Vec<_>>(),
            ["mine"]
        );
    }

    #[test]
    fn default_buttons_are_found_before_the_cap() {
        // N1: Enter presses the window's default button, so those are never cut by the cap,
        // whether known or unreadable, or the session can't tell what Enter will do.
        let ns = NeverShow::default();
        let mut all: Vec<Element> = (0..500)
            .map(|i| el(&format!("1:{i}"), "AXButton", "com.apple.finder", "Files"))
            .collect();
        all[450].default_button = true;
        all[460].default_button_unknown = true;
        let out = order_for_redaction(all, &ns, OUTLINE_CAP);
        let ids: Vec<&str> = out.iter().map(|e| e.id.0.as_str()).collect();
        assert_eq!(
            &ids[..2],
            ["1:450", "1:460"],
            "after what must be hidden, before the rest"
        );
        assert_eq!(out.len(), 2 + OUTLINE_CAP);
        assert_eq!(ids[2], "1:0");
        assert!(!ids[2..].contains(&"1:450"), "listed once");
    }

    #[test]
    fn never_show_window_cannot_be_captured_or_clicked_by_id() {
        let ns = NeverShow::default();
        let refused = Some(HelperError::Failed(
            "I'm not allowed to use that app or window.".into(),
        ));
        // A picture of a window by its title (M3).
        assert_eq!(
            refuse_hidden_target(&window_named("Private Browsing"), &ns),
            refused
        );
        assert_eq!(
            refuse_hidden_target(&window_named("my private browsing tab"), &ns),
            refused
        );
        assert_eq!(refuse_hidden_target(&window_named("Inbox"), &ns), None);
        // A click by id on something that must be hidden: a password box, a vault app, a banner.
        assert_eq!(
            refuse_hidden_target(
                &el("pw", "AXSecureTextField", "com.apple.Safari", "Home"),
                &ns
            ),
            refused
        );
        assert_eq!(
            refuse_hidden_target(
                &el("vault", "AXWindow", "com.1password.1password", "Vault"),
                &ns
            ),
            refused
        );
        assert_eq!(
            refuse_hidden_target(
                &el("b", "AXWindow", "com.apple.notificationcenterui", ""),
                &ns
            ),
            refused
        );
        let mut web_pw = el("webpw", "AXTextField", "com.apple.Safari", "Home");
        web_pw.secure = true;
        assert_eq!(refuse_hidden_target(&web_pw, &ns), refused);
        // The user's own never-show entries count.
        let mine = NeverShow::from_toml("bundle_ids = [\"com.example.vault\"]").unwrap();
        assert_eq!(
            refuse_hidden_target(&el("m", "AXButton", "com.example.vault", ""), &mine),
            refused
        );
        // Ordinary things are not refused.
        assert_eq!(
            refuse_hidden_target(&el("ok", "AXButton", "com.apple.finder", "Downloads"), &ns),
            None
        );
    }

    #[test]
    fn typed_text_has_a_cap_in_characters() {
        let long = "é".repeat(MAX_TYPED_CHARS + 1);
        assert_eq!(
            type_chunks(&long),
            Err(HelperError::Failed(
                "That's too much to type at once.".into()
            ))
        );
        assert!(type_chunks(&"é".repeat(MAX_TYPED_CHARS)).is_ok());
    }

    #[test]
    fn scrolling_maps_direction_and_amount_to_lines() {
        assert_eq!(scroll_lines(Dir::Up, 1), (3, 0));
        assert_eq!(scroll_lines(Dir::Down, 1), (-3, 0));
        assert_eq!(scroll_lines(Dir::Left, 10), (0, 30));
        assert_eq!(scroll_lines(Dir::Right, 4), (0, -12));
        // Out-of-range amounts (the parser already refuses them) are held to 1..=10.
        assert_eq!(scroll_lines(Dir::Down, 0), (-3, 0));
        assert_eq!(scroll_lines(Dir::Up, 200), (30, 0));
    }

    #[test]
    fn typing_is_chunked_without_splitting_characters() {
        assert_eq!(type_chunks("").unwrap(), Vec::<Vec<u16>>::new());
        assert_eq!(
            type_chunks("hi").unwrap(),
            vec!["hi".encode_utf16().collect::<Vec<_>>()]
        );
        let long = "abcdefghijklmnopqrstuvwxyz";
        let chunks = type_chunks(long).unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 20);
        assert_eq!(String::from_utf16(&chunks.concat()).unwrap(), long);
        // Emoji are two UTF-16 units; a chunk boundary never falls between them.
        let emoji = format!("{}👋👋", "a".repeat(19));
        let chunks = type_chunks(&emoji).unwrap();
        for c in &chunks {
            assert!(c.len() <= 20);
            assert!(String::from_utf16(c).is_ok(), "chunk splits a character");
        }
        assert_eq!(String::from_utf16(&chunks.concat()).unwrap(), emoji);
    }

    #[test]
    fn typing_refuses_enter_tab_and_other_control_keys() {
        for bad in ["line one\nline two", "a\tb", "x\r", "\u{1b}", "\u{7f}"] {
            assert!(
                matches!(type_chunks(bad), Err(HelperError::Failed(ref m)) if m.contains("Enter")),
                "{bad:?}"
            );
        }
        assert!(type_chunks("Grüße, 世界 — ok!").is_ok());
    }

    #[test]
    fn a_drag_walks_to_its_end() {
        let from = Point { x: 0.0, y: 0.0 };
        let to = Point { x: 100.0, y: -50.0 };
        let path = drag_path(from, to, 4);
        assert_eq!(
            path,
            vec![
                Point { x: 25.0, y: -12.5 },
                Point { x: 50.0, y: -25.0 },
                Point { x: 75.0, y: -37.5 },
                Point { x: 100.0, y: -50.0 },
            ]
        );
        assert_eq!(
            drag_path(from, to, 0),
            vec![to],
            "always ends at the drop point"
        );
    }

    #[test]
    fn activity_means_input_inside_the_window() {
        assert!(was_active(0.05, 1.0));
        assert!(!was_active(5.0, 1.0));
        assert!(
            !was_active(1.0, 1.0),
            "exactly at the edge is before the window"
        );
        assert!(was_active(f64::NAN, 1.0), "unreadable counts as active");
        assert!(was_active(-1.0, 1.0));
    }

    #[test]
    fn only_plain_app_names_are_opened() {
        for ok in [
            "Safari",
            "System Settings",
            "Visual Studio Code",
            "Notes.app",
        ] {
            assert!(app_name_ok(ok), "{ok}");
        }
        for bad in [
            "",
            " ",
            "/Applications/Safari.app",
            "../evil",
            "-n",
            ".hidden",
            "a\nb",
            &"x".repeat(101),
        ] {
            assert!(!app_name_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn stop_before_or_during_an_action_is_reported_not_logged_as_done() {
        use std::cell::Cell;
        let groups = ["move", "down+up", "down+up"];
        // Not stopped: everything is posted.
        let mut posted = Vec::new();
        assert_eq!(
            post_until_stopped(&groups, &|| false, &mut |g| posted.push(*g)),
            Ok(())
        );
        assert_eq!(posted, groups);
        // Stopped before the action: nothing is posted.
        let mut posted = Vec::new();
        assert_eq!(
            post_until_stopped(&groups, &|| true, &mut |g| posted.push(*g)),
            Err(HelperError::Failed(STOPPED.into()))
        );
        assert!(posted.is_empty());
        // Stopped part way: whole groups only, then "Stopped."
        let count = Cell::new(0);
        let mut posted = Vec::new();
        let stop = || count.get() >= 2;
        let r = post_until_stopped(&groups, &stop, &mut |g| {
            posted.push(*g);
            count.set(count.get() + 1);
        });
        assert_eq!(r, Err(HelperError::Failed(STOPPED.into())));
        assert_eq!(posted, ["move", "down+up"]);
    }

    #[test]
    fn attribute_error_is_not_absence() {
        assert_eq!(got_from_error(-25205), Got::Absent, "attribute unsupported");
        assert_eq!(got_from_error(-25212), Got::Absent, "no value");
        for failed in [-25200, -25201, -25202, -25204, -25211, 0, 7] {
            assert_eq!(got_from_error(failed), Got::Failed, "{failed}");
        }
        use Got::*;
        assert_eq!(frame_state(Value, Failed, Failed), Value);
        assert_eq!(frame_state(Failed, Value, Value), Failed);
        assert_eq!(frame_state(Absent, Value, Value), Value);
        assert_eq!(frame_state(Absent, Absent, Absent), Absent);
        assert_eq!(frame_state(Absent, Value, Failed), Failed);
        assert_eq!(frame_state(Absent, Absent, Value), Absent);
        let b = "AXButton";
        assert!(
            node_answered(b, Value, Absent, Absent, Absent, Absent),
            "a leaf without subrole or frame"
        );
        assert!(node_answered(b, Value, Value, Value, Value, Value));
        assert!(
            !node_answered(b, Absent, Value, Value, Value, Value),
            "no role"
        );
        assert!(!node_answered(b, Failed, Value, Value, Value, Value));
        assert!(
            !node_answered(b, Value, Failed, Value, Value, Value),
            "a web password box could look ordinary"
        );
        assert!(
            !node_answered(b, Value, Value, Failed, Value, Value),
            "children unknown, not none"
        );
        assert!(!node_answered(b, Value, Value, Value, Failed, Value));
    }

    #[test]
    fn window_title_error_hides_window() {
        use Got::*;
        // I2: a window whose title can't be read might be a private window.
        assert!(!node_answered(
            "AXWindow", Value, Absent, Value, Value, Failed
        ));
        assert!(
            node_answered("AXWindow", Value, Absent, Value, Value, Absent),
            "an untitled window is fine"
        );
        assert!(node_answered(
            "AXWindow", Value, Absent, Value, Value, Value
        ));
        // Other elements' titles are only names.
        assert!(node_answered(
            "AXButton", Value, Absent, Value, Value, Failed
        ));
        // The same check for hit-tests and focus.
        assert!(!window_title_known(Failed));
        assert!(window_title_known(Absent) && window_title_known(Value));
    }

    #[test]
    fn the_never_show_file_is_merged_or_refused() {
        use std::io::{Error, ErrorKind};
        let missing = never_show_from(Err(Error::from(ErrorKind::NotFound))).unwrap();
        assert_eq!(missing, NeverShow::default());
        let merged = never_show_from(Ok("bundle_ids = [\"com.example.vault\"]".into())).unwrap();
        assert!(merged.bundle_ids.iter().any(|b| b == "com.example.vault"));
        assert!(
            merged
                .bundle_ids
                .iter()
                .any(|b| b == "com.1password.1password"),
            "built-ins stay"
        );
        assert!(
            never_show_from(Ok("bundle_ids = 3".into())).is_err(),
            "malformed"
        );
        assert!(
            never_show_from(Err(Error::from(ErrorKind::PermissionDenied))).is_err(),
            "unreadable"
        );
    }

    #[test]
    fn stop_stays_raised_until_the_daemon_collects_it() {
        let mut q = EventQueue::default();
        assert!(!q.stop_pending());
        q.push(HelperEvent::Pause);
        assert!(!q.stop_pending());
        q.push(HelperEvent::Stop);
        assert!(q.stop_pending());
        assert!(q.stop_pending(), "checking doesn't clear it");
        assert_eq!(q.drain(), vec![HelperEvent::Pause, HelperEvent::Stop]);
        assert!(!q.stop_pending());
        assert_eq!(q.drain(), vec![]);
    }

    #[test]
    fn todays_element_ids_are_told_from_pap_refs() {
        for id in [
            "46:0.1.2",
            "46:",
            "46:0",
            "-1:3",
            "46:w12",
            "shell:0",
            "shell:prompt",
        ] {
            assert!(is_element_id(id), "{id}");
        }
        assert!(is_element_id(&element_id(46, &[0, 1, 2]).0));
        assert!(is_element_id(&window_id(46, 7).0));
        for r in [
            "#45", "[#45]", "45", "save", "[save]", "send-btn", "a:b", "46:x", "46:w", "46:1..2",
        ] {
            assert!(!is_element_id(r), "{r}");
        }
    }
}
