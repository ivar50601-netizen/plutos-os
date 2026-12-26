//! Test hooks (`--features test-hooks` only, never packaged):
//! `org.pikkoos.ShellTest1` at `/org/pikkoos/ShellTest1` on the shell's
//! D-Bus name. Rig tests read the shell's state and drive bridge calls
//! without clicking. Served by GIO on the main loop, next to GTK.

use std::collections::HashMap;
use std::fs;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use gtk4_layer_shell::{KeyboardMode, Layer};
use pikko_bridge::Surface;
use pikko_shell_core::notify::HoldReason;
use pikko_shell_core::test_state::{NightLightInfo, PrivacyInfo, ProtectedInfo, ShellTestState};

use crate::host::layer::{Edges, LayerSpec};
use crate::host::{Host, view};
use crate::native::wallpaper::Wallpapers;
use crate::services::idle;
use crate::wl::WlCommand;
use pikko_web_host::stats;
use webkit6::prelude::*;

pub const PATH: &str = "/org/pikkoos/ShellTest1";
pub const INTERFACE: &str = "org.pikkoos.ShellTest1";

const XML: &str = r#"<node>
  <interface name="org.pikkoos.ShellTest1">
    <method name="State"><arg name="json" type="s" direction="out"/></method>
    <method name="OpenTestPage"/>
    <method name="GlassSlice">
      <arg name="key" type="s" direction="in"/>
      <arg name="png" type="ay" direction="out"/>
    </method>
    <method name="Window">
      <arg name="action" type="s" direction="in"/>
      <arg name="id" type="u" direction="in"/>
    </method>
    <method name="DomInputTypes"><arg name="json" type="s" direction="out"/></method>
    <method name="A11yProbe"><arg name="json" type="s" direction="out"/></method>
    <method name="ShowCard"><arg name="card" type="s" direction="in"/></method>
    <method name="Notification">
      <arg name="action" type="s" direction="in"/>
      <arg name="id" type="u" direction="in"/>
      <arg name="key" type="s" direction="in"/>
    </method>
    <method name="DropOnBin">
      <arg name="uri" type="s" direction="in"/>
      <arg name="binned" type="u" direction="out"/>
    </method>
    <method name="IconKey">
      <arg name="label" type="s" direction="in"/>
      <arg name="key" type="s" direction="in"/>
    </method>
    <method name="NativeSlotState">
      <arg name="surface" type="s" direction="in"/>
      <arg name="json" type="s" direction="out"/>
    </method>
    <method name="SetHold">
      <arg name="reason" type="s" direction="in"/>
      <arg name="on" type="b" direction="in"/>
    </method>
    <method name="CallAs">
      <arg name="surface" type="s" direction="in"/>
      <arg name="envelope" type="s" direction="in"/>
      <arg name="reply" type="s" direction="out"/>
    </method>
    <method name="PapInject">
      <arg name="surface" type="s" direction="in"/>
      <arg name="frame" type="s" direction="in"/>
    </method>
  </interface>
</node>"#;

pub fn register(
    host: &Rc<Host>,
    conn: &gio::DBusConnection,
) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let iface = node
        .lookup_interface(INTERFACE)
        .expect("the interface is in XML");
    let host = host.clone();
    conn.register_object(PATH, &iface)
        .method_call(move |_, _, _, _, method, params, invocation| match method {
            "State" => {
                let json = serde_json::to_string(&state(&host)).unwrap_or_default();
                invocation.return_value(Some(&(json,).to_variant()));
            }
            "OpenTestPage" => {
                open_test_page(&host);
                invocation.return_value(None);
            }
            "GlassSlice" => glass_slice(&params, invocation),
            "CallAs" => call_as(&host, &params, invocation),
            "PapInject" => pap_inject(&host, &params, invocation),
            "NativeSlotState" => native_slot_state(&host, &params, invocation),
            "Window" => window(&host, &params, invocation),
            "DomInputTypes" => dom_input_types(&host, invocation),
            "A11yProbe" => a11y_probe(&host, invocation),
            "ShowCard" => show_card(&host, &params, invocation),
            "Notification" => notification(&host, &params, invocation),
            "DropOnBin" => drop_on_bin(&host, &params, invocation),
            "IconKey" => icon_key(&host, &params, invocation),
            "SetHold" => set_hold(&host, &params, invocation),
            _ => invocation.return_dbus_error(
                "org.freedesktop.DBus.Error.UnknownMethod",
                &format!("no method {method}"),
            ),
        })
        .build()
}

