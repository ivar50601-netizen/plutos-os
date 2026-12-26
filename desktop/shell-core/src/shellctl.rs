//! `org.pikkoos.Shell1`, the shell's own D-Bus interface (on the shell's
//! name `org.pikkoos.Shell`, at `/org/pikkoos/Shell1`), and the verbs of
//! `pikko-shellctl`, each one fixed call. Keyboard shortcuts in labwc's
//! `rc.xml` run `pikko-shellctl <verb>`; nothing takes free-form input
//! (the volume and brightness keys send a fixed step, which the shell
//! bounds again). Later tasks add one verb per shortcut.

pub const BUS_NAME: &str = "org.pikkoos.Shell";
pub const PATH: &str = "/org/pikkoos/Shell1";
pub const INTERFACE: &str = "org.pikkoos.Shell1";

/// The interface, as the shell registers it. The two step methods take a
/// number of percentage points; the shell bounds it to [`MAX_STEP`].
pub const XML: &str = r#"<node>
  <interface name="org.pikkoos.Shell1">
    <method name="FocusAskBar"/>
    <method name="ToggleControlCentre"/>
    <method name="ToggleNotifications"/>
    <method name="VolumeStep">
      <arg name="step" type="i" direction="in"/>
    </method>
    <method name="BrightnessStep">
      <arg name="step" type="i" direction="in"/>
    </method>
    <method name="MuteToggle"/>
    <method name="ToggleCommandBar"/>
    <method name="FocusMenuBar"/>
    <method name="FocusDock"/>
    <method name="OpenHome"/>
    <method name="Screenshot"/>
    <method name="Lock"/>
    <method name="CloseTopSurface"/>
    <method name="LogOut"/>
    <method name="FocusDesktop"/>
    <method name="FocusCard"/>
    <method name="OpenSettings"/>
    <method name="ForceQuit"/>
    <method name="ForceQuitApp">
      <arg name="app_id" type="s" direction="in"/>
    </method>
    <method name="LaunchApp">
      <arg name="desktop_id" type="s" direction="in"/>
    </method>
    <method name="ShowApproval">
      <arg name="json" type="s" direction="in"/>
    </method>
    <method name="SetPresenting">
      <arg name="on" type="b" direction="in"/>
    </method>
    <method name="ToggleOverview"/>
    <method name="ScreenshotBar"/>
    <method name="CannedAsk">
      <arg name="kind" type="s" direction="in"/>
    </method>
    <method name="Heads">
      <arg name="heads" type="s" direction="out"/>
    </method>
    <method name="ReapplyDisplays"/>
    <method name="SetRights">
      <arg name="app_id" type="s" direction="in"/>
      <arg name="rights" type="y" direction="in"/>
    </method>
    <method name="SharePickerOpen">
      <arg name="open" type="b" direction="in"/>
    </method>
    <property name="SystemPromptOpen" type="b" access="read"/>
  </interface>
</node>"#;

/// The method an app's module calls to put an approval agentd raised on the
/// dock card. Not a [`Shell1`] value (those carry no text); the shell routes
/// it by name to [`parse_show_approval`].
pub const SHOW_APPROVAL: &str = "ShowApproval";

/// The method the Slides module calls with `true` when a slideshow starts and
/// `false` when it ends. The shell holds banners (`HoldReason::SlideShow`)
/// while it is on, and drops the hold if the caller's bus name disappears.
/// Not a [`Shell1`] value (it takes a boolean and needs the caller's name).
pub const SET_PRESENTING: &str = "SetPresenting";

/// Settings sets one app's rights for the assistant (Task 24): an app id
/// and a bitmask of `plutos_agent_v1`'s rights. Only the installed
/// `pikko-app` may call it; the shell saves it in `pap-rights.toml`, the
/// file's one writer (F39). Not a [`Shell1`] value (it takes text).
pub const SET_RIGHTS: &str = "SetRights";

