//! `org.pikkoos.Shell1` at `/org/pikkoos/Shell1` on the shell's D-Bus name:
//! one method per keyboard shortcut (`pikko-shellctl <verb>` calls them).
//! No method takes free-form input: the step methods take a number of
//! percentage points, bounded by [`Shell1::from_call`]. Served by GIO on
//! the main loop.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::glib::prelude::ToVariant;
use gtk4::{gio, glib};
use pikko_bridge::CannedAsk;
use pikko_shell_core::pap_rights;
use pikko_shell_core::shellctl::{
    CANNED_ASK, FORCE_QUIT_APP, HEADS, INTERFACE, LAUNCH_APP, PATH, REAPPLY_DISPLAYS,
    SET_PRESENTING, SET_RIGHTS, SHARE_PICKER_EXE, SHARE_PICKER_OPEN, SHOW_APPROVAL, Shell1, XML,
    parse_show_approval,
};

use crate::host::Host;
use crate::services::{apps, lock};

thread_local! {
    static CONN: RefCell<Option<gio::DBusConnection>> = const { RefCell::new(None) };
    static PROMPT_OPEN: Cell<bool> = const { Cell::new(false) };
    /// A native prompt card (polkit, keyring) is open.
    static NATIVE_OPEN: Cell<bool> = const { Cell::new(false) };
    /// The screen-share cards open now: their bus names, each watched so a
    /// picker that dies counts as closed.
    static PICKERS: RefCell<Vec<(String, gio::WatcherId)>> = const { RefCell::new(Vec::new()) };
}

/// Whether a system prompt is open (`SystemPromptOpen`): a native prompt
/// card or the screen-share card.
pub fn system_prompt_open() -> bool {
    PROMPT_OPEN.get()
}

/// A native prompt card opened or closed (`open`: any is open now).
pub fn set_system_prompt_open(open: bool) {
    NATIVE_OPEN.set(open);
    prompt_changed();
}

/// The screen-share card of the program at bus name `sender` opened or
/// closed. Its name going counts as closing.
fn set_share_picker_open(conn: &gio::DBusConnection, sender: &str, open: bool) {
    let held = PICKERS.with(|p| p.borrow().iter().any(|(n, _)| n == sender));
    if open && !held {
        let name = sender.to_owned();
        let id = gio::bus_watch_name_on_connection(
            conn,
            sender,
            gio::BusNameWatcherFlags::NONE,
            |_, _, _| {},
            move |_, _| {
                let name = name.clone();
                // Not from inside its own callback.
                glib::idle_add_local_once(move || drop_picker(&name));
            },
        );
        PICKERS.with(|p| p.borrow_mut().push((sender.to_owned(), id)));
        prompt_changed();
    } else if !open && held {
        drop_picker(sender);
    }
}

fn drop_picker(name: &str) {
    let gone: Vec<gio::WatcherId> = PICKERS.with(|p| {
        let mut p = p.borrow_mut();
        let (gone, kept): (Vec<_>, Vec<_>) = p.drain(..).partition(|(n, _)| n == name);
        *p = kept;
        gone.into_iter().map(|(_, id)| id).collect()
    });
    if gone.is_empty() {
        return;
    }
    for id in gone {
        gio::bus_unwatch_name(id);
    }
    prompt_changed();
}

/// Sets `SystemPromptOpen` from the native cards and the share cards and
/// emits `PropertiesChanged` when it changed. Main loop only.
fn prompt_changed() {
    let open = NATIVE_OPEN.get() || PICKERS.with(|p| !p.borrow().is_empty());
    if PROMPT_OPEN.replace(open) == open {
        return;
    }
    // No teaching mark is ever drawn over a prompt.
    crate::host::teach::prompts_changed();
    let Some(conn) = CONN.with(|c| c.borrow().clone()) else {
        return;
    };
    let changed = glib::VariantDict::new(None);
    changed.insert("SystemPromptOpen", open);
    let invalidated: Vec<String> = Vec::new();
    if let Err(e) = conn.emit_signal(
        None::<&str>,
        PATH,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        Some(&glib::Variant::tuple_from_iter([
            INTERFACE.to_variant(),
            changed.end(),
            invalidated.to_variant(),
        ])),
    ) {
        eprintln!("pikko-shell: PropertiesChanged not sent: {e}");
    }
}