fn state(host: &Host) -> ShellTestState {
    let s = stats::snapshot();
    let (banners, held, notifications) = host.notifications().counts();
    ShellTestState {
        surfaces: host.surfaces(),
        indicator: host.indicator_label().to_owned(),
        ask_placeholder: host.ask_placeholder(),
        web_process_pids: web_process_pids(),
        refused_loads: s.refused_loads,
        bridge_errors: s.bridge_errors,
        banners,
        held,
        notifications,
        canned_asks: host.canned_asks(),
        toplevels: host.toplevels(),
        gamma: host.gamma(),
        protected: host
            .protected_snapshot()
            .rects
            .into_iter()
            .map(|p| ProtectedInfo {
                surface: p.id,
                what: p.what,
                rect: [p.rect.x, p.rect.y, p.rect.w, p.rect.h],
            })
            .collect(),
        cc_bar: host.cc_state_name().to_owned(),
        cc_calls: host.cc_calls(),
        looking: host.cc_looking(),
        night_light: {
            let (on, kelvin) = host.night_light_state();
            NightLightInfo { on, kelvin }
        },
        privacy: {
            let p = host.privacy_now();
            PrivacyInfo {
                camera: p.camera,
                microphone: p.microphone,
            }
        },
        phones: host.phones_now(),
        reading: host.reading_now(),
        reading_seen: host.reading_seen(),
        dot: host.menubar_dot(),
        idle: idle::state(),
        first_run: host.first_run_info(),
        teach_marks: host.teach_marks_now(),
    }
}

/// `SetHold(reason, on)`: a notification hold on or off, as the feature
/// behind it would set it (`Presenting` is turned on this way until the
/// real thing is used). Reasons: `Focus`, `Locked`, `Presenting`,
/// `ComputerControl`.
fn set_hold(host: &Host, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((reason, on)) = params.get::<(String, bool)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "SetHold takes (reason, on)",
        );
        return;
    };
    let reason = match reason.as_str() {
        "Focus" => HoldReason::Focus,
        "Locked" => HoldReason::Locked,
        "Presenting" => HoldReason::Presenting,
        "ComputerControl" => HoldReason::ComputerControl,
        _ => {
            invocation.return_dbus_error(
                "org.pikkoos.ShellTest1.Error.UnknownHold",
                &format!("no hold {reason}"),
            );
            return;
        }
    };
    host.notifications().set_hold(reason, on);
    invocation.return_value(None);
}

/// `Window(action, id)`: a window command through the Wayland worker, as
/// the dock will send it. Actions are the `WlCommand` names (`Activate`,
/// `Minimise`, `Unminimise`, `Maximise`, `Unmaximise`, `Close`).
fn window(host: &Host, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((action, id)) = params.get::<(String, u32)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "Window takes (action, id)",
        );
        return;
    };
    let cmd = match action.as_str() {
        "Activate" => WlCommand::Activate(id),
        "Minimise" => WlCommand::Minimise(id),
        "Unminimise" => WlCommand::Unminimise(id),
        "Maximise" => WlCommand::Maximise(id),
        "Unmaximise" => WlCommand::Unmaximise(id),
        "Close" => WlCommand::Close(id),
        _ => {
            invocation.return_dbus_error(
                "org.pikkoos.ShellTest1.Error.UnknownAction",
                &format!("no window action {action:?}"),
            );
            return;
        }
    };
    host.window_command(cmd);
    invocation.return_value(None);
}

/// `Notification(action, id, key)`: what the user will do to a banner
/// (Task 20): `Invoke` picks the action `key` (`ActionInvoked`, then
/// dismissed; an action the notification doesn't have is an error),
/// `Dismiss` dismisses it (`key` unused).
fn notification(host: &Host, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((action, id, key)) = params.get::<(String, u32, String)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "Notification takes (action, id, key)",
        );
        return;
    };
    let server = host.notifications();
    match action.as_str() {
        "Invoke" if server.invoke(id, &key) => invocation.return_value(None),
        "Invoke" => invocation.return_dbus_error(
            "org.pikkoos.ShellTest1.Error.NoSuchAction",
            &format!("notification {id} has no action {key:?}"),
        ),
        "Dismiss" => {
            server.dismiss(id);
            invocation.return_value(None);
        }
        _ => invocation.return_dbus_error(
            "org.pikkoos.ShellTest1.Error.UnknownAction",
            &format!("no notification action {action:?}"),
        ),
    }
}