/// The most a `ShowApproval` payload may be, in bytes.
pub const MAX_APPROVAL_JSON: usize = 16 * 1024;

/// The most lines in each of `details` and `not_run`.
pub const MAX_APPROVAL_LINES: usize = 32;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowApprovalPayload {
    id: uuid::Uuid,
    summary: String,
    #[serde(default)]
    details: Vec<String>,
    #[serde(default)]
    not_run: Vec<String>,
    #[serde(default)]
    approve_label: Option<String>,
    #[serde(rename = "where", default)]
    place: Option<pikko_ipc::Where>,
}

/// A `ShowApproval` payload as the approval agentd raised: strict (unknown
/// fields refused), at most [`MAX_APPROVAL_JSON`] bytes, a summary, and at
/// most [`MAX_APPROVAL_LINES`] lines in each list. The dock cleans every
/// line's text again before showing it, and Approve can only answer an id
/// agentd really holds, so a made-up card does nothing.
pub fn parse_show_approval(json: &str) -> Result<pikko_ipc::Response, &'static str> {
    if json.len() > MAX_APPROVAL_JSON {
        return Err("That approval is too large.");
    }
    let p: ShowApprovalPayload =
        serde_json::from_str(json).map_err(|_| "That isn't an approval I understand.")?;
    if p.summary.trim().is_empty()
        || p.details.len() > MAX_APPROVAL_LINES
        || p.not_run.len() > MAX_APPROVAL_LINES
    {
        return Err("That isn't an approval I understand.");
    }
    Ok(pikko_ipc::Response::NeedsApproval {
        id: p.id,
        summary: p.summary,
        details: p.details,
        not_run: p.not_run,
        approve_label: p.approve_label,
        place: p.place,
    })
}

/// `CannedAsk(kind: s)` is the one method that takes a word. It is not in
/// [`Shell1`] or [`Verb`] (no key or shellctl verb makes it): Settings'
/// backend calls it, and the shell accepts only a kind in
/// [`pikko_bridge::CannedAsk`]; anything else is `InvalidArgs`.
pub const CANNED_ASK: &str = "CannedAsk";

/// Opens the Force quit dialog with one app picked; nothing is quit by it.
pub const FORCE_QUIT_APP: &str = "ForceQuitApp";

/// The App store's Open: starts one installed app, as the dock does (its own
/// unit, the apps' own display socket), so it never runs as part of the store.
/// Only the store's own process may call it (the shell checks its program and
/// unit), and only with the desktop id of an app the launcher shows; no path,
/// file or argument can be given.
pub const LAUNCH_APP: &str = "LaunchApp";

/// `Heads() -> s` returns the screens connected now as JSON
/// (`pikko_shell_core::outputs::heads_to_json`); `ReapplyDisplays()` makes
/// the shell read `~/.config/pikko/displays.json` again and apply it. Like
/// [`CANNED_ASK`] they are Settings' calls, not keys or shellctl verbs.
/// Neither takes free-form input: `Heads` takes nothing and changes
/// nothing, `ReapplyDisplays` takes nothing, and a file that does not hold
/// a layout the screens can have is ignored and logged.
pub const HEADS: &str = "Heads";
pub const REAPPLY_DISPLAYS: &str = "ReapplyDisplays";
/// The screen-share card (`pikko-share-picker`) opened (true) or closed
/// (false): while it is up it counts as a system prompt
/// (`SystemPromptOpen`), so no teaching mark is drawn over it. Only that
/// program may say so, and its card counts as closed when its bus name goes.
pub const SHARE_PICKER_OPEN: &str = "SharePickerOpen";
/// The one program `SharePickerOpen` is taken from (its executable's name).
pub const SHARE_PICKER_EXE: &str = "pikko-share-picker";

/// The step of a volume or brightness key, in percentage points.
pub const KEY_STEP: i32 = 5;
/// The largest step the shell takes, either way.
pub const MAX_STEP: i32 = 100;