pub fn register(
    host: &Rc<Host>,
    conn: &gio::DBusConnection,
) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let iface = node
        .lookup_interface(INTERFACE)
        .expect("the interface is in XML");
    let host: Weak<Host> = Rc::downgrade(host);
    CONN.with(|c| *c.borrow_mut() = Some(conn.clone()));
    conn.register_object(PATH, &iface)
        .property(|_, _, _, _, name| match name {
            "SystemPromptOpen" => PROMPT_OPEN.get().to_variant(),
            // Only the one property is in the interface.
            _ => false.to_variant(),
        })
        .method_call(move |conn, sender, _, _, method, params, invocation| {
            let Some(host) = host.upgrade() else {
                invocation.return_dbus_error(
                    "org.freedesktop.DBus.Error.Failed",
                    "the shell is stopping",
                );
                return;
            };
            // An app's module hands over an approval agentd raised. It is
            // checked strictly and queued behind whatever the dock shows,
            // exactly like an approval agentd pushed itself.
            if method == SHOW_APPROVAL {
                let json = params.try_child_value(0).and_then(|v| v.get::<String>());
                let parsed = json
                    .as_deref()
                    .ok_or("That isn't an approval I understand.")
                    .and_then(parse_show_approval);
                match parsed {
                    Ok(approval) => {
                        host.show_pushed_approval(approval);
                        invocation.return_value(None);
                    }
                    Err(why) => {
                        invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", why)
                    }
                }
                return;
            }
            // A slideshow starts or ends: banners are held while it runs, and
            // only the caller that started it (or its vanishing) ends it.
            if method == SET_PRESENTING {
                let on = params.try_child_value(0).and_then(|v| v.get::<bool>());
                match (on, sender) {
                    (Some(on), Some(sender)) => {
                        host.set_slide_show(&conn, sender, on);
                        invocation.return_value(None);
                    }
                    _ => invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "SetPresenting takes true or false",
                    ),
                }
                return;
            }
            // The one method that takes a word: only a kind in the fixed
            // list is an ask; anything else is InvalidArgs and changes
            // nothing.
            if method == CANNED_ASK {
                match params
                    .try_child_value(0)
                    .and_then(|v| v.get::<String>())
                    .and_then(|k| CannedAsk::from_wire(&k))
                {
                    None => invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "not one of the canned asks",
                    ),
                    Some(kind) => match host.canned_ask(kind) {
                        Ok(()) => invocation.return_value(None),
                        Err(why) => {
                            invocation.return_dbus_error("org.freedesktop.DBus.Error.Failed", &why)
                        }
                    },
                }
                return;
            }
            // The screen-share card opened or closed: only the picker
            // program may say so (its executable's name, from the bus).
            if method == SHARE_PICKER_OPEN {
                let open = params.try_child_value(0).and_then(|v| v.get::<bool>());
                let (Some(open), Some(sender)) = (open, sender.map(str::to_owned)) else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "SharePickerOpen takes true or false",
                    );
                    return;
                };
                glib::MainContext::default().spawn_local(async move {
                    let pid = crate::services::computer_control::caller_pid(&conn, &sender).await;
                    if !pid.is_some_and(picker_pid) {
                        invocation.return_dbus_error(
                            "org.freedesktop.DBus.Error.AccessDenied",
                            "Only the screen-share card may say this.",
                        );
                        return;
                    }
                    set_share_picker_open(&conn, &sender, open);
                    invocation.return_value(None);
                });
                return;
            }
            // Settings' two display calls: neither takes anything.
            if method == HEADS {
                invocation.return_value(Some(&(host.heads_json(),).to_variant()));
                return;
            }
            // Settings' rights for an app (Task 24): only the installed
            // pikko-app may change them; the shell saves them.
            if method == SET_RIGHTS {
                let app = params.try_child_value(0).and_then(|v| v.get::<String>());
                let bits = params.try_child_value(1).and_then(|v| v.get::<u8>());
                let (Some(app), Some(bits), Some(sender)) = (app, bits, sender) else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "SetRights takes an app id and a byte",
                    );
                    return;
                };
                let sender = sender.to_string();
                glib::MainContext::default().spawn_local(async move {
                    if !from_app(&conn, &sender, pap_rights::SETTINGS_APP).await {
                        invocation.return_dbus_error(
                            "org.freedesktop.DBus.Error.AccessDenied",
                            pap_rights::SETTINGS_ONLY,
                        );
                        return;
                    }
                    match host.set_pap_rights(&app, bits) {
                        Ok(()) => invocation.return_value(None),
                        Err(why) => {
                            invocation.return_dbus_error("org.freedesktop.DBus.Error.Failed", &why)
                        }
                    }
                });
                return;
            }
            // The system monitor's Force quit: the dialog, with that app picked.
            if method == FORCE_QUIT_APP {
                match params.try_child_value(0).and_then(|v| v.get::<String>()) {
                    Some(id) if pikko_shell_core::forcequit::listable(&id) => {
                        host.force_quit_dialog(Some(id));
                        invocation.return_value(None);
                    }
                    _ => invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "not an app's id",
                    ),
                }
                return;
            }
            // The App store's Open: only the store may call it, and `launch`
            // only starts an entry whose id is in the launcher's own list, so
            // a path, an argument or a hidden entry starts nothing.
            if method == LAUNCH_APP {
                let id = params.try_child_value(0).and_then(|v| v.get::<String>());
                let (Some(id), Some(sender)) = (id, sender.map(str::to_owned)) else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "LaunchApp takes an app's id",
                    );
                    return;
                };
                glib::MainContext::default().spawn_local(async move {
                    if !from_app(&conn, &sender, pap_rights::STORE_APP).await {
                        invocation.return_dbus_error(
                            "org.freedesktop.DBus.Error.AccessDenied",
                            pap_rights::STORE_ONLY,
                        );
                        return;
                    }
                    match apps::launch(&id).await {
                        Ok(()) => invocation.return_value(None),
                        Err(e) => invocation
                            .return_dbus_error("org.freedesktop.DBus.Error.Failed", e.words()),
                    }
                });
                return;
            }
            if method == REAPPLY_DISPLAYS {
                host.reapply_displays();
                invocation.return_value(None);
                return;
            }
            let step = params.try_child_value(0).and_then(|v| v.get::<i32>());
            match Shell1::from_call(method, step) {
                // A second tap while the dock holds the keyboard gives it back.
                Some(Shell1::FocusAskBar) => {
                    host.toggle_ask_bar();
                    invocation.return_value(None);
                }
                // On the screen the compositor picks (the one in use).
                Some(Shell1::ToggleControlCentre) => {
                    host.toggle_control_centre(None);
                    invocation.return_value(None);
                }
                // Super+N: on the screen the compositor picks.
                Some(Shell1::ToggleNotifications) => {
                    host.toggle_notifications(None);
                    invocation.return_value(None);
                }
                // The volume and brightness keys: changed, and the OSD shows.
                Some(Shell1::VolumeStep(step)) => {
                    host.volume_step(step);
                    invocation.return_value(None);
                }
                Some(Shell1::BrightnessStep(step)) => {
                    host.brightness_step(step);
                    invocation.return_value(None);
                }
                Some(Shell1::MuteToggle) => {
                    host.mute_toggle();
                    invocation.return_value(None);
                }
                // Super+Space: on the screen in use.
                Some(Shell1::ToggleCommandBar) => {
                    host.toggle_command_bar();
                    invocation.return_value(None);
                }
                // Super+M and Super+D: a second press gives the keyboard back.
                Some(Shell1::FocusMenuBar) => {
                    host.focus_menu_bar();
                    invocation.return_value(None);
                }
                Some(Shell1::FocusDock) => {
                    host.focus_dock();
                    invocation.return_value(None);
                }
                // Super+Shift+D: the desktop icons; again gives it back.
                Some(Shell1::FocusDesktop) => {
                    host.focus_desktop();
                    invocation.return_value(None);
                }
                // Super+P: the first-plug card, while it is up.
                Some(Shell1::FocusCard) => {
                    host.focus_card();
                    invocation.return_value(None);
                }
                // Super+Tab: the overview, on the screen in use.
                Some(Shell1::ToggleOverview) => {
                    host.toggle_overview();
                    invocation.return_value(None);
                }
                // Super+E: file://$HOME in the default folder app.
                Some(Shell1::OpenHome) => {
                    host.open_home();
                    invocation.return_value(None);
                }
                // Print: the main screen to Pictures/Screenshots.
                Some(Shell1::Screenshot) => {
                    host.screenshot();
                    invocation.return_value(None);
                }
                // Shift+Print: the screenshot bar, on the main screen.
                Some(Shell1::ScreenshotBar) => {
                    host.toggle_shotbar();
                    invocation.return_value(None);
                }
                // Ctrl+Comma: the Settings app, started as the dock starts it.
                Some(Shell1::OpenSettings) => {
                    host.open_settings();
                    invocation.return_value(None);
                }
                // Ctrl+Alt+Esc: the menu bar's Force quit dialog.
                Some(Shell1::ForceQuit) => {
                    host.force_quit_dialog(None);
                    invocation.return_value(None);
                }
                // Super+L: the lock manager.
                Some(Shell1::Lock) => {
                    lock::lock_now();
                    invocation.return_value(None);
                }
                Some(Shell1::CloseTopSurface) => {
                    host.close_top_surface();
                    invocation.return_value(None);
                }
                // labwc's root menu's Log out: the shell's own flow (apps
                // asked to close, then the apps still open listed), never
                // labwc's Exit.
                Some(Shell1::LogOut) => match host.log_out_request() {
                    Ok(()) => invocation.return_value(None),
                    Err(why) => {
                        invocation.return_dbus_error("org.freedesktop.DBus.Error.Failed", &why)
                    }
                },
                None => invocation.return_dbus_error(
                    "org.freedesktop.DBus.Error.UnknownMethod",
                    &format!("no method {method}"),
                ),
            }
        })
        .build()
}