/// `DropOnBin(uri)`: the file `uri` names dropped on the desktop's Bin
/// icon, through the same code as the GTK drop target. The number moved
/// to the trash, or a D-Bus error saying why none was.
fn drop_on_bin(host: &Host, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((uri,)) = params.get::<(String,)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "DropOnBin takes (uri)",
        );
        return;
    };
    let Some(icons) = host.icons() else {
        invocation.return_dbus_error("org.pikkoos.ShellTest1.Error.NoIcons", "no desktop icons");
        return;
    };
    glib::MainContext::default().spawn_local(async move {
        match icons.bin(vec![gio::File::for_uri(&uri)]).await {
            Ok(n) => {
                invocation.return_value(Some(&(u32::try_from(n).unwrap_or(u32::MAX),).to_variant()))
            }
            Err(e) => invocation.return_dbus_error("org.pikkoos.ShellTest1.Error.NotBinned", &e),
        }
    });
}

/// `IconKey(label, key)`: the keyboard on the desktop icon labelled
/// `label`, then `key` (`Delete`, `Return`, `Escape`, `Up`, `Down`,
/// `Left`, `Right`) handled as if pressed there.
fn icon_key(host: &Host, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((label, key)) = params.get::<(String, String)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "IconKey takes (label, key)",
        );
        return;
    };
    let key = match key.as_str() {
        "Delete" => gdk::Key::Delete,
        "Return" => gdk::Key::Return,
        "Escape" => gdk::Key::Escape,
        "Up" => gdk::Key::Up,
        "Down" => gdk::Key::Down,
        "Left" => gdk::Key::Left,
        "Right" => gdk::Key::Right,
        _ => {
            invocation.return_dbus_error(
                "org.pikkoos.ShellTest1.Error.UnknownKey",
                &format!("no key {key:?}"),
            );
            return;
        }
    };
    match host.icons().map(|i| i.key_on(&label, key)) {
        Some(Ok(())) => invocation.return_value(None),
        Some(Err(e)) => invocation.return_dbus_error("org.pikkoos.ShellTest1.Error.NoIcon", &e),
        None => {
            invocation.return_dbus_error("org.pikkoos.ShellTest1.Error.NoIcons", "no desktop icons")
        }
    }
}

/// The test page, centred on the focused output. With
/// `PIKKO_TESTPAGE_PROBE=<word>` the page gets `?probe=<word>` and runs
/// that probe (`noload`: tries to load things from outside pikko://).
fn open_test_page(host: &Rc<Host>) {
    let query = match std::env::var("PIKKO_TESTPAGE_PROBE") {
        Ok(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase()) => {
            format!("?probe={p}")
        }
        _ => String::new(),
    };
    let spec = LayerSpec {
        layer: Layer::Top,
        anchors: Edges::NONE,
        exclusive: 0,
        keyboard: KeyboardMode::OnDemand,
        monitor: None,
        namespace: "pikko-testpage",
    };
    host.open_web(Surface::TestPage, &spec, (480, 320), &query);
}