/// One `Shell1` call: a method and its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shell1 {
    /// Super (tap): the keyboard goes to the dock's ask bar.
    FocusAskBar,
    /// Super+C: the control centre opens, or closes when it is open.
    ToggleControlCentre,
    /// Super+N (and the menu bar's clock): the notification history opens,
    /// or closes when it is open.
    ToggleNotifications,
    /// The volume moves by this many percentage points (OSD shown).
    VolumeStep(i32),
    /// The brightness moves by this many percentage points (OSD shown).
    BrightnessStep(i32),
    /// The sound is muted, or unmuted (OSD shown).
    MuteToggle,
    /// Super+Space: the command bar opens, or closes when it is open.
    ToggleCommandBar,
    /// Super+M: the keyboard goes to the menu bar (its Pikko menu), or,
    /// while the menu bar holds it, comes back.
    FocusMenuBar,
    /// Super+D: the keyboard goes to the dock (its first app), or comes
    /// back. labwc's own show-desktop is not bound.
    FocusDock,
    /// Super+E: the home folder opens in the default folder app.
    OpenHome,
    /// Print: the screen is saved to Pictures/Screenshots.
    Screenshot,
    /// Super+L: the screen locks (the lock manager starts pikko-lock).
    Lock,
    /// The open shell surface on top closes (what Esc does inside each
    /// surface); no key is bound to it.
    CloseTopSurface,
    /// Log out through the shell's flow (apps asked to close, then the
    /// apps still open listed): labwc's root menu's Log out.
    LogOut,
    /// Super+Shift+D: the keyboard goes into the desktop icons (the first
    /// one), or, while they hold it, comes back.
    FocusDesktop,
    /// Super+P: the keyboard goes into the first-plug card while it is up
    /// (its Esc closes it), or, while the card holds it, comes back.
    FocusCard,
    /// Super+Tab: the overview opens, or closes when it is open.
    ToggleOverview,
    /// Shift+Print: the screenshot bar opens, or closes when it is open.
    ScreenshotBar,
    /// Ctrl+Comma: the Settings app opens (or comes to the front).
    OpenSettings,
    /// Ctrl+Alt+Esc: the menu bar's Force quit dialog opens, on the main
    /// screen. The dialog is the same one the Plutos menu opens, and what it
    /// ends is decided there (app units only, never the shell).
    ForceQuit,
}