/// The programs that may call `SetRights` and `LaunchApp`: the installed
/// `pikko-app` (Settings and the App store are its apps), and in the rig's
/// test builds the one in `$PIKKO_TEST_APPS_DIR`, on the same check.
fn app_programs() -> Vec<std::path::PathBuf> {
    #[allow(unused_mut)]
    let mut out = vec![std::path::PathBuf::from("/usr/bin/pikko-app")];
    #[cfg(feature = "test-hooks")]
    if let Some(dir) = std::env::var_os("PIKKO_TEST_APPS_DIR").filter(|d| !d.is_empty()) {
        out.push(std::path::PathBuf::from(dir).join("pikko-app"));
    }
    out
}

/// True when the bus name `sender` is a process of one of
/// [`app_programs`] (its `/proc/<pid>/exe`, resolved, against theirs)
/// running as the built-in app `app` (its unit, `app_scope`). A sandboxed app
/// that its maker let onto the session bus is seen as its bus proxy or its own
/// program, so it is never one of these.
async fn from_app(conn: &gio::DBusConnection, sender: &str, app: &str) -> bool {
    let reply = conn
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            Some(&(sender,).to_variant()),
            Some(glib::VariantTy::new("(u)").expect("a type")),
            gio::DBusCallFlags::NONE,
            2000,
        )
        .await;
    let Some(pid) = reply.ok().and_then(|v| v.get::<(u32,)>()).map(|(p,)| p) else {
        return false;
    };
    let Ok(exe) = std::fs::canonicalize(format!("/proc/{pid}/exe")) else {
        return false;
    };
    let program = app_programs()
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .any(|p| p == exe);
    // pikko-app hosts every built-in app: only the one in `app`'s own
    // unit may. The rig starts its apps in no unit, so its test builds skip
    // this part.
    let unit = cfg!(feature = "test-hooks")
        || std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .is_ok_and(|c| pap_rights::app_scope(&c, app));
    program && unit
}

/// `pid` runs the screen-share picker (its executable's file name).
fn picker_pid(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|exe| exe.file_name().map(|n| n.to_string_lossy().into_owned()))
        .is_some_and(|name| name == SHARE_PICKER_EXE)
}