/// `DomInputTypes()`: `{"views": n, "read": k, "types": [...], "inputs":
/// [...], "errors": [...]}`: the `type` of every `<input>` in every open
/// web view's page (read in a world of its own, so a page can't change what
/// it reports), each also as `id:type` in `inputs` (the dock's ask bar is
/// `ask:text`), how many views were read, and why any view couldn't be.
/// Passwords belong in the native prompt: no page may hold a password
/// field, and a check of that must see every view read.
fn dom_input_types(host: &Host, invocation: gio::DBusMethodInvocation) {
    const SCRIPT: &str =
        "JSON.stringify(Array.from(document.querySelectorAll('input'), (i) => [i.id, i.type]))";
    let views = host.web_views();
    glib::MainContext::default().spawn_local(async move {
        let mut types: Vec<String> = Vec::new();
        let mut inputs: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut read = 0;
        for v in &views {
            match v
                .evaluate_javascript_future(SCRIPT, Some("pikko-test-hooks"), None)
                .await
            {
                Ok(value) => {
                    match serde_json::from_str::<Vec<(String, String)>>(value.to_str().as_str()) {
                        Ok(found) => {
                            read += 1;
                            for (id, ty) in found {
                                inputs.push(format!("{id}:{ty}"));
                                types.push(ty);
                            }
                        }
                        Err(e) => errors.push(format!("unreadable: {e}")),
                    }
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
        let json = serde_json::json!({
            "views": views.len(),
            "read": read,
            "types": types,
            "inputs": inputs,
            "errors": errors,
        })
        .to_string();
        invocation.return_value(Some(&(json,).to_variant()));
    });
}

/// `A11yProbe()` (Task 31): `{"xft_dpi": n, "icon_label_px": n|null,
/// "icons_engaged": b|null, "icons_hc": b|null, "views": [...]}`: GTK's font
/// DPI, the first desktop icon's label height, whether Super+Shift+D holds
/// the icons and whether their window has the high-contrast class,
/// and for every open web view its `surface`, whether its window is
/// `visible`, its `zoom` level and `width` (logical px), and, read from the
/// page (in a world of its own), its `inner_width` (CSS px), root
/// `font_px` and whether `data-hc` (`hc`) and `data-reduce-motion` (`rm`)
/// are set. A page that can't be read has nulls there.
fn a11y_probe(host: &Host, invocation: gio::DBusMethodInvocation) {
    const SCRIPT: &str = "JSON.stringify({w: window.innerWidth, \
        f: parseFloat(getComputedStyle(document.documentElement).fontSize), \
        hc: document.documentElement.hasAttribute('data-hc'), \
        rm: document.documentElement.hasAttribute('data-reduce-motion')})";
    let views = host.surface_views();
    let dpi = gtk4::Settings::default().map_or(-1, |s| s.gtk_xft_dpi());
    let label = host.icons().and_then(|i| i.first_label_height());
    let engaged = host.icons().map(|i| i.engaged());
    let hc = host.icons().map(|i| i.high_contrast());
    glib::MainContext::default().spawn_local(async move {
        let mut out = Vec::new();
        for (surface, window, v) in views {
            let page: serde_json::Value = match v
                .evaluate_javascript_future(SCRIPT, Some("pikko-test-hooks"), None)
                .await
            {
                Ok(value) => serde_json::from_str(value.to_str().as_str()).unwrap_or_default(),
                Err(_) => serde_json::Value::Null,
            };
            out.push(serde_json::json!({
                "surface": surface,
                "visible": window.is_visible(),
                "zoom": v.zoom_level(),
                "width": v.width(),
                "inner_width": page.get("w"),
                "font_px": page.get("f"),
                "hc": page.get("hc"),
                "rm": page.get("rm"),
            }));
        }
        let json = serde_json::json!({
            "xft_dpi": dpi,
            "icon_label_px": label,
            "icons_engaged": engaged,
            "icons_hc": hc,
            "views": out,
        })
        .to_string();
        invocation.return_value(Some(&(json,).to_variant()));
    });
}

/// `ShowCard(card)`: an agent card (its JSON, as the dock gets it) shown on
/// the dock as the answer to the user's ask would be.
fn show_card(host: &Host, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let card = params
        .get::<(String,)>()
        .and_then(|(j,)| serde_json::from_str::<pikko_bridge::AgentCard>(&j).ok());
    match card {
        Some(card) => {
            host.show_card(card);
            invocation.return_value(None);
        }
        None => invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "ShowCard takes an agent card as JSON",
        ),
    }
}

/// The glass slice `pikko://shell/<key>` would serve (`glass/<output>/menubar.png`),
/// as PNG bytes; a D-Bus error where the scheme would answer 404.
fn glass_slice(params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let key = params.get::<(String,)>().map(|(k,)| k).unwrap_or_default();
    match Wallpapers::serve(&key) {
        Some((png, _)) => invocation.return_value(Some(&(png.to_vec(),).to_variant())),
        None => invocation.return_dbus_error(
            "org.pikkoos.ShellTest1.Error.NotFound",
            &format!("no glass slice {key:?}"),
        ),
    }
}

/// Runs an envelope through the same decode + permission + handler path as
/// that surface's web view and returns the Reply as JSON. The surface name
/// is the bridge's (`test_page`, `dock`…), optionally `@<output>` for the
/// one on that screen (`menu_bar@HEADLESS-2`); an unknown one is a D-Bus
/// error.
fn call_as(host: &Rc<Host>, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((surface, envelope)) = params.get::<(String, String)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "CallAs takes (surface, envelope)",
        );
        return;
    };
    // `menu_bar@HEADLESS-2`: that surface on that screen.
    let (name, output) = match surface.split_once('@') {
        Some((name, output)) => (name.to_owned(), Some(output.to_owned())),
        None => (surface.clone(), None),
    };
    let Ok(surface) = serde_json::from_value::<Surface>(serde_json::Value::String(name)) else {
        invocation.return_dbus_error(
            "org.pikkoos.ShellTest1.Error.UnknownSurface",
            &format!("no surface named {surface:?}"),
        );
        return;
    };
    let handler = host.handler_for(surface, output.as_deref());
    glib::MainContext::default().spawn_local(async move {
        let reply = view::dispatch(surface, &envelope, &handler).await;
        let json = serde_json::to_string(&reply).unwrap_or_default();
        invocation.return_value(Some(&(json,).to_variant()));
    });
}