impl Shell1 {
    /// The method's name.
    pub fn method(&self) -> &'static str {
        match self {
            Shell1::FocusAskBar => "FocusAskBar",
            Shell1::ToggleControlCentre => "ToggleControlCentre",
            Shell1::ToggleNotifications => "ToggleNotifications",
            Shell1::VolumeStep(_) => "VolumeStep",
            Shell1::BrightnessStep(_) => "BrightnessStep",
            Shell1::MuteToggle => "MuteToggle",
            Shell1::ToggleCommandBar => "ToggleCommandBar",
            Shell1::FocusMenuBar => "FocusMenuBar",
            Shell1::FocusDock => "FocusDock",
            Shell1::OpenHome => "OpenHome",
            Shell1::Screenshot => "Screenshot",
            Shell1::Lock => "Lock",
            Shell1::CloseTopSurface => "CloseTopSurface",
            Shell1::LogOut => "LogOut",
            Shell1::FocusDesktop => "FocusDesktop",
            Shell1::FocusCard => "FocusCard",
            Shell1::ToggleOverview => "ToggleOverview",
            Shell1::ScreenshotBar => "ScreenshotBar",
            Shell1::OpenSettings => "OpenSettings",
            Shell1::ForceQuit => "ForceQuit",
        }
    }

    /// The step argument, for the step methods.
    pub fn step(&self) -> Option<i32> {
        match self {
            Shell1::VolumeStep(s) | Shell1::BrightnessStep(s) => Some(*s),
            _ => None,
        }
    }

    /// The call the shell received: `method` with its `step` argument (which
    /// the step methods need and the others must not have), the step
    /// bounded to ±[`MAX_STEP`].
    pub fn from_call(method: &str, step: Option<i32>) -> Option<Shell1> {
        let bounded = step.map(|s| s.clamp(-MAX_STEP, MAX_STEP));
        match (method, bounded) {
            ("FocusAskBar", None) => Some(Shell1::FocusAskBar),
            ("ToggleControlCentre", None) => Some(Shell1::ToggleControlCentre),
            ("ToggleNotifications", None) => Some(Shell1::ToggleNotifications),
            ("VolumeStep", Some(s)) => Some(Shell1::VolumeStep(s)),
            ("BrightnessStep", Some(s)) => Some(Shell1::BrightnessStep(s)),
            ("MuteToggle", None) => Some(Shell1::MuteToggle),
            ("ToggleCommandBar", None) => Some(Shell1::ToggleCommandBar),
            ("FocusMenuBar", None) => Some(Shell1::FocusMenuBar),
            ("FocusDock", None) => Some(Shell1::FocusDock),
            ("OpenHome", None) => Some(Shell1::OpenHome),
            ("Screenshot", None) => Some(Shell1::Screenshot),
            ("Lock", None) => Some(Shell1::Lock),
            ("CloseTopSurface", None) => Some(Shell1::CloseTopSurface),
            ("LogOut", None) => Some(Shell1::LogOut),
            ("FocusDesktop", None) => Some(Shell1::FocusDesktop),
            ("FocusCard", None) => Some(Shell1::FocusCard),
            ("ToggleOverview", None) => Some(Shell1::ToggleOverview),
            ("ScreenshotBar", None) => Some(Shell1::ScreenshotBar),
            ("OpenSettings", None) => Some(Shell1::OpenSettings),
            ("ForceQuit", None) => Some(Shell1::ForceQuit),
            _ => None,
        }
    }
}

/// A `pikko-shellctl` verb: exactly one `Shell1` call with fixed arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verb {
    FocusAskBar,
    ToggleControlCentre,
    ToggleNotifications,
    /// XF86AudioRaiseVolume.
    VolumeUp,
    /// XF86AudioLowerVolume.
    VolumeDown,
    /// XF86AudioMute.
    MuteToggle,
    /// XF86MonBrightnessUp.
    BrightnessUp,
    /// XF86MonBrightnessDown.
    BrightnessDown,
    /// Super+Space.
    ToggleCommandBar,
    /// Super+M.
    FocusMenuBar,
    /// Super+D.
    FocusDock,
    /// Super+E.
    OpenHome,
    /// Print.
    Screenshot,
    /// Super+L.
    Lock,
    /// Not bound (Esc is each surface's own).
    CloseTopSurface,
    /// labwc's root menu's Log out (never labwc's own Exit).
    LogOut,
    /// Super+Shift+D.
    FocusDesktop,
    /// Super+P.
    FocusCard,
    /// Super+Tab.
    ToggleOverview,
    /// Shift+Print.
    ScreenshotBar,
    /// Ctrl+Comma.
    OpenSettings,
    /// Ctrl+Alt+Esc.
    ForceQuit,
}

impl Verb {
    pub const ALL: &'static [Verb] = &[
        Verb::FocusAskBar,
        Verb::ToggleControlCentre,
        Verb::ToggleNotifications,
        Verb::VolumeUp,
        Verb::VolumeDown,
        Verb::MuteToggle,
        Verb::BrightnessUp,
        Verb::BrightnessDown,
        Verb::ToggleCommandBar,
        Verb::FocusMenuBar,
        Verb::FocusDock,
        Verb::OpenHome,
        Verb::Screenshot,
        Verb::Lock,
        Verb::CloseTopSurface,
        Verb::LogOut,
        Verb::FocusDesktop,
        Verb::FocusCard,
        Verb::ToggleOverview,
        Verb::ScreenshotBar,
        Verb::OpenSettings,
        Verb::ForceQuit,
    ];

    /// The verb as typed.
    pub fn name(self) -> &'static str {
        match self {
            Verb::FocusAskBar => "focus-ask-bar",
            Verb::ToggleControlCentre => "toggle-control-centre",
            Verb::ToggleNotifications => "toggle-notifications",
            Verb::VolumeUp => "volume-up",
            Verb::VolumeDown => "volume-down",
            Verb::MuteToggle => "mute-toggle",
            Verb::BrightnessUp => "brightness-up",
            Verb::BrightnessDown => "brightness-down",
            Verb::ToggleCommandBar => "toggle-command-bar",
            Verb::FocusMenuBar => "focus-menu-bar",
            Verb::FocusDock => "focus-dock",
            Verb::OpenHome => "open-home",
            Verb::Screenshot => "screenshot",
            Verb::Lock => "lock",
            Verb::CloseTopSurface => "close-top-surface",
            Verb::LogOut => "log-out",
            Verb::FocusDesktop => "focus-desktop",
            Verb::FocusCard => "focus-card",
            Verb::ToggleOverview => "toggle-overview",
            Verb::ScreenshotBar => "screenshot-bar",
            Verb::OpenSettings => "open-settings",
            Verb::ForceQuit => "force-quit",
        }
    }

    /// The `Shell1` call it makes.
    pub fn call(self) -> Shell1 {
        match self {
            Verb::FocusAskBar => Shell1::FocusAskBar,
            Verb::ToggleControlCentre => Shell1::ToggleControlCentre,
            Verb::ToggleNotifications => Shell1::ToggleNotifications,
            Verb::VolumeUp => Shell1::VolumeStep(KEY_STEP),
            Verb::VolumeDown => Shell1::VolumeStep(-KEY_STEP),
            Verb::MuteToggle => Shell1::MuteToggle,
            Verb::BrightnessUp => Shell1::BrightnessStep(KEY_STEP),
            Verb::BrightnessDown => Shell1::BrightnessStep(-KEY_STEP),
            Verb::ToggleCommandBar => Shell1::ToggleCommandBar,
            Verb::FocusMenuBar => Shell1::FocusMenuBar,
            Verb::FocusDock => Shell1::FocusDock,
            Verb::OpenHome => Shell1::OpenHome,
            Verb::Screenshot => Shell1::Screenshot,
            Verb::Lock => Shell1::Lock,
            Verb::CloseTopSurface => Shell1::CloseTopSurface,
            Verb::LogOut => Shell1::LogOut,
            Verb::FocusDesktop => Shell1::FocusDesktop,
            Verb::FocusCard => Shell1::FocusCard,
            Verb::ToggleOverview => Shell1::ToggleOverview,
            Verb::ScreenshotBar => Shell1::ScreenshotBar,
            Verb::OpenSettings => Shell1::OpenSettings,
            Verb::ForceQuit => Shell1::ForceQuit,
        }
    }

    pub fn from_name(name: &str) -> Option<Verb> {
        Verb::ALL.iter().copied().find(|v| v.name() == name)
    }
}

/// `pikko-shellctl open-terminal` is not a `Shell1` method: it is the safe
/// desktop's fallback (labwc's root menu, and Ctrl+Alt+T) and must work
/// with the shell dead, so the tool itself starts the terminal (ruling P13).
pub const OPEN_TERMINAL: &str = "open-terminal";

/// The terminals `open-terminal` tries, in order, by desktop id: Pikko's
/// own first, then the ones an Ubuntu install may have.
pub const TERMINALS: [&str; 4] = [
    "org.pikkoos.Terminal.desktop",
    "org.gnome.Ptyxis.desktop",
    "org.gnome.Terminal.desktop",
    "foot.desktop",
];

/// The first of [`TERMINALS`] that `installed` accepts.
pub fn first_terminal(installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    TERMINALS.iter().copied().find(|id| installed(id))
}