/// `PapInject(surface, frame)`: holds the surface's page (it is told
/// nobody observes, and what it sends is dropped) and sends `frame` (a
/// `PapPageFrame`'s JSON) as if the page had, through every check a page's
/// frame passes. A D-Bus error says why one was refused.
fn pap_inject(host: &Rc<Host>, params: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let Some((name, frame)) = params.get::<(String, String)>() else {
        invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "PapInject takes (surface, frame)",
        );
        return;
    };
    let Ok(surface) = serde_json::from_value::<Surface>(serde_json::Value::String(name.clone()))
    else {
        invocation.return_dbus_error(
            "org.pikkoos.ShellTest1.Error.UnknownSurface",
            &format!("no surface named {name:?}"),
        );
        return;
    };
    let result = serde_json::from_str::<serde_json::Value>(&frame)
        .map_err(|e| e.to_string())
        .and_then(|frame| {
            let window = host
                .window_of(surface)
                .ok_or_else(|| "that surface isn't open".to_owned())?;
            crate::pap::inject(host, surface, &window, &frame)
        });
    match result {
        Ok(()) => invocation.return_value(None),
        Err(e) => invocation.return_dbus_error("org.pikkoos.ShellTest1.Error.Refused", &e),
    }
}

/// The bridge surface named in a one-string call, or a D-Bus error.
fn surface_arg(params: &glib::Variant, invocation: &gio::DBusMethodInvocation) -> Option<Surface> {
    let name = params.get::<(String,)>().map(|(n,)| n).unwrap_or_default();
    let parsed = serde_json::from_value::<Surface>(serde_json::Value::String(name.clone()));
    if parsed.is_err() {
        invocation.clone().return_dbus_error(
            "org.pikkoos.ShellTest1.Error.UnknownSurface",
            &format!("no surface named {name:?}"),
        );
    }
    parsed.ok()
}

/// `NativeSlotState(surface) -> s`: JSON `{slots: [{slot, x, y, width,
/// height, label}], submits, last_submit_len, entry_len}`. Positions are in
/// the surface's window pixels. Lengths only, never the text.
fn native_slot_state(
    host: &Rc<Host>,
    params: &glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    use crate::host::native::label;
    use pikko_bridge::NativeSlot;
    let Some(surface) = surface_arg(params, &invocation) else {
        return;
    };
    let Some(native) = host.native_of(surface) else {
        invocation.return_dbus_error(
            "org.pikkoos.ShellTest1.Error.NotOpen",
            "that surface has no native fields",
        );
        return;
    };
    let mut slots = Vec::new();
    let mut entry_len = 0;
    for slot in [NativeSlot::Password, NativeSlot::Key] {
        let (Some(field), Some(r)) = (native.field(slot), native.slots().rect_of(slot)) else {
            continue;
        };
        entry_len += field.entry().text().chars().count();
        slots.push(serde_json::json!({
            "slot": serde_json::to_value(slot).unwrap_or_default(),
            "x": r.x, "y": r.y, "width": r.width, "height": r.height,
            "label": label(slot),
        }));
    }
    let json = serde_json::json!({
        "slots": slots,
        "submits": native.counts.submits.get(),
        "last_submit_len": native.counts.last_submit_len.get(),
        "entry_len": entry_len,
    })
    .to_string();
    invocation.return_value(Some(&(json,).to_variant()));
}

/// PIDs of the WebKitWebProcess processes descended from this one (its
/// comm is cut to 15 characters: "WebKitWebProces").
fn web_process_pids() -> Vec<u32> {
    let me = std::process::id();
    let mut parent: HashMap<u32, u32> = HashMap::new();
    let mut web = Vec::new();
    let Ok(dir) = fs::read_dir("/proc") else {
        return web;
    };
    for entry in dir.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        // "pid (comm) state ppid …"; comm may hold spaces and parentheses.
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
            continue;
        };
        let comm = &stat[open + 1..close];
        let Some(ppid) = stat[close + 1..]
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        parent.insert(pid, ppid);
        if comm.starts_with("WebKitWebProces") {
            web.push(pid);
        }
    }
    web.retain(|&pid| {
        let mut p = pid;
        for _ in 0..64 {
            match parent.get(&p) {
                Some(&pp) if pp == me => return true,
                Some(&pp) if pp > 1 => p = pp,
                _ => return false,
            }
        }
        false
    });
    web.sort_unstable();
    web
}