/// A terminal's `Exec=` words (already split, as GLib's shell-style
/// parser does, with no shell run) without the desktop entry's field
/// codes: a word that is exactly `%f`, `%F`, `%u`, `%U`, `%i`, `%c` or
/// `%k` goes (no files are opened), `%%` becomes `%`. Any other `%`, or no
/// program left, is not understood: `None`, and nothing is started.
pub fn exec_argv(words: &[String]) -> Option<Vec<String>> {
    const DROPPED: [&str; 7] = ["%f", "%F", "%u", "%U", "%i", "%c", "%k"];
    let mut out = Vec::new();
    for w in words {
        if DROPPED.contains(&w.as_str()) {
            continue;
        }
        let plain = w.replace("%%", "");
        if plain.contains('%') {
            return None;
        }
        out.push(w.replace("%%", "%"));
    }
    out.first().is_some_and(|p| !p.is_empty()).then_some(out)
}

/// The transient service a terminal runs in (`app-pikko-<id>@<rand>.service`,
/// an app's unit, [`crate::appstart::app_unit_name`]): systemd starts it inside
/// its own cgroup, so the terminal's own children are never left in the
/// unit of whatever asked for it.
pub fn terminal_unit_name(desktop_id: &str, rand: u32) -> String {
    crate::appstart::app_unit_name(desktop_id, rand)
}

/// The apps' socket name in `pikko/apps.env` (`WAYLAND_DISPLAY=wayland-<N>`,
/// written by pikko-session-start). Anything else is refused, so a damaged
/// file never yields a path or another socket.
pub fn apps_display(apps_env: &str) -> Option<String> {
    let name = apps_env
        .trim_end_matches('\n')
        .strip_prefix("WAYLAND_DISPLAY=")?;
    let n = name.strip_prefix("wayland-")?;
    (!n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
        .then(|| name.to_string())
}

/// Variables a terminal may keep from labwc's environment, besides the
/// prefixes in [`TERMINAL_ENV_PREFIXES`]: the ordinary session variables and
/// the harmless ones `pikko-session-start` imports. Everything else is
/// dropped: `PIKKO_*` (the real socket's folder), `WAYLAND_SOCKET`,
/// `LABWC_*` and the rest of the compositor's private variables.
pub const TERMINAL_ENV_KEEP: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "LANG",
    "LANGUAGE",
    "TERM",
    "COLORTERM",
    "EDITOR",
    "VISUAL",
    "PAGER",
    // Agents and input methods (Tamil and other users need these).
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "GTK_IM_MODULE",
    "QT_IM_MODULE",
    "XMODIFIERS",
    "SDL_IM_MODULE",
    "DBUS_SESSION_BUS_ADDRESS",
    // Xwayland's display, which pikko-session-start imports too.
    "DISPLAY",
    // The toolkit hints pikko-session sets.
    "MOZ_ENABLE_WAYLAND",
    "QT_QPA_PLATFORM",
    "ELECTRON_OZONE_PLATFORM_HINT",
];
pub const TERMINAL_ENV_PREFIXES: &[&str] = &["LC_", "XDG_", "XCURSOR_"];
/// `XDG_*` names that are one-time tokens, never inherited.
const TERMINAL_ENV_DROP: &[&str] = &["XDG_ACTIVATION_TOKEN"];

/// The process environment as text pairs; an entry that is not valid UTF-8
/// (name or value) is skipped, never a panic.
pub fn utf8_env(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(String, String)> {
    vars.into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// Whether a terminal gets the variable NAME from labwc's environment.
pub fn terminal_env_keeps(name: &str) -> bool {
    !TERMINAL_ENV_DROP.contains(&name)
        && (TERMINAL_ENV_KEEP.contains(&name)
            || TERMINAL_ENV_PREFIXES.iter().any(|p| name.starts_with(p)))
}

/// The environment a terminal gets: the allowlisted part of BASE, with
/// `WAYLAND_DISPLAY` set to the apps' socket. The real socket labwc's child
/// inherited never reaches it. An error when the apps' socket is the very
/// one BASE names (then `apps.env` is wrong and nothing may start).
///
/// A D-Bus-activatable terminal (Ptyxis, GNOME Terminal) is started by its
/// own service and gets the session's activation environment instead, which
/// `pikko-session-start` set to the apps' socket (checked on the founder VM).
pub fn terminal_env(
    base: &[(String, String)],
    apps_display: &str,
) -> Result<Vec<(String, String)>, &'static str> {
    let inherited = base
        .iter()
        .find(|(k, _)| k == "WAYLAND_DISPLAY")
        .map(|(_, v)| v.as_str());
    let same = |v: &str| v == apps_display || v.rsplit('/').next() == Some(apps_display);
    if inherited.is_some_and(same) {
        return Err("the apps' screen socket is the compositor's own");
    }
    let mut env: Vec<(String, String)> = base
        .iter()
        .filter(|(k, _)| terminal_env_keeps(k))
        .cloned()
        .collect();
    env.push(("WAYLAND_DISPLAY".into(), apps_display.into()));
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn shell1_declares_canned_ask_with_one_string_and_no_verb() {
        assert!(XML.contains(
            r#"<method name="CannedAsk">
      <arg name="kind" type="s" direction="in"/>"#
        ));
        // Not a shellctl verb, and not a step or no-argument method.
        assert!(Verb::from_name("canned-ask").is_none());
        assert_eq!(Shell1::from_call("CannedAsk", None), None);
        assert_eq!(Shell1::from_call("CannedAsk", Some(1)), None);
    }

    #[test]
    fn terminal_gets_the_apps_socket_not_the_real_one() {
        let base = kv(&[
            ("WAYLAND_DISPLAY", "/run/user/1000/pikko-wl/real"),
            ("HOME", "/home/u"),
        ]);
        let env = terminal_env(&base, "wayland-1").unwrap();
        let wl: Vec<_> = env.iter().filter(|(k, _)| k == "WAYLAND_DISPLAY").collect();
        assert_eq!(wl.len(), 1);
        assert_eq!(wl[0].1, "wayland-1");
        assert!(env.iter().any(|(k, v)| k == "HOME" && v == "/home/u"));
        assert!(!env.iter().any(|(_, v)| v.contains("pikko-wl")));
    }

    #[test]
    fn terminal_environment_is_an_allowlist() {
        let base = kv(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("PIKKO_WL_DIR", "/run/user/1000/pikko-wl"),
            ("WAYLAND_SOCKET", "7"),
            ("LABWC_PID", "123"),
            ("LABWC_UPDATE_ACTIVATION_ENV", "false"),
            ("XDG_ACTIVATION_TOKEN", "tok"),
            ("SECRET_THING", "x"),
            ("HOME", "/home/u"),
            ("PATH", "/usr/bin"),
            ("LC_ALL", "C"),
            ("LANG", "en_GB.UTF-8"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("XDG_CURRENT_DESKTOP", "Pikko:wlroots"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("DISPLAY", ":0"),
            ("XCURSOR_SIZE", "24"),
            ("SSH_AUTH_SOCK", "/run/user/1000/keyring/ssh"),
            ("GPG_AGENT_INFO", "x"),
            ("GTK_IM_MODULE", "ibus"),
            ("QT_IM_MODULE", "ibus"),
            ("XMODIFIERS", "@im=ibus"),
            ("SDL_IM_MODULE", "ibus"),
            ("COLORTERM", "truecolor"),
            ("EDITOR", "vi"),
            ("VISUAL", "vi"),
            ("PAGER", "less"),
        ]);
        let env = terminal_env(&base, "wayland-1").unwrap();
        let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        for gone in [
            "PIKKO_WL_DIR",
            "WAYLAND_SOCKET",
            "LABWC_PID",
            "LABWC_UPDATE_ACTIVATION_ENV",
            "XDG_ACTIVATION_TOKEN",
            "SECRET_THING",
        ] {
            assert!(!names.contains(&gone), "{gone} must not reach the terminal");
        }
        for kept in [
            "HOME",
            "PATH",
            "LC_ALL",
            "LANG",
            "XDG_RUNTIME_DIR",
            "XDG_CURRENT_DESKTOP",
            "DBUS_SESSION_BUS_ADDRESS",
            "DISPLAY",
            "XCURSOR_SIZE",
            "WAYLAND_DISPLAY",
        ] {
            assert!(names.contains(&kept), "{kept} must stay");
        }
    }

    #[test]
    fn a_non_utf8_environment_entry_is_skipped() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let vars = vec![
            (OsString::from("HOME"), OsString::from("/home/u")),
            (
                OsString::from("BAD"),
                OsString::from_vec(vec![0x66, 0xff, 0x6f]),
            ),
            (OsString::from_vec(vec![0xfe, 0x41]), OsString::from("v")),
        ];
        assert_eq!(utf8_env(vars), kv(&[("HOME", "/home/u")]));
    }

    #[test]
    fn terminal_refuses_when_the_apps_socket_is_the_compositors() {
        let base = kv(&[("WAYLAND_DISPLAY", "wayland-1")]);
        assert!(terminal_env(&base, "wayland-1").is_err());
        let base = kv(&[("WAYLAND_DISPLAY", "/run/user/1000/pikko-wl/wayland-1")]);
        assert!(terminal_env(&base, "wayland-1").is_err());
    }

    #[test]
    fn apps_display_accepts_only_a_socket_name() {
        assert_eq!(
            apps_display("WAYLAND_DISPLAY=wayland-1\n").as_deref(),
            Some("wayland-1")
        );
        for bad in [
            "",
            "WAYLAND_DISPLAY=\n",
            "WAYLAND_DISPLAY=/run/x/wayland-1",
            "WAYLAND_DISPLAY=wayland-0/../x",
            "WAYLAND_DISPLAY=wayland-",
            "X=wayland-1",
            "WAYLAND_DISPLAY=wayland-1\nFOO=1",
        ] {
            assert_eq!(apps_display(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn exec_line_words_lose_their_field_codes() {
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(exec_argv(&w(&["foot"])), Some(w(&["foot"])));
        assert_eq!(
            exec_argv(&w(&["/usr/bin/term", "%U", "--title", "100%%", "%f"])),
            Some(w(&["/usr/bin/term", "--title", "100%"]))
        );
        // Anything else with a % is not understood: nothing is started.
        assert_eq!(exec_argv(&w(&["term", "--x=%u"])), None);
        assert_eq!(exec_argv(&w(&["term", "%z"])), None);
        assert_eq!(exec_argv(&w(&["%U"])), None);
        assert_eq!(exec_argv(&[]), None);
    }

    #[test]
    fn a_terminal_runs_as_an_app_service_of_its_own() {
        assert_eq!(
            terminal_unit_name("foot.desktop", 0xab),
            "app-pikko-foot@000000ab.service"
        );
        assert_eq!(
            terminal_unit_name("org.gnome.Terminal.desktop", 1),
            "app-pikko-org.gnome.Terminal@00000001.service"
        );
    }

    #[test]
    fn first_installed_terminal_wins_in_preference_order() {
        assert_eq!(
            first_terminal(|_| true),
            Some("org.pikkoos.Terminal.desktop")
        );
        assert_eq!(
            first_terminal(|id| id != "org.pikkoos.Terminal.desktop"),
            Some("org.gnome.Ptyxis.desktop")
        );
        assert_eq!(
            first_terminal(
                |id| id != "org.pikkoos.Terminal.desktop" && id != "org.gnome.Ptyxis.desktop"
            ),
            Some("org.gnome.Terminal.desktop")
        );
        assert_eq!(
            first_terminal(|id| id == "foot.desktop"),
            Some("foot.desktop")
        );
        assert_eq!(first_terminal(|_| false), None);
    }
}
